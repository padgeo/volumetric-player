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

/// A whole VP9 frame that shows the first stored picture once more. A keyframe fills all the stores with itself.
pub const SHOW_AGAIN: u8 = 0b1000_1000;

/// Checks that this is a visible keyframe of 8-bit 4:2:0 video, and writes into it that its colours are BT.709.
/// Some browsers leave that open when they encode, and then players have to guess.
pub fn name_colours(frame: &mut [u8]) -> Result<()> {
    let usable =
        profile(frame) == Some(0) && frame[0] & 0b1110 == 0b0010 && frame.get(1..4) == Some(&[0x49, 0x83, 0x42]);
    let Some(colours) = frame.get_mut(4).filter(|_| usable) else {
        return Err(Error::new("the encoded picture is not a VP9 keyframe"));
    };
    // Three bits for the colours, where 2 is BT.709, and one for the range, where 0 is the usual one for video.
    *colours = *colours & 0b0000_1111 | 0b0100_0000;
    Ok(())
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
    fn only_keyframes_get_colours() {
        // As Chrome and Firefox write them.
        for mut frame in [
            [0x82, 0x49, 0x83, 0x42, 0x50, 0x7f],
            [0x83, 0x49, 0x83, 0x42, 0x00, 0x7f],
        ] {
            name_colours(&mut frame).unwrap();
            assert_eq!(frame[4..], [0x40, 0x7f]);
        }
        for frame in [
            &[][..],
            &[0x82],
            &[0x86, 0x49, 0x83, 0x42, 0],
            &[0x82, 0, 0, 0, 0],
            &[0x80, 0x49, 0x83, 0x42, 0],
            &[SHOW_AGAIN],
        ] {
            assert!(name_colours(&mut frame.to_vec()).is_err(), "{frame:?}");
        }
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
