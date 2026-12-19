//! Initial procedural detail and streaming capacity on the device's current heap.
use anyhow::{ensure, Result};
use voxel_engine::{
    place::VoxelBox, renderer::EMISSION_CACHE_BYTES, stream::SharedMaterials, world::World,
};
use voxel_scene::{Built, OpenOptions, Scene};

mod display;
pub(crate) use display::{run_viewer, DisplayPlan};

const TRANSIENT: u64 = 320 << 20;
const GROWTH: f64 = 1.2;
const LEAF_BYTES: u64 = 20;

fn tile_pixels(width: u32, height: u32) -> u64 {
    (u64::from(width.div_ceil(32)) * u64::from(height.div_ceil(32))).saturating_mul(1024)
}

#[derive(Clone, Copy)]
pub struct Budget {
    free: u64,
    renderer: u64,
    pixels: u64,
}

impl Budget {
    /// The old renderer is resident but the incoming scene may add its
    /// first point light. Reserve it even for a currently unlit scene.
    pub fn replacement(free: u64) -> Self {
        Self { free, pixels: 0, renderer: (192 << 20) + EMISSION_CACHE_BYTES }
    }

    pub fn new(free: u64, width: u32, height: u32) -> Self {
        // Light cache (256 MiB), requests and claims (26 MiB), sheet atlas (32 MiB),
        // queues, cloud baking (10 MiB) and body/particle buffers are
        // present even at low resolution.
        // Allow 176 bytes per tile-rounded pixel, including 86 image bytes,
        // 16 shared ray/mirror bytes, the depth pyramid, body depth,
        // presentation buffers, alignment and room to extend a live frame.
        // 1440p on the 8 GiB Vulkan device needed ~1.45 GB beyond
        // geometry before the first local light. Allow for swap images,
        // the UI, streaming uploads and transient allocator blocks here.
        // These are already resident during a scene replacement.
        let pixels = tile_pixels(width, height);
        Self {
            free,
            pixels,
            renderer: (Self::replacement(free).renderer + ((384 + 12) << 20) + TRANSIENT)
                .saturating_add(pixels.saturating_mul(176)),
        }
    }

    /// Game-owned models are installed after the world. Account for
    /// the library and its shared render targets before apportioning
    /// spare streaming space. The two instance streams are host visible.
    pub fn with_actors(mut self, actors: Option<&crate::runtime::Actors>) -> Self {
        if let Some(actors) = actors {
            let bytes = voxel_engine::crowd::resident_bytes(&actors.models, self.pixels);
            self.renderer = self.renderer.saturating_add(bytes);
        }
        self
    }

    /// A detailed *cached* root can occupy every byte before the
    /// streamer even starts. Include the overlap in the decision to
    /// use a quicker initial cut. This estimate is used for generation
    /// only. Capacity is decided against a fresh heap reading later.
    pub(crate) fn initial_cut(mut self, requested: u64) -> Self {
        self.free -= requested.min(self.available() / 3);
        self
    }

    /// A change in device pressure can invalidate the original plan.
    /// Bound retries even for sources whose cost is mostly fixed.
    pub(crate) fn retry_bias(self, world: &World, bias: f64) -> Option<f64> {
        let need = bytes(resident(world));
        let available = self.available();
        if available == 0 || need <= available || !(1.0..16.0).contains(&bias) {
            return None;
        }
        let factor = (need as f64 / available as f64).sqrt() * 1.3;
        Some((bias * factor.max(1.6)).min(16.0))
    }

    /// Leave room for the next scene to overlap this one. Only reduce
    /// speculative growth. Never displace resident geometry or take
    /// the last third of a constrained streamer's growth allowance.
    pub(crate) fn leave_for_next(self, world: &World, requested: u64) -> Self {
        self.leave_growth(resident(world), requested)
    }

    fn leave_growth(mut self, initial: [u64; 2], requested: u64) -> Self {
        let growth = self.available().saturating_sub(bytes(initial));
        let slack = requested.min(growth - growth.div_ceil(3));
        if slack > 0 {
            self.free -= slack;
            log::info!("leaving {:.2} GB of streaming growth free for scene changes", gb(slack));
        }
        self
    }

    fn available(self) -> u64 {
        self.free.saturating_sub(self.renderer)
    }

    /// The world and first swapchain are already resident. Don't deny
    /// a small window just because another monitor is too large to reserve.
    pub(crate) fn fits_frame(self) -> bool {
        self.renderer.saturating_sub(TRANSIENT) <= self.free
    }

