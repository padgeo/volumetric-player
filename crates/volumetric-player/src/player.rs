use volumetric_core::Packet;
use volumetric_format::{ClipSummary, parse_descriptor, read_clip};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

use crate::{clock::Clock, decoder::Decoder, renderer::Renderer};

fn text(e: impl std::fmt::Display) -> JsValue {
    e.to_string().into()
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

/// Plays one clip on one canvas, in a loop. Call `tick` once per screen refresh.
#[wasm_bindgen]
pub struct Player {
    geometry: Vec<Packet>,
    summary: ClipSummary,
    clock: Clock,
    decoder: Decoder,
    renderer: Renderer,
    /// Position of the picture on screen. It keeps counting up when the clip loops.
    shown: Option<u64>,
    /// The keyframe whose triangles and UVs are on the GPU.
    topology: Option<u32>,
    paused: bool,
    redraw: bool,
}

#[wasm_bindgen]
impl Player {
    /// Takes the text of the `.gltf` file and the bytes of the `.mkv` file it names.
    /// `backend` is `auto`, `webgpu` or `webgl`.
    pub async fn load(
        canvas: HtmlCanvasElement,
        gltf: String,
        media: Vec<u8>,
        backend: String,
    ) -> Result<Player, JsValue> {
        let descriptor = parse_descriptor(&gltf).map_err(text)?;
        let clip = read_clip(&media).map_err(text)?;
        drop(media);
        let summary = ClipSummary::new(&clip);
        let size = [clip.width, clip.height];
        let renderer = Renderer::new(canvas, &backend, &summary).await?;
        // Chrome on Linux converts colours wrongly when it copies hardware-decoded video into WebGL.
        let prefer_software = renderer.backend == wgpu::Backend::Gl;
        let decoder = Decoder::new(&descriptor.video_codec, size, clip.fps, clip.video, prefer_software).await?;
        Ok(Self {
            geometry: clip.geometry,
            clock: Clock::new(clip.fps),
            summary,
            decoder,
            renderer,
            shown: None,
            topology: None,
            paused: false,
            redraw: false,
        })
    }

    /// Shows the picture that is due at `now_ms`, with its own mesh. Returns whether anything was drawn.
    pub fn tick(&mut self, now_ms: f64) -> Result<bool, JsValue> {
        self.decoder.feed()?;
        if !self.paused && self.advance(now_ms)? {
            self.redraw = false;
            return Ok(true);
        }
        if self.redraw && self.shown.is_some() {
            self.redraw = false;
            self.renderer.draw()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Moves to the picture that is due, if there is a new one.
    fn advance(&mut self, now_ms: f64) -> Result<bool, JsValue> {
        let next = self.shown.map_or(0, |p| p + 1);
        if !self.clock.is_running() {
            // Start, or carry on after a pause, once there is a picture to show.
            if self.decoder.next_position().is_none() {
                return Ok(false);
            }
            self.clock.anchor(now_ms, next);
        }
        let Some(due) = self.clock.due(now_ms) else {
            return Ok(false);
        };
        // After a long gap, such as a hidden tab, carry on from where we were instead of racing ahead.
        let most_skipped = self.summary.fps.as_f64() as u64 / 4;
        let due = if due > next + most_skipped {
            self.clock.anchor(now_ms, next);
            next
        } else {
            due
        };
        let Some(picture) = self.decoder.take_due(due) else {
            if due >= next {
                self.clock.anchor(now_ms, next); // the decoder is late, so wait for it
            }
            return Ok(false);
        };

        let frame = picture.position % self.geometry.len() as u64;
        let mesh = &self.geometry[frame as usize];
        if self.topology != Some(mesh.keyframe) {
            // `read_clip` has checked that this is a keyframe.
            let key = self.geometry[mesh.keyframe as usize]
                .topology
                .as_ref()
                .ok_or("missing keyframe")?;
            self.renderer.set_topology(key);
            self.topology = Some(mesh.keyframe);
        }
        self.renderer.set_positions(mesh);
        self.renderer.set_picture(&picture.frame);
        self.shown = Some(picture.position);
        // Draw now: `picture` closes at the end of this function, and must not close before that.
        self.renderer.draw()?;
        Ok(true)
    }

    /// Call after changing the canvas's width or height.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.renderer.resize(width, height);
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
        self.shown.map(|p| (p % self.geometry.len() as u64) as u32)
    }

    #[wasm_bindgen(getter, js_name = frameCount)]
    pub fn frame_count(&self) -> u32 {
        self.geometry.len() as u32
    }

    #[wasm_bindgen(getter)]
    pub fn fps(&self) -> f64 {
        self.summary.fps.as_f64()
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
        self.renderer.camera().project([x, y, z]).to_vec()
    }
}
