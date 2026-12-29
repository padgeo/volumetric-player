//! Turns an animated model into a clip.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs,
    panic::AssertUnwindSafe,
    path::{Component, Path},
};

use anyhow::{Context, Result, bail, ensure};
use volumetric_core::{Fps, MAX_VERTICES, Packet, Topology};

use crate::{
    atlas::{self, Image},
    model::{Animation, Model, Shape},
    pack, video,
};

/// Players keep all geometry in memory, and refuse clips with more than this.
const MOST_GEOMETRY: usize = 1 << 30;

pub struct Options {
    /// Name of the animation. Not needed if there is only one.
    pub animation: Option<String>,
    pub fps: Fps,
    pub bits: Option<u32>,
    /// Longest side of the picture.
    pub largest: usize,
}

fn list(animations: &[Animation]) -> String {
    let line = |a: &Animation| format!("\n  {} ({:.2} s)", a.name, a.seconds);
    animations.iter().map(line).collect()
}

fn choose(mut animations: Vec<Animation>, name: Option<&str>) -> Result<Animation> {
    ensure!(!animations.is_empty(), "this model has no animation");
    let found = match name {
        Some(name) => animations.iter().position(|a| a.name == name),
        None => (animations.len() == 1).then_some(0),
    };
    match (found, name) {
        (Some(i), _) => Ok(animations.swap_remove(i)),
        (None, Some(name)) => bail!("there is no animation {name:?}. This model has:{}", list(&animations)),
        (None, None) => bail!(
            "this model has {} animations. Choose one with --animation:{}",
            animations.len(),
            list(&animations)
        ),
    }
}

/// The bytes of an image, which is inside the file or in the model's folder.
fn image_bytes(image: &gltf::Image, blob: &[u8], folder: &Path) -> Result<Vec<u8>> {
    match image.source() {
        gltf::image::Source::View { view, .. } => {
            ensure!(
                matches!(view.buffer().source(), gltf::buffer::Source::Bin),
                "it is not inside the file"
            );
            let data = blob.get(view.offset()..).and_then(|b| b.get(..view.length()));
            Ok(data.context("it is damaged")?.to_vec())
        }
        gltf::image::Source::Uri { uri, .. } => {
            let name = decode(uri).with_context(|| format!("its address {uri:?} is damaged"))?;
            // A model can name any file. Only ones next to it, or in folders there, are any of its business.
            let inside = Path::new(&name)
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
            ensure!(
                inside && !name.contains([':', '\\']),
                "it is at {uri:?}, and only files in the model's folder can be used"
            );
            let path = folder.join(name);
            fs::read(&path).with_context(|| format!("cannot read {}", path.display()))
        }
    }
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

/// The gltf library does not check everything when it opens a file, and panics later at some kinds of damage.
pub fn run(input: &Path, output: &Path, options: Options) -> Result<()> {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| convert(input, output, options)));
    std::panic::set_hook(usual);
    result.unwrap_or_else(|e| {
        let reason = e.downcast_ref::<String>().map(String::as_str);
        let reason = reason
            .or(e.downcast_ref::<&str>().copied())
            .unwrap_or("no reason given");
        bail!("cannot use {}. It is probably damaged: {reason}", input.display())
    })
}

fn convert(input: &Path, output: &Path, options: Options) -> Result<()> {
    pack::check_output(output)?;
    let bytes = fs::read(input).with_context(|| format!("cannot read {}", input.display()))?;
    let mut model = Model::read(&bytes).with_context(|| format!("cannot use {}", input.display()))?;
    let animation = choose(model.animations()?, options.animation.as_deref())?;

    let used: Vec<gltf::Material> = model
        .parts
        .iter()
        .map(|p| p.material.and_then(|m| model.document.materials().nth(m)))
        .collect::<Option<_>>()
        .unwrap_or_default();
    // Players either light the whole clip or none of it.
    let unlit = !used.is_empty() && used.iter().all(|m| m.unlit());
    let folder = input.parent().unwrap_or(Path::new(""));
    let mut images: BTreeMap<usize, Image> = BTreeMap::new();
    for part in &model.parts {
        let material = part.material.and_then(|m| model.document.materials().nth(m));
        let texture = material
            .as_ref()
            .and_then(|m| m.pbr_metallic_roughness().base_color_texture());
        let Some(image) = texture.map(|t| t.texture().source()) else {
            continue;
        };
        if let Entry::Vacant(place) = images.entry(image.index()) {
            let read = image_bytes(&image, &model.blob, folder).and_then(|b| video::image(&b));
            place.insert(read.with_context(|| format!("cannot use image {}", image.index()))?);
        }
    }
    let atlas = atlas::build(&mut model, &images, options.largest)
        .context("the model has too many materials for this --texture-size")?;

    let (mut uvs, mut indices) = (vec![], vec![]);
    for part in &model.parts {
        let first = uvs.len() as u32;
        uvs.extend_from_slice(&part.uvs);
        indices.extend(part.indices.iter().map(|i| i + first));
    }
    // The last key of an animation usually equals the first, so a loop must stop just before it.
    let fps = options.fps.as_f64();
    let frames = ((animation.seconds as f64 * fps).round() as usize).max(1);
    ensure!(
        uvs.len() <= MAX_VERTICES && uvs.len().saturating_mul(frames * 24) <= MOST_GEOMETRY,
        "{} vertices in {frames} frames are too many for a clip",
        uvs.len()
    );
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

    let temporary = std::env::temp_dir().join(format!("volumetric-bake-{}.webm", std::process::id()));
    let encoded = video::still(&atlas.rgb, atlas.side, frames, options.fps, 18, &temporary)
        .and_then(|()| fs::read(&temporary).context("cannot read FFmpeg's video"));
    fs::remove_file(&temporary).ok();
    let settings = pack::Options {
        fps: options.fps,
        unlit,
        bits: options.bits,
        sound: false,
    };
    pack::save(packets, &encoded?, output, settings)?;
    for what in &model.left_out {
        println!("  left out         {what}: clips cannot have this");
    }
    if atlas.scale < 0.9 {
        println!(
            "  textures         {:.0}% of their size, to fit into {} pixels",
            atlas.scale * 100.0,
            atlas.side
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_decoded() {
        assert_eq!(decode("my%20picture.png").as_deref(), Some("my picture.png"));
        assert_eq!(decode("bad%2"), None);
        assert_eq!(decode("bad%zz"), None);
    }
}
