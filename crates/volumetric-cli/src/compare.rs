//! Measures what compression does to a clip's geometry.

use std::{path::Path, time::Instant};

use anyhow::{Result, ensure};
use volumetric_core::{Decoder, Encoder, Grid, Packet, reorder};
use volumetric_format::ClipSummary;

use crate::pack::open;

pub fn run(path: &Path) -> Result<()> {
    let (clip, _, file) = open(path)?;
    let s = ClipSummary::new(&clip).extent;
    let side = (0..3).map(|i| s.max[i] - s.min[i]).fold(0.0, f32::max);
    let mut packets = clip.geometry;
    let plain: usize = packets.iter().map(Packet::plain_len).sum();
    ensure!(
        clip.geometry_bytes == plain,
        "this clip is already compressed. Pack it with --raw to compare"
    );
    let frames = packets.len();
    let rest = file - plain;
    println!("{}, {frames} frames", path.display());
    println!(
        "{:<20} {:>12} {:>9} {:>8} {:>16} {:>13} {:>13}",
        "positions", "geometry", "clip", "ratio", "position error", "normal error", "read a frame"
    );
    let row = |name: &str, bytes: usize, position: &str, normal: &str, ms: f64| {
        println!(
            "{name:<20} {:>9.2} MB {:>6.2} MB {:>8.2} {position:>16} {normal:>13} {ms:>10.3} ms",
            bytes as f64 / 1e6,
            (rest + bytes) as f64 / 1e6,
            plain as f64 / bytes as f64,
        );
    };
    let raw = packets.iter().map(Packet::encode).collect::<Result<Vec<_>, _>>()?;
    row("32-bit floats, raw", plain, "none", "none", timed(&raw)?.1);

    // Compression keeps this order, so vertices can be compared one to one.
    reorder(&mut packets);
    for bits in [16, 14, 12, 10] {
        let mut encoder = Encoder::new(Grid::fit(&packets, bits));
        let coded = packets
            .iter()
            .map(|p| encoder.encode(p))
            .collect::<Result<Vec<_>, _>>()?;
        let (decoded, ms) = timed(&coded)?;
        let (mut position, mut normal) = (0f32, 0f32);
        for (a, b) in packets.iter().zip(&decoded) {
            for (a, b) in a.positions.iter().zip(&b.positions) {
                position = position.max((0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt());
            }
            for (a, b) in a.normals.iter().zip(&b.normals) {
                normal = normal.max(angle(*a, *b));
            }
        }
        row(
            &format!("{bits} bits"),
            coded.iter().map(Vec::len).sum(),
            &format!("{position:.6}"),
            &format!("{normal:.2} deg"),
            ms,
        );
    }
    println!("Errors are the largest in any frame. The clip's longest side is {side:.3}.");
    Ok(())
}

/// Reads every packet, and gives the milliseconds per frame of the fastest of several tries.
fn timed(coded: &[Vec<u8>]) -> Result<(Vec<Packet>, f64)> {
    let mut best = f64::INFINITY;
    let mut out = vec![];
    for _ in 0..5 {
        let (start, mut decoder) = (Instant::now(), Decoder::default());
        out = coded.iter().map(|b| decoder.decode(b)).collect::<Result<_, _>>()?;
        best = best.min(start.elapsed().as_secs_f64() * 1000.0 / coded.len() as f64);
    }
    Ok((out, best))
}

/// The angle between two directions, in degrees. Reliable for tiny angles, unlike the arc cosine.
fn angle(a: [f32; 3], b: [f32; 3]) -> f32 {
    let cross = [0, 1, 2].map(|i| a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3]);
    let dot: f32 = (0..3).map(|i| a[i] * b[i]).sum();
    let sine = cross.iter().map(|c| c * c).sum::<f32>().sqrt();
    if sine == 0.0 && dot == 0.0 {
        0.0 // the original has no direction
    } else {
        sine.atan2(dot).to_degrees()
    }
}
