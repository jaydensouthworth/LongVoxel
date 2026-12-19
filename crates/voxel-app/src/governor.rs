//! Holding a floor under the frame rate.
//!
//! Trace the largest share of the image that can sustain the requested
//! 1% low. Wall times decide whether a rate is affordable. Recent GPU
//! pass timings help predict the cost of doubling the number of fresh
//! samples, so fast scenes and smaller windows can reach full tracing.
//! All lower rates still reconstruct at native output resolution.

use std::collections::VecDeque;

/// Frames are judged over this long (seconds) ...
const WINDOW_S: f32 = 2.0;
/// ... once there are this many of them, every so often.
const ENOUGH: usize = 150;
const CHECK_S: f32 = 0.25;
/// Index by log2 of the number of frames to trace every pixel.
/// The five indices match the primary shader's full through 1/16 rates.
pub const RATES: usize = 5;
const EIGHTH: usize = 3;
/// Estimated cost of doubling the active rate without GPU timings.
const STEP_MS: [f32; RATES - 1] = [1.8, 1.25, 0.9, 0.5];
/// Schedule, traversal and shading scale with the number of fresh
/// rays. Queue setup, empty sky and divergent lanes make the incremental
/// cost smaller than another entire pass. The half-rate resolve also
/// does extra reconstruction work compared with quarter or full.
const STEP_RATIO: [f32; RATES - 1] = [0.75, 0.80, 0.65, 0.7];
/// After a cut, respond quickly to a sustained overload. One or two
/// long frames alone still go through the ordinary percentile window.
const BURST: usize = 12;
/// Frames that are this far over the floor, this many running, are not
/// waited out to eight of twelve. A view that turns heavy at a rate that
/// held a moment ago does it from one frame to the next (the loop over
/// a market town at half the image a frame, 2026-12-16: 3.8 ms, then eleven
/// frames of 7.4 to 7.7 before the rate was cut); two more frames are in
/// flight whenever the cut comes.
const FAR: f32 = 1.2;
const FAR_RUN: usize = 4;
/// A larger share is tried again no sooner than this after it failed
/// (seconds); the wait doubles each time it fails again, up to the most.
const RETRY_S: f32 = 4.0;
/// A first attempt has no failure to back off from. A short sample
/// window lets a cheap scene climb all three steps during warmup.
const PROBE_S: f32 = 0.65;
const RETRY_MOST_S: f32 = 60.0;
/// Ignore the first uploads entirely, then allow early promotions.
/// Until warmup ends, startup stalls can't demote the initial rate
/// or put a long retry penalty on it.
const IGNORE_S: f32 = 0.45;
const WARM_S: f32 = 3.0;

#[derive(Clone, Copy)]
struct Sample {
    wall_s: f32,
    cost_ms: f32,
}

/// A Wayland surface may be created before an output is associated with
/// it. Learn the refresh only from runs of evenly spaced FIFO presents
/// where the GPU is idle for at least half a frame. A slow render or
/// occasional missed vblank must never buy the controller more time.
#[derive(Default)]
struct Cadence {
    intervals: [f32; 32],
    fill: usize,
    period_ms: f32,
}
impl Cadence {
    fn observe(&mut self, dt_s: f32, gpu_ms: f32) -> f32 {
        let wall = 1e3 * dt_s;
        if !(1.0..=100.).contains(&wall) || 2. * gpu_ms > wall {
            self.fill = 0;
            return self.period_ms;
        }
        self.intervals[self.fill] = wall;
        self.fill += 1;
        if self.fill == self.intervals.len() {
            self.fill = 0;
            self.intervals.sort_unstable_by(f32::total_cmp);
            let middle = self.intervals[16];
            if self.intervals[28] - self.intervals[3] < 0.08 * middle
                && (self.period_ms == 0. || middle < self.period_ms * 0.9)
            {
                self.period_ms = middle;
            }
        }
        self.period_ms
    }
}

