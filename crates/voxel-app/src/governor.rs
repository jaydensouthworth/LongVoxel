//! Holding a floor under the frame rate.
//!
//! The engine traces a share of the image each frame and carries the rest
//! over (resolve.comp): a quarter by default, which is the better picture
//! in motion, or an eighth, which is the faster frame - three quarters of
//! a millisecond of a three-millisecond frame at 1440p. Which it should
//! be depends on what the frame costs here and now: the view, and what
//! else the machine is doing. The governor decides it from the frames
//! themselves: an eighth while a quarter would leave more than one frame
//! in a hundred slower than the floor, a quarter while it would not.
//! (Standing still the two come to the same picture; the difference is
//! in how exact the moving one is.)

use std::collections::VecDeque;

/// Frames are judged over this long (seconds) ...
const WINDOW_S: f32 = 2.0;
/// ... once there are this many of them, every so often.
const ENOUGH: usize = 150;
const CHECK_S: f32 = 0.25;
/// What going from an eighth back to a quarter is taken to cost a frame
/// (milliseconds) until it has been measured here.
const STEP_MS: f32 = 0.9;
/// A quarter is tried again no sooner than this after it failed (seconds);
/// the wait doubles each time it fails again, up to the most.
const RETRY_S: f32 = 4.0;
const RETRY_MOST_S: f32 = 60.0;

pub struct Governor {
    /// No more than one frame in a hundred is to take longer (ms).
    floor_ms: f32,
    eighth: bool,
    /// The frames of the last `WINDOW_S` at the present rate (ms).
    recent: VecDeque<f32>,
    span_s: f32,
    since_switch_s: f32,
    until_check_s: f32,
    /// What an eighth saves a frame against a quarter (ms): the mean
    /// frame before the last change, less the mean frame after.
    step_ms: f32,
    mean_at_switch_ms: Option<f32>,
    retry_s: f32,
    /// (for the record)
    frames: u64,
    frames_eighth: u64,
    switches: u32,
}

impl Governor {
    /// `floor_fps`: the frame rate the slowest frame in a hundred is to
    /// keep. It begins at an eighth, and goes to a quarter when the
    /// frames have shown there is room: a floor is held from the first
    /// frame, not found out by going through it.
    pub fn new(floor_fps: f32) -> Self {
        Self {
            floor_ms: 1000.0 / floor_fps.max(1.0),
            eighth: true,
            recent: VecDeque::new(),
            span_s: 0.0,
            since_switch_s: 0.0,
            until_check_s: CHECK_S,
            step_ms: STEP_MS,
            mean_at_switch_ms: None,
            retry_s: RETRY_S,
            frames: 0,
            frames_eighth: 0,
            switches: 0,
        }
    }

    /// The share of frames so far traced at an eighth, and how often the
    /// rate has changed.
    pub fn record(&self) -> (f32, u32) {
        (self.frames_eighth as f32 / self.frames.max(1) as f32, self.switches)
    }

    fn switch(&mut self, mean_ms: f32) {
        self.eighth = !self.eighth;
        self.switches += 1;
        self.mean_at_switch_ms = Some(mean_ms);
        self.recent.clear();
        self.span_s = 0.0;
        self.since_switch_s = 0.0;
    }

