//! Trace renderer: beam pre-pass, primary trace into a G-buffer,
//! lighting-cache update, deferred shading, temporal resolve.
//! Headless readback and the windowed viewer both wrap this.
//!
//! Bindings (one layout, one set per frame parity):
//!  0 colour out (rgba16f)   1 nodes             2 material bytes
//!  3 empty radius            4 node normals      5 depth out
//!  6 colour history         7 depth history     8 G-buffer (rgba32ui)
//!  9 material table        10 lighting cache   11 shaded colour of each
//! 12 frame uniforms        13 lighting requests    pattern ray (rgba16f)
//! 14 shaded colour of the rays traced out of turn (rgba16f)
//! 15 min-depth pyramid of the previous frame   16 scheduled ray list
//! 17 sticky near depth out   18 sticky near depth history
//! 24 when each pixel was last traced, and what it mirrors (r16f)
//! 27 depth of each pattern ray (r32f)
//! 39 local-light BVH, 40 emissive irradiance in scenes with point lights
//! 41 cloud density, distance and lighting workspace

mod cloud;
mod pipelines;
mod refine;
use crate::atmosphere::{sky_terms, Environment};
use crate::corner;
use crate::gpu::{Buffer, Gpu, Image};
use crate::material::MaterialRegistry;
use crate::stream::Packet;
use crate::types::{Camera, FrameParams, FrameSetup};
use anyhow::{Context as _, Result};
use ash::vk;
use glam::DVec3;
use gpu_allocator::MemoryLocation;

/// Lighting-cache capacity in texels (must match LC_SLOTS_LOG2 in
/// lightcache.glsl).
const LC_SLOTS: u64 = 1 << 24;
/// Extra device memory when point lights and emissive materials coexist.
/// A world may acquire its first light long after the first frame.
pub const EMISSION_CACHE_BYTES: u64 = 4 * LC_SLOTS;
/// Lighting requests the queue can hold; the per-frame budget is a
/// runtime setting below this.
const REQ_CAPACITY: u32 = 1 << 19;
const REQ_STRIDE: u64 = 48;
const REQ_HEADER: u64 = 16;
// One bit per cache slot, shared by primary, transmitted and reflected
// hits in worlds with diffuse bounces. Zeroed alongside the queue count.
const REQ_BITS: u64 = LC_SLOTS / 8;
/// Per-parity slot in the frame-uniform buffer (>= any device's
/// minUniformBufferOffsetAlignment).
const UBO_SLOT: u64 = 4096;
// (the frame's parameters fit in it: they outgrew 1024 once, and that was
// a write past the buffer's end)
const _: () = assert!(std::mem::size_of::<FrameParams>() as u64 <= UBO_SLOT);
const TIMESTAMPS: u32 = 19;
// The last query is written only when the application draws a HUD.
const HUD_TIMESTAMP: u32 = TIMESTAMPS;
/// Levels of the min-depth pyramid (2 px .. 256 px blocks); must match
/// PYR_LEVELS in depthpyr.glsl.
const PYR_LEVELS: u32 = 8;
/// Frames a tile's rays go unaccelerated once the camera has come to
/// rest: one full jitter cycle, after which the near-depth history holds
/// everything each of its pixels can ever return (must cover the
/// 16-frame cycle, and stay below NEAR_HOLD in frame.glsl). The tiles
/// take it in turns, an eighth of them at a time (raystart.glsl).
const REST_WARMUP: u32 = 18;
/// Slots of the table of cells seen too coarse (SEEN_SLOTS in trace.comp).
pub(crate) const SEEN_SLOTS: usize = 1 << 15;
/// Most pixels that can be traced out of turn in one frame (HOLE_CAP in
/// frame.glsl).
const HOLE_CAP: u32 = 1 << 18;
/// How many places of the holes' list are walked with the pattern's rays
/// (HOLES_WITH in frame.glsl).
const HOLES_WITH: u32 = 16384;

/// Maximum traced grid, including full-rate frames during a camera cut.
/// Each tile holds 1024 rays. Keep in sync with the constants in frame.glsl.
#[derive(Clone, Copy, Debug)]
struct RayLayout {
    tiles: u32,
    /// Capacity of each tile metadata array, also specialization ID 8.
    /// Reuse the same pipelines across viewport resizes within a class.
    tile_stride: u32,
    bytes: u64,
    split: bool,
    storage: recovery::Storage,
}

mod recovery;

impl RayLayout {
    fn new(width: u32, height: u32, max_dimension: u32, max_storage: u32) -> Result<Self> {
        // Each coordinate in a MirrorRay has 14 bits. Bounds here also
        // keep every product below u32::MAX in shader address arithmetic.
        let limit = max_dimension.min(1 << 14);
        anyhow::ensure!((1..=limit).contains(&width) && (1..=limit).contains(&height),
            "render size {width}x{height} exceeds the supported range of 1..={limit} per axis");
        let tiles = width.div_ceil(32) * height.div_ceil(32);
        let entries = tiles * 1024 + HOLE_CAP;
        let bytes = u64::from(entries) * 16 * 2;
        anyhow::ensure!(bytes <= u64::from(max_storage),
            "ray list for {width}x{height} needs {bytes} bytes, storage buffer limit is {max_storage}");
        let storage = recovery::Storage::new(width, height);
        anyhow::ensure!(storage.width <= max_dimension && storage.height <= max_dimension,
            "geometry buffer for {width}x{height} exceeds image dimension limit {max_dimension}");
        // The shader selects split dispatches using this stride. Keep the
        // boundary exact. Only the three u32 tile tables have spare space.
        // The much larger ray queue and the offset of holes stay exact.
        const SINGLE: u32 = (65535 - HOLE_CAP / 64) / 16;
        let split = entries / 64 > 65535;
        let tile_stride = if split { tiles.next_power_of_two() } else { SINGLE };
        Ok(Self {tiles, tile_stride, bytes, split, storage})
    }
}

#[test]
fn ray_layout_covers_full_rate_4k_and_odd_ultrawide_frames() {
    let layout = |w,h| RayLayout::new(w, h, 16384, u32::MAX).unwrap();
    assert!(!layout(2560,1440).split);
    let regular = layout(2560,1440).tile_stride;
    assert_eq!(layout(513,289).tile_stride, regular);
    assert_eq!(layout(1920,1080).tile_stride, regular);
    assert_eq!(layout(3840,2160).tile_stride, layout(3839,2159).tile_stride);
    assert_eq!(layout(3840,2160).tile_stride, 8192);
    assert_eq!(layout(3841,2161).tile_stride, 16384);
    assert!(!layout(3232,1216).split);
    assert!(layout(3840,1024).split);
    assert_eq!(regular, 3839);
    let wide = layout(4225,1025);
    assert_eq!(wide.tiles, 133 * 33);
    assert!(wide.split);
    assert_eq!(layout(3840,2160).tiles, 120 * 68);
    assert_eq!(layout(7680,4320).tiles, 240 * 135);
    for (width,height) in [(1,1),(2560,1440),(3840,2160),(5120,1440),(7680,4320),(16384,4096)] {
        let rays = layout(width,height);
        assert!(rays.tiles <= rays.tile_stride);
        assert_eq!(rays.split, rays.tile_stride * 16 + HOLE_CAP / 64 > 65535);
        assert_eq!(rays.bytes, (u64::from(rays.tiles)*1024 + u64::from(HOLE_CAP))*32);
        assert!(RayLayout::new(width,height,16384, rays.bytes as u32 - 1).is_err());
        assert!(RayLayout::new(width,height,16384, rays.bytes as u32).is_ok());
        let groups = (width * height + HOLE_CAP).div_ceil(64);
        assert!(groups.div_ceil(if rays.split { 64 } else { 1 }) <= 65535);
        assert!(rays.split || rays.tiles*16 + HOLES_WITH/64 <= 65535);
    }
    assert!(RayLayout::new(0,10,16384,u32::MAX).is_err());
    assert!(RayLayout::new(4097,1,4096,u32::MAX).is_err());
    assert!(RayLayout::new(1,16385,32768,u32::MAX).is_err());
}
/// The same with one pixel of every 2x2 traced per frame (a 32-frame
/// cycle; NEAR_HOLD is 40 there).
const REST_WARMUP_QUARTER: u32 = 34;
/// Frames the temporal start stays off after the camera leaves the water.
const DRY_WARMUP: u32 = 20;
/// ... and with one pixel of every other 2x2 (a 64-frame cycle).
const REST_WARMUP_EIGHTH: u32 = 66;
/// ... and with one pixel of one 2x2 in four (a 128-frame cycle).
const REST_WARMUP_SIXTEENTH: u32 = 130;

pub const COLOR_SUBRANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

/// The world as the shaders need to know it: the trees as they were
/// built. Each is a window on the world, and the streamer moves it
/// (stream.rs, `Streamer::follow`); where each stands from then on the
/// renderer takes with the bytes (`TraceRenderer::take_window`), and
/// what is said here of a place in a tree is of the tree where it was
/// built, at `corners`.
#[derive(Clone, Copy, Debug)]
pub struct WorldInfo {
    /// Near tree root size in voxels.
    pub root_size_vox: f32,
    /// Far tree: root index (bit-cast), unused, far/near voxel scale,
    /// enabled.
    pub far: [f32; 4],
    /// The far root's size, far units.
    pub far_size: f32,
    /// Where the world's origin is in the far tree's own content, far
    /// units: the detailed tree's corner stands at this and its own
    /// corner, less the far tree's corner. (The far tree's content is
    /// the same generator with an offset of its own, which put a
    /// detailed tree built at the origin in the far one's middle.)
    pub far_origin: [f64; 3],
    /// Height of the highest near-tree content, voxels: in the tree, as
    /// built.
    pub near_top_vox: f32,
    /// Height of the highest far-tree content, far units.
    pub far_top: f32,
    /// How much of each of those two is room left over the content
    /// itself (coarser cells stand taller than the fine ones they
    /// summarise): what the streamer builds later is given the same.
    pub top_room: [f32; 2],
    /// Where each tree was built: its corner, in its own units (`[0]`
    /// the detailed tree, `[1]` the far one). A whole number of shift
    /// cells.
    pub corners: [[i64; 3]; 2],
}

impl Default for WorldInfo {
    fn default() -> Self {
        Self { root_size_vox: 0.0, far: [0.0; 4], far_size: 0.0, far_origin: [0.0; 3], near_top_vox: 0.0, far_top: 0.0, top_room: [0.0; 2], corners: [[0; 3]; 2] }
    }
}

// The down and side irradiance used directly by the material changes
// immediately. Only the second, diffusely reflected term is learned.
// Do not throw away converged direct shadows, or request a new indirect
// cycle for every floating point step of a continuous surface survey.
// Between cycles the normal cache verification rays still accumulate.
#[derive(Default)]
struct BounceDrift {
    sampled: Option<glam::Vec3>,
    changed: Option<u64>,
}

impl BounceDrift {
    fn record(&mut self, frame: u64, before: Environment, next: Environment, sun: bool) {
        let albedo = |e: Environment| e.ground_albedo.clamp(glam::Vec3::ZERO, glam::Vec3::ONE);
        let base = self.sampled.get_or_insert_with(|| albedo(before));
        let next_tint = albedo(next);
        if sun {
            // All finished surfaces will sample the new sky anyway.
            *base = next_tint;
            self.changed = None;
        } else if (*base - next_tint).abs().max_element() >= 1. / 128.
            || before.haze != next.haze
            || before.haze_height != next.haze_height
            || before.ambient_gain != next.ambient_gain
            || before.sky_tint != next.sky_tint
            || before.cirrus != next.cirrus
        {
            *base = next_tint;
            self.changed = Some(frame);
        }
    }

    fn age(&self, frame: u64) -> u32 {
        self.changed
            .map_or(0, |at| (1 + (frame - at) / 8).min(97) as u32)
    }
}

#[test]
fn indirect_tint_accumulates_below_a_step_and_shares_the_next_sun_visit() {
    let mut drift = BounceDrift::default();
    let mut current = Environment::default();
    for frame in 0..96 {
        let next = Environment {
            ground_albedo: current.ground_albedo + glam::Vec3::splat(1. / 8192.),
            ..current
        };
        drift.record(frame, current, next, false);
        current = next;
        if frame < 63 {
            assert_eq!(drift.age(frame), 0);
        }
    }
    assert_eq!(drift.age(95), 5);
    assert_eq!(drift.age(5000), 97);
    let next = Environment {
        ground_albedo: glam::Vec3::ZERO,
        ..current
    };
    drift.record(5001, current, next, false);
    assert_eq!(drift.age(5001), 1);
    drift.record(5002, next, current, true);
    assert_eq!(drift.age(5002), 0);
}

// Keep the vertical lens with the basis. This spare component is part of
// the rest test and travels with Last, including across a window shift.
// An aspect change discards history in set_viewport_aspect.
fn view_basis(camera: &Camera) -> [[f32; 4]; 3] {
    let b = camera.basis();
    [
        b.x_axis.extend(0.).to_array(),
        b.y_axis.extend((camera.fov_y * 0.5).tan()).to_array(),
        b.z_axis.extend(0.).to_array(),
    ]
}

// A small turn of the sun leaves both the old and new directions
// inside the same shadow penumbra. A change to the sky, exposure or
// local lights must still respond quickly, including at a sparse rate.
fn daylight_drift(prev: Environment, next: Environment) -> bool {
    prev.sun_dir.distance_squared(next.sun_dir) < (next.sun_radius * 0.21).powi(2)
        && prev.ground_albedo.distance_squared(next.ground_albedo) < 0.0016
        && Environment { sun_dir: next.sun_dir, ground_albedo: next.ground_albedo, ..prev } == next
}