pub struct Governor {
    /// No more than one frame in a hundred is to take longer (ms).
    floor_ms: f32,
    cadence: Cadence,
    rate: usize,
    slowest: usize,
    /// Moving average for the rate in use, based on completed frames.
    work_ms: Option<f32>,
    /// Fraction of the configured limit for additional light cache samples.
    refinement: f32,
    /// Keep the window in wall seconds even when vsync limits presents.
    recent: VecDeque<Sample>,
    span_s: f32,
    since_switch_s: f32,
    until_check_s: f32,
    /// What each rate saves a frame against the one above it (ms): the
    /// mean frame before a change between the two, less the mean after.
    step_ms: [Option<f32>; RATES - 1],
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
    /// keep. Begin at an eighth to leave room during startup.
    pub fn new(floor_fps: f32) -> Self {
        Self {
            floor_ms: 1000.0 / floor_fps.max(1.0),
            cadence: Cadence::default(),
            rate: EIGHTH,
            slowest: RATES - 1,
            work_ms: None,
            refinement: 1.0,
            recent: VecDeque::new(),
            span_s: 0.0,
            since_switch_s: 0.0,
            until_check_s: CHECK_S,
            step_ms: [None; RATES - 1],
            at_switch: None,
            retry_s: [PROBE_S; RATES - 1],
            frames: [0; RATES],
            switches: 0,
            age_s: 0.0,
        }
    }

    /// The mode it holds now, for a frame it is not shown.
    pub fn current(&self) -> usize {
        self.rate
    }

    /// Reset counts at the benchmark boundary without resetting adaptation.
    pub fn start_measurement(&mut self) {
        self.frames = [0; RATES];
        self.switches = 0;
    }

    /// Record the mode actually submitted, including full-rate lens resets.
    pub fn submitted(&mut self, mode: usize) {
        self.frames[mode] += 1;
    }

    /// Limit the longest sample cycle, including the very first frame.
    /// The controller still measures the actual intervals if even the
    /// slowest permitted mode cannot meet its time budget.
    pub fn with_slowest(mut self, mode: usize) -> Self {
        self.slowest = mode.min(RATES - 1);
        self.rate = self.rate.min(self.slowest);
        self
    }

    /// A completed frame's scheduling, tracing and shading cost. Ignore
    /// a few in-flight frames after a switch. Wall samples are never dropped.
    pub fn observe_work(&mut self, ms: f32) {
        if self.recent.len() >= 8 && ms.is_finite() && ms > 0. {
            self.work_ms = Some(self.work_ms.map_or(ms, |avg| avg + (ms - avg) / 32.));
        }
    }

    /// Reserve time for the other passes before improving light texels
    /// which already have an estimate. New surfaces still get their first
    /// sample immediately, even during rapid travel. The GPU distributes
    /// this budget across the picture using its existing request lottery.
    pub fn light_budget(&mut self, limit: u32, light_ms: f32, gpu_ms: f32) -> u32 {
        if gpu_ms.is_finite() && light_ms > 0. && gpu_ms >= light_ms {
            let other = gpu_ms - light_ms;
            // Leave headroom for expensive views and the presentation tail.
            // Never starve refinement when the other passes run over.
            let goal = (0.78 * self.floor_ms - other)
                .clamp(0.10 * self.floor_ms, 0.32 * self.floor_ms);
            if light_ms > 1.15 * goal {
                self.refinement *= (goal / light_ms).max(0.5);
            } else if light_ms < 0.78 * goal {
                // Completed draws can lag the budget decision by a few
                // frames. Increase gradually to avoid repeated bursts.
                self.refinement = (self.refinement * 1.06).min(1.);
            }
        }
        let floor = limit.min(8192);
        self.refinement = self.refinement.max(floor as f32 / limit.max(1) as f32);
        ((limit as f32 * self.refinement) as u32).clamp(floor, limit)
    }

    fn next_cost(&self) -> f32 {
        let upper = self.rate - 1;
        let measured = self.step_ms[upper];
        let Some(work) = self.work_ms else {
            return measured.unwrap_or(STEP_MS[upper]);
        };
        let estimate = STEP_RATIO[upper] * work;
        // Keep some weight on a known, measured step. A stale step
        // after a large load change should not pin the rate indefinitely.
        measured.map_or(estimate, |step| {
            estimate + 0.35 * (step - estimate).clamp(-0.4 * estimate, estimate)
        })
    }

    /// Normalized shares for all five modes and the number of rate changes.
    pub fn record(&self) -> ([f32; RATES], u32) {
        let all = self.frames.iter().sum::<u64>().max(1) as f32;
        (self.frames.map(|n| n as f32 / all), self.switches)
    }

    fn switch(&mut self, to: usize, mean_ms: f32) {
        self.at_switch = Some((mean_ms, self.rate));
        self.rate = to;
        self.work_ms = None;
        self.switches += 1;
        self.recent.clear();
        self.span_s = 0.0;
        self.since_switch_s = 0.0;
    }

