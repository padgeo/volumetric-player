//! Turns an animated GLB model into the meshes and the one picture of a clip.
//!
//! Everything here works on bytes in memory. The caller finds the files, and turns the picture into a video.

mod atlas;
#[cfg(target_arch = "wasm32")]
mod memory;
mod model;
#[cfg(target_arch = "wasm32")]
mod web;

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
};

use anyhow::{Context, Result, bail, ensure};
use image::{ImageFormat, ImageReader, Limits};
use volumetric_core::{Fps, Grid, MAX_VERTICES, Packet, Topology, reorder};
use volumetric_format::{ClipSummary, SourceVideo, describe, read_clip, write_clip};

pub use atlas::Atlas;
use atlas::Image;
pub use model::Animation;
use model::{Model, Shape};

/// More than any texture has, and little enough to hold in memory.
const MOST_PIXELS: u32 = 16_384;
/// Of a position and a normal.
const BYTES_PER_VERTEX: usize = 24;
const MOST_IMAGE_BYTES: u64 = 512 << 20;

pub struct Settings {
    pub fps: Fps,
    /// Longest side of the picture.
    pub largest: usize,
    /// Most bytes of positions and normals to make, before compression.
    pub most_geometry: usize,
    /// Most frames to keep of an animation that is too long. Without it, such a model is refused.
    pub shorten_to: Option<usize>,
}

impl Settings {
    /// How many of `whole` frames to make, for a model with this many vertices.
    fn frames(&self, vertices: usize, whole: usize) -> Result<usize> {
        let fit = self.most_geometry / vertices.max(1).saturating_mul(BYTES_PER_VERTEX);
        let frames = self.shorten_to.map_or(whole, |most| whole.min(most).min(fit));
        // Less than a second would only look broken.
        let enough = frames == whole || frames as f64 >= self.fps.as_f64();
        ensure!(
            vertices <= MAX_VERTICES && frames <= fit && enough,
            "{vertices} vertices in {whole} frames are too many for a clip"
        );
        Ok(frames)
    }
}

/// Where an image is.
enum Place {
    Inside(std::ops::Range<usize>),
    File(String),
}

/// A GLB file that has been read and checked.
pub struct Source {
    model: Model,
    animations: Vec<Animation>,
    /// The images that are needed, by their number in the file.
    images: BTreeMap<usize, Place>,
}

/// A model as frames.
pub struct Baked {
    pub packets: Vec<Packet>,
    /// Frames in the whole animation. There are fewer packets if it was too long.
    pub whole: usize,
    pub atlas: Atlas,
    /// The model asks not to be lit.
    pub unlit: bool,
    /// Things in the model that a clip cannot show.
    pub left_out: BTreeSet<&'static str>,
}

/// Replaces `%20` and the like.
fn decode(uri: &str) -> Option<String> {
    let mut out = vec![];
    let mut bytes = uri.bytes();
    while let Some(b) = bytes.next() {
        out.push(if b == b'%' {
            let digits = [bytes.next()?, bytes.next()?];
            u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
        } else {
            b
        });
    }
    String::from_utf8(out).ok()
}

fn place(image: &gltf::Image) -> Result<Place> {
    Ok(match image.source() {
        gltf::image::Source::View { view, .. } => {
            ensure!(
                matches!(view.buffer().source(), gltf::buffer::Source::Bin),
                "it is not inside the file"
            );
            let end = view.offset().checked_add(view.length()).context("it is damaged")?;
            Place::Inside(view.offset()..end)
        }
        gltf::image::Source::Uri { uri, .. } => {
            ensure!(!uri.starts_with("data:"), "it is written as text, which cannot be used");
            Place::File(decode(uri).with_context(|| format!("its address {uri:?} is damaged"))?)
        }
    })
}

/// Decodes a PNG, JPEG or WebP image.
fn picture(bytes: &[u8]) -> Result<Image> {
    let format = match image::guess_format(bytes) {
        Ok(f @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)) => f,
        _ => bail!("only PNG, JPEG and WebP images can be used"),
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MOST_PIXELS);
    limits.max_image_height = Some(MOST_PIXELS);
    limits.max_alloc = Some(MOST_IMAGE_BYTES);
    reader.limits(limits);
    let image = reader.decode().context("it is damaged or too large")?.into_rgba8();
    Ok(Image {
        width: image.width() as usize,
        height: image.height() as usize,
        rgba: image.into_raw(),
    })
}

