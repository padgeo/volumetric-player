//! Sound for the generated clips, as stereo samples at 48,000 per second. It loops without a click.

use std::f32::consts::TAU;

use crate::{generate, showcase};

pub const RATE: usize = 48_000;
const FPS: usize = 30;

/// Every frame of the numbered clip has its own pitch, so a test can hear which one it is.
/// `web/sync-test.js` uses the same formula.
pub fn numbered() -> Vec<[f32; 2]> {
    let length = RATE / FPS;
    let sample = |n: usize| {
        let (frame, at) = (n / length, n % length);
        let pitch = 600.0 + 60.0 * frame as f32;
        let edge = (at.min(length - at) as f32 / 100.0).min(1.0);
        [0.4 * edge * (TAU * pitch * at as f32 / RATE as f32).sin(); 2]
    };
    (0..generate::FRAMES as usize * length).map(sample).collect()
}

/// A quiet chord, with a drip whenever two drops merge or split.
pub fn showcase() -> Vec<[f32; 2]> {
    let length = showcase::FRAMES as usize * RATE / FPS;
    let seconds = length as f32 / RATE as f32;
    let mut out = vec![[0.0f32; 2]; length];

    // Whole numbers of turns per loop, for both the notes and their slow swelling.
    for (i, pitch) in [73.4, 110.0, 146.8, 220.0, 293.7, 370.0].into_iter().enumerate() {
        let turns = (pitch * seconds).round();
        for (n, s) in out.iter_mut().enumerate() {
            let t = n as f32 / length as f32;
            let swell = 0.55 + 0.45 * (TAU * ((1 + i % 3) as f32 * t + i as f32 * 0.37)).sin();
            // Two almost equal notes, left and right, make the chord feel wide.
            for (side, s) in s.iter_mut().enumerate() {
                let turn = (turns + side as f32) as f64 * n as f64 / length as f64;
                *s += 0.05 * swell / (1.0 + i as f32 * 0.35) * (turn.fract() as f32 * TAU).sin();
            }
        }
    }

    const NOTES: [f32; 7] = [293.7, 370.0, 440.0, 493.9, 587.3, 740.0, 880.0];
    for event in showcase::events() {
        let note = NOTES[event.drop % NOTES.len()] * if event.merge { 1.0 } else { 1.5 };
        let loud = if event.merge { 0.22 } else { 0.10 };
        let start = event.frame as usize * RATE / FPS;
        let right = 0.5 + 0.35 * event.side.clamp(-1.0, 1.0);
        let mut turn = 0.0;
        for n in 0..RATE * 6 / 10 {
            let t = n as f32 / RATE as f32;
            // The pitch jumps up as the bubble closes.
            turn += note * (0.6 + 0.4 * (1.0 - (-t * 45.0).exp())) / RATE as f32;
            let shape = (t / 0.004).min(1.0) * (-t * 11.0).exp() * (1.0 - t / 0.6);
            let s = loud * shape * ((turn * TAU).sin() + 0.25 * (2.0 * turn * TAU).sin());
            // What rings past the end carries on at the start of the next loop.
            let place = &mut out[(start + n) % length];
            place[0] += s * (1.0 - right).sqrt();
            place[1] += s * right.sqrt();
        }
    }
    out
}

/// A WAV file with 16-bit samples.
pub fn wav(samples: &[[f32; 2]]) -> Vec<u8> {
    let size = (samples.len() * 4) as u32;
    let rate = RATE as u32;
    let mut out = [
        b"RIFF",
        &(36 + size).to_le_bytes()[..],
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
    ]
    .concat();
    out.extend([1u16, 2].map(u16::to_le_bytes).as_flattened()); // plain samples, two channels
    out.extend([rate, rate * 4].map(u32::to_le_bytes).as_flattened());
    out.extend([4u16, 16].map(u16::to_le_bytes).as_flattened());
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    let whole = |s: &f32| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes();
    out.extend(samples.as_flattened().iter().flat_map(whole));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_showcase_sound_fits_and_loops() {
        let s = showcase();
        assert_eq!(s.len(), RATE * 8);
        let loudest = s.as_flattened().iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!((0.2..0.95).contains(&loudest), "{loudest}");
        // The step from the last sample to the first is no larger than any other.
        let step = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
        let usual = s.windows(2).map(|w| step(w[0], w[1])).fold(0.0, f32::max);
        assert!(step(s[s.len() - 1], s[0]) <= usual);
    }
}
