use volumetric_core::Fps;

use crate::{Error, Result};

/// Level, luma samples per second, luma samples per picture.
const LEVELS: [(u32, u64, u64); 12] = [
    (10, 829_440, 36_864),
    (11, 2_764_800, 73_728),
    (20, 4_608_000, 122_880),
    (21, 9_216_000, 245_760),
    (30, 20_736_000, 552_960),
    (31, 36_864_000, 983_040),
    (40, 83_558_400, 2_228_224),
    (41, 160_432_128, 2_228_224),
    (50, 311_951_360, 8_912_896),
    (51, 588_251_136, 8_912_896),
    (52, 1_176_502_272, 8_912_896),
    (60, 1_176_502_272, 35_651_584),
];

/// The codec string browsers expect, for 8-bit 4:2:0 video.
pub fn codec_string(width: u32, height: u32, fps: Fps) -> Result<String> {
    let picture = width as u64 * height as u64;
    let rate = (picture as f64 * fps.as_f64()).ceil() as u64;
    let level = LEVELS.iter().find(|(_, r, p)| rate <= *r && picture <= *p);
    let (level, ..) = level.ok_or_else(|| Error::new(format!("{width}x{height} video is too large for VP9")))?;
    Ok(format!("vp09.00.{level}.08"))
}

/// The profile stored in the first byte of a VP9 frame.
pub fn profile(frame: &[u8]) -> Option<u8> {
    let b = *frame.first()?;
    (b >> 6 == 0b10).then_some((b >> 5 & 1) | (b >> 4 & 1) << 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_size_and_rate() {
        let codec = |w, h, fps| codec_string(w, h, Fps::new(fps, 1).unwrap()).ok();
        assert_eq!(codec(512, 512, 30).as_deref(), Some("vp09.00.30.08"));
        assert_eq!(codec(1024, 1024, 30).as_deref(), Some("vp09.00.40.08"));
        assert_eq!(codec(2048, 2048, 30).as_deref(), Some("vp09.00.50.08"));
        assert_eq!(codec(16384, 16384, 30), None);
    }

    #[test]
    fn profile_comes_from_the_first_byte() {
        assert_eq!(profile(&[0b1000_0010]), Some(0));
        assert_eq!(profile(&[0b1010_0000]), Some(1));
        assert_eq!(profile(&[0b1001_0000]), Some(2));
        assert_eq!(profile(&[0]), None);
        assert_eq!(profile(&[]), None);
    }
}
