//! A driver's housekeeping that comes round on a regular beat.
//!
//! NVIDIA 595.71 on Wayland keeps a ring of 1024 entries and enters five
//! of them a frame as this viewer draws: one for the submission, one for
//! the semaphore it waits for and three for the present. (Other
//! submissions enter theirs.) The call that wraps the ring spends
//! 1.6-2.0 ms on the processor before it returns. It is in no system call
//! the while (`LV_WATCH_PRESENT`), holds a lock that a submit on a second
//! queue from another thread waits for just as long, and does not care
//! how large the window is, how many images the swapchain has or how many
//! timestamps a frame writes (2026-12-16, fullscreen 2560x1440 and a
//! tiled 1224x1388). So one draw in about 200 stalls.
//!
//! The present and the submit are made while the GPU has nothing to do:
//! the last frame is finished and the next not yet submitted. The stall
//! held the next frame back by its whole length, and those draws were
//! about half of the slowest 1%.
//!
//! Here the ring is made to wrap in a call that nobody waits for: a
//! submission of no work, sent while the frame before is still on the
//! GPU and this thread would only be waiting for it. The present and the
//! submit that follow go through at their usual speed.
//!
//! A call wraps the ring early when the entries it may need do not fit
//! before the end, and a present asks for more room than it enters. So a
//! submission that enters a few passes the place where the present after
//! it then stalls: with rows of 16 semaphores, six times over in a draw,
//! 18 stalls of 73 still fell in the present straight after (a walk in
//! a market town, 48 s, the same count in four runs), and with rows of 48,
//! 36 of 81. A submission that waits for 128 semaphores asks for more
//! room than the present does: of 76 stalls it drew 75, each with the
//! first one sent, and the last came before the beat was known.
//!
//! How near the wrap is cannot be read, and what else enters the ring is
//! not counted. So the decoys begin some draws before the stall is
//! expected and one is sent in every draw until it comes. Where they
//! begin is moved by what happens: later for each one that drew nothing,
//! earlier if a stall got in first.
use ash::vk;

/// A submit or a present that took this long (ms) stalled. Either is a
/// fiftieth of a millisecond as a rule, and under a tenth in its slowest
/// 1%.
pub(super) const STALL_MS: f32 = 1.0;

/// A beat shorter than this many draws is not followed.
const SHORTEST: u32 = 32;

/// Stalls this few draws apart are one event: the driver sometimes takes
/// two draws running over it.
const ECHO: u32 = 4;

/// How much of the frame before's time on the GPU has to be left for a
/// decoy (seconds). A stall that outlasts it is hidden in part.
pub(super) const ROOM_S: f32 = 0.0012;

/// How many draws before the expected stall the decoys first begin.
/// What else enters the ring brings a stall forward by up to thirty
/// draws (a flight over a market town, 2026-12-16: 139 to 171 draws from
/// one to the next, left alone, at six entries a frame).
const EARLY: u32 = 24;

/// A stall that has not come this many draws after the decoys began is
/// not coming.
const OVERDUE: u32 = 48;

/// How many semaphores a decoy signals and then waits for.
const WIDTH: usize = 128;

/// After this many stalls running that decoys were sent for and did not
/// draw, no more are sent: whatever stalls there is not moved by them.
const FUTILE: u32 = 6;

/// Submissions of no work at all, two at a time: the first signals a row
/// of semaphores and the second waits for them all. They pass through
/// the same queue as the frames and cost the GPU nothing; the present
/// after them takes 0.04 ms longer.
#[derive(Default)]
pub(super) struct Decoys {
    semaphores: Vec<vk::Semaphore>,
}

