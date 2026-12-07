//! Built-in test-scene content: procedural alpine terrain (Swiss-style
//! geology). This is *content*, not engine core — it exists so the engine has
//! a maximal stress scene, and doubles as the reference VoxelSource impl.

use crate::material::MaterialRegistry;
use crate::noise::{fbm, grad2, make_octaves, ridged, Octave};
use crate::source::{RegionClass, VoxelSource};
use crate::VOXEL_SIZE_M;

pub mod mat {
    pub const GRASS: u8 = 1;
    pub const DIRT: u8 = 2;
    pub const STONE: u8 = 3;
    pub const SNOW: u8 = 4;
    pub const SAND: u8 = 5;
    pub const WATER: u8 = 6;
    pub const ROCK: u8 = 7;
    pub const MEADOW: u8 = 8;
    pub const SCREE: u8 = 9;
    pub const BARK: u8 = 10;
    pub const LEAF: u8 = 11;
    pub const LEAF_DARK: u8 = 12;
    pub const LEAF_TIP: u8 = 13;
    pub const LARCH: u8 = 14;
    pub const LARCH_TIP: u8 = 15;
    pub const LITTER: u8 = 16;
    pub const MOSS: u8 = 17;
    pub const FLOWER_YELLOW: u8 = 18;
    pub const FLOWER_WHITE: u8 = 19;
    pub const FLOWER_VIOLET: u8 = 20;
    pub const GRASS_DRY: u8 = 21;
    pub const PINE: u8 = 22;
    pub const PINE_TIP: u8 = 23;
}

/// The alpine scene's material table (linear albedo).
pub fn materials() -> MaterialRegistry {
    use crate::material::Material as M;
    let mut r = MaterialRegistry::new();
    r.set(mat::GRASS, "grass", M::foliage([0.105, 0.175, 0.045], 0.30, 0.35));
    r.set(mat::DIRT, "dirt", M::solid([0.160, 0.110, 0.070], 0.22, 0.20));
    r.set(mat::STONE, "stone", M::solid([0.220, 0.220, 0.230], 0.16, 0.20));
    r.set(mat::SNOW, "snow", M::solid([0.860, 0.890, 0.940], 0.03, 0.05));
    r.set(mat::SAND, "sand", M::solid([0.450, 0.400, 0.280], 0.12, 0.15));
    r.set(mat::WATER, "water", M::solid([0.060, 0.160, 0.320], 0.0, 0.0));
    r.set(mat::ROCK, "rock", M::solid([0.265, 0.250, 0.235], 0.22, 0.30));
    r.set(mat::MEADOW, "meadow", M::foliage([0.150, 0.200, 0.060], 0.28, 0.40));
    r.set(mat::SCREE, "scree", M::solid([0.330, 0.310, 0.290], 0.28, 0.25));
    r.set(mat::BARK, "bark", M::hard([0.130, 0.090, 0.060], 0.35, 0.10));
    r.set(mat::LEAF, "spruce", M::foliage([0.034, 0.082, 0.034], 0.40, 0.25));
    r.set(mat::LEAF_DARK, "spruce-inner", M::foliage([0.020, 0.050, 0.024], 0.40, 0.25));
    r.set(mat::LEAF_TIP, "spruce-tip", M::foliage([0.066, 0.140, 0.044], 0.35, 0.25));
    r.set(mat::LARCH, "larch", M::foliage([0.095, 0.160, 0.038], 0.35, 0.25));
    r.set(mat::LARCH_TIP, "larch-tip", M::foliage([0.170, 0.240, 0.050], 0.30, 0.25));
    r.set(mat::LITTER, "needle-litter", M::solid([0.185, 0.120, 0.062], 0.30, 0.25));
    r.set(mat::MOSS, "moss", M::foliage([0.085, 0.150, 0.036], 0.30, 0.20));
    r.set(mat::FLOWER_YELLOW, "flower-yellow", M::foliage([0.780, 0.560, 0.050], 0.10, 0.0));
    r.set(mat::FLOWER_WHITE, "flower-white", M::foliage([0.850, 0.850, 0.800], 0.08, 0.0));
    r.set(mat::FLOWER_VIOLET, "flower-violet", M::foliage([0.340, 0.150, 0.560], 0.12, 0.0));
    r.set(mat::GRASS_DRY, "grass-dry", M::foliage([0.290, 0.260, 0.105], 0.25, 0.20));
    r.set(mat::PINE, "arolla", M::foliage([0.028, 0.076, 0.048], 0.40, 0.25));
    r.set(mat::PINE_TIP, "arolla-tip", M::foliage([0.055, 0.125, 0.070], 0.35, 0.25));
    r
}

/// Trees never exceed this height above ground (classify margin).
const TREE_H_MAX: f64 = 24.0;
/// Jittered placement grid pitch in meters.
const TREE_GRID_M: f64 = 6.0;
/// Trees are only resolved as geometry at cells this fine or finer;
/// beyond that, forests tint the terrain surface instead.
const TREE_GEOM_MAX_CELL_M: f64 = 2.0;
/// Regions up to this size only ever sample trees as geometry
/// (cells <= TREE_GEOM_MAX_CELL_M), so classify can test tree instances.
const TREE_CLASSIFY_MAX_M: f64 = 8.0;
/// Widest a tree reaches from its axis (crown radius * lobe gain).
const TREE_PAD_M: f64 = 5.4;
/// Columns this wide or wider no longer enumerate trees for the far-field
/// canopy; they use the stand's statistics instead.
const CANOPY_STAT_CELL_M: f64 = 8.0;
/// Headroom above the terrain bound that any canopy representation can
/// reach (tallest tree plus the slope allowance of the canopy columns).
const VEG_TOP_M: f64 = TREE_H_MAX + 6.0;
/// Terrain is a watertight shell this many cells thick, not a solid mass:
/// nothing can see below it, and the buried cells were most of the tree.
const SHELL_CELLS: f64 = 3.0;
/// Conservative: forests only exist below this absolute altitude
/// (max snow line 2830 - 650 treeline offset + jitter headroom).
const FOREST_MAX_ALT_M: f64 = 2320.0;

fn hash2i(x: i64, z: i64, seed: u64) -> u64 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x165667B19E3779F9);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

fn hashf(h: u64) -> f64 {
    (h >> 11) as f64 / (1u64 << 53) as f64
}

const SPRUCE: u8 = 0;
const LARCH_K: u8 = 1;
const AROLLA: u8 = 2;

/// Per-species shape: (crown fullness, tier depth, lobe sectors).
/// Fullness 0 is a straight cone, 1 a dome; tier depth is how far each
/// branch tier narrows before the next one flares out again.
fn species(kind: u8) -> (f64, f64, f64) {
    match kind {
        LARCH_K => (0.0, 0.62, 6.0),
        AROLLA => (0.9, 0.40, 5.0),
        _ => (0.25, 0.50, 7.0),
    }
}

#[derive(Clone, Copy)]
struct Tree {
    x: f64,
    z: f64,
    /// Base of the trunk (slightly below the surface).
    ground: f64,
    h: f64,
    /// Envelope radius where the crown starts.
    crown_r: f64,
    /// Height above `ground` where the crown starts.
    crown_base: f64,
    /// Vertical pitch of the branch tiers.
    tier_h: f64,
    trunk_r: f64,
    kind: u8,
    seed: u64,
}

