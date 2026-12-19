//! Interactive windowed viewer: flycam + uncapped present for honest
//! frame-pacing numbers (1% lows) on a moving camera.

mod background;
mod camera;
mod editor;
mod documents;
pub(crate) mod gamepad;
mod graphics;
use voxel_scene::graphics::TraceRate;
mod input;
mod latency;
mod present_order;
mod present_watch;
mod stalls;
use present_order::PresentOrder;
mod playtest;
mod orders;
mod screenshots;
mod navigation;
mod rebuild;
mod mesh_preview;
mod formation_preview;
use latency::LatencySample;
mod tour;
use input::{control_labels, restored_press, Control, GameplayInput};
pub use input::gameplay_bindings;
use crate::live::{Live, Pace, Who};
use anyhow::{Context as _, Result};
use ash::vk;
use glam::{DVec3, Vec3};
use std::time::Instant;
use voxel_scene::input::Action;
use voxel_engine::gpu::Gpu;
use voxel_engine::gpu_world::GpuWorld;
use voxel_engine::atmosphere::Environment;
use voxel_engine::renderer::{PassTimes, TraceRenderer, WorldInfo, COLOR_SUBRANGE};
use voxel_engine::types::{Camera, FrameSetup};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{CursorGrabMode, Fullscreen, Window, WindowId};

/// Something to be done once the streamer has first caught up with the
/// camera (after a quick start: building the world at full detail in the
/// background, for the cache). What it starts, if anything, is its own
/// affair from then on.
pub type AfterSettle = Box<dyn FnOnce() -> Option<std::thread::JoinHandle<()>> + Send>;

pub struct ViewerConfig {
    pub client: Option<crate::runtime::Client>,
    pub walk_step_m: f64,
    pub hud: bool,
    pub edit: bool,
    pub profiler: bool,
    pub allow_follow: bool,
    pub allow_sim: bool,
    pub no_far: bool,
    /// The near world's prefabs: a body can be one of them (a tree
    /// come down).
    pub prefabs: Option<std::sync::Arc<voxel_engine::world::PrefabTable>>,
    pub generation_angle: f64,
    /// Reference height for generation_angle. Keep this independent
    /// of swapchain changes, including during asynchronous scene builds.
    pub generation_height: u32,
    pub follow: bool,
    pub exact_stream: bool,
    /// Initial window request. After surface negotiation these are the
    /// full, undocked trace dimensions used for scene changes as well.
    pub width: u32,
    pub height: u32,
    /// Largest display accounted for by the device memory budget.
    pub frame_reserve: [u32; 2],
    pub lod_bias: f32,
    pub debug: f32,
    pub beam: bool,
    pub display: crate::display::Display,
    pub temporal_start: bool,
    pub bench_secs: f32, // > 0: scripted flight, print stats, exit
    pub bench_sun: Option<(voxel_scene::Id, voxel_scene::kinds::Sun)>,
    pub bench_lamp: Option<voxel_scene::Id>,
    pub bench_tripod: bool,
    pub bench_orders: bool,
    pub bench_screenshot: bool,
    pub formation_demo: bool,
    /// See [`AfterSettle`].
    pub after_settle: Option<AfterSettle>,
    /// > 0: the viewer closes after this many seconds.
    pub exit_after_s: f32,
    /// The scene's guided tour (`--tour`): the camera goes from stop to
    /// stop and the window's title says what each shows. Empty: none.
    pub tour: Vec<voxel_scene::kinds::TourStop>,
    /// What the scene has besides voxels (particles).
    pub effects: voxel_engine::effects::Effects,
    pub effects_enabled: bool,
    pub world: WorldInfo,
    /// Terrain height at (x, z) in meters, for the benchmark flight.
    pub ground: std::sync::Arc<dyn Fn(f64, f64) -> f64 + Send + Sync>,
    pub flight: alpine::author::Flight,
    /// The scene's material for the build tool, or why it is unavailable.
    pub build_with: std::result::Result<u8, String>,
    pub dig: crate::viewer_tools::DigEffects,
    /// The material of the liquid that lies in sheets (0: the scene does
    /// not say).
    pub sheet_liquid: u8,
    pub env: Environment,
    pub light_budget: u32,
    pub start_camera: Camera,
}

const FRAMES_IN_FLIGHT: usize = 2;
const BENCH_WARMUP_S: f32 = 3.0;
/// The idle gap after a present is on while a frame's GPU work is more
/// than this (ms), and off again below the second: between the 1.9 ms of
/// the governor's lighter rates and the 3.3 ms of a quarter of the image a
/// frame on the benchmark flight.
const GAP_FROM_MS: f32 = 2.6;
const GAP_BELOW_MS: f32 = 2.3;

// The WSI objects share one lifetime. Drop also cleans up a replacement
// if creating any of its image views, semaphores or draw targets fails.
struct SurfaceImages {
    device: ash::Device,
    loader: ash::khr::swapchain::Device,
    swapchain: vk::SwapchainKHR,
    format: vk::Format,
    present_mode: vk::PresentModeKHR,
    capture: bool,
    fifo_ms: Option<f32>,
    extent: vk::Extent2D,
    images: Vec<vk::Image>,
    views: Vec<vk::ImageView>,
    /// One render-complete semaphore per image when presentation can run
    /// before its frame fence signals. Empty when the host waits for it.
    render_done: Vec<vk::Semaphore>,
    order: PresentOrder,
    #[cfg(target_os = "linux")]
    nap_slots: bool,
}

impl ViewerConfig {
    fn trace_for_world(&self, gpu: &mut Gpu, world: &GpuWorld) -> Result<TraceRenderer> {
        // A tiled window can jump straight to fullscreen. Reserve the
        // monitor extent in one allocation while opening the scene, before
        // the old and new targets would have to coexist. Only the active
        // rectangle is traced. Rotating a display need not reserve a square.
        let active = [self.width, self.height];
        let [w, h] = self.frame_reserve;
        let room = || gpu.memory_available().is_some_and(|free| {
            crate::world_budget::Budget::new(free, w, h)
                .with_actors(self.client.as_ref().and_then(|c| c.actors.as_ref()))
                .fits_frame() && TraceRenderer::frame_storage(gpu, w, h).is_ok()
        });
        let [w, h] = if w >= self.width && h >= self.height && active != [w, h] && room() {
            self.display.frame_size([w, h])
        } else {
            active
        };
        let mut renderer = TraceRenderer::for_world(gpu, w, h, world)?;
        renderer.fit_viewport(self.width, self.height);
        log::info!("trace image capacity {w}x{h}");
        Ok(renderer)
    }
}

impl Drop for SurfaceImages {
    fn drop(&mut self) {
        unsafe {
            for view in self.views.drain(..) { self.device.destroy_image_view(view, None); }
            for semaphore in self.render_done.drain(..) { self.device.destroy_semaphore(semaphore, None); }
            self.loader.destroy_swapchain(self.swapchain, None);
        }
    }
}

struct SwapCtx {
    surface: SurfaceImages,
    detail: Option<voxel_engine::screen::Detail>,
    particles: voxel_engine::particles::ParticleRenderer,
    bodies: voxel_engine::bodies::BodyRenderer,
    gas: voxel_engine::gas::GasRenderer,
    grid: Option<voxel_engine::grid::GridRenderer>,
    ghost: Option<voxel_engine::ghost::Renderer>,
    sheet: voxel_engine::sheet::SheetRenderer,
}

impl SwapCtx {
    fn destroy(self, gpu: &mut Gpu) {
        if let Some(detail) = self.detail { detail.destroy(gpu); }
        if let Some(grid) = self.grid { grid.destroy(gpu); }
        if let Some(ghost) = self.ghost { ghost.destroy(gpu); }
        self.particles.destroy(gpu);
        self.gas.destroy(gpu);
        self.bodies.destroy(gpu);
        self.sheet.destroy(gpu);
    }
}

/// Where on a window of size `window` a frame `w` by `h` is shown: as
/// large as it fits with its shape kept, in the middle.
fn shown_area(w: u32, h: u32, window: vk::Extent2D) -> vk::Rect2D {
    let (ww, wh) = (window.width.max(1) as u64, window.height.max(1) as u64);
    // (the frame's shape exactly, where the window has it: no rounding)
    let (sw, sh) = if ww * h as u64 == wh * w as u64 {
        (ww, wh)
    } else if ww * h as u64 > wh * w as u64 {
        ((wh * w as u64 / h as u64).max(1), wh)
    } else {
        (ww, (ww * h as u64 / w as u64).max(1))
    };
    vk::Rect2D {
        offset: vk::Offset2D {
            x: ((ww - sw) / 2) as i32,
            y: ((wh - sh) / 2) as i32,
        },
        extent: vk::Extent2D {
            width: sw as u32,
            height: sh as u32,
        },
    }
}

/// Hand a drawn image to the screen, once `wait` is signalled if there
/// is one. True if the swapchain should be made anew.
fn present_image(swap: &SwapCtx, queue: vk::Queue, idx: u32, wait: Option<&vk::Semaphore>) -> Result<bool> {
    let swapchains = [swap.surface.swapchain];
    let indices = [idx];
    match unsafe {
        swap.surface.loader.queue_present(
            queue,
            &vk::PresentInfoKHR::default()
                .wait_semaphores(wait.map_or(&[], std::slice::from_ref))
                .swapchains(&swapchains)
                .image_indices(&indices),
        )
    } {
        Ok(suboptimal) => Ok(suboptimal),
        Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => Ok(true),
        Err(e) => Err(e.into()),
    }
}

struct Frame {
    split:Option<([vk::CommandBuffer;3],[vk::Semaphore;2])>,
    cb: vk::CommandBuffer,
    acquire: vk::Semaphore,
    fence: vk::Fence,
    /// The last submission using this slot and its renderer query-pool parity.
    /// A replacement renderer starts with fresh query pools. (Not this slot's number: the renderer counts
    /// the frames it records, the viewer the frames it begins, and a
    /// frame begun and not recorded - the window resized - puts them out
    /// of step. Read by slot then, the timings asked for were those of
    /// the frame still being drawn: not ready, nine times in ten, and
    /// the benchmark's GPU figures were of the tenth.)
    timings: Option<(u64, usize)>,
}

/// `live`: the streamer of `world`, and the scene's simulation if it runs
/// one (on a thread of its own: `live::Run::Apart`) - its bodies are
/// drawn, and G throws one, H drops a heap, J clears them.
pub fn run(event_loop: EventLoop<()>, gpu: Gpu, world: GpuWorld, live: Live, cfg: ViewerConfig, scene: voxel_scene::Scene, input: GameplayInput) -> Result<()> {
    let governor = graphics::governor(cfg.display.settings);
    let cycle_adaptive = governor.is_some();
    log::info!("graphics settings: {:?}", cfg.display.settings);
    event_loop.set_control_flow(ControlFlow::Poll);
    let tour_on = !cfg.tour.is_empty();
    let emitter_ids = scene.emitters().to_vec();
    let effects_version = scene.effects_version();
    let env_version = scene.env_version();
    // A diagnostic stream spans the warmup and the timed run. Growing
    // several arrays on the same power-of-two frame can page in all
    // their earlier samples during a draw. Pre-touch once before
    // starting the clocks. A newly committed page for the per-pass
    // records can otherwise stall a frame under memory pressure.
    let timed_secs = cfg.bench_secs.max(cfg.exit_after_s);
    let samples = if timed_secs > 0.0 {
        (((timed_secs + BENCH_WARMUP_S) * 512.0) as usize).clamp(4096, 131072)
    } else {
        // Interactive history is cleared on a report after 20k frames.
        24_576
    };
    let timed_samples = if timed_secs > 0.0 { samples } else { 0 };
    let dts = latency::buffer(samples);
    let gpu_times = latency::buffer(samples);
    let clocks = latency::buffer(timed_samples);
    let phases = latency::buffer(timed_samples);
    let latency = latency::buffer(timed_samples);
    let mut app = App {
        hud_enabled: cfg.hud,
        hud: None,
        low_fps: None,
        cam: cfg.start_camera,
        camera_preview: camera::CameraPreview::default(),
        playtest: None,
        navigation: Default::default(),
        cfg,
        scene,
        gpu: Some(gpu),
        world: Some(world),
        rebuild: None,
        live: Some(live),
        window: None,
        surface_loader: None,
        surface: vk::SurfaceKHR::null(),
        swap: None,
        frames: Vec::new(),
        renderer: None,
        frame_idx: 0,
        walking: None,
        jump_pressed: false,
        input,
        gamepads: Default::default(),
        pad_changes: Vec::new(),
        focused: false,
        restored_keys: Default::default(),
        modifiers: ModifiersState::default(),
        locked: false,
        editor: editor::Editor::default(),
        formation_preview: Default::default(),
        orders:None,
        shots: Default::default(),
        sequence: screenshots::Sequence::configured(),
        dump_settle: 0,
        bench_order:0,
        deferred_input: Default::default(),
        speed: 40.0,
        last_frame: Instant::now(),
        dts,
        report_scratch: Vec::with_capacity(2048),
        clocks,
        last_report: Instant::now(),
        report_begin: 0,
        time0: Instant::now(),
        bench_present: None,
        bench_skip: None,
        needs_recreate: false,
        grow_at: None,
        unapplied: Vec::new(),
        shift_turn: 0,
        pending_present: None,
        governor,
        cycle_adaptive,
        before_vista: None,
        gpu_times,
        phases,
        draw_end: Instant::now(),
        recent: std::collections::VecDeque::new(),
        bodies_most: (0, 0),
        thrown: 0,
        sim_said: std::time::Instant::now(),
        awake_wait: std::env::var_os("LV_NO_AWAKE").is_none(),
        stalls: stalls::Stalls::default(),
        decoys: stalls::Decoys::default(),
        decoy_off: std::env::var_os("LV_NO_DECOYS").is_some(),
        drawn_stalls: (0, 0, 0),
        fallen: [0; 3],
        present_watch: None,
        sync_after_submit: std::env::var_os("LV_SYNC").is_some(),
        dump_cams: std::env::var("LV_DUMP_CAMS").ok(),
        ray_stats: Vec::new(),
        frame_gap: std::env::var("LV_GAP_MS")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .map(|ms| ms.clamp(0.0, 5.0) * 1e-3),
        acts: None,
        gap_on: true,
        gap_frames: 0,
        materials_version: 0,
        lamp_version: 0,
        effects_version,
        env_version,
        emitter_ids,
        audio: voxel_audio::Player::default(),
        marker_sounds: voxel_scene::audio::MarkerSounds::new(4096),
        all_cams: Vec::new(),
        latency,
        last_submit: Instant::now(),
        gpu_expect: 0.0,
        dumped: false,
        exit_requested: false,
        error: None,
        tour_on,
        tour_shown: None,
    };
    let result = crate::world_budget::run_viewer(event_loop, &mut app);
    result?;
    if app.error.is_none() {
        if let Some(client) = &mut app.cfg.client { client.game.finish()?; }
    }
    match app.error.take() { Some(error) => Err(error), None => Ok(()) }
}

struct App {
    hud_enabled: bool,
    hud: Option<(crate::hud::Hud, voxel_engine::overlay::OverlayRenderer)>,
    low_fps: Option<f32>,
    audio: voxel_audio::Player,
    marker_sounds: voxel_scene::audio::MarkerSounds,
    /// The guided tour has the camera (until a key is pressed).
    tour_on: bool,
    /// Which stop the window's title names.
    tour_shown: Option<usize>,
    cfg: ViewerConfig,
    scene: voxel_scene::Scene,
    gpu: Option<Gpu>,
    world: Option<GpuWorld>,
    rebuild: Option<Box<rebuild::Pending>>,
    /// The streamer, and the scene's simulation if it runs one; with
    /// them, what each frame does between the camera and the renderer
    /// (`Live::frame`). (None: the viewer is closing.)
    live: Option<Live>,
    window: Option<Window>,
    surface_loader: Option<ash::khr::surface::Instance>,
    surface: vk::SurfaceKHR,
    swap: Option<SwapCtx>,
    frames: Vec<Frame>,
    renderer: Option<TraceRenderer>,
    frame_idx: u64,
    cam: Camera,
    camera_preview: camera::CameraPreview,
    playtest: Option<Box<playtest::Playtest>>,
    navigation: navigation::Navigation,
    walking: Option<voxel_sim::character::Character>,
    jump_pressed: bool,
    input: GameplayInput,
    gamepads: gamepad::Gamepads,
    pad_changes: Vec<gamepad::Change>,
    focused: bool,
    restored_keys: std::collections::BTreeSet<KeyCode>,
    modifiers: ModifiersState,
    locked: bool,
    editor: editor::Editor,
    formation_preview: formation_preview::Queue,
    orders: Option<orders::Orders>,
    shots: screenshots::Shots,
    sequence: Option<screenshots::Sequence>,
    /// Frames still to pass before the governor is shown one again,
    /// after a dump.
    dump_settle: u8,
    bench_order:usize,
    deferred_input: std::collections::VecDeque<WindowEvent>,
    speed: f32, // m/s
    last_frame: Instant,
    dts: Vec<f32>,
    report_scratch: Vec<f32>,
    /// When each of those frames began (seconds since the epoch).
    clocks: Vec<f64>,
    /// CPU phases and upload volume in draw order. Each interval ends
    /// just after that draw acquires its swapchain image.
    phases: Vec<[f32; 11]>,
    draw_end: Instant,
    /// The last few frames' cameras and clearances (diagnostics).
    recent: std::collections::VecDeque<(voxel_engine::types::Camera, f32)>,
    /// The most bodies drawn in a frame, and the most of them that had
    /// liquid by them (for the benchmark's report).
    bodies_most: (usize, usize),
    /// How many bodies G has thrown (each the next kind there is).
    thrown: usize,
    /// When the simulation last said how it is doing. (A frame's bodies,
    /// puffs of gas and sheets of liquid are `Live`'s lists.)
    sim_said: std::time::Instant,
    /// See the wait before a frame is presented (`draw`).
    awake_wait: bool,
    /// The driver's regular stall is drawn early with a submission of
    /// nothing (see `stalls`). (LV_NO_DECOYS: left to fall where it will.)
    stalls: stalls::Stalls,
    decoys: stalls::Decoys,
    decoy_off: bool,
    /// Draws that sent a decoy, the stalls that fell to them, and the
    /// stalls that fell in a present or a submit all the same: after a
    /// decoy, with no time for one, and before any was due.
    drawn_stalls: (u32, u32, u32),
    fallen: [u32; 3],
    /// (diagnostic, LV_WATCH_PRESENT: where a long present is blocked)
    present_watch: Option<present_watch::Watch>,
    sync_after_submit: bool,
    /// (diagnostic: LV_DUMP_CAMS=file writes every frame's camera at the
    /// end of a benchmark, for LV_REPLAY in the headless renderer)
    dump_cams: Option<String>,
    ray_stats: Vec<[u32; 13]>,
    /// The idle gap between a present and the next frame's submit (see
    /// where it is waited out): its length in seconds (0: never), whether
    /// the frames are heavy enough for it to be on, and in how many
    /// frames it was.
    acts: Option<Vec<(f32, KeyCode)>>,
    frame_gap: Option<f32>,
    gap_on: bool,
    gap_frames: u64,
    materials_version: u64,
    lamp_version: u64,
    env_version: u64,
    effects_version: u64,
    emitter_ids: Vec<Option<voxel_scene::IdText>>,
    all_cams: Vec<(voxel_engine::types::Camera, f32)>,
    /// Presentation and GPU readback with the frame IDs that produced them.
    latency: Vec<LatencySample>,
    last_submit: Instant,
    gpu_expect: f32,
    dumped: bool,
    last_report: Instant,
    report_begin: usize,
    time0: Instant,
    bench_present: Option<Instant>,
    bench_skip: Option<usize>,
    needs_recreate: bool,
    /// Bound the wait for a compositor's related size and scale events.
    /// Resizes within the current trace capacity proceed immediately.
    grow_at: Option<Instant>,
    /// The streamer's packets taken for a frame that was then not drawn
    /// (its swapchain image could not be had): the next frame's to
    /// apply, ahead of its own. Dropped, their bytes were never in the
    /// tree that is drawn - and a packet that is a window's move takes
    /// the top of a tree with it.
    unapplied: Vec<voxel_engine::stream::Packet>,
    /// (N: which way the detailed tree's window is moved next - see the
    /// key)
    shift_turn: usize,
    /// The frame submitted last, not yet handed to the screen: its
    /// swapchain image, and whether acquiring it called the swapchain
    /// suboptimal (see `draw`).
    pending_present: Option<(u32, bool, u64)>,
    /// Chooses between a quarter and an eighth of the image traced each
    /// frame, to hold the frame-rate floor (None: the share is fixed).
    governor: Option<crate::governor::Governor>,
    cycle_adaptive: bool,
    /// Where the camera was before V took it up to the long view.
    before_vista: Option<(DVec3, f32)>,
    gpu_times: Vec<PassTimes>,
    exit_requested: bool,
    error: Option<anyhow::Error>,
}

