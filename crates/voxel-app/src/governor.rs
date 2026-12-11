//! Holding a floor under the frame rate.
//!
//! The engine traces a share of the image each frame and carries the rest
//! over (resolve.comp): a quarter by default, which is the better picture
//! in motion; an eighth, three quarters of a millisecond quicker of a
//! three-millisecond frame at 1440p; or a sixteenth, half a millisecond
//! quicker again. Which it should be depends on what the frame costs
//! here and now: the view, and what else the machine is doing. The
//! governor decides it from the frames themselves: the largest share that
//! leaves no more than one frame in a hundred slower than the floor.
//! (Standing still all three come to the same picture; the difference is
//! in how exact the moving one is: mean error against the converged
//! still, over tools/measure's eight motion paths, 24 at a quarter, 30
//! at an eighth, 36 at a sixteenth.)

use std::collections::VecDeque;

/// Frames are judged over this long (seconds) ...
const WINDOW_S: f32 = 2.0;
/// ... once there are this many of them, every so often.
const ENOUGH: usize = 150;
const CHECK_S: f32 = 0.25;
/// The rates, most of the image first: a quarter, an eighth, a sixteenth.
pub const RATES: usize = 3;
/// What going up a rate is taken to cost a frame (milliseconds) until it
/// has been measured here: from an eighth to a quarter, and from a
/// sixteenth to an eighth.
const STEP_MS: [f32; RATES - 1] = [0.9, 0.5];
/// A larger share is tried again no sooner than this after it failed
/// (seconds); the wait doubles each time it fails again, up to the most.
const RETRY_S: f32 = 4.0;
const RETRY_MOST_S: f32 = 60.0;
/// The first seconds are not judged: pipelines warming, the world's first
/// uploads. (Judged, they sent every run down a rate in its first half
/// second, to stay there.)
const WARM_S: f32 = 3.0;

pub struct Governor {
    /// No more than one frame in a hundred is to take longer (ms).
    floor_ms: f32,
    /// 0: a quarter of the image traced each frame; 1: an eighth; 2: a
    /// sixteenth.
    rate: usize,
    /// The frames of the last `WINDOW_S` at the present rate (ms).
    recent: VecDeque<f32>,
    span_s: f32,
    since_switch_s: f32,
    until_check_s: f32,
    /// What each rate saves a frame against the one above it (ms): the
    /// mean frame before a change between the two, less the mean after.
    step_ms: [f32; RATES - 1],
    /// The mean frame before the last change, and the rate it was at.
    at_switch: Option<(f32, usize)>,
    retry_s: [f32; RATES - 1],
    /// (for the record)
    frames: [u64; RATES],
    switches: u32,
    /// How long it has been at work (seconds).
    age_s: f32,
}

impl Governor {
    /// `floor_fps`: the frame rate the slowest frame in a hundred is to
    /// keep. It begins at an eighth - the middle - and goes from there
    /// as the frames say.
    pub fn new(floor_fps: f32) -> Self {
        Self {
            floor_ms: 1000.0 / floor_fps.max(1.0),
            rate: 1,
            recent: VecDeque::new(),
            span_s: 0.0,
            since_switch_s: 0.0,
            until_check_s: CHECK_S,
            step_ms: STEP_MS,
            at_switch: None,
            retry_s: [RETRY_S; RATES - 1],
            frames: [0; RATES],
            switches: 0,
            age_s: 0.0,
        }
    }

    /// The share of frames so far traced at each rate (a quarter, an
    /// eighth, a sixteenth of the image), and how often the rate changed.
    pub fn record(&self) -> ([f32; RATES], u32) {
        let all = self.frames.iter().sum::<u64>().max(1) as f32;
        (self.frames.map(|n| n as f32 / all), self.switches)
    }

    fn switch(&mut self, to: usize, mean_ms: f32) {
        self.at_switch = Some((mean_ms, self.rate));
        self.rate = to;
        self.switches += 1;
        self.recent.clear();
        self.span_s = 0.0;
        self.since_switch_s = 0.0;
    }

    // The report uses sorted[floor(0.99 * n)]. We only need to compare
    // that sample to a bound. Counting fast enough frames leaves the
    // history in time order without copying or sorting it.
    fn holds(&self, fast_enough: impl Fn(f32) -> bool) -> bool {
        let n = self.recent.len();
        self.recent.iter().filter(|&&ms| fast_enough(ms)).count() > n * 99 / 100
    }