impl Tree {
    const NONE: Tree = Tree {
        x: 0.0,
        z: 0.0,
        ground: 0.0,
        h: 0.0,
        crown_r: 0.0,
        crown_base: 0.0,
        tier_h: 1.0,
        trunk_r: 0.0,
        kind: 0,
        seed: 0,
    };

    /// Crown envelope radius at height `dy` above the base (dy >= crown_base).
    #[inline]
    fn envelope(&self, dy: f64) -> f64 {
        let frac = ((dy - self.crown_base) / (self.h - self.crown_base)).clamp(0.0, 1.0);
        // (1 - f)(1 + k f): decreasing in f for k <= 1, so the envelope is
        // widest at the lowest height of any range
        self.crown_r * (1.0 - frac) * (1.0 + species(self.kind).0 * frac) + 0.10
    }

    /// Conservative: could any cell center inside this box belong to the
    /// tree, at any sampling cell up to `max_cell_m`? Mirrors
    /// `tree_cell_mat` (tapered trunk, lobed tiers inside the envelope).
    #[allow(clippy::too_many_arguments)]
    fn may_touch(
        &self,
        x0: f64,
        x1: f64,
        y0: f64,
        y1: f64,
        z0: f64,
        z1: f64,
        max_cell_m: f64,
    ) -> bool {
        let lo = y0.max(self.ground);
        let hi = y1.min(self.ground + self.h);
        if lo > hi {
            return false;
        }
        let dx = (x0 - self.x).max(self.x - x1).max(0.0);
        let dz = (z0 - self.z).max(self.z - z1).max(0.0);
        let d2 = dx * dx + dz * dz;
        // trunk runs the full height, widest (and LOD-widened) at the bottom
        let mut r = self.trunk_r.max(if lo - self.ground < self.crown_base {
            0.55 * max_cell_m
        } else {
            0.0
        });
        if hi - self.ground >= self.crown_base {
            // envelope is widest at the lowest crown height in range;
            // lobes reach 1.2x the envelope
            let dy = (lo - self.ground).max(self.crown_base);
            r = r.max(self.envelope(dy) * 1.2);
        }
        d2 <= r * r
    }
}

// Thread-local direct-mapped memo tables. The 64-tree build re-visits the
// same columns at every y level and siblings share samples, with reuse
// distances of a few thousand entries - a small overwrite-on-collision
// table catches nearly all of it without hashing or allocation costs.
const HCACHE_BITS: u32 = 17;
const TCACHE_BITS: u32 = 13;

#[derive(Clone, Copy)]
struct HEntry {
    x: u64,
    z: u64,
    tag: u64,
    v: (f64, f64),
}

#[derive(Clone, Copy)]
struct TEntry {
    gx: i64,
    gz: i64,
    tag: u64,
    tree: Option<Tree>,
}

/// Forest over one block of far-field columns (see `canopy_for_block`).
struct Canopy {
    /// Height of a statistical canopy slab above the ground, 0 = none.
    slab: f64,
    coverage: f64,
    /// Individual trees as (x, z, reach, height) when columns are fine
    /// enough to tell them apart.
    trees: [(f64, f64, f64, f64); 40],
    n: usize,
}

impl Canopy {
    /// Canopy height above `base` for a column footprint, and its coverage.
    fn over(&self, x0: f64, z0: f64, x1: f64, z1: f64, slope: f64) -> (f64, f64) {
        if self.slab > 0.0 {
            return (self.slab + slope * TREE_PAD_M + 0.3, self.coverage);
        }
        let mut up: f64 = 0.0;
        for &(tx, tz, rad, h) in &self.trees[..self.n] {
            let dx = (x0 - tx).max(tx - x1).max(0.0);
            let dz = (z0 - tz).max(tz - z1).max(0.0);
            if dx * dx + dz * dz <= rad * rad {
                up = up.max(h + slope * rad + 0.3);
            }
        }
        (up, if up > 0.0 { 1.0 } else { 0.0 })
    }
}

#[derive(Clone, Copy)]
struct Roll {
    present: bool,
    h: f64,
    hsh: u64,
}

#[derive(Clone, Copy)]
struct REntry {
    gx: i64,
    gz: i64,
    tag: u64,
    roll: Roll,
}

const RCACHE_BITS: u32 = 15;

thread_local! {
    static RCACHE: std::cell::RefCell<Vec<REntry>> = const { std::cell::RefCell::new(Vec::new()) };
    static HCACHE: std::cell::RefCell<Vec<HEntry>> = const { std::cell::RefCell::new(Vec::new()) };
    static LTILES: std::cell::RefCell<Vec<LEntry>> = const { std::cell::RefCell::new(Vec::new()) };
    static TCACHE: std::cell::RefCell<Vec<TEntry>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Catmull-Rom through p1 and p2 at parameter t.
#[inline]
fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
    let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c = -0.5 * p0 + 0.5 * p2;
    ((a * t + b) * t + c) * t + p1
}

fn mix3(a: u64, b: u64, c: u64) -> u64 {
    let mut k = a.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b.rotate_left(32).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ c;
    k ^= k >> 32;
    k = k.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    k ^ (k >> 32)
}

/// Spacing of the fine height lattice, meters: the centres of 4-voxel
/// cells. The terrain's shortest wavelength is about 1.5 m (the 2.56 m
/// detail octave under the strongest domain warp), so sampling it per
/// 6.25 cm voxel column evaluates ~28 noise octaves 256 times a square
/// meter for a surface that 16 samples describe to within a millimetre
/// (a voxel at worst, where the knife-edge crest of a ridged octave is
/// rounded). Below this spacing the terrain *is* the Catmull-Rom surface
/// through the lattice: exact at lattice points (so 25 cm cells and
/// voxels agree there), smooth between, and the same for every thread
/// that asks.
const LAT_M: f64 = 0.25;
/// Lattice points per tile side (a tile covers 8 m x 8 m).
const TILE: i64 = 32;
/// Stored span: one extra point before and two after, so any point inside
/// the tile interpolates without touching a neighbour.
const TILE_SPAN: usize = TILE as usize + 3;
/// Tiles kept per shard before the shard starts over (64 shards; a tile
/// is 4.9 KB, so this is at most ~150 MB of recomputable data).
const TILE_SHARD_CAP: usize = 480;

struct HTile {
    h: Box<[f32]>,
}

/// Shared store of height tiles. Columns are revisited by every block
/// stacked above them and by every thread generating nearby blocks; the
/// tile is computed once.
struct HeightLattice {
    id: u64,
    shards: Vec<std::sync::Mutex<std::collections::HashMap<(i64, i64), std::sync::Arc<HTile>>>>,
}

impl HeightLattice {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            shards: (0..64).map(|_| Default::default()).collect(),
        }
    }
}

const LTILE_BITS: u32 = 7;

struct LEntry {
    id: u64,
    tx: i64,
    tz: i64,
    tile: Option<std::sync::Arc<HTile>>,
}

pub struct AlpineSource {
    seed: u64,
    voxel_m: f64,
    /// Added to voxel-lattice positions to map them into world-sample
    /// coordinates (far tree is offset so both trees sample one world).
    off_m: (f64, f64),
    /// World-coordinate xz rectangle whose content this source skips
    /// (the near tree owns it): x0, z0, x1, z1.
    carve: Option<[f64; 4]>,
    base_octs: Vec<Octave>,     // continental swell
    mountain_octs: Vec<Octave>, // ridged ranges
    detail_octs: Vec<Octave>,   // fine surface detail
    warp_octs: Vec<Octave>,     // domain warp field
    mask_wavelength: f64,
    lattice: std::sync::Arc<HeightLattice>,
}