impl App {

    /// L: a cloth hung by one edge three metres over where the camera
    /// looks. O: a lump of jelly let fall five metres ahead.
    fn soft_thing(&mut self, code: KeyCode) {
        let Some(live) = self.live.as_mut().filter(|live| live.simulated()) else { return };
        let dir = self.cam.basis().z_axis;
        let flat = glam::Vec3::new(dir.x, 0.0, dir.z).normalize_or_zero();
        if code == KeyCode::KeyO {
            live.lump(self.cam.pos + flat.as_dvec3() * 5.0 + DVec3::Y * 2.0);
            log::info!("a lump of jelly, 5 m ahead");
            return;
        }
        match live.look(self.cam.pos, dir, 40.0) {
            Some((_, before)) => {
                live.cloth(before + DVec3::Y * 3.0, -flat);
                log::info!("a cloth hung over {:.1},{:.1},{:.1}", before.x, before.y, before.z);
            }
            None => log::info!("nothing within 40 m to hang a cloth over"),
        }
    }

    /// M: a smoke pot where the camera looks (within 150 m) - a puff of
    /// hot smoke and nothing else, to watch a gas by itself.
    /// A spring where the camera looks: water out of the ground there
    /// from now on, three cubic metres a second (see `voxel_sim::sheet`).
    fn spring(&mut self) {
        let Some(live) = self.live.as_mut().filter(|live| live.simulated()) else { return };
        match live.look(self.cam.pos, self.cam.basis().z_axis, 300.0) {
            Some((_, before)) => {
                live.spring(before + DVec3::Y * 0.5, 3.0);
                log::info!("a spring at {:.1},{:.1},{:.1}", before.x, before.y, before.z);
            }
            None => log::info!("nothing within 300 m to set a spring on"),
        }
    }

    fn smoke_pot(&mut self) {
        let Some(live) = self.live.as_mut().filter(|live| live.simulated()) else { return };
        match live.look(self.cam.pos, self.cam.basis().z_axis, 150.0) {
            Some((_, before)) => {
                live.puff(self.cfg.dig.smoke.clone(), before + DVec3::Y * 0.6, 40.0, 1.2, 1.0);
                log::info!("smoke let out at {:.1},{:.1},{:.1}", before.x, before.y, before.z);
            }
            None => log::info!("nothing within 150 m to set a smoke pot on"),
        }
    }

    /// A bridge of planks, jointed, from under the camera to where it
    /// looks.
    fn build_bridge(&mut self) {
        if let Some(live) = self.live.as_mut().filter(|live| live.simulated()) {
            let dir = self.cam.basis().z_axis;
            match live.look(self.cam.pos, dir, 40.0) {
                Some((_, before)) => {
                    live.bridge(self.cam.pos, before + DVec3::Y * 0.3);
                    log::info!("a bridge of planks to {:.1},{:.1},{:.1}", before.x, before.y, before.z);
                }
                None => log::info!("nothing within 40 m to bridge to"),
            }
        }
    }