    fn slower(&mut self, mean: f32) {
        let b = self.rate;
        self.retry_s[b] = if self.retry_s[b] >= RETRY_S && self.since_switch_s < 3.0 * RETRY_S {
            (self.retry_s[b] * 2.0).min(RETRY_MOST_S)
        } else {
            RETRY_S
        };
        self.switch(b + 1, mean);
    }

    // The report uses sorted[floor(0.99 * n)]. We only need to compare
    // that sample to a bound. Counting fast enough frames leaves the
    // history in time order without copying or sorting it.
    fn holds(&self, fast_enough: impl Fn(f32) -> bool) -> bool {
        let n = self.recent.len();
        self.recent
            .iter()
            .filter(|sample| fast_enough(sample.cost_ms))
            .count()
            > n * 99 / 100
    }

    /// Observe a wall interval and choose the next sampling mode.
    pub fn frame(&mut self, dt_s: f32) -> usize {
        self.advance(dt_s, dt_s * 1e3, self.floor_ms)
    }

    /// FIFO includes waiting for the next refresh in the wall interval.
    /// Taking that idle time as overload would pin a 60 Hz display to
    /// 1/16 forever. Leave one eighth of the slower of the refresh and
    /// requested intervals for the host. Benchmark reporting always
    /// measures actual wall intervals, including waits.
    pub fn fifo_frame(&mut self, dt_s: f32, refresh_ms: f32, gpu_ms: f32) -> usize {
        if !gpu_ms.is_finite() || gpu_ms <= 0. {
            return self.frame(dt_s);
        }
        let period = if refresh_ms > 0. {
            refresh_ms
        } else {
            self.cadence.observe(dt_s, gpu_ms)
        };
        self.advance(dt_s, gpu_ms, self.floor_ms.max(period) * 0.875)
    }