impl Decoys {
    /// Sends the pair. The longer of the two calls (ms).
    pub(super) fn draw(&mut self, d: &ash::Device, queue: vk::Queue) -> ash::prelude::VkResult<f32> {
        // (Tried and dropped: half a pair in every draw, signalling in
        // one and waiting in the next, so that no stall needs to be
        // foreseen. At 129 entries a draw the ring wraps every eighth
        // draw: 636 stalls in a loop of 8,900 draws against some 75,
        // and 174 of them still fell in the present.)
        while self.semaphores.len() < WIDTH {
            self.semaphores
                .push(unsafe { d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)? });
        }
        let row: Vec<_> = self
            .semaphores
            .iter()
            .map(|&semaphore| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(semaphore)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            })
            .collect();
        let start = std::time::Instant::now();
        unsafe {
            d.queue_submit2(
                queue,
                &[vk::SubmitInfo2::default().signal_semaphore_infos(&row)],
                vk::Fence::null(),
            )?;
        }
        let signalled = start.elapsed().as_secs_f32() * 1e3;
        // (signalled semaphores have to be waited for before they can be
        // signalled again, stall or no stall)
        unsafe {
            d.queue_submit2(
                queue,
                &[vk::SubmitInfo2::default().wait_semaphore_infos(&row)],
                vk::Fence::null(),
            )?;
        }
        Ok(signalled.max(start.elapsed().as_secs_f32() * 1e3 - signalled))
    }

    /// Once the device is idle.
    pub(super) fn destroy(&mut self, d: &ash::Device) {
        for semaphore in self.semaphores.drain(..) {
            unsafe { d.destroy_semaphore(semaphore, None) };
        }
    }
}

#[derive(Default)]
pub(super) struct Stalls {
    /// Draws observed so far.
    draws: u64,
    /// The draw that last stalled.
    last: Option<u64>,
    /// The gap before the last, while the beat is being learnt.
    gap: Option<u32>,
    /// Draws after a stall at which the decoys begin, once the beat is
    /// known.
    open_at: Option<u32>,
    /// Decoys sent since the last stall.
    sent: u32,
    /// Stalls running that decoys were sent for and did not draw.
    missed: u32,
    futile: bool,
}

impl Stalls {
    fn since(&self) -> Option<u32> {
        self.last.map(|last| (self.draws + 1 - last).min(u64::from(u32::MAX)) as u32)
    }

    /// Whether the draw about to be made should send a decoy.
    pub(super) fn due(&self) -> bool {
        match (self.since(), self.open_at) {
            (Some(since), Some(open)) => !self.futile && since >= open,
            _ => false,
        }
    }

    /// Once for every draw that presents the frame before and submits its
    /// own: the longest of its decoy, its present and its submit (ms),
    /// whether it sent a decoy, and whether the stall, if there was one,
    /// fell in that.
    pub(super) fn observe(&mut self, call_ms: f32, sent: bool, caught: bool) {
        let since = self.since();
        self.draws += 1;
        self.sent += u32::from(sent);
        if call_ms < STALL_MS {
            // A beat that has stopped, or changed past following, is
            // learnt anew.
            if let (Some(since), Some(open)) = (since, self.open_at) {
                if since > open + OVERDUE {
                    *self = Self { draws: self.draws, missed: self.missed, futile: self.futile, ..Self::default() };
                }
            }
            return;
        }
        // A second stall straight after the first is the same event. One
        // a little later is no beat to follow.
        if since.is_some_and(|gap| gap < ECHO) {
            return;
        }
        if since.is_some_and(|gap| gap < SHORTEST) {
            *self = Self {
                draws: self.draws,
                last: Some(self.draws),
                missed: self.missed,
                futile: self.futile,
                ..Self::default()
            };
            return;
        }
        let sent = std::mem::take(&mut self.sent);
        self.last = Some(self.draws);
        let Some(gap) = since else { return };
        match self.open_at {
            None => {
                // Two gaps running that agree, with nothing sent.
                if self.gap.is_some_and(|before| before.abs_diff(gap) <= 3) {
                    self.open_at = Some((gap.min(self.gap.unwrap_or(gap)) - EARLY).max(SHORTEST));
                }
                self.gap = Some(gap);
            }
            Some(open) if caught => {
                // Every decoy before the one that drew it brought it
                // sooner for nothing: begin a draw later for each. (A
                // decoy is a quarter of the ring. Beginning later only
                // slowly, a draw every fourth stall, let two or three be
                // sent each time on a flight that streams hard, and the
                // stalls came every 121 draws with 22 of 84 in a
                // present: 2026-12-16, one run in three.)
                self.missed = 0;
                self.open_at = Some(open + sent.saturating_sub(1).min(8));
            }
            Some(open) if gap < open => {
                // It got in before the decoys began.
                self.open_at = Some(gap.saturating_sub(EARLY).max(open - open / 4).max(SHORTEST));
            }
            Some(open) if sent > 0 => {
                // A decoy went through and the present after it stalled:
                // it was sent too soon to reach the wrap, and at the same
                // entry of the ring it would be again next time.
                self.open_at = Some(open + 4);
                self.missed += 1;
                self.futile |= self.missed >= FUTILE;
            }
            // (due, and no time for a decoy)
            Some(_) => {}
        }
    }