    /// The world changed where the camera looks, by a key or (a test:
    /// LV_VIEW_ACTS) by the clock.
    fn change_world(&mut self, code: KeyCode) {
        // The world changed where the camera looks: F digs a spadeful,
        // R blasts a crater, X a great one (twenty-four metres across),
        // T puts a ball of rock there, Y a ball of water, which runs
        // off. What was solid breaks into pieces the simulation takes.
        if let Some(live) = self.live.as_mut().filter(|live| live.simulated()) {
            let dir = self.cam.basis().z_axis;
            match live.look(self.cam.pos, dir, if code == KeyCode::KeyX { 500.0 } else { 150.0 }) {
                Some((hit, before)) => {
                    // (a dig is a thread's work: what it changed comes
                    // back by `Breaker::fallen`, a few frames on)
                    let dug = match code {
                        KeyCode::KeyF => Some(0.6),
                        KeyCode::KeyR => Some(2.2),
                        KeyCode::KeyX => Some(12.0),
                        _ => None,
                    };
                    if let Some(radius) = dug {
                        let (speed, most) = match code {
                            KeyCode::KeyF => (3.0, 24),
                            KeyCode::KeyR => (9.0, 96),
                            _ => (22.0, 240),
                        };
                        // (its dust and smoke - gases, in the simulation -
                        // are let out when its change comes back: into
                        // the crater, not onto the ground before there
                        // is one)
                        if let Some(breaker) = live.breaker() {
                            breaker.dig(hit, radius, speed, most);
                        }
                        // (what it throws up, if the scene has them)
                        if let Some(swap) = self.swap.as_mut() {
                            let at = (hit + DVec3::Y * 0.2).to_array();
                            for (name, scale) in crate::scene_sim::dig_throws(&self.cfg.dig, radius) {
                                if let Some(effect) = self.cfg.effects.effect_named(name) {
                                    swap.particles.burst(effect, at, scale);
                                }
                            }
                        }
                        return;
                    }
                    if code == KeyCode::KeyY {
                        // (Water in the open is a sheet's: nothing of it
                        // is put into the world's voxels, and there is
                        // nothing for the streamer to build again. A
                        // ball of a metre - four cubic metres: the half
                        // metre it used to be, lying a voxel deep where
                        // it fell, is as a sheet a film on the ground
                        // within a second.)
                        live.pour(before + DVec3::Y * 1.1, 1.0);
                        return;
                    }
                    let material = match &self.cfg.build_with {
                        Ok(id) => *id,
                        Err(reason) => {
                            log::info!("{reason}");
                            return;
                        }
                    };
                    let Some(breaker) = live.breaker() else { return };
                    let change = breaker.fill(before, 0.6, material);
                    // (the simulation, the streamer and the renderer
                    // each hear of it)
                    live.changed(change.lo, change.hi, Who::Breaker(change), self.renderer.as_mut());
                    log::info!("the world changed at {:.1},{:.1},{:.1}", hit.x, hit.y, hit.z);
                }
                None => log::info!("nothing within 150 m to change"),
            }
        }
    }
    fn create_swapchain(&mut self) -> Result<bool> {
        let gpu = self.gpu.as_mut().unwrap();
        let window = self.window.as_ref().unwrap();
        let sl = self.surface_loader.as_ref().unwrap();
        let size = window.inner_size();
        unsafe {
            let caps = sl.get_physical_device_surface_capabilities(gpu.pdev, self.surface)?;
            let formats = sl.get_physical_device_surface_formats(gpu.pdev, self.surface)?;
            let modes =
                sl.get_physical_device_surface_present_modes(gpu.pdev, self.surface)?;
            // shader already writes gamma-encoded values: pick a UNORM
            // (non-sRGB) format so the blit doesn't re-encode
            let format = formats
                .iter()
                .find(|f| {
                    f.format == vk::Format::B8G8R8A8_UNORM
                        || f.format == vk::Format::R8G8B8A8_UNORM
                })
                .or_else(|| formats.iter().find(|f| editor::supports_format(f.format)))
                .copied()
                .unwrap_or(formats[0]);
            let present_mode = graphics::present_mode(self.cfg.display.settings.presentation,
                std::env::var("LV_PRESENT").ok().as_deref(), &modes);
            let extent = if caps.current_extent.width != u32::MAX {
                caps.current_extent
            } else {
                vk::Extent2D {
                    width: size.width.clamp(
                        caps.min_image_extent.width,
                        caps.max_image_extent.width,
                    ),
                    height: size.height.clamp(
                        caps.min_image_extent.height,
                        caps.max_image_extent.height,
                    ),
                }
            };
            if extent.width == 0 || extent.height == 0 || size.width == 0 || size.height == 0 {
                return Ok(false);
            }
            // Five images: one being drawn to, one waiting to be
            // presented, and three for the compositor to hold, so that one
            // is always free. With three (one for the compositor), taking
            // the next image waited on the compositor handing one back:
            // nothing where a frame is 3 ms of GPU work and that wait
            // fits inside it (a quarter of the image a frame: the same
            // frames with three or five, three interleaved pairs in a
            // tiled window, 2026-12-07; fullscreen 205 and 201 fps at the
            // 1% low, 2026-12-09), but at the governor's lighter rates
            // the slowest frames were the ones that waited (0.4-1.0 ms
            // of their 4.0). The benchmark flight at the default
            // setting, fullscreen at 2560x1440, 2026-12-09, five
            // interleaved pairs, 1% low with three and with five: 274
            // and 295 fps, 274 and 290, 269 and 279, 281 and 285, 266
            // and 274 (one run each of four, six and eight: 288, 287,
            // 274); tiled, 272 and 283. The average is the same
            // (425-439).
            // (LV_SWAP_IMAGES: another number.)
            let mut count = (caps.min_image_count + 3).max(5);
            if let Some(n) = std::env::var("LV_SWAP_IMAGES").ok().and_then(|v| v.parse::<u32>().ok()) {
                count = n.max(caps.min_image_count);
            }
            if caps.max_image_count > 0 {
                count = count.min(caps.max_image_count);
            }
            let loader = ash::khr::swapchain::Device::new(&gpu.instance, &gpu.device);
            let capture = caps.supported_usage_flags.contains(vk::ImageUsageFlags::TRANSFER_SRC);
            let mut usage = vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::COLOR_ATTACHMENT;
            if capture { usage |= vk::ImageUsageFlags::TRANSFER_SRC; }
            let swapchain = loader.create_swapchain(
                &vk::SwapchainCreateInfoKHR::default()
                    .surface(self.surface)
                    .old_swapchain(self.swap.as_ref().map_or(vk::SwapchainKHR::null(), |s| s.surface.swapchain))
                    .min_image_count(count)
                    .image_format(format.format)
                    .image_color_space(format.color_space)
                    .image_extent(extent)
                    .image_array_layers(1)
                    .image_usage(usage)
                    .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
                    .pre_transform(caps.current_transform)
                    .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
                    .present_mode(present_mode)
                    .clipped(true),
                None,
            )?;
            let mut surface = SurfaceImages {
                device: gpu.device.clone(), loader, swapchain, format: format.format,
                present_mode, capture, fifo_ms: graphics::fifo_period(present_mode, window),
                extent, images: Vec::new(), views: Vec::new(),
                render_done: Vec::new(), order: PresentOrder::OnSubmit,
                #[cfg(target_os = "linux")]
                nap_slots: false,
            };
            if let Some(ms) = surface.fifo_ms {
                log::info!("FIFO display interval {ms:.3} ms (0 = measure from idle frames)");
            }
            surface.images = surface.loader.get_swapchain_images(swapchain)?;
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let wayland = window.window_handle()
                .is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Wayland(_)));
            let automatic = self.awake_wait && !self.sync_after_submit
                && std::env::var_os("LV_GAP_MS").is_none()
                && std::env::var_os("LV_GAP_ALWAYS").is_none();
            surface.order = PresentOrder::choose(
                surface.images.len(), caps.min_image_count, present_mode, wayland, automatic,
            );
            #[cfg(target_os = "linux")]
            {
                // Only the automatic Wayland path that probes for a
                // nonblocking present. Leave FIFO and LV_SYNC alone.
                surface.nap_slots = surface.order.probing()
                    && std::env::var_os("LV_NO_SLOT_NAPS").is_none();
            }
            for &image in &surface.images {
                surface.views.push(gpu.device.create_image_view(&vk::ImageViewCreateInfo::default()
                    .image(image).view_type(vk::ImageViewType::TYPE_2D).format(format.format)
                    .subresource_range(COLOR_SUBRANGE), None)?);
                if surface.order != PresentOrder::Previous || !self.awake_wait {
                    surface.render_done.push(gpu.device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?);
                }
            }
            log::info!("swapchain {}x{} {:?} {:?} x{}", extent.width, extent.height, format.format, present_mode, surface.images.len());
            // The compositor has the last word on the physical extent, including
            // the very first configure and any change in fractional scaling.
            let [w, h] = self.cfg.display.frame_size([extent.width, extent.height]);
            let opening = if let Some(old) = &mut self.swap {
                if old.surface.format != format.format {
                    if let Some(detail) = old.detail.take() { detail.destroy(gpu); }
                    if let Some(grid) = old.grid.take() { grid.destroy(gpu); }
                    if let Some(ghost) = old.ghost.take() { ghost.destroy(gpu); }
                    old.bodies.set_surface_format(gpu, format.format)?;
                    old.gas.set_surface_format(gpu, format.format)?;
                    old.particles.set_surface_format(gpu, format.format)?;
                }
                // The old swapchain has been retired. Release its images
                // before allocating new tracing and multisampled attachments.
                let resized = old.surface.extent != extent;
                old.surface = surface;
                if resized {
                    old.bodies.resize_depth(gpu, extent)?;
                    old.gas.set_body_depth(gpu, old.bodies.depth_view());
                }
                None
            } else {
                Some(surface)
            };
            if self.renderer.is_none() {
                (self.cfg.width, self.cfg.height) = (w, h);
                self.create_renderer().context("create renderer")?;
            } else if (self.cfg.width, self.cfg.height) != (w, h) {
                let renderer = self.renderer.as_mut().unwrap();
                let capacity = renderer.output();
                if w <= capacity.width && h <= capacity.height {
                    renderer.fit_viewport(w, h);
                } else {
                    renderer.resize(gpu, w, h)
                        .with_context(|| format!("resize trace images to {w}x{h}"))?;
                }
                (self.cfg.width, self.cfg.height) = (w, h);
            }
            let gpu = self.gpu.as_mut().unwrap();
            log::info!("world {w}x{h} per frame, {} display",
                if [w, h] == [extent.width, extent.height] { "native" } else { "scaled" });
            if let Some(old) = &mut self.swap {
                old.gas.resize_frame(gpu, (w, h))?;
                return Ok(true);
            }
            let surface = opening.context("initial swapchain")?;
            let renderer = self.renderer.as_ref().context("renderer before swapchain")?;
            let layers = documents::Layers::new(
                gpu, renderer, format.format, extent, self.cfg.prefabs.as_deref(), self.live.as_ref(),
                self.cfg.client.as_ref().and_then(|c| c.actors.as_ref()),
            )?;
            self.swap = Some(layers.attach(surface));
        }
        Ok(true)
    }

    fn destroy_swapchain(&mut self) {
        if let Some(swap) = self.swap.take() {
            swap.destroy(self.gpu.as_mut().unwrap());
        }
    }

    fn create_renderer(&mut self) -> Result<()> {
        let gpu = self.gpu.as_mut().unwrap();
        self.renderer = Some(self.cfg.trace_for_world(gpu, self.world.as_ref().unwrap())?);
        let renderer = self.renderer.as_mut().unwrap();
        renderer.bind_world(
            gpu,
            &self.world.as_ref().unwrap().nodes,
            &self.world.as_ref().unwrap().mats,
            &self.world.as_ref().unwrap().normals,
            self.cfg.world,
        );
        renderer.set_materials(gpu, self.scene.materials())?;
        self.materials_version = self.scene.materials_version();
        renderer.set_environment(self.cfg.env);
        let (version, lamps) = self.scene.local_lights();
        renderer.set_local_lights(gpu, lamps)?;
        self.lamp_version = version;
        renderer.set_effects(gpu, &self.cfg.effects)?;
        renderer.light_budget = self.cfg.light_budget;
        Ok(())
    }

    fn recreate(&mut self) -> Result<bool> {
        let size = self.window.as_ref().unwrap().inner_size();
        if size.width == 0 || size.height == 0 { return Ok(false); }
        let gpu = self.gpu.as_ref().unwrap();
        unsafe { gpu.device.device_wait_idle()? };
        // (a frame still waiting to be presented goes with its swapchain)
        self.pending_present = None;
        for frame in &mut self.frames {
            frame.timings = None;
        }
        // A size change cuts screen history. A swapchain-only change at
        // identical dimensions leaves the entire renderer intact.
        let ready = self.create_swapchain()?;
        self.needs_recreate = !ready;
        Ok(ready)
    }

    fn leave_walk(&mut self) {
        if self.walking.take().is_some() {
            if let Some(window) = &self.window { window.set_title("LongVoxel"); }
        }
        self.jump_pressed = false;
        if let Some(live) = &mut self.live { live.disable_walking(); }
    }

    fn toggle_walk(&mut self) {
        if self.walking.is_some() {
            self.leave_walk();
        } else if let Some(live) = &mut self.live {
            match live.enable_walking(&self.scene, self.cam.pos, self.cfg.walk_step_m) {
                Ok(character) => {
                    self.walking = Some(character);
                    if let Some(window) = &self.window { window.set_title("LongVoxel — Walk"); }
                }
                Err(e) => log::warn!("Walking unavailable at this camera position: {e:#}"),
            }
        }
    }

    fn integrate_input(&mut self, dt: f32) -> Result<()> {
        let axis = |positive, negative| {
            (self.input.state.strength(positive) - self.input.state.strength(negative)).clamp(-1., 1.)
        };
        let forward = axis(Action::MoveForward, Action::MoveBackward);
        let right = axis(Action::MoveRight, Action::MoveLeft);
        let up = axis(Action::FlyUp, Action::FlyDown);
        let look = glam::Vec2::new(axis(Action::LookRight, Action::LookLeft), axis(Action::LookUp, Action::LookDown))
            .clamp_length_max(1.) * (2.5 * dt);
        self.cam.yaw += look.x;
        if look.y != 0. {
            self.cam.pitch = (self.cam.pitch + look.y).clamp(-1.55, 1.55);
        }
        if let Some(character) = self.walking.as_mut() {
            let (world, gravity) = self.live.as_mut().and_then(Live::walking).context("walking collision world")?;
            let (sin, cos) = f64::from(self.cam.yaw).sin_cos();
            let (forward, right) = (f64::from(forward), f64::from(right));
            let direction = DVec3::new(cos * forward - sin * right, 0., sin * forward + cos * right);
            let speed = if self.input.state.held(Action::Fast) { 7. } else { 4.5 };
            if dt > 0. {
                character.step(world, direction.clamp_length_max(1.) * speed, std::mem::take(&mut self.jump_pressed), gravity, f64::from(dt))?;
                self.cam.pos = character.eye();
            }
            return Ok(());
        }
        let b = self.cam.basis();
        let v = b.z_axis * forward + b.x_axis * right + Vec3::Y * up;
        let power = Vec3::new(forward, right, up).length().min(1.);
        let mut speed = self.speed;
        if self.input.state.held(Action::Fast) {
            speed *= 8.0;
        }
        if self.input.state.held(Action::Slow) {
            speed *= 0.15;
        }
        if v.length_squared() > 0.0 {
            self.cam.pos += (v.normalize() * power * speed * dt).as_dvec3();
        }
        Ok(())
    }

    /// The guided tour: where the camera is `self.time0` after its start.
    /// It flies from each stop to the next (never below the ground
    /// between them), stays as long as the stop says, moving as it says,
    /// and names the stop in the window's title.
    fn tour_step(&mut self) {
        if let Some((stop, travelling)) = tour::sample(
            &self.cfg.tour, self.time0.elapsed().as_secs_f64(), self.cfg.ground.as_ref(), &mut self.cam,
        ) {
            self.tour_title(stop, travelling);
            return;
        }
        // over: the camera is the user's
        self.tour_on = false;
        if let Some(w) = &self.window {
            w.set_title("LongVoxel");
        }
    }

    fn tour_title(&mut self, stop: usize, on_the_way: bool) {
        let key = stop * 2 + on_the_way as usize;
        if self.tour_shown == Some(key) {
            return;
        }
        self.tour_shown = Some(key);
        if let Some(w) = &self.window {
            w.set_title(&format!(
                "LongVoxel tour {}/{}{} - {}   (any key: take the camera)",
                stop + 1,
                self.cfg.tour.len(),
                if on_the_way { ", on the way" } else { "" },
                self.cfg.tour[stop].caption
            ));
        }
    }

    /// (a test: LV_VIEW_ACTS="2:R,4:F,6:Y,9:Q" has those keys' changes to
    /// the world made that many seconds after the first frame, and Q
    /// ends the run: true when it is to end)
    fn scripted_acts(&mut self) -> bool {
        if self.acts.is_none() {
            let mut acts: Vec<(f32, KeyCode)> = std::env::var("LV_VIEW_ACTS")
                .unwrap_or_default()
                .split(',')
                .filter_map(|a| {
                    let (t, k) = a.split_once(':')?;
                    let code = match k.trim() {
                        "F" => KeyCode::KeyF,
                        "R" => KeyCode::KeyR,
                        "X" => KeyCode::KeyX,
                        "K" => KeyCode::KeyK,
                        "L" => KeyCode::KeyL,
                        "O" => KeyCode::KeyO,
                        "M" => KeyCode::KeyM,
                        "U" => KeyCode::KeyU,
                        "H" => KeyCode::KeyH,
                        "T" => KeyCode::KeyT,
                        "Y" => KeyCode::KeyY,
                        "Q" => KeyCode::KeyQ,
                        _ => return None,
                    };
                    Some((t.trim().parse().ok()?, code))
                })
                .collect();
            acts.sort_by(|a, b| b.0.total_cmp(&a.0));
            self.acts = Some(acts);
        }
        let now = self.time0.elapsed().as_secs_f32();
        while self.acts.as_ref().is_some_and(|a| a.last().is_some_and(|x| x.0 <= now)) {
            let (_, code) = self.acts.as_mut().unwrap().pop().unwrap();
            match code {
                KeyCode::KeyQ => return true,
                KeyCode::KeyK => self.build_bridge(),
                KeyCode::KeyL | KeyCode::KeyO => self.soft_thing(code),
                KeyCode::KeyM => self.smoke_pot(),
                KeyCode::KeyU => self.spring(),
                KeyCode::KeyH => {
                    if let Some(live) = self.live.as_mut().filter(|live| live.simulated()) {
                        let ahead = self.cam.basis().z_axis;
                        let flat = glam::Vec3::new(ahead.x, 0.0, ahead.z).normalize_or_zero();
                        live.heap(40, self.cam.pos + flat.as_dvec3() * 7.0 + DVec3::Y * 2.0);
                    }
                }
                _ => self.change_world(code),
            }
        }
        false
    }

    fn sync_drag_preview(&mut self) {
        let result = self.editor.sync_drag_preview(&mut self.scene);
        if result.is_err() { self.editor.cancel_drag(); }
        self.finish_editor_change(result);
    }

    fn draw(&mut self) -> Result<()> {
        if self.editor.active || self.editor.has_cancelled_drag_preview() {
            self.sync_drag_preview();
        }
        if self.editor.active {
            if let Some(result)=self.editor.poll_region(&mut self.scene){ self.finish_editor_change(result); }
            if let Some(result) = self.editor.poll_batch(&mut self.scene) { self.finish_editor_change(result); }
            if let Some(result) = self.editor.poll_sources(&mut self.scene, self.live.as_ref()) { self.finish_editor_change(result); }
            if let Some(result) = self.editor.poll_import(&mut self.scene, self.live.as_ref()) { self.finish_editor_change(result); }
            self.poll_rebuild();
        } else if self.cfg.client.is_some() {
            self.poll_transition();
        }
        let timed = self.cfg.bench_secs > 0.0 || self.cfg.exit_after_s > 0.0;
        if self.needs_recreate {
            let first = self.swap.is_none();
            if !self.recreate()? { return Ok(()); }
            if first {
                if self.cfg.edit { self.set_editor(true)?; } else if self.cfg.client.is_none() { self.set_locked(true); }
            }
            if self.cfg.bench_secs > 0.0 {
                // The compositor can change the fullscreen format after
                // mapping the first surface. Measure one uninterrupted run.
                self.bench_present = None;
                self.bench_skip = None;
            }
        }
        if let (Some(orders),Some(live))=(&mut self.orders,&mut self.live) { orders.poll(live); }
        self.poll_mesh_preview();
        self.poll_formation_preview();
        let slot = (self.frame_idx % FRAMES_IN_FLIGHT as u64) as usize;
        let t_begin = Instant::now();
        let frame = &self.frames[slot];
        let (cb, acquire, fence) = (frame.cb, frame.acquire, frame.fence);
        let split=frame.split;
        let device = &self.gpu.as_ref().unwrap().device;
        unsafe { device.wait_for_fences(&[fence], true, u64::MAX)?; }
        let t_fence = Instant::now();
        if let Some(s) = &mut self.sequence { s.ready(slot)?; }
        if let Some(result) = self.shots.ready(self.gpu.as_mut().unwrap(), Some(slot)) {
            let message = screenshots::report(result);
            if self.editor.docked() { self.editor.status(Some(message)); }
        }
        let surface = &self.swap.as_ref().unwrap().surface;
        let fifo_ms = surface.fifo_ms;
        let (img_idx, suboptimal) = match unsafe {
            surface.loader.acquire_next_image(surface.swapchain, u64::MAX, acquire, vk::Fence::null())
        } {
            Ok(result) => result,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                log::debug!("swapchain out of date before preparing frame {}", self.frame_idx);
                self.needs_recreate = true;
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let t_acquire = Instant::now();
        let scale = self.window.as_ref().map_or(1., |w| w.scale_factor());
        let extent = self.swap.as_ref().unwrap().surface.extent;
        self.editor.layout_docks(extent, scale);
        if self.editor.active { self.sync_editor_camera()?; }
        let renderer = self.renderer.as_mut().unwrap();
        let view_size = if self.editor.docked() {
            let shown = self.editor.viewport(renderer.width, renderer.height, extent);
            [shown.extent.width, shown.extent.height]
        } else {
            [self.cfg.width, self.cfg.height]
        };
        renderer.fit_viewport(view_size[0], view_size[1]);
        let view_aspect = view_size[0] as f32 / view_size[1] as f32;
        if self.scripted_acts() { self.exit_requested = true; }
        // Keep the wall clock beside the interval boundary. Client
        // updates below can take a substantial part of the next frame.
        let now = Instant::now();
        let frame_clock = timed.then(std::time::SystemTime::now);
        let dt = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        // (between the last frame's end and this one's start: the event
        // loop's turn)
        let between = (t_begin - self.draw_end).as_secs_f32() * 1e3;
        if self.cfg.bench_secs <= 0.0 { self.poll_gamepads(); }
        if self.tour_on && self.cfg.bench_secs <= 0.0 {
            self.tour_step();
        } else if self.cfg.bench_secs > 0.0 {
            // Benchmark flight: forward over the forest at treetop height
            // with a slow weave, following the terrain. This is the stress
            // case - near geometry streaming in at speed, the whole valley
            // in view - and it never points the camera into a hillside.
            let t = self.bench_present.map_or(0.0, |start| now.duration_since(start).as_secs_f32());
            if let Some((id, start)) = &self.cfg.bench_sun {
                let mut sun = start.clone();
                sun.azimuth_deg = (start.azimuth_deg + t * 12.).rem_euclid(360.);
                self.scene.set(*id, &sun)?;
            }
            let step = if self.bench_present.is_some() { dt.min(0.05) } else { 0.0 };
            if t >= BENCH_WARMUP_S && self.bench_skip.is_none() {
                self.bench_skip = Some(self.dts.len());
                self.drawn_stalls = (0, 0, 0);
                self.fallen = [0; 3];
                if let Some(live)=self.live.as_mut() {
                    live.animation.formations.start_measurement();
                }
                if let Some(g) = &mut self.governor {
                    g.start_measurement();
                }
            }
            if self.cfg.client.is_none() {
                self.cam.yaw = self.cfg.start_camera.yaw + self.cfg.flight.weave_rad * (t * 0.17).sin();
                let (sy, cy) = self.cam.yaw.sin_cos();
                let heading = Vec3::new(cy, 0.0, sy);
                if !self.cfg.bench_tripod {
                    self.cam.pos += (heading * self.cfg.flight.speed_m_s * step).as_dvec3();
                    // stay above the highest ground on the way ahead
                    let p = self.cam.pos;
                    let mut g: f64 = (self.cfg.ground)(p.x, p.z);
                    for ahead in self.cfg.flight.look_ahead_m {
                        let q = p + (heading * ahead).as_dvec3();
                        g = g.max((self.cfg.ground)(q.x, q.z));
                    }
                    let want = g + self.cfg.flight.over_ground_m as f64;
                    self.cam.pos.y += (want - self.cam.pos.y) * (step as f64 * 1.5).min(1.0);
                }
                self.cam.pitch = self.cfg.start_camera.pitch + 0.05 * (t * 0.23).sin();
                if let Some(id) = self.cfg.bench_lamp {
                    let at = self.cam.pos + 6. * heading.as_dvec3();
                    self.scene.set(id, &voxel_scene::kinds::Transform { at: at.to_array(), ..Default::default() })?;
                }
                if self.cfg.bench_orders { self.exercise_orders(t-BENCH_WARMUP_S,view_size)?; }
            }
            if t > BENCH_WARMUP_S + self.cfg.bench_secs {
                if self.cfg.bench_screenshot { self.shots.request(true)?; }
                self.exit_requested = true;
            }
        } else {
            if self.navigation.active() {
                self.navigation.update(&mut self.cam, f64::from(dt.min(0.1)));
            } else if self.cfg.client.is_none() && !self.playtest.as_ref().is_some_and(|play| play.paused()) {
                self.integrate_input(dt.min(0.1))?;
            }
            // (--exit-after: a window that closes itself, for checks run
            // from a script)
            if self.cfg.exit_after_s > 0.0 && self.time0.elapsed().as_secs_f32() > self.cfg.exit_after_s {
                self.exit_requested = true;
            }
        }
        if let Some(client) = &mut self.cfg.client {
            let shown = shown_area(view_size[0], view_size[1], extent).extent;
            let benchmark = (self.cfg.bench_secs > 0.).then(|| {
                self.bench_present.map_or(0., |start| now.duration_since(start).as_secs_f64()) - f64::from(BENCH_WARMUP_S)
            });
            let (lock, quit, cut) = client.update(
                f64::from(dt), now.duration_since(self.time0).as_secs_f64(), benchmark,
                self.low_fps, [shown.width,shown.height], scale as f32, &mut self.cam, &mut self.scene, &mut self.audio,
                self.swap.as_mut().filter(|_| self.cfg.effects_enabled).map(|s| &mut s.particles),
            )?;
            if cut {
                self.renderer.as_mut().unwrap().discard_camera_history();
            }
            for r in client.dirty.drain(..) {
                let who = if r.detail_only { Who::Detail } else { Who::Hand };
                self.live.as_mut().unwrap().changed(r.lo, r.hi, who, self.renderer.as_mut());
            }
            self.exit_requested |= quit;
            if self.locked != lock { self.set_locked(lock); }
        }
        let mut rate = self.cfg.display.settings.trace_rate;
        let mut light_budget = self.cfg.light_budget;
        // A frame read back for a dump, and the one or two after its
        // megabytes are written out, are long for a reason that tracing
        // less of the picture does not help. Counted, twelve dumps a
        // second held a 1823x1028 window at a quarter of its pixels for
        // two thirds of a run whose mean frame was 2.5 ms of a 5.3 ms
        // budget (2026-12-16), and what was recorded was not what the
        // game looks like.
        if self.sequence.as_ref().is_some_and(|s| s.in_flight()) {
            self.dump_settle = 3;
        } else {
            self.dump_settle = self.dump_settle.saturating_sub(1);
        }
        let dumping = self.dump_settle > 0;
        if let Some(g) = self.governor.as_ref().filter(|_| dumping) {
            rate = [TraceRate::Full, TraceRate::Half, TraceRate::Quarter,
                TraceRate::Eighth, TraceRate::Sixteenth][g.current()];
        }
        if self.frame_idx >= FRAMES_IN_FLIGHT as u64 {
            if let Some(g) = self.governor.as_mut().filter(|_| !dumping && !self.editor.active && !self.playtest.as_ref().is_some_and(|play| play.paused())) {
                let times = self.gpu_times.last();
                if let Some(t) = times {
                    g.observe_work((t.schedule + t.trace + t.shade) as f32);
                }
                let (light, gpu) = times.map_or((0., 0.), |t| (t.light, t.setup + t.total() + t.copy));
                light_budget = g.light_budget(light_budget, light as f32, gpu as f32);
                let mode = match (fifo_ms, times) {
                    (Some(period), Some(t)) => g.fifo_frame(dt, period, (t.setup + t.total() + t.copy) as f32),
                    _ => g.frame(dt),
                };
                rate = [TraceRate::Full, TraceRate::Half, TraceRate::Quarter,
                    TraceRate::Eighth, TraceRate::Sixteenth][mode];
            }
            self.dts.push(dt);
            if let Some(clock) = frame_clock {
                self.clocks.push(
                    clock
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0),
                );
            }
        }

        if let Some(preview) = self.editor.preview_rate() {
            rate = preview;
        }
        self.renderer.as_mut().unwrap().light_budget = light_budget;
        if !self.scene.audio().is_empty() || self.audio.started() {
            self.marker_sounds.sync(self.scene.audio());
            self.audio.update(self.scene.audio(), voxel_audio::Listener {
                at: self.cam.pos, right: self.cam.basis().x_axis.as_dvec3(),
            }, self.editor.active || self.playtest.as_ref().is_some_and(|play| play.paused()));
        }

        let setup = FrameSetup {
            camera: self.cam,
            lod_bias: self.cfg.lod_bias,
            debug: self.cfg.debug,
            beam: self.cfg.beam,
            checkerboard: rate != TraceRate::Full,
            quarter: !matches!(rate, TraceRate::Half | TraceRate::Full),
            eighth: matches!(rate, TraceRate::Eighth | TraceRate::Sixteenth),
            sixteenth: rate == TraceRate::Sixteenth,
            temporal_start: self.cfg.temporal_start,
            eye_submerged: {
                let p = self.cam.pos / voxel_engine::VOXEL_SIZE_M as f64;
                self.live.as_ref().unwrap().streamer().submerged(p.to_array())
            },
            clearance_vox: {
                let p = self.cam.pos / voxel_engine::VOXEL_SIZE_M as f64;
                self.live.as_ref().unwrap().streamer().clearance_vox(p.to_array())
            },
            time_s: self.playtest.as_ref().map_or_else(|| self.time0.elapsed().as_secs_f64(), |play| play.seconds()),
        };
        if self.cfg.debug == 2.0 {
            if let Some(r) = self.renderer.as_mut() {
                let st = r.take_trace_stats();
                let mut row = [0u32; 13];
                row[0] = st[0];
                row[1] = st[1];
                row[2] = st[4];
                row[3] = st[6];
                // (the turns of every lane while its group of rays ran:
                // over the rays' own turns, how much of the GPU idled)
                row[4] = st[2];
                row[5] = st[3];
                row[6] = st[5];
                row[7] = st[32];
                row[8] = st[33];
                row[9] = st[34];
                row[10] = st[112];
                row[11] = st[113];
                row[12] = st[7];
                if timed { self.ray_stats.push(row); }
            }
        }
        self.recent.push_back((setup.camera, setup.clearance_vox));
        if timed && self.dump_cams.is_some() {
            self.all_cams.push((setup.camera, setup.clearance_vox));
        }
        if self.recent.len() > 12 {
            self.recent.pop_front();
        }
        let env_version = self.scene.env_version();
        let effects_version = self.scene.effects_version();
        if self.env_version != env_version || (self.cfg.effects_enabled && self.effects_version != effects_version) {
            let renderer = self.renderer.as_mut().unwrap();
            let env = self.camera_preview.environment(&self.scene);
            let exposure_changed = env.exposure != self.cfg.env.exposure;
            self.cfg.env = env;
            renderer.set_environment(env);
            if exposure_changed { renderer.discard_camera_history(); }
            if self.cfg.effects_enabled {
                if self.effects_version != effects_version {
                    self.cfg.effects.clone_from(self.scene.effects());
                    let emitters = self.scene.emitters();
                    if emitters != self.emitter_ids {
                        let mapping = voxel_scene::effects::emitters_moved(&self.emitter_ids, emitters);
                        self.swap.as_mut().unwrap().particles.remap_emitters(&mapping, emitters.len())?;
                        self.emitter_ids = emitters.to_vec();
                    }
                }
                renderer.set_effects(self.gpu.as_mut().unwrap(), &self.cfg.effects)?;
            }
            self.env_version = env_version;
            self.effects_version = effects_version;
        }
        let (version, lamps) = self.scene.local_lights();
        if self.materials_version != self.scene.materials_version() {
            self.renderer.as_mut().unwrap().set_materials(self.gpu.as_mut().unwrap(), self.scene.materials())?;
            self.materials_version = self.scene.materials_version();
        }
        if version != self.lamp_version {
            self.renderer.as_mut().unwrap().set_local_lights(self.gpu.as_mut().unwrap(), lamps)?;
            self.lamp_version = version;
        }
        let guides = self.editor.guides_enabled();
        let overlay = self.hud_enabled || guides || self.orders.is_some() || self.cfg.client.is_some();
        if self.editor.docked() {
            if self.editor.active { self.editor.refresh(&self.scene, self.live.as_ref())?; }
            if let Some(play) = &self.playtest {
                self.editor.sample_runtime(&self.scene, self.live.as_ref(), &setup.camera, play.seconds());
            }
            self.editor.update_scale(scale);
            let format = self.swap.as_ref().unwrap().surface.format;
            self.editor.prepare_docks(self.gpu.as_mut().unwrap(), slot, format, &self.scene, &setup.camera)?;
        }
        if overlay {
            let surface = &self.swap.as_ref().unwrap().surface;
            let renderer = self.renderer.as_ref().unwrap();
            let area = self.editor.viewport(renderer.width, renderer.height, surface.extent);
            let size = [area.extent.width, area.extent.height];
            let scale = self.window.as_ref().unwrap().scale_factor() as f32;
            let gpu = self.gpu.as_mut().unwrap();
            if self.hud.is_none() {
                self.hud = Some((crate::hud::Hud::default(),
                    voxel_engine::overlay::OverlayRenderer::new(gpu, surface.format, FRAMES_IN_FLIGHT)?));
            }
            let (hud, draw) = self.hud.as_mut().unwrap();
            draw.set_format(gpu, surface.format)?;
            if self.hud_enabled { hud.frame(&setup.camera, size, scale, lamps, self.low_fps); }
            let (list, font) = hud.editor(self.hud_enabled);
            if guides {
                self.editor.update_brush_preview(&self.scene, self.live.as_ref(), &setup.camera, area)?;
                self.editor.update_asset_preview(&self.scene, self.live.as_ref(), &setup.camera, area)?;
                self.editor.patrol_motion(&self.scene, self.live.as_ref(), &setup.camera)?;
                self.editor.draw_guides(&self.scene, &setup.camera, area, list, font);
            }
            if let (Some(orders),Some(live))=(&self.orders,&self.live) {
                orders.draw(list,font,&setup.camera,area,scale,self.editor.cursor,&live.animation.formations.status,
                    &self.scene, self.playtest.as_ref().is_some_and(|p|p.paused()));
            }
            if let Some(client) = &mut self.cfg.client {
                client.game.hud(crate::runtime::Hud { size, scale, camera: &setup.camera, overlay: list, font });
            }
            draw.prepare(gpu, slot, list)?;
        }
        let mut ghost = None;
        if let Some(pass) = &mut self.swap.as_mut().unwrap().ghost {
            pass.reclaim(self.gpu.as_mut().unwrap(), slot);
        }
        if guides {
            if let Some(instance) = self.editor.placement_ghost(&self.scene, setup.camera.pos) {
                let gpu = self.gpu.as_mut().unwrap();
                let swap = self.swap.as_mut().unwrap();
                if swap.ghost.is_none() {
                    swap.ghost = Some(voxel_engine::ghost::Renderer::new(
                        gpu, self.renderer.as_ref().unwrap().set_layout(), swap.gas.set_layout(),
                        swap.surface.format, FRAMES_IN_FLIGHT,
                    )?);
                }
                ghost = Some(swap.ghost.as_mut().unwrap().prepare(gpu, slot, instance)?);
            }
        }
        if let Some(s) = &mut self.sequence {
            let surface = &self.swap.as_ref().unwrap().surface;
            s.prepare(self.gpu.as_mut().unwrap(), surface, &self.scene, slot, self.frame_idx)?;
        }
        if self.shots.wanted() {
            let surface = &self.swap.as_ref().unwrap().surface;
            let renderer = self.renderer.as_ref().unwrap();
            let area = self.editor.viewport(renderer.width, renderer.height, surface.extent);
            if let Err(e) = self.shots.prepare(self.gpu.as_mut().unwrap(), surface, area, &self.scene, slot) {
                if self.cfg.bench_screenshot { return Err(e); }
                self.editor.status(Some(screenshots::report(Err(e))));
            }
        }
        let gpu = self.gpu.as_ref().unwrap();
        let d = &gpu.device;
        let renderer = self.renderer.as_mut().unwrap();
        // the scene's particles for this frame: what is in reach and in view
        // (They are worked out before the streamer is told of the camera,
        // where they used to come between that and the simulation's part:
        // the two are one call now, and what a dig that lands in this
        // frame throws up is to begin with the next frame's particles, as
        // it did - so these cannot come after it. Nothing they read is
        // the streamer's.)
        // (From the eye the shaders have - `TraceRenderer::eye` - as the
        // trees' windows stand before this frame's packets are taken:
        // on the one frame that applies a window's move, the particles'
        // boxes are laid from an eye that may be a step of the f32 off
        // the frame's own, 2 mm at most. Where the tree is walked for
        // them does not depend on it: particle_common.glsl, simOrigin.)
        let draws = self.swap.as_mut().unwrap().particles.prepare(
            renderer.next_parity(),
            &self.cfg.effects,
            &setup.camera,
            renderer.eye(&self.cam, &[]).to_array(),
            view_aspect,
            setup.time_s,
            renderer.wind_speed(),
            setup.clearance_vox * voxel_engine::VOXEL_SIZE_M,
        )?;
        // LOD follows the camera; whatever the streamer has ready is copied
        // in at the top of this frame
        // ... and the simulation's bodies, where they are at this moment,
        // with what it and the digs have changed of the world handed on
        // (`Live::frame`: the simulation goes by the clock, on its own
        // thread).
        let live = self.live.as_mut().unwrap();
        // Geometry follows the pixel footprint of the undocked scene.
        // Moving an editor splitter doesn't change the world budget.
        let mut angle = self.cfg.generation_angle;
        if self.cfg.height != self.cfg.generation_height {
            angle *= f64::from(self.cfg.generation_height) / f64::from(self.cfg.height);
        }
        live.fit_detail(angle, now);
        let boxes = self.scene.take_placement_boxes();
        if !boxes.is_empty() {
            self.editor.invalidate_handles();
            live.placements_changed(boxes, self.cam.pos.to_array(), renderer);
        }
        let stream_writes = {
            let (swap, effects, dig) = (&mut self.swap, &self.cfg.effects, &self.cfg.dig);
            // (what a dig has made of the world, or has been found to
            // have cut loose - a tree gone through at the trunk - which
            // leaves the world and comes down: its rubble is thrown up
            // and the models of its pieces are set, before the next frame
            // is drawn)
            live.frame(&self.cam, Pace::Clock, renderer, &mut |change, _| {
                let (pieces, dug, wholes) = (change.models.len(), change.dug, change.wholes);
                if let Some(swap) = swap.as_mut() {
                    crate::scene_sim::throw_rubble(dig, effects, &change.thrown, |e, at, scale| {
                        swap.particles.burst(e, at, scale)
                    });
                    for (slot, shape) in &change.models {
                        if let Err(e) = swap.bodies.set_dynamic(*slot, shape.dims, &shape.mats) {
                            log::warn!("a piece not drawn: {e}");
                        }
                    }
                }
                match dug {
                    Some(ms) => log::info!("dug: {pieces} pieces broke off ({ms:.1} ms of a thread's time)"),
                    None => log::info!("cut loose: {wholes} whole, and {pieces} pieces"),
                }
                Ok(())
            })?
        };
        // (with what a frame that could not be drawn left unapplied, in
        // order - as much as one frame's share of the staging buffer
        // holds, which but for that is all of it)
        let stream_writes = {
            self.unapplied.extend(stream_writes);
            let mut bytes = 0;
            let fits = self
                .unapplied
                .iter()
                .take_while(|p| {
                    bytes += p.blob.len();
                    bytes <= voxel_engine::gpu_world::UPLOAD_SEGMENT as usize
                })
                .count();
            self.unapplied.drain(..fits.max(1).min(self.unapplied.len())).collect::<Vec<_>>()
        };
        let upload_bytes: usize = stream_writes.iter().map(|p| p.blob.len()).sum();
        let by_liquid = live.bodies.iter().filter(|b| b.spare[1] > 0.5).count();
        self.bodies_most = (self.bodies_most.0.max(live.bodies.len()), self.bodies_most.1.max(by_liquid));
        let st = live.stats;
        if st.bodies > 0 && self.sim_said.elapsed().as_secs_f32() > 5.0 {
            self.sim_said = std::time::Instant::now();
            log::info!(
                "simulation: {} bodies ({} awake), {} contacts, {:.2} ms a step",
                st.bodies, st.awake, st.contacts, st.step_ms
            );
        }
        // (everything laid over the tree from the eye is laid from the
        // eye the shaders have, with the trees' windows where this
        // frame's packets leave them)
        let eye = renderer.eye(&self.cam, &stream_writes).to_array();
        let sound_from = live.animation.sound_time();
        let bodies = match self.editor.tick_timeline(&self.scene, &live.animation.meshes) {
            Some(p) => live.render_preview(self.cam.pos, setup.time_s, p)?,
            None => live.render_bodies(self.cam.pos, setup.time_s)?,
        };
        let body_count = self.swap.as_mut().unwrap().bodies.upload_for_scene(renderer, eye, bodies);
        if self.frame_idx > 0 && !self.marker_sounds.is_empty() {
            if let (Some(from), Some(to)) = (sound_from, live.animation.sound_time()) {
                if to > from {
                    match self.marker_sounds.between(from, to, Some(&live.animation.actors), Some(&live.animation.meshes)) {
                        Ok(shots) => {
                            for &shot in shots {
                                self.audio.play_one_shot(shot);
                            }
                        }
                        Err(e) => log::warn!("skipping animation sounds for this interval: {e:#}"),
                    }
                }
            }
        }
        if self.editor.mesh_status() == editor::PreviewStatus::Ready {
            self.swap.as_mut().unwrap().bodies.upload_meshes(renderer.next_parity(), live.animation.poses.frame())?;
        }
        if let Some(client) = self.cfg.client.as_mut().filter(|c| c.actors.is_some()) {
            let actors = client.actors.as_ref().unwrap();
            let mut collector = client.batch.begin(&actors.models, self.cam, view_size)?;
            collector.cull_components(renderer.environment().sun_dir);
            client.game.actors(&mut collector);
            self.swap.as_mut().unwrap().bodies.upload_crowd(renderer.next_parity(), &client.batch)?;
        } else if live.animation.formations.any() {
            live.animation.collect_units(self.cam, view_size)?;
            self.swap.as_mut().unwrap().bodies.upload_crowd(renderer.next_parity(), &live.animation.formations.frame)?;
        }
        let gas_view = voxel_engine::gas::GasView::of(&self.cam, eye, view_aspect);
        let gas_parity = renderer.next_parity();
        // (diagnostic: with LV_NO_GAS_DRAW there are none in the list)
        let gases = self.swap.as_mut().unwrap().gas.prepare(gas_parity, &gas_view, &live.gases);
        renderer.set_gases(gases);
        let sheets = self.swap.as_mut().unwrap().sheet.prepare(gas_parity, eye, &live.sheets, self.cfg.sheet_liquid);
        renderer.set_sheets(sheets);
        let swap = self.swap.as_mut().unwrap();
        let sharpness = self.cfg.display.settings.sharpness;
        renderer.set_reconstruction(sharpness > 0.);
        if sharpness > 0. && swap.detail.is_none() {
            swap.detail = Some(voxel_engine::screen::Detail::new(
                gpu, renderer.set_layout(), swap.surface.format,
            )?);
        }
        let grid = self.editor.grid_projection(self.cam.pos);
        if grid.is_some() && swap.grid.is_none() {
            swap.grid = Some(voxel_engine::grid::GridRenderer::new(
                gpu, renderer.set_layout(), swap.gas.set_layout(), swap.surface.format,
            )?);
        }
        let frame_no = self.frame_idx;
        let mut presented_frame = None;

        let t_prepared = Instant::now();
        unsafe {
            // this slot's previous frame is done: collect its pass timings
            let mut completed_gpu = None;
            if let Some((submitted, parity)) = self.frames[slot].timings.take() {
                if let Some(t) = renderer.read_times(gpu, parity, false)? {
                    completed_gpu = Some((submitted, t.setup, t.total(), t.copy));
                    if t.total() > 100.0 && !self.dumped {
                        // diagnostic: LV_DUMP_SLOW=file records the exact
                        // cameras of the frames leading up to a stall, for
                        // LV_REPLAY in the headless renderer
                        self.dumped = true;
                        let lines: Vec<String> = self
                            .recent
                            .iter()
                            .map(|(c, clr)| {
                                format!(
                                    "{:016x} {:016x} {:016x} {:08x} {:08x} {:08x}",
                                    c.pos.x.to_bits(),
                                    c.pos.y.to_bits(),
                                    c.pos.z.to_bits(),
                                    c.yaw.to_bits(),
                                    c.pitch.to_bits(),
                                    clr.to_bits()
                                )
                            })
                            .collect();
                        if let Ok(path) = std::env::var("LV_DUMP_SLOW") {
                            let _ = std::fs::write(path, lines.join("\n"));
                        }
                    }
                    if t.total() > 100.0 {
                        log::warn!(
                            "slow GPU frame: pyramid {:.1} schedule {:.1} trace {:.1} light {:.1} shade {:.1} resolve {:.1} ms",
                            t.pyramid, t.schedule, t.trace, t.light, t.shade, t.resolve
                        );
                    }
                    if self.editor.docked() { self.editor.profile_gpu(submitted,&t); }
                    self.gpu_times.push(t);
                }
            }
            d.reset_fences(&[fence])?;
            d.reset_command_buffer(cb, vk::CommandBufferResetFlags::empty())?;
            d.begin_command_buffer(
                cb,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;

            // When the host can submit while the previous draw is in
            // flight, protect shared history, targets and world buffers
            // before the first upload. The per-image semaphore only
            // orders presentation. Keep the barrier through a switch
            // from probing to deferred presentation on this swapchain.
            if !swap.surface.render_done.is_empty() {
                let hazard = [vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                    .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                    .dst_access_mask(vk::AccessFlags2::MEMORY_WRITE | vk::AccessFlags2::MEMORY_READ)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&hazard));
            }
            self.world
                .as_mut()
                .unwrap()
                .record_packets(d, cb, slot, &stream_writes)?;
            if let Some(replacement) = &mut self.rebuild { replacement.record(d, cb, slot)?; }
            // (where the trees' windows stand goes with the bytes, and
            // so does the renderer's hearing that the world it traces
            // has been edited: this is where a packet is applied)
            let corners = renderer.corners();
            renderer.take_window(&stream_writes);
            // A paused authoring view must show the model at the handle,
            // even when several frames separate the gesture and its rebuilt
            // SVO packet. Refresh once on arrival, never on ordinary LOD
            // packets or continuous game simulation.
            if self.editor.active && self.editor.docked()
                && stream_writes.iter().any(|p| p.rebuilt.is_some())
            {
                renderer.discard_camera_history();
            }
            if renderer.corners() != corners {
                log::info!("a window moved: the trees' corners {:?} (they were {:?})", renderer.corners(), corners);
            }
            let t_writes = Instant::now();
            // (the cells of the puffs of gas that have changed, before
            // the passes that read them)
            swap.gas.record_sends(d, cb, gas_parity);
            swap.sheet.record_sends(d, cb, gas_parity);
            // What is drawn over the frame - its bodies, the gases, the
            // scene's particles - in the one order the headless renderer
            // draws them in too (`OverFrame`).
            let over = voxel_engine::gas::OverFrame {
                bodies: &swap.bodies,
                body_count,
                gas: &swap.gas,
                particles: &swap.particles,
                draws: &draws,
            };
            let sequence=std::env::var("LV_DISPATCH_AB").unwrap_or_else(|_|"2".into());
            let mode=(sequence.as_bytes()[frame_no as usize%sequence.len()]-b'0')*u8::from(split.is_some());
            let split=split.filter(|_|mode!=0);
            swap.bodies.set_mode(gas_parity,mode);
            let warm=cb;
            if let Some((bufs,_))=split{
                for cm in bufs {
                    d.reset_command_buffer(cm,vk::CommandBufferResetFlags::empty())?;
                    d.begin_command_buffer(cm,&vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
                }
            }
            let parity = renderer.record_paired(d, split.map_or(cb,|x|x.0[0]), &setup, true, Some(&swap.bodies), split.map(|s|(cb,s.0[2])), |parity, set| {
                swap.particles.record_sim(d, cb, set, parity, frame_no, &draws);
                // (the gases' picture needs nothing of the frame's own)
                over.record_beside(d, cb, set, parity);
                if mode>=3 {swap.bodies.fine_light(d,split.unwrap().0[0],set,parity);}
            })?;

            if let Some(g) = self.governor.as_mut().filter(|_| !self.editor.active) {
                if let Some(mode) = renderer.last_trace_mode() {
                    g.submitted(mode as usize);
                }
            }
            // A native frame uses the full window. A fixed canvas keeps
            // its aspect, and docked previews use their own rectangle.
            let shown_at = self.editor.viewport(renderer.width, renderer.height, swap.surface.extent);
            let cb=if let Some(([world,pre,post],_))=split{
                d.end_command_buffer(warm)?;
                d.end_command_buffer(world)?;
                swap.bodies.launch_view(d,pre,renderer.frame_set(parity),parity,shown_at);
                d.end_command_buffer(pre)?;
                post
            }else{cb};
            let swap_img = swap.surface.images[img_idx as usize];
            let mut shown = swap.background(d, cb, renderer, parity, img_idx as usize, shown_at, sharpness);
            renderer.timed_effects(d, cb, parity, true, |mark| {
                if over.any(parity) || grid.is_some() || ghost.is_some() {
                    over.record_layer(d, cb, renderer.frame_set(parity), parity);
                    mark(0);
                    let to_draw = vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(shown.1)
                        .src_access_mask(shown.2)
                        .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                        .dst_access_mask(
                            vk::AccessFlags2::COLOR_ATTACHMENT_READ
                                | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                        )
                        .old_layout(shown.0)
                        .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                        .image(swap_img)
                        .subresource_range(COLOR_SUBRANGE);
                    d.cmd_pipeline_barrier2(
                        cb,
                        &vk::DependencyInfo::default()
                            .image_memory_barriers(std::slice::from_ref(&to_draw)),
                    );
                    over.record_with_guides(
                        d, cb, renderer.frame_set(parity), parity, swap.surface.views[img_idx as usize],
                        shown_at, mark, swap.grid.as_ref().zip(grid), swap.ghost.as_ref().zip(ghost),
                    );
                    shown = (
                        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                        vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                        vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                    );
                }
                if overlay && self.hud.as_ref().unwrap().1.has_draws(slot) {
                    mark(3);
                    let barrier = vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(shown.1).src_access_mask(shown.2)
                        .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                        .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_READ | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                        .old_layout(shown.0).new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                        .image(swap_img).subresource_range(COLOR_SUBRANGE);
                    d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&[barrier]));
                    self.hud.as_ref().unwrap().1.record(d, cb, swap.surface.views[img_idx as usize], shown_at, slot);
                    shown = (vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                        vk::AccessFlags2::COLOR_ATTACHMENT_WRITE);
                }
            });
            if self.editor.docked() || self.editor.graphics_open() {
                let to_ui = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(shown.1)
                    .src_access_mask(shown.2)
                    .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .old_layout(shown.0)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .image(swap_img)
                    .subresource_range(COLOR_SUBRANGE);
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default()
                        .image_memory_barriers(std::slice::from_ref(&to_ui)),
                );
                let scale = self.window.as_ref().map_or(1., |w| w.scale_factor());
                if self.editor.graphics_open() {
                    self.editor.graphics_mode(graphics::actual_mode(swap.surface.present_mode));
                    self.editor.update_scale(scale);
                } else if self.editor.active && !guides {
                    self.editor.refresh(&self.scene, self.live.as_ref())?;
                    self.editor.update_scale(scale);
                    self.editor.update_brush_preview(&self.scene, self.live.as_ref(), &setup.camera, shown_at)?;
                    self.editor.update_asset_preview(&self.scene, self.live.as_ref(), &setup.camera, shown_at)?;
                    self.editor.update_handles(&self.scene, self.live.as_ref(), &setup.camera, shown_at)?;
                }
                self.editor
                    .record(d, cb, swap_img, slot, swap.surface.format, &setup.camera, shown_at)?;
                shown = (
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::PipelineStageFlags2::COPY,
                    vk::AccessFlags2::TRANSFER_WRITE,
                );
            }
            self.shots.record(d, cb, swap_img, &mut shown);
            if let Some(s) = &self.sequence { s.record(slot, d, cb, swap_img, &mut shown); }
            let to_present = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(shown.1)
                .src_access_mask(shown.2)
                .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                .old_layout(shown.0)
                .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                .image(swap_img)
                .subresource_range(COLOR_SUBRANGE);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&to_present)),
            );
            d.end_command_buffer(cb)?;
            let t_recorded = Instant::now();

            // A deferred present goes before the new submit so it can
            // never get stuck behind an extra frame of GPU work.
            let mut wait_ms = None;
            let mut present_call_ms = None;
            let pending = self.pending_present.take();

            let sema=|s|vk::SemaphoreSubmitInfo::default().semaphore(s).stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS);
            let wait = [vk::SemaphoreSubmitInfo::default()
                .semaphore(acquire)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
            let cbi = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
            // A frame whose end this thread waits for itself before it
            // presents needs no semaphore between its submit and its
            // present. NVIDIA 595.71 on Wayland enters every wait for a
            // semaphore, every submission and three more for a present
            // in a ring of 1024, and the call that wraps the ring spends
            // 1.6-2.0 ms on the processor with the GPU idle
            // (`LV_WATCH_PRESENT` finds it in libnvidia-glcore, in no
            // system call); in some runs the five frames after it also
            // take twice as long over their rays. Six entries a frame
            // made that one draw in 170.67; five make it one in 204.8
            // (fullscreen 2560x1440, 2026-12-16).
            //   The stalls that are left are drawn early (`stalls`). What
            // did not help: the present on a thread and queue of its own
            // (the submit then waits for the same lock, as long); the
            // submit before the present on one queue (this driver's
            // present waits for everything queued, so for that frame
            // too); the frame submitted behind the one being drawn and
            // the present on a second queue (no stall holds a frame
            // then, but the passes are 0.3 ms longer a frame and the
            // slow groups that the gap below prevents come three to
            // sixteen times in 40 s: 166 to 192 fps by the mean of the
            // slowest 1% over eight runs of the loop above the market town,
            // against 187 to 194 over four as it is now); taking the
            // image with a fence instead of a semaphore (as many
            // entries); writing fewer or more timestamps (none of them
            // entries).
            let lean = swap.surface.order == PresentOrder::Previous && self.awake_wait;
            let signal = swap.surface.render_done.get(img_idx as usize).filter(|_| !lean).map(|&semaphore| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(semaphore)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            });
            // The driver's regular stall, where it is due in this draw,
            // is drawn now with submissions of nothing, while the frame
            // before is still on the GPU and this thread would only wait
            // (`stalls`). There has to be time for it.
            // (the longest of this draw's calls that can stall, ms)
            let mut driver_ms = 0f32;
            let mut decoyed = false;
            let watched = pending.is_some() && lean;
            if watched && !self.decoy_off {
                let left = self.gpu_expect - self.last_submit.elapsed().as_secs_f32();
                if left > stalls::ROOM_S && self.stalls.due() {
                    driver_ms = self.decoys.draw(d, gpu.queue)?;
                    decoyed = true;
                    self.drawn_stalls.0 += 1;
                    self.drawn_stalls.1 += u32::from(driver_ms >= stalls::STALL_MS);
                }
            }
            let caught = driver_ms >= stalls::STALL_MS;
            if let Some((prev_idx, prev_suboptimal, submitted)) = pending {
                presented_frame = Some(submitted);
                // The end of the frame before is waited for here, awake:
                // asleep in the driver until half a millisecond before
                // it is due, then watching for it. Left to the present
                // to wait for, this thread was asleep when the frame
                // ended, and in one frame in a hundred the half
                // millisecond it took to be woken and running again was
                // time the GPU stood idle. The same flight in a tiled
                // window at a quarter of the image a frame, five
                // interleaved pairs, 2026-12-09: 1% low 230-240 fps
                // without (mean 235), 241-265 with (mean 251); average
                // 304 and 308. It costs a seventh of one thread.
                // (LV_NO_AWAKE: without.)
                if self.awake_wait {
                    let prev_fence = self.frames[(slot + FRAMES_IN_FLIGHT - 1) % FRAMES_IN_FLIGHT].fence;
                    let left = self.gpu_expect - self.last_submit.elapsed().as_secs_f32() - 0.0005;
                    if left > 0.0 {
                        match d.wait_for_fences(&[prev_fence], true, (left * 1e9) as u64) {
                            Ok(()) | Err(vk::Result::TIMEOUT) => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                    while !d.get_fence_status(prev_fence)? {
                        std::hint::spin_loop();
                    }
                }
                let t_call = Instant::now();
                let measured = timed || self.editor.docked();
                if self.awake_wait && measured {
                    wait_ms = Some((t_call - t_recorded).as_secs_f32() * 1e3);
                }
                if let Some(watch) = &self.present_watch {
                    watch.begin();
                }
                // (its frame was waited for above, so no semaphore: see
                // `lean` above)
                let wait = swap.surface.render_done.get(prev_idx as usize).filter(|_| !self.awake_wait);
                let again = present_image(swap, gpu.queue, prev_idx, wait)?;
                if let Some(watch) = &self.present_watch {
                    watch.end();
                }
                if again || prev_suboptimal {
                    self.needs_recreate = true;
                }
                let held = t_call.elapsed().as_secs_f32() * 1e3;
                driver_ms = driver_ms.max(held);
                present_call_ms = measured.then_some(held);
            }
            // Where frames are heavy, a fifth of a millisecond is let
            // pass between presenting one and handing over the next.
            //   With each frame handed over the moment the last is done
            // and shown, whatever else wants the GPU - the compositor, to
            // draw the screen this window is on - can only break into a
            // frame. Mostly that costs a third of a millisecond. But
            // where a frame is some 3 ms of GPU work (a quarter of the
            // image traced), there are stretches of five to forty frames
            // on end that each take 1.3 ms longer, always in the first
            // large pass after the present, with the rays doing exactly
            // the work they did in the frames around (their counters say
            // so; the same cameras replayed with no window show none of
            // it). Those stretches were the slowest 1% of the benchmark.
            // Given the gap, there is no such stretch, and the passes
            // themselves are 0.15-0.2 ms shorter in the middle frame,
            // which pays for most of it.
            //   The benchmark flight (12 s, a quarter of the image a
            // frame, all effects, tiled window on a 144 Hz screen beside
            // two others; niri, NVIDIA 595.71), three interleaved pairs,
            // 2026-12-09: without, 1% low 193-197 fps, average 285-286,
            // 56-61 frames stalled; with, 1% low 226-229, average
            // 276-277, none stalled. (Two more pairs later that day, the
            // desktop busier: 191 and 199 without, 215 and 209 with.)
            //   Where frames are light (the governor's eighth and
            // sixteenth: 1.8 ms of GPU work) there is no stall to
            // prevent and the gap only costs: average 433 fps to 408, 1%
            // low 267-279 to 271-275, two pairs. So it is on while a
            // frame's GPU work is above GAP_FROM_MS, and on at the
            // start, before anything is known.
            //   What was tried: 0.05, 0.1 and 0.15 ms are not enough
            // (18-48 frames still stalled); 0.3 ms is no better than 0.2
            // in that window and costs its length (1% low 218-221); a
            // gap in every
            // second or third frame only is not enough (23-40 stalled);
            // asleep for a tenth of a millisecond instead of spinning,
            // 14 still stalled; before the present instead of after it,
            // as good; asking the
            // driver whether the queue is idle, nothing; the rays' pass
            // as four or eight dispatches instead of one, nothing (20-58
            // stalled). It has to be there before a stretch begins:
            // switched on once two frames running had stalled, it left
            // 20-23 frames stalled and the 1% low at 196. And it is the
            // wait itself that counts, not GPU time already idle: a
            // quarter of a millisecond counted from when the frame
            // before ended (0.11 ms then left to wait, on average) left
            // 21-22 stalled. Nor is it the spinning on the fence
            // above (LV_NO_AWAKE: the same stretches), the streamer, the
            // scene's effects or the simulation (all off: the same
            // stretches), or what the streamer uploads.
            // (LV_GAP_MS: another length; 0 for none.)
            if self.gpu_expect > GAP_FROM_MS * 1e-3 {
                self.gap_on = true;
            } else if self.gpu_expect > 0.0 && self.gpu_expect < GAP_BELOW_MS * 1e-3 {
                self.gap_on = std::env::var_os("LV_GAP_ALWAYS").is_some();
            }
            let mut gap_started = None;
            // How long it has to be goes by the window. In the tiled
            // window above, on a 1920x1080 screen, 0.2 ms was enough.
            // Fullscreen at
            // 2560x1440, in a 40 s loop over a market town,
            // 0.2 ms left seven groups of five to eight frames that each
            // took 1.1-1.9 ms longer over the same rays, in each of two
            // runs (1% low 198-200 fps, the mean of the slowest 1% 175);
            // with 0.3 ms there were none in four runs (202-204 and
            // 187-194), and none in three more with 0.3 or 0.4 ms
            // earlier that day (2026-12-16). So the length is drawn
            // through those two points, by the window's pixels.
            //   The engine's own flight has no such group fullscreen at
            // 0.2 ms, and there the longer gap only costs: 323 fps on
            // average to 314-315 at a quarter of the image a frame, the
            // 1% low as it was (252; 252-255).
            let frame_gap = self.frame_gap.unwrap_or_else(|| {
                let megapixels = (extent.width * extent.height) as f32 * 1e-6;
                (0.115 + 0.05 * megapixels).clamp(0.2, 0.4) * 1e-3
            });
            if frame_gap > 0.0 && self.gap_on && presented_frame.is_some() {
                self.gap_frames += 1;
                let t = Instant::now();
                gap_started = Some(t);
                while t.elapsed().as_secs_f32() < frame_gap {
                    std::hint::spin_loop();
                }
            }
            let t_presented = Instant::now();
            let start = Instant::now();
            let end;
            let waits=if let Some(([world,pre,_],[ready,done]))=split{
                let ibuf=|b| vk::CommandBufferSubmitInfo::default().command_buffer(b);
                let issue=|q,b,src:&[vk::SemaphoreSubmitInfo],dst:&[vk::SemaphoreSubmitInfo]|{
                    d.queue_submit2(q,&[vk::SubmitInfo2::default().command_buffer_infos(&[ibuf(b)])
                        .wait_semaphore_infos(src).signal_semaphore_infos(dst)], vk::Fence::null())
                };
                issue(gpu.queue,warm,&[],&[sema(ready)])?;
                issue(gpu.wave.unwrap().0,world,&[sema(ready)],&[sema(done)])?;
                issue(gpu.queue,pre,&[],&[])?;
                end=[sema(acquire),sema(done)]; &end[..]
            }else{&wait[..]};
            d.queue_submit2(
                gpu.queue,
                &[vk::SubmitInfo2::default()
                    .wait_semaphore_infos(waits)
                    .command_buffer_infos(&cbi)
                    .signal_semaphore_infos(signal.as_slice())],
                fence,
            )?;
            driver_ms = driver_ms.max(start.elapsed().as_secs_f32() * 1e3);
            if watched {
                if !caught && driver_ms >= stalls::STALL_MS {
                    self.drawn_stalls.2 += 1;
                    // (after a decoy that drew nothing; due, with no
                    // time for a decoy; or before any was due)
                    self.fallen[if decoyed { 0 } else if self.stalls.due() { 1 } else { 2 }] += 1;
                }
                self.stalls.observe(driver_ms, decoyed, caught);
            }
            self.shots.submitted(slot);
            if let Some(s) = &mut self.sequence { s.submitted(slot); }
            swap.bodies.mesh_frame_submitted(parity);
            self.last_submit = Instant::now();
            self.frames[slot].timings = Some((frame_no, parity));
            if let Some(t) = self.gpu_times.last() {
                // (what its passes took, and its copy to the screen's image)
                let took = (t.total() as f32 + 0.12) * 1e-3;
                self.gpu_expect = if self.gpu_expect == 0.0 { took } else { 0.8 * self.gpu_expect + 0.2 * took };
            }
            // Use one order throughout this draw, even if the final
            // probe sample changes the order for the next one.
            let order = swap.surface.order;
            if order == PresentOrder::Previous {
                self.pending_present = Some((img_idx, suboptimal, frame_no));
            } else {
                presented_frame = Some(frame_no);
                let start = (timed || self.editor.docked() || order.probing()).then(Instant::now);
                let wait = swap.surface.render_done.get(img_idx as usize);
                if present_image(swap, gpu.queue, img_idx, wait)? || suboptimal {
                    self.needs_recreate = true;
                }
                present_call_ms = start.map(|t| t.elapsed().as_secs_f32() * 1e3);
                if let (Some(ms), Some((_, setup, passes, copy))) = (present_call_ms, completed_gpu) {
                    swap.surface.order.observe(ms, (setup + passes + copy) as f32);
                    if order.probing() && !swap.surface.order.probing() {
                        log::info!("{:?} presentation order {:?}", swap.surface.present_mode, swap.surface.order);
                    }
                }
            }
            let mut slot_wait_ms = 0.;
            if let Some(target) = order.wait_slot(slot, self.sync_after_submit) {
                // Waiting here keeps winit's next input dispatch close to
                // simulation, even when two draws can be queued at once.
                let start = self.editor.docked().then(Instant::now);
                let next = self.frames[target].fence;
                #[cfg(target_os = "linux")]
                if swap.surface.nap_slots && order == PresentOrder::OnSubmit
                    && (0.001..=0.010).contains(&self.gpu_expect)
                    // Under load, runnable LOD workers can delay the
                    // drawing thread. Leave quiet scenes asleep.
                    && self.live.as_ref().is_some_and(|live| live.streamer().stats()
                        .pending.load(std::sync::atomic::Ordering::Relaxed) != 0)
                    && !d.get_fence_status(next)?
                {
                    // A blocking fence wake can land on the next 1 ms
                    // tick. Sleep through the predictable part of the
                    // previous draw, then check between short naps. The
                    // previous draw generally began just before acquire.
                    // Cap both the prediction and the number of checks.
                    use std::time::Duration;
                    let left = (self.gpu_expect - 0.0013).min(0.005)
                        - t_acquire.elapsed().as_secs_f32();
                    if left > 0.00015 {
                        std::thread::sleep(Duration::from_secs_f32(left));
                    }
                    let mut watch_late = true;
                    'wait: for _ in 0..48 {
                        if d.get_fence_status(next)? { break; }
                        // Another sleep on an already late frame can add
                        // a scheduler tick to the slowest intervals. Poll
                        // briefly at most once, then resume sleeping.
                        if watch_late && t_acquire.elapsed().as_secs_f32() > self.gpu_expect * 1.15 {
                            watch_late = false;
                            let pulse = Instant::now();
                            while pulse.elapsed() < Duration::from_micros(1250) {
                                for _ in 0..128 { std::hint::spin_loop(); }
                                if d.get_fence_status(next)? { break 'wait; }
                            }
                        }
                        std::thread::sleep(Duration::from_micros(50));
                    }
                }
                d.wait_for_fences(&[next], true, u64::MAX)?;
                if let Some(start) = start {
                    slot_wait_ms = start.elapsed().as_secs_f32() * 1e3;
                }
            }
            if self.editor.docked() {
                if let Some(live)=&self.live {
                    let ms=|a:Instant,b:Instant| (b-a).as_secs_f32()*1e3;
                    // Charge a pre-submit present just once.
                    let present=present_call_ms.unwrap_or(0.);
                    let pacing=ms(t_recorded,t_presented)
                        - if order == PresentOrder::Previous {present} else {0.};
                    self.editor.profile_frame(frame_no,dt,[
                        ms(t_begin,t_acquire),ms(t_acquire,t_prepared),ms(t_prepared,t_recorded),
                        pacing.max(0.) + slot_wait_ms,ms(t_presented,self.last_submit),present,
                    ], [renderer.width, renderer.height], [extent.width, extent.height],
                        graphics::actual_mode(swap.surface.present_mode), gpu.validation_enabled, rate, live);
                }
            }
            if timed && self.frame_idx >= FRAMES_IN_FLIGHT as u64 {
                let ms = |a: Instant, b: Instant| (b - a).as_secs_f32() * 1e3;
                let formations = &self.live.as_ref().unwrap().animation.formations;
                let (batch, models) = self.cfg.client.as_ref()
                    .and_then(|c| c.actors.as_ref().map(|a| (&c.batch, a.models.as_slice())))
                    .unwrap_or_else(|| (&formations.frame, formations.units.models()));
                self.latency.push(LatencySample {
                    crowd: batch.counts(),
                    triangles: batch.geometry_triangles(models),
                    posed_parts: batch.posed_parts(),
                    clock_index: self.dts.len() - 1,
                    draw: frame_no,
                    presented: presented_frame,
                    wait_ms,
                    present_ms: present_call_ms,
                    gap_ms: gap_started.map_or(0., |t| ms(t, t_presented)),
                    submit_ms: ms(t_presented, self.last_submit),
                    post_submit_ms: 0.,
                    gpu: completed_gpu,
                });
                // A slot wait, immediate present, or profiler
                // allocation can take longer than queue submission itself.
                let post_submit = ms(self.last_submit, Instant::now());
                self.latency.last_mut().unwrap().post_submit_ms = post_submit;
                self.phases.push([
                    ms(t_acquire, t_prepared),
                    ms(t_begin, t_fence),
                    ms(t_fence, t_acquire),
                    ms(t_prepared, t_writes),
                    ms(t_writes, t_recorded),
                    ms(t_presented, self.last_submit),
                    upload_bytes as f32 / 1e6,
                    ms(t_recorded, t_presented),
                    between,
                    dt * 1e3,
                    post_submit,
                ]);
            }
            // hitch forensics: when a frame blew past 40 ms, say which
            // phase ate it (CPU-side; the fence wait covers GPU backlog)
            let total_s = t_begin.elapsed().as_secs_f32();
            if (dt > 0.040 || total_s > 0.035) && self.frame_idx > 100 {
                let total = total_s * 1e3;
                let fence_ms = (t_fence - t_begin).as_secs_f32() * 1e3;
                log::warn!(
                    "hitch: dt {:.1} ms | this frame: fence {:.1} ms, rest {:.1} ms | camera {:.2},{:.2},{:.2} yaw {:.3} pitch {:.3}",
                    dt * 1e3, fence_ms, total - fence_ms,
                    self.cam.pos.x, self.cam.pos.y, self.cam.pos.z,
                    self.cam.yaw.to_degrees(), self.cam.pitch.to_degrees()
                );
            }
        }
        // A deferred first submission has no presentation yet.
        if self.cfg.bench_secs > 0.0 && self.bench_present.is_none()
            && !self.needs_recreate && presented_frame.is_some()
        {
            self.bench_present = Some(Instant::now());
            self.cam = self.cfg.start_camera;
            self.dts.clear();
            self.report_begin = 0;
            self.clocks.clear();
            self.phases.clear();
            self.gpu_times.clear();
            self.all_cams.clear();
            self.ray_stats.clear();
            self.latency.clear();
            self.gap_frames = 0;
            log::info!("BENCH first present on current swapchain; {BENCH_WARMUP_S:.0} s warmup, {:.2} s measured", self.cfg.bench_secs);
        }
        self.frame_idx += 1;

        if self.cfg.after_settle.is_some()
            && self.frame_idx % 64 == 0
            && (self.live.as_ref().is_some_and(|live| live.streamer().settled())
                // (a camera that never rests leaves the streamer never
                // quite done: two minutes is long enough to have waited)
                || self.time0.elapsed().as_secs_f32() > 120.0)
        {
            if let Some(job) = self.cfg.after_settle.take() {
                log::info!("the world has caught up with the camera: building it at full detail in the background");
                // (it is not waited for: leaving before it is done leaves
                // the cache as it was)
                let _ = job();
            }
        }
        if self.last_report.elapsed().as_secs_f32() > 2.0 && self.dts.len() - self.report_begin > 100 {
            let span = &self.dts[self.report_begin..];
            let (avg, p99, p999) = latency::report(span, &mut self.report_scratch);
            self.report_begin = self.dts.len();
            self.low_fps = Some(p99.recip());
            log::info!(
                "{} frames: avg {:.0} fps ({:.2} ms) | 1% low {:.0} fps ({:.2} ms) | 0.1% low {:.0} fps | pos {:.0},{:.0},{:.0} speed {:.2} m/s",
                span.len(),
                1.0 / avg,
                avg * 1e3,
                1.0 / p99,
                p99 * 1e3,
                1.0 / p999,
                self.cam.pos.x,
                self.cam.pos.y,
                self.cam.pos.z,
                if self.cfg.bench_secs > 0. {
                    if self.cfg.bench_tripod { 0. } else { self.cfg.flight.speed_m_s }
                } else { self.speed },
            );
            {
                use std::sync::atomic::Ordering::Relaxed;
                let st = self.live.as_ref().unwrap().streamer().stats();
                log::info!(
                    "  lod stream: {} refined, {} coarsened, {} pending, {:.1} MB queued, nodes {:.1}M / mats {:.0} MB high water, {:.1}M / {:.0} MB live ({:.0} MB occupied){}",
                    st.refined.load(Relaxed),
                    st.coarsened.load(Relaxed),
                    st.pending.load(Relaxed),
                    st.queued_bytes.load(Relaxed) as f64 / 1e6,
                    st.nodes_top.load(Relaxed) as f64 / 1e6,
                    st.mats_top.load(Relaxed) as f64 / 1e6,
                    st.nodes_used.load(Relaxed) as f64 / 1e6,
                    st.mats_used.load(Relaxed) as f64 / 1e6,
                    st.mats_occupied.load(Relaxed) as f64 / 1e6,
                    if st.out_of_space.load(Relaxed) > 0 { " (OUT OF SPACE)" }
                    else if st.constrained.load(Relaxed) { " (holding room for edits)" }
                    else { "" },
                );
            }
            self.last_report = Instant::now();
            if self.dts.len() > 20000 && !timed {
                self.dts.clear();
                self.report_begin = 0;
                self.gpu_times.clear();
            }
        }
        Ok(())
    }

    fn set_editor(&mut self, on: bool) -> Result<()> {
        if on == self.editor.active {
            return Ok(());
        }
        if on {
            let format = self
                .swap
                .as_ref()
                .context("editor needs an open window")?
                .surface.format;
            anyhow::ensure!(
                editor::supports_format(format),
                "unsupported editor surface format {format:?}"
            );
            self.editor
                .allocate(self.gpu.as_mut().unwrap(), FRAMES_IN_FLIGHT)?;
            self.leave_walk();
            if let Some(live)=&mut self.live {live.animation.formations.discard_orders()?;}
            self.orders=None;
            self.editor.was_locked = self.locked;
            self.set_locked(false);
        } else {
            self.set_locked(self.editor.was_locked);
        }
        self.input.state.clear();
        self.gamepads.invalidate();
        self.tour_on = false;
        self.editor.toggle(on);
        if on {
            self.editor.mount(&self.scene, self.live.as_ref())?;
            if self.cfg.profiler { self.editor.open_profiler()?; }
        }
        if self.editor.has_cancelled_drag_preview() { self.sync_drag_preview(); }
        self.sync_editor_camera()?;
        if let Some(live) = &mut self.live {
            live.edit_mode(on);
        }
        if let Some(w) = &self.window {
            w.set_title(if on {
                "LongVoxel · Edit mode"
            } else {
                "LongVoxel"
            });
        }
        Ok(())
    }

    fn finish_editor_change(&mut self, result: Result<bool>) {
        if matches!(result, Ok(false)) { return; }
        // A rejected release can still have removed the last transient pose.
        let sync = (|| -> Result<()> {
            self.editor.invalidate_handles();
            let costs = self.scene.drain();
            if let Some(live) = &mut self.live {
                let preparing = self.editor.mesh_status() == editor::PreviewStatus::Building;
                let capacity = if preparing { usize::MAX } else { self.swap.as_ref().map_or(usize::MAX, |s| s.bodies.joint_capacity()) };
                if costs.contains(&voxel_scene::Cost::Mesh)
                    || (costs.contains(&voxel_scene::Cost::Reupload)
                        && !live.animation.meshes.try_sync_with_capacity(&self.scene, capacity)?) {
                    let meshes = self.scene.meshes()?;
                    if let Some((gpu, swap)) = self.gpu.as_mut().zip(self.swap.as_mut()) {
                        let empty = meshes.joint_count() == 0;
                        let first = self.editor.docked() && swap.bodies.joint_capacity() == 0;
                        // Start compiling when the first GLB enters the library,
                        // often before there is any actor to upload.
                        let waiting = first && (!empty || self.scene.defs("mesh").next().is_some())
                            && !swap.bodies.prepare_meshes(gpu)?;
                        if waiting && !empty {
                            self.editor.set_mesh_status(editor::PreviewStatus::Building);
                        } else {
                            swap.bodies.set_meshes(gpu, &meshes.assets().map(|a| a.geometry()).collect::<Vec<_>>(), meshes.joint_count())?;
                            self.editor.set_mesh_status(editor::PreviewStatus::Ready);
                        }
                    }
                    live.animation.poses.clear();
                    live.animation.meshes = meshes;
                }
                if costs.contains(&voxel_scene::Cost::Rig)
                    || (costs.contains(&voxel_scene::Cost::Reupload)
                        && !live.animation.actors.try_sync_instances(&self.scene)?) {
                    let renderer = self.gpu.as_ref().zip(self.swap.as_mut().map(|s| &mut s.bodies));
                    live.refresh_actors(&self.scene, renderer)?;
                }
                let units = &mut live.animation.formations.units;
                let pending = self.editor.formation_status() != editor::PreviewStatus::Ready;
                if formation_preview::needs_plan(&self.scene, units, &costs, pending)? {
                    if self.editor.docked() {
                        self.formation_preview.request();
                        self.editor.set_formation_status(editor::PreviewStatus::Building);
                    } else {
                        let next = self.scene.plan_crowd(Some(units))?.run()?;
                        if let Some((gpu, swap)) = self.gpu.as_mut().zip(self.swap.as_mut()) {
                            if !next.shares_models(units) || next.len() > swap.bodies.crowd_capacity() {
                                swap.bodies.set_crowd(gpu, next.models(), next.len())?;
                            }
                        }
                        live.animation.formations = crate::animation::Formations::new(next);
                    }
                }
                if costs.contains(&voxel_scene::Cost::Markers) {
                    live.animation.actors.sync_markers(&self.scene)?;
                    live.animation.meshes.sync_markers(&self.scene)?;
                }
                if costs.contains(&voxel_scene::Cost::Sim) {
                    live.sync_scene(&self.scene)?;
                }
            }
            Ok(())
        })();
        if let Err(err) = result.and(sync) {
            self.editor.status(Some(err.to_string()));
            log::error!("editor: {err:#}");
        }
    }

    fn dock_request(&mut self, result: Result<Option<editor::Request>>) -> bool {
        use editor::Request;
        let action = match result {
            Ok(None) => return false,
            Err(err) => Err(err),
            Ok(Some(Request::Handled)) => return true,
            Ok(Some(Request::Changed)) => {
                self.finish_editor_change(Ok(true));
                return true;
            }
            Ok(Some(Request::Document(doc))) => self.document_action(doc),
            Ok(Some(Request::Frame)) => self.frame_editor_selection(),
            Ok(Some(Request::Settings)) => self.open_graphics(),
            Ok(Some(Request::Play)) => self.toggle_playtest(),
            Ok(Some(Request::Pause)) => self.pause_playtest(false),
            Ok(Some(Request::Step)) => self.pause_playtest(true),
        };
        if let Err(err) = action {
            self.editor.status(Some(err.to_string()));
            log::error!("editor: {err:#}");
        }
        true
    }

    fn select_pointer(&mut self) -> Result<bool> {
        let Some(swap) = self.swap.as_ref() else {
            return Ok(false);
        };
        let Some(renderer) = self.renderer.as_ref() else {
            return Ok(false);
        };
        let shown = self.editor.viewport(renderer.width, renderer.height, swap.surface.extent);
        self.editor.refresh(&self.scene, self.live.as_ref())?;
        self.editor.update_scale(self.window.as_ref().map_or(1., |w| w.scale_factor()));
        if let Some(changed) = self.editor.brush_click(&mut self.scene, self.live.as_ref(), &self.cam, shown)? { return Ok(changed); }
        if let Some(changed) = self.editor.field_click(&mut self.scene, shown) { return Ok(changed); }
        let exposure = self.camera_preview.environment(&self.scene).exposure;
        if let Some(changed) = self.editor.creation_click(&mut self.scene, self.cam, exposure, shown)? { return Ok(changed); }
        if let Some(changed) = self.editor.entity_action_click(&mut self.scene, shown)? { return Ok(changed); }
        if self.editor.browse_click(&self.scene, self.live.as_ref(), shown)? { return Ok(false); }
        if let Some(changed) = self.editor.asset_click(&mut self.scene, self.live.as_ref(), &self.cam, shown)? {
            return Ok(changed);
        }
        self.editor.press_selection(&self.scene, self.live.as_ref(), &self.cam, shown, self.modifiers)?;
        Ok(false)
    }

    fn poll_gamepads(&mut self) {
        use gamepad::Mode;
        // A packaged client owns its bindings, including any menus.
        // Never feed its controls to the editor's action map as well.
        if let Some(client) = &mut self.cfg.client {
            let mode = if client.input.focused { Mode::Play } else { Mode::Inactive };
            if self.gamepads.poll(mode, &mut self.pad_changes) {
                client.input.pad.cancel();
            }
            for event in self.pad_changes.drain(..) {
                client.input.pad.set(event.control, event.value);
            }
            return;
        }
        let mode = if !self.focused {
            Mode::Inactive
        } else if self.editor.graphics_open() {
            Mode::Settings
        } else if self.editor.active || self.playtest.as_ref().is_some_and(|play| play.paused()) {
            Mode::Inactive
        } else {
            Mode::Play
        };
        let mut changes = std::mem::take(&mut self.pad_changes);
        if self.gamepads.poll(mode, &mut changes) {
            self.input.state.release_where(|c| matches!(c, Control::Pad(_)));
        }
        for event in changes.drain(..) {
            let key = Control::Pad(event.control);
            if mode == Mode::Settings && event.capture {
                if let Some(edit) = self.editor.capture_control(key) { self.graphics_action(edit); }
            } else if mode == Mode::Play {
                if let Some(pressed) = self.input.state.set_strength(key, event.value) {
                    if event.value > 0. && self.tour_on {
                        self.tour_on = false;
                        if let Some(w) = &self.window { w.set_title("LongVoxel"); }
                    }
                    self.game_edges(pressed);
                }
            }
        }
        self.pad_changes = changes;
    }

    fn press_game_control(&mut self, control: Control, repeat: bool) -> bool {
        if self.cfg.bench_secs > 0. { return false; }
        let Some(pressed) = self.input.state.press(control, repeat) else { return false };
        self.game_edges(pressed);
        true
    }

    fn game_edges(&mut self, pressed: voxel_scene::input::Actions) {
        if pressed.contains(Action::ToggleWalk) { self.toggle_walk(); }
        if pressed.contains(Action::Jump) && self.walking.is_some() { self.jump_pressed = true; }
    }

    fn set_locked(&mut self, lock: bool) {
        if self.locked && !lock {
            self.input.state.release_where(|key| matches!(key, Control::Mouse(_)));
        }
        if let Some(w) = &self.window {
            if lock {
                let _ = w
                    .set_cursor_grab(CursorGrabMode::Locked)
                    .or_else(|_| w.set_cursor_grab(CursorGrabMode::Confined));
                w.set_cursor_visible(false);
            } else {
                let _ = w.set_cursor_grab(CursorGrabMode::None);
                w.set_cursor_visible(true);
            }
        }
        self.locked = lock;
        self.editor.set_play_capture(lock || self.orders.is_some());
    }

    fn cleanup(&mut self) {
        if let Some(gpu) = self.gpu.as_ref() {
            unsafe {
                let _ = gpu.device.device_wait_idle();
                self.decoys.destroy(&gpu.device);
                for f in &self.frames {
                    if let Some((_,v))=f.split {for s in v{gpu.device.destroy_semaphore(s,None);}}
                    gpu.device.destroy_semaphore(f.acquire, None);
                    gpu.device.destroy_fence(f.fence, None);
                    gpu.device.free_command_buffers(gpu.cmd_pool, &[f.cb]);
                }
            }
        }
        if let Some(gpu) = &mut self.gpu {
            if let Some(s) = self.sequence.take() { s.destroy(gpu); }
            if let Some(result) = self.shots.ready(gpu, None) { screenshots::report(result); }
            if let Some(task) = self.rebuild.take() { task.destroy(gpu); }
            self.editor.destroy(gpu);
            if let Some((_, hud)) = self.hud.take() { hud.destroy(gpu); }
        }
        self.frames.clear();
        self.destroy_swapchain();
        if let Some(r) = self.renderer.take() {
            r.destroy(self.gpu.as_mut().unwrap());
        }
        if let (Some(sl), true) = (self.surface_loader.as_ref(), self.surface != vk::SurfaceKHR::null()) {
            unsafe { sl.destroy_surface(self.surface, None) };
            self.surface = vk::SurfaceKHR::null();
        }
        let mut gpu = match self.gpu.take() {
            Some(g) => g,
            None => return,
        };
        // (the streamer goes before the world it was building; and with
        // it now the simulation's thread, which used to go on until the
        // viewer itself was let go, a moment later)
        drop(self.live.take());
        if let Some(w) = self.world.take() {
            w.destroy(&mut gpu);
        }
    }
}