#[test]
fn a_clock_tick_is_different_from_relighting_a_room() {
    let a = Environment::default();
    let b = Environment {
        sun_dir: (a.sun_dir + glam::Vec3::X * (0.1 * a.sun_radius)).normalize(),
        ..a
    };
    assert!(daylight_drift(a, b));
    assert!(!daylight_drift(a, Environment { sun_dir: -b.sun_dir, ..b }));
    assert!(!daylight_drift(a, Environment { exposure: b.exposure * 1.2, ..b }));
    assert!(!daylight_drift(a, Environment { ambient_gain: glam::Vec3::splat(2.), ..b }));
}

/// Do the two frames use the same position, orientation and lens?
/// Ignore the eye's height above the datum in pos.w. Shifting the
/// window may round it even when the camera hasn't moved in the window.
fn same_view(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> bool {
    a[0][..3] == b[0][..3] && a[1..] == b[1..]
}

#[test]
fn a_zoom_changes_history_even_with_a_stationary_eye() {
    let original = Camera { pos: DVec3::ZERO, yaw: 0.72, pitch: -0.16, fov_y: 1.2 };
    let zoomed = Camera { fov_y: 0.43, ..original };
    let pose = |c: &Camera| {
        let [right, up, forward] = view_basis(c);
        [[0.; 4], right, up, forward]
    };
    let before = pose(&original);
    let now = pose(&zoomed);
    assert!(!same_view(&before, &now));
    let pixel = [1552., 164.];
    let ray = zoomed.viewport_ray([1920, 1080], pixel).unwrap();
    // The projected point in the wide shot is closer to the centre.
    let project = |basis: [[f32; 4]; 4]| {
        let dot = |i: usize| ray.dot(glam::Vec3::from_slice(&basis[i]).as_dvec3());
        let f = 540. / (dot(3) * f64::from(basis[2][3]));
        [960. + f * dot(1), 540. - f * dot(2)]
    };
    let at = project(before);
    assert!(at[0] < pixel[0] - 300. && at[1] > pixel[1] + 200.);
    assert!(ray.distance(original.viewport_ray([1920, 1080], at).unwrap()) < 1e-6);
    assert!((project(now)[0] - pixel[0]).abs() < 0.001);
}

/// The frame before: where its camera was told to be, the eye it was
/// drawn from (`corner::window_eye`: both metres of the world), and
/// which way it looked.
#[derive(Clone, Copy)]
struct Last {
    told: DVec3,
    eye: DVec3,
    basis: [[f32; 4]; 3],
}

/// GPU milliseconds per pass for one frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct PassTimes {
    pub pyramid: f64,
    pub beam: f64,
    pub schedule: f64,
    pub trace: f64,
    pub light: f64,
    pub shade: f64,
    pub resolve: f64,
    /// What is drawn over the frame once it is resolved (bodies, gases,
    /// particles).
    pub effects: f64,
    /// Portion of effects spent compositing the application HUD.
    pub hud: f64,
    /// The parts of `effects` that come first, for whoever drew them to
    /// have said where each ends (`timed_effects`): as `gas::OverFrame`
    /// draws, the gases' picture, the bodies, the gases laid over the
    /// frame - and the remaining time after subtracting `hud` is particles.
    pub effects_parts: [f64; 3],
    /// The parts of `trace`, for diagnosis: the list of holes; what runs
    /// beside the rays; the walk of the pattern's rays; the holes' rays
    /// and the walks of tiles that sway; the rays water mirrors (and the
    /// copy of what was seen too coarse). (`sheet` lies between the last
    /// two.)
    pub trace_parts: [f64; 5],
    /// Liquid lying in sheets laid into what the rays found (sheet.comp):
    /// a part of `trace` too, and nothing with no sheet in the world. (It
    /// was counted with the holes' rays, and could be had only as the
    /// difference of two runs.)
    pub sheet: f64,
    /// What the frame does before its first pass (resets, clears): not a
    /// pass, and not in `total`.
    pub setup: f64,
    /// Between the last pass and what is drawn over the frame: in the
    /// viewer, the frame's copy to the image it is shown in. Not in
    /// `total`.
    pub copy: f64,
}

impl PassTimes {
    pub fn total(&self) -> f64 {
        self.pyramid
            + self.beam
            + self.schedule
            + self.trace
            + self.light
            + self.shade
            + self.resolve
            + self.effects
    }
}

pub struct TraceRenderer {
    /// Active top-left rectangle of the output. The backing images
    /// keep their allocated size as a scene or game viewport changes.
    pub width: u32,
    pub height: u32,
    projection_aspect: f32,
    rays: RayLayout,
    /// Workgroups needed for the optional per-frame empty-radius query.
    pub beam_grid: (u32, u32),
    color: [Image; 2],
    t_img: [Image; 2],
    t_near: [Image; 2],
    /// Colours of the pattern's rays, laid out as the G-buffer is.
    ray_color: Image,
    /// Depths of the pattern's rays, laid out the same way.
    ray_t: Image,
    /// Colours of the rays traced out of turn, at their pixels.
    shaded: Image,
    /// Per pixel: the frame it was last traced in, and its mirror code.
    stamp: Image,
    gbuf: Image,
    /// What a pixel of water mirrors, as the ray sent up off its surface
    /// found it (mirror.comp): the G-buffer's like, for the image.
    gbuf_mirror: Image,
    /// How far the ray up off each pixel's water has been walked without
    /// meeting anything, where its walk ran out of turns before it was
    /// done (metres from the surface; 0: it is done). See mirror.glsl.
    mirror_far: Image,
    /// The rays that met a mirroring surface, listed each frame for the
    /// pass that sends a ray up off it for each (mirror.glsl).
    mirror_buf: Buffer,
    sheet_top: Image,
    sheet_map: Image,
    sheets: crate::types::SheetParams,
    beam_buf: Buffer,
    frame_ubo: Buffer,
    materials_buf: Option<Buffer>,
    lc_buf: Buffer,
    local_buffer: Buffer,
    emission_cache: Option<Buffer>,
    local_tree: crate::local_light::LightTree,
    light_bins: crate::local_light::Bins,
    binned: [bool; 2],
    lamp_motion: crate::local_light::Motion,
    blockers: crate::local_light::Blockers,
    local_generation: u32,
    /// Last frame that changed only the direction of the sun by a
    /// fraction of the apparent disc. Converged sky samples stay useful.
    sun_changed: Option<u64>,
    bounce_drift: BounceDrift,
    /// Temporal resolve must also respond to changes under a still camera.
    environment_changed: Option<u64>,
    /// Small movements of the sun can share a long history. Keep the
    /// time of a discontinuous update separate, even if the sky moves
    /// again while that update is still being resolved.
    daylight_drift: Option<u64>,
    palette_changed: Option<u64>,
    // bit 0 emits, bit 1 receives short-range reflected daylight
    indirect_materials: u32,
    transparent_materials: bool,
    local_uploaded: [Option<[i64; 3]>; 2],
    // Each in-flight slot accumulates its own writes until it can be reused.
    local_pending: [crate::local_light::LightWrites; 2],
    req_buf: Buffer,
    pyr_buf: Buffer,
    ray_buf: Buffer,
    holes: [Buffer; 2],
    hole_args: Buffer,
    tile_lists: Buffer,
    t_hold: Image,
    dset_layout: vk::DescriptorSetLayout,
    dpool: vk::DescriptorPool,
    history_sampler: vk::Sampler,
    volume_sampler: vk::Sampler,
    /// The scene's clouds (see `set_effects`): what the shaders are told
    /// of them, and the volume they march through. (Where the middle of
    /// each one's base is, is kept as the place of the world it is, and
    /// said from the detailed tree's corner each frame.)
    clouds: crate::types::CloudParams,
    cloud_bases: [[f64; 3]; 2],
    cloud_bake: cloud::State,
    cloud_work: Buffer,
    cloud_volume: Image,
    /// The cells of the puffs of gas, side by side (gas.rs), the sampler
    /// that reads them smoothly, and this frame's puffs.
    gas_volume: Image,
    gas_smooth: vk::Sampler,
    gases: crate::types::GasParams,
    /// ... and its wind.
    wind: Option<crate::effects::Wind>,
    /// (how many, and each as the shaders take it - but for its middle,
    /// which is kept as the place of the world it is: x and z, metres)
    wind_zones: (usize, [[f32; 4]; 2]),
    zone_middles: [[f64; 2]; 2],
    dsets: [vk::DescriptorSet; 2],
    pipeline_layout: vk::PipelineLayout,
    pipelines: pipelines::Pipelines,
    stats_buf: Buffer,
    /// The cells rays met that are too coarse where they are seen (see
    /// `take_seen`), and each parity's frame's copy of them.
    seen_buf: Buffer,
    seen_read: [Buffer; 2],
    query_pools: [vk::QueryPool; 2],
    hud_timed: [std::sync::atomic::AtomicBool; 2],
    initialized: bool,
    frame_index: u64,
    last_parity: usize,
    /// The frame before this one, as the camera was in it. Kept as
    /// places of the world: a tree's window may have moved since, and
    /// the camera of that frame is then said from where the window is
    /// now, as this frame's is - the two are a camera that has moved or
    /// has not, and never one a shift cell from the other.
    last: Option<Last>,
    /// Where each tree's window stands as it is drawn: its corner, in
    /// its own units (`[0]` the detailed tree, `[1]` the far one). As
    /// the trees were built (`bind_world`), and then as the last shift
    /// among the packets applied says (`take_window`).
    corners: [[i64; 3]; 2],
    /// The tops of the trees' content, as heights of the world in each
    /// tree's units: what `WorldInfo` said, and anything higher the
    /// streamer has built since.
    tops: [i64; 2],
    /// The corners each parity's last frame was drawn with: what the
    /// cells in `seen_read` are cells of.
    seen_corners: [[[i64; 3]; 2]; 2],
    /// The scene's clock at the last frame (seconds): what moves with the
    /// wind is weighed, in the resolve, by how far it moved since.
    prev_time_s: Option<f64>,
    /// How much of the image the last frame traced (see `trace_mode`), and
    /// for how many frames running: the cells of the traced grid mean the
    /// same pixels from one frame to the next only while it stays.
    prev_mode: (u32, u32),
    /// (diagnostic: LV_NO_MIRROR_HINT has every ray up off water walked
    /// from the water)
    mirror_hints: bool,
    rest_frames: u32,
    /// Frames since the camera was last inside transparent matter.
    dry_frames: u32,
    /// Frames recorded with the eye reported under water, and frames
    /// recorded without the temporal start (rays from the eye itself):
    /// for whoever measures to say.
    pub wet_frames: u64,
    pub unstarted_frames: u64,
    /// The world's buffers were edited since the last frame.
    world_dirty: bool,
    /// ... by packets that say how near the camera their nearest change
    /// lies (`Packet::nearest`: the least of them, voxels): whether that
    /// is an edit to the picture is for the frame to say, which knows
    /// how far it looks into the detailed tree (`record`).
    changed_at: Option<f32>,
    /// One union per upload frame. A continuing stream does not keep
    /// the first frame's bounds alive after its own samples are fresh.
    refined: Vec<refine::Change>,
    /// Boxes of the world just changed (voxels of the world, both
    /// corners in), and the frames each is still to be told of to the
    /// shaders (see `note_changed_box`). Said from the detailed tree's
    /// corner each frame: a box is where it is, whatever the window
    /// does in the third of a second it is kept.
    hot: Vec<([i64; 3], [i64; 3], u32)>,
    world: WorldInfo,
    env: Environment,
    /// Refinement samples per frame the lighting cache aims for. Texels
    /// with nothing to show are always traced on top of this.
    ///
    /// (What the lighting pass costs is not their number. At 300 m/s it
    /// takes 0.47 ms where it takes 0.13 on the benchmark flight, and
    /// still 0.46 with no more than 65,536 samples a frame allowed in all,
    /// 0.20 with 16,384: it is as long as its longest ray, and in fast
    /// flight texels far off are new too, whose rays to the sun run
    /// hundreds of turns - up to the 640 `traceOcc` allows - where in
    /// slow flight they have long had their samples. 2026-12-08.)
    pub light_budget: u32,
    /// Samples a face texel accumulates before it is left alone.
    pub light_samples: u32,
}

/// The resolve pass's work groups have even dimensions so every group
/// contains whole 2x2 quads (resolve.comp). In flight the stage
/// takes 0.54 ms with 32x4, 64x2 or 128x1, 0.56-0.58 with 32x8 and 16x8,
/// 0.60 and more with 16x16 or larger - and 0.91 with 8x4. (The shapes of
/// the hold and shade passes make no difference that can be measured.)
const RESOLVE_GROUP: (u32, u32) = (32, 4);

/// Diagnostic: the camera's coming to rest as it used to be handled.
fn rest_at_once() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LV_REST_AT_ONCE").is_some())
}