    /// A frame took `dt_s`. Is the next to trace an eighth of the image
    /// (true) or a quarter?
    pub fn frame(&mut self, dt_s: f32) -> bool {
        self.frames += 1;
        self.frames_eighth += self.eighth as u64;
        self.since_switch_s += dt_s;
        self.recent.push_back(dt_s * 1e3);
        self.span_s += dt_s;
        while self.span_s > WINDOW_S && self.recent.len() > ENOUGH {
            self.span_s -= self.recent.pop_front().unwrap_or(0.0) * 1e-3;
        }
        self.until_check_s -= dt_s;
        if self.until_check_s > 0.0 || self.recent.len() < ENOUGH {
            return self.eighth;
        }
        self.until_check_s = CHECK_S;
        let mut sorted: Vec<f32> = self.recent.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        // the slowest frame in a hundred: all but one in a hundred are
        // no slower
        let low = sorted[((sorted.len() * 99).div_ceil(100)).saturating_sub(1)];
        let mean = sorted.iter().sum::<f32>() / sorted.len() as f32;
        // what the last change of rate did to the mean frame, once the
        // frames since are enough to say
        if let Some(before) = self.mean_at_switch_ms.take() {
            let step = if self.eighth { before - mean } else { mean - before };
            // (between a tenth of a millisecond and three: the view may
            // have changed meanwhile)
            self.step_ms = step.clamp(0.1, 3.0);
        }
        if !self.eighth {
            if low > self.floor_ms {
                // A quarter does not hold the floor. (If it was tried only
                // just now, it is tried again later than last time.)
                self.retry_s = if self.since_switch_s < 3.0 * RETRY_S {
                    (self.retry_s * 2.0).min(RETRY_MOST_S)
                } else {
                    RETRY_S
                };
                self.switch(mean);
            }
        } else if self.since_switch_s >= self.retry_s
            && low + 1.15 * self.step_ms < 0.96 * self.floor_ms
        {
            // at a quarter the slowest frames would still be inside the
            // floor, with a little to spare
            self.switch(mean);
        }
        self.eighth
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames of `quarter_ms` or `eighth_ms` as the governor chooses, one
    /// in fifty of them `spike_ms` slower, for `seconds`. Returns the
    /// share of them at an eighth.
    fn run(g: &mut Governor, quarter_ms: f32, eighth_ms: f32, spike_ms: f32, seconds: f32) -> f32 {
        let (mut t, mut n, mut e) = (0.0f32, 0u32, 0u32);
        let mut eighth = true;
        while t < seconds {
            let dt = (if eighth { eighth_ms } else { quarter_ms } + if n % 50 == 49 { spike_ms } else { 0.0 }) * 1e-3;
            e += eighth as u32;
            eighth = g.frame(dt);
            t += dt;
            n += 1;
        }
        e as f32 / n as f32
    }

    #[test]
    fn a_quarter_where_it_holds_the_floor() {
        // quarter frames of 3.0 ms, the slowest 3.5: inside a floor of 250
        let mut g = Governor::new(250.0);
        let share = run(&mut g, 3.0, 2.2, 0.5, 30.0);
        // (it begins at an eighth and is at a quarter after the first wait)
        assert!(share < 0.2, "{share}");
        assert_eq!(g.record().1, 1);
    }

    #[test]
    fn an_eighth_where_a_quarter_does_not() {
        // quarter frames whose slowest are 4.4 ms; an eighth's, 3.6
        let mut g = Governor::new(250.0);
        let share = run(&mut g, 3.4, 2.6, 1.0, 60.0);
        assert!(share > 0.99, "{share}");
        assert_eq!(g.record().1, 0);
    }

    #[test]
    fn a_quarter_that_fails_is_not_tried_at_once_again() {
        // What an eighth saves is taken for 0.9 ms until measured, and
        // here it is 1.6: a quarter looks affordable, is tried, fails,
        // and - the step now known - is not tried again.
        let mut g = Governor::new(250.0);
        let share = run(&mut g, 3.9, 2.3, 0.5, 60.0);
        assert!(share > 0.95, "{share}");
        assert!(g.record().1 <= 2, "{}", g.record().1);
    }

    #[test]
    fn it_follows_the_load() {
        let mut g = Governor::new(250.0);
        // light: a quarter
        run(&mut g, 2.8, 2.0, 0.4, 20.0);
        assert!(!g.eighth);
        // the view grows heavy: an eighth once the slow frames are one in
        // a hundred of the last two seconds - a second or so
        let share = run(&mut g, 3.8, 2.9, 0.6, 10.0);
        assert!(g.eighth && share > 0.8, "{share}");
        // and light again: back to a quarter
        run(&mut g, 2.8, 2.0, 0.4, 30.0);
        assert!(!g.eighth);
    }
}