    /// A frame took `dt_s`. Which rate is the next to be traced at (0: a
    /// quarter of the image, 1: an eighth, 2: a sixteenth)?
    pub fn frame(&mut self, dt_s: f32) -> usize {
        self.frames[self.rate] += 1;
        if self.age_s < WARM_S {
            self.age_s += dt_s;
            return self.rate;
        }
        self.since_switch_s += dt_s;
        self.recent.push_back(dt_s * 1e3);
        self.span_s += dt_s;
        while self.span_s > WINDOW_S && self.recent.len() > ENOUGH {
            self.span_s -= self.recent.pop_front().unwrap_or(0.0) * 1e-3;
        }
        self.until_check_s -= dt_s;
        if self.until_check_s > 0.0 || self.recent.len() < ENOUGH {
            return self.rate;
        }
        self.until_check_s = CHECK_S;
        let mean = (self.recent.iter().map(|&ms| f64::from(ms)).sum::<f64>()
            / self.recent.len() as f64) as f32;
        // what the last change of rate did to the mean frame, once the
        // frames since are enough to say
        if let Some((before, from)) = self.at_switch.take() {
            let (upper, step) = if from < self.rate { (from, before - mean) } else { (self.rate, mean - before) };
            // (between a tenth of a millisecond and three: the view may
            // have changed meanwhile)
            self.step_ms[upper] = step.clamp(0.1, 3.0);
        }
        if self.rate + 1 < RATES && !self.holds(|ms| ms <= self.floor_ms) {
            // This rate does not hold the floor: the next one down. (If
            // this one was tried only just now, it is tried again later
            // than last time.)
            let b = self.rate;
            self.retry_s[b] = if self.since_switch_s < 3.0 * RETRY_S {
                (self.retry_s[b] * 2.0).min(RETRY_MOST_S)
            } else {
                RETRY_S
            };
            self.switch(self.rate + 1, mean);
        } else if self.rate > 0
            && self.since_switch_s >= self.retry_s[self.rate - 1]
            && self.holds(|ms| ms + 1.15 * self.step_ms[self.rate - 1] < 0.96 * self.floor_ms)
        {
            // at the rate above, the slowest frames would still be inside
            // the floor, with a little to spare
            self.switch(self.rate - 1, mean);
        }
        self.rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn governor_matches_report_rank_including_whole_hundreds() {
        let mut g = Governor::new(250.);
        for n in [150, 199, 200, 201, 300, 1000, 1001] {
            for slow in [n / 100 - 1, n / 100, n / 100 + 1] {
                g.recent.clear();
                g.recent.resize(n - slow, 4.);
                g.recent.resize(n, 5.);
                let expected = g.recent[n * 99 / 100] <= 4.;
                g.recent.rotate_right(n / 2);
                assert_eq!(g.holds(|ms| ms <= 4.), expected, "{slow} of {n}");
                assert!(!g.holds(|ms| ms < 4.));
            }
        }
    }

    /// Frames that take `ms[rate]` at the rate the governor chooses, one
    /// in fifty of them `spike_ms` slower, for `seconds`. Returns the
    /// share of them at each rate.
    fn run(g: &mut Governor, ms: [f32; RATES], spike_ms: f32, seconds: f32) -> [f32; RATES] {
        let (mut t, mut n) = (0.0f32, 0u32);
        let mut at = [0u32; RATES];
        let mut rate = g.rate;
        while t < seconds {
            let dt = (ms[rate] + if n % 50 == 49 { spike_ms } else { 0.0 }) * 1e-3;
            at[rate] += 1;
            rate = g.frame(dt);
            t += dt;
            n += 1;
        }
        at.map(|a| a as f32 / n as f32)
    }

    #[test]
    fn the_first_seconds_are_not_judged() {
        // three seconds of frames far under the floor, then frames that
        // hold a quarter: it has not gone down for the first
        let mut g = Governor::new(250.0);
        run(&mut g, [9.0, 9.0, 9.0], 5.0, 2.9);
        assert_eq!((g.rate, g.record().1), (1, 0));
        run(&mut g, [3.0, 2.2, 1.8], 0.5, 30.0);
        assert_eq!(g.rate, 0);
    }

    #[test]
    fn a_quarter_where_it_holds_the_floor() {
        // quarter frames of 3.0 ms, the slowest 3.5: inside a floor of 250
        let mut g = Governor::new(250.0);
        let share = run(&mut g, [3.0, 2.2, 1.8], 0.5, 60.0);
        // (it begins at an eighth and is at a quarter after its first
        // seconds and the first wait)
        assert!(share[0] > 0.8 && share[2] == 0.0, "{share:?}");
        assert_eq!(g.record().1, 1);
    }

    #[test]
    fn an_eighth_where_a_quarter_does_not() {
        // quarter frames whose slowest are 4.4 ms; an eighth's, 3.6
        let mut g = Governor::new(250.0);
        let share = run(&mut g, [3.4, 2.6, 2.1], 1.0, 60.0);
        assert!(share[1] > 0.99, "{share:?}");
        assert_eq!(g.record().1, 0);
    }

    #[test]
    fn a_sixteenth_where_an_eighth_does_not() {
        // an eighth's slowest frames are 4.2 ms; a sixteenth's, 3.7
        let mut g = Governor::new(250.0);
        let share = run(&mut g, [3.3, 2.5, 2.0], 1.7, 60.0);
        assert!(share[2] > 0.9, "{share:?}");
        assert!(g.record().1 <= 2, "{}", g.record().1);
    }

    #[test]
    fn a_rate_that_fails_is_not_tried_at_once_again() {
        // What an eighth saves is taken for 0.9 ms until measured, and
        // here it is 1.6: a quarter looks affordable, is tried, fails,
        // and - the step now known - is not tried again.
        let mut g = Governor::new(250.0);
        let share = run(&mut g, [3.9, 2.3, 1.9], 0.5, 60.0);
        assert!(share[1] > 0.95, "{share:?}");
        assert!(g.record().1 <= 2, "{}", g.record().1);
    }

    #[test]
    fn it_follows_the_load() {
        let mut g = Governor::new(250.0);
        // light: a quarter
        run(&mut g, [2.8, 2.0, 1.6], 0.4, 20.0);
        assert_eq!(g.rate, 0);
        // the view grows heavy: an eighth once the slow frames are one in
        // a hundred of the last two seconds - a second or so
        let share = run(&mut g, [3.8, 2.9, 2.4], 0.6, 10.0);
        assert!(g.rate == 1 && share[1] > 0.8, "{share:?}");
        // and light again: back to a quarter
        run(&mut g, [2.8, 2.0, 1.6], 0.4, 30.0);
        assert_eq!(g.rate, 0);
    }
}
