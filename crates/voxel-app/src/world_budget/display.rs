//! Physical display sizes are available on an active winit loop. Query
//! them before reserving geometry, without a window or a surface.
use super::{room_at_height, tile_pixels, Budget, TRANSIENT};
use winit::{application::ApplicationHandler, event_loop::EventLoop};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;

/// Running the viewer on demand restarts winit's normal startup sequence
/// after the windowless monitor query. A plain event pump would consume
/// the only `resumed` event that opens the viewer window on Wayland.
pub(crate) fn run_viewer(
    event_loop: EventLoop<()>,
    app: &mut impl ApplicationHandler,
) -> Result<(), winit::error::EventLoopError> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        let mut event_loop = event_loop;
        event_loop.run_app_on_demand(app)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    event_loop.run_app(app)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn monitors(event_loop: &mut EventLoop<()>) -> Result<Vec<[u32; 2]>, winit::error::EventLoopError> {
    use winit::{event::WindowEvent, event_loop::ActiveEventLoop, window::WindowId};

    struct Probe(Vec<[u32; 2]>);
    impl ApplicationHandler for Probe {
        fn resumed(&mut self, active: &ActiveEventLoop) {
            for monitor in active.available_monitors() {
                self.0.push(monitor.size().into());
            }
            active.exit();
        }

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }

    let mut probe = Probe(Vec::new());
    event_loop.run_app_on_demand(&mut probe)?;
    Ok(probe.0)
}

/// A window may move between outputs. Plan for one large framebuffer
/// and the tallest detail cut independently. A portrait and a landscape
/// monitor never require one combined square framebuffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DisplayPlan {
    frame: [u32; 2],
    built_height: u32,
    detail_height: u32,
    native: bool,
}

impl DisplayPlan {
    pub(crate) fn new(
        event_loop: Option<&mut EventLoop<()>>,
        requested: [u32; 2],
    ) -> Result<Self, winit::error::EventLoopError> {
        let Some(event_loop) = event_loop else {
            return Ok(Self::fixed(requested));
        };
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let sizes = monitors(event_loop)?;
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let sizes = {
            let _ = event_loop;
            Vec::new()
        };
        let plan = Self::native(requested, sizes);
        log::info!(
            "native display budget: {}x{} framebuffer, {}p detail, {}p initial geometry",
            plan.frame[0],
            plan.frame[1],
            plan.detail_height,
            plan.built_height,
        );
        Ok(plan)
    }

    fn fixed(frame: [u32; 2]) -> Self {
        Self {
            frame,
            built_height: frame[1],
            detail_height: frame[1],
            native: false,
        }
    }

    fn native(requested: [u32; 2], sizes: Vec<[u32; 2]>) -> Self {
        // Ignore disconnected, unsupported and virtual desktop-sized
        // reports. These limits affect speculative reservations only.
        let mut sizes = sizes
            .into_iter()
            .filter(|&[w, h]| {
                (1..=16_384).contains(&w) && (1..=16_384).contains(&h) && w * h <= 16 * 1024 * 1024
            })
            .peekable();
        let fallback = sizes.peek().is_none().then_some([2560, 1440]);
        let mut plan = Self {
            native: true,
            ..Self::fixed(requested)
        };
        for [w, h] in sizes.chain(fallback) {
            plan.detail_height = plan.detail_height.max(h);
            if tile_pixels(w, h) > tile_pixels(plan.frame[0], plan.frame[1]) {
                plan.frame = [w, h];
            }
        }
        plan
    }

    pub(crate) fn frame(self) -> [u32; 2] {
        self.frame
    }

    pub(crate) fn budget(self, free: u64) -> Budget {
        let [w, h] = self.frame;
        let mut budget = Budget::new(free, w, h);
        if self.native {
            // Transactional resize holds the previous targets while
            // allocating a replacement. Allow for the 128-pixel growth
            // steps in TraceRenderer, including the fixed recovery lists.
            // Count the existing transient allowance once.
            let pad = |n: u32| n.saturating_add(127) & !127;
            let targets = tile_pixels(pad(w), pad(h))
                .saturating_mul(136)
                .saturating_add(12 << 20);
            budget.renderer = budget
                .renderer
                .saturating_add(targets.saturating_sub(TRANSIENT).min(256 << 20));
        }
        budget
    }

