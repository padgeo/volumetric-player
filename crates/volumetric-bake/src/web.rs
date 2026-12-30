//! What web pages use. A panic here ends the whole module, so run it in a worker of its own.

use std::collections::BTreeMap;

use anyhow::Context;
use volumetric_core::{Fps, Packet};
use volumetric_format::{still_video, vp9_codec};
use wasm_bindgen::prelude::*;

use crate::{Baked, Settings, Source, join};

/// A phone's browser has to hold all of it, once here and once in the player.
const MOST_GEOMETRY: usize = 256 << 20;
/// 10 minutes. Counted apart from the geometry, because every frame costs something, even of a tiny model.
const MOST_FRAMES: usize = 10 * 60 * 30;
const BITS: u32 = 14;

fn text(e: impl std::fmt::Display) -> JsValue {
    // With its causes, which `{:#}` joins with colons.
    JsError::new(&format!("{e:#}")).into()
}

fn fps() -> Fps {
    Fps::new(30, 1).expect("30 is a valid rate")
}

/// A GLB model.
#[wasm_bindgen]
pub struct Model {
    source: Source,
    files: BTreeMap<String, Vec<u8>>,
}

#[wasm_bindgen]
impl Model {
    #[wasm_bindgen(constructor)]
    pub fn new(glb: &[u8]) -> Result<Model, JsValue> {
        let source = Source::read(glb).map_err(text)?;
        Ok(Self {
            source,
            files: BTreeMap::new(),
        })
    }

    /// Names of the animations.
    #[wasm_bindgen(getter)]
    pub fn animations(&self) -> Vec<String> {
        self.source.animations().iter().map(|a| a.name.clone()).collect()
    }

    /// How long each animation takes.
    #[wasm_bindgen(getter)]
    pub fn seconds(&self) -> Vec<f32> {
        self.source.animations().iter().map(|a| a.seconds).collect()
    }

    /// Image files that the model needs, as it names them. Give each to `add`.
    #[wasm_bindgen(getter)]
    pub fn files(&self) -> Vec<String> {
        self.source.files().into_iter().map(String::from).collect()
    }

    pub fn add(&mut self, name: String, bytes: Vec<u8>) {
        self.files.insert(name, bytes);
    }

    /// Works out every frame of an animation, or the model at rest. `largest` limits the picture's side.
    pub fn bake(mut self, animation: Option<u32>, largest: u32) -> Result<Frames, JsValue> {
        let animation = animation.map(|a| a as usize);
        if animation.is_some_and(|a| a >= self.source.animations().len()) {
            return Err(text("there is no such animation"));
        }
        let settings = Settings {
            fps: fps(),
            largest: largest as usize,
            most_geometry: MOST_GEOMETRY,
            shorten_to: Some(MOST_FRAMES),
        };
        let files = &mut self.files;
        let baked = self.source.bake(animation, &settings, |name| {
            files.remove(name).with_context(|| format!("{name:?} is missing"))
        });
        let Baked {
            packets,
            whole,
            atlas,
            unlit,
            left_out,
        } = baked.map_err(text)?;
        Ok(Frames {
            side: atlas.side as u32,
            picture: atlas.yuv(),
            seconds: (packets.len() as f64 / fps().as_f64()) as f32,
            whole_seconds: (whole as f64 / fps().as_f64()) as f32,
            packets,
            unlit,
            left_out: left_out.into_iter().map(String::from).collect(),
        })
    }
}

/// A model as frames, which still needs its picture as a video.
#[wasm_bindgen]
pub struct Frames {
    /// Width and height of the picture.
    #[wasm_bindgen(readonly)]
    pub side: u32,
    /// Length of the clip. Shorter than `wholeSeconds` if the animation is too long.
    #[wasm_bindgen(readonly)]
    pub seconds: f32,
    #[wasm_bindgen(readonly, js_name = wholeSeconds)]
    pub whole_seconds: f32,
    picture: Vec<u8>,
    packets: Vec<Packet>,
    unlit: bool,
    left_out: Vec<String>,
}

#[wasm_bindgen]
impl Frames {
    /// The codec to encode the picture with, for WebCodecs.
    #[wasm_bindgen(getter)]
    pub fn codec(&self) -> Result<String, JsValue> {
        vp9_codec(self.side, self.side, fps()).map_err(text)
    }

    /// The picture, as I420 in the colours of BT.709.
    #[wasm_bindgen(js_name = takePicture)]
    pub fn take_picture(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.picture)
    }

    /// Things in the model that a clip cannot show.
    #[wasm_bindgen(getter, js_name = leftOut)]
    pub fn left_out(&self) -> Vec<String> {
        self.left_out.clone()
    }

    /// Makes the clip. `key` is the picture as a VP9 keyframe, and `media` the name for the `.mkv` file.
    pub fn finish(self, key: Vec<u8>, media: &str) -> Result<Files, JsValue> {
        let video = still_video(key, self.side, self.side, self.packets.len(), fps()).map_err(text)?;
        let (gltf, media) = join(self.packets, &video, fps(), self.unlit, Some(BITS), media).map_err(text)?;
        Ok(Files { gltf, media })
    }
}

/// The two files of a clip.
#[wasm_bindgen]
pub struct Files {
    gltf: String,
    media: Vec<u8>,
}

#[wasm_bindgen]
impl Files {
    #[wasm_bindgen(getter)]
    pub fn gltf(&self) -> String {
        self.gltf.clone()
    }

    #[wasm_bindgen(js_name = takeMedia)]
    pub fn take_media(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.media)
    }
}
