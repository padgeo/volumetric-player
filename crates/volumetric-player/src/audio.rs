use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use js_sys::{Reflect, Uint8Array};
use volumetric_core::Fps;
use volumetric_format::{AudioHeader, AudioPacket, SAMPLE_RATE};
use wasm_bindgen::{JsCast, JsValue, prelude::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AudioContext, AudioContextOptions, AudioContextState, AudioData, AudioDataCopyToOptions, AudioDecoder,
    AudioDecoderConfig, AudioDecoderInit, AudioDecoderSupport, AudioSampleFormat, EncodedAudioChunk,
    EncodedAudioChunkInit, EncodedAudioChunkType, GainNode,
};

const RATE: f64 = SAMPLE_RATE as f64;
/// Seconds of sound to have scheduled. Longer than any hiccup of the page, short enough to stop quickly.
const AHEAD: f64 = 0.5;
/// Opus needs 80 ms before its output is right again after a jump.
const WARM_UP: u64 = 3840;
/// Seconds over which sound fades in and out, so that it does not click.
const FADE: f64 = 0.01;

fn config(header: AudioHeader) -> AudioDecoderConfig {
    // Without the track's own header, decoders give back every sample, and we skip the first ones ourselves.
    AudioDecoderConfig::new("opus", header.channels as u32, SAMPLE_RATE)
}

/// Whether this browser can play the sound.
pub async fn is_supported(header: AudioHeader) -> bool {
    let has = |name: &str| Reflect::has(&js_sys::global(), &name.into()).unwrap_or(false);
    if !has("AudioDecoder") || !has("AudioContext") {
        return false;
    }
    let support = JsFuture::from(AudioDecoder::is_config_supported(&config(header))).await;
    support.is_ok_and(|s| s.unchecked_into::<AudioDecoderSupport>().get_supported() == Some(true))
}

/// Plays the clip's sound in a loop, a little ahead of time.
///
/// Times are seconds on the audio context's own clock, and samples count from the start of the first loop.
pub struct Audio {
    context: AudioContext,
    header: AudioHeader,
    fps: Fps,
    frames: u64,
    /// The time at which the clip's first sample was, or would have been, heard. In whole samples.
    anchor: Option<f64>,
    /// One per loop of the clip. The last one is being fed.
    runs: VecDeque<Run>,
    error: Rc<RefCell<Option<String>>>,
    /// When the browser was last asked to go on, in the page's time.
    woken_ms: f64,
}

impl Audio {
    /// Browsers only allow sound after a click or key press, so call this from one.
    pub fn new(header: AudioHeader, fps: Fps, frames: usize) -> Result<Self, JsValue> {
        let options = AudioContextOptions::new();
        options.set_sample_rate(SAMPLE_RATE as f32);
        let context = AudioContext::new_with_context_options(&options)?;
        let _ = context.resume()?; // `is_running` tells when it worked
        Ok(Self {
            context,
            header,
            fps,
            frames: frames as u64,
            anchor: None,
            runs: VecDeque::new(),
            error: Rc::default(),
            woken_ms: 0.0,
        })
    }

    pub fn is_running(&self) -> bool {
        self.context.state() == AudioContextState::Running
    }

    /// Asks for the sound back after the system took it, as phones do for a call or a page in the background.
    pub fn wake(&mut self, now_ms: f64) {
        if now_ms - self.woken_ms < 1000.0 {
            return;
        }
        self.woken_ms = now_ms;
        if let Ok(resumed) = self.context.resume() {
            // It may be refused, for example during a call. Then the next try comes in a second.
            wasm_bindgen_futures::spawn_local(async move {
                let _ = JsFuture::from(resumed).await;
            });
        }
    }

    /// Forgets the decoders, so that the next `tick` makes new ones.
    pub fn restart(&mut self) {
        self.silence();
        self.error.take();
    }