    fn check(self, shape: [u64; 2]) -> Result<()> {
        ensure!(bytes(shape) <= self.available(),
            "initial world needs {:.2} GB for geometry, with {:.2} GB available after reserving {:.2} GB for rendering from the device's {:.2} GB free",
            gb(bytes(shape)), gb(self.available()), gb(self.renderer), gb(self.free));
        Ok(())
    }
}

fn gb(n: u64) -> f64 {
    n as f64 / 1e9
}

/// Compact before reserving the world. Use the measured payload savings
/// when projecting the amount of space other regions may need.
pub(crate) fn compact(built: &mut Built) -> SharedMaterials {
    let original = built.world.material_count;
    let shared = SharedMaterials::compact(&mut built.world, &built.trees);
    if built.world.material_count < original {
        built.room = shared_room(
            built.room,
            built.world.nodes.len() as u64,
            original as u64,
            built.world.material_count as u64,
        );
    }
    shared
}

// Sharing compresses an already generated material pool. It cannot
// compress the nodes and normals for a change of viewpoint. A detailed
// cached root with many repeated leaves can consequently run out of
// nodes sooner than its quick-start projection of the same scene.
// Spend at most the saved bytes on additional mixed leaves, up to two
// growth intervals (live and retiring). Never multiply an estimate of
// geometry which has not been generated yet.
fn shared_room(room: [f64; 2], nodes: u64, original: u64, resident: u64) -> [f64; 2] {
    let saved = original.saturating_sub(resident);
    let extra = (saved as f64 / (18 + LEAF_BYTES) as f64)
        .min(nodes as f64 * (GROWTH - 1.0) * 2.);
    let missing = (nodes as f64 + extra - room[0]).clamp(0., extra);
    [
        room[0] + missing,
        room[1] * (resident as f64 / original.max(1) as f64) + missing * LEAF_BYTES as f64,
    ]
}

/// Convert the uploaded normal words once, with room to grow up to
/// the same node limit as the GPU. The last word may include a spare
/// halfword. Streamer::from_shared sets the final length in either case.
pub(crate) fn stream_normals(packed: Vec<u32>, node_cap: u32) -> Vec<u16> {
    let values = bytemuck::cast_slice(&packed);
    let mut normals = Vec::with_capacity(values.len().max(node_cap as usize));
    normals.extend_from_slice(values);
    normals
}

fn resident(world: &World) -> [u64; 2] {
    [
        world.nodes.len() as u64,
        (world.materials_packed.len() as u64 * 4).max(4),
    ]
}

fn bytes([nodes, materials]: [u64; 2]) -> u64 {
    nodes * 16 + (nodes * 2).next_multiple_of(4) + materials
}

/// Budget for a finer streaming cut using the same surface-area estimate
/// as a quick-start build. Keep the original cache key, resident tree,
/// and generation angle until the viewer knows its size.
pub(crate) fn room_at_height(
    world: &World,
    room: [f64; 2],
    built: u32,
    target: u32,
) -> [f64; 2] {
    projected(resident(world), room, built, target)
}

fn projected(initial: [u64; 2], room: [f64; 2], built: u32, target: u32) -> [f64; 2] {
    if target <= built {
        return room;
    }
    let scale = (f64::from(target) / f64::from(built.max(1))).powf(1.85);
    // Preserve the terrain's provision for dense leaves in unexplored
    // regions. Where the build already covers the estimated nodes, its
    // actual material density helps avoid starving the node pool. At most
    // spend the extra growth margin: growth() still requests at least the
    // full scaled material estimate, even for a sparse initial sample.
    let unseen = (room[0] - initial[0] as f64).max(0.);
    let materials = initial[1] as f64 + unseen * LEAF_BYTES as f64;
    let scaled = (materials.min(room[1]) * scale).max(room[1]);
    [room[0] * scale, scaled.max(room[1] * scale / GROWTH)]
}

