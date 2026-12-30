//! Turns an animated model into a clip.

use std::{
    fs,
    panic::AssertUnwindSafe,
    path::{Component, Path},
};

use anyhow::{Context, Result, bail, ensure};
use volumetric_bake::{Animation, Settings, Source};
use volumetric_core::Fps;

use crate::{pack, video};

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

fn choose(animations: &[Animation], name: Option<&str>) -> Result<usize> {
    ensure!(!animations.is_empty(), "this model has no animation");
    let found = match name {
        Some(name) => animations.iter().position(|a| a.name == name),
        None => (animations.len() == 1).then_some(0),
    };
    match (found, name) {
        (Some(i), _) => Ok(i),
        (None, Some(name)) => bail!("there is no animation {name:?}. This model has:{}", list(animations)),
        (None, None) => bail!(
            "this model has {} animations. Choose one with --animation:{}",
            animations.len(),
            list(animations)
        ),
    }
}

/// Reads an image file that a model names.
fn image_file(folder: &Path, name: &str) -> Result<Vec<u8>> {
    // A model can name any file. Only ones next to it, or in folders there, are any of its business.
    let inside = Path::new(name)
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    ensure!(
        inside && !name.contains([':', '\\']),
        "it is at {name:?}, and only files in the model's folder can be used"
    );
    let path = folder.join(name);
    fs::read(&path).with_context(|| format!("cannot read {}", path.display()))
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
    let source = Source::read(&bytes).with_context(|| format!("cannot use {}", input.display()))?;
    let animation = choose(source.animations(), options.animation.as_deref())?;
    let folder = input.parent().unwrap_or(Path::new(""));
    let settings = Settings {
        fps: options.fps,
        largest: options.largest,
        most_geometry: MOST_GEOMETRY,
        shorten_to: None,
    };
    let baked = source.bake(Some(animation), &settings, |name| image_file(folder, name))?;
    let atlas = &baked.atlas;
    let frames = baked.packets.len();

    let temporary = std::env::temp_dir().join(format!("volumetric-bake-{}.webm", std::process::id()));
    let encoded = video::still(&atlas.rgb, atlas.side, frames, options.fps, 18, &temporary)
        .and_then(|()| fs::read(&temporary).context("cannot read FFmpeg's video"));
    fs::remove_file(&temporary).ok();
    let settings = pack::Options {
        fps: options.fps,
        unlit: baked.unlit,
        bits: options.bits,
        sound: false,
    };
    pack::save(baked.packets, &encoded?, output, settings)?;
    for what in &baked.left_out {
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
