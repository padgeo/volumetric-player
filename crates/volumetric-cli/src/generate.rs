//! The numbered test clip.
//!
//! The mesh and the picture each show their own frame number, so a test can compare them:
//! - Above the shape, a row of ten cells is part of the *mesh*. A cell collapses to nothing for a 0.
//! - Below it, a row of ten cells shows the number painted in the *picture*, white for 1, black for 0.
//!
//! The first cell of each row is always on and the last always off, so a blank frame cannot pass as frame 0.
//! The picture's layout changes at every geometry keyframe, so pairing the wrong frames scrambles the shape.

use std::{
    f32::consts::TAU,
    fmt::Write as _,
    fs,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use volumetric_core::{Packet, Topology};

use crate::{showcase, sound, video::encode_vp9};

pub const FRAMES: u32 = 90;
/// Lengths of keyframe groups. The short runs copy the pattern of a real capture.
const GROUPS: [u32; 8] = [1, 1, 2, 3, 1, 44, 7, 31];
/// Picture size in pixels. It is split into four bands: one for the number, three for the shape.
const SIZE: usize = 512;
const BAND: usize = SIZE / 4;
const CELLS: usize = 10;
const CELL_PX: usize = 48;
/// Size of a cell in the scene, and the bottom edges of the two rows.
const CELL: f32 = 0.18;
const MESH_ROW: f32 = 1.05;
const PICTURE_ROW: f32 = -1.23;

/// The keyframe group a frame is in, and that group's first frame.
fn group(frame: u32) -> (usize, u32) {
    let mut start = 0;
    for (i, len) in GROUPS.iter().enumerate() {
        if frame < start + len {
            return (i, start);
        }
        start += len;
    }
    panic!("frame {frame} is past the end of the clip")
}

/// Which band of the picture holds the number (0) or a section of the shape (1 to 3).
fn band(group: usize, part: usize) -> usize {
    (group + part) % 4
}

fn cell_on(frame: u32, cell: usize) -> bool {
    match cell {
        0 => true,
        1..=8 => frame >> (8 - cell) & 1 == 1,
        _ => false,
    }
}

/// A slowly swaying vase. `u` runs around it and `v` from bottom to top, both from 0 to 1.
fn surface(u: f32, v: f32, t: f32) -> [f32; 3] {
    let a = u * TAU + 0.8 * v * t.sin();
    let radius = 0.36 + 0.24 * (v * 4.2 + 0.4).sin() + 0.06 * (3.0 * u * TAU + 2.0 * t).sin() * (v * 3.1).sin();
    let sway = 0.14 * (t + v * 2.0).sin() * v;
    [radius * a.cos() + sway, v * 1.8 - 0.9, radius * a.sin()]
}

fn normal(u: f32, v: f32, t: f32) -> [f32; 3] {
    let e = 0.002;
    let difference = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let x = difference(surface(u + e, v, t), surface(u - e, v, t));
    let y = difference(surface(u, v + e, t), surface(u, v - e, t));
    let n = [
        y[1] * x[2] - y[2] * x[1],
        y[2] * x[0] - y[0] * x[2],
        y[0] * x[1] - y[1] * x[0],
    ];
    let length = n.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-9);
    n.map(|c| c / length)
}

pub fn mesh(frame: u32) -> Packet {
    let (group, keyframe) = group(frame);
    let t = frame as f32 / FRAMES as f32 * TAU; // loops smoothly
    let (around, rows) = (24 + 8 * (group % 3), 6 + group % 2);
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let px = |x: f32, y: f32| [x / SIZE as f32, y / SIZE as f32];
    let mut grid = |first: u32, columns: usize, rows: usize| {
        for r in 0..rows as u32 {
            for c in 0..columns as u32 {
                let a = first + r * (columns as u32 + 1) + c;
                let b = a + columns as u32 + 1;
                indices.extend([a, b, a + 1, a + 1, b, b + 1]);
            }
        }
    };

    // The shape: three sections stacked up, each with its own band of the picture.
    for section in 0..3 {
        grid(positions.len() as u32, around, rows);
        let top = (band(group, section + 1) * BAND) as f32;
        for r in 0..=rows {
            for c in 0..=around {
                let (u, r) = (c as f32 / around as f32, r as f32 / rows as f32);
                let v = (section as f32 + r) / 3.0;
                positions.push(surface(u, v, t));
                normals.push(normal(u, v, t));
                // Stay clear of the band's edges, so neighbours never bleed in.
                uvs.push(px(
                    4.0 + u * (SIZE - 8) as f32,
                    top + 4.0 + (1.0 - r) * (BAND - 8) as f32,
                ));
            }
        }
    }

    // The two rows of cells.
    let number = (band(group, 0) * BAND) as f32;
    for cell in 0..CELLS {
        let left = (cell as f32 - CELLS as f32 / 2.0) * CELL;
        for (bottom, from_mesh) in [(MESH_ROW, true), (PICTURE_ROW, false)] {
            grid(positions.len() as u32, 1, 1);
            let half = if !from_mesh || cell_on(frame, cell) {
                0.45 * CELL
            } else {
                0.0
            };
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                positions.push([left + CELL / 2.0 + sx * half, bottom + CELL / 2.0 + sy * half, 0.0]);
                normals.push([0.0, 0.0, 1.0]);
                // The band's upper half holds the painted number and its lower half is plain white.
                let middle = (cell as f32 + 0.5) * CELL_PX as f32;
                let y = if from_mesh { 96.0 } else { 32.0 };
                uvs.push(px(middle + sx * 16.0, number + y - sy * 16.0));
            }
        }
    }
    let topology = (frame == keyframe).then_some(Topology { indices, uvs });
    Packet {
        frame,
        keyframe,
        positions,
        normals,
        topology,
    }
}

