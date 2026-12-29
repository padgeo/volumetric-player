use volumetric_core::Packet;
use volumetric_format::{ClipHeader, ClipReader, MediaRef, parse_descriptor, read_described_clip};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

use crate::{
    audio::{self, Audio},
    buffering::{Buffering, Progress},
    clock::Clock,
    decoder::{AHEAD, Decoder, Picture},
    renderer::Renderer,
};

fn text(e: impl std::fmt::Display) -> JsValue {
    e.to_string().into()
}

/// The page's clock, as `requestAnimationFrame` also uses it.
fn performance_now() -> f64 {
    web_sys::window().and_then(|w| w.performance()).map_or(0.0, |p| p.now())
}

#[wasm_bindgen(start)]
fn start() {
    console_error_panic_hook::set_once();
}

/// The address of the timed data that a glTF file refers to, relative to that file.
#[wasm_bindgen(js_name = mediaUri)]
pub fn media_uri(gltf: &str) -> Result<String, JsValue> {
    Ok(parse_descriptor(gltf).map_err(text)?.uri)
}

/// A clip whose first bytes are arriving. Once `ready`, give it to `Player.load`.
#[wasm_bindgen]
pub struct ClipStream {
    descriptor: MediaRef,
    reader: ClipReader,
    /// When the first bytes arrived.
    since: Option<f64>,
}

#[wasm_bindgen]
impl ClipStream {
    /// Takes the text of the `.gltf` file.
    #[wasm_bindgen(constructor)]
    pub fn new(gltf: &str) -> Result<ClipStream, JsValue> {
        let descriptor = parse_descriptor(gltf).map_err(text)?;
        Ok(Self {
            reader: ClipReader::expecting(descriptor.extent),
            descriptor,
            since: None,
        })
    }

    /// Takes the next bytes of the `.mkv` file. `now_ms` is `performance.now()`.
    pub fn push(&mut self, bytes: &[u8], now_ms: f64) -> Result<(), JsValue> {
        self.since.get_or_insert(now_ms);
        self.reader.push(bytes).map_err(text)
    }

    /// Whether the start of the file, which describes the clip, has arrived.
    #[wasm_bindgen(getter)]
    pub fn ready(&self) -> bool {
        self.reader.header().is_some()
    }
}

/// A canvas that a player can draw on, from `Player.makeScreen`.
#[wasm_bindgen]
pub struct Screen(Renderer);

/// A decoder that fails again within this time has a real problem.
const RETRY_MS: f64 = 5000.0;

/// Whether to try again after a failure at `now_ms`. Remembers it in `last`.
fn may_retry(last: &mut Option<f64>, now_ms: f64) -> bool {
    last.replace(now_ms).is_none_or(|before| now_ms - before > RETRY_MS)
}

/// Plays one clip on one canvas, in a loop. Call `tick` once per screen refresh.
#[wasm_bindgen]
pub struct Player {
    clip: ClipReader,
    header: ClipHeader,
    descriptor: MediaRef,
    buffering: Buffering,
    /// The same geometry from an uncompressed copy of the clip, to compare with.
    original: Option<Vec<Packet>>,
    use_original: bool,
    clock: Clock,
    decoder: Decoder,
    renderer: Renderer,
    /// Position of the picture on screen. It keeps counting up when the clip loops, and after every seek.
    shown: Option<u64>,
    /// Position to show next.
    next: u64,
    /// The first picture, or the target of a seek. It is shown as soon as it is there, even while paused.
    pending: Option<u64>,
    /// A seek that came while another one was still busy.
    queued: Option<u32>,
    audio: Option<Audio>,
    sound_supported: bool,
    /// The clock runs on the sound's time instead of the page's.
    on_sound_time: bool,
    /// The keyframe whose triangles and UVs are on the GPU.
    topology: Option<u32>,
    paused: bool,
    redraw: bool,
    /// The mesh on the GPU is not the one to show any more.
    reload: bool,
    /// When the decoders last failed.
    video_failed: Option<f64>,
    sound_failed: Option<f64>,
}