    fn advance(&mut self, dt_s: f32, cost_ms: f32, budget_ms: f32) -> usize {
        if self.age_s < WARM_S {
            self.age_s += dt_s;
            if self.age_s < IGNORE_S {
                return self.rate;
            }
            if self.age_s >= WARM_S && self.rate == EIGHTH.min(self.slowest) {
                self.recent.clear();
                self.span_s = 0.;
            }
        }
        let can_drop = self.rate < self.slowest && (self.age_s >= WARM_S || self.rate < EIGHTH);
        self.since_switch_s += dt_s;
        self.recent.push_back(Sample {
            wall_s: dt_s,
            cost_ms,
        });
        self.span_s += dt_s;
        while self.span_s > WINDOW_S && self.recent.len() > ENOUGH {
            self.span_s -= self.recent.pop_front().unwrap().wall_s;
        }
        if can_drop
            && self.recent.len() >= BURST
            && cost_ms > budget_ms
            && self
                .recent
                .iter()
                .rev()
                .take(BURST)
                .filter(|t| t.cost_ms > budget_ms)
                .count()
                >= 8
        {
            let mean = self
                .recent
                .iter()
                .rev()
                .take(BURST)
                .map(|s| s.cost_ms)
                .sum::<f32>()
                / BURST as f32;
            self.slower(mean);
            return self.rate;
        }
        if can_drop
            && self.recent.len() >= FAR_RUN
            && self.recent.iter().rev().take(FAR_RUN).all(|t| t.cost_ms > FAR * budget_ms)
        {
            let mean = self.recent.iter().rev().take(FAR_RUN).map(|s| s.cost_ms).sum::<f32>()
                / FAR_RUN as f32;
            self.slower(mean);
            return self.rate;
        }
        self.until_check_s -= dt_s;
        if self.until_check_s > 0.0 || self.recent.len() < ENOUGH {
            return self.rate;
        }
        self.until_check_s = CHECK_S;
        let mean = (self
            .recent
            .iter()
            .map(|s| f64::from(s.cost_ms))
            .sum::<f64>()
            / self.recent.len() as f64) as f32;
        // what the last change of rate did to the mean frame, once the
        // frames since are enough to say
        if let Some((before, from)) = self.at_switch.take() {
            let (upper, step) = if from < self.rate {
                (from, before - mean)
            } else {
                (self.rate, mean - before)
            };
            // (between a tenth of a millisecond and three: the view may
            // have changed meanwhile)
            self.step_ms[upper] = Some(step.clamp(0.1, 3.0));
        }
        if can_drop && !self.holds(|ms| ms <= budget_ms) {
            // This rate does not hold the floor: the next one down. (If
            // this one was tried only just now, it is tried again later
            // than last time.)
            self.slower(mean);
        } else if self.rate > 0 && self.since_switch_s >= self.retry_s[self.rate - 1] && {
            let extra = 1.15 * self.next_cost();
            self.holds(|ms| ms + extra < 0.96 * budget_ms)
        } {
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
    fn lighting_sheds_extra_samples_then_recovers_with_headroom() {
        let mut g = Governor::new(180.);
        let limit = 1 << 17;
        assert_eq!(g.light_budget(limit, 1., 2.), limit);
        for _ in 0..8 {
            g.light_budget(limit, 3., 9.);
        }
        assert_eq!(g.light_budget(limit, 3., 9.), 8192);
        assert_eq!(g.light_budget(limit, f32::NAN, 0.), 8192);
        let recovering = g.light_budget(limit, 0.2, 3.);
        assert!((8192..9000).contains(&recovering));
        for _ in 0..80 {
            g.light_budget(limit, 0.3, 3.);
        }
        assert_eq!(g.light_budget(limit, 0.3, 3.), limit);
        assert_eq!(g.light_budget(1024, 3., 9.), 1024);
        assert_eq!(g.light_budget(0, 1., 4.), 0);
    }

    #[test]
    fn adaptive_floor_survives_startup_overload_and_recovery() {
        for cap in 0..RATES {
            let mut g = Governor::new(175.).with_slowest(cap);
            for _ in 0..720 {
                assert!(g.frame(0.012) <= cap);
            }
            assert_eq!(g.rate, cap);
            for _ in 0..14_000 {
                g.observe_work(0.2);
                assert!(g.frame(0.002) <= cap);
            }
            assert_eq!(g.rate, 0);
            for _ in 0..86 {
                assert!(g.frame(0.010) <= cap);
            }
            assert_eq!(g.rate, cap);
        }
    }

    #[test]
    fn cheap_scenes_can_use_every_pixel_and_a_cut_throttles_promptly() {
        let mut g = Governor::new(280.);
        while g.age_s < WARM_S && g.rate != 0 {
            let cost = [0.82, 0.51, 0.36, 0.24, 0.2][g.rate];
            g.observe_work(cost);
            let mode = g.frame((1.24 + cost) * 0.001);
            g.submitted(mode);
        }
        assert!(g.age_s < WARM_S);
        assert_eq!(g.rate, 0);
        assert_eq!(g.switches, 3);
        g.start_measurement();
        assert_eq!(g.record(), ([0.; RATES], 0));
        // (the scene turns heavy: 6 ms with every pixel traced, 3 ms
        // with every second one. Frames this far over the floor are cut
        // after four, so a cost that did not fall would be cut again.)
        for _ in 0..12 {
            let mode = g.frame([0.006, 0.003, 0.003, 0.003, 0.003][g.rate]);
            g.submitted(mode);
        }
        assert_eq!(g.rate, 1);
        assert_eq!(g.record().1, 1);
        assert_eq!(g.frames.iter().sum::<u64>(), 12);
        assert!(g.record().0[0] > 0. && g.record().0[1] > 0.);
    }

    #[test]
    fn a_view_that_turns_heavy_is_cut_within_a_few_frames() {
        let mut g = Governor::new(180.);
        // (half the image a frame holds the floor with room to spare)
        let cost = |rate: usize, heavy: bool| [6.4f32, 4.2, 3.0, 2.4, 2.0][rate] * if heavy { 1.8 } else { 1. };
        for _ in 0..3000 {
            g.frame(cost(g.rate, false) * 1e-3);
        }
        let before = g.rate;
        assert!(before <= 1, "{before}");
        let mut over = 0;
        for _ in 0..40 {
            let ms = cost(g.rate, true);
            over += u32::from(ms > 1000. / 180.);
            g.frame(ms * 1e-3);
        }
        assert!(g.rate > before);
        // (four to see it at each rate it has to leave)
        assert!(over <= 4 * (g.rate - before) as u32, "{over}");
        // Three such frames running cut nothing.
        let mut g = Governor::new(180.);
        for _ in 0..3000 {
            g.frame(cost(g.rate, false) * 1e-3);
        }
        let (rate, switches) = (g.rate, g.switches);
        for n in 0..300 {
            g.frame(if n < 3 { 0.009 } else { cost(g.rate, false) * 1e-3 });
        }
        assert_eq!((g.rate, g.switches), (rate, switches));
    }

    #[test]
    fn fifo_separates_present_waits_from_rendering_cost() {
        for (hz, expected) in [(60., 0), (144., 1), (240., 2), (360., 3)] {
            let mut g = Governor::new(280.);
            for _ in 0..5000 {
                let busy: f32 = [7.3, 5.4, 3.5, 2.42, 1.9][g.rate];
                let refresh: f32 = 1000. / hz;
                let wall = (busy / refresh).ceil() * refresh * 1e-3;
                g.fifo_frame(wall, refresh, busy);
            }
            assert_eq!(g.rate, expected, "{hz} Hz");
            assert!(g.span_s < 2.51);
        }
    }

    #[test]
    fn missing_output_period_requires_regular_idle_frames() {
        let mut g = Governor::new(280.);
        for n in 0..256 {
            g.fifo_frame(if n % 2 == 0 { 0.0167 } else { 0.012 }, 0., 2.);
        }
        assert_eq!(g.cadence.period_ms, 0.);
        for _ in 0..256 {
            g.fifo_frame(1. / 60., 0., 13.);
        }
        assert_eq!(g.cadence.period_ms, 0.);
        for _ in 0..6000 {
            g.fifo_frame(1. / 60., 0., [7., 5., 4., 2., 1.][g.rate]);
        }
        assert_eq!(g.rate, 0);
        for _ in 0..512 {
            g.fifo_frame(1. / 30., 0., 10.);
        }
        assert!((g.cadence.period_ms - 1000. / 60.).abs() < 0.01);
        for _ in 0..512 {
            g.fifo_frame(1. / 120., 0., 3.);
        }
        assert!((g.cadence.period_ms - 1000. / 120.).abs() < 0.01);
    }

    #[test]
    fn measured_work_distinguishes_frames_with_equal_wall_time() {
        for (cost, expected) in [(1.15, EIGHTH), (0.48, 2)] {
            let mut g = Governor::new(280.);
            for _ in 0..8000 {
                g.observe_work(if g.rate == EIGHTH { cost } else { cost * 2. });
                g.frame(if g.rate == EIGHTH { 0.0028 } else { 0.0032 });
            }
            assert_eq!(g.rate, expected);
        }
    }

    #[test]
    fn governor_matches_report_rank_including_whole_hundreds() {
        let mut g = Governor::new(250.);
        for n in [150, 199, 200, 201, 300, 1000, 1001] {
            for slow in [n / 100 - 1, n / 100, n / 100 + 1] {
                g.recent.clear();
                g.recent.resize(
                    n - slow,
                    Sample {
                        wall_s: 0.004,
                        cost_ms: 4.,
                    },
                );
                g.recent.resize(
                    n,
                    Sample {
                        wall_s: 0.005,
                        cost_ms: 5.,
                    },
                );
                let expected = g.recent[n * 99 / 100].cost_ms <= 4.;
                g.recent.rotate_right(n / 2);
                assert_eq!(g.holds(|ms| ms <= 4.), expected, "{slow} of {n}");
                assert!(!g.holds(|ms| ms < 4.));
            }
        }
    }

    /// Frames that take `ms[rate]` at the rate the governor chooses, one
    /// in fifty of them `spike_ms` slower, for `seconds`. Returns the
    /// share of them at each rate.
    fn run(g: &mut Governor, sparse: [f32; 3], spike_ms: f32, seconds: f32) -> [f32; 3] {
        let [q, e, s] = sparse;
        let ms = [q + 3.05, q + 1.25, q, e, s];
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
        [at[2], at[3], at[4]].map(|a| a as f32 / n as f32)
    }

    #[test]
    fn the_first_seconds_are_not_judged() {
        // three seconds of frames far under the floor, then frames that
        // hold a quarter: it has not gone down for the first
        let mut g = Governor::new(250.0);
        run(&mut g, [9.0, 9.0, 9.0], 5.0, 2.9);
        assert_eq!((g.rate, g.record().1), (EIGHTH, 0));
        run(&mut g, [3.0, 2.2, 1.8], 0.5, 30.0);
        assert_eq!(g.rate, 2);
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
        assert_eq!(g.rate, 2);
        // the view grows heavy: an eighth once the slow frames are one in
        // a hundred of the last two seconds - a second or so
        let share = run(&mut g, [3.8, 2.9, 2.4], 0.6, 10.0);
        assert!(g.rate == EIGHTH && share[1] > 0.8, "{share:?}");
        // and light again: back to a quarter
        run(&mut g, [2.8, 2.0, 1.6], 0.4, 30.0);
        assert_eq!(g.rate, 2);
    }
}