    /// Draws after a stall at which the decoys begin.
    pub(super) fn beat(&self) -> Option<u32> {
        self.open_at
    }

    /// Whether decoys have been given up (see `FUTILE`).
    pub(super) fn futile(&self) -> bool {
        self.futile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ring as the driver above seems to keep it: a call that may
    /// need more entries in a row than are left before the end starts
    /// again at the beginning, and stalls.
    struct Ring {
        size: u32,
        at: u32,
    }

    impl Ring {
        /// Enters `entries`, asking for room for `room`. Whether it
        /// stalled.
        fn enter(&mut self, entries: u32, room: u32) -> bool {
            let wrapped = self.at + room.max(entries) > self.size;
            if wrapped {
                self.at = 0;
            }
            self.at += entries;
            wrapped
        }
    }

    /// Each draw enters three entries with its present, which asks for
    /// room for `reach`, `each(draw) - 3` with its submit, and
    /// `other(draw)` more elsewhere. Returns the stalls that fell in a
    /// present or a submit, those that fell in a decoy, and the decoys
    /// sent, over the last `tail` draws.
    fn run(
        size: u32,
        reach: u32,
        each: impl Fn(u32) -> u32,
        other: impl Fn(u32) -> u32,
        draws: u32,
        tail: u32,
    ) -> (u32, u32, u32) {
        let mut stalls = Stalls::default();
        let mut ring = Ring { size, at: 0 };
        let (mut fell, mut drawn, mut decoys) = (0, 0, 0);
        let row = WIDTH as u32 + 1;
        for draw in 0..draws {
            let sent = stalls.due();
            let caught = sent && (ring.enter(row, row) | ring.enter(row, row));
            let mine = each(draw) - 3;
            let stalled = ring.enter(3, reach) | ring.enter(mine, mine);
            // (a wrap in some other call is not seen)
            let more = other(draw);
            ring.enter(more, more);
            stalls.observe(if caught || stalled { 1.7 } else { 0.02 }, sent, caught);
            if draw >= draws - tail {
                fell += u32::from(stalled);
                drawn += u32::from(caught);
                decoys += u32::from(sent);
            }
        }
        (fell, drawn, decoys)
    }

    #[test]
    fn a_steady_beat_is_learnt_and_its_stalls_drawn_early() {
        for (size, reach, each) in [(1024, 3, 6), (1024, 40, 5), (1024, 100, 5), (4096, 64, 24), (1024, 40, 7)] {
            let (fell, drawn, decoys) = run(size, reach, |_| each, |_| 0, 40_000, 30_000);
            assert!(drawn > 100, "{size}/{reach}/{each}: {drawn}");
            assert!(fell * 50 < drawn, "{size}/{reach}/{each}: {fell} fell, {drawn} drawn");
            // The first decoy sent takes it, three times in four.
            assert!(decoys * 4 <= drawn * 5, "{size}/{reach}/{each}: {decoys} decoys for {drawn}");
            // A decoy leaves its own entries behind the wrap and begins
            // early, so the stalls come round sooner: 76 in a run where
            // 58 came alone on the driver above, and half again as many
            // here.
            let alone = 30_000 * each / (size - reach);
            assert!(drawn * 5 <= alone * 8, "{size}/{reach}/{each}: {drawn} for {alone}");
        }
    }

    #[test]
    fn a_present_that_asks_for_more_room_than_the_decoy_cannot_be_helped() {
        // (what rows of 16 did on the driver above)
        let reach = WIDTH as u32 + 40;
        let (fell, drawn, decoys) = run(1024, reach, |_| 5, |_| 0, 40_000, 30_000);
        // The decoys are given up, and the stalls come as often as they
        // would alone.
        assert_eq!((drawn, decoys), (0, 0));
        let alone = 30_000 * 5 / (1024 - reach);
        assert!(fell.abs_diff(alone) <= 2, "{fell} for {alone}");
    }

    #[test]
    fn decoys_that_began_too_soon_begin_later_again() {
        // After a stretch of early stalls the decoys begin far too soon.
        let each = |draw: u32| if (20_000..23_000).contains(&draw) { 14 } else { 5 };
        let stray = |draw: u32| u32::from(draw.wrapping_mul(2_654_435_761) >> 28 == 0);
        let (fell, drawn, decoys) = run(1024, 40, each, stray, 60_000, 30_000);
        assert!(fell * 20 < drawn, "{fell} fell, {drawn} drawn");
        assert!(decoys * 4 <= drawn * 5, "{decoys} decoys for {drawn}");
    }

    #[test]
    fn other_submissions_move_the_stall_and_most_are_still_drawn_early() {
        // Now and then a run of draws enters more: uploads in flight.
        let busy = |draw: u32| {
            let phase = draw.wrapping_mul(2_654_435_761) >> 16;
            if draw % 700 < 40 && phase % 3 == 0 { 3 } else { 0 }
        };
        let (fell, drawn, _) = run(1024, 40, |_| 5, busy, 60_000, 50_000);
        assert!(drawn > 200, "{drawn}");
        assert!(fell * 8 < drawn, "{fell} fell, {drawn} drawn");
    }

    #[test]
    fn a_change_of_beat_is_followed() {
        // (five entries a draw, then six, then five again)
        let each = |draw: u32| if (30_000..60_000).contains(&draw) { 6 } else { 5 };
        let (fell, drawn, _) = run(1024, 40, each, |_| 0, 90_000, 85_000);
        assert!(drawn > 300, "{drawn}");
        assert!(fell * 20 < drawn, "{fell} fell, {drawn} drawn");
    }

    #[test]
    fn nothing_is_sent_without_a_regular_beat() {
        // (hitches with nothing regular about them)
        let mut stalls = Stalls::default();
        let mut asked = 0;
        let mut state = 0x9e37_79b9u32;
        for _ in 0..20_000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let due = stalls.due();
            asked += u32::from(due);
            stalls.observe(if state >> 24 < 3 { 2.5 } else { 0.03 }, due, false);
        }
        assert!(asked < 400, "{asked}");
        // (a stall every twenty draws)
        let mut stalls = Stalls::default();
        for i in 0..2000 {
            assert!(!stalls.due());
            stalls.observe(if i % 20 == 0 { 1.5 } else { 0.02 }, false, false);
        }
        // (a beat that stops: the decoys stop with it)
        let mut stalls = Stalls::default();
        for i in 0..1000 {
            stalls.observe(if i % 200 == 0 { 1.5 } else { 0.02 }, false, false);
        }
        assert!(stalls.beat().is_some());
        let mut asked = 0;
        for _ in 0..5000 {
            let due = stalls.due();
            asked += u32::from(due);
            stalls.observe(0.02, due, false);
        }
        assert!(asked <= OVERDUE + 1, "{asked}");
        assert!(stalls.beat().is_none());
        // (a beat that decoys do not move: they are given up)
        let mut stalls = Stalls::default();
        let mut asked = 0;
        for i in 0..20_000 {
            let due = stalls.due();
            asked += u32::from(due);
            stalls.observe(if i % 200 == 0 { 1.5 } else { 0.02 }, due, false);
        }
        assert!(stalls.futile());
        assert!(asked <= FUTILE * (EARLY + 1), "{asked}");
    }
}
