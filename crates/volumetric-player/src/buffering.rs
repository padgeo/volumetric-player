/// Seconds of the clip to have ready before playing.
const LEAST_AHEAD: f64 = 1.0;
/// The download must be expected to end this much sooner than needed.
const MARGIN: f64 = 1.2;
/// Shortest time over which to measure the download's speed. The first moments say little.
const LEAST_MEASURED_MS: f64 = 250.0;

/// How far the download and the playback are.
#[derive(Clone, Copy, Debug)]
pub struct Progress {
    /// Bytes that have arrived, and the size of the file.
    pub received: u64,
    pub bytes: u64,
    /// The next frame to show, how many have arrived, and how many there are.
    pub next: usize,
    pub ready: usize,
    pub frames: usize,
    pub fps: f64,
}

impl Progress {
    fn complete(&self) -> bool {
        self.ready >= self.frames
    }
}

/// Decides when to play a clip that is still downloading.
///
/// It waits until the rest should arrive before it is needed, so that a slow connection causes one wait at the
/// start and not many small ones.
#[derive(Debug)]
pub struct Buffering {
    waiting: bool,
    /// When measuring the speed began, and how many bytes had arrived by then.
    since: (f64, u64),
}

impl Buffering {
    pub fn new(now_ms: f64) -> Self {
        Self {
            waiting: true,
            since: (now_ms, 0),
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Playback has used up what had arrived. The speed must have dropped, so it is measured afresh.
    pub fn run_out(&mut self, now_ms: f64, p: Progress) {
        if !self.waiting && !p.complete() {
            self.waiting = true;
            self.since = (now_ms, p.received);
        }
    }

    /// Whether playback may go on.
    pub fn may_play(&mut self, now_ms: f64, p: Progress) -> bool {
        if self.waiting {
            self.waiting = !(p.complete() || self.will_last(now_ms, p));
        }
        !self.waiting
    }

    fn will_last(&self, now_ms: f64, p: Progress) -> bool {
        let (elapsed, arrived) = (now_ms - self.since.0, p.received.saturating_sub(self.since.1));
        if elapsed < LEAST_MEASURED_MS || arrived == 0 {
            return false;
        }
        let seconds_left = p.bytes.saturating_sub(p.received) as f64 * elapsed / arrived as f64 / 1000.0;
        let ahead = p.ready.saturating_sub(p.next) as f64 / p.fps;
        let to_play = p.frames.saturating_sub(p.next) as f64 / p.fps;
        ahead >= LEAST_AHEAD && seconds_left * MARGIN <= to_play
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAMES: usize = 300;
    const FRAME_BYTES: u64 = 10_000;

    /// Plays a ten-second clip of 300 kB/s. `speed` gives the kB that arrive in each millisecond.
    /// Returns when playback first started, when the download ended and how often playback stopped.
    fn play(speed: impl Fn(u32) -> f64) -> (u32, u32, u32) {
        let mut b = Buffering::new(0.0);
        let (mut received, mut shown, mut stops) = (0.0, 0.0, 0);
        let (mut started, mut ended) = (None, None);
        for ms in 0..200_000 {
            received = f64::min(received + speed(ms) * 1000.0, (FRAMES as u64 * FRAME_BYTES) as f64);
            let p = Progress {
                received: received as u64,
                bytes: FRAMES as u64 * FRAME_BYTES,
                next: shown as usize,
                ready: (received as u64 / FRAME_BYTES) as usize,
                frames: FRAMES,
                fps: 30.0,
            };
            if p.complete() {
                ended.get_or_insert(ms);
            }
            if p.next >= FRAMES {
                return (started.unwrap(), ended.unwrap(), stops);
            }
            if b.may_play(ms as f64, p) {
                started.get_or_insert(ms);
                if p.next < p.ready {
                    shown += 0.03;
                } else {
                    b.run_out(ms as f64, p);
                    stops += 1;
                }
            }
        }
        panic!("never finished: {b:?}");
    }

    #[test]
    fn a_fast_download_starts_early_and_never_stops() {
        let (start, end, stops) = play(|_| 3.0);
        assert!(start < 500 && end > 900 && stops == 0, "{start} {end} {stops}");
    }

    #[test]
    fn a_slow_download_waits_once_and_then_plays_through() {
        // Half of the speed that the clip needs: 20 s to download, 10 s to play.
        let (start, end, stops) = play(|_| 0.15);
        assert!(
            (10_000..13_000).contains(&start) && end >= 19_999 && stops == 0,
            "{start} {end} {stops}"
        );
    }

    #[test]
    fn a_download_that_slows_down_stops_only_once() {
        let (start, _, stops) = play(|ms| if ms < 1000 { 0.6 } else { 0.1 });
        assert!(start < 2500 && stops == 1, "{start} {stops}");
    }

    #[test]
    fn a_pause_in_the_download_is_survived() {
        let (_, _, stops) = play(|ms| if (1500..8000).contains(&ms) { 0.0 } else { 0.6 });
        assert_eq!(stops, 1);
    }

    #[test]
    fn a_complete_clip_plays_at_once() {
        assert_eq!(play(|_| 1e6), (0, 0, 0));
    }
}