impl App {
    fn open_window(&mut self, el: &ActiveEventLoop) -> Result<()> {
        let mut attrs = Window::default_attributes()
            .with_title(self.cfg.client.as_ref().map_or("LongVoxel", |client| client.game.title()))
            .with_inner_size(PhysicalSize::new(self.cfg.width, self.cfg.height));
        if self.cfg.display.settings.fullscreen {
            // (LV_MONITOR: on the screen of that name - DP-4, say - or of
            // that size - 2560x1440 - and not on whichever has the
            // focus: a benchmark means one screen.)
            let wanted = std::env::var("LV_MONITOR").ok();
            let monitor = wanted.as_deref().and_then(|w| {
                el.available_monitors().find(|m| {
                    m.name().is_some_and(|n| n == w)
                        || format!("{}x{}", m.size().width, m.size().height) == w
                })
            });
            if wanted.is_some() && monitor.is_none() {
                log::warn!("LV_MONITOR: no such screen; fullscreen where the focus is");
            }
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(monitor)));
        }
        let window = el.create_window(attrs).context("create window")?;
        let gpu = self.gpu.as_ref().unwrap();
        use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
        let surface = unsafe {
            ash_window::create_surface(
                &gpu.entry,
                &gpu.instance,
                window.display_handle()?.as_raw(),
                window.window_handle()?.as_raw(),
                None,
            )
        }
        .context("create surface")?;
        self.window = Some(window);
        // (the thread that makes the window is the one that presents)
        self.present_watch = present_watch::Watch::from_env();
        self.surface = surface;
        self.surface_loader = Some(ash::khr::surface::Instance::new(&gpu.entry, &gpu.instance));
        unsafe {
            for _ in 0..FRAMES_IN_FLIGHT {
                let cb = gpu
                    .device
                    .allocate_command_buffers(
                        &vk::CommandBufferAllocateInfo::default()
                            .command_pool(gpu.cmd_pool)
                            .level(vk::CommandBufferLevel::PRIMARY)
                            .command_buffer_count(1),
                    )
                    .context("allocate viewer command buffer")?[0];
                let split=if let Some((_,pool))=gpu.wave {
                    let add=|pool|->Result<_>{Ok(gpu.device.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1))?[0])};
                    let sem=||gpu.device.create_semaphore(&vk::SemaphoreCreateInfo::default(),None);
                    Some(([add(pool)?,add(gpu.cmd_pool)?,add(gpu.cmd_pool)?],[sem()?,sem()?]))
                }else{None};
                self.frames.push(Frame { cb, split, acquire: vk::Semaphore::null(), fence: vk::Fence::null(), timings: None });
                let slot = self.frames.last_mut().unwrap();
                slot.acquire = gpu.device.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
                slot.fence = gpu.device.create_fence(
                    &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None)?;
            }
        }
        self.needs_recreate = !self.create_swapchain().context("create swapchain")?;
        if !self.needs_recreate {
            if self.cfg.edit { self.set_editor(true)?; }
            else if self.cfg.client.is_none() { self.set_locked(true); }
        }
        if self.cfg.client.is_some() { return Ok(()); }
        log::info!("Tab toggles edit mode. Click an object to inspect its transform. B opens the voxel brush. A opens assets. H opens the entity hierarchy.");
        log::info!("controls: {}. Mouse looks around, scroll adjusts fly speed, F2 opens graphics settings, F3 shows the HUD and light ranges, F11 toggles fullscreen and Esc releases the cursor. When available, P jumps 4,096 m ahead and N shifts the detailed tree.", control_labels(&self.input));
        Ok(())
    }
}

