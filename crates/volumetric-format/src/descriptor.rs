use serde_json::{Value, json};
use volumetric_core::{Fps, HEADER_LEN, MAX_INDICES, MAX_VERTICES, Packet};

use crate::{
    AudioHeader, Clip, Context, Error, Result,
    matroska::{GEOMETRY_CODEC, check_side},
    vp9,
};

const EXTENSIONS: [&str; 4] = [
    "MPEG_accessor_timed",
    "MPEG_buffer_circular",
    "MPEG_media",
    "MPEG_texture_video",
];
/// Khronos's extension for surfaces that are shown as they are, such as captures with the light already in them.
const UNLIT: &str = "KHR_materials_unlit";
/// Our note on the mesh, about the farthest point from the middle of the bounding box.
const RADIUS: &str = "boundingRadius";
/// How many frames the ring buffers are described as holding.
const RING: u32 = 4;

/// How large anything in a clip gets. The glTF file repeats this, so a player can prepare before the media arrives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    pub width: u32,
    pub height: u32,
    pub max_vertices: usize,
    pub max_indices: usize,
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Distance from the middle of that box to the farthest point of any frame.
    pub radius: f32,
}

impl Extent {
    /// Whether a mesh stays within these limits.
    pub fn holds(&self, p: &Packet) -> bool {
        let (min, max) = p.bounds();
        p.positions.len() <= self.max_vertices
            && p.topology.as_ref().map_or(0, |t| t.indices.len()) <= self.max_indices
            && (0..3).all(|i| min[i] >= self.min[i] && max[i] <= self.max[i])
    }

    /// Distance from the middle of the box to its corners.
    fn half_diagonal(&self) -> f32 {
        let side = |i: usize| (self.max[i] - self.min[i]) / 2.0;
        (0..3).map(|i| side(i).powi(2)).sum::<f32>().sqrt()
    }
}

/// The facts about a clip that its glTF file repeats.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipSummary {
    pub fps: Fps,
    pub frames: usize,
    pub audio: Option<AudioHeader>,
    pub extent: Extent,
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
        let distance = |p: &[f32; 3]| {
            (0..3)
                .map(|i| (p[i] - (min[i] + max[i]) / 2.0).powi(2))
                .sum::<f32>()
                .sqrt()
        };
        let points = clip.geometry.iter().flat_map(|p| &p.positions);
        Self {
            fps: clip.fps,
            frames: clip.geometry.len(),
            audio: clip.audio_header,
            extent: Extent {
                width: clip.width,
                height: clip.height,
                max_vertices: most(|p| p.positions.len()),
                max_indices: most(|p| p.topology.as_ref().map_or(0, |t| t.indices.len())),
                min,
                max,
                radius: points.map(distance).fold(0.0, f32::max),
            },
        }
    }
}