    /// The time of the sound that leaves the speakers now, in milliseconds. `now_ms` is `performance.now()`.
    pub fn heard_ms(&self, now_ms: f64) -> f64 {
        let current = self.context.current_time() * 1000.0;
        let number = |of: &JsValue, name: &str| Reflect::get(of, &name.into()).ok().and_then(|v| v.as_f64());
        let stamp = Reflect::get(&self.context, &"getOutputTimestamp".into())
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok()?.call0(&self.context).ok());
        let heard = stamp.and_then(|s| {
            let (sound, page) = (number(&s, "contextTime")?, number(&s, "performanceTime")?);
            (sound > 0.0 && page > 0.0).then_some(sound * 1000.0 + now_ms - page)
        });
        // Some browsers give no usable answer, at least at first.
        heard
            .filter(|t| (current - 500.0..=current + 50.0).contains(t))
            .unwrap_or_else(|| {
                let latency = number(&self.context, "outputLatency").or_else(|| number(&self.context, "baseLatency"));
                current - latency.unwrap_or(0.0) * 1000.0
            })
    }

    /// Schedules what comes next. `start_ms` is when the first loop started, or `None` for silence.
    /// `complete` says that no more packets will arrive.
    pub fn tick(&mut self, start_ms: Option<f64>, packets: &[AudioPacket], complete: bool) -> Result<(), JsValue> {
        if let Some(e) = self.error.borrow_mut().take() {
            return Err(format!("sound decoding failed: {e}").into());
        }
        let anchor = start_ms.map(|ms| (ms / 1000.0 * RATE).round());
        if anchor != self.anchor {
            self.silence();
            self.anchor = anchor;
        }
        let Some(anchor) = anchor.filter(|_| !packets.is_empty()) else {
            return Ok(());
        };
        let now = self.context.current_time() * RATE - anchor;
        if self.runs.is_empty() {
            let from = now.max(0.0) as u64;
            let mut turn = from / self.loop_start(1).max(1);
            // Rounding can put the start of a loop one sample off that estimate.
            while self.loop_start(turn + 1) <= from {
                turn += 1;
            }
            self.start_run(turn, from - self.loop_start(turn).min(from), packets, true)?;
        }
        let horizon = now + AHEAD * RATE;
        while let Some(run) = self.runs.back_mut() {
            if run.feed(horizon, packets, complete)? {
                let turn = run.turn + 1;
                self.start_run(turn, 0, packets, false)?;
            } else {
                break;
            }
        }
        while self.runs.len() > 1 && self.runs[0].is_done() {
            self.runs.pop_front();
        }
        Ok(())
    }

    /// The first sample of a loop. Loops may not last a whole number of samples, so errors must not add up.
    fn loop_start(&self, turn: u64) -> u64 {
        let (num, den) = (self.fps.num() as u128, self.fps.den() as u128);
        ((turn as u128 * self.frames as u128 * SAMPLE_RATE as u128 * den + num / 2) / num) as u64
    }

    fn start_run(&mut self, turn: u64, from: u64, packets: &[AudioPacket], fade: bool) -> Result<(), JsValue> {
        let (base, end) = (self.loop_start(turn), self.loop_start(turn + 1));
        let skip = self.header.pre_skip as u64;
        let first = (from + skip).saturating_sub(WARM_UP);
        let next = packets.partition_point(|p| p.end() <= first).min(packets.len() - 1);
        let gain = GainNode::new(&self.context)?;
        gain.connect_with_audio_node(&self.context.destination())?;
        let output = Output {
            context: self.context.clone(),
            gain: gain.clone(),
            channels: self.header.channels as u32,
            place: self.anchor.unwrap_or(0.0) + base as f64 - skip as f64,
            audible: from + skip..end - base + skip,
            next: Rc::new(Cell::new(packets[next].start)),
            fade: Cell::new(fade),
        };
        let received = output.next.clone();
        let error = self.error.clone();
        let failed = error.clone();
        let on_data = Closure::new(move |data: AudioData| {
            if let Err(e) = output.schedule(&data) {
                failed.borrow_mut().get_or_insert(format!("{e:?}"));
            }
            data.close();
        });
        let on_error = Closure::new(move |e: JsValue| {
            error.borrow_mut().get_or_insert(format!("{e:?}"));
        });
        let init = AudioDecoderInit::new(on_error.as_ref().unchecked_ref(), on_data.as_ref().unchecked_ref());
        let decoder = AudioDecoder::new(&init)?;
        decoder.configure(&config(self.header))?;
        self.runs.push_back(Run {
            decoder,
            turn,
            base,
            skip,
            end: end - base + skip,
            next,
            sent: packets[next].start,
            received,
            ended: false,
            gain,
            _on_data: on_data,
            _on_error: on_error,
        });
        Ok(())
    }

    /// Fades out whatever is scheduled, and forgets it.
    fn silence(&mut self) {
        for run in self.runs.drain(..) {
            let now = self.context.current_time();
            let _ = run.gain.gain().cancel_scheduled_values(now);
            let _ = run.gain.gain().set_target_at_time(0.0, now, FADE / 3.0);
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.silence();
        let _ = self.context.close();
    }
}