impl Drop for App {
    fn drop(&mut self) { self.cleanup(); }
}

impl App {
    fn replay_editor_input(&mut self, el: &ActiveEventLoop) {
        while !self.editor.releasing_drag && !el.exiting() {
            let Some(earlier) = self.deferred_input.pop_front() else { break };
            self.handle_window_event(el, earlier);
        }
    }

    fn handle_window_event(&mut self, el: &ActiveEventLoop, event: WindowEvent) {
        if let Some(client) = &mut self.cfg.client {
            let origin = self.swap.as_ref().map_or(glam::Vec2::ZERO, |swap| {
                let offset = shown_area(self.cfg.width, self.cfg.height, swap.surface.extent).offset;
                glam::Vec2::new(offset.x as f32, offset.y as f32)
            });
            if client.input.event(&event, origin, self.locked) { return; }
        }
        if self.editor.has_cancelled_drag_preview() { self.sync_drag_preview(); }
        if self.editor.rebuilding() {
            match &event {
                WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                    if event.physical_key == PhysicalKey::Code(KeyCode::Escape) {
                        self.cancel_rebuild("World rebuild cancelled".into());
                    }
                    return;
                }
                WindowEvent::MouseInput { button: winit::event::MouseButton::Left, state: ElementState::Pressed, .. } => {
                    if let (Some(renderer), Some(swap)) = (&self.renderer, &self.swap) {
                        let shown = self.editor.viewport(renderer.width, renderer.height, swap.surface.extent);
                        if self.editor.rebuild_cancel_hit(shown) {
                            self.cancel_rebuild("World rebuild cancelled".into());
                        }
                    }
                    return;
                }
                WindowEvent::DroppedFile(_) | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => return,
                _ => {}
            }
        }
        match event {
            WindowEvent::DroppedFile(path) if self.editor.active => {
                if let Err(e) = self.editor.import_dropped(&self.scene, &path) { self.editor.status(Some(e.to_string())); }
            }
            WindowEvent::CloseRequested if self.editor.docked() => {
                if let Err(error) = self.close_document() {
                    self.editor.status(Some(error.to_string()));
                }
                if self.exit_requested { el.exit(); }
            }
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Moved(_) => {
                if let (Some(s), Some(w)) = (&mut self.swap, &self.window) {
                    s.surface.fifo_ms = graphics::fifo_period(s.surface.present_mode, w);
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.end_navigation(None);
                self.editor.cancel_drag();
                if self.swap.is_some() {
                    self.needs_recreate = true;
                    // A fractional scale change can configure the old
                    // logical size at the new scale, then send the new
                    // width and height separately. A transient surface
                    // can even exceed both monitor sizes. Only wait for
                    // configurations needing new targets. Never restart
                    // the timer during a continuous drag.
                    if let (Some(window), Some(trace)) = (&self.window, &self.renderer) {
                        let size = window.inner_size();
                        let [w, h] = self.cfg.display.frame_size([size.width, size.height]);
                        let cap = trace.output();
                        if w > cap.width || h > cap.height {
                            self.grow_at.get_or_insert_with(||
                                Instant::now() + std::time::Duration::from_millis(28));
                        } else {
                            self.grow_at = None;
                        }
                    }
                }
            }
            WindowEvent::ModifiersChanged(mods) => self.modifiers = mods.state(),
            WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    match event.state {
                        ElementState::Pressed => {
                            if restored_press(&mut self.restored_keys, code, is_synthetic) { return; }
                            if code == KeyCode::F12
                                && !self.editor.graphics_open()
                                && !self.modifiers.intersects(ModifiersState::ALT | ModifiersState::SUPER | ModifiersState::CONTROL)
                                && (self.editor.active || !self.input.bindings().iter().flatten().any(|c| *c == Control::Key(code)))
                            {
                                if !event.repeat {
                                    if let Err(e) = self.shots.request(self.modifiers.shift_key()) {
                                        self.editor.status(Some(e.to_string()));
                                    }
                                }
                                return;
                            }
                            if self.navigation.key(code, true) {
                                if code == KeyCode::Escape { self.end_navigation(None); }
                                return;
                            }
                            if let Some(result) = self.editor.import_key(&self.scene, code, event.text.as_deref(), self.modifiers) {
                                self.finish_editor_change(result);
                                return;
                            }
                            if self.editor.graphics_open() {
                                if !event.repeat {
                                    if let Some(action) = self.editor.graphics_key(code, self.modifiers) { self.graphics_action(action); }
                                }
                                return;
                            }
                            if self.editor.docked() {
                                let result = self.editor.dock_key(&mut self.scene, self.live.as_ref(), code,
                                    event.text.as_deref(), self.modifiers, event.repeat);
                                if self.dock_request(result) { return; }
                            }
                            match self.orders_key(code,event.repeat) {
                                Ok(true)=>return,
                                Err(e)=>{log::warn!("orders: {e:#}");return;}
                                _=>{}
                            }
                            if self.playtest.is_some() {
                                if code == KeyCode::Escape {
                                    self.reset_play_input();
                                    return;
                                }
                                if self.playtest.as_ref().is_some_and(|play| play.paused()) {
                                    return;
                                }
                                // The pointer and keyboard belong to the editor until the
                                // game viewport is captured. Keep display controls available.
                                if !self.locked && !matches!(code, KeyCode::F2 | KeyCode::F3 | KeyCode::F11) {
                                    return;
                                }
                            }
                            if self.editor.active && code == KeyCode::F3 && !self.editor.graphics_open() {
                                if !event.repeat { self.hud_enabled = !self.hud_enabled; }
                                return;
                            }
                            if self.editor.active && code == KeyCode::F2 {
                                if !event.repeat {
                                    if let Err(e) = self.open_graphics() { log::warn!("graphics settings: {e:#}"); }
                                }
                                return;
                            }
                            if code == KeyCode::Tab {
                                if !event.repeat && !self.cfg.edit {
                                    if let Err(e) = self.set_editor(!self.editor.active) {
                                        log::error!("editor: {e:#}");
                                    }
                                }
                                return;
                            }
                            if self.editor.active {
                                if let Some(changed) = self.editor.field_key(&mut self.scene, code, event.text.as_deref(), self.modifiers) {
                                    self.finish_editor_change(Ok(changed));
                                    return;
                                }
                                let exposure = self.camera_preview.environment(&self.scene).exposure;
                                if let Some(result) = self.editor.creation_key(&mut self.scene, self.cam, exposure, code, event.text.as_deref(), self.modifiers, event.repeat) {
                                    self.finish_editor_change(result);
                                    return;
                                }
                                match self.editor.id_input(&self.scene, self.live.as_ref(), code, event.text.as_deref(), self.modifiers) {
                                    Ok(true) => return,
                                    Err(e) => { self.editor.status(Some(e.to_string())); return; }
                                    Ok(false) => {}
                                }
                                if code == KeyCode::KeyF && self.modifiers.is_empty() {
                                    if !event.repeat {
                                        if let Err(error) = self.frame_editor_selection() {
                                            self.editor.status(Some(error.to_string()));
                                        }
                                    }
                                    return;
                                }
                                if code == KeyCode::Escape {
                                    if event.repeat || self.editor.cancel_drag() || self.editor.close_browser() || self.editor.cancel_assets() || self.editor.close_brush() {
                                        return;
                                    }
                                    let _ = self.set_editor(false);
                                    self.set_locked(false);
                                    return;
                                }
                                if code != KeyCode::F11 {
                                    if !event.repeat {
                                        let result = self.editor.key(&mut self.scene, code, self.modifiers);
                                        self.finish_editor_change(result);
                                    }
                                    return;
                                }
                            }
                            if self.tour_on && code != KeyCode::F11 {
                                // the tour hands the camera over
                                self.tour_on = false;
                                if let Some(w) = &self.window {
                                    w.set_title("LongVoxel");
                                }
                            }
                            if self.press_game_control(Control::Key(code), event.repeat) { return; }
                            match code {
                                KeyCode::Escape => self.set_locked(false),
                                KeyCode::F3 if !event.repeat => self.hud_enabled = !self.hud_enabled,
                                KeyCode::F2 if !event.repeat => {
                                    if let Err(e) = self.open_graphics() { log::warn!("graphics settings: {e:#}"); }
                                }
                                KeyCode::F11 => {
                                    if !event.repeat {
                                        let mut settings = self.cfg.display.settings;
                                        settings.fullscreen = self.window.as_ref().is_some_and(|w| w.fullscreen().is_none());
                                        self.apply_graphics(settings);
                                    }
                                }
                                KeyCode::KeyQ if self.editor.playing() => {
                                    if !event.repeat { self.dock_request(Ok(Some(editor::Request::Play))); }
                                }
                                KeyCode::KeyQ => el.exit(),
                                KeyCode::KeyB => {
                                    // throw the scene's sparks, if it
                                    // has any, six metres ahead
                                    let ahead = self.cam.pos + self.cam.basis().z_axis.as_dvec3() * 6.0;
                                    if let (Some(sparks), Some(swap)) =
                                        (self.cfg.effects.effect_named("sparks"), self.swap.as_mut())
                                    {
                                        swap.particles.burst(
                                            sparks,
                                            ahead.to_array(),
                                            1.0,
                                        );
                                    }
                                }
                                KeyCode::KeyG => {
                                    // throw a body where the camera looks
                                    if let Some(live) = self.live.as_mut().filter(|live| live.simulated()) {
                                        let kind = live.throw(self.thrown, self.cam.pos, self.cam.basis().z_axis);
                                        self.thrown += 1;
                                        log::info!("thrown: {kind}");
                                    }
                                }
                                KeyCode::KeyH => {
                                    // a heap of them, let fall ahead
                                    if let Some(live) = self.live.as_mut().filter(|live| live.simulated()) {
                                        let ahead = self.cam.basis().z_axis;
                                        let flat = glam::Vec3::new(ahead.x, 0.0, ahead.z).normalize_or_zero();
                                        live.heap(40, self.cam.pos + flat.as_dvec3() * 7.0 + DVec3::Y * 2.0);
                                        log::info!("a heap of 40 bodies, 7 m ahead");
                                    }
                                }
                                KeyCode::KeyK => self.build_bridge(),
                                KeyCode::KeyL | KeyCode::KeyO => self.soft_thing(code),
                                KeyCode::KeyM => self.smoke_pot(),
                                KeyCode::KeyU => self.spring(),
                                KeyCode::KeyJ => {
                                    if let Some(live) = self.live.as_mut().filter(|live| live.simulated()) {
                                        live.clear_bodies();
                                        log::info!("bodies cleared");
                                    }
                                }
                                KeyCode::KeyF | KeyCode::KeyR | KeyCode::KeyX | KeyCode::KeyT | KeyCode::KeyY => {
                                    self.change_world(code);
                                }
                                KeyCode::KeyV => {
                                    // the long view and back: from a
                                    // valley the far world is hidden
                                    // behind the nearest ridge
                                    if let Some((pos, pitch)) = self.before_vista.take() {
                                        self.leave_walk();
                                        self.cam.pos = pos;
                                        self.cam.pitch = pitch;
                                        log::info!("back from the vista");
                                    } else {
                                        self.before_vista = Some((self.cam.pos, self.cam.pitch));
                                        let p = self.cam.pos;
                                        let g = (self.cfg.ground)(p.x, p.z);
                                        self.cam.pos.y = g + 4600.0;
                                        self.cam.pitch = (-6f32).to_radians();
                                        log::info!("vista: 4600 m over the ground (V to return)");
                                    }
                                }
                                KeyCode::KeyN => {
                                    // The detailed tree's window moved a
                                    // shift cell (4,096 m) with the camera
                                    // where it is: east, back, south, back,
                                    // down, back, by turns. Nothing is to
                                    // be seen of it. (A window that follows
                                    // the camera comes back by itself if
                                    // the move leaves the camera more than
                                    // three quarters of a cell from its
                                    // middle: two moves, as little to be
                                    // seen.)
                                    const TURNS: [[i32; 3]; 6] = [[1, 0, 0], [-1, 0, 0], [0, 0, 1], [0, 0, -1], [0, -1, 0], [0, 1, 0]];
                                    let by = TURNS[self.shift_turn % TURNS.len()];
                                    self.shift_turn += 1;
                                    if let Some(live) = self.live.as_ref() {
                                        live.streamer().shift(0, by);
                                        log::info!("the detailed tree's window asked to move {by:?} shift cells (it stands at {:?})", live.streamer().corner(0));
                                    }
                                }
                                KeyCode::KeyP => {
                                    // A shift cell on, the way the camera
                                    // faces, as high over the ground as it
                                    // is: the windows follow a camera that
                                    // jumps as one that flies.
                                    let ahead = self.cam.basis().z_axis;
                                    let flat = glam::Vec3::new(ahead.x, 0.0, ahead.z).normalize_or_zero().as_dvec3();
                                    let p = self.cam.pos;
                                    let over = p.y - (self.cfg.ground)(p.x, p.z);
                                    self.leave_walk();
                                    self.cam.pos += flat * 4096.0;
                                    self.cam.pos.y = (self.cfg.ground)(self.cam.pos.x, self.cam.pos.z) + over;
                                    log::info!("4,096 m on: at {:.1},{:.1},{:.1}", self.cam.pos.x, self.cam.pos.y, self.cam.pos.z);
                                }
                                KeyCode::KeyE => {
                                    // How much of the image is traced each
                                    // frame: as the frame-rate floor needs
                                    // (if there is one); then a quarter, an
                                    // eighth, a sixteenth - each faster and
                                    // less exact in motion - and round again.
                                    let mut settings = self.cfg.display.settings;
                                    settings.trace_rate = match settings.trace_rate {
                                        TraceRate::Quarter => TraceRate::Eighth,
                                        TraceRate::Eighth => TraceRate::Sixteenth,
                                        TraceRate::Sixteenth if self.cycle_adaptive => TraceRate::Adaptive,
                                        _ => TraceRate::Quarter,
                                    };
                                    self.apply_graphics(settings);
                                }
                                _ => {}
                            }
                        }
                        ElementState::Released => {
                            self.restored_keys.remove(&code);
                            self.navigation.key(code, false);
                            self.input.state.release(Control::Key(code));
                        }
                    }
                }
            }
            WindowEvent::Focused(true) => self.focused = true,
            WindowEvent::Focused(false) => {
                self.focused = false;
                if let Some(o)=self.orders.as_mut(){o.drag=None;}
                self.end_navigation(None);
                self.gamepads.invalidate();
                self.editor.cancel_field();
                self.editor.dismiss_menu();
                self.restored_keys.clear();
                self.jump_pressed = false;
                self.editor.cancel_drag();
                self.modifiers = ModifiersState::default();
                self.input.state.clear();
                self.set_locked(false);
                self.editor.dock_release();
                self.editor.cursor = None;
                self.editor.was_locked = false;
                self.editor.graphics_lost_focus();
            }
            WindowEvent::CursorMoved { position, .. } if !self.locked => {
                self.editor.dock_motion([position.x, position.y]);
                if self.modifiers.control_key() {
                    self.editor.pointer_with_snap([position.x, position.y], true);
                } else {
                    self.editor.move_pointer([position.x, position.y]);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(o)=self.orders.as_mut(){o.drag=None;}
                self.editor.cancel_drag();
                self.editor.dock_release();
                self.editor.cursor = None;
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } => {
                if self.editor.graphics_open() {
                    if let Some(action) = self.editor.capture_control(Control::Mouse(button)) {
                        self.graphics_action(action);
                        return;
                    }
                    if button == winit::event::MouseButton::Left {
                        if let (Some(swap), Some(renderer)) = (&self.swap, &self.renderer) {
                            let shown = self.editor.viewport(renderer.width, renderer.height, swap.surface.extent);
                            self.editor.update_scale(self.window.as_ref().map_or(1., |w| w.scale_factor()));
                            if let Some(action) = self.editor.graphics_click(shown) { self.graphics_action(action); }
                        }
                    }
                } else if self.editor.active {
                    if button == winit::event::MouseButton::Right {
                        let result = self.editor.dock_context(&self.scene, self.live.as_ref());
                        if self.dock_request(result) { return; }
                    }
                    if self.start_navigation(button) { return; }
                    if button == winit::event::MouseButton::Left {
                        let result = self.editor.dock_pointer(&mut self.scene, self.live.as_ref(), self.modifiers);
                        if self.dock_request(result) { return; }
                        let result = self.select_pointer();
                        self.finish_editor_change(result);
                    }
                } else if self.orders_mouse(button,true).unwrap_or_else(|e|{log::warn!("orders: {e:#}");true}) {
                    return;
                } else if self.editor.playing() && !self.locked {
                    if button == winit::event::MouseButton::Left {
                        let result = self.editor.dock_pointer(&mut self.scene, self.live.as_ref(), self.modifiers);
                        if self.dock_request(result) { return; }
                    }
                    if self.editor.pointer_over_viewport() && !self.playtest.as_ref().is_some_and(|play| play.paused()) {
                        self.set_locked(true);
                    }
                } else if !self.locked {
                    self.set_locked(true);
                } else if self.press_game_control(Control::Mouse(button), false) {
                    self.tour_on = false;
                }
            }
            WindowEvent::MouseInput { state: ElementState::Released, button, .. } => {
                self.input.state.release(Control::Mouse(button));
                if self.end_navigation(Some(button)) { return; }
                if !self.editor.graphics_open() && self.orders_mouse(button,false).unwrap_or_else(|e|{log::warn!("orders: {e:#}");true}) {return;}
                if self.editor.playing() && button == winit::event::MouseButton::Left {
                    self.editor.dock_release();
                }
                if self.editor.active && !self.editor.graphics_open() && button == winit::event::MouseButton::Left {
                    let result = self.editor.pointer_up(&mut self.scene, self.live.as_ref());
                    self.finish_editor_change(result);
                }
            }
            WindowEvent::MouseWheel { .. } if self.editor.graphics_open() => {}
            WindowEvent::MouseWheel { delta, .. } if self.editor.playing() && !self.locked => {
                let y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y,
                };
                if y != 0. { self.editor.scroll_docks(if y > 0. { -1 } else { 1 }); }
            }
            WindowEvent::MouseWheel { delta, .. } if self.editor.active => {
                let y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                    MouseScrollDelta::PixelDelta(p) => p.y / 60.,
                };
                if y != 0. {
                    if self.navigate_wheel(y) { return; }
                    let lines = if y > 0. { -1 } else { 1 };
                    if !self.editor.scroll_docks(lines) && !self.editor.scroll_browser(&self.scene, lines) { self.editor.scroll_assets(lines); }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60.0,
                };
                self.speed = (self.speed * 1.2f32.powf(y)).clamp(0.5, 5000.0);
            }
            WindowEvent::RedrawRequested => {
                if self.swap.is_some() || self.needs_recreate {
                    if self.grow_at.is_some_and(|at| Instant::now() < at) {
                        return;
                    }
                    self.grow_at = None;
                    if let Err(e) = self.draw() {
                        self.error = Some(e.context("drawing window"));
                        el.exit();
                    }
                    self.draw_end = Instant::now();
                }
            }
            _ => {}
        }
    }

}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_none() && self.error.is_none() {
            if let Err(error) = self.open_window(el) { self.error = Some(error); el.exit(); }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Preserve input order across an outstanding mouse release. In
        // particular an immediate Save or Undo must see the final mouse pose.
        // Redraws continue polling the worker and presenting the last scene.
        self.replay_editor_input(el);
        if el.exiting() { return; }
        if self.editor.releasing_drag && !matches!(event, WindowEvent::RedrawRequested) {
            if matches!(event, WindowEvent::CursorMoved { .. })
                && matches!(self.deferred_input.back(), Some(WindowEvent::CursorMoved { .. })) {
                self.deferred_input.pop_back();
            }
            self.deferred_input.push_back(event);
            return;
        }
        self.handle_window_event(el, event);
    }

    fn device_event(&mut self, _el: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            if let Some(client) = &mut self.cfg.client {
                if self.locked { client.input.motion += glam::Vec2::new(dx as f32, dy as f32); }
                return;
            }
            if self.navigation.active() {
                self.navigation.motion(&mut self.cam, dx, dy);
            } else if self.locked {
                self.cam.yaw += dx as f32 * 0.0022;
                self.cam.pitch =
                    (self.cam.pitch - dy as f32 * 0.0022).clamp(-1.55, 1.55);
            }
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.exit_requested {
            if let Some(live) = &self.live { live.animation.formations.report(); }
            let n = self.dts.len();
            if n > 200 || self.bench_skip.is_some_and(|i| i < n) {
                // Non-benchmark timed exits keep their original warmup.
                let skip = self.bench_skip.filter(|&i| i < n).unwrap_or_else(|| {
                    let mut elapsed = 0.0;
                    self.dts.iter().position(|dt| {
                        elapsed += dt;
                        elapsed > BENCH_WARMUP_S
                    }).unwrap_or(0).min(n.saturating_sub(101))
                });
                if let Ok(path) = std::env::var("LV_DUMP_CLOCK") {
                    // diagnostic: each measured frame's start and length,
                    // to set against what else the machine was doing
                    let text: String = self.dts[skip..]
                        .iter()
                        .zip(&self.clocks[skip..])
                        .map(|(dt, c)| format!("{c:.6} {:.4}\n", dt * 1e3))
                        .collect();
                    let _ = std::fs::write(path, text);
                }
                let span = &self.dts[skip..];
                let (avg, p99, p999) = latency::report(span, &mut self.report_scratch);
                let [width, height] = self.renderer.as_ref().map_or(
                    [self.cfg.width, self.cfg.height], |r| [r.width, r.height],
                );
                log::info!(
                    "BENCH internal {}x{}: {} frames | avg {:.0} fps ({:.2} ms) | 1% low {:.0} fps ({:.2} ms) | 0.1% low {:.0} fps ({:.2} ms)",
                    width, height, span.len(),
                    1.0 / avg, avg * 1e3,
                    1.0 / p99, p99 * 1e3,
                    1.0 / p999, p999 * 1e3,
                );
                let mean = latency::tail_mean(&self.report_scratch);
                log::info!("BENCH mean of slowest 1%: {:.2} fps ({:.4} ms)", 1.0/mean, mean*1e3);
                let preview = self.editor.preview_rate();
                match self.governor.as_ref().filter(|_| preview.is_none()).map(|g| g.record()) {
                    Some((share, switches)) => log::info!(
                        "BENCH rate: target {:.0} fps - full {:.1}%, half {:.1}%, quarter {:.1}%, eighth {:.1}%, sixteenth {:.1}%; changed {} time(s)",
                        self.cfg.display.settings.target_fps,
                        share[0] * 100.0,
                        share[1] * 100.0,
                        share[2] * 100.0,
                        share[3] * 100.0,
                        share[4] * 100.0,
                        switches
                    ),
                    None => log::info!(
                        "BENCH rate: {} of the image traced each frame",
                        match preview.unwrap_or(self.cfg.display.settings.trace_rate) {
                            TraceRate::Full => "all",
                            TraceRate::Half => "half",
                            TraceRate::Quarter => "a quarter",
                            TraceRate::Eighth => "an eighth",
                            TraceRate::Sixteenth => "a sixteenth",
                            TraceRate::Adaptive => unreachable!("adaptive viewer has a governor"),
                        }
                    ),
                }
                if let Some((all, slow)) = latency::phase_means(&self.phases, skip) {
                    let line = |p: [f64; 11]| {
                        format!(
                            "interval {:.2} = between frames {:.2} pre {:.2} fence {:.2} acquire {:.2} uploads {:.2} record {:.2} pre-submit wait and presentation {:.2} submit {:.2} post-submit including slot wait {:.2} ms; {:.2} MB uploaded",
                            p[9], p[8], p[0], p[1], p[2], p[3], p[4], p[7], p[5], p[10], p[6]
                        )
                    };
                    log::info!("BENCH cpu, all frames:  {}", line(all));
                    log::info!("BENCH cpu, slowest 1%:  {}", line(slow));
                }
                if let Some(r) = &self.renderer {
                    log::info!(
                        "BENCH the eye was reported under water in {} frames of the run; {} frames were traced without the temporal start",
                        r.wet_frames, r.unstarted_frames
                    );
                }
                if self.bodies_most.0 > 0 {
                    log::info!(
                        "BENCH bodies: at most {} drawn in a frame, at most {} with liquid by them",
                        self.bodies_most.0, self.bodies_most.1
                    );
                }
                if self.gap_frames > 0 {
                    log::info!(
                        "BENCH idle gap after a present ({}): in {:.0}% of the run's frames",
                        self.frame_gap.map_or("by the window's size".into(), |s| format!("{:.2} ms", s * 1e3)),
                        self.gap_frames as f32 / (self.frame_idx.max(1)) as f32 * 100.0,
                    );
                }
                if let Ok(path) = std::env::var("LV_DUMP_STATS") {
                    // (diagnostic, with --debug 2: what the pattern's
                    // rays did each frame - how many, their iterations,
                    // those before a first step, the far tree's share,
                    // every lane's turns, descents, climbs; the hole
                    // rays' count, turns and lanes' turns; rays through
                    // water and their turns; rays with a stretch not
                    // vouched for)
                    let lines: Vec<String> =
                        self.ray_stats.iter().map(|r| r.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(" ")).collect();
                    let _ = std::fs::write(path, lines.join("\n"));
                }
                if let Ok(path) = std::env::var("LV_DUMP_PHASES") {
                    // (diagnostic: each measured frame's CPU phases and
                    // megabytes uploaded, a line a frame)
                    let lines: Vec<String> =
                        self.phases.iter().map(|p| p.iter().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(" ")).collect();
                    let _ = std::fs::write(path, lines.join("\n"));
                }
                if let Some(path) = &self.dump_cams {
                    let lines: Vec<String> = self
                        .all_cams
                        .iter()
                        .map(|(c, clr)| {
                            format!(
                                "{:016x} {:016x} {:016x} {:08x} {:08x} {:08x}",
                                c.pos.x.to_bits(),
                                c.pos.y.to_bits(),
                                c.pos.z.to_bits(),
                                c.yaw.to_bits(),
                                c.pitch.to_bits(),
                                clr.to_bits()
                            )
                        })
                        .collect();
                    let _ = std::fs::write(path, lines.join("\n"));
                }
                let measured = self.latency.iter().filter(|s| s.clock_index >= skip);
                if let Some(path) = std::env::var_os("LV_DUMP_LATENCY") {
                    if let Err(e) = latency::write(path.as_ref(), measured.clone(), &self.clocks, &self.dts) {
                        log::error!("writing frame latency capture: {e}");
                    }
                }
                let mut c: Vec<_> = measured.filter_map(|s| s.present_ms).collect();
                if c.len() > 100 {
                    c.sort_by(|a, b| a.total_cmp(b));
                    let q = |p: f32| c[((c.len() as f32 * p) as usize).min(c.len() - 1)];
                    log::info!(
                        "BENCH the present call itself: median {:.2} ms, slowest 10% {:.2}, slowest 1% {:.2}, slowest 0.1% {:.2}; over half a millisecond in {} of {}",
                        q(0.5), q(0.9), q(0.99), q(0.999), c.iter().filter(|ms| **ms > 0.5).count(), c.len()
                    );
                }
                if self.drawn_stalls != (0, 0, 0) {
                    log::info!(
                        "BENCH driver stalls: decoys begin {} draws after one{}; {} draw(s) sent one, {} drew the stall; {} fell in a present or a submit ({} straight after a decoy, {} with no time for one, {} before any was due)",
                        self.stalls.beat().map_or("?".into(), |b| b.to_string()),
                        if self.stalls.futile() { " (given up: they draw none)" } else { "" },
                        self.drawn_stalls.0, self.drawn_stalls.1, self.drawn_stalls.2,
                        self.fallen[0], self.fallen[1], self.fallen[2]
                    );
                }
                for (call, n) in self.present_watch.iter().flat_map(|w| w.report()) {
                    log::info!("BENCH a late present was in {call}: {n} time(s)");
                }
                for line in self.present_watch.iter().flat_map(|w| w.late()) {
                    log::info!("BENCH late present {line}");
                }
                // GPU-side view of the same frames: where the time goes
                let g = &self.gpu_times[skip.min(self.gpu_times.len())..];
                if let Ok(path) = std::env::var("LV_DUMP_TIMES") {
                    // diagnostic: per-frame pass times, one line a frame
                    // (as the headless renderer writes them)
                    let text: String = g
                        .iter()
                        .map(|t| {
                            // (after the total: the trace's parts)
                            // (and last: all effects, then the bodies among them)
                            format!(
                                "{:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\n",
                                t.schedule, t.trace, t.light, t.shade, t.resolve, t.total(),
                                t.trace_parts[0], t.trace_parts[1], t.trace_parts[2], t.trace_parts[3], t.trace_parts[4],
                                t.effects, t.effects_parts[1]
                            )
                        })
                        .collect();
                    let _ = std::fs::write(path, text);
                }
                if g.len() > 100 {
                    let m = g.len() as f64;
                    let mean = |f: fn(&PassTimes) -> f64| g.iter().map(f).sum::<f64>() / m;
                    let mut ranked: Vec<_> = g.iter().collect();
                    ranked.sort_unstable_by(|a, b| a.total().total_cmp(&b.total()));
                    log::info!(
                        "BENCH gpu ms: before the passes {:.2} | pyramid {:.2} beam {:.2} schedule {:.2} trace {:.2} light {:.2} shade {:.2} resolve {:.2} effects {:.2} | total avg {:.2}, p99 {:.2}, max {:.2} | then its copy to the screen's image {:.2}",
                        mean(|t| t.setup),
                        mean(|t| t.pyramid), mean(|t| t.beam), mean(|t| t.schedule), mean(|t| t.trace), mean(|t| t.light),
                        mean(|t| t.shade), mean(|t| t.resolve), mean(|t| t.effects),
                        mean(|t| t.total()),
                        ranked[(m * 0.99) as usize].total(),
                        ranked[ranked.len() - 1].total(),
                        mean(|t| t.copy),
                    );
                    // Average *the same* slow frames for every pass. The
                    // sum of independent per-pass percentiles is misleading.
                    let tail = &ranked[g.len() - g.len().div_ceil(100)..];
                    let slow = |f: fn(&PassTimes) -> f64| {
                        tail.iter().map(|t| f(t)).sum::<f64>() / tail.len() as f64
                    };
                    log::info!(
                        "BENCH GPU slowest 1% ms | trace {:.2} light {:.2} shade {:.2} resolve {:.2} | bodies {:.2} gas {:.2} other effects {:.2} | passes {:.2}",
                        slow(|t| t.trace), slow(|t| t.light), slow(|t| t.shade), slow(|t| t.resolve),
                        slow(|t| t.effects_parts[1]), slow(|t| t.effects_parts[0] + t.effects_parts[2]),
                        slow(|t| t.effects - t.effects_parts.iter().sum::<f64>()), slow(|t| t.total()),
                    );
                }
            }
            el.exit();
            return;
        }
        // A minimized or occluded window may receive no redraw. Complete the
        // released gesture before processing subsequent keys, saves and close.
        if self.editor.releasing_drag || (!self.editor.active && self.editor.needs_pose_poll()) {
            self.sync_drag_preview();
        }
        self.replay_editor_input(el);
        if el.exiting() { return; }
        if let Some(w) = &self.window {
            let size = w.inner_size();
            if size.width == 0 || size.height == 0 {
                if self.editor.needs_pose_poll() {
                    el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + std::time::Duration::from_millis(8)));
                } else {
                    el.set_control_flow(ControlFlow::Wait);
                }
            } else if let Some(at) = self.grow_at.filter(|&at| Instant::now() < at) {
                el.set_control_flow(ControlFlow::WaitUntil(at));
            } else {
                el.set_control_flow(ControlFlow::Poll);
                w.request_redraw();
            }
        }
    }
}

#[cfg(test)]
mod shown_tests {
    use super::*;

    #[test]
    fn a_frame_keeps_its_shape_in_any_window() {
        let ext = |width, height| vk::Extent2D { width, height };
        // the same shape: all of the window
        let a = shown_area(2560, 1440, ext(2560, 1440));
        assert_eq!((a.offset.x, a.offset.y, a.extent), (0, 0, ext(2560, 1440)));
        let a = shown_area(2560, 1440, ext(1280, 720));
        assert_eq!((a.offset.x, a.offset.y, a.extent), (0, 0, ext(1280, 720)));
        // a tall column: the frame across it, black above and below
        let a = shown_area(2560, 1440, ext(1272, 1387));
        assert_eq!((a.offset.x, a.extent), (0, ext(1272, 715)));
        assert_eq!(a.offset.y, (1387 - 715) / 2);
        // a wide strip: black at the sides
        let a = shown_area(2560, 1440, ext(2560, 700));
        assert_eq!((a.offset.y, a.extent), (0, ext(1244, 700)));
        assert_eq!(a.offset.x, (2560 - 1244) / 2);
    }
}
