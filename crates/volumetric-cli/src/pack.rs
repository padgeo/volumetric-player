use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use volumetric_core::{Fps, Grid, Packet, reorder};
use volumetric_format::{
    Clip, ClipSummary, describe, parse_descriptor, read_clip, read_described_clip, read_source_video, write_clip,
};

use crate::obj;

/// The OBJ files of a folder in frame order, checked for missing numbers.
fn sequence(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut files = vec![];
    for entry in fs::read_dir(folder).with_context(|| format!("cannot open {}", folder.display()))? {
        let path = entry?.path();
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("obj")) {
            continue;
        }
        let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or_default();
        let digits = &name[name.trim_end_matches(|c: char| c.is_ascii_digit()).len()..];
        let number: u64 = digits
            .parse()
            .with_context(|| format!("{} does not end in a frame number", path.display()))?;
        files.push((number, path));
    }
    files.sort();
    ensure!(!files.is_empty(), "{} has no OBJ files", folder.display());
    for pair in files.windows(2) {
        ensure!(pair[1].0 != pair[0].0, "two files have frame number {}", pair[0].0);
        ensure!(
            pair[1].0 == pair[0].0 + 1,
            "frame {} is missing from {}",
            pair[0].0 + 1,
            folder.display()
        );
    }
    Ok(files.into_iter().map(|(_, path)| path).collect())
}

pub struct Options {
    pub fps: Fps,
    pub unlit: bool,
    /// Precision of compressed positions. Without it, the geometry is stored as it is.
    pub bits: Option<u32>,
    pub sound: bool,
}

pub fn check_output(output: &Path) -> Result<()> {
    ensure!(
        output.extension().is_some_and(|e| e == "gltf"),
        "the output must end in .gltf"
    );
    Ok(())
}

pub fn run(meshes: &Path, video: &Path, output: &Path, options: Options) -> Result<()> {
    check_output(output)?;
    let mut packets: Vec<Packet> = vec![];
    let mut current = None;
    let mut keyframe = 0;
    for (n, path) in sequence(meshes)?.iter().enumerate() {
        let text = fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let m = obj::parse(&text).with_context(|| format!("cannot use {}", path.display()))?;
        // A keyframe is needed exactly when the triangles or UVs change.
        let changed = current.as_ref() != Some(&m.topology);
        if changed {
            keyframe = n as u32;
            current = Some(m.topology.clone());
        }
        let topology = changed.then_some(m.topology);
        packets.push(Packet {
            frame: n as u32,
            keyframe,
            positions: m.positions,
            normals: m.normals,
            topology,
        });
    }

    let bytes = fs::read(video).with_context(|| format!("cannot read {}", video.display()))?;
    save(packets, &bytes, output, options)
}

/// Joins meshes and a video, writes the clip's two files and describes them.
pub fn save(mut packets: Vec<Packet>, video: &[u8], output: &Path, options: Options) -> Result<()> {
    let source = read_source_video(video, options.sound)?;
    let grid = options.bits.map(|bits| {
        reorder(&mut packets);
        Grid::fit(&packets, bits)
    });
    let file = write_clip(options.fps, &source, &packets, grid)?;
    // Read it back the way the player will, so a bad clip never leaves this tool.
    let clip = read_clip(&file).context("the packed clip failed its own check")?;
    let media = output.with_extension("mkv");
    let name = media
        .file_name()
        .and_then(|n| n.to_str())
        .context("the output name must be valid Unicode")?;
    let gltf = describe(name, &ClipSummary::new(&clip), options.unlit)?;
    fs::write(&media, file).with_context(|| format!("cannot write {}", media.display()))?;
    fs::write(output, gltf).with_context(|| format!("cannot write {}", output.display()))?;
    inspect(output)
}

/// The clip that a glTF file describes, with its video codec and the size of its data file.
pub fn open(path: &Path) -> Result<(Clip, String, usize)> {
    let text = fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let media = parse_descriptor(&text)?;
    let Some(name) = media.file_name() else {
        bail!("the timed data must be next to the glTF file, not at {}", media.uri)
    };
    let mkv = path.with_file_name(name);
    let bytes = fs::read(&mkv).with_context(|| format!("cannot read {}", mkv.display()))?;
    let (clip, _) =
        read_described_clip(&bytes, media.extent).with_context(|| format!("cannot use {}", mkv.display()))?;
    Ok((clip, media.video_codec, bytes.len()))
}

pub fn inspect(path: &Path) -> Result<()> {
    let (clip, codec, size) = open(path)?;
    let s = ClipSummary::new(&clip);
    let seconds = s.frames as f64 / s.fps.as_f64();
    let sound: usize = clip.audio.iter().map(|p| p.data.len()).sum();
    let video: usize = clip.video.iter().map(|p| p.data.len()).sum();
    let mbits = |bytes: usize| bytes as f64 * 8.0 / 1e6 / seconds;
    let keys = |keys: Vec<usize>| format!("{} {keys:?}", keys.len());
    println!("{}", path.display());
    println!(
        "  length           {} frames, {seconds:.2} s at {:.3} fps",
        s.frames,
        s.fps.as_f64()
    );
    println!("  picture          {}x{}, {}", s.extent.width, s.extent.height, codec);
    match &s.audio {
        Some(a) if a.channels == 1 => println!("  sound            Opus, mono"),
        Some(_) => println!("  sound            Opus, stereo"),
        None => println!("  sound            none"),
    }
    println!(
        "  largest mesh     {} vertices, {} triangles",
        s.extent.max_vertices,
        s.extent.max_indices / 3
    );
    println!(
        "  mesh keyframes   {}",
        keys((0..s.frames).filter(|n| clip.geometry[*n].is_keyframe()).collect())
    );
    println!(
        "  video keyframes  {}",
        keys((0..s.frames).filter(|n| clip.video[*n].key).collect())
    );
    println!(
        "  size             {:.2} MB: video {:.1} Mbit/s, geometry {:.1} Mbit/s, sound {:.2} Mbit/s",
        size as f64 / 1e6,
        mbits(video),
        mbits(clip.geometry_bytes),
        mbits(sound)
    );
    let plain: usize = clip.geometry.iter().map(|p| p.plain_len()).sum();
    if clip.geometry_bytes < plain {
        println!(
            "  compression      geometry is {:.1} times smaller than {:.2} MB",
            plain as f64 / clip.geometry_bytes as f64,
            plain as f64 / 1e6
        );
    } else {
        println!("  compression      none");
    }
    Ok(())
}