/// Decodes one loop of the sound, from any point.
struct Run {
    decoder: AudioDecoder,
    turn: u64,
    /// The loop's first sample.
    base: u64,
    skip: u64,
    /// Where the loop ends in the decoded stream.
    end: u64,
    next: usize,
    /// Positions in the decoded stream.
    sent: u64,
    received: Rc<Cell<u64>>,
    ended: bool,
    gain: GainNode,
    // The browser calls these, so they must live as long as the decoder.
    _on_data: Closure<dyn FnMut(AudioData)>,
    _on_error: Closure<dyn FnMut(JsValue)>,
}

impl Run {
    /// Sends packets up to a moment. Returns true once, when the loop's last one has been sent and it is time for
    /// the next loop.
    fn feed(&mut self, horizon: f64, packets: &[AudioPacket], complete: bool) -> Result<bool, JsValue> {
        while !self.ended && self.sent < self.end && ((self.base + self.sent) as f64) < horizon + self.skip as f64 {
            let Some(p) = packets.get(self.next) else {
                if !complete {
                    return Ok(false); // still downloading
                }
                break; // the sound is shorter than the clip
            };
            let init = EncodedAudioChunkInit::new(&Uint8Array::from(&p.data[..]), 0, EncodedAudioChunkType::Key);
            init.set_timestamp_f64((p.start as f64 * 1e6 / RATE).round());
            self.decoder.decode(&EncodedAudioChunk::new(&init)?)?;
            self.sent = p.end();
            self.next += 1;
        }
        let finished = self.sent >= self.end || (complete && self.next >= packets.len());
        if finished && !self.ended {
            self.ended = true;
            // Hands over what the decoder still holds. It fails if the run is dropped first, which is fine.
            wasm_bindgen_futures::spawn_local({
                let flushed = JsFuture::from(self.decoder.flush());
                async move {
                    let _ = flushed.await;
                }
            });
        }
        // The next loop only starts once its own first samples are close.
        Ok(self.ended && ((self.base + self.end - self.skip) as f64) < horizon)
    }

    fn is_done(&self) -> bool {
        self.ended && self.received.get() >= self.sent
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.decoder.close(); // it may already be closed after an error
    }
}

/// Puts decoded sound in its place.
struct Output {
    context: AudioContext,
    gain: GainNode,
    channels: u32,
    /// Where the decoded stream's first sample belongs, on the context's clock, in samples.
    place: f64,
    /// The part of the stream to play.
    audible: std::ops::Range<u64>,
    /// Position in the stream of the next sample that the decoder returns.
    next: Rc<Cell<u64>>,
    fade: Cell<bool>,
}

impl Output {
    fn schedule(&self, data: &AudioData) -> Result<(), JsValue> {
        let (start, count) = (self.next.get(), data.number_of_frames());
        let end = start + count as u64;
        self.next.set(end);
        // Leave out what lies outside the loop, and what is already too late.
        let late = (self.context.current_time() * RATE - self.place).ceil().max(0.0) as u64;
        let from = start.max(self.audible.start).max(late);
        let to = end.min(self.audible.end);
        if from >= to {
            return Ok(());
        }
        let buffer = self.context.create_buffer(self.channels, count, SAMPLE_RATE as f32)?;
        for channel in 0..self.channels {
            let options = AudioDataCopyToOptions::new(channel.min(data.number_of_channels() - 1));
            options.set_format(AudioSampleFormat::F32Planar);
            let mut samples = vec![0f32; count as usize];
            data.copy_to_with_u8_slice(bytemuck::cast_slice_mut(&mut samples), &options)?;
            buffer.copy_to_channel(&samples, channel as i32)?;
        }
        let when = (self.place + from as f64) / RATE;
        if self.fade.take() {
            self.gain.gain().set_value_at_time(0.0, when)?;
            self.gain.gain().linear_ramp_to_value_at_time(1.0, when + FADE)?;
        }
        let source = self.context.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
        source.connect_with_audio_node(&self.gain)?;
        let (offset, length) = ((from - start) as f64 / RATE, (to - from) as f64 / RATE);
        source.start_with_when_and_grain_offset_and_grain_duration(when, offset, length)
    }
}