    pub(crate) fn room(self, world: &super::World, room: [f64; 2], streaming: bool) -> [f64; 2] {
        if streaming {
            room_at_height(world, room, self.built_height, self.detail_height)
        } else {
            room
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{bytes, fit, growth, projected};
    use super::*;

    #[test]
    fn fixed_and_headless_keep_their_requested_budget() {
        let plan = DisplayPlan::new(None, [1600, 900]).unwrap();
        let free = 5_050_000_000;
        let old = Budget::new(free, 1600, 900);
        assert_eq!(plan.budget(free).available(), old.available());
        assert_eq!(plan.budget(free).pixels, old.pixels);
        let room = [48e6, 525e6];
        assert_eq!(plan.detail_height, plan.built_height);
        assert_eq!(projected([0; 2], room, 900, plan.detail_height), room);
        assert_eq!(projected([0; 2], room, 1440, 900), room);
    }

    #[test]
    fn portrait_and_landscape_share_a_single_frame_budget() {
        let plan = DisplayPlan::native([1600, 900], vec![[2560, 1440], [1080, 1920]]);
        let budget = plan.budget(5_050_000_000);
        assert_eq!(budget.pixels, tile_pixels(2560, 1440));
        assert_eq!(plan.detail_height, 1920);
        let steady = Budget::new(budget.free, 2560, 1440).renderer - TRANSIENT;
        assert!(budget.renderer >= steady + 2560 * 1536 * 136);
    }

    #[test]
    fn absent_or_bogus_displays_have_a_bounded_fallback() {
        for sizes in [vec![], vec![[0, 0], [u32::MAX, u32::MAX], [16384, 16384]]] {
            let plan = DisplayPlan::native([320, 180], sizes);
            assert_eq!(plan.frame, [2560, 1440]);
            assert_eq!(plan.detail_height, 1440);
        }
        let plan = DisplayPlan::native([3440, 1440], vec![[2463, 1388]]);
        assert_eq!(plan.frame, [3440, 1440]);
        assert_eq!(plan.detail_height, 1440);
        let huge = DisplayPlan::native([u32::MAX, u32::MAX], vec![]);
        assert_eq!(huge.budget(1).available(), 0);
    }

    #[test]
    fn tiny_and_windowed_starts_grow_within_the_same_native_heap_limit() {
        // An 8 GiB desktop card with 5.05 GB free and a 200 MB actor library.
        let free = 5_050_000_000 - 200_000_000;
        for (request, initial, room) in [
            ([320, 180], [1_500_000, 20_000_000], [2.5e6, 40e6]),
            ([1600, 900], [48_500_000, 525_000_000], [49e6, 780e6]),
        ] {
            let plan = DisplayPlan::native(request, vec![[2560, 1440]]);
            let budget = plan.budget(free);
            let room = projected(initial, room, plan.built_height, plan.detail_height);
            let caps = fit(initial, room, Some(budget), true, 2 << 30)
                .unwrap()
                .map(u64::from);
            let required = if request[1] == 900 {
                94_000_000
            } else {
                85_000_000
            };
            assert!(caps[0] >= required, "{caps:?}");
            assert!(caps[1] >= 1_215_000_000, "{caps:?}");
            assert!(bytes(caps) <= budget.available());
            assert!(bytes(caps) + budget.renderer <= free);
        }
    }

    #[test]
    fn observed_density_preserves_dense_leaf_and_unexplored_region_estimates() {
        let room = [49e6, 780e6];
        let scale = (1440f64 / 900.).powf(1.85);
        let nominal = room.map(|n| n * scale);
        // A quick start or an already material-heavy build gets the full estimate.
        for initial in [[1_200_000, 16_000_000], [48_500_000, 800_000_000]] {
            assert_eq!(projected(initial, room, 900, 1440), nominal);
        }
        // Even a sparse view with mostly inner nodes requests enough
        // material space to stream into a denser area.
        let initial = [48_500_000, 100_000_000];
        let projected = projected(initial, room, 900, 1440);
        let request = growth(initial, projected, 2 << 30);
        assert!(request[1] >= nominal[1] as u64);
        assert!(request[0] >= nominal[0] as u64);
        let capped = fit([1_200_000, 16_000_000], projected, None, true, 128 << 20).unwrap();
        assert!(capped[0] * 16 <= 128 << 20 && capped[1] <= 128 << 20);
    }
}