impl Source {
    /// The gltf library does not check everything here. At some kinds of damage it panics, now or in `bake`.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let model = Model::read(bytes)?;
        let mut images = BTreeMap::new();
        for part in &model.parts {
            let material = part.material.and_then(|m| model.document.materials().nth(m));
            let texture = material.and_then(|m| {
                let texture = m.pbr_metallic_roughness().base_color_texture()?.texture();
                Some(texture.source())
            });
            if let Some(image) = texture {
                let index = image.index();
                images.insert(
                    index,
                    place(&image).with_context(|| format!("cannot use image {index}"))?,
                );
            }
        }
        Ok(Self {
            animations: model.animations()?,
            images,
            model,
        })
    }

    pub fn animations(&self) -> &[Animation] {
        &self.animations
    }

    /// Names of the image files that `bake` will ask for, as the model gives them. They can be any text.
    pub fn files(&self) -> Vec<&str> {
        let names = self.images.values().filter_map(|p| match p {
            Place::File(name) => Some(&name[..]),
            Place::Inside(_) => None,
        });
        names.collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// Works out every frame. Without an animation, there is one frame, of the model at rest.
    pub fn bake(
        mut self,
        animation: Option<usize>,
        settings: &Settings,
        mut file: impl FnMut(&str) -> Result<Vec<u8>>,
    ) -> Result<Baked> {
        let animation = match animation {
            Some(i) => self.animations.swap_remove(i),
            None => Animation::none(),
        };
        // Players either light the whole clip or none of it.
        let materials = self.model.document.clone();
        let unlit = |m: Option<usize>| m.and_then(|m| materials.materials().nth(m)).is_some_and(|m| m.unlit());
        let unlit = self.model.parts.iter().all(|p| unlit(p.material));

        let mut images = BTreeMap::new();
        for (index, place) in &self.images {
            let image = match place {
                Place::Inside(range) => {
                    let bytes = self.model.blob.get(range.clone()).context("it is damaged");
                    bytes.and_then(picture)
                }
                Place::File(name) => file(name).and_then(|bytes| picture(&bytes)),
            };
            images.insert(*index, image.with_context(|| format!("cannot use image {index}"))?);
        }
        let model = &mut self.model;
        let atlas = atlas::build(model, &images, settings.largest)
            .context("the model has too many materials for a picture of this size")?;

        let (mut uvs, mut indices) = (vec![], vec![]);
        for part in &model.parts {
            let first = uvs.len() as u32;
            uvs.extend_from_slice(&part.uvs);
            indices.extend(part.indices.iter().map(|i| i + first));
        }
        // The last key of an animation usually equals the first, so a loop must stop just before it.
        let fps = settings.fps.as_f64();
        let whole = ((animation.seconds as f64 * fps).round() as usize).max(1);
        let frames = settings.frames(uvs.len(), whole)?;
        let mut topology = Some(Topology { indices, uvs });
        let mut packets = Vec::with_capacity(frames);
        for frame in 0..frames {
            let time = animation.start + (frame as f64 / fps) as f32;
            let Shape { positions, normals } = model.at(&animation, time)?;
            packets.push(Packet {
                frame: frame as u32,
                keyframe: 0,
                positions,
                normals,
                topology: topology.take(),
            });
        }
        Ok(Baked {
            packets,
            whole,
            atlas,
            unlit,
            left_out: std::mem::take(&mut model.left_out),
        })
    }
}

/// Joins meshes and a video into the text of a clip's `.gltf` file, and the `.mkv` file that it will name `media`.
/// `bits` is the precision of compressed positions. Without it, the geometry is stored as it is.
pub fn join(
    mut packets: Vec<Packet>,
    video: &SourceVideo,
    fps: Fps,
    unlit: bool,
    bits: Option<u32>,
    media: &str,
) -> Result<(String, Vec<u8>)> {
    let grid = bits.map(|bits| {
        reorder(&mut packets);
        Grid::fit(&packets, bits)
    });
    let file = write_clip(fps, video, &packets, grid)?;
    drop(packets);
    // Read it back the way the player will, so a bad clip never leaves this function.
    let clip = read_clip(&file).context("the clip failed its own check")?;
    let gltf = describe(media, &ClipSummary::new(&clip), unlit)?;
    Ok((gltf, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_animations_are_shortened_only_if_asked() {
        let settings = |shorten_to| Settings {
            fps: Fps::new(30, 1).unwrap(),
            largest: 64,
            most_geometry: 100 * 1000 * BYTES_PER_VERTEX,
            shorten_to,
        };
        // 100 frames of 1000 vertices fit.
        let (all, some) = (settings(None), settings(Some(5000)));
        for s in [&all, &some] {
            assert_eq!(s.frames(1000, 100).unwrap(), 100);
            assert_eq!(s.frames(100_000, 1).unwrap(), 1);
            assert!(s.frames(100_001, 1).is_err());
        }
        assert!(all.frames(1000, 101).is_err());
        assert_eq!(some.frames(1000, 101).unwrap(), 100);
        assert_eq!(some.frames(4, usize::MAX).unwrap(), 5000);
        // A whole second, or nothing.
        assert_eq!(some.frames(3333, 101).unwrap(), 30);
        assert!(some.frames(3500, 101).is_err());
    }

    #[test]
    fn addresses_are_decoded() {
        assert_eq!(decode("my%20picture.png").as_deref(), Some("my picture.png"));
        assert_eq!(decode("bad%2"), None);
        assert_eq!(decode("bad%zz"), None);
    }
}