impl AlpineSource {
    pub fn new(seed: u64) -> Self {
        Self::with_voxel_size(seed, VOXEL_SIZE_M as f64)
    }

    /// Same terrain sampled on a coarser voxel lattice (far-field tree).
    pub fn with_voxel_size(seed: u64, voxel_m: f64) -> Self {
        Self {
            seed,
            voxel_m,
            off_m: (0.0, 0.0),
            carve: None,
            base_octs: make_octaves(45_000.0, 520.0, 4, 2.1, 0.55),
            mountain_octs: make_octaves(12_000.0, 2250.0, 11, 2.05, 0.50),
            detail_octs: make_octaves(60.0, 5.0, 5, 2.2, 0.5),
            warp_octs: make_octaves(4_000.0, 450.0, 3, 2.0, 0.5),
            mask_wavelength: 30_000.0,
            lattice: std::sync::Arc::new(HeightLattice::new()),
        }
    }

    pub fn with_origin_offset(mut self, dx_m: f64, dz_m: f64) -> Self {
        self.off_m = (dx_m, dz_m);
        self
    }

    pub fn with_carve(mut self, aabb: [f64; 4]) -> Self {
        self.carve = Some(aabb);
        self
    }

    /// Terrain height in meters. `step_m` is the sampling resolution hint —
    /// octaves finer than it are skipped. Returns (height, skipped_amp).
    /// Thread-locally memoized on the exact sample point.
    pub fn height_m(&self, x: f64, z: f64, step_m: f64) -> (f64, f64) {
        if step_m <= LAT_M {
            // every octave is resolved at the lattice spacing
            return (self.height_fine(x, z), 0.0);
        }
        self.height_analytic(x, z, step_m)
    }

    /// The fine terrain surface: Catmull-Rom through the height lattice.
    fn height_fine(&self, x: f64, z: f64) -> f64 {
        let (u, w) = (x / LAT_M - 0.5, z / LAT_M - 0.5);
        let (fu, fw) = (u.floor(), w.floor());
        let (i, j) = (fu as i64, fw as i64);
        let (tx, tz) = (i.div_euclid(TILE), j.div_euclid(TILE));
        let (lx, lz) = ((i - tx * TILE) as usize, (j - tz * TILE) as usize);
        let (a, b) = ((u - fu) as f32, (w - fw) as f32);
        self.with_tile(tx, tz, |t| {
            // stored index 0 is lattice point -1 of the tile
            let row = |r: usize| -> f32 {
                let o = (lz + r) * TILE_SPAN + lx;
                if a == 0.0 {
                    t[o + 1]
                } else {
                    cubic(t[o], t[o + 1], t[o + 2], t[o + 3], a)
                }
            };
            if b == 0.0 {
                row(1) as f64
            } else {
                cubic(row(0), row(1), row(2), row(3), b) as f64
            }
        })
    }

    /// Run `f` on the height tile (tx, tz), computing it if nobody has.
    fn with_tile<R>(&self, tx: i64, tz: i64, f: impl FnOnce(&[f32]) -> R) -> R {
        let id = self.lattice.id;
        let slot = (mix3(tx as u64, tz as u64, id) >> (64 - LTILE_BITS)) as usize;
        // this thread's recent tiles: no lock, no reference counting
        let local = LTILES.with(|c| {
            let c = c.borrow();
            match c.get(slot) {
                Some(e) if e.id == id && e.tx == tx && e.tz == tz => e.tile.clone(),
                _ => None,
            }
        });
        let tile = match local {
            Some(t) => t,
            None => {
                let shard = &self.lattice.shards[(mix3(tz as u64, tx as u64, 7) >> 58) as usize];
                let found = shard.lock().unwrap().get(&(tx, tz)).cloned();
                let t = match found {
                    Some(t) => t,
                    None => {
                        // computed outside the lock; if two threads race,
                        // both get the same numbers
                        let t = std::sync::Arc::new(self.compute_tile(tx, tz));
                        let mut m = shard.lock().unwrap();
                        if m.len() >= TILE_SHARD_CAP {
                            m.clear();
                        }
                        m.entry((tx, tz)).or_insert(t).clone()
                    }
                };
                LTILES.with(|c| {
                    let mut c = c.borrow_mut();
                    if c.is_empty() {
                        c.resize_with(1 << LTILE_BITS, || LEntry {
                            id: 0,
                            tx: 0,
                            tz: 0,
                            tile: None,
                        });
                    }
                    c[slot] = LEntry {
                        id,
                        tx,
                        tz,
                        tile: Some(t.clone()),
                    };
                });
                t
            }
        };
        f(&tile.h)
    }

    fn compute_tile(&self, tx: i64, tz: i64) -> HTile {
        let mut h = vec![0f32; TILE_SPAN * TILE_SPAN].into_boxed_slice();
        for r in 0..TILE_SPAN {
            let z = ((tz * TILE + r as i64 - 1) as f64 + 0.5) * LAT_M;
            for c in 0..TILE_SPAN {
                let x = ((tx * TILE + c as i64 - 1) as f64 + 0.5) * LAT_M;
                h[r * TILE_SPAN + c] = self.height_uncached(x, z, LAT_M).0 as f32;
            }
        }
        HTile { h }
    }