/// A number for shader experiments (`pc.atmo.w`), from `LV_KNOB`: lets
/// variants of a pass be compared without rebuilding. 0 when unset.
fn experiment_knob() -> f32 {
    static KNOB: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *KNOB.get_or_init(|| {
        std::env::var("LV_KNOB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0)
    })
}

impl TraceRenderer {
    /// A renderer that can bind worlds of any supported material layout.
    pub fn new(gpu: &mut Gpu, width: u32, height: u32) -> Result<Self> {
        Self::with_material_pairs(gpu, width, height, true)
    }

    /// Specialize terrain pipelines for this world's upload and streaming layout.
    /// A raw-only renderer must be recreated before binding a compact world.
    pub fn for_world(gpu: &mut Gpu, width: u32, height: u32, world: &crate::gpu_world::GpuWorld) -> Result<Self> {
        Self::with_material_pairs(gpu, width, height, world.material_pairs)
    }

    pub(crate) fn with_material_pairs(gpu: &mut Gpu, width: u32, height: u32, material_pairs: bool) -> Result<Self> {
        let rays = RayLayout::new(width, height, gpu.props.limits.max_image_dimension2_d,
            gpu.props.limits.max_storage_buffer_range)?;
        log::debug!("terrain pipelines: two-material leaves {material_pairs}");
        unsafe {
            // (sampled: the resolve pass reads its history through a filter)
            let color_usage = vk::ImageUsageFlags::STORAGE
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST;
            let hdr = vk::Format::R16G16B16A16_SFLOAT;
            let color = [
                gpu.create_storage_image("color-a", width, height, hdr, color_usage)?,
                gpu.create_storage_image("color-b", width, height, hdr, color_usage)?,
            ];
            let t_usage = vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_DST;
            let resolved_depth = t_usage | vk::ImageUsageFlags::TRANSFER_SRC;
            let t_img = [
                gpu.create_storage_image("t-a", width, height, vk::Format::R32_SFLOAT, resolved_depth)?,
                gpu.create_storage_image("t-b", width, height, vk::Format::R32_SFLOAT, resolved_depth)?,
            ];
            let t_near = [
                gpu.create_storage_image("near-a", width, height, vk::Format::R32_SFLOAT, t_usage)?,
                gpu.create_storage_image("near-b", width, height, vk::Format::R32_SFLOAT, t_usage)?,
            ];
            let shaded = gpu.create_storage_image("shaded", width, height, hdr, t_usage)?;
            let ray_color = gpu.create_storage_image("ray-colour", width, height, hdr, t_usage)?;
            let ray_t =
                gpu.create_storage_image("ray-depth", width, height, vk::Format::R32_SFLOAT, t_usage)?;
            let stamp =
                gpu.create_storage_image("stamp", width, height, vk::Format::R16_SFLOAT, t_usage)?;
            // held near depths carried into this frame (depth bits | age)
            let t_hold =
                gpu.create_storage_image("near-hold", width, height, vk::Format::R32_UINT, t_usage)?;
            let gbuf = gpu.create_storage_image(
                "gbuffer",
                rays.storage.width,
                rays.storage.height,
                vk::Format::R32G32B32A32_UINT,
                t_usage,
            )?;
            let gbuf_mirror = gpu.create_storage_image(
                "gbuffer-mirror",
                width,
                height,
                vk::Format::R32G32_UINT,
                t_usage,
            )?;
            let mirror_far =
                gpu.create_storage_image("mirror-search", width, height, vk::Format::R32_SFLOAT, t_usage)?;
            // (liquid lying in sheets: its surface and its depth over each
            // cell of the tiles shown - sheet.rs)
            let sheet_top = gpu.create_storage_image(
                "sheet-top",
                crate::sheet::SHEET_TILE * crate::sheet::SHEET_ACROSS,
                crate::sheet::SHEET_TILE * crate::sheet::SHEET_DOWN,
                vk::Format::R16G16B16A16_UINT,
                t_usage,
            )?;
            // (... and which tile lies where about the eye)
            let sheet_map = gpu.create_storage_image(
                "sheet-map",
                crate::sheet::SHEET_MAP,
                crate::sheet::SHEET_MAP,
                vk::Format::R32G32B32A32_SFLOAT,
                t_usage,
            )?;
            let beam_grid = (1, 1);
            let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
            let beam_buf = gpu.create_buffer(
                "beam-empty-radius",
                4,
                storage,
                MemoryLocation::GpuOnly,
            )?;
            // Both in-flight frames have their own host-visible copy.
            let local_buffer = gpu.create_buffer("local lights", 2 * UBO_SLOT, storage, MemoryLocation::CpuToGpu)?;
            let frame_ubo = gpu.create_buffer(
                "frame-uniforms",
                UBO_SLOT * 2,
                vk::BufferUsageFlags::UNIFORM_BUFFER,
                MemoryLocation::CpuToGpu,
            )?;
            // (64 bytes to a bucket of four slots: lightcache.glsl)
            let lc_buf = gpu.create_buffer(
                "light-cache",
                LC_SLOTS / 4 * 64,
                storage | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly,
            )?;
            let req_buf = gpu.create_buffer(
                "light-requests",
                REQ_HEADER + REQ_BITS + REQ_CAPACITY as u64 * REQ_STRIDE,
                storage | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly,
            )?;
            // (12 bytes for every ray a frame can trace - a pixel each, and
            // the holes - after a head of 32: the dispatches of the pass
            // over the two lists they are kept in)
            let mirror_buf = gpu.create_buffer(
                "mirror-rays",
                32 + (width as u64 * height as u64 + HOLE_CAP as u64) * 12,
                storage | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::INDIRECT_BUFFER,
                MemoryLocation::GpuOnly,
            )?;

            let pyr_texels: u64 = (1..=PYR_LEVELS)
                .map(|l| {
                    let b = 1u32 << l;
                    (width.div_ceil(b) as u64) * (height.div_ceil(b) as u64)
                })
                .sum();
            let pyr_buf = gpu.create_buffer(
                "depth-pyramid",
                pyr_texels * 2 * 4,
                storage,
                MemoryLocation::GpuOnly,
            )?;

            // one 16-byte entry per traced pixel, in 1024-ray tiles, then
            // the rays of pixels traced out of turn (holes)
            let ray_buf = gpu.create_buffer(
                "ray-list",
                // (twice over: the second copy is the sway pass's)
                rays.bytes,
                storage,
                MemoryLocation::GpuOnly,
            )?;
            // hole queues (one filled by this frame's resolve, the other
            // read by this frame's scheduler) and the dispatch sizes the
            // scheduler works out for the passes that follow
            let hole_usage = storage | vk::BufferUsageFlags::TRANSFER_DST;
            let holes = [
                gpu.create_buffer("holes-0", 16 + HOLE_CAP as u64 * 4, hole_usage, MemoryLocation::GpuOnly)?,
                gpu.create_buffer("holes-1", 16 + HOLE_CAP as u64 * 4, hole_usage, MemoryLocation::GpuOnly)?,
            ];
            let hole_args = gpu.create_buffer(
                "hole-dispatch",
                64,
                hole_usage | vk::BufferUsageFlags::INDIRECT_BUFFER,
                MemoryLocation::GpuOnly,
            )?;

            // what the trace pass's rays did (debug mode 2), read here
            let stats_buf = gpu.create_buffer(
                "trace-stats",
                512,
                storage,
                MemoryLocation::CpuToGpu,
            )?;

            // The cells rays met that are too coarse where they are seen
            // (trace.comp), and each frame's copy of them, read here.
            // (Written by the rays straight into memory the CPU can
            // read, the table cost every pass its speed: a frame of
            // 16 ms for one of 2.7.)
            let seen_buf = gpu.create_buffer(
                "seen-cells",
                (SEEN_SLOTS * 8) as u64,
                storage | vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly,
            )?;
            let seen_read = [0, 1].map(|_| {
                gpu.create_buffer(
                    "seen-cells-read",
                    (SEEN_SLOTS * 8) as u64,
                    vk::BufferUsageFlags::TRANSFER_DST,
                    MemoryLocation::GpuToCpu,
                )
            });
            let [seen_read0, seen_read1] = seen_read;
            let seen_read = [seen_read0?, seen_read1?];

            // (the particle shaders read the frame's parameters and depths
            // through the same set)
            let stages = vk::ShaderStageFlags::COMPUTE
                | vk::ShaderStageFlags::VERTEX
                | vk::ShaderStageFlags::FRAGMENT;
            let img_bindings = [0u32, 5, 6, 7, 8, 11, 14, 17, 18, 22, 24, 27, 34, 36, 37, 38];
            let buf_bindings = [1u32, 2, 3, 4, 9, 10, 13, 15, 16, 19, 20, 21, 23, 32, 33, 35, 39, 40, 41];
            // Counts and one entry per tile for the current pass, previous
            // pass and most recent encounter with swaying content.
            let tile_lists = gpu.create_buffer(
                "trace-tiles",
                16 + 3 * u64::from(rays.tile_stride) * 4,
                storage | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly,
            )?;
            let mut bindings: Vec<vk::DescriptorSetLayoutBinding> = Vec::new();
            for &b in &img_bindings {
                bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .descriptor_count(1)
                        .stage_flags(stages),
                );
            }
            for &b in &buf_bindings {
                bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(stages),
                );
            }
            // last frame's colour again, through a sampler (resolve.comp),
            // and the scene's clouds, a volume (weather.glsl)
            // ... and the puffs of gas, another (cell by cell, and smoothly)
            for b in [28u32, 31, 29, 30] {
                bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .descriptor_count(1)
                        .stage_flags(stages),
                );
            }
            let volume_sampler = gpu.device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::NEAREST)
                    .min_filter(vk::Filter::NEAREST)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )?;
            let (cloud_volume, cloud_work) = cloud::resources(gpu)?;
            // (the puffs of gas: their cells, none in any yet)
            let gas_dims = [
                crate::gas::GAS_GRID[0] * crate::gas::GAS_SLOTS as u32,
                crate::gas::GAS_GRID[1],
                crate::gas::GAS_GRID[2],
            ];
            let gas_volume = gpu.create_volume_rgba8(
                "gas",
                gas_dims,
                &vec![0u8; (gas_dims[0] * gas_dims[1] * gas_dims[2] * 4) as usize],
            )?;
            let gas_smooth = gpu.device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )?;
            // Addressed in pixels, a tap beyond the edge is the edge pixel.
            let history_sampler = gpu.device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .unnormalized_coordinates(true),
                None,
            )?;
            bindings.push(
                vk::DescriptorSetLayoutBinding::default()
                    .binding(12)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(stages),
            );
            let dset_layout = gpu.device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let pool_sizes = [
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_IMAGE,
                    descriptor_count: 2 * img_bindings.len() as u32,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_BUFFER,
                    descriptor_count: 2 * buf_bindings.len() as u32,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::UNIFORM_BUFFER,
                    descriptor_count: 2,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                    descriptor_count: 8,
                },
            ];
            let dpool = gpu.device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(2)
                    .pool_sizes(&pool_sizes),
                None,
            )?;
            let layouts = [dset_layout, dset_layout];
            let sets = gpu.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(dpool)
                    .set_layouts(&layouts),
            )?;
            let dsets = [sets[0], sets[1]];

            // per parity: 0/5 = this frame's colour/depth, 6/7 = the other
            for (s, set) in dsets.iter().enumerate() {
                let img = |view: vk::ImageView| {
                    [vk::DescriptorImageInfo::default()
                        .image_view(view)
                        .image_layout(vk::ImageLayout::GENERAL)]
                };
                let images = [
                    (0u32, img(color[s].view)),
                    (5, img(t_img[s].view)),
                    (6, img(color[1 - s].view)),
                    (7, img(t_img[1 - s].view)),
                    (8, img(gbuf.view)),
                    (34, img(gbuf_mirror.view)),
                    (36, img(mirror_far.view)),
                    (37, img(sheet_top.view)),
                    (38, img(sheet_map.view)),
                    (11, img(ray_color.view)),
                    (27, img(ray_t.view)),
                    (14, img(shaded.view)),
                    (24, img(stamp.view)),
                    (17, img(t_near[s].view)),
                    (18, img(t_near[1 - s].view)),
                    (22, img(t_hold.view)),
                ];
                let buf = |b: &Buffer| {
                    [vk::DescriptorBufferInfo::default()
                        .buffer(b.raw)
                        .range(vk::WHOLE_SIZE)]
                };
                let buffers = [
                    (3u32, buf(&beam_buf)),
                    (10, buf(&lc_buf)),
                    (40, buf(&lc_buf)), // valid unused descriptor until both emission and lamps exist
                    (41, buf(&cloud_work)),
                    (39, [vk::DescriptorBufferInfo::default().buffer(local_buffer.raw).offset(s as u64 * UBO_SLOT).range(UBO_SLOT)]),
                    (13, buf(&req_buf)),
                    (15, buf(&pyr_buf)),
                    (16, buf(&ray_buf)),
                    (19, buf(&holes[1 - s])),
                    (20, buf(&holes[s])),
                    (21, buf(&hole_args)),
                    (32, buf(&tile_lists)),
                    (23, buf(&stats_buf)),
                    (33, buf(&seen_buf)),
                    (35, buf(&mirror_buf)),
                ];
                let ubo = [vk::DescriptorBufferInfo::default()
                    .buffer(frame_ubo.raw)
                    .offset(s as u64 * UBO_SLOT)
                    .range(std::mem::size_of::<FrameParams>() as u64)];
                let mut writes: Vec<vk::WriteDescriptorSet> = Vec::new();
                for (b, info) in &images {
                    writes.push(
                        vk::WriteDescriptorSet::default()
                            .dst_set(*set)
                            .dst_binding(*b)
                            .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                            .image_info(info),
                    );
                }
                for (b, info) in &buffers {
                    writes.push(
                        vk::WriteDescriptorSet::default()
                            .dst_set(*set)
                            .dst_binding(*b)
                            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                            .buffer_info(info),
                    );
                }
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(*set)
                        .dst_binding(12)
                        .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                        .buffer_info(&ubo),
                );
                let history = [vk::DescriptorImageInfo::default()
                    .sampler(history_sampler)
                    .image_view(color[1 - s].view)
                    .image_layout(vk::ImageLayout::GENERAL)];
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(*set)
                        .dst_binding(28)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .image_info(&history),
                );
                let clouds = [vk::DescriptorImageInfo::default()
                    .sampler(volume_sampler)
                    .image_view(cloud_volume.view)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(*set)
                        .dst_binding(31)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .image_info(&clouds),
                );
                let gas = [volume_sampler, gas_smooth].map(|s| {
                    [vk::DescriptorImageInfo::default()
                        .sampler(s)
                        .image_view(gas_volume.view)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
                });
                for (b, info) in [29u32, 30].into_iter().zip(&gas) {
                    writes.push(
                        vk::WriteDescriptorSet::default()
                            .dst_set(*set)
                            .dst_binding(b)
                            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                            .image_info(info),
                    );
                }
                gpu.device.update_descriptor_sets(&writes, &[]);
            }

            // per-dispatch parameters for multi-step passes (depth pyramid)
            let push_range = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .size(8)];
            let pipeline_layout = gpu.device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts[..1])
                    .push_constant_ranges(&push_range),
                None,
            )?;

            let pipelines = pipelines::Pipelines::new(gpu, pipeline_layout, material_pairs, rays.tile_stride)?;

            let mut query_pools = [vk::QueryPool::null(); 2];
            for qp in &mut query_pools {
                *qp = gpu.device.create_query_pool(
                    &vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(TIMESTAMPS + 1),
                    None,
                )?;
            }

            Ok(Self {
                width,
                height,
                rays,
                beam_grid,
                color,
                t_img,
                t_near,
                ray_color,
                ray_t,
                shaded,
                stamp,
                gbuf,
                gbuf_mirror,
                mirror_far,
                mirror_buf,
                sheet_top,
                sheet_map,
                sheets: Default::default(),
                beam_buf,
                frame_ubo,
                materials_buf: None,
                lc_buf,
                local_buffer,
                emission_cache: None,
                local_tree: Default::default(),
                light_bins: Default::default(),
                binned: [false; 2],
                local_generation: 0,
                lamp_motion: Default::default(),
                blockers: Default::default(),
                sun_changed: None,
                bounce_drift: BounceDrift::default(),
                environment_changed: None,
                daylight_drift: None,
                palette_changed: None,
                indirect_materials: 0,
                transparent_materials: false,
                local_uploaded: [None; 2],
                local_pending: Default::default(),
                req_buf,
                pyr_buf,
                ray_buf,
                holes,
                hole_args,
                tile_lists,
                t_hold,
                dset_layout,
                dpool,
                history_sampler,
                volume_sampler,
                cloud_volume,
                clouds: Default::default(),
                cloud_bases: [[0.0; 3]; 2],
                cloud_bake: Default::default(),
                cloud_work,
                gas_volume,
                gas_smooth,
                gases: Default::default(),
                wind: None,
                wind_zones: (0, [[0.0; 4]; 2]),
                zone_middles: [[0.0; 2]; 2],
                dsets,
                pipeline_layout,
                pipelines,
                stats_buf,
                seen_buf,
                seen_read,
                query_pools,
                hud_timed: Default::default(),
                initialized: false,
                frame_index: 0,
                projection_aspect: width as f32 / height as f32,
                last_parity: 0,
                last: None,
                corners: [[0; 3]; 2],
                tops: [0; 2],
                seen_corners: [[[0; 3]; 2]; 2],
                prev_time_s: None,
                prev_mode: (u32::MAX, 0),
                mirror_hints: std::env::var_os("LV_NO_MIRROR_HINT").is_none(),
                rest_frames: 0,
                dry_frames: DRY_WARMUP,
                wet_frames: 0,
                unstarted_frames: 0,
                world_dirty: false,
                changed_at: None,
                refined: Vec::new(),
                hot: Vec::new(),
                world: WorldInfo::default(),
                env: Environment::default(),
                light_budget: 1 << 17,
                light_samples: 24,
            })
        }
    }

    /// Bind world buffers: nodes (1), material bytes (2), normals (4).
    pub fn bind_world(
        &mut self,
        gpu: &Gpu,
        nodes: &Buffer,
        bricks: &Buffer,
        normals: &Buffer,
        info: WorldInfo,
    ) {
        // A complete rebind can replace surfaces anywhere, even at the
        // same camera and tree corners. No old ray start or lighting
        // lookup is guaranteed to describe the new geometry.
        if self.initialized {
            self.discard_camera_history();
            self.local_generation = self.local_generation.wrapping_add(1).max(1);
        }
        self.world = info;
        self.corners = info.corners;
        self.tops = [info.near_top_vox as i64 + info.corners[0][1], info.far_top as i64 + info.corners[1][1]];
        self.seen_corners = [info.corners; 2];
        unsafe {
            for set in self.dsets {
                let infos: Vec<[vk::DescriptorBufferInfo; 1]> = [nodes, bricks, normals]
                    .iter()
                    .map(|b| {
                        [vk::DescriptorBufferInfo::default()
                            .buffer(b.raw)
                            .range(vk::WHOLE_SIZE)]
                    })
                    .collect();
                let writes: Vec<vk::WriteDescriptorSet> = [1u32, 2, 4]
                    .iter()
                    .zip(infos.iter())
                    .map(|(&binding, info)| {
                        vk::WriteDescriptorSet::default()
                            .dst_set(set)
                            .dst_binding(binding)
                            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                            .buffer_info(info)
                    })
                    .collect();
                gpu.device.update_descriptor_sets(&writes, &[]);
            }
        }
    }

    /// Upload the material table (binding 9). Call before the first frame
    /// and again whenever content re-registers materials.
    pub fn set_materials(&mut self, gpu: &mut Gpu, reg: &MaterialRegistry) -> Result<()> {
        let indirect = u32::from(reg.has_emission()) | u32::from(reg.has_finishes()) << 1;
        if indirect != 0 && self.has_point_lights() {
            self.ensure_emission_cache(gpu)?;
        }
        let bytes = reg.gpu_bytes();
        let buf = gpu.create_buffer(
            "materials-table",
            bytes.len() as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuOnly,
        )?;
        gpu.upload_to_buffer(&buf, 0, bytes)?;
        unsafe {
            for set in self.dsets {
                let info = [vk::DescriptorBufferInfo::default()
                    .buffer(buf.raw)
                    .range(vk::WHOLE_SIZE)];
                gpu.device.update_descriptor_sets(
                    &[vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(9)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&info)],
                    &[],
                );
            }
        }
        if self.initialized {
            self.palette_changed = Some(self.frame_index);
            self.environment_changed = Some(self.frame_index);
        }
        if self.indirect_materials != 0 || indirect != 0 {
            self.note_world_changed();
            self.local_generation = self.local_generation.wrapping_add(1).max(1);
        }
        self.indirect_materials = indirect;
        self.transparent_materials = (1..=u8::MAX).any(|i| reg.is_transparent(i));
        if let Some(old) = self.materials_buf.replace(buf) {
            gpu.destroy_buffer(old);
        }
        Ok(())
    }

    // Moving geometry masks individual lamps. When materials emit or reflect light,
    // keep its sampled bounce separately so a caster leaves that term alone.
    fn ensure_emission_cache(&mut self, gpu: &mut Gpu) -> Result<()> {
        if self.emission_cache.is_some() {
            return Ok(());
        }
        unsafe { gpu.device.device_wait_idle()?; }
        let buffer = gpu.create_buffer(
            "terrain emissive irradiance",
            EMISSION_CACHE_BYTES,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::GpuOnly,
        )?;
        let info = [vk::DescriptorBufferInfo::default()
            .buffer(buffer.raw)
            .range(vk::WHOLE_SIZE)];
        for &set in &self.dsets {
            let write = vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(40)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&info);
            unsafe { gpu.device.update_descriptor_sets(&[write], &[]); }
        }
        self.emission_cache = Some(buffer);
        Ok(())
    }

    /// Replace the resolved scene lights. A moving light writes to the next
    /// available frame slot. Creating or growing a descriptor allocation
    /// waits for old submissions before replacing the binding.
    pub fn set_local_lights(&mut self, gpu: &mut Gpu, lights: &[crate::local_light::PointLight]) -> Result<()> {
        let update = self.local_tree.prepare(lights)?;
        let node_count = update.node_count();
        if node_count == 0 && self.local_tree.len() == 0 {
            self.local_tree.apply(update);
            return Ok(());
        }
        let rows = node_count + crate::local_light::Bins::extra(node_count);
        let bytes = rows as u64 * size_of::<crate::local_light::GpuLightNode>() as u64;
        let max_range = u64::from(gpu.props.limits.max_storage_buffer_range);
        anyhow::ensure!(bytes <= max_range, "local lights exceed the device's storage buffer range");
        if self.indirect_materials != 0 && node_count > 0 {
            self.ensure_emission_cache(gpu)?;
        }
        if bytes > self.local_buffer.size / 2 {
            let align = gpu.props.limits.min_storage_buffer_offset_alignment.max(1);
            let slot = bytes.next_power_of_two().min(max_range).div_ceil(align) * align;
            unsafe { gpu.device.device_wait_idle()?; }
            let buffer = gpu.create_buffer("local lights", slot * 2, vk::BufferUsageFlags::STORAGE_BUFFER, MemoryLocation::CpuToGpu)?;
            for (i, set) in self.dsets.iter().enumerate() {
                let info = [vk::DescriptorBufferInfo::default().buffer(buffer.raw).offset(i as u64 * slot).range(slot.min(max_range))];
                unsafe {
                    gpu.device.update_descriptor_sets(&[vk::WriteDescriptorSet::default().dst_set(*set).dst_binding(39)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&info)], &[]);
                }
            }
            gpu.destroy_buffer(std::mem::replace(&mut self.local_buffer, buffer));
            self.local_uploaded = [None; 2];
        }
        // The first or last lamp changes the cache layout. Otherwise
        // the same surface keys, sky and emissive samples stay useful.
        let changed = if self.local_tree.len() == 0 || node_count == 0 {
            self.local_generation = self.local_generation.wrapping_add(1).max(1);
            self.lamp_motion = Default::default();
            true
        } else {
            self.lamp_motion.record(self.frame_index, &self.local_tree, &update)
        };
        let writes = self.local_tree.apply(update);
        for slot in &mut self.local_pending { slot.merge(&writes); }
        if !changed { return Ok(()); }
        if self.initialized { self.environment_changed = Some(self.frame_index); }
        self.note_world_changed();
        Ok(())
    }

    pub(crate) fn has_point_lights(&self) -> bool {
        self.local_tree.len() != 0
    }

    pub fn set_environment(&mut self, env: Environment) {
        if self.env != env && self.initialized {
            if daylight_drift(self.env, env) {
                self.daylight_drift = Some(self.frame_index);
            } else {
                self.environment_changed = Some(self.frame_index);
            }
            let sun_moves = self.env.sun_dir != env.sun_dir;
            if self.env.sun_radius != env.sun_radius
                || (self.indirect_materials & 2 != 0
                    && (self.env.backdrop != env.backdrop || self.env.sun_intensity != env.sun_intensity))
                || self.env.sun_dir.distance_squared(env.sun_dir) > (0.5 * env.sun_radius).powi(2)
            {
                self.local_generation = self.local_generation.wrapping_add(1).max(1);
                self.sun_changed = None;
                self.bounce_drift = BounceDrift::default();
            } else {
                if sun_moves {
                    self.sun_changed = Some(self.frame_index);
                }
                if self.indirect_materials & 2 != 0 {
                    self.bounce_drift.record(self.frame_index, self.env, env, sun_moves);
                }
            }
            self.note_world_changed();
        }
        self.env = env;
    }

    /// The gases the next frame draws (see `gas::GasRenderer`).
    pub fn set_gases(&mut self, gases: crate::types::GasParams) {
        self.gases = gases;
    }

    /// The liquid lying in sheets that the next frame draws (see
    /// `sheet::SheetRenderer`).
    pub fn set_sheets(&mut self, sheets: crate::types::SheetParams) {
        self.sheets = sheets;
    }

    /// The images the sheets' surfaces and the map of their tiles are
    /// kept in: `sheet::SheetRenderer` writes them.
    pub fn sheet_images(&self) -> (vk::Image, vk::Image) {
        (self.sheet_top.raw, self.sheet_map.raw)
    }

    /// The image the puffs' cells are kept in: `gas::GasRenderer` writes it.
    pub fn gas_image(&self) -> vk::Image {
        self.gas_volume.raw
    }

    pub fn environment(&self) -> Environment {
        self.env
    }

    /// What the scene has besides voxels: of it, the passes here draw
    /// the clouds (particles are drawn over the frame: `particles.rs`).
    ///
    /// The next frame bakes only changed shapes and relights them with
    /// its own sun. Changes before that frame coalesce without a GPU wait.
    pub fn set_effects(&mut self, _gpu: &mut Gpu, effects: &crate::effects::Effects) -> Result<()> {
        if self.cloud_bake.set(&effects.clouds) {
            if self.initialized { self.environment_changed = Some(self.frame_index); }
            self.note_world_changed();
        }
        self.clouds = effects.cloud_params();
        self.cloud_bases = [[0.0; 3]; 2];
        for (kept, c) in self.cloud_bases.iter_mut().zip(&effects.clouds) {
            *kept = c.base;
        }
        self.wind = effects.wind.filter(|w| w.strength > 0.0);
        self.wind_zones = (0, [[0.0; 4]; 2]);
        self.zone_middles = [[0.0; 2]; 2];
        for (i, z) in effects.wind_zones.iter().take(crate::effects::MAX_WIND_ZONES).enumerate() {
            self.wind_zones.0 = i + 1;
            self.wind_zones.1[i] = [z.center[0] as f32, z.center[1] as f32, z.radius_m, z.extra];
            self.zone_middles[i] = z.center;
        }
        Ok(())
    }

    /// Record what is drawn over the frame `record` returned `parity`
    /// for, timing it as the frame's effects. To be called once for every
    /// frame recorded with `timed`, whether or not anything is drawn: the
    /// frame's times are not complete until it has been. `draw` is given
    /// what to call where the first, the second and the third part of
    /// what it draws ends (0, 1, 2; see `PassTimes::effects_parts`) - or
    /// not to call. Mark 3 begins an optional HUD pass which ends with the draw.
    pub fn timed_effects(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        parity: usize,
        timed: bool,
        draw: impl FnOnce(&dyn Fn(u32)),
    ) {
        let qp = self.query_pools[parity];
        let said = std::cell::Cell::new(0u32);
        let mark = |part: u32| {
            if timed && part <= 3 && said.get() >> part & 1 == 0 {
                said.set(said.get() | 1 << part);
                unsafe { d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, qp, 16 + part) };
            }
        };
        unsafe {
            if timed {
                d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, qp, 9);
            }
            draw(&mark);
            self.hud_timed[parity].store(said.get() & (1 << 3) != 0, std::sync::atomic::Ordering::Relaxed);
            // (a part nobody said the end of ended here, or where the
            // next one did)
            for part in (0..3).rev() {
                mark(part);
            }
            if timed {
                d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, qp, 10);
            }
        }
    }

    /// How fast the scene's wind blows (metres a second; 0: none).
    pub fn wind_speed(&self) -> f32 {
        self.wind.map_or(0.0, |w| w.speed_m_s)
    }

    /// The parity the next frame recorded will have.
    pub fn next_parity(&self) -> usize {
        (self.frame_index & 1) as usize
    }

    /// The layout of the descriptor sets the passes use, and the set of
    /// the frame `record` returned `parity` for: what a pass drawn over
    /// that frame (particles) reads its parameters and depths from.
    pub fn set_layout(&self) -> vk::DescriptorSetLayout {
        self.dset_layout
    }

    pub fn frame_set(&self, parity: usize) -> vk::DescriptorSet {
        self.dsets[parity]
    }

    pub(crate) fn world_depth(&self) -> &Image {
        &self.t_img[self.last_parity]
    }

    pub fn output(&self) -> &Image {
        &self.color[self.last_parity]
    }

    /// Tell the renderer that the world it traces has just been edited
    /// (streamed updates applied). Depth history describes the world as it
    /// was: until the edits stop, the image is treated like one in motion,
    /// and the exact resting image is rebuilt once they have.
    pub fn note_world_changed(&mut self) {
        self.world_dirty = true;
    }

    /// Fit tracing and resolve to the visible pixels without replacing
    /// allocations or pipelines. The construction size is an upper bound.
    /// A cut seeds the whole new rectangle, even on equal-aspect resizes.
    /// Calling every frame at a stable size retains temporal history.
    pub fn fit_viewport(&mut self, width: u32, height: u32) {
        let w = width.clamp(1, self.color[0].width);
        let h = height.clamp(1, self.color[0].height);
        if self.width != w || self.height != h {
            self.width = w;
            self.height = h;
            self.discard_camera_history();
        }
        self.set_viewport_aspect(width, height);
    }

    /// Draw into a viewport whose shape can change independently of the
    /// backing images. All screen-space passes use this projection. This
    /// keeps world picking and overlays aligned while a dock is resized.
    pub fn set_viewport_aspect(&mut self, width: u32, height: u32) {
        let aspect = width.max(1) as f32 / height.max(1) as f32;
        if self.projection_aspect != aspect {
            self.projection_aspect = aspect;
            self.discard_camera_history();
        }
    }

    /// Explicit cuts invalidate screen history. Continuous zoom keeps the previous lens.
    /// Image layouts, frame-slot parity and world lighting stay on the normal frame sequence.
    pub fn discard_camera_history(&mut self) {
        self.last = None;
        self.refined.clear();
        self.dry_frames = 0;
        self.note_world_changed();
    }

    /// Tell the renderer that the content of the voxels `lo..=hi` has been
    /// changed (dug, built on, a liquid run through it - not merely drawn
    /// at another level of detail). For a third of a second's frames what
    /// is seen through that box takes its new samples as a moving picture
    /// does. Otherwise a camera standing still keeps what it had: a pixel
    /// whose samples have met two surfaces is taken for an edge between
    /// them, and one that sees the same ground through water that is no
    /// longer there has no cause to doubt its history at all - a ball of
    /// water poured in front of it hung in the air for a second after it
    /// had run off, and a pit dug before it came in like a slow fade.
    ///
    /// The voxels are the world's, as the streamer is told them
    /// (`Streamer::rebuild`): wherever the detailed tree's window stands.
    pub fn note_changed_box(&mut self, lo: [i64; 3], hi: [i64; 3]) {
        self.blockers.record(self.frame_index, lo, hi, &self.local_tree, self.indirect_materials != 0);
        const FRAMES: u32 = 96;
        let hi = hi.map(|v| v + 1);
        let meets = |b: &([i64; 3], [i64; 3], u32)| (0..3).all(|a| b.0[a] <= hi[a] + 16 && b.1[a] + 16 >= lo[a]);
        // (with one it touches, or - four being all there is room for -
        // with the first, it is one box)
        let at = self.hot.iter().position(meets).or((self.hot.len() >= 4).then_some(0));
        match at {
            Some(i) => {
                let b = &mut self.hot[i];
                *b = ([0, 1, 2].map(|a| b.0[a].min(lo[a])), [0, 1, 2].map(|a| b.1[a].max(hi[a])), FRAMES);
            }
            None => self.hot.push((lo, hi, FRAMES)),
        }
    }

    /// Is the temporal start in effect for the frame about to be recorded?
    /// (What it is worked out from once the camera rests, raystart.glsl
    /// says, and `rest_stage`.)
    fn temporal_start_active(&self, setup: &FrameSetup) -> bool {
        setup.temporal_start
            && self.frame_index > 0
            // not under water, nor until every pixel has been traced
            // afresh after surfacing: depths seen from inside the water
            // are no place for a ray from outside it to start
            && self.dry_frames >= DRY_WARMUP
            // (diagnostic, LV_REST_AT_ONCE: every tile's cycle of
            // unaccelerated rays at once, as soon as the camera rests)
            && !(rest_at_once() && self.rest_frames > 0 && self.rest_cycles(setup) < 1.0)
    }

    /// How far the image has come towards the exact resting one: jitter
    /// cycles since the camera came to rest. For one cycle a tile's rays
    /// are traced unaccelerated, so that each pixel's near-depth history
    /// is rebuilt from rays that started nowhere - from then on the tile
    /// is exactly the reference image. An eighth of the tiles in each
    /// cycle, in turn: all of them at once, in the first cycle, was a
    /// frame half as long again (at ground level, twice as long) for
    /// 18 to 130 frames every time the camera stopped.
    fn rest_stage(&self, setup: &FrameSetup) -> f32 {
        if rest_at_once() { 8.0 } else { self.rest_cycles(setup) }
    }

    fn rest_cycles(&self, setup: &FrameSetup) -> f32 {
        self.rest_frames as f32
            / match self.trace_mode(setup) {
                4 => REST_WARMUP_SIXTEENTH,
                3 => REST_WARMUP_EIGHTH,
                2 => REST_WARMUP_QUARTER,
                _ => REST_WARMUP,
            } as f32
    }

    /// Sampling mode recorded for the most recent frame. Lens resets and
    /// tiny viewports can override the requested rate. Mode n traces 1/2^n
    /// of the image plus any disocclusions.
    pub fn last_trace_mode(&self) -> Option<u32> {
        (self.prev_mode.0 <= 4).then_some(self.prev_mode.0)
    }

    /// 0: every pixel traced each frame; 1: a checkerboard; 2: one pixel
    /// of every 2x2 block; 3: one pixel of every other 2x2 block; 4: one
    /// pixel of one 2x2 block in four.
    ///
    /// (3 takes a third off the trace pass - in the window, over the
    /// forest, 378 fps with a 1% low of 264 where 2 gives 308 and 220 -
    /// and a moving frame is then about a fifth further from the
    /// converged image, so it is the viewer's to choose, not the default.
    /// Tracing only the distant part of the image that sparsely does not
    /// escape the trade: screen tiles with nothing nearer than 500 m are
    /// 43% of the pass over the forest and 60% in the long view, but far
    /// forest is as fine-grained on screen as near, and measured
    /// separately its error in motion rises by the same fifth.)
    fn trace_mode(&self, setup: &FrameSetup) -> u32 {
        // All four phases need at least one valid sample per axis.
        if self.width < 4 || self.height < 4 { return 0; }
        match (setup.checkerboard, setup.quarter, setup.eighth) {
            (false, _, _) => 0,
            (true, false, _) => 1,
            (true, true, false) => 2,
            (true, true, true) => 3 + setup.sixteenth as u32,
        }
    }

    /// Current and previous poses in the same drawing coordinates, plus
    /// the world position represented by the current floating-point eye.
    fn eyes(&self, camera: &Camera, origin: [i64; 3]) -> ([[f32; 4]; 4], [[f32; 4]; 4], DVec3) {
        let at = DVec3::from(origin.map(|v| v as f64 * crate::VOXEL_SIZE_M as f64));
        let basis = view_basis(camera);
        let target = match self.last {
            Some(last) if last.told == camera.pos => last.eye,
            _ => camera.pos,
        };
        let (seen, eye) = corner::window_eye(target, at);
        // (w: how high the eye is over the world's datum - atmo.glsl)
        let cam = [seen.extend(eye.y as f32).to_array(), basis[0], basis[1], basis[2]];
        let prev = match self.last {
            Some(last) => [(last.eye - at).as_vec3().extend(last.eye.y as f32).to_array(), last.basis[0], last.basis[1], last.basis[2]],
            None => cam,
        };
        (cam, prev, eye)
    }

    /// The eye the frame about to be drawn is seen from, metres of the
    /// world, for a camera at `camera` and a frame that `packets` are
    /// applied for (those `take_window` is about to be given, or none if
    /// it has been): not quite where the camera is, but the place the
    /// shaders' f32 of it is (`corner::window_eye`).
    ///
    /// Everything that is laid over the tree from the eye - bodies, the
    /// gases' grids, the sheets' map, the particles' boxes - is to be
    /// laid from this, or it sits a millimetre or two off the voxels and
    /// moves against them as the camera does.
    pub fn eye(&self, camera: &Camera, packets: &[Packet]) -> DVec3 {
        let mut corners = self.corners;
        for now in packets.iter().filter_map(|p| p.corners.as_ref()) {
            for (mine, c) in corners.iter_mut().zip(now) {
                *mine = *c;
            }
        }
        let origin = corner::draw_origin(camera.pos, corners[0], self.world.root_size_vox as i64);
        self.eyes(camera, origin).2
    }

    /// Take with the streamer's packets what goes with their bytes: to be
    /// called for the packets a frame applies, before that frame is
    /// recorded, where they are applied. A packet that is a shift says
    /// where every tree's window stands once it is in
    /// (`Packet::corners`), and from this frame on the trees are drawn
    /// from there; nothing else tells the renderer of a shift. And one
    /// that brings something higher than anything built before says how
    /// high (`Packet::tops`): rays are cut off above the trees' content.
    ///
    /// It is also where the renderer hears that the world it traces has
    /// been edited (`note_world_changed`) - but not by every packet.
    ///
    /// A shift's is no edit. It writes the top of a tree again for a
    /// window that has moved: the same world, said from another corner,
    /// and the picture of it is the picture there was. Taken for an
    /// edit, the frame of a shift was drawn as one in motion, and the
    /// exact resting image begun again: with the camera at rest in the
    /// forest, 0.138% of the picture more than 8/255 from the frame
    /// before, where two frames at rest are 0.10-0.11% apart; left
    /// alone, 0.109%.
    ///
    /// Nor is a change to the detailed tree past where the far tree
    /// takes over from it: no ray goes into the detailed tree so far
    /// (`sight`). What a shift brings into a window is all of that kind
    /// - a slab at the window's edge, 26 km and more from the camera -
    /// and comes in packets of its own in the half second after it:
    /// each was a frame drawn as one in motion, and over a lake at rest
    /// the ten frames after a shift were 0.30/255 from one another in
    /// the mean, with 2.6% of the picture beyond 8/255 in the worst of
    /// them, where frames at rest there are 0.05/255 and 0.002% apart.
    /// So a packet says how near the camera its nearest change lies
    /// (`Packet::nearest`), and the frame it is applied for says whether
    /// that is within sight.
    pub fn take_window(&mut self, packets: &[Packet]) {
        for p in packets.iter().filter(|p| p.corners.is_none()) {
            if let Some(b) = p.rebuilt {
                self.note_changed_box(b.lo, b.hi);
            }
            if let Some(b) = p.refined {
                refine::record(&mut self.refined, self.frame_index, b, p.refinement_clearance);
            }
            self.changed_at = Some(self.changed_at.map_or(p.nearest, |at| at.min(p.nearest)));
        }
        for p in packets {
            if let Some(now) = &p.corners {
                for (mine, c) in self.corners.iter_mut().zip(now) {
                    *mine = *c;
                }
            }
            if let Some(tops) = &p.tops {
                for (i, &top) in tops.iter().take(2).enumerate() {
                    if top > i64::MIN {
                        self.tops[i] = self.tops[i].max(top + self.world.top_room[i] as i64);
                    }
                }
            }
        }
    }

    /// How far from the eye (voxels) a frame looks into the detailed
    /// tree, with room to spare: to where the far tree takes over from it
    /// (trace.comp, `tHand`) and a quarter as far again - a ray to the
    /// sun from what is seen there goes on in the detailed tree for at
    /// most 2 km of the 18 (light.comp), and the camera may have come a
    /// little nearer since a packet's distance was reckoned. Without a
    /// far tree, to the end of it.
    fn sight(&self, setup: &FrameSetup) -> f32 {
        if self.world.far[3] < 0.5 {
            return f32::INFINITY;
        }
        let pix_angle = 2.0 * (setup.camera.fov_y * 0.5).tan() / self.height as f32;
        let lod_k = pix_angle * if setup.lod_bias <= 0.0 { 1.0 } else { setup.lod_bias };
        1.25 * 0.9 * self.world.far[2] / lod_k
    }

    /// For how many frames running the picture has been one at rest:
    /// the camera not moved, and nothing of the world edited within its
    /// sight. (For whoever measures.)
    pub fn at_rest(&self) -> u32 {
        self.rest_frames
    }

    /// Where each tree's window stands as it is drawn (see
    /// [`WorldInfo::corners`]).
    pub fn corners(&self) -> [[i64; 3]; 2] {
        self.corners
    }

    /// What has been taken with the packets applied so far
    /// (`take_window`): for a renderer made anew over the same buffers -
    /// a window resized - to be given (`set_window`). `bind_world` says
    /// the trees as they were built, and they may have moved since.
    pub fn window(&self) -> ([[i64; 3]; 2], [i64; 2]) {
        (self.corners, self.tops)
    }

    /// See [`window`](Self::window): after `bind_world`.
    pub fn set_window(&mut self, window: ([[i64; 3]; 2], [i64; 2])) {
        (self.corners, self.tops) = window;
        self.seen_corners = [self.corners; 2];
    }

    fn environment_response(&self, setup: &FrameSetup) -> f32 {
        let interval = 1 << self.trace_mode(setup);
        // A replaced material table can change radiance discontinuously.
        // Accept the next visit to each pixel in full, retaining depth
        // history and the usual ray count. After that the ordinary lighting
        // response follows residual changes in indirect illumination.
        if self.palette_changed.is_some_and(|t| self.frame_index - t < interval) {
            return 1.;
        }
        // React for at least four visits to every pixel. Match the
        // history weight of a moving view, capped to keep fine detail.
        let recent = |t: u64| self.frame_index - t < (4 * interval).max(16);
        if self.environment_changed.is_some_and(recent) {
            if interval == 1 { 0.2 } else { 0.36 }
        } else if self.daylight_drift.is_some_and(recent) {
            // Keep a whole jitter cycle when the change is smaller
            // than the solar disc, while letting slow shadows advance.
            (0.05 * (interval as f32).sqrt()).min(0.16)
        } else { 0. }
    }

    fn frame_params(&self, setup: &FrameSetup, ts: bool, cam: [[f32; 4]; 4], prev: [[f32; 4]; 4], near_vox: [i64; 3]) -> FrameParams {
        let near_m = DVec3::from(near_vox.map(|v| v as f64 * crate::VOXEL_SIZE_M as f64));
        let far_scale = self.world.far[2].max(1.0) as f64;
        let far_m = DVec3::from(self.corners[1].map(|v| v as f64 * far_scale * crate::VOXEL_SIZE_M as f64));
        let sky = sky_terms(&self.env, cam[0][3]);
        // The wind's waves at the drawing origin (corner.rs): the
        // gust's and the swell's go into the phases the shaders have
        // always been handed, the tremble's beside them.
        let wind_k = self.wind.map(|w| std::f32::consts::TAU * crate::VOXEL_SIZE_M / w.gust_m.max(0.1));
        let wind_dir = self.wind.map_or([1.0, 0.0], |w| {
            let len = (w.direction[0].hypot(w.direction[1])).max(1e-6);
            [w.direction[0] / len, w.direction[1] / len]
        });
        let wave = match wind_k {
            Some(k) => corner::wind_phases(wind_dir, k * 0.15915494, [near_vox[0], near_vox[2]]),
            None => [0.0; 3],
        };
        // The lattices of noise that are laid over the world in metres.
        let drift = |at: DVec3| {
            let (a, ka) = corner::lattice([at.x, at.z], (1.0f32 / 9.0) as f64);
            let (b, kb) = corner::lattice([at.x, at.z], (1.0f32 / 47.0) as f64);
            ([a[0] as f32, a[1] as f32, (31.7f32 as f64 + b[0]) as f32, (31.7f32 as f64 + b[1]) as f32], [ka, kb, 0, 0])
        };
        let (drift_near, drift_far) = (drift(near_m), drift(far_m));
        let ripples: [([f32; 2], u32); 3] = std::array::from_fn(|i| {
            let (rest, k) = corner::lattice([near_m.x, near_m.z], 1.0 / [1.7f32, 0.52, 0.19][i] as f64);
            // (each lattice's own offset, as water.glsl had it: f32)
            let own = [37.1f32 * i as f32, 11.9f32 * i as f32];
            ([(own[0] as f64 + rest[0]) as f32, (own[1] as f64 + rest[1]) as f32], k)
        });
        let chop = self.wind.map_or([([0.0; 2], 0); 3], |w| {
            corner::water_lattices([near_m.x, near_m.z], wind_dir, setup.time_s * w.speed_m_s as f64)
        });
        let swash = corner::swash_phases([near_m.x, near_m.z]);
        // (where the wind blows harder: each zone's middle from the corner)
        let mut zones = self.wind_zones.1;
        for (zone, middle) in zones.iter_mut().zip(&self.zone_middles).take(self.wind_zones.0) {
            zone[0] = (middle[0] - near_m.x) as f32;
            zone[1] = (middle[1] - near_m.z) as f32;
        }
        let tan_half_fov = cam[2][3];
        let beam = if setup.beam && !setup.eye_submerged && setup.debug != 3.0
            && (2.0 * tan_half_fov / self.height as f32)
                * (if setup.lod_bias > 0.0 { setup.lod_bias } else { 1.0 }) < 1.0
        {
            [self.beam_grid.0 as f32, self.beam_grid.1 as f32]
        } else {
            [0.0, 0.0]
        };
        let (latest, blocker_ages) = self.blockers.params(self.frame_index);
        FrameParams {
            blocker_ages,
            sky_tint: self.env.sky_tint.max(glam::Vec3::ZERO).extend(0.).to_array(),
            mist: self.env.mist.map_or([[0.; 4]; 2], |b| b.params(setup.camera.pos)),
            pos: cam[0],
            right: cam[1],
            up: cam[2],
            forward: cam[3],
            prev_pos: prev[0],
            prev_right: prev[1],
            prev_up: prev[2],
            prev_forward: prev[3],
            params: [
                tan_half_fov,
                self.projection_aspect,
                self.width as f32,
                self.height as f32,
            ],
            misc: [
                // A new view has no screen history on its first frame.
                if self.frame_index == 0 || self.last.is_none() { 0.0 } else { ((self.frame_index - 1) % 0xFFFF + 1) as f32 },
                self.world.root_size_vox,
                setup.lod_bias,
                setup.debug,
            ],
            misc2: [
                beam[0],
                beam[1],
                (self.frame_index & 15) as f32,
                self.trace_mode(setup) as f32,
            ],
            misc3: self.world.far,
            local_lights: [self.local_tree.len() as u32, self.local_generation, self.indirect_materials, 0],
            hole_rect: self.rays.storage.rect(self.trace_mode(setup)),
            lamp_sectors: self.lamp_motion.sectors(),
            lamp_motion: self.lamp_motion.params(self.frame_index, near_m.to_array()),
            refined: refine::params(&self.refined, near_vox, setup.camera.pos),
            backdrop: if let Some(b) = self.env.backdrop {
                b.color.extend(b.stars.max(0.)).into()
            } else if self.env.cirrus > 0. {
                let [east, south] = self.env.cirrus_offset_m;
                let eye = setup.camera.pos;
                // In units of the 10 km cloud height. Keep sub-metre
                // precision through world rebases and long sessions.
                [
                    ((eye.x + east as f64 - 9.4 * setup.time_s) * 0.0001) as f32,
                    ((eye.z + south as f64 + 3.2 * setup.time_s) * 0.0001) as f32,
                    self.env.cirrus.clamp(0., 1.), -1.,
                ]
            } else {
                [0., 0., 0., -1.]
            },
            sun: self.env.sun_dir.extend(self.env.sun_radius).to_array(),
            sun_color: sky.sun_color.extend(self.env.exposure).to_array(),
            far_at: {
                // Origin of near drawing coordinates in far-tree units.
                let o = self.world.far_origin;
                let at: [f64; 3] = std::array::from_fn(|a| near_vox[a] as f64 / far_scale + o[a] - self.corners[1][a] as f64);
                [at[0] as f32, at[1] as f32, at[2] as f32, self.world.far_size]
            },
            near_root: {
                let [x, y, z] = [0, 1, 2].map(|a| (self.corners[0][a] - near_vox[a]) as i32);
                [x, y, z, latest]
            },
            corner: [near_vox, self.corners[1]].map(|origin| {
                let c = corner::wrapped(origin);
                [c[0], c[1], c[2], 0]
            }),
            drift: [drift_near.0, drift_far.0],
            drift_k: [drift_near.1, drift_far.1],
            ripple: std::array::from_fn(|i| {
                let [u, v] = chop[i].0;
                [ripples[i].0[0], ripples[i].0[1], u, v]
            }),
            chop_k: [chop[0].1, chop[1].1, chop[2].1, 0],
            ripple_k: [ripples[0].1, ripples[1].1, ripples[2].1, 0],
            phase: [
                // (the tremble goes by five times the gust's phase, which
                // has the gust's wave at the corner in it: what is left)
                (wave[2] - 5.0 * wave[0]).rem_euclid(1.0) as f32,
                swash[0] as f32,
                swash[1] as f32,
                // One-based age in light-cache ticks. Zero until the first
                // small change. Age beyond the eviction window is equivalent.
                self.sun_changed.map_or(0., |at| (1 + (self.frame_index - at) / 8).min(97) as f32),
            ],
            atmo: [
                sky.air_density,
                self.env.haze_height,
                sky.haze_extinction,
                experiment_knob(),
            ],
            amb_up: sky.amb_up.extend(self.environment_response(setup)).to_array(),
            amb_side: sky.amb_side.extend(f32::from_bits(self.env.backdrop.map_or(0, |b| b.seed))).to_array(),
            amb_down: sky.amb_down.extend(sky.secondary(&self.env)).to_array(),
            light: [
                (self.frame_index & 0x7FFFF) as f32,
                REQ_CAPACITY as f32,
                self.light_samples as f32,
                if ts { 1.0 } else { 0.0 },
            ],
            light2: [
                self.light_budget as f32,
                // the camera has not moved at all since the last frame
                if same_view(&prev, &cam) && !self.world_dirty { 1.0 } else { 0.0 },
                // ... and for how many jitter cycles it has not
                if same_view(&prev, &cam) && !self.world_dirty { self.rest_stage(setup) } else { 0.0 },
                // the eye is under water
                if setup.eye_submerged { 1.0 } else { 0.0 },
            ],
            tops: [
                // (in each tree, from its corner: the content is where
                // it is, and a window that has moved up has it lower)
                (self.tops[0] - near_vox[1]) as f32,
                (self.tops[1] - self.corners[1][1]) as f32,
                (glam::Vec3::from_slice(&cam[0][..3]) - glam::Vec3::from_slice(&prev[0][..3]))
                    .length()
                    / crate::VOXEL_SIZE_M,
                setup.clearance_vox,
            ],
            cloud_n: {
                // (y: how strong the wind is where the camera is - what
                // the sway walk goes by, since it works near the eye)
                let mut n = self.clouds.n;
                // (w: what the rays up off water met last frame is there to
                // start this frame's by - mirrorlist.comp. Not until the
                // traced grid has been the same one for a few frames; and
                // never where every pixel is traced, which is the
                // reference.)
                let mode = self.trace_mode(setup);
                let known = mode != 0 && self.prev_mode.0 == mode && self.prev_mode.1 >= 8;
                n[3] = if known && self.mirror_hints { 1.0 } else { 0.0 };
                if let Some(w) = self.wind {
                    let (x, z) = (cam[0][0], cam[0][2]);
                    let mut s = 1.0;
                    for zone in &zones[..self.wind_zones.0] {
                        let d = ((x - zone[0]).powi(2) + (z - zone[1]).powi(2)).sqrt();
                        let t = ((d - 0.6 * zone[2]) / (0.4 * zone[2]).max(1e-3)).clamp(0.0, 1.0);
                        s += zone[3] * (1.0 - t * t * (3.0 - 2.0 * t));
                    }
                    n[1] = w.strength * s;
                    // (z: how far the gusts travelled since last frame)
                    let dt = self.prev_time_s.map_or(0.0, |p| (setup.time_s - p).clamp(0.0, 0.1));
                    n[2] = (dt * w.speed_m_s as f64 / w.gust_m.max(0.1) as f64 * std::f64::consts::TAU) as f32;
                }
                n
            },
            cloud_a: std::array::from_fn(|i| {
                if i as f32 >= self.clouds.n[0] {
                    return self.clouds.a[i];
                }
                let from = DVec3::from(self.cloud_bases[i]) - near_m;
                [from.x as f32, from.y as f32, from.z as f32, self.clouds.a[i][3]]
            }),
            cloud_b: self.clouds.b,
            cloud_c: self.clouds.c,
            wind: match self.wind {
                Some(w) => {
                    let tau = std::f64::consts::TAU;
                    // (how far the gusts have travelled, less how far
                    // along their wave the corner is: a place's wave is
                    // `along * k - this`, with `along` from the corner)
                    let gone = setup.time_s * w.speed_m_s as f64 / w.gust_m.max(0.1) as f64;
                    [wind_dir[0], wind_dir[1], w.strength, ((gone - wave[0]).rem_euclid(1.0) * tau) as f32]
                }
                None => [1.0, 0.0, 0.0, 0.0],
            },
            wind2: match (self.wind, wind_k) {
                (Some(w), Some(k)) => [
                    w.reach_m / crate::VOXEL_SIZE_M,
                    k,
                    self.wind_zones.0 as f32,
                    ((setup.time_s / 17.0 - wave[1]).rem_euclid(1.0) * std::f64::consts::TAU) as f32,
                ],
                _ => [0.0; 4],
            },
            wind_zone: zones,
            hot_lo: std::array::from_fn(|i| {
                self.hot.get(i).map_or([0.0; 4], |b| {
                    let c = [0, 1, 2].map(|a| (b.0[a] - near_vox[a]) as f32);
                    [c[0], c[1], c[2], 1.0]
                })
            }),
            hot_hi: std::array::from_fn(|i| {
                self.hot.get(i).map_or([0.0; 4], |b| {
                    let c = [0, 1, 2].map(|a| (b.1[a] - near_vox[a]) as f32);
                    [c[0], c[1], c[2], 0.0]
                })
            }),
            gas_n: self.gases.n,
            gas_lo: self.gases.lo,
            gas_colour: self.gases.colour,
            gas_from: self.gases.from,
            gas_upto: self.gases.upto,
            gas_more: self.gases.more,
            gas_inner_lo: self.gases.inner_lo,
            gas_inner_hi: self.gases.inner_hi,
            sheet_n: self.sheets.n,
            sheet_map: self.sheets.map,
        }
    }

    /// Record one frame. Returns the frame's parity; the result is in
    /// `output()`. With `timed`, per-pass timestamps land in that parity's
    /// query pool (read them with `read_times` once the frame completed).
    pub fn record(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        setup: &FrameSetup,
        timed: bool,
    ) -> Result<usize> {
        self.record_beside(d, cb, setup, timed, |_, _| {})
    }

    /// As [`record`](Self::record), calling `beside_trace` - with the
    /// frame's parity and its descriptor set - just before the frame's
    /// rays are sent out. Compute work recorded there, with no barrier
    /// after it, runs beside the trace pass: work that is a few long
    /// chains of rays through the tree (the particles' is) costs the
    /// frame the time its longest chain takes if it stands alone, and
    /// next to nothing here. It may read what the frame's rays read, and
    /// must leave no barrier for the trace pass to wait on.
    pub fn record_beside(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        setup: &FrameSetup,
        timed: bool,
        beside_trace: impl FnOnce(usize, vk::DescriptorSet),
    ) -> Result<usize> {
        self.record_scene(d, cb, setup, timed, None, beside_trace)
    }

    /// Record the frame with posed bodies available for water reflections and lamp shadows.
    pub fn record_scene(
        &mut self, d: &ash::Device, cb: vk::CommandBuffer, setup: &FrameSetup, timed: bool,
        bodies: Option<&crate::bodies::BodyRenderer>,
        beside_trace: impl FnOnce(usize, vk::DescriptorSet),
    ) -> Result<usize> {
        // Seed every pixel on an explicit cut, then resume the requested trace rate.
        let full;
        let setup = if self.initialized && self.last.is_none() {
            full = FrameSetup { checkerboard: false, quarter: false, eighth: false, sixteenth: false, ..*setup };
            &full
        } else {
            setup
        };
        let parity = (self.frame_index & 1) as usize;
        // (the camera as the shaders have it, and the frame before's
        // from where the tree's window stands now: a shift between the
        // two frames is no move of the camera, and no rest broken)
        // (packets applied for this frame: an edit to its picture, if
        // the nearest of what they changed is within its sight)
        if self.changed_at.take().is_some_and(|at| at < self.sight(setup)) {
            self.world_dirty = true;
        }
        let origin = corner::draw_origin(setup.camera.pos, self.corners[0], self.world.root_size_vox as i64);
        let (pose, prev_pose, eye) = self.eyes(&setup.camera, origin);
        // A forced move to a distant, disjoint window can clamp the
        // drawing origin. Recompute cached ray starts if the eye rounded.
        if self.last.is_some_and(|last| last.told == setup.camera.pos && last.eye != eye) {
            self.rest_frames = 0;
        }
        let moved = self.last.is_some_and(|_| !same_view(&prev_pose, &pose)) || self.world_dirty;
        self.dry_frames = if setup.eye_submerged { 0 } else { self.dry_frames.saturating_add(1) };
        let ts = self.temporal_start_active(setup);
        self.wet_frames += setup.eye_submerged as u64;
        self.unstarted_frames += !ts as u64;
        if self.local_tree.len() > 0 && (self.local_uploaded[parity] != Some(origin) || !self.local_pending[parity].is_empty()) {
            let slot = self.local_buffer.size as usize / 2;
            let dst = self.local_buffer.mapped_slice_mut().context("local light buffer not mapped")?;
            if self.local_uploaded[parity] != Some(origin) { self.local_pending[parity].mark_suffix(0); }
            let metres = origin.map(|x| x as f64 * f64::from(crate::VOXEL_SIZE_M));
            let dst = &mut dst[parity * slot..(parity + 1) * slot];
            self.local_pending[parity].upload(&self.local_tree, metres, dst);
            self.binned[parity] = self.light_bins.upload(&self.local_tree, metres, dst);
            self.local_uploaded[parity] = Some(origin);
        }
        // Five fresh samples leave less than 3% of a coarse silhouette.
        let visits = 5u64 << self.trace_mode(setup);
        self.refined.retain(|c| self.frame_index - c.frame < visits);
        let mut fp = self.frame_params(setup, ts, pose, prev_pose, origin);
        fp.local_lights[3] = u32::from(
            self.has_point_lights() && bodies.is_some_and(|b| b.reaches_lamps(parity, eye, &self.local_tree))
        ) | (u32::from(self.has_point_lights() && self.binned[parity]) << 1)
            | (self.bounce_drift.age(self.frame_index) << 8);
        let off = parity * UBO_SLOT as usize;
        let bytes = bytemuck::bytes_of(&fp);
        self.frame_ubo
            .mapped_slice_mut()
            .context("frame uniforms not mapped")?[off..off + bytes.len()]
            .copy_from_slice(bytes);

        unsafe {
            let qp = self.query_pools[parity];
            if timed {
                d.cmd_reset_query_pool(cb, qp, 0, TIMESTAMPS + 1);
            }
            let stamp = |i: u32| {
                if timed {
                    d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, qp, i);
                }
            };
            stamp(8);
            if self.clouds.n[0] > 0. {
                self.record_clouds(d, cb, parity);
            }
            let transfer_to_compute = || {
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    );
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                );
            };
            let compute_to_compute = || {
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                    .dst_stage_mask(
                        vk::PipelineStageFlags2::COMPUTE_SHADER
                            | vk::PipelineStageFlags2::DRAW_INDIRECT,
                    )
                    .dst_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE
                            | vk::AccessFlags2::INDIRECT_COMMAND_READ,
                    );
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                );
            };
            // which part of the ray list a trace or shade dispatch works on
            let list_params = |ray_base: u32, list: u32| {
                d.cmd_push_constants(
                    cb,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    bytemuck::cast_slice(&[ray_base, list]),
                );
            };
            // frame.glsl packs the two queues immediately after the active
            // tiles. Only metadata, scratch images and dispatch specialization
            // retain their allocation sizes.
            let tiles = self.width.div_ceil(32) * self.height.div_ceil(32);
            debug_assert!(tiles <= self.rays.tiles);
            let hole_base = tiles * 1024;

            if !self.initialized {
                // everything lives in GENERAL from here on; history and the
                // lighting cache start out zeroed
                let all = [
                    &self.color[0],
                    &self.color[1],
                    &self.t_img[0],
                    &self.t_img[1],
                    &self.t_near[0],
                    &self.t_near[1],
                    &self.shaded,
                    &self.ray_color,
                    &self.ray_t,
                    &self.stamp,
                    &self.gbuf,
                    &self.gbuf_mirror,
                    &self.mirror_far,
                    &self.t_hold,
                ];
                let barriers: Vec<vk::ImageMemoryBarrier2> = all
                    .iter()
                    .map(|img| {
                        vk::ImageMemoryBarrier2::default()
                            .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                            .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                            .dst_access_mask(
                                vk::AccessFlags2::SHADER_STORAGE_WRITE
                                    | vk::AccessFlags2::SHADER_STORAGE_READ
                                    | vk::AccessFlags2::TRANSFER_WRITE,
                            )
                            .old_layout(vk::ImageLayout::UNDEFINED)
                            .new_layout(vk::ImageLayout::GENERAL)
                            .image(img.raw)
                            .subresource_range(COLOR_SUBRANGE)
                    })
                    .collect();
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
                let zero = vk::ClearColorValue { float32: [0.0; 4] };
                for img in &all {
                    d.cmd_clear_color_image(
                        cb,
                        img.raw,
                        vk::ImageLayout::GENERAL,
                        &zero,
                        &[COLOR_SUBRANGE],
                    );
                }
                d.cmd_fill_buffer(cb, self.lc_buf.raw, 0, vk::WHOLE_SIZE, 0);
                d.cmd_fill_buffer(cb, self.req_buf.raw, 0, REQ_HEADER + REQ_BITS, 0);
                // This frame clears its own hole queue below.
                d.cmd_fill_buffer(cb, self.holes[1 - parity].raw, 0, 16, 0);
                d.cmd_fill_buffer(cb, self.seen_buf.raw, 0, vk::WHOLE_SIZE, 0);
                d.cmd_fill_buffer(cb, self.hole_args.raw, 0, vk::WHOLE_SIZE, 0);
                self.initialized = true;
            }
            // this frame's hole queue starts empty
            d.cmd_fill_buffer(cb, self.holes[parity].raw, 0, 16, 0);
            // (no tile is either walk's yet - and without last frame's
            // depths to go by, all of them will be the plain walk's)
            // (and then what is recorded of the plain pass's copy of the
            // list is forgotten too: it is about to be filled in whole)
            d.cmd_fill_buffer(cb, self.tile_lists.raw, 0, if ts { 16 } else { vk::WHOLE_SIZE }, 0);
            // ... and nothing is held yet
            let carry_hold = fp.misc[0] > 0.0 && fp.light2[1] < 0.5;
            if carry_hold {
                d.cmd_clear_color_image(
                    cb,
                    self.t_hold.raw,
                    vk::ImageLayout::GENERAL,
                    &vk::ClearColorValue { uint32: [u32::MAX; 4] },
                    &[COLOR_SUBRANGE],
                );
            }
            // (the request queue is emptied where it has been served: what
            // the mirrored rays ask for, after that, is next frame's)
            // the lists of mirrored rays: two dispatches of no groups
            let mirror_rows = if self.rays.split { 64 } else { 1 };
            let empty_dispatches = [0u32, mirror_rows, 1, 0, 0, mirror_rows, 1, 0];
            d.cmd_update_buffer(cb, self.mirror_buf.raw, 0, bytemuck::cast_slice(&empty_dispatches));
            transfer_to_compute();

            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[self.dsets[parity]],
                &[],
            );
            stamp(0);
            if ts {
                // min-depth pyramid of the previous frame's depth: raw
                // levels bottom-up, then each level dilated
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.pyr);
                let run = |mode: i32, level: u32| {
                    let b = 1u32 << level;
                    let pc = [mode, level as i32];
                    d.cmd_push_constants(
                        cb,
                        self.pipeline_layout,
                        vk::ShaderStageFlags::COMPUTE,
                        0,
                        bytemuck::cast_slice(&pc),
                    );
                    d.cmd_dispatch(
                        cb,
                        self.width.div_ceil(b).div_ceil(8),
                        self.height.div_ceil(b).div_ceil(8),
                        1,
                    );
                };
                // level 4 (16 px blocks) straight from the depth image, a
                // work group to a block; the levels above from it; then
                // each of them dilated. Nothing reads the levels below.
                let pc = [3i32, 4];
                d.cmd_push_constants(
                    cb,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    bytemuck::cast_slice(&pc),
                );
                d.cmd_dispatch(cb, self.width.div_ceil(16), self.height.div_ceil(16), 1);
                compute_to_compute();
                for level in 5..=PYR_LEVELS {
                    run(1, level);
                    compute_to_compute();
                }
                for level in 4..=PYR_LEVELS {
                    run(2, level);
                }
                compute_to_compute();
                // whose each tile of rays is: the plain walk's or the
                // sway walk's (raystart.glsl)
                let pc = [5i32, 0];
                d.cmd_push_constants(
                    cb,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    bytemuck::cast_slice(&pc),
                );
                d.cmd_dispatch(
                    cb,
                    self.width.div_ceil(32).div_ceil(8),
                    self.height.div_ceil(32).div_ceil(8),
                    1,
                );
                compute_to_compute();
            }
            stamp(1);
            if fp.misc2[1] > 0.0 {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.beam);
                d.cmd_dispatch(cb, 1, 1, 1);
                compute_to_compute();
            }
            stamp(2);

            // Eight groups of 128 rays per 32x32 Morton-ordered tile.
            let mode = self.trace_mode(setup);
            let trace_w = match mode {
                0 => self.width,
                3 | 4 => self.width.div_ceil(2).div_ceil(2),
                _ => self.width.div_ceil(2),
            };
            let trace_h = match mode {
                0 | 1 => self.height,
                4 => self.height.div_ceil(2).div_ceil(2),
                _ => self.height.div_ceil(2),
            };
            let (tiles_x, tiles_y) = (trace_w.div_ceil(32), trace_h.div_ceil(32));
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.schedule);
            d.cmd_dispatch(cb, tiles_x * 8, tiles_y, 1);
            compute_to_compute();
            stamp(3);

            // rays for the pixels last frame's resolve had to guess
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.holes);
            d.cmd_dispatch(cb, HOLE_CAP.div_ceil(64), 1, 1);
            compute_to_compute();

            // what is to run beside the rays (it may have bound sets of
            // its own: ours again after it)
            stamp(11);
            beside_trace(parity, self.dsets[parity]);
            stamp(12);
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[self.dsets[parity]],
                &[],
            );

            // trace the list, 64 rays a group (1024 / 64 groups per tile),
            // then the holes
            let trace_pipeline = if setup.debug == 2.0 {
                self.pipelines.trace_stats
            } else {
                self.pipelines.trace
            };
            // (each of the two walks its tiles of the list - the scheduler
            // divided them, the hole pass counted the groups - and its
            // share of the holes; nothing of one waits on the other)
            // (The plain walk takes the first of the holes in the same
            // dispatch as its tiles, ahead of them - frame.glsl,
            // HOLES_WITH - and what holes there are past those after.)
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, trace_pipeline);
            if self.rays.split {
                // Row boundaries line up with the tiled grid. Holes occupy
                // their own compact range and can always use one row.
                list_params(0, 0);
                d.cmd_dispatch(cb, tiles_x * 16, tiles_y, 1);
                stamp(13);
                list_params(hole_base, 1);
                d.cmd_dispatch_indirect(cb, self.hole_args.raw, 0);
            } else {
                list_params(0, 2);
                d.cmd_dispatch(cb, HOLES_WITH / 64 + tiles_x * tiles_y * 16, 1, 1);
                stamp(13);
                list_params(hole_base + HOLES_WITH, 1);
                d.cmd_dispatch_indirect(cb, self.hole_args.raw, 32);
            }
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.trace_sway);
            list_params(0, 0);
            d.cmd_dispatch_indirect(cb, self.hole_args.raw, 48);
            list_params(hole_base, 1);
            d.cmd_dispatch_indirect(cb, self.hole_args.raw, 0);
            compute_to_compute();
            // Liquid lying in sheets is laid into what the rays found
            // (sheet.comp): over the traced grid and the holes, and only
            // when there is any. (Between two stamps of its own.)
            stamp(15);
            if self.sheets.n[0] > 0.0 {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.sheet);
                list_params(0, 0);
                d.cmd_dispatch(cb, trace_w.div_ceil(16), trace_h.div_ceil(8), 1);
                list_params(hole_base, 1);
                d.cmd_dispatch_indirect(cb, self.hole_args.raw, 16);
                compute_to_compute();
            }
            // What water mirrors: the rays that met such a surface are
            // listed (over the traced grid and the holes, as the shade
            // pass goes), and a ray is sent up off it for each - none,
            // and no dispatch, with no water in view. Before the lighting
            // pass, whose samples those rays ask for. From under water
            // nothing is mirrored.
            stamp(14);
            if !setup.eye_submerged {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.mirror_list);
                list_params(0, 0);
                d.cmd_dispatch(cb, trace_w.div_ceil(16), trace_h.div_ceil(8), 1);
                list_params(hole_base, 1);
                d.cmd_dispatch_indirect(cb, self.hole_args.raw, 16);
                compute_to_compute();
                // ... and walked (mirror.comp): the picture is shaded with
                // what they meet.
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.mirror);
                list_params(0, 0);
                d.cmd_dispatch_indirect(cb, self.mirror_buf.raw, 0);
                list_params(0, 1);
                d.cmd_dispatch_indirect(cb, self.mirror_buf.raw, 16);
                compute_to_compute();
            }
            // what the rays met too coarse: this frame's copy, and the
            // table empty for the next
            {
                let to = |src, dst, sa, da| {
                    let mem = vk::MemoryBarrier2::default()
                        .src_stage_mask(src)
                        .src_access_mask(sa)
                        .dst_stage_mask(dst)
                        .dst_access_mask(da);
                    d.cmd_pipeline_barrier2(
                        cb,
                        &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                    );
                };
                to(
                    vk::PipelineStageFlags2::COMPUTE_SHADER,
                    vk::PipelineStageFlags2::ALL_TRANSFER,
                    vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    vk::AccessFlags2::TRANSFER_READ | vk::AccessFlags2::TRANSFER_WRITE,
                );
                let all = vk::BufferCopy { src_offset: 0, dst_offset: 0, size: (SEEN_SLOTS * 8) as u64 };
                d.cmd_copy_buffer(cb, self.seen_buf.raw, self.seen_read[parity].raw, &[all]);
                // The next frame needs a cleared table. Finish reading
                // this frame's table into its host-visible copy first.
                to(
                    vk::PipelineStageFlags2::COPY,
                    vk::PipelineStageFlags2::CLEAR,
                    vk::AccessFlags2::NONE,
                    vk::AccessFlags2::NONE,
                );
                d.cmd_fill_buffer(cb, self.seen_buf.raw, 0, vk::WHOLE_SIZE, 0);
                to(
                    vk::PipelineStageFlags2::ALL_TRANSFER,
                    vk::PipelineStageFlags2::COMPUTE_SHADER,
                    vk::AccessFlags2::TRANSFER_WRITE,
                    vk::AccessFlags2::SHADER_STORAGE_READ | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                );
            }
            stamp(4);

            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.light);
            d.cmd_dispatch(cb, REQ_CAPACITY.div_ceil(64), 1, 1);
            // The request queue is served: empty it (the rest of its head
            // persists).
            {
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_WRITE | vk::AccessFlags2::SHADER_STORAGE_READ,
                    )
                    .dst_stage_mask(
                        vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::COMPUTE_SHADER,
                    )
                    .dst_access_mask(
                        vk::AccessFlags2::TRANSFER_WRITE
                            | vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    );
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                );
                d.cmd_fill_buffer(cb, self.req_buf.raw, 0, 4, 0);
                if self.indirect_materials & 2 != 0 {
                    d.cmd_fill_buffer(cb, self.req_buf.raw, REQ_HEADER, REQ_BITS, 0);
                }
                transfer_to_compute();
            }
            stamp(5);

            let mesh_rays = (self.has_point_lights() || (self.transparent_materials && !setup.eye_submerged))
                && bodies.is_some_and(|b| b.has_meshes(parity));
            let reflecting = bodies.filter(|b| mesh_rays || (b.has_bounds(parity) && (!setup.eye_submerged || self.has_point_lights())));
            if let Some(bodies) = reflecting {
                bodies.shade_reflections(d, cb, self.dsets[parity], parity, [trace_w, trace_h], hole_base, self.hole_args.raw, mesh_rays);
                // The body layout has its own second set and push constants.
                d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE, self.pipeline_layout,
                    0, &[self.dsets[parity]], &[]);
            } else {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.shade);
                list_params(0, 0);
                d.cmd_dispatch(cb, trace_w.div_ceil(16), trace_h.div_ceil(8), 1);
                list_params(hole_base, 1);
                d.cmd_dispatch_indirect(cb, self.hole_args.raw, 16);
            }
            compute_to_compute();
            stamp(6);

            if carry_hold {
                // held near depths follow their surfaces into this frame
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipelines.hold);
                d.cmd_dispatch(cb, self.width.div_ceil(16), self.height.div_ceil(8), 1);
                compute_to_compute();
            }
            let rate = mode.saturating_sub(1) as usize;
            let resolve = if reflecting.is_some() { self.pipelines.resolve_body[rate] } else { self.pipelines.resolve[rate] };
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, resolve);
            d.cmd_dispatch(
                cb,
                self.width.div_ceil(RESOLVE_GROUP.0),
                self.height.div_ceil(RESOLVE_GROUP.1),
                1,
            );
            stamp(7);

            // make the result readable by blits/copies
            let mem = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
            );
        }

        self.rest_frames = if moved { 0 } else { self.rest_frames + 1 };
        self.world_dirty = false;
        for b in &mut self.hot {
            b.2 -= 1;
        }
        self.hot.retain(|b| b.2 > 0);
        self.last = Some(Last { told: setup.camera.pos, eye, basis: [pose[1], pose[2], pose[3]] });
        self.seen_corners[parity] = self.corners;
        self.prev_time_s = Some(setup.time_s);
        let mode = self.trace_mode(setup);
        self.prev_mode = if self.prev_mode.0 == mode { (mode, self.prev_mode.1.saturating_add(1)) } else { (mode, 0) };
        self.last_parity = parity;
        self.frame_index += 1;
        Ok(parity)
    }

    /// The cells the rays of a frame met that are too coarse where they
    /// are seen - larger than a pixel, with nothing finer in the tree
    /// yet: for `Streamer::set_seen`, which has them built first. Two
    /// words a cell, as trace.comp packs them. Call before recording a
    /// frame: they are those of the frame before last, which has the
    /// same parity and is done. (Should it not be, the copy is read
    /// half written: a cell cut in two names nothing the streamer is
    /// waiting on, or something it is.)
    ///
    /// They are cells of the trees as that frame drew them: returned,
    /// the corner each tree had in it, which the streamer is to be told
    /// with them - its own trees may stand a shift cell on by now.
    pub fn take_seen(&mut self, out: &mut Vec<[u32; 2]>) -> [[i64; 3]; 2] {
        out.clear();
        if let Some(m) = self.seen_read[self.next_parity()].mapped_slice() {
            for c in m.chunks_exact(8) {
                let w1 = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
                if w1 >> 31 != 0 {
                    out.push([u32::from_le_bytes([c[0], c[1], c[2], c[3]]), w1]);
                }
            }
        }
        self.seen_corners[self.next_parity()]
    }

    /// What the trace pass's rays have done since the last call (frames
    /// rendered in debug mode 2 only): 128 counters, see trace.comp.
    pub fn take_trace_stats(&mut self) -> [u32; 128] {
        let mut out = [0u32; 128];
        if let Some(m) = self.stats_buf.mapped_slice_mut() {
            for (o, c) in out.iter_mut().zip(m.chunks_exact(4)) {
                *o = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            }
            m[..512].fill(0);
        }
        out
    }

    /// Per-pass GPU times of the last timed frame recorded with `parity`.
    /// `wait` blocks until the results exist; otherwise returns None when
    /// the frame has not finished.
    pub fn read_times(&self, gpu: &Gpu, parity: usize, wait: bool) -> Result<Option<PassTimes>> {
        let hud_timed = self.hud_timed[parity].load(std::sync::atomic::Ordering::Relaxed);
        let mut stamps = [0u64; TIMESTAMPS as usize + 1];
        let count = TIMESTAMPS as usize + usize::from(hud_timed);
        let mut flags = vk::QueryResultFlags::TYPE_64;
        if wait {
            flags |= vk::QueryResultFlags::WAIT;
        }
        let r = unsafe {
            gpu.device
                .get_query_pool_results(self.query_pools[parity], 0, &mut stamps[..count], flags)
        };
        match r {
            Ok(()) => {}
            Err(vk::Result::NOT_READY) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let period = gpu.timestamp_period_ns();
        let ms = |a: usize, b: usize| stamps[b].wrapping_sub(stamps[a]) as f64 * period / 1e6;
        Ok(Some(PassTimes {
            pyramid: ms(0, 1),
            beam: ms(1, 2),
            schedule: ms(2, 3),
            trace: ms(3, 4),
            trace_parts: [ms(3, 11), ms(11, 12), ms(12, 13), ms(13, 15), ms(14, 4)],
            sheet: ms(15, 14),
            light: ms(4, 5),
            shade: ms(5, 6),
            resolve: ms(6, 7),
            effects: ms(9, 10),
            hud: if hud_timed { ms(HUD_TIMESTAMP as usize, 10) } else { 0. },
            effects_parts: {
                // (ends that were all said at once, after the last part,
                // are in the order 2, 1, 0: a part is never less than
                // nothing)
                let ends = [stamps[16], stamps[17], stamps[18]];
                let end = if hud_timed { stamps[HUD_TIMESTAMP as usize] } else { stamps[10] };
                let at = |k: usize| ends[k..].iter().copied().min().unwrap_or(end).min(end);
                let span = |a: u64, b: u64| b.saturating_sub(a) as f64 * period / 1e6;
                [span(stamps[9], at(0)), span(at(0), at(1)), span(at(1), at(2))]
            },
            setup: ms(8, 0),
            copy: ms(7, 9),
        }))
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            for qp in self.query_pools {
                gpu.device.destroy_query_pool(qp, None);
            }
            self.pipelines.destroy(gpu);
            gpu.device
                .destroy_pipeline_layout(self.pipeline_layout, None);
            gpu.device.destroy_descriptor_pool(self.dpool, None);
            gpu.device.destroy_sampler(self.history_sampler, None);
            gpu.device.destroy_sampler(self.volume_sampler, None);
            gpu.device.destroy_sampler(self.gas_smooth, None);
            gpu.device
                .destroy_descriptor_set_layout(self.dset_layout, None);
        }
        let [c0, c1] = self.color;
        let [t0, t1] = self.t_img;
        let [n0, n1] = self.t_near;
        for img in [
            c0,
            c1,
            t0,
            t1,
            n0,
            n1,
            self.cloud_volume,
            self.gas_volume,
            self.shaded,
            self.ray_color,
            self.ray_t,
            self.stamp,
            self.gbuf,
            self.gbuf_mirror,
            self.mirror_far,
            self.sheet_top,
            self.sheet_map,
            self.t_hold,
        ] {
            gpu.destroy_image(img);
        }
        for buf in [
            self.beam_buf,
            self.cloud_work,
            self.frame_ubo,
            self.lc_buf,
            self.local_buffer,
            self.req_buf,
            self.mirror_buf,
            self.pyr_buf,
            self.ray_buf,
            self.hole_args,
            self.tile_lists,
            self.stats_buf,
            self.seen_buf,
        ] {
            gpu.destroy_buffer(buf);
        }
        let [s0, s1] = self.seen_read;
        gpu.destroy_buffer(s0);
        gpu.destroy_buffer(s1);
        let [h0, h1] = self.holes;
        gpu.destroy_buffer(h0);
        gpu.destroy_buffer(h1);
        if let Some(b) = self.emission_cache { gpu.destroy_buffer(b); }
        if let Some(b) = self.materials_buf {
            gpu.destroy_buffer(b);
        }
    }
}
