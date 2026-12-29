/// A constant frame rate, as a fraction so that 29.97 fps is exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fps {
    num: u32,
    den: u32,
}

impl Fps {
    /// Accepts 1 to 240 fps. Whole milliseconds still tell frames apart in that range.
    pub fn new(num: u32, den: u32) -> Option<Self> {
        let valid = den > 0 && num >= den && num as u64 <= 240 * den as u64;
        valid.then_some(Self { num, den })
    }

    pub fn num(self) -> u32 {
        self.num
    }

    pub fn den(self) -> u32 {
        self.den
    }

    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    /// The timestamp stored for a frame, in whole milliseconds.
    pub fn frame_to_ms(self, frame: u32) -> u64 {
        let num = self.num as u64;
        (frame as u64 * 1000 * self.den as u64 + num / 2) / num
    }

    /// The frame a stored timestamp belongs to. `None` if the number does not fit.
    pub fn ms_to_frame(self, ms: u64) -> Option<u32> {
        let unit = 1000 * self.den as u128;
        u32::try_from((ms as u128 * self.num as u128 + unit / 2) / unit).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_frame_survives_rounding_to_milliseconds() {
        for (num, den) in [
            (1, 1),
            (24, 1),
            (24000, 1001),
            (25, 1),
            (30, 1),
            (30000, 1001),
            (60, 1),
            (240, 1),
        ] {
            let fps = Fps::new(num, den).unwrap();
            for frame in (0..20_000).chain([1_000_000, u32::MAX]) {
                assert_eq!(
                    fps.ms_to_frame(fps.frame_to_ms(frame)),
                    Some(frame),
                    "{num}/{den} frame {frame}"
                );
            }
        }
    }

    #[test]
    fn thirty_fps_uses_the_expected_milliseconds() {
        let fps = Fps::new(30, 1).unwrap();
        assert_eq!([0, 1, 2, 3].map(|n| fps.frame_to_ms(n)), [0, 33, 67, 100]);
    }

    #[test]
    fn rejects_unusable_rates_and_times() {
        for (num, den) in [(0, 1), (30, 0), (0, 0), (241, 1), (1, 2)] {
            assert_eq!(Fps::new(num, den), None);
        }
        assert_eq!(Fps::new(30, 1).unwrap().ms_to_frame(u64::MAX), None);
    }
}
