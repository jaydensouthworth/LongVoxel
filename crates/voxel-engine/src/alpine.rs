//! Built-in test-scene content: procedural alpine terrain (Swiss-style
//! geology). This is *content*, not engine core — it exists so the engine has
//! a maximal stress scene, and doubles as the reference VoxelSource impl.

use crate::material::MaterialRegistry;
use crate::noise::{fbm, grad2, make_octaves, ridged, variation_bound, Octave};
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
    r.set(mat::BARK, "bark", M::solid([0.130, 0.090, 0.060], 0.35, 0.10));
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
/// Tallest far-field canopy column above ground (0.75 * tallest tree).
const CANOPY_H_MAX: f64 = 18.1;
/// Widest a tree reaches from its axis (crown radius * lobe gain).
const TREE_PAD_M: f64 = 5.4;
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

/// Per-species shape: (crown profile exponent, tier depth, lobe sectors).
/// Profile < 1 blunts the top; tier depth is how far each branch tier
/// narrows before the next one flares out again.
fn species(kind: u8) -> (f64, f64, f64) {
    match kind {
        LARCH_K => (1.0, 0.62, 6.0),
        AROLLA => (0.6, 0.40, 5.0),
        _ => (0.9, 0.50, 7.0),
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
        self.crown_r * (1.0 - frac).powf(species(self.kind).0) + 0.10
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

thread_local! {
    static HCACHE: std::cell::RefCell<Vec<HEntry>> = const { std::cell::RefCell::new(Vec::new()) };
    static TCACHE: std::cell::RefCell<Vec<TEntry>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[inline]
fn mix3(a: u64, b: u64, c: u64) -> u64 {
    let mut k = a.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b.rotate_left(32).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ c;
    k ^= k >> 32;
    k = k.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    k ^ (k >> 32)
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

    /// Conservative (min,max) height over a square region of size `size_m`.
    fn height_bounds(&self, x0: f64, z0: f64, size_m: f64) -> (f64, f64) {
        let step = (size_m / 2.0).max(self.voxel_m);
        let mut mn = f64::MAX;
        let mut mx = f64::MIN;
        let mut skipped_max: f64 = 0.0;
        for i in 0..3 {
            for j in 0..3 {
                let x = x0 + size_m * (i as f64) / 2.0;
                let z = z0 + size_m * (j as f64) / 2.0;
                let (h, sk) = self.height_m(x, z, step);
                mn = mn.min(h);
                mx = mx.max(h);
                skipped_max = skipped_max.max(sk);
            }
        }
        // nearest sample is within ~0.36*size; warp stretches distances ~1.7x
        let d_eff = size_m * 0.36 * 1.7;
        let margin = (variation_bound(&self.base_octs, d_eff)
            + variation_bound(&self.mountain_octs, d_eff) * 0.6 // ridged is flatter than its Perlin bound
            + variation_bound(&self.detail_octs, d_eff))
            + skipped_max
            + 0.25;
        (mn - margin, mx + margin)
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

    /// Presence and height of the tree in one placement cell, from the
    /// local ground and density. Geometry and the far-field canopy both go
    /// through this, so they describe the same forest.
    fn tree_roll(&self, gx: i64, gz: i64, x: f64, z: f64, ground: f64, density: f64) -> Option<(u64, f64)> {
        let hsh = hash2i(gx, gz, self.seed ^ 0x7EE5);
        if hashf(hsh.rotate_left(34)) > density * 1.35 {
            return None;
        }
        let u = hashf(hsh.rotate_left(49));
        let h = (7.0 + 17.0 * u.powf(0.8)) * self.vigor(x, z, ground, density);
        Some((hsh, h.max(2.5)))
    }

    /// Canopy surface height above ground for far-field columns.
    fn canopy_top(&self, x: f64, z: f64, ground: f64, cell_m: f64) -> f64 {
        let density = self.forest_at(x, z, ground);
        if density <= 0.0 {
            return ground;
        }
        if cell_m >= TREE_GRID_M {
            // placement grid unresolvable: statistical slab at the mean
            // canopy height of a closed stand
            if density > 0.32 {
                return ground + 11.0 * self.vigor(x, z, ground, density);
            }
            return ground;
        }
        let gx = (x / TREE_GRID_M).floor() as i64;
        let gz = (z / TREE_GRID_M).floor() as i64;
        match self.tree_roll(gx, gz, x, z, ground, density) {
            Some((_, h)) => ground + h * 0.75,
            None => ground,
        }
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
        let h0 = hash2i(gx, gz, self.seed ^ 0x7EE5);
        let x = (gx as f64 + 0.08 + 0.84 * hashf(h0)) * TREE_GRID_M;
        let z = (gz as f64 + 0.08 + 0.84 * hashf(h0.rotate_left(17))) * TREE_GRID_M;
        // coarse ground first: most cells are rejected by density alone
        let (g4, _) = self.height_m(x, z, 4.0);
        let density = self.forest_at(x, z, g4);
        let (hsh, h) = self.tree_roll(gx, gz, x, z, g4, density)?;
        // reject steep ground
        let (hx, _) = self.height_m(x + 3.0, z, 4.0);
        let (hz, _) = self.height_m(x, z + 3.0, 4.0);
        if ((hx - g4).abs() + (hz - g4).abs()) / 3.0 > 0.9 {
            return None;
        }
        // root at the true (full-detail) surface so trunks meet the ground
        let (ground, _) = self.height_m(x, z, VOXEL_SIZE_M as f64);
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
        let mut carve_overlap = false;
        if let Some(c) = self.carve {
            let (x1, z1) = (x0 + size_m, z0 + size_m);
            if x0 >= c[0] && z0 >= c[1] && x1 <= c[2] && z1 <= c[3] {
                return RegionClass::Empty; // fully owned by the near tree
            }
            carve_overlap = x0 < c[2] && x1 > c[0] && z0 < c[3] && z1 > c[1];
        }
        let (mn, mx) = self.height_bounds(x0, z0, size_m);
        if y0 >= mx + 0.7 {
            // Above the terrain shell (0.7 m: grass blades + slack): only
            // vegetation can reach in here.
            // This lattice never resolves trees as geometry -> canopy
            // heightfield tops out at 0.75 * tallest tree.
            let veg_top = if v > TREE_GEOM_MAX_CELL_M {
                CANOPY_H_MAX
            } else {
                TREE_H_MAX
            };
            if y0 >= mx + veg_top + 0.7 || mn >= FOREST_MAX_ALT_M {
                return RegionClass::Empty;
            }
            if size_m > TREE_CLASSIFY_MAX_M {
                // may be sampled as a canopy heightfield: stay conservative
                return RegionClass::Mixed;
            }
            // Small enough that only geometric trees matter: test the
            // actual instances. Air between and above crowns is the bulk
            // of a forest's volume - culling it here keeps generation
            // proportional to tree surface, not to the air around it.
            let (x1, y1, z1) = (x0 + size_m, y0 + size_m, z0 + size_m);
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
        if y0 + size_m <= mn && !carve_overlap {
            let depth = mn - (y0 + size_m);
            return RegionClass::Solid(if depth < 12.0 { mat::DIRT } else { mat::STONE });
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
        // column heights at the 16 xz cell centers
        let mut h = [0f64; 16];
        for cz in 0..4 {
            for cx in 0..4 {
                let x = (origin_vox[0] as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.0;
                let z = (origin_vox[2] as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.1;
                h[(cz * 4 + cx) as usize] = self.height_m(x, z, cell_m).0;
            }
        }
        let y_lo = origin_vox[1] as f64 * v;
        let y_hi = (origin_vox[1] + 4 * cell_vox) as f64 * v;
        let h_max = h.iter().cloned().fold(f64::MIN, f64::max);
        let h_min = h.iter().cloned().fold(f64::MAX, f64::min);
        let far_forest = cell_m > TREE_GEOM_MAX_CELL_M;
        let forest_alt = h_min < FOREST_MAX_ALT_M;

        // trees that can actually reach this block (geometry mode only)
        let mut trees = [Tree::NONE; 16];
        let mut n_trees = 0usize;
        if !far_forest && forest_alt && y_hi > h_min && y_lo < h_max + TREE_H_MAX {
            let bx0 = origin_vox[0] as f64 * v + self.off_m.0;
            let bz0 = origin_vox[2] as f64 * v + self.off_m.1;
            let span = 4.0 * cell_m;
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

        // entirely above anything this block could contain
        let veg_top = if far_forest {
            if forest_alt {
                CANOPY_H_MAX + 0.1
            } else {
                0.0
            }
        } else {
            0.25 // tallest grass blade
        };
        if trees.is_empty() && y_lo >= h_max + veg_top {
            return 0;
        }
        // entirely below even the thickest possible surface shell
        if y_hi < h_min - (12.0 + cell_m + 1.5 * (h_max - h_min)) {
            mats.fill(mat::STONE);
            return u64::MAX;
        }

        // slope per column from in-block neighbors
        let slope_at = |i: usize| -> f64 {
            let (cx, cz) = (i % 4, i / 4);
            let mut s: f64 = 0.0;
            if cx > 0 {
                s = s.max((h[i] - h[i - 1]).abs());
            }
            if cx < 3 {
                s = s.max((h[i] - h[i + 1]).abs());
            }
            if cz > 0 {
                s = s.max((h[i] - h[i - 4]).abs());
            }
            if cz < 3 {
                s = s.max((h[i] - h[i + 4]).abs());
            }
            s / cell_m
        };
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
                        continue; // column owned by the near tree
                    }
                }
                let slope = slope_at(col);
                let forestable = hc < FOREST_MAX_ALT_M && slope < 1.0;
                let above = y_hi > hc; // block reaches above this column's surface
                // surface shell thickness grows with cell size and slope so
                // coarse-LOD risers show the surface material, not subsoil
                let shell = 2.5 + cell_m * (1.0 + 1.5 * slope);
                // surface materials depend on the snow line; deep cells don't
                let snow = if y_hi > hc - (9.5 + shell) && y_lo < hc + 0.25 {
                    self.snow_line(x, z)
                } else {
                    0.0
                };
                // forest floor (needle litter) under resolved trees: lazily
                // evaluated, only surface-shell cells ask
                let mut density = f64::NAN;
                // far field: forests are a canopy heightfield (same hash
                // stream as the geometric trees - no pop at the switch)
                let hc_top = if far_forest && forestable && above {
                    self.canopy_top(x, z, hc, cell_m)
                } else {
                    hc
                };
                // grass blades: tiny columns above the surface at voxel scale
                let blade_h = if cell_vox == 1 && v < 0.1 && above && y_lo < hc + 0.25 {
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
                    let y_mid =
                        (origin_vox[1] as f64 + (cy as f64 + 0.5) * cell_vox as f64) * v;
                    let bit = cx + cy * 4 + cz * 16;
                    if y_mid < hc {
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        let y_top =
                            (origin_vox[1] as f64 + (cy as f64 + 1.0) * cell_vox as f64) * v;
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
                    } else if y_mid < hc_top {
                        // far-field canopy column
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        mats[bit] = mat::LEAF;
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
                        for t in trees {
                            if let Some(m) = tree_cell_mat(t, x, y_mid, z, cell_m) {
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
    let fine = cell_m * 3.0 <= t.tier_h;
    let r = if fine {
        let u = (dy - t.crown_base) / t.tier_h;
        let k = u.floor();
        let f = u - k; // 0 at the tier's lower lip, 1 just under the next
        // angular lobes, re-rolled and rotated per tier
        let th = hash2i(k as i64, 0x51, t.seed);
        let a = (dz.atan2(dx) / std::f64::consts::TAU + 0.5 + hashf(th)) * sectors;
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
