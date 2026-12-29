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
const AHEAD: usize = 6;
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
    received: u64,
    error: Option<String>,
}

/// Decodes the clip's video in a loop, a few pictures ahead of playback.
pub struct Decoder {
    decoder: VideoDecoder,
    packets: Vec<VideoPacket>,
    fps: Fps,
    sent: u64,
    output: Rc<RefCell<Output>>,
    // The browser calls these, so they must live as long as the decoder.
    _on_picture: Closure<dyn FnMut(VideoFrame)>,
    _on_error: Closure<dyn FnMut(JsValue)>,
}

impl Decoder {
    /// `prefer_software` is only a preference. Where there is no software decoder, the browser picks.
    pub async fn new(
        codec: &str,
        size: [u32; 2],
        fps: Fps,
        packets: Vec<VideoPacket>,
        prefer_software: bool,
    ) -> Result<Self, JsValue> {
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
            out.received += 1;
            out.ready.push_back(Picture { position, frame });
        });
        let out = output.clone();
        let on_error = Closure::new(move |e: JsValue| {
            let message = e.dyn_ref::<js_sys::Error>().map(|e| String::from(e.message()));
            out.borrow_mut().error = Some(message.unwrap_or_else(|| format!("{e:?}")));
        });
        let init = VideoDecoderInit::new(on_error.as_ref().unchecked_ref(), on_picture.as_ref().unchecked_ref());
        let decoder = VideoDecoder::new(&init)?;
        decoder.configure(&config)?;
        Ok(Self {
            decoder,
            packets,
            fps,
            sent: 0,
            output,
            _on_picture: on_picture,
            _on_error: on_error,
        })
    }

    /// Sends more packets if there is room. The clip starts with a keyframe, so looping needs no reset.
    pub fn feed(&mut self) -> Result<(), JsValue> {
        let (ready, received) = {
            let out = self.output.borrow();
            if let Some(e) = &out.error {
                return Err(format!("video decoding failed: {e}").into());
            }
            (out.ready.len(), out.received)
        };
        while ready + (self.decoder.decode_queue_size() as usize) < AHEAD && self.sent - received < IN_FLIGHT {
            let packet = &self.packets[(self.sent % self.packets.len() as u64) as usize];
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

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.decoder.close(); // it may already be closed after an error
    }
}