#[wasm_bindgen]
impl Player {
    /// Takes over a `ready` stream. Give the rest of the file to `push`, then call `finish`.
    /// `backend` is `auto`, `webgpu` or `webgl`.
    pub async fn load(canvas: HtmlCanvasElement, stream: ClipStream, backend: String) -> Result<Player, JsValue> {
        let ClipStream {
            descriptor,
            reader: clip,
            since,
        } = stream;
        let header = *clip.header().ok_or("the start of the clip has not arrived yet")?;
        let size = [header.width, header.height];
        let mut renderer = Renderer::new(canvas, &backend, &descriptor.extent).await?;
        renderer.lit = !descriptor.unlit;
        // Chrome on Linux converts colours wrongly when it copies hardware-decoded video into WebGL.
        let prefer_software = renderer.backend == wgpu::Backend::Gl;
        let decoder = Decoder::new(&descriptor.video_codec, size, header.fps, prefer_software).await?;
        let sound_supported = match header.audio {
            Some(sound) => audio::is_supported(sound).await,
            None => false,
        };
        Ok(Self {
            clip,
            header,
            descriptor,
            buffering: Buffering::new(since.unwrap_or(0.0)),
            original: None,
            use_original: false,
            clock: Clock::new(header.fps),
            decoder,
            renderer,
            shown: None,
            next: 0,
            pending: Some(0),
            queued: None,
            audio: None,
            sound_supported,
            on_sound_time: false,
            topology: None,
            paused: false,
            redraw: false,
            reload: false,
            video_failed: None,
            sound_failed: None,
        })
    }

    /// Whether the graphics are gone, as can happen on phones while the page is in the background. With WebGL,
    /// listen for `webglcontextlost` on the canvas instead. Then call `makeScreen` with a new canvas.
    #[wasm_bindgen(getter)]
    pub fn lost(&self) -> bool {
        self.renderer.is_lost()
    }

    /// Prepares another canvas for `setScreen`. The player can be used meanwhile.
    #[wasm_bindgen(js_name = makeScreen, unchecked_return_type = "Promise<Screen>")]
    pub fn make_screen(&self, canvas: HtmlCanvasElement, backend: String) -> js_sys::Promise {
        let extent = self.descriptor.extent;
        wasm_bindgen_futures::future_to_promise(async move {
            Ok(Screen(Renderer::new(canvas, &backend, &extent).await?).into())
        })
    }

    /// Carries on with another canvas, on the same frame and from the same side.
    #[wasm_bindgen(js_name = setScreen)]
    pub fn set_screen(&mut self, screen: Screen) -> Result<(), JsValue> {
        let mut renderer = screen.0;
        renderer.take_view(&self.renderer);
        self.renderer = renderer;
        self.topology = None;
        self.show_again()
    }