/// Where a glTF file says the timed data is.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaRef {
    /// Relative to the glTF file, and percent-encoded.
    pub uri: String,
    pub video_codec: String,
    /// Show the picture as it is, without adding light.
    pub unlit: bool,
    pub extent: Extent,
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
pub fn describe(media_file: &str, s: &ClipSummary, unlit: bool) -> Result<String> {
    let e = &s.extent;
    let codec = vp9::codec_string(e.width, e.height, s.fps)?;
    // Offsets describe the largest keyframe packet: header, indices, UVs, positions, normals.
    let (v, i) = (e.max_vertices, e.max_indices);
    let sizes = [i * 4, v * 8, v * 12, v * 12];
    let mut offset = HEADER_LEN;
    let mut views: Vec<Value> = vec![];
    for size in sizes {
        views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": size }));
        offset += size;
    }
    let pixels = e.width as usize * e.height as usize;
    views.push(json!({ "buffer": 1, "byteLength": pixels * 4 }));
    // The update rate is a hint. Real timing comes from the Matroska file.
    let timed = json!({ "MPEG_accessor_timed": { "immutable": true, "suggestedUpdateRate": s.fps.as_f64() } });
    let accessor = |view: usize, component: u32, kind: &str, count: usize| json!({ "bufferView": view, "componentType": component, "type": kind, "count": count, "extensions": timed });
    let mut positions = accessor(2, 5126, "VEC3", v);
    positions["min"] = json!(e.min);
    positions["max"] = json!(e.max);
    let mut picture = accessor(4, 5121, "VEC4", pixels);
    picture["normalized"] = json!(true);
    let ring = |track: u32| json!({ "MPEG_buffer_circular": { "count": RING, "media": 0, "tracks": [track] } });

    let mut gltf = json!({
        "asset": { "version": "2.0", "generator": "volumetric-player" },
        "extensionsUsed": EXTENSIONS,
        "extensionsRequired": EXTENSIONS,
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": "Volumetric clip" }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 2, "NORMAL": 3, "TEXCOORD_0": 1 }, "indices": 0, "material": 0
        }], "extras": { RADIUS: e.radius } }],
        "materials": [{
            "doubleSided": true,
            "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 }, "metallicFactor": 0.0, "roughnessFactor": 1.0 }
        }],
        "textures": [{ "extensions": { "MPEG_texture_video": {
            "accessor": 4, "width": e.width, "height": e.height, "format": "RGBA"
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
    if s.audio.is_some() {
        let tracks = &mut gltf["extensions"]["MPEG_media"]["media"][0]["alternatives"][0]["tracks"];
        let sound = json!({ "track": "#track=2", "codecs": "opus" });
        tracks.as_array_mut().expect("this is a list").insert(1, sound);
    }
    if unlit {
        gltf["materials"][0]["extensions"] = json!({ UNLIT: {} });
        // Used but not required: players without it still show the clip, only with light added.
        gltf["extensionsUsed"]
            .as_array_mut()
            .expect("this is a list")
            .push(json!(UNLIT));
    }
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
    if let Some(e) = required
        .iter()
        .find(|e| *e != UNLIT && !EXTENSIONS.iter().any(|known| *e == known))
    {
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
            extent: extent(&gltf).ok_or_else(|| Error::new("the glTF file does not say how large the clip is"))?,
            unlit: gltf["materials"][0]["extensions"][UNLIT].is_object(),
            uri: uri.into(),
            video_codec: video.to_string(),
        }),
        _ => Err(Error::new(
            "the glTF file does not list a VP9 video track and a geometry track",
        )),
    }
}

/// The clip's limits, from where `describe` puts them. `None` if any is missing or unusable.
fn extent(gltf: &Value) -> Option<Extent> {
    let mesh = &gltf["meshes"][0];
    let primitive = &mesh["primitives"][0];
    let accessor = |n: &Value| gltf["accessors"].get(n.as_u64()? as usize);
    let count = |a: &Value, most: usize| a["count"].as_u64().filter(|n| (1..=most as u64).contains(n));
    let number = |v: &Value| v.as_f64().map(|x| x as f32).filter(|x| x.is_finite());
    let point = |v: &Value| Some([number(&v[0])?, number(&v[1])?, number(&v[2])?]);
    let positions = accessor(&primitive["attributes"]["POSITION"])?;
    let picture = &gltf["textures"][0]["extensions"]["MPEG_texture_video"];
    let mut extent = Extent {
        width: check_side(picture["width"].as_u64()?)?,
        height: check_side(picture["height"].as_u64()?)?,
        max_vertices: count(positions, MAX_VERTICES)? as usize,
        max_indices: count(accessor(&primitive["indices"])?, MAX_INDICES)? as usize,
        min: point(&positions["min"])?,
        max: point(&positions["max"])?,
        radius: 0.0,
    };
    // The note is only for a closer view. Without it, use the corners of the box.
    let corners = extent.half_diagonal();
    extent.radius = number(&mesh["extras"][RADIUS])
        .filter(|r| (0.0..corners).contains(r))
        .unwrap_or(corners);
    let usable = (0..3).all(|i| extent.min[i] <= extent.max[i]) && corners.is_finite();
    usable.then_some(extent)
}