/// Use both native and far procedural roots at the original reach. Changing
/// the initial generation angle never changes the live sources, voxel scale,
/// authored invalidations, or the streamer's target generation angle.
pub fn streamed(
    scene: &Scene,
    opt: &OpenOptions,
    device_budget: impl Fn() -> Option<Budget>,
) -> Result<(Built, Vec<VoxelBox>, SharedMaterials)> {
    let Some(budget) = device_budget() else {
        let (mut built, boxes) = scene.build_streamed_voxels(opt)?;
        let shared = compact(&mut built);
        return Ok((built, boxes, shared));
    };
    let (cached, complete) = scene.cached_geometry(opt);
    let mut oversized = bytes(cached);
    let bias = opt.quick.unwrap_or(4.0);
    // Cached bytes describe the unshared pool on disk. Before dropping
    // a full-detail root, try its resident size with duplicate material
    // payloads removed. Skip inflating it when the nodes alone cannot fit.
    if bytes([cached[0], 0]) <= budget.available() {
        let (mut built, boxes) = scene.build_streamed_voxels(opt)?;
        let full_estimate = bytes(built.room.map(|n| n.min(u32::MAX as f64) as u64));
        let shared = compact(&mut built);
        let now = device_budget().unwrap_or(budget);
        oversized = bytes(resident(&built.world));
        if oversized <= now.available() {
            if !built.deferred.is_empty() && full_estimate > now.available() {
                log::info!("quick startup: estimated full geometry exceeds the {:.2} GB streaming budget; skipping the background full-cache build", gb(now.available()));
                built.deferred.clear();
            }
            return Ok((built, boxes, shared));
        }
    }

    ensure!(
        opt.gen_angle > 0.0 && bias.is_finite() && bias > 1.0,
        "full geometry exceeds the device budget and this generation angle cannot be coarsened"
    );
    let mut factor = bias;
    loop {
        let now = device_budget().unwrap_or(budget);
        ensure!(
            now.available() > 0,
            "device has {:.2} GB free; rendering reserves {:.2} GB before any geometry",
            gb(now.free),
            gb(now.renderer)
        );
        log::warn!("interactive memory budget: {:.2} GB initial geometry exceeds {:.2} GB available ({:.2} GB free, {:.2} GB reserved for rendering); using a {factor:.1}x coarser initial generation cut at the same world reach",
            gb(oversized), gb(now.available()), gb(now.free), gb(now.renderer));
        let mut coarse = OpenOptions {
            cache_dir: opt.cache_dir.clone(),
            gen_angle: opt.gen_angle * factor,
            quick: None,
        };
        // A second coarser attempt must not evict the full cache from its
        // two-slot retention policy. Reuse an existing ordinary quick root,
        // but publish new pressure-only roots in their own bounded cache.
        if !scene.cached_geometry(&coarse).1 {
            coarse.cache_dir.push(".stream-start");
        }
        let (mut built, boxes) = scene.build_streamed_voxels(&coarse)?;
        // Estimate at the original density, then apply the observed
        // reduction once to both the initial tree and its projection.
        let growth = factor.powf(1.85) * 1.05;
        for (room, known) in built.room.iter_mut().zip(cached) {
            *room = if complete {
                known as f64
            } else {
                (*room * growth).max(known as f64)
            };
        }
        let shared = compact(&mut built);
        let retained = bytes(resident(&built.world));
        let now = device_budget().unwrap_or(budget);
        if retained <= now.available() {
            log::info!("budgeted startup: resident geometry {:.2} GB; streamer targets the original detail within {:.2} GB", gb(retained), gb(now.available()));
            return Ok((built, boxes, shared));
        }
        // On some scenes permanent prefab tables already fill the heap.
        // Stop once even a radically coarser original cut cannot fit.
        if coarse.gen_angle >= 4.0 {
            now.check(resident(&built.world))?;
        }
        oversized = retained;
        factor *= 2.0;
    }
}

/// Preserve initial node and material allocations independently, then
/// distribute the remaining bytes between their requested growth.
pub fn capacities(
    world: &World,
    room: [f64; 2],
    budget: Option<Budget>,
    adaptive: bool,
    max_storage_range: u32,
) -> Result<[u32; 2]> {
    fit(resident(world), room, budget, adaptive, max_storage_range)
}

