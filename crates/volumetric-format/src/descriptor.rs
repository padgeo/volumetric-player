use serde_json::{Value, json};
use volumetric_core::{Fps, HEADER_LEN, Packet};

use crate::{Clip, Context, Error, Result, vp9};

const EXTENSIONS: [&str; 4] = [
    "MPEG_accessor_timed",
    "MPEG_buffer_circular",
    "MPEG_media",
    "MPEG_texture_video",
];
const GEOMETRY_CODEC: &str = "D_VOLUMETRIC/GEOMETRY";
/// How many frames the ring buffers are described as holding.
const RING: u32 = 4;

/// The facts about a clip that its glTF file repeats.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipSummary {
    pub fps: Fps,
    pub frames: usize,
    pub width: u32,
    pub height: u32,
    pub max_vertices: usize,
    pub max_indices: usize,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl ClipSummary {
    pub fn new(clip: &Clip) -> Self {
        let most = |f: fn(&Packet) -> usize| clip.geometry.iter().map(f).max().unwrap_or(0);
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in &clip.geometry {
            let (lo, hi) = p.bounds();
            min = std::array::from_fn(|i| min[i].min(lo[i]));
            max = std::array::from_fn(|i| max[i].max(hi[i]));
        }
        Self {
            fps: clip.fps,
            frames: clip.geometry.len(),
            width: clip.width,
            height: clip.height,
            max_vertices: most(|p| p.positions.len()),
            max_indices: most(|p| p.topology.as_ref().map_or(0, |t| t.indices.len())),
            min,
            max,
        }
    }
}

/// Where a glTF file says the timed data is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaRef {
    /// Relative to the glTF file, and percent-encoded.
    pub uri: String,
    pub video_codec: String,
}

impl MediaRef {
    /// The file name, if the media sits next to the glTF file. `None` for anything that points elsewhere.
    pub fn file_name(&self) -> Option<String> {
        let (mut bytes, mut out) = (self.uri.bytes(), vec![]);
        while let Some(b) = bytes.next() {
            out.push(if b == b'%' {
                let mut digit = || (bytes.next()? as char).to_digit(16);
                (digit()? * 16 + digit()?) as u8
            } else {
                b
            });
        }
        let name = String::from_utf8(out).ok()?;
        (!name.contains(['/', '\\', ':', '\0']) && name != "..").then_some(name)
    }
}

/// Percent-encodes a file name for use in a URI.
fn encode_uri(name: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    name.bytes()
        .map(|b| {
            if plain(b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Writes the glTF file for a clip whose timed data is in `media_file`, next to it.
pub fn describe(media_file: &str, s: &ClipSummary) -> Result<String> {
    let codec = vp9::codec_string(s.width, s.height, s.fps)?;
    // Offsets describe the largest keyframe packet: header, indices, UVs, positions, normals.
    let (v, i) = (s.max_vertices, s.max_indices);
    let sizes = [i * 4, v * 8, v * 12, v * 12];
    let mut offset = HEADER_LEN;
    let mut views: Vec<Value> = vec![];
    for size in sizes {
        views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": size }));
        offset += size;
    }
    let pixels = s.width as usize * s.height as usize;
    views.push(json!({ "buffer": 1, "byteLength": pixels * 4 }));
    // The update rate is a hint. Real timing comes from the Matroska file.
    let timed = json!({ "MPEG_accessor_timed": { "immutable": true, "suggestedUpdateRate": s.fps.as_f64() } });
    let accessor = |view: usize, component: u32, kind: &str, count: usize| json!({ "bufferView": view, "componentType": component, "type": kind, "count": count, "extensions": timed });
    let mut positions = accessor(2, 5126, "VEC3", v);
    positions["min"] = json!(s.min);
    positions["max"] = json!(s.max);
    let mut picture = accessor(4, 5121, "VEC4", pixels);
    picture["normalized"] = json!(true);
    let ring = |track: u32| json!({ "MPEG_buffer_circular": { "count": RING, "media": 0, "tracks": [track] } });

    let gltf = json!({
        "asset": { "version": "2.0", "generator": "volumetric-player" },
        "extensionsUsed": EXTENSIONS,
        "extensionsRequired": EXTENSIONS,
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": "Volumetric clip" }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 2, "NORMAL": 3, "TEXCOORD_0": 1 }, "indices": 0, "material": 0
        }] }],
        "materials": [{
            "doubleSided": true,
            "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 }, "metallicFactor": 0.0, "roughnessFactor": 1.0 }
        }],
        "textures": [{ "extensions": { "MPEG_texture_video": {
            "accessor": 4, "width": s.width, "height": s.height, "format": "RGBA"
        } } }],
        "accessors": [
            accessor(0, 5125, "SCALAR", i), accessor(1, 5126, "VEC2", v), positions, accessor(3, 5126, "VEC3", v), picture
        ],
        "bufferViews": views,
        "buffers": [
            { "byteLength": offset, "extensions": ring(1) },
            { "byteLength": pixels * 4, "extensions": ring(0) }
        ],
        "extensions": { "MPEG_media": { "media": [{
            "name": "clip",
            "loop": true,
            "alternatives": [{
                "uri": encode_uri(media_file),
                "mimeType": "video/matroska",
                "tracks": [
                    { "track": "#track=1", "codecs": codec },
                    { "track": "#track=3", "codecs": GEOMETRY_CODEC }
                ]
            }]
        }] } }
    });
    serde_json::to_string_pretty(&gltf).context("cannot write the glTF file")
}

/// Finds the timed data named by an untrusted glTF file.
pub fn parse_descriptor(text: &str) -> Result<MediaRef> {
    let gltf: Value = serde_json::from_str(text).context("this is not a glTF file")?;
    if gltf["asset"]["version"] != "2.0" {
        return Err(Error::new("this is not a glTF 2.0 file"));
    }
    let required = gltf["extensionsRequired"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if let Some(e) = required.iter().find(|e| !EXTENSIONS.iter().any(|known| *e == known)) {
        return Err(Error::new(format!("the glTF file needs an unsupported extension: {e}")));
    }
    let source = &gltf["extensions"]["MPEG_media"]["media"][0]["alternatives"][0];
    let uri = source["uri"].as_str().filter(|u| !u.is_empty());
    let uri = uri.ok_or_else(|| Error::new("the glTF file does not name any timed media"))?;
    let codecs = source["tracks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|t| t["codecs"].as_str());
    let codecs: Vec<&str> = codecs.collect();
    let video = codecs.iter().find(|c| c.starts_with("vp09."));
    match (video, codecs.contains(&GEOMETRY_CODEC)) {
        (Some(video), true) => Ok(MediaRef {
            uri: uri.into(),
            video_codec: video.to_string(),
        }),
        _ => Err(Error::new(
            "the glTF file does not list a VP9 video track and a geometry track",
        )),
    }
}
