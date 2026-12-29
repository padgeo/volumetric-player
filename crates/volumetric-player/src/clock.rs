use volumetric_core::Fps;

/// Turns the browser's clock into a position in the clip.
///
/// Positions keep counting up when the clip loops: `position % frame_count` is the frame number.
#[derive(Debug)]
pub struct Clock {
    fps: Fps,
    /// The time at which position 0 was, or would have been, due.
    start_ms: Option<f64>,
}

impl Clock {
    pub fn new(fps: Fps) -> Self {
        Self { fps, start_ms: None }
    }

    fn length_ms(&self, positions: u64) -> f64 {
        positions as f64 * 1000.0 / self.fps.as_f64()
    }

    /// Makes `position` due exactly now.
    pub fn anchor(&mut self, now_ms: f64, position: u64) {
        self.start_ms = Some(now_ms - self.length_ms(position));
    }

    /// Carries on with another clock, which shows `by_ms` more than the one before.
    pub fn shift(&mut self, by_ms: f64) {
        self.start_ms = self.start_ms.map(|t| t + by_ms);
    }

    /// The time at which position 0 was, or would have been, due.
    pub fn start_ms(&self) -> Option<f64> {
        self.start_ms
    }

    /// Forgets the time, so that the next picture shown starts the clock again.
    pub fn stop(&mut self) {
        self.start_ms = None;
    }

    pub fn is_running(&self) -> bool {
        self.start_ms.is_some()
    }

    /// The newest position that is due.
    pub fn due(&self, now_ms: f64) -> Option<u64> {
        // The small allowance absorbs rounding when a tick lands exactly on a frame's time.
        let position = (now_ms - self.start_ms?) * self.fps.as_f64() / 1000.0 + 0.001;
        (position >= 0.0).then_some(position as u64)
    }
}

/// Timestamp given to the decoder for a position, in microseconds.
pub fn position_to_us(position: u64, fps: Fps) -> f64 {
    (position as f64 * 1e6 / fps.as_f64()).round()
}

/// The position a decoded picture belongs to.
pub fn us_to_position(us: f64, fps: Fps) -> u64 {
    (us * fps.as_f64() / 1e6).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fps(num: u32, den: u32) -> Fps {
        Fps::new(num, den).unwrap()
    }

    #[test]
    fn positions_follow_the_clock() {
        let mut c = Clock::new(fps(30, 1));
        assert_eq!(c.due(5.0), None);
        c.anchor(1000.0, 0);
        assert_eq!(
            [999.0, 1000.0, 1033.0, 1033.4, 2000.0, 1000.0 + 60_000.0].map(|t| c.due(t)),
            [None, Some(0), Some(0), Some(1), Some(30), Some(1800)]
        );
        c.anchor(9000.0, 100);
        assert_eq!(c.due(9000.0), Some(100));
        c.shift(-8000.0);
        assert_eq!(c.due(1000.0), Some(100));
        c.stop();
        c.shift(5.0);
        assert!(!c.is_running());
    }

    #[test]
    fn stepping_by_one_frame_never_skips() {
        for f in [fps(30, 1), fps(30000, 1001), fps(24, 1)] {
            let mut c = Clock::new(f);
            c.anchor(12_345.678, 0);
            for n in 0..100_000 {
                assert_eq!(c.due(12_345.678 + n as f64 * 1000.0 / f.as_f64()), Some(n));
            }
        }
    }

    #[test]
    fn positions_survive_decoder_timestamps() {
        for f in [fps(30, 1), fps(30000, 1001), fps(240, 1)] {
            // A day of looping, well past where 32-bit microseconds would overflow.
            for n in (0..20_000_000).step_by(997) {
                assert_eq!(us_to_position(position_to_us(n, f), f), n);
            }
        }
    }
}
