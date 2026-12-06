//! Built-in test-scene content: procedural alpine terrain (Swiss-style
//! geology). This is *content*, not engine core — it exists so the engine has
//! a maximal stress scene, and doubles as the reference VoxelSource impl.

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
}

/// Trees never exceed this height above ground (classify margin).
const TREE_H_MAX: f64 = 24.0;
/// Jittered placement grid pitch in meters.
const TREE_GRID_M: f64 = 9.0;
/// Trees are only resolved as geometry at cells this fine or finer;
/// beyond that, forests tint the terrain surface instead.
const TREE_GEOM_MAX_CELL_M: f64 = 2.0;
/// Conservative: forests only exist below this absolute altitude
/// (max snow line 2830 - 650 treeline offset + jitter headroom).
const FOREST_MAX_ALT_M: f64 = 2235.0;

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

#[derive(Clone, Copy)]
struct Tree {
    x: f64,
    z: f64,
    ground: f64,
    h: f64,
    crown_r: f64,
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
    /// Thread-locally memoized: the 64-tree build re-visits the same columns
    /// at every y level, and siblings share boundary samples.
    pub fn height_m(&self, x: f64, z: f64, step_m: f64) -> (f64, f64) {
        thread_local! {
            static CACHE: std::cell::RefCell<std::collections::HashMap<(i64, i64, i8, u64), (f64, f64)>> =
                std::cell::RefCell::new(std::collections::HashMap::new());
        }
        // quantize to 1/32 m so identical sample points hit
        let key = (
            (x * 32.0).round() as i64,
            (z * 32.0).round() as i64,
            step_m.log2().round() as i8,
            self.seed,
        );
        if let Some(v) = CACHE.with(|c| c.borrow().get(&key).copied()) {
            return v;
        }
        let v = self.height_uncached(x, z, step_m);
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() > (1 << 22) {
                c.clear();
            }
            c.insert(key, v);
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
        // valley floors compress toward lake level, peaks keep full relief
        let mut h = 620.0 + base + ridge * mask + detail;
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

    /// Forest density in [0,1] at a point with known ground height.
    fn forest_at(&self, x: f64, z: f64, ground: f64) -> f64 {
        let treeline = self.snow_line(x, z) - 650.0;
        if ground > treeline || ground < 460.0 {
            return 0.0;
        }
        let s = self.seed;
        let patch = grad2(x / 1400.0, z / 1400.0, s ^ 0x7A) * 0.5 + 0.5;
        let big = grad2(x / 8000.0, z / 8000.0, s ^ 0x8B) * 0.5 + 0.5;
        // thin out toward the treeline
        let alt_fade = ((treeline - ground) / 220.0).clamp(0.0, 1.0);
        (patch * 1.15 + big * 0.55 - 0.48).clamp(0.0, 1.0) * alt_fade
    }

    /// Canopy surface height above ground for far-field columns. Uses the
    /// same hash stream as tree_in_grid_cell so the far representation is
    /// the same forest, column-quantized.
    fn canopy_top(&self, x: f64, z: f64, ground: f64, cell_m: f64) -> f64 {
        let density = self.forest_at(x, z, ground);
        if density <= 0.0 {
            return ground;
        }
        if cell_m >= TREE_GRID_M {
            // placement grid unresolvable: statistical slab
            if density > 0.40 {
                return ground + 5.0 + 9.0 * density;
            }
            return ground;
        }
        let gx = (x / TREE_GRID_M).floor() as i64;
        let gz = (z / TREE_GRID_M).floor() as i64;
        let hsh = hash2i(gx, gz, self.seed ^ 0x7EE5);
        if hashf(hsh.rotate_left(34)) > density * 1.45 {
            return ground;
        }
        let h = 9.0 + 13.0 * hashf(hsh.rotate_left(49));
        ground + h * 0.75
    }

    /// Deterministic tree instance for one placement-grid cell, if any.
    fn tree_in_grid_cell(&self, gx: i64, gz: i64) -> Option<Tree> {
        let hsh = hash2i(gx, gz, self.seed ^ 0x7EE5);
        let x = (gx as f64 + 0.15 + 0.7 * hashf(hsh)) * TREE_GRID_M;
        let z = (gz as f64 + 0.15 + 0.7 * hashf(hsh.rotate_left(17))) * TREE_GRID_M;
        let (ground, _) = self.height_m(x, z, 4.0);
        let density = self.forest_at(x, z, ground);
        if hashf(hsh.rotate_left(34)) > density * 1.45 {
            return None;
        }
        // reject steep ground (two extra memoized samples)
        let (hx, _) = self.height_m(x + 3.0, z, 4.0);
        let (hz, _) = self.height_m(x, z + 3.0, 4.0);
        if ((hx - ground).abs() + (hz - ground).abs()) / 3.0 > 0.9 {
            return None;
        }
        let h = 9.0 + 13.0 * hashf(hsh.rotate_left(49));
        Some(Tree {
            x,
            z,
            ground: ground - 0.4, // root slightly below surface
            h,
            crown_r: 1.5 + h * 0.11,
        })
    }

    /// All trees whose crown could intersect the xz rectangle (meters).
    fn trees_overlapping(&self, x0: f64, z0: f64, x1: f64, z1: f64, out: &mut Vec<Tree>) {
        let pad = 4.2; // max crown radius
        let gx0 = ((x0 - pad) / TREE_GRID_M).floor() as i64;
        let gx1 = ((x1 + pad) / TREE_GRID_M).floor() as i64;
        let gz0 = ((z0 - pad) / TREE_GRID_M).floor() as i64;
        let gz1 = ((z1 + pad) / TREE_GRID_M).floor() as i64;
        for gz in gz0..=gz1 {
            for gx in gx0..=gx1 {
                if let Some(t) = self.tree_in_grid_cell(gx, gz) {
                    if t.x + t.crown_r > x0
                        && t.x - t.crown_r < x1
                        && t.z + t.crown_r > z0
                        && t.z - t.crown_r < z1
                    {
                        out.push(t);
                    }
                }
            }
        }
    }

    fn material_for(&self, h: f64, cell_top_m: f64, slope: f64, x: f64, z: f64) -> u8 {
        let depth = h - cell_top_m;
        if depth > 12.0 {
            return mat::STONE;
        }
        let snow = self.snow_line(x, z);
        let treeline = snow - 650.0;
        if depth > 2.5 {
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
        // canopy + grass-blade headroom above the terrain shell
        let over = if mn < FOREST_MAX_ALT_M {
            TREE_H_MAX + 0.7
        } else {
            0.7
        };
        if y0 >= mx + over {
            return RegionClass::Empty;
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
        // trees: only resolved as geometry at fine cells, and only if the
        // block's y range can reach a crown
        let y_lo = origin_vox[1] as f64 * v;
        let y_hi = (origin_vox[1] + 4 * cell_vox) as f64 * v;
        let h_max = h.iter().cloned().fold(f64::MIN, f64::max);
        let h_min = h.iter().cloned().fold(f64::MAX, f64::min);
        let mut trees: Vec<Tree> = Vec::new();
        if cell_m <= TREE_GEOM_MAX_CELL_M
            && h_min < FOREST_MAX_ALT_M
            && y_hi > h_min
            && y_lo < h_max + TREE_H_MAX
        {
            let x0 = origin_vox[0] as f64 * v + self.off_m.0;
            let z0 = origin_vox[2] as f64 * v + self.off_m.1;
            let span = 4.0 * cell_m;
            self.trees_overlapping(x0, z0, x0 + span, z0 + span, &mut trees);
        }

        let mut mask = 0u64;
        let mut tree_cells = 0u32;
        let mut terrain_cells = 0u32;
        let mut hit_tree: Option<Tree> = None;
        for cz in 0..4usize {
            for cx in 0..4usize {
                let col = cz * 4 + cx;
                let hc = h[col];
                let slope = slope_at(col);
                let x = (origin_vox[0] as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.0;
                let z = (origin_vox[2] as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.1;
                if let Some(c) = self.carve {
                    if x >= c[0] && z >= c[1] && x < c[2] && z < c[3] {
                        continue; // column owned by the near tree
                    }
                }
                // forest effects on the ground surface
                let far_forest = cell_m > TREE_GEOM_MAX_CELL_M;
                let forestable = hc < FOREST_MAX_ALT_M && slope < 1.0;
                let density = if !far_forest && forestable {
                    self.forest_at(x, z, hc)
                } else {
                    0.0
                };
                // far field: forests are a canopy heightfield (same hash
                // stream as the geometric trees - no pop at the switch)
                let hc_top = if far_forest && forestable {
                    self.canopy_top(x, z, hc, cell_m)
                } else {
                    hc
                };
                // grass blades: tiny columns above the surface at voxel scale
                let blade_h = if cell_vox == 1 && self.voxel_m < 0.1 {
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
                        let mut m = self.material_for(hc, y_top.min(hc), slope, x, z);
                        if density > 0.45 && (m == mat::GRASS || m == mat::MEADOW) {
                            m = mat::DIRT; // forest floor beneath resolved trees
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
                        mats[bit] = mat::GRASS;
                    } else if !trees.is_empty() {
                        for t in &trees {
                            if let Some(m) =
                                tree_cell_mat(t, x, y_mid, z, cell_m, self.seed)
                            {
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
fn tree_cell_mat(t: &Tree, x: f64, y_mid: f64, z: f64, cell_m: f64, seed: u64) -> Option<u8> {
    let dy = y_mid - t.ground;
    if dy < 0.0 || dy > t.h {
        return None;
    }
    let dx = x - t.x;
    let dz = z - t.z;
    let d2 = dx * dx + dz * dz;
    let crown_base = t.h * 0.22;
    if dy < crown_base {
        // trunk, widened so coarse cells don't lose it
        let tr = 0.22f64.max(0.55 * cell_m);
        return (d2 < tr * tr).then_some(mat::BARK);
    }
    let frac = (dy - crown_base) / (t.h - crown_base);
    let r = t.crown_r * (1.0 - frac) + 0.15;
    if d2 < r * r {
        // irregular crown edge at fine cells
        if cell_m < 0.4 {
            let ix = (x / cell_m).round() as i64;
            let iy = (y_mid / cell_m).round() as i64;
            let iz = (z / cell_m).round() as i64;
            let hv = hash2i(ix ^ (iy << 21), iz ^ (iy << 13), seed ^ 0x1EAF);
            let edge = d2 / (r * r); // 0 center .. 1 edge
            let tt = ((edge - 0.45) / 0.55).clamp(0.0, 1.0);
            if hashf(hv) < tt * tt * 0.75 {
                return None;
            }
        }
        return Some(mat::LEAF);
    }
    None
}