    /// The terrain function itself at one point, octaves finer than
    /// `step_m` skipped. Thread-locally memoized on the exact sample point.
    fn height_analytic(&self, x: f64, z: f64, step_m: f64) -> (f64, f64) {
        let (xb, zb) = (x.to_bits(), z.to_bits());
        let tag = step_m.to_bits() ^ self.seed.wrapping_mul(0x1656_67B1_9E37_79F9);
        let idx = (mix3(xb, zb, tag) >> (64 - HCACHE_BITS)) as usize;
        let hit = HCACHE.with(|c| {
            let c = c.borrow();
            match c.get(idx) {
                Some(e) if e.x == xb && e.z == zb && e.tag == tag => Some(e.v),
                _ => None,
            }
        });
        if let Some(v) = hit {
            return v;
        }
        let v = self.height_uncached(x, z, step_m);
        HCACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_empty() {
                // x = all-ones is a NaN pattern: never a real coordinate
                c.resize(
                    1 << HCACHE_BITS,
                    HEntry {
                        x: u64::MAX,
                        z: 0,
                        tag: 0,
                        v: (0.0, 0.0),
                    },
                );
            }
            c[idx] = HEntry {
                x: xb,
                z: zb,
                tag,
                v,
            };
        });
        v
    }

    fn height_uncached(&self, x: f64, z: f64, step_m: f64) -> (f64, f64) {
        let s = self.seed;
        // domain warp
        let (wx, skw1) = fbm(x, z, s ^ 0xA1, &self.warp_octs, step_m);
        let (wz, skw2) = fbm(x + 7777.0, z - 3333.0, s ^ 0xB2, &self.warp_octs, step_m);
        let (xw, zw) = (x + wx, z + wz);

        // where mountains are
        let m = grad2(
            xw / self.mask_wavelength,
            zw / self.mask_wavelength,
            s ^ 0xC3,
        );
        let mask = ((m + 0.55) * 1.1).clamp(0.0, 1.0);
        let mask = mask * mask * (3.0 - 2.0 * mask);

        let (base, skb) = fbm(xw, zw, s ^ 0xD4, &self.base_octs, step_m);
        let (ridge, skr) = ridged(xw, zw, s ^ 0xE5, &self.mountain_octs, step_m);
        let (detail, skd) = fbm(x, z, s ^ 0xF6, &self.detail_octs, step_m);

        // sharpen crests: ridged noise amplified toward its peaks makes
        // Swiss-style steep upper walls while valleys stay broad
        let amp_total = 2250.0 * 1.96; // geometric sum of ridged octaves
        let rn = (ridge / amp_total).clamp(0.0, 1.0);
        let ridge = ridge * (0.60 + 0.65 * rn);
        let mut h = 620.0 + base + ridge * mask + detail;
        // U-shaped glacial valleys cut through the massif: smooth channels
        // in a long-wavelength field pull terrain toward a valley floor
        let vc = grad2(xw / 10_000.0, zw / 10_000.0, s ^ 0x3D);
        let vw = 1.0 - (vc.abs() * 2.2).min(1.0);
        let vw = vw * vw * (3.0 - 2.0 * vw);
        let floor = 820.0 + base * 0.25;
        h -= (h - floor).max(0.0) * (0.72 * vw);
        if h < 450.0 {
            h = 450.0 - (450.0 - h) * 0.25; // soften low basins
        }
        let skipped = skb + skr * 1.0 + skd + (skw1 + skw2) * 0.6;
        (h, skipped)
    }

    /// What sampling every `step` meters can miss of the octaves it does
    /// evaluate: an octave with fewer than four samples a wavelength may
    /// hide a whole crest between samples, a longer one only its curvature.
    /// (Domain warp compresses wavelengths by up to 1.7x; ridged octaves
    /// are sharpened by up to 1.25x and kinked at their crests.)
    fn unresolved(&self, step: f64) -> f64 {
        let mut a = 0.0;
        for (octs, gain, stretch) in [
            (&self.base_octs, 1.0, 1.7),
            (&self.mountain_octs, 1.25, 1.7),
            (&self.detail_octs, 1.0, 1.0),
        ] {
            for o in octs.iter() {
                let lambda = 1.0 / o.freq;
                if lambda < 2.0 * step {
                    continue; // not evaluated at all: reported as skipped
                }
                let r = step * stretch / lambda;
                a += o.amp
                    * gain
                    * if r > 0.25 {
                        1.0
                    } else {
                        (std::f64::consts::PI * r).powi(2)
                    };
            }
        }
        a
    }

    /// Terrain bounds over a region, measured at its 4x4 cell centres - the
    /// very samples `sample_block` takes if the region is cut here, so they
    /// are not wasted. Returns (min, max, steepest step between adjacent
    /// samples); min and max are widened by what the samples cannot show.
    fn region_bounds(&self, origin_vox: [i64; 3], size_vox: i64) -> (f64, f64, f64) {
        let v = self.voxel_m;
        let cell_vox = size_vox / 4;
        let step = cell_vox as f64 * v;
        let mut hs = [0f64; 16];
        let mut skipped: f64 = 0.0;
        for cz in 0..4 {
            for cx in 0..4 {
                let x = (origin_vox[0] as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.0;
                let z = (origin_vox[2] as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.1;
                let (hh, sk) = self.height_m(x, z, step);
                hs[cz * 4 + cx] = hh;
                skipped = skipped.max(sk);
            }
        }
        let (mut mn, mut mx, mut var) = (f64::MAX, f64::MIN, 0.0f64);
        for i in 0..16 {
            mn = mn.min(hs[i]);
            mx = mx.max(hs[i]);
            if i % 4 < 3 {
                var = var.max((hs[i] - hs[i + 1]).abs());
            }
            if i < 12 {
                var = var.max((hs[i] - hs[i + 4]).abs());
            }
        }
        // half a cell from the outer samples to the region's edge, plus
        // everything this sampling step under-resolves
        let m = 0.5 * var + skipped + self.unresolved(step) + 0.25;
        (mn - m, mx + m, var)
    }

    fn snow_line(&self, x: f64, z: f64) -> f64 {
        2550.0 + 280.0 * grad2(x / 9000.0, z / 9000.0, self.seed ^ 0x51)
    }

    /// Public probe of forest density (for tooling).
    pub fn forest_density(&self, x: f64, z: f64, ground: f64) -> f64 {
        self.forest_at(x, z, ground)
    }

    /// Forest density in [0,1] at a point with known ground height.
    fn forest_at(&self, x: f64, z: f64, ground: f64) -> f64 {
        let treeline = self.snow_line(x, z) - 520.0;
        if ground > treeline || ground < 460.0 {
            return 0.0;
        }
        let s = self.seed;
        let patch = grad2(x / 1100.0, z / 1100.0, s ^ 0x7A) * 0.5 + 0.5;
        let rag = grad2(x / 260.0, z / 260.0, s ^ 0x9C) * 0.5 + 0.5;
        let big = grad2(x / 7000.0, z / 7000.0, s ^ 0x8B) * 0.5 + 0.5;
        // ragged treeline edge, dense valley floors thinning with altitude
        let edge = ((treeline - ground) / (90.0 + 160.0 * rag)).clamp(0.0, 1.0);
        let lowland = ((2000.0 - ground) / 900.0).clamp(0.35, 1.0);
        ((big * 0.52 + patch * 0.72 + rag * 0.42 - 0.30) * lowland)
            .clamp(0.0, 1.0)
            * edge
    }

    /// How well trees grow here, 0..1: tall in dense valley stands, stunted
    /// toward the treeline and in sparse edges.
    fn vigor(&self, x: f64, z: f64, ground: f64, density: f64) -> f64 {
        let treeline = self.snow_line(x, z) - 520.0;
        let alt = ((treeline - ground) / 500.0).clamp(0.0, 1.0);
        (0.42 + 0.58 * alt) * (0.70 + 0.30 * density.min(1.0))
    }

    /// Presence and height of the tree in one placement cell, decided at
    /// the cell's centre so that every representation of the forest - tree
    /// geometry, canopy columns - agrees on which trees exist.
    fn grid_roll(&self, gx: i64, gz: i64) -> Roll {
        let tag = self.seed ^ 0x7011;
        let idx = (mix3(gx as u64, gz as u64, tag) >> (64 - RCACHE_BITS)) as usize;
        let hit = RCACHE.with(|c| {
            let c = c.borrow();
            match c.get(idx) {
                Some(e) if e.gx == gx && e.gz == gz && e.tag == tag => Some(e.roll),
                _ => None,
            }
        });
        if let Some(r) = hit {
            return r;
        }
        let hsh = hash2i(gx, gz, self.seed ^ 0x7EE5);
        let cx = (gx as f64 + 0.5) * TREE_GRID_M;
        let cz = (gz as f64 + 0.5) * TREE_GRID_M;
        let (g, _) = self.height_m(cx, cz, 4.0);
        let density = self.forest_at(cx, cz, g);
        let roll = if hashf(hsh.rotate_left(34)) > density * 1.35 {
            Roll {
                present: false,
                h: 0.0,
                hsh,
            }
        } else {
            let u = hashf(hsh.rotate_left(49));
            let h = (7.0 + 17.0 * u.powf(0.8)) * self.vigor(cx, cz, g, density);
            Roll {
                present: true,
                h: h.max(2.5),
                hsh,
            }
        };
        RCACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_empty() {
                c.resize(
                    1 << RCACHE_BITS,
                    REntry {
                        gx: i64::MIN,
                        gz: i64::MIN,
                        tag: 0,
                        roll,
                    },
                );
            }
            c[idx] = REntry { gx, gz, tag, roll };
        });
        roll
    }

    /// Where the tree of a placement cell stands (jittered inside the cell).
    fn tree_xz(gx: i64, gz: i64, hsh: u64) -> (f64, f64) {
        (
            (gx as f64 + 0.08 + 0.84 * hashf(hsh)) * TREE_GRID_M,
            (gz as f64 + 0.08 + 0.84 * hashf(hsh.rotate_left(17))) * TREE_GRID_M,
        )
    }

    /// Far-field forest over a block of columns, gathered once per block.
    ///
    /// The canopy a column gets from this is at least as high as any tree
    /// whose crown reaches into the column - coarse forest must contain the
    /// fine one - while `coverage` says how much of it is really foliage
    /// (columns are coloured accordingly, so a sparse stand keeps its meadow
    /// tone at a distance instead of turning into solid forest).
    fn canopy_for_block(&self, x0: f64, z0: f64, span: f64, ground: f64) -> Canopy {
        let cell_m = span / 4.0;
        let pad = TREE_PAD_M;
        if cell_m >= CANOPY_STAT_CELL_M {
            // too many placement cells per column: use the stand itself,
            // probed across the block and the crowns that overhang it
            let (x1, z1) = (x0 + span, z0 + span);
            let (xm, zm) = (x0 + span * 0.5, z0 + span * 0.5);
            let mut dmax: f64 = 0.0;
            let mut vmax: f64 = 0.0;
            for (px, pz) in [
                (xm, zm),
                (x0 - pad, z0 - pad),
                (x1 + pad, z0 - pad),
                (x0 - pad, z1 + pad),
                (x1 + pad, z1 + pad),
                (xm, z0 - pad),
                (xm, z1 + pad),
                (x0 - pad, zm),
                (x1 + pad, zm),
            ] {
                let d = self.forest_at(px, pz, ground);
                if d > 0.0 {
                    dmax = dmax.max(d);
                    vmax = vmax.max(self.vigor(px, pz, ground, d));
                }
            }
            return Canopy {
                slab: if dmax > 0.0 {
                    24.0 * (vmax * 1.08).min(1.0)
                } else {
                    0.0
                },
                coverage: ((dmax * 1.35).min(1.0) * 0.62).min(1.0),
                trees: [(0.0, 0.0, 0.0, 0.0); 40],
                n: 0,
            };
        }
        let mut c = Canopy {
            slab: 0.0,
            coverage: 1.0,
            trees: [(0.0, 0.0, 0.0, 0.0); 40],
            n: 0,
        };
        let gx0 = ((x0 - pad) / TREE_GRID_M).floor() as i64;
        let gx1 = ((x0 + span + pad) / TREE_GRID_M).floor() as i64;
        let gz0 = ((z0 - pad) / TREE_GRID_M).floor() as i64;
        let gz1 = ((z0 + span + pad) / TREE_GRID_M).floor() as i64;
        for gz in gz0..=gz1 {
            for gx in gx0..=gx1 {
                let r = self.grid_roll(gx, gz);
                if r.present && c.n < c.trees.len() {
                    let (tx, tz) = Self::tree_xz(gx, gz, r.hsh);
                    // widest any species grows at this height, lobes included
                    c.trees[c.n] = (tx, tz, (0.95 + 0.118 * r.h) * 1.2 + 0.1, r.h);
                    c.n += 1;
                }
            }
        }
        c
    }

    /// Deterministic tree instance for one placement-grid cell, if any.
    fn tree_in_grid_cell(&self, gx: i64, gz: i64) -> Option<Tree> {
        let tag = self.seed ^ 0x7EE5;
        let idx = (mix3(gx as u64, gz as u64, tag) >> (64 - TCACHE_BITS)) as usize;
        let hit = TCACHE.with(|c| {
            let c = c.borrow();
            match c.get(idx) {
                Some(e) if e.gx == gx && e.gz == gz && e.tag == tag => Some(e.tree),
                _ => None,
            }
        });
        if let Some(t) = hit {
            return t;
        }
        let tree = self.tree_uncached(gx, gz);
        TCACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_empty() {
                c.resize(
                    1 << TCACHE_BITS,
                    TEntry {
                        gx: i64::MIN,
                        gz: i64::MIN,
                        tag: 0,
                        tree: None,
                    },
                );
            }
            c[idx] = TEntry { gx, gz, tag, tree };
        });
        tree
    }

    fn tree_uncached(&self, gx: i64, gz: i64) -> Option<Tree> {
        let roll = self.grid_roll(gx, gz);
        if !roll.present {
            return None;
        }
        let (hsh, h) = (roll.hsh, roll.h);
        let (x, z) = Self::tree_xz(gx, gz, hsh);
        // reject steep ground
        let (g4, _) = self.height_m(x, z, 4.0);
        let (hx, _) = self.height_m(x + 3.0, z, 4.0);
        let (hz, _) = self.height_m(x, z + 3.0, 4.0);
        if ((hx - g4).abs() + (hz - g4).abs()) / 3.0 > 0.9 {
            return None;
        }
        // root at the true (full-detail) surface so trunks meet the ground
        // (the terrain function itself, not the lattice surface: they
        // agree to a centimetre or two, and a tile per distant tree would
        // cost a thousand times the answer)
        let (ground, _) = self.height_analytic(x, z, LAT_M);
        // species mix shifts with altitude: spruce stands in the valleys,
        // larch and arolla pine toward the treeline
        let treeline = self.snow_line(x, z) - 520.0;
        let high = (1.0 - (treeline - g4) / 450.0).clamp(0.0, 1.0);
        let k = hashf(hsh.rotate_left(7));
        let kind = if k < 0.10 + 0.32 * high {
            LARCH_K
        } else if k < 0.16 + 0.55 * high {
            AROLLA
        } else {
            SPRUCE
        };
        let j = hashf(hsh.rotate_left(23));
        let (crown_r, crown_base, tier_h) = match kind {
            LARCH_K => (0.75 + 0.088 * h, (0.24 + 0.12 * j) * h, 1.05 + 0.040 * h),
            AROLLA => (0.95 + 0.118 * h, (0.20 + 0.10 * j) * h, 1.25 + 0.040 * h),
            _ => (0.85 + 0.104 * h, (0.13 + 0.11 * j) * h, 0.90 + 0.036 * h),
        };
        Some(Tree {
            x,
            z,
            ground: ground - 0.4, // root slightly below surface
            h,
            crown_r,
            crown_base,
            tier_h,
            trunk_r: 0.07 + 0.0115 * h,
            kind,
            seed: hsh,
        })
    }

    /// Visit every tree whose crown could reach into the xz rectangle (m).
    fn for_trees_near(&self, x0: f64, z0: f64, x1: f64, z1: f64, mut f: impl FnMut(&Tree)) {
        let pad = TREE_PAD_M;
        let gx0 = ((x0 - pad) / TREE_GRID_M).floor() as i64;
        let gx1 = ((x1 + pad) / TREE_GRID_M).floor() as i64;
        let gz0 = ((z0 - pad) / TREE_GRID_M).floor() as i64;
        let gz1 = ((z1 + pad) / TREE_GRID_M).floor() as i64;
        for gz in gz0..=gz1 {
            for gx in gx0..=gx1 {
                if let Some(t) = self.tree_in_grid_cell(gx, gz) {
                    f(&t);
                }
            }
        }
    }

    /// `shell`: thickness of the surface layer. It must cover every cell a
    /// viewer can see from outside: on a slope sampled with coarse cells
    /// the exposed risers reach `slope * cell` below the surface, and a
    /// fixed thin shell would paint them with subsoil.
    fn material_for(&self, h: f64, cell_top_m: f64, slope: f64, snow: f64, shell: f64) -> u8 {
        let depth = h - cell_top_m;
        if depth > 9.5 + shell {
            return mat::STONE;
        }
        let treeline = snow - 650.0;
        if depth > shell {
            return if slope > 1.1 { mat::STONE } else { mat::DIRT };
        }
        // surface shell
        if h > snow && slope < 0.95 {
            return mat::SNOW;
        }
        if slope > 0.9 {
            return mat::ROCK;
        }
        if h > treeline {
            return if slope > 0.6 { mat::SCREE } else { mat::MEADOW };
        }
        if slope > 0.62 {
            return mat::ROCK;
        }
        mat::GRASS
    }
}