fn fit(
    initial: [u64; 2],
    room: [f64; 2],
    budget: Option<Budget>,
    adaptive: bool,
    max_storage_range: u32,
) -> Result<[u32; 2]> {
    const LIMIT: u64 = u32::MAX as u64 - 63;
    ensure!(
        initial[0] <= LIMIT && initial[1] <= LIMIT,
        "initial geometry exceeds 32-bit GPU addressing"
    );
    let range = LIMIT.min(u64::from(max_storage_range));
    ensure!(
        initial[0] * 16 <= range && initial[1] <= range,
        "resident tree exceeds the device storage-buffer range ({range} bytes)"
    );
    let mut caps = growth(initial, room, range);
    if let Some(budget) = budget {
        if !adaptive {
            // An explicit full start may already consume the entire
            // geometry budget. Borrow at most two blocks of the renderer
            // allowance so one mixed replacement can land before retiring
            // its old payload, including alignment. Respect the physical
            // heap and individual storage limits even in this case.
            let progress = [caps[0].min(initial[0] + 128), caps[1].min(initial[1] + 8192)];
            if bytes(progress) > budget.available() && bytes(progress) <= budget.free {
                log::warn!("requested geometry is {:.2} GB; the driver reports {:.2} GB free with {:.2} GB reserved for rendering; attempting the full initial allocation with minimal streaming capacity", gb(bytes(initial)), gb(budget.free), gb(budget.renderer));
                return Ok(progress.map(|n| n as u32));
            }
            if bytes(initial) > budget.available() {
                log::warn!("requested geometry alone needs {:.2} GB; only {:.2} GB free", gb(bytes(initial)), gb(budget.free));
                return Ok(initial.map(|n| n as u32));
            }
        }
        budget.check(initial)?;
        let request = bytes(caps);
        if request > budget.available() {
            let growth = budget.available() - bytes(initial);
            let total = request - bytes(initial);
            for (cap, base) in caps.iter_mut().zip(initial) {
                *cap = base
                    + (u128::from(*cap - base) * u128::from(growth) / u128::from(total)) as u64;
            }
            caps[1] &= !3;
            // Normal allocation rounds to a word; growing an even node
            // count to an odd count can consume two extra bytes.
            if bytes(caps) > budget.available() {
                caps[0] -= 1;
            }
            log::warn!("streaming capacity: {:.2} GB of {:.2} GB requested, {:.2} GB resident, {:.2} GB reserved for rendering",
                gb(bytes(caps)), gb(request), gb(bytes(initial)), gb(budget.renderer));
        }
    }
    Ok(caps.map(|n| n as u32))
}