    /// Takes the next bytes of the `.mkv` file.
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.clip.push(bytes).map_err(text)
    }

    /// Call when the download has ended. Fails if anything is missing.
    pub fn finish(&self) -> Result<(), JsValue> {
        self.clip.finish().map_err(text)
    }

    /// Size of the whole `.mkv` file in bytes.
    #[wasm_bindgen(getter)]
    pub fn size(&self) -> f64 {
        self.header.bytes as f64
    }

    /// How much of it has arrived, from 0 to 1.
    #[wasm_bindgen(getter)]
    pub fn downloaded(&self) -> f64 {
        self.clip.bytes_received() as f64 / self.header.bytes as f64
    }

    /// Whether playback, or a seek, is waiting for the download.
    #[wasm_bindgen(getter)]
    pub fn buffering(&self) -> bool {
        let seek_waits = self
            .pending
            .is_some_and(|p| self.frame_at(p) as usize >= self.clip.frames_ready());
        seek_waits || (!self.paused && self.buffering.is_waiting())
    }

    /// Frames from the start that have arrived.
    #[wasm_bindgen(getter, js_name = framesReady)]
    pub fn frames_ready(&self) -> u32 {
        self.clip.frames_ready() as u32
    }

    /// Goes to a frame, and carries on playing from there unless paused. While dragging a timeline, call this as
    /// often as you like: only the latest target counts.
    pub fn seek(&mut self, frame: u32) -> Result<(), JsValue> {
        let frame = frame.min(self.header.frames as u32 - 1);
        // Let a seek that is nearly there finish. Otherwise nothing would show until the dragging stops.
        let busy = self
            .pending
            .is_some_and(|p| (self.frame_at(p) as usize) < self.clip.frames_ready());
        if busy {
            self.queued = Some(frame);
            return Ok(());
        }
        self.start_seek(frame)
    }

    fn start_seek(&mut self, frame: u32) -> Result<(), JsValue> {
        let frames = self.header.frames as u64;
        // The decoder works ahead, so near the end of the clip it is already in the next turn.
        let turn = self.next.max(self.decoder.sent()) / frames + 1;
        let arrived = &self.clip.video()[..self.clip.frames_ready().min(frame as usize + 1)];
        let key = arrived.iter().rposition(|p| p.key).unwrap_or(0) as u64;
        let position = turn * frames + frame as u64;
        self.decoder.seek(turn * frames + key, position)?;
        self.clock.stop();
        self.next = position;
        self.pending = Some(position);
        Ok(())
    }

    /// Decodes the frame on screen, or the one on its way there, once more.
    fn show_again(&mut self) -> Result<(), JsValue> {
        let coming = self.pending.or(self.shown).map(|p| self.frame_at(p));
        let frame = self.queued.take().or(coming).unwrap_or(0);
        self.start_seek(frame)
    }

    /// Whether the picture on screen is not yet the one that was asked for.
    #[wasm_bindgen(getter)]
    pub fn seeking(&self) -> bool {
        self.pending.is_some() || self.queued.is_some()
    }

    /// Whether the clip has sound that this browser can play.
    #[wasm_bindgen(getter, js_name = hasSound)]
    pub fn has_sound(&self) -> bool {
        self.sound_supported
    }

    /// Whether sound is on. It starts off, because browsers only allow sound after a click or key press.
    #[wasm_bindgen(getter)]
    pub fn sound(&self) -> bool {
        self.audio.is_some()
    }

    /// Set this while handling a click or key press.
    #[wasm_bindgen(setter)]
    pub fn set_sound(&mut self, on: bool) -> Result<(), JsValue> {
        if on == self.audio.is_some() {
            return Ok(());
        }
        let now = performance_now();
        self.leave_sound_time(now);
        self.audio = match self.header.audio.filter(|_| on && self.sound_supported) {
            Some(sound) => Some(Audio::new(sound, self.header.fps, self.header.frames)?),
            None => None,
        };
        Ok(())
    }

    /// Adds the geometry of an uncompressed copy of this clip. Set `original` to show it.
    #[wasm_bindgen(js_name = addOriginal)]
    pub fn add_original(&mut self, gltf: &str, media: &[u8]) -> Result<(), JsValue> {
        let extent = parse_descriptor(gltf).map_err(text)?.extent;
        let (clip, s) = read_described_clip(media, extent).map_err(text)?;
        let ours = &self.descriptor.extent;
        // The GPU buffers were made for the first clip, so the copy must fit in them.
        if (s.fps, s.frames) != (self.header.fps, self.header.frames)
            || s.extent.max_vertices > ours.max_vertices
            || s.extent.max_indices > ours.max_indices
        {
            return Err("this is not a copy of the same clip".into());
        }
        self.original = Some(clip.geometry);
        Ok(())
    }

    /// Whether the uncompressed geometry is shown.
    #[wasm_bindgen(getter)]
    pub fn original(&self) -> bool {
        self.use_original
    }

    /// Has no effect before `addOriginal`.
    #[wasm_bindgen(setter)]
    pub fn set_original(&mut self, original: bool) {
        self.use_original = original && self.original.is_some();
        self.topology = None;
        self.reload = true;
    }

    /// Shows the picture that is due at `now_ms`, with its own mesh. Returns whether anything was drawn.
    pub fn tick(&mut self, now_ms: f64) -> Result<bool, JsValue> {
        if let Some(failure) = self.decoder.failure() {
            if !failure.reclaimed && !may_retry(&mut self.video_failed, now_ms) {
                return Err(format!("video decoding failed: {}", failure.message).into());
            }
            self.decoder.restart()?;
            self.show_again()?;
        }
        // Only frames whose mesh has arrived too, so a decoded picture can always be shown.
        let ready = self.clip.frames_ready();
        self.decoder.feed(&self.clip.video()[..ready], self.header.frames)?;
        let time = self.time(now_ms);
        let drawn = match self.pending {
            Some(position) => self.show_pending(position, now_ms)?,
            None => !self.paused && self.advance(now_ms, time)?,
        };
        self.play_sound(now_ms);
        if drawn {
            self.redraw = false;
            return Ok(true);
        }
        if let Some(frame) = self.frame().filter(|_| self.reload) {
            self.show_mesh(frame)?;
            self.redraw = true;
        }
        if self.redraw && self.shown.is_some() {
            self.redraw = false;
            self.renderer.draw()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Moves to the picture that is due, if there is a new one.
    /// `now_ms` is the page's time, and `time` that of the clock.
    fn advance(&mut self, now_ms: f64, time: f64) -> Result<bool, JsValue> {
        let next = self.next;
        let progress = self.progress(next);
        if !self.buffering.may_play(now_ms, progress) {
            return Ok(false);
        }
        if !self.clock.is_running() {
            // Start, or carry on after a pause, once there is a picture to show.
            if self.decoder.next_position().is_none() {
                return Ok(false);
            }
            self.clock.anchor(time, next);
        }
        let Some(due) = self.clock.due(time) else {
            return Ok(false);
        };
        // After a long gap, such as a hidden tab, carry on from where we were instead of racing ahead.
        let most_skipped = self.header.fps.as_f64() as u64 / 4;
        let due = if due > next + most_skipped {
            self.clock.anchor(time, next);
            next
        } else {
            due
        };
        let Some(picture) = self.decoder.take_due(due) else {
            if due >= next {
                // The decoder is late, so wait for it. With sound, leave out pictures instead of stopping the sound.
                if !self.on_sound_time {
                    self.clock.anchor(time, next);
                }
                // Unless too little has arrived. A decoder may hold back its last few pictures until it gets more.
                if progress.ready < progress.next + AHEAD {
                    self.buffering.run_out(now_ms, progress);
                    if self.buffering.is_waiting() {
                        self.clock.stop();
                    }
                }
            }
            return Ok(false);
        };

        self.show(picture)
    }

    /// Shows the first picture or the target of a seek, once it is there.
    fn show_pending(&mut self, position: u64, now_ms: f64) -> Result<bool, JsValue> {
        let progress = self.progress(position);
        if progress.ready <= progress.next {
            self.buffering.run_out(now_ms, progress);
        }
        let Some(picture) = self.decoder.take_due(position) else {
            return Ok(false);
        };
        self.pending = None;
        let drawn = self.show(picture)?;
        if let Some(frame) = self.queued.take() {
            self.start_seek(frame)?;
        }
        Ok(drawn)
    }

    fn frame_at(&self, position: u64) -> u32 {
        (position % self.header.frames as u64) as u32
    }

    /// The time that the clock uses: that of the sound while there is some, or else the page's.
    fn time(&mut self, now_ms: f64) -> f64 {
        if let Some(audio) = self.audio.as_mut().filter(|a| !a.is_running()) {
            audio.wake(now_ms);
        }
        let Some(audio) = self.audio.as_ref().filter(|a| a.is_running()) else {
            self.leave_sound_time(now_ms);
            return now_ms;
        };
        let heard = audio.heard_ms(now_ms);
        if !self.on_sound_time {
            self.clock.shift(heard - now_ms);
            self.on_sound_time = true;
        }
        heard
    }

    fn leave_sound_time(&mut self, now_ms: f64) {
        if let Some(audio) = self.audio.as_ref().filter(|_| self.on_sound_time) {
            self.clock.shift(now_ms - audio.heard_ms(now_ms));
        }
        self.on_sound_time = false;
    }

    /// Keeps the sound going. If it fails, the clip carries on without it.
    fn play_sound(&mut self, now_ms: f64) {
        let start = self.clock.start_ms().filter(|_| self.on_sound_time);
        let complete = self.clip.frames_ready() == self.header.frames;
        let Some(audio) = &mut self.audio else {
            return;
        };
        if let Err(e) = audio.tick(start, self.clip.audio(), complete) {
            if may_retry(&mut self.sound_failed, now_ms) {
                return audio.restart();
            }
            web_sys::console::warn_2(&"The sound was turned off:".into(), &e);
            self.leave_sound_time(now_ms);
            self.audio = None;
            self.sound_supported = false;
        }
    }

    fn progress(&self, next: u64) -> Progress {
        let (frames, ready) = (self.header.frames, self.clip.frames_ready());
        Progress {
            received: self.clip.bytes_received(),
            bytes: self.header.bytes,
            next: (next % frames as u64) as usize,
            ready,
            frames,
            fps: self.fps(),
        }
    }

    /// Draws a picture with the mesh of the same frame.
    fn show(&mut self, picture: Picture) -> Result<bool, JsValue> {
        let size = (picture.frame.display_width(), picture.frame.display_height());
        if size != (self.header.width, self.header.height) {
            return Err("its pictures do not have the size that the file says".into());
        }
        self.show_mesh(self.frame_at(picture.position))?;
        self.renderer.set_picture(&picture.frame);
        self.shown = Some(picture.position);
        self.next = picture.position + 1;
        // Draw now: `picture` closes at the end of this function, and must not close before that.
        self.renderer.draw()?;
        Ok(true)
    }

    /// Puts a frame's mesh on the GPU.
    fn show_mesh(&mut self, frame: u32) -> Result<(), JsValue> {
        let geometry = match &self.original {
            Some(original) if self.use_original => original,
            _ => self.clip.geometry(),
        };
        let mesh = &geometry[frame as usize];
        if self.topology != Some(mesh.keyframe) {
            // The reader has checked that this is a keyframe.
            let key = geometry[mesh.keyframe as usize]
                .topology
                .as_ref()
                .ok_or("missing keyframe")?;
            self.renderer.set_topology(key);
            self.topology = Some(mesh.keyframe);
        }
        self.renderer.set_shape(mesh);
        self.reload = false;
        Ok(())
    }

    /// Call after changing the canvas's width or height.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.renderer.resize(width, height);
        self.redraw = true;
    }

    /// Moves the camera around the clip, in radians. Positive values move it right and up.
    pub fn orbit(&mut self, right: f32, up: f32) {
        self.renderer.camera.orbit(right, up);
        self.redraw = true;
    }

    /// Magnifies by a factor, within limits.
    pub fn zoom(&mut self, factor: f32) {
        self.renderer.camera.zoom(factor);
        self.redraw = true;
    }

    #[wasm_bindgen(js_name = resetView)]
    pub fn reset_view(&mut self) {
        self.renderer.camera.reset();
        self.redraw = true;
    }

    /// Whether the player lights the clip. Starts as the clip's own file asks.
    #[wasm_bindgen(getter)]
    pub fn lit(&self) -> bool {
        self.renderer.lit
    }

    #[wasm_bindgen(setter)]
    pub fn set_lit(&mut self, lit: bool) {
        self.renderer.lit = lit;
        self.redraw = true;
    }

    pub fn play(&mut self) {
        self.paused = false;
    }

    pub fn pause(&mut self) {
        self.paused = true;
        self.clock.stop();
    }

    #[wasm_bindgen(getter)]
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Frame number on screen, if any.
    #[wasm_bindgen(getter)]
    pub fn frame(&self) -> Option<u32> {
        self.shown.map(|p| self.frame_at(p))
    }

    #[wasm_bindgen(getter, js_name = frameCount)]
    pub fn frame_count(&self) -> u32 {
        self.header.frames as u32
    }

    #[wasm_bindgen(getter)]
    pub fn fps(&self) -> f64 {
        self.header.fps.as_f64()
    }

    /// `webgpu` or `webgl`.
    #[wasm_bindgen(getter)]
    pub fn backend(&self) -> String {
        if self.renderer.backend == wgpu::Backend::Gl {
            "webgl"
        } else {
            "webgpu"
        }
        .into()
    }

    /// Where a point of the scene appears on the canvas, from (0, 0) at the top left to (1, 1).
    pub fn project(&self, x: f32, y: f32, z: f32) -> Vec<f32> {
        self.renderer.camera.project([x, y, z]).to_vec()
    }
}