impl VoxelSource for AlpineSource {
    fn classify(&self, origin_vox: [i64; 3], size_vox: i64) -> RegionClass {
        let v = self.voxel_m;
        let x0 = origin_vox[0] as f64 * v + self.off_m.0;
        let z0 = origin_vox[2] as f64 * v + self.off_m.1;
        let y0 = origin_vox[1] as f64 * v;
        let size_m = size_vox as f64 * v;
        let y1 = y0 + size_m;
        if let Some(c) = self.carve {
            let (x1, z1) = (x0 + size_m, z0 + size_m);
            if x0 >= c[0] && z0 >= c[1] && x1 <= c[2] && z1 <= c[3] {
                return RegionClass::Empty; // fully owned by another tree
            }
        }
        let (mn, mx, var) = self.region_bounds(origin_vox, size_vox);
        if y0 >= mx + 0.7 {
            // Above the terrain (0.7 m: grass blades + slack): only
            // vegetation can reach in here.
            if y0 >= mx + VEG_TOP_M + 0.7 || mn >= FOREST_MAX_ALT_M {
                return RegionClass::Empty;
            }
            if size_m > TREE_CLASSIFY_MAX_M {
                // may be sampled as canopy columns: stay conservative
                return RegionClass::Mixed;
            }
            // Small enough that only geometric trees matter: test the
            // actual instances. Air between and above crowns is the bulk
            // of a forest's volume - culling it here keeps generation
            // proportional to tree surface, not to the air around it.
            let (x1, z1) = (x0 + size_m, z0 + size_m);
            let mut any = false;
            self.for_trees_near(x0, z0, x1, z1, |t| {
                any |= t.may_touch(x0, x1, y0, y1, z0, z1, size_m / 4.0);
            });
            return if any {
                RegionClass::Mixed
            } else {
                RegionClass::Empty
            };
        }
        // Under the surface the terrain is a shell, hollow below. A column's
        // shell floor is a few cells under the lowest of the column and its
        // neighbours, at whatever cell size this region ends up sampled.
        if y1 <= mn - (SHELL_CELLS + 2.0) * (size_m / 4.0) - 1.5 * var {
            return RegionClass::Empty;
        }
        RegionClass::Mixed
    }