fn growth(initial: [u64; 2], room: [f64; 2], range: u64) -> [u64; 2] {
    let nodes = ((room[0] * GROWTH) as u64)
        .saturating_add(2 << 20)
        .clamp(initial[0], range / 16);
    let usual = ((room[1] * GROWTH) as u64).saturating_add(32 << 20);
    // A high build anchor contains mostly inner nodes. Descending into
    // a forest adds dense leaves (about 18 material bytes per new node
    // on Switchback), even when the resident average is below ten.
    // Preserve the normal budget for sparse worlds. On devices that
    // have the space, cover 20 bytes per new node plus allocator slack.
    let full_nodes = (room[0] as u64).max(initial[0]);
    let leaves = (room[1] as u64)
        .max(initial[1])
        .saturating_add(nodes.saturating_sub(full_nodes) * LEAF_BYTES)
        .saturating_add(8 << 20);
    let materials = usual
        .max(leaves)
        .clamp(initial[1], range & !3)
        .next_multiple_of(4);
    [nodes, materials]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_scene::{Overrides, Project, Registry};

    #[test]
    fn uploaded_normals_fit_the_streaming_limit_without_another_allocation() {
        let packed = vec![0x1234_5678, 0x9abc_0000];
        for limit in [3, 4, 101] {
            let mut normals = stream_normals(packed.clone(), limit);
            let mut expected = bytemuck::cast_slice::<_, u16>(&packed).to_vec();
            let ptr = normals.as_ptr();
            normals.resize(limit as usize, 0);
            expected.resize(limit as usize, 0);
            assert_eq!(normals, expected);
            assert_eq!(normals.as_ptr(), ptr);
        }
    }

    #[test]
    fn shared_scene_reserves_only_incremental_draw_costs() {
        // The first visit occupies 1.35 GB and asks for 4.32 GB.
        // Without overlap space, 0.53 GB was left for a 0.48 GB map.
        let startup = Budget { free: 5_180_000_000, renderer: 2_040_000_000, pixels: 0 };
        let street = [52_000_000, 414_000_000];
        let chart = [20_000_000, 120_000_000];
        let reserved = 768 << 20;
        let cached = [119_370_000, 828_200_000];
        assert!(startup.check(cached).is_ok());
        assert!(startup.initial_cut(reserved).check(cached).is_err());
        assert!(startup.initial_cut(reserved).check(street).is_ok());
        assert_eq!(startup.initial_cut(0).available(), startup.available());
        let grant = startup.leave_growth(street, reserved);
        let large = [146_000_000., 1_566_000_000.];
        let caps = fit(street, large, Some(grant), true, u32::MAX).unwrap().map(u64::from);
        assert!(bytes(caps) + reserved <= startup.available());
        assert!(caps[0] > street[0] && caps[1] > street[1]);
        let remaining = 530_000_000 + startup.available() - bytes(caps);
        let fresh = Budget::new(remaining, 2560, 1440);
        assert!(fresh.check(chart).is_err());
        let reuse = Budget::replacement(remaining);
        let next = fit(chart, large, Some(reuse), true, u32::MAX).unwrap();
        assert!(bytes(next.map(u64::from)) <= reuse.available());
        assert!(Budget::replacement(530_000_000).check(chart).is_err());
        assert!(Budget::replacement(remaining - bytes(next.map(u64::from)) + bytes(caps)).check(street).is_ok());
        let tight = Budget { free: bytes(street) + 3000, renderer: 0, pixels: 0 };
        assert_eq!(tight.leave_growth(street, u64::MAX).available(), bytes(street) + 1000);
        assert_eq!(tight.leave_growth(street, 0).available(), tight.available());
    }

    #[test]
    fn first_lamp_fits_after_launch_or_scene_replacement() {
        // A 1440p visit with the renderer, compositor and crowded street
        // in flight occupied 1.45 GB before binding its first lamp.
        let free = 5312 << 20;
        let b = Budget::new(free, 2560, 1440);
        assert!(b.available() >= 3_500_000_000);
        assert!(b.available() + 1_450_000_000 + EMISSION_CACHE_BYTES <= free);
        assert!(Budget::replacement(free).available() + (192 << 20) + EMISSION_CACHE_BYTES <= free);
        assert_eq!(Budget::new(1, u32::MAX, u32::MAX).available(), 0);
    }

    #[test]
    fn sharing_a_cached_root_keeps_enough_nodes_to_turn_around() {
        let initial = [17_045_920, 19_800_000];
        let raw = 234_956_759;
        let room = [initial[0] as f64, raw as f64];
        let projected = shared_room(room, initial[0], raw, initial[1]);
        assert!(projected[0] > room[0]);
        assert!(bytes(projected.map(|n| n as u64)) <= bytes([initial[0], raw]));
        let caps = growth(initial, projected, 2 << 30);
        // Measured peaks while turning at eye height, including the
        // small pool of leaves waiting for their last draw to retire.
        assert!(caps[0] >= 28_100_000 && caps[1] >= 185_000_000);
        let quick = shared_room(room, 1_290_000, 14_700_000, 14_000_000);
        assert_eq!(quick[0], room[0]);
    }

    #[test]
    fn descending_from_a_sparse_view_reserves_materials_for_dense_leaves() {
        let loaded = [96_019_443, 907_000_000];
        let caps = growth(loaded, loaded.map(|n| n as f64), 2 << 30);
        assert!(caps[0] > 107_000_000);
        assert!(caps[1] > 1_200_000_000);
        assert!(caps[1] - loaded[1] >= (caps[0] - loaded[0]) * 20);
        let capped = growth(loaded, loaded.map(|n| n as f64), 1_600_000_000);
        assert!(capped[0] * 16 <= 1_600_000_000 && capped[1] <= 1_600_000_000);
        assert!(capped[0] >= loaded[0] && capped[1] >= loaded[1]);
    }

    #[test]
    fn capacity_keeps_both_initial_arrays_and_fits_every_intermediate_budget() {
        let world = World {
            material_pairs: false,
            nodes: vec![
                voxel_engine::world::GpuNode {
                    mask: [0; 2],
                    base: 0,
                    meta: 0
                };
                3
            ],
            materials_packed: vec![0; 257],
            normals_packed: vec![0; 2],
            material_count: 1027,
            root_size_vox: 64,
            prefabs: None,
        };
        let initial = resident(&world);
        let room = [3600., 1100.];
        let wanted = capacities(&world, room, None, true, u32::MAX).unwrap();
        let budget = |free| Budget { free, renderer: 0, pixels: 0 };
        assert!(capacities(&world, room, Some(budget(bytes(initial) - 1)), true, u32::MAX).is_err());
        assert_eq!(
            capacities(&world, room, Some(budget(1)), false, u32::MAX)
                .unwrap()
                .map(u64::from),
            initial
        );
        for available in [bytes(initial) - 1, bytes(initial), bytes(initial) + 1] {
            let reserved = 192 << 20;
            let tight = Budget { free: reserved + available, renderer: reserved, pixels: 0 };
            assert_eq!(
                capacities(&world, room, Some(tight), false, u32::MAX).unwrap().map(u64::from),
                [initial[0] + 128, initial[1] + 8192]
            );
        }
        assert_eq!(
            capacities(&world, room, Some(budget(u64::MAX)), true, u32::MAX).unwrap(),
            wanted
        );
        for extra in 0..800 {
            let have = bytes(initial) + extra;
            let cap = capacities(&world, room, Some(budget(have)), true, u32::MAX)
                .unwrap()
                .map(u64::from);
            assert!(cap[0] >= initial[0] && cap[1] >= initial[1] && cap[1] % 4 == 0);
            assert!(bytes(cap) <= have);
        }
    }

    #[test]
    fn cached_full_and_budgeted_starts_keep_both_windows_edits_and_models() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let scene = Scene::read(
            &project.scene("yard-import"),
            &Registry::core(),
            &Overrides::default(),
        )?;
        let path =
            std::env::temp_dir().join(format!("longvoxel-start-budget-{}", std::process::id()));
        let options = |gen_angle, quick| OpenOptions {
            gen_angle,
            quick,
            cache_dir: path.clone(),
        };
        let angle = 0.005;
        let (full, authored) = scene.build_streamed_voxels(&options(angle, None))?;
        assert!(!authored.is_empty());
        let full_bytes = bytes(resident(&full.world));
        let opt = options(angle, Some(4.));
        assert_eq!(bytes(scene.cached_geometry(&opt).0), full_bytes);
        let (coarse, _) = scene.build_streamed_voxels(&options(angle * 4., None))?;
        let coarse_bytes = bytes(resident(&coarse.world));
        assert!(coarse_bytes < full_bytes);
        let open = |free| streamed(&scene, &opt, || Some(Budget { free, renderer: 0, pixels: 0 }));
        let (normal, _, _) = open(full_bytes)?;
        assert_eq!(normal.world.nodes.len(), full.world.nodes.len());
        // The yard has long runs of identical material blocks. Its disk
        // size exceeds the budget below, but its complete tree still fits.
        let packed_bytes = bytes(resident(&normal.world));
        assert!(coarse_bytes < packed_bytes && packed_bytes < full_bytes);
        let (exact, exact_boxes, _) = open(packed_bytes)?;
        assert_eq!(exact.world.nodes.len(), full.world.nodes.len());
        assert_eq!(bytes(resident(&exact.world)), packed_bytes);
        assert_eq!(exact_boxes, authored);
        let (limited, boxes, _) = open(packed_bytes - 1)?;
        assert_eq!(bytes(resident(&limited.world)), coarse_bytes);
        assert_eq!(limited.info.corners, full.info.corners);
        assert_eq!(limited.info.far_size, full.info.far_size);
        assert_eq!(limited.info.root_size_vox, full.info.root_size_vox);
        assert_eq!(boxes, authored);
        assert!(limited.deferred.is_empty());
        assert_eq!(limited.trees.len(), 2);
        // The full-detail sources retain both the arch and the authored pit
        // even while the initial GPU roots and their memory usage differ.
        for (a, b) in limited.trees.iter().zip(&full.trees) {
            for at in [[511.125, 32.375, 506.625], [512., 31.75, 512.]] {
                let cell: [i64; 3] = std::array::from_fn(|i| {
                    (at[i] * a.units_per_m + a.offset[i]).floor() as i64 + a.corner[i]
                });
                let lo = cell.map(|n| n.div_euclid(4) * 4);
                let sample = |tree: &voxel_engine::stream::TreeDesc| {
                    let mut materials = [0; 64];
                    let mask = tree
                        .source
                        .sample_block(lo, 1, &mut materials, &mut [0.; 3]);
                    (mask, materials)
                };
                assert_eq!(sample(a), sample(b));
            }
        }
        assert!(open(1).is_err());
        assert!(scene.cached_geometry(&opt).1);
        assert_eq!(bytes(scene.cached_geometry(&opt).0), full_bytes);
        std::fs::remove_dir_all(path)?;
        Ok(())
    }
}
