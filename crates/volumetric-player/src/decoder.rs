use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use js_sys::Uint8Array;
use volumetric_core::Fps;
use volumetric_format::VideoPacket;
use wasm_bindgen::{JsCast, JsValue, prelude::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    EncodedVideoChunk, EncodedVideoChunkInit, EncodedVideoChunkType, HardwareAcceleration, VideoDecoder,
    VideoDecoderConfig, VideoDecoderInit, VideoDecoderSupport, VideoFrame,
};

use crate::clock::{position_to_us, us_to_position};

/// Pictures to keep ready. Browsers own only a few, so holding many can stall the decoder.
pub const AHEAD: usize = 6;
/// Limit on packets inside the decoder, which may hold some back before its first picture.
const IN_FLIGHT: u64 = 16;

/// A decoded picture. Closing it gives its memory back to the browser at once.
pub struct Picture {
    pub position: u64,
    pub frame: VideoFrame,
}

impl Drop for Picture {
    fn drop(&mut self) {
        self.frame.close();
    }
}

#[derive(Default)]
struct Output {
    ready: VecDeque<Picture>,
    /// Position after the last picture that came back.
    received: u64,
    /// Pictures before this position are only decoded because later ones build on them.
    wanted: u64,
    error: Option<Failure>,
}

/// Why the decoder stopped.
pub struct Failure {
    pub message: String,
    /// The browser took the decoder away, as it may do while the page is in the background. The video is fine.
    pub reclaimed: bool,
}

/// Decodes the clip's video in a loop, a few pictures ahead of playback.
pub struct Decoder {
    decoder: VideoDecoder,
    config: VideoDecoderConfig,
    fps: Fps,
    sent: u64,
    output: Rc<RefCell<Output>>,
    // The browser calls these, so they must live as long as the decoder.
    on_picture: Closure<dyn FnMut(VideoFrame)>,
    on_error: Closure<dyn FnMut(JsValue)>,
}

impl Decoder {
    /// `prefer_software` is only a preference. Where there is no software decoder, the browser picks.
    pub async fn new(codec: &str, size: [u32; 2], fps: Fps, prefer_software: bool) -> Result<Self, JsValue> {
        let config = VideoDecoderConfig::new(codec);
        config.set_coded_width(size[0]);
        config.set_coded_height(size[1]);
        let supported = async || -> Result<bool, JsValue> {
            let support = JsFuture::from(VideoDecoder::is_config_supported(&config)).await?;
            Ok(support.unchecked_into::<VideoDecoderSupport>().get_supported() == Some(true))
        };
        if prefer_software {
            config.set_hardware_acceleration(HardwareAcceleration::PreferSoftware);
            if !supported().await? {
                config.set_hardware_acceleration(HardwareAcceleration::NoPreference);
            }
        }
        if !supported().await? {
            return Err(format!("this browser cannot decode {codec} video").into());
        }

        let output = Rc::new(RefCell::new(Output::default()));
        let out = output.clone();
        let on_picture = Closure::new(move |frame: VideoFrame| {
            let position = us_to_position(frame.timestamp(), fps);
            let mut out = out.borrow_mut();
            let picture = Picture { position, frame };
            if position < out.received {
                return; // from before a jump
            }
            out.received = position + 1;
            if position >= out.wanted {
                out.ready.push_back(picture);
            }
        });
        let out = output.clone();
        let on_error = Closure::new(move |e: JsValue| {
            let error = e.dyn_ref::<js_sys::Error>();
            out.borrow_mut().error = Some(Failure {
                message: error.map_or_else(|| format!("{e:?}"), |e| String::from(e.message())),
                reclaimed: error.is_some_and(|e| e.name() == "QuotaExceededError"),
            });
        });
        let decoder = open(&config, &on_picture, &on_error)?;
        Ok(Self {
            decoder,
            config,
            fps,
            sent: 0,
            output,
            on_picture,
            on_error,
        })
    }

    /// Sends more packets if there is room and they have arrived. `packets` is the start of a clip of `total`
    /// frames. The clip starts with a keyframe, so looping needs no reset.
    pub fn feed(&mut self, packets: &[VideoPacket], total: usize) -> Result<(), JsValue> {
        let (ready, received, ahead) = {
            let out = self.output.borrow();
            // Hurry through pictures that will not be shown.
            let ahead = if out.received < out.wanted {
                IN_FLIGHT as usize
            } else {
                AHEAD
            };
            (out.ready.len(), out.received, ahead)
        };
        while ready + (self.decoder.decode_queue_size() as usize) < ahead
            && self.sent.saturating_sub(received) < IN_FLIGHT
        {
            let Some(packet) = packets.get((self.sent % total as u64) as usize) else {
                break; // still downloading
            };
            let kind = if packet.key {
                EncodedVideoChunkType::Key
            } else {
                EncodedVideoChunkType::Delta
            };
            let init = EncodedVideoChunkInit::new(&Uint8Array::from(&packet.data[..]), 0, kind);
            // The default setter takes 32-bit microseconds, which run out after 36 minutes.
            init.set_timestamp_f64(position_to_us(self.sent, self.fps));
            self.decoder.decode(&EncodedVideoChunk::new(&init)?)?;
            self.sent += 1;
        }
        Ok(())
    }

    /// Why the decoder has stopped, if it has. Call `restart` to use it again.
    pub fn failure(&self) -> Option<Failure> {
        self.output.borrow_mut().error.take()
    }

    /// Replaces a decoder that has stopped. It needs a `seek` next.
    pub fn restart(&mut self) -> Result<(), JsValue> {
        self.decoder = open(&self.config, &self.on_picture, &self.on_error)?;
        Ok(())
    }

    /// Position after the last packet that went into the decoder.
    pub fn sent(&self) -> u64 {
        self.sent
    }

    /// Jumps to the picture at `position`, decoding from the video keyframe at `key`.
    /// Both must be later than every position so far, so that old pictures cannot be mistaken for new ones.
    pub fn seek(&mut self, key: u64, position: u64) -> Result<(), JsValue> {
        self.decoder.reset()?;
        self.decoder.configure(&self.config)?;
        self.sent = key;
        let mut out = self.output.borrow_mut();
        out.ready.clear();
        (out.received, out.wanted) = (key, position);
        Ok(())
    }

    /// The newest picture that is due, dropping any older ones.
    pub fn take_due(&mut self, position: u64) -> Option<Picture> {
        let ready = &mut self.output.borrow_mut().ready;
        let mut newest = None;
        while ready.front().is_some_and(|p| p.position <= position) {
            newest = ready.pop_front();
        }
        newest
    }

    pub fn next_position(&self) -> Option<u64> {
        self.output.borrow().ready.front().map(|p| p.position)
    }
}

fn open(
    config: &VideoDecoderConfig,
    on_picture: &Closure<dyn FnMut(VideoFrame)>,
    on_error: &Closure<dyn FnMut(JsValue)>,
) -> Result<VideoDecoder, JsValue> {
    let init = VideoDecoderInit::new(on_error.as_ref().unchecked_ref(), on_picture.as_ref().unchecked_ref());
    let decoder = VideoDecoder::new(&init)?;
    decoder.configure(config)?;
    Ok(decoder)
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.decoder.close(); // it may already be closed after an error
    }
}
