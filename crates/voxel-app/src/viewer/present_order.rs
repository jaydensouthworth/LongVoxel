//! Choose once per swapchain. Some drivers block in vkQueuePresentKHR until
//! the frame completes. Those drivers benefit from recording the next draw
//! before calling present. On a nonblocking Wayland surface, enqueue present
//! with the draw so a late host wake cannot hold the image back.
use super::FRAMES_IN_FLIGHT;
use ash::vk::PresentModeKHR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PresentOrder {
    OnSubmit,
    Probe { samples: u8, blocked: u8 },
    Previous,
}

impl PresentOrder {
    pub(super) fn choose(
        images: usize,
        minimum: u32,
        mode: PresentModeKHR,
        wayland: bool,
        automatic: bool,
    ) -> Self {
        // Holding one image while acquiring another requires at least one
        // extra image beyond the surface's minimum.
        if images <= minimum as usize {
            Self::OnSubmit
        } else if automatic
            && wayland
            && matches!(mode, PresentModeKHR::MAILBOX | PresentModeKHR::IMMEDIATE)
        {
            Self::Probe {
                samples: 0,
                blocked: 0,
            }
        } else {
            Self::Previous
        }
    }

    pub(super) fn probing(self) -> bool {
        matches!(self, Self::Probe { .. })
    }

    /// Only count samples with a measured GPU time on this swapchain.
    /// Ignore isolated stalls. Change order only after presenting the
    /// current image, when there is no outstanding image on the host.
    pub(super) fn observe(&mut self, present_ms: f32, gpu_ms: f32) {
        let Self::Probe { samples, blocked } = self else {
            return;
        };
        if gpu_ms <= 0.0 {
            return;
        }
        *samples += 1;
        *blocked += u8::from(present_ms >= (gpu_ms * 0.5).max(0.25));
        if *samples == 16 {
            *self = if *blocked >= 12 {
                Self::Previous
            } else {
                Self::OnSubmit
            };
        }
    }

    /// OnSubmit and Probe wait for the next slot before winit dispatches
    /// its next batch of input. The submitted frame remains in flight.
    /// Previous already waited before submitting. LV_SYNC waits for the
    /// current frame in both orders.
    pub(super) fn wait_slot(self, slot: usize, sync: bool) -> Option<usize> {
        if sync {
            Some(slot)
        } else if self != Self::Previous {
            Some((slot + 1) % FRAMES_IN_FLIGHT)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PresentModeKHR as Mode;

    #[test]
    fn only_probe_wayland_without_vsync_or_pacing_overrides() {
        for mode in [Mode::MAILBOX, Mode::IMMEDIATE] {
            assert!(PresentOrder::choose(5, 2, mode, true, true).probing());
            assert_eq!(
                PresentOrder::choose(5, 2, mode, false, true),
                PresentOrder::Previous
            );
            assert_eq!(
                PresentOrder::choose(5, 2, mode, true, false),
                PresentOrder::Previous
            );
        }
        assert_eq!(
            PresentOrder::choose(5, 2, Mode::FIFO, true, true),
            PresentOrder::Previous
        );
    }

    #[test]
    fn minimum_swapchain_never_holds_an_image_for_next_draw() {
        for automatic in [true, false] {
            let mut order = PresentOrder::choose(3, 3, Mode::MAILBOX, true, automatic);
            for _ in 0..20 {
                order.observe(5.0, 4.0);
            }
            assert_eq!(order, PresentOrder::OnSubmit);
        }
    }

    #[test]
    fn only_consistently_blocking_presents_fall_back_and_the_decision_sticks() {
        for (stalls, expected) in [(11, PresentOrder::OnSubmit), (12, PresentOrder::Previous)] {
            let mut order = PresentOrder::choose(5, 2, Mode::MAILBOX, true, true);
            for _ in 0..20 {
                order.observe(4.0, 0.0);
            }
            for i in 0..16 {
                assert!(order.probing());
                order.observe(if i < stalls { 4.0 } else { 0.03 }, 4.0);
            }
            assert_eq!(order, expected);
            for _ in 0..20 {
                order.observe(0.03, 4.0);
            }
            assert_eq!(order, expected);
        }
    }

    #[test]
    fn input_dispatch_follows_the_next_slots_fence_even_during_probe() {
        let probe = PresentOrder::choose(5, 2, Mode::MAILBOX, true, true);
        for slot in 0..FRAMES_IN_FLIGHT {
            for order in [probe, PresentOrder::OnSubmit] {
                assert_eq!(order.wait_slot(slot, false), Some(1 - slot));
                assert_eq!(order.wait_slot(slot, true), Some(slot));
            }
            assert_eq!(PresentOrder::Previous.wait_slot(slot, false), None);
            assert_eq!(PresentOrder::Previous.wait_slot(slot, true), Some(slot));
        }
    }
}