/// The picture for a frame, as rows of RGB bytes.
pub fn picture(frame: u32) -> Vec<u8> {
    const COLOURS: [[f32; 3]; 3] = [[27.0, 84.0, 170.0], [232.0, 104.0, 44.0], [0.0, 150.0, 130.0]];
    let (group, _) = group(frame);
    let mut out = Vec::with_capacity(SIZE * SIZE * 3);
    for y in 0..SIZE {
        let part = (0..4)
            .find(|p| band(group, *p) == y / BAND)
            .expect("every band has a part");
        for x in 0..SIZE {
            let row = y % BAND;
            let rgb = if part == 0 {
                let on = row >= BAND / 2 || x >= CELLS * CELL_PX || cell_on(frame, x / CELL_PX);
                [if on { 255 } else { 0 }; 3]
            } else {
                // Diagonal stripes that drift around the shape, once per loop.
                let drift = frame as f32 / FRAMES as f32;
                let phase = (x as f32 / SIZE as f32 * 8.0 + row as f32 / BAND as f32 + drift * 8.0).fract();
                let light = ((phase - 0.5).abs() * 8.0 - 1.2).clamp(0.0, 1.0) * 0.45;
                COLOURS[part - 1].map(|c| (c + (255.0 - c) * light) as u8)
            };
            out.extend(rgb);
        }
    }
    out
}

fn obj(p: &Packet, topology: &Topology) -> String {
    let mut s = String::from("# Generated by volumetric-player\n");
    for [x, y, z] in &p.positions {
        writeln!(s, "v {x} {y} {z}").unwrap();
    }
    for [u, v] in &topology.uvs {
        writeln!(s, "vt {u} {}", 1.0 - v).unwrap(); // OBJ counts from the bottom
    }
    for [x, y, z] in &p.normals {
        writeln!(s, "vn {x} {y} {z}").unwrap();
    }
    for t in topology.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| i + 1);
        writeln!(s, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}").unwrap();
    }
    s
}

pub fn numbered(folder: &Path, shift_video: u32) -> Result<()> {
    let packets: Vec<_> = (0..FRAMES).map(mesh).collect();
    write(folder, &packets, [SIZE, SIZE], 20, &sound::numbered(), |p, _| {
        picture((p.frame + shift_video % FRAMES) % FRAMES)
    })
}

pub fn showcase(folder: &Path) -> Result<()> {
    write(
        folder,
        &showcase::meshes(),
        [showcase::WIDTH, showcase::HEIGHT],
        33,
        &sound::showcase(),
        showcase::picture,
    )
}

/// Writes one OBJ file per frame, and a video of the pictures with sound. A lower `crf` gives a better, larger video.
fn write(
    folder: &Path,
    packets: &[Packet],
    size: [usize; 2],
    crf: u32,
    sound: &[[f32; 2]],
    picture: impl Fn(&Packet, &Topology) -> Vec<u8> + Sync,
) -> Result<()> {
    let meshes = folder.join("meshes");
    fs::create_dir_all(&meshes)?;
    let topology = |p: &Packet| {
        packets[p.keyframe as usize]
            .topology
            .as_ref()
            .expect("keyframes have a topology")
    };
    for p in packets {
        fs::write(meshes.join(format!("{:04}.obj", p.frame)), obj(p, topology(p)))?;
    }

    let wav = folder.join("sound.wav");
    fs::write(&wav, sound::wav(sound))?;
    let video = folder.join("video.webm");
    let size = format!("{}x{}", size[0], size[1]);
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg
        .args([
            "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &size, "-r", "30", "-i", "-",
        ])
        .arg("-i")
        .arg(&wav)
        .args(["-c:a", "libopus", "-b:a", "96k"]);
    encode_vp9(&mut ffmpeg, "", crf);
    let mut ffmpeg = ffmpeg
        .arg(&video)
        .stdin(Stdio::piped())
        .spawn()
        .context("cannot start FFmpeg. Is it installed?")?;
    let mut input = ffmpeg.stdin.take().expect("stdin is piped");
    // Draw a few pictures at a time, on half the processors so the computer stays usable.
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    let sent = packets.chunks(workers).try_for_each(|chunk| {
        let pictures: Vec<_> = std::thread::scope(|scope| {
            let jobs: Vec<_> = chunk.iter().map(|p| scope.spawn(|| picture(p, topology(p)))).collect();
            jobs.into_iter()
                .map(|j| j.join().expect("drawing a picture failed"))
                .collect()
        });
        pictures.iter().try_for_each(|p| input.write_all(p))
    });
    drop(input);
    let status = ffmpeg.wait()?;
    ensure!(status.success(), "FFmpeg failed");
    if let Err(e) = sent {
        bail!("FFmpeg stopped reading: {e}");
    }
    println!(
        "Wrote {} meshes to {} and {}",
        packets.len(),
        meshes.display(),
        video.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meshes_form_a_valid_sequence_with_uneven_keyframes() {
        assert_eq!(GROUPS.iter().sum::<u32>(), FRAMES);
        let packets: Vec<_> = (0..FRAMES).map(mesh).collect();
        volumetric_core::check_sequence(&packets).unwrap();
        let keys: Vec<_> = packets.iter().filter(|p| p.is_keyframe()).collect();
        assert_eq!(
            keys.iter().map(|p| p.frame).collect::<Vec<_>>(),
            [0, 1, 2, 4, 7, 8, 52, 59]
        );
        for pair in keys.windows(2) {
            assert_ne!(
                pair[0].positions.len(),
                pair[1].positions.len(),
                "keyframes should change the mesh size"
            );
        }
    }
}