    fn sample_block(
        &self,
        origin_vox: [i64; 3],
        cell_vox: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        let v = self.voxel_m;
        let cell_m = cell_vox as f64 * v;
        // True voxels are sampled exactly. Coarser cells are conservative:
        // filled if anything inside them may be, so content that is absent
        // at a distance is absent up close - the engine never has to
        // revisit a region it found empty.
        let exact = cell_vox == 1 && v < 0.1;

        // column heights at the 16 xz cell centres
        let mut h = [0f64; 16];
        let mut skipped: f64 = 0.0;
        for cz in 0..4 {
            for cx in 0..4 {
                let x = (origin_vox[0] as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.0;
                let z = (origin_vox[2] as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.1;
                let (hh, sk) = self.height_m(x, z, cell_m);
                h[cz * 4 + cx] = hh;
                skipped = skipped.max(sk);
            }
        }
        // each column against its four neighbours; a neighbour outside the
        // block is extrapolated from the one opposite it
        let nb = |i: usize| -> [f64; 4] {
            let (cx, cz) = (i % 4, i / 4);
            let c = h[i];
            let w = if cx > 0 { h[i - 1] } else { 2.0 * c - h[i + 1] };
            let e = if cx < 3 { h[i + 1] } else { 2.0 * c - h[i - 1] };
            let n = if cz > 0 { h[i - 4] } else { 2.0 * c - h[i + 4] };
            let s2 = if cz < 3 { h[i + 4] } else { 2.0 * c - h[i - 4] };
            [w, e, n, s2]
        };
        let y_lo = origin_vox[1] as f64 * v;
        let y_hi = (origin_vox[1] + 4 * cell_vox) as f64 * v;
        let h_min = h.iter().cloned().fold(f64::MAX, f64::min);
        let far_forest = cell_m > TREE_GEOM_MAX_CELL_M;
        let forest_alt = h_min < FOREST_MAX_ALT_M;
        let bx0 = origin_vox[0] as f64 * v + self.off_m.0;
        let bz0 = origin_vox[2] as f64 * v + self.off_m.1;
        let span = 4.0 * cell_m;
        let canopy = if far_forest && forest_alt {
            Some(self.canopy_for_block(bx0, bz0, span, h_min))
        } else {
            None
        };

        let mut hf = [0f64; 16]; // fill height (>= any surface in the column)
        let mut hlo = [0f64; 16]; // lowest the surface can be in the column
        let mut top = [0f64; 16]; // highest filled point, canopy included
        let mut cover = [0f64; 16];
        let mut slopes = [0f64; 16];
        for i in 0..16 {
            let c = h[i];
            let [w, e, n, s2] = nb(i);
            slopes[i] = (c - w)
                .abs()
                .max((c - e).abs())
                .max((c - n).abs())
                .max((c - s2).abs())
                / cell_m;
            // how far the surface strays from the centre sample inside the
            // footprint: half a cell of slope each way, plus the detail
            // this sampling step cannot see
            let stray = if exact {
                0.0
            } else {
                0.25 * ((e - w).abs() + (s2 - n).abs()) + skipped
            };
            hf[i] = c + stray;
            hlo[i] = c - stray;
            top[i] = hf[i];
            if let Some(cn) = &canopy {
                if c < FOREST_MAX_ALT_M {
                    let x = bx0 + ((i % 4) as f64 + 0.5) * cell_m;
                    let z = bz0 + ((i / 4) as f64 + 0.5) * cell_m;
                    let half = cell_m * 0.5;
                    let (up, cv) = cn.over(x - half, z - half, x + half, z + half, slopes[i]);
                    if up > 0.0 {
                        top[i] = hf[i] + 0.23 + up;
                        cover[i] = cv;
                    }
                }
            }
        }
        // The terrain is a watertight shell, hollow underneath: a block
        // lying wholly below every column's shell floor is dropped. The
        // floor is a few cells under the lowest the surface can be in the
        // column and its neighbours, so the side of every step is closed
        // and a coarse shell always contains the finer ones. Canopy is
        // deliberately not part of this: up close there are gaps between
        // trees, and the ground must be there to show through them.
        // (Whole blocks only: a half-hollow block would cost more than a
        // solid one.)
        let mut floor_min = f64::MAX;
        let mut top_max = f64::MIN;
        for i in 0..16 {
            let (cx, cz) = (i % 4, i / 4);
            let c = hlo[i];
            let w = if cx > 0 { hlo[i - 1] } else { 2.0 * c - hlo[i + 1] };
            let e = if cx < 3 { hlo[i + 1] } else { 2.0 * c - hlo[i - 1] };
            let n = if cz > 0 { hlo[i - 4] } else { 2.0 * c - hlo[i + 4] };
            let s2 = if cz < 3 { hlo[i + 4] } else { 2.0 * c - hlo[i - 4] };
            let low = w.min(e).min(n).min(s2);
            let f = if exact {
                (c - SHELL_CELLS * cell_m).min(low - cell_m)
            } else {
                (c - (SHELL_CELLS + 0.5) * cell_m).min(low - 1.5 * cell_m)
            };
            floor_min = floor_min.min(f);
            top_max = top_max.max(top[i]);
        }

        // trees that can actually reach this block (geometry mode only)
        let mut trees = [Tree::NONE; 16];
        let mut n_trees = 0usize;
        if !far_forest && forest_alt && y_hi > floor_min && y_lo < top_max + TREE_H_MAX {
            self.for_trees_near(bx0, bz0, bx0 + span, bz0 + span, |t| {
                if n_trees < 16
                    && t.may_touch(bx0, bx0 + span, y_lo, y_hi, bz0, bz0 + span, cell_m)
                {
                    trees[n_trees] = *t;
                    n_trees += 1;
                }
            });
        }
        let trees = &trees[..n_trees];

        // entirely above, or entirely below, anything this block could hold
        if trees.is_empty() && (y_lo >= top_max + 0.25 || y_hi <= floor_min) {
            return 0;
        }

        // block-average surface normal from the height gradient
        {
            // mean of right half minus left half; centroids are 2*cell apart
            let gx = ((h[2] + h[3] + h[6] + h[7] + h[10] + h[11] + h[14] + h[15])
                - (h[0] + h[1] + h[4] + h[5] + h[8] + h[9] + h[12] + h[13]))
                / (8.0 * 2.0 * cell_m);
            let gz = ((h[8] + h[9] + h[10] + h[11] + h[12] + h[13] + h[14] + h[15])
                - (h[0] + h[1] + h[2] + h[3] + h[4] + h[5] + h[6] + h[7]))
                / (8.0 * 2.0 * cell_m);
            let len = (gx * gx + 1.0 + gz * gz).sqrt();
            *normal = [(-gx / len) as f32, (1.0 / len) as f32, (-gz / len) as f32];
        }

        let block_snow = self.snow_line(bx0 + span * 0.5, bz0 + span * 0.5);
        let mut mask = 0u64;
        let mut tree_cells = 0u32;
        let mut terrain_cells = 0u32;
        let mut hit_tree: Option<Tree> = None;
        for cz in 0..4usize {
            for cx in 0..4usize {
                let col = cz * 4 + cx;
                let hc = h[col];
                let x = (origin_vox[0] as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.0;
                let z = (origin_vox[2] as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.1;
                if let Some(c) = self.carve {
                    if x >= c[0] && z >= c[1] && x < c[2] && z < c[3] {
                        continue; // column owned by another tree
                    }
                }
                let slope = slopes[col];
                let forestable = hc < FOREST_MAX_ALT_M && slope < 1.0;
                // surface shell thickness grows with cell size and slope so
                // coarse-LOD risers show the surface material, not subsoil
                let shell = 2.5 + cell_m * (1.0 + 1.5 * slope);
                let snow = if span < 64.0 {
                    block_snow // varies ~3 cm per metre: one value serves
                } else {
                    self.snow_line(x, z)
                };
                let surface = self.material_for(hc, hc, slope, snow, shell);
                let grassy = surface == mat::GRASS || surface == mat::MEADOW;
                // coarse cells stand in for the grass blades above them too
                let fill = if !exact && grassy {
                    hf[col] + 0.23
                } else {
                    hf[col]
                };
                // forest floor (needle litter) under resolved trees: lazily
                // evaluated, only surface-shell cells ask
                let mut density = f64::NAN;
                // far field: forests are canopy columns over the terrain;
                // each reads as foliage or as the ground beneath it, in
                // proportion to the stand's coverage
                let canopy_top = top[col].max(fill);
                let canopy_mat = if canopy_top > fill {
                    let ch = hash2i(
                        (x / cell_m).floor() as i64,
                        (z / cell_m).floor() as i64,
                        self.seed ^ 0xCA90,
                    );
                    if hashf(ch) < cover[col] {
                        mat::LEAF
                    } else {
                        surface
                    }
                } else {
                    surface
                };
                // grass blades: tiny columns above the surface at voxel scale
                let blade_h = if exact && y_hi > hc && y_lo < hc + 0.25 {
                    let hv = hash2i(
                        (x / v).floor() as i64,
                        (z / v).floor() as i64,
                        self.seed ^ 0x6A55,
                    );
                    if hashf(hv) < 0.30 {
                        0.05 + 0.18 * hashf(hv.rotate_left(23))
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                for cy in 0..4usize {
                    let y_bot = (origin_vox[1] as f64 + cy as f64 * cell_vox as f64) * v;
                    let y_mid =
                        (origin_vox[1] as f64 + (cy as f64 + 0.5) * cell_vox as f64) * v;
                    let y_top = (origin_vox[1] as f64 + (cy as f64 + 1.0) * cell_vox as f64) * v;
                    let bit = cx + cy * 4 + cz * 16;
                    let in_terrain = if exact { y_mid < hc } else { y_bot < fill };
                    if in_terrain {
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        let mut m = self.material_for(hc, y_top.min(hc), slope, snow, shell);
                        if !far_forest && forestable && (m == mat::GRASS || m == mat::MEADOW) {
                            if density.is_nan() {
                                density = self.forest_at(x, z, hc);
                            }
                            // dithered edge: litter thins out into meadow
                            // instead of ending on a noise contour
                            let dh = hash2i(
                                (x * 4.0).floor() as i64,
                                (z * 4.0).floor() as i64,
                                self.seed ^ 0xD127,
                            );
                            if density > 0.34 + 0.24 * hashf(dh) {
                                m = if hashf(dh.rotate_left(29)) < 0.16 {
                                    mat::MOSS
                                } else {
                                    mat::LITTER
                                };
                            }
                        }
                        mats[bit] = m;
                    } else if y_bot < canopy_top {
                        // far-field canopy column
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        mats[bit] = canopy_mat;
                    } else if blade_h > 0.0 && y_mid < hc + blade_h {
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        // mostly green blades, some straw, and in open
                        // ground the odd flower head on the top voxel
                        let bh = hash2i(
                            (x / v).floor() as i64,
                            (z / v).floor() as i64,
                            self.seed ^ 0xB1AD,
                        );
                        let r = hashf(bh);
                        let top = y_mid + v >= hc + blade_h;
                        mats[bit] = if top && r < 0.045 && hc < snow - 150.0 {
                            match bh >> 61 {
                                0..=3 => mat::FLOWER_YELLOW,
                                4 | 5 => mat::FLOWER_WHITE,
                                _ => mat::FLOWER_VIOLET,
                            }
                        } else if r > 0.90 {
                            mat::GRASS_DRY
                        } else {
                            mat::GRASS
                        };
                    } else {
                        let half = cell_m * 0.5;
                        for t in trees {
                            let m = if exact {
                                tree_cell_mat(t, x, y_mid, z, cell_m)
                            } else if t.may_touch(
                                x - half,
                                x + half,
                                y_bot,
                                y_top,
                                z - half,
                                z + half,
                                cell_m,
                            ) {
                                // the tree reaches into this cell: take the
                                // centre's material, or the part of the
                                // tree at this height if the centre misses
                                Some(tree_cell_mat(t, x, y_mid, z, cell_m).unwrap_or(
                                    if y_mid - t.ground < t.crown_base {
                                        mat::BARK
                                    } else {
                                        match t.kind {
                                            LARCH_K => mat::LARCH,
                                            AROLLA => mat::PINE,
                                            _ => mat::LEAF,
                                        }
                                    },
                                ))
                            } else {
                                None
                            };
                            if let Some(m) = m {
                                mask |= 1u64 << bit;
                                tree_cells += 1;
                                mats[bit] = m;
                                hit_tree = Some(*t);
                                break;
                            }
                        }
                    }
                }
            }
        }
        // blocks dominated by canopy get a radial crown normal
        if tree_cells > terrain_cells {
            if let Some(t) = hit_tree {
                let bx = (origin_vox[0] + 2 * cell_vox) as f64 * v + self.off_m.0;
                let bz = (origin_vox[2] + 2 * cell_vox) as f64 * v + self.off_m.1;
                let (mut nx, ny, mut nz) = (bx - t.x, 0.55 * t.crown_r, bz - t.z);
                let len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
                nx /= len;
                nz /= len;
                *normal = [nx as f32, (ny / len) as f32, nz as f32];
            }
        }
        mask
    }
}

/// Material of a cell inside a conifer, or None.
///
/// The crown is a stack of branch tiers inside a tapering envelope: each
/// tier flares to the envelope at its lower lip and narrows toward the next
/// one, with a few angular lobes per tier so no two read alike. Cells too
/// coarse to resolve a tier get the mean cone instead, which keeps the
/// volume (and therefore the far-field silhouette) the same.
fn tree_cell_mat(t: &Tree, x: f64, y_mid: f64, z: f64, cell_m: f64) -> Option<u8> {
    let dy = y_mid - t.ground;
    if dy < 0.0 || dy > t.h {
        return None;
    }
    let dx = x - t.x;
    let dz = z - t.z;
    let d2 = dx * dx + dz * dz;
    // tapered trunk; widened below the crown so coarse cells don't lose it
    let mut tr = t.trunk_r * (1.0 - 0.75 * dy / t.h);
    if dy < t.crown_base {
        tr = tr.max(0.55 * cell_m);
    }
    if d2 < tr * tr {
        return Some(mat::BARK);
    }
    if dy < t.crown_base {
        return None;
    }
    let (_, tier_depth, sectors) = species(t.kind);
    let env = t.envelope(dy);
    if d2 >= (env * 1.2) * (env * 1.2) {
        return None; // outside even the longest lobe
    }
    let fine = cell_m * 3.0 <= t.tier_h;
    let r = if fine {
        let u = (dy - t.crown_base) / t.tier_h;
        let k = u.floor();
        let f = u - k; // 0 at the tier's lower lip, 1 just under the next
        // angular lobes, re-rolled and rotated per tier. The angle is the
        // "diamond" one (monotone in the true angle, no trigonometry).
        let th = hash2i(k as i64, 0x51, t.seed);
        let p = dx / (dx.abs() + dz.abs()).max(1e-9);
        let turn = if dz >= 0.0 { 1.0 - p } else { 3.0 + p } * 0.25;
        let a = (turn + hashf(th)) * sectors;
        let s0 = a.floor();
        let fa = a - s0;
        let n = |i: f64| hashf(hash2i(k as i64, (i.rem_euclid(sectors)) as i64, t.seed ^ 0x10BE));
        let (n0, n1) = (n(s0), n(s0 + 1.0));
        let w = fa * fa * (3.0 - 2.0 * fa);
        let lobe = 0.80 + 0.40 * (n0 + (n1 - n0) * w);
        env * (1.0 - tier_depth * f) * lobe
    } else {
        env * (1.0 - tier_depth * 0.5)
    };
    if d2 >= r * r {
        return None;
    }
    let edge = d2.sqrt() / r; // 0 on the axis .. 1 at the surface
    let vh = hash2i(
        ((x / cell_m).floor() as i64) ^ (((y_mid / cell_m).floor() as i64) << 21),
        ((z / cell_m).floor() as i64) ^ (((y_mid / cell_m).floor() as i64) << 13),
        t.seed ^ 0x1EAF,
    );
    let rv = hashf(vh);
    // ragged surface at true voxel scale (kept shallow: a deep porous
    // shell costs every ray that grazes the crown)
    if cell_m < 0.1 && edge > 0.90 && rv < 0.30 {
        return None;
    }
    let (mid, inner, tip) = match t.kind {
        LARCH_K => (mat::LARCH, mat::LEAF, mat::LARCH_TIP),
        AROLLA => (mat::PINE, mat::LEAF_DARK, mat::PINE_TIP),
        _ => (mat::LEAF, mat::LEAF_DARK, mat::LEAF_TIP),
    };
    // fresh growth outside, shaded needles deep inside; coarse cells take
    // the middle tone so far trees average to the same colour
    Some(if !fine {
        mid
    } else if edge > 0.80 && rv > 0.45 {
        tip
    } else if edge < 0.55 {
        inner
    } else {
        mid
    })
}

#[cfg(test)]
mod lattice_tests {
    use super::*;

    /// How far the lattice surface strays from the terrain function, and
    /// that it is exact at lattice points.
    #[test]
    fn lattice_error() {
        let src = AlpineSource::new(1);
        let mut worst: f64 = 0.0;
        let mut sum = 0.0;
        let mut n = 0u32;
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut rnd = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for patch in 0..400 {
            // patches all over the world, a few meters each
            let (px, pz) = (2000.0 + rnd() * 60000.0, 2000.0 + rnd() * 60000.0);
            for _ in 0..500 {
                let (x, z) = (px + rnd() * 6.0, pz + rnd() * 6.0);
                let fine = src.height_m(x, z, VOXEL_SIZE_M as f64).0;
                let exact = src.height_uncached(x, z, LAT_M).0;
                let e = (fine - exact).abs();
                worst = worst.max(e);
                sum += e;
                n += 1;
            }
            // on the lattice the two are the same number (to f32)
            let x = ((px / LAT_M).floor() + 0.5) * LAT_M;
            let z = ((pz / LAT_M).floor() + 0.5) * LAT_M;
            let d = (src.height_m(x, z, LAT_M).0 - src.height_uncached(x, z, LAT_M).0).abs();
            assert!(d < 1e-3, "patch {patch}: lattice point off by {d}");
        }
        println!("lattice error: worst {:.4} m, mean {:.5} m over {n} samples", worst, sum / n as f64);
        // a millimetre on open ground; up to a voxel where a ridged
        // octave's knife-edge crest is rounded over one lattice step
        assert!(sum / (n as f64) < 0.002, "lattice surface is off by {} m on average", sum / n as f64);
        assert!(worst < 0.10, "lattice surface strays {worst} m from the terrain function");
    }
}
