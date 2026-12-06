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
}

pub struct AlpineSource {
    seed: u64,
    base_octs: Vec<Octave>,     // continental swell
    mountain_octs: Vec<Octave>, // ridged ranges
    detail_octs: Vec<Octave>,   // fine surface detail
    warp_octs: Vec<Octave>,     // domain warp field
    mask_wavelength: f64,
}

impl AlpineSource {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            base_octs: make_octaves(45_000.0, 420.0, 4, 2.1, 0.55),
            mountain_octs: make_octaves(7_000.0, 1150.0, 9, 2.05, 0.52),
            detail_octs: make_octaves(60.0, 5.0, 5, 2.2, 0.5),
            warp_octs: make_octaves(4_000.0, 450.0, 3, 2.0, 0.5),
            mask_wavelength: 30_000.0,
        }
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
        let step = (size_m / 2.0).max(VOXEL_SIZE_M as f64);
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
        let v = VOXEL_SIZE_M as f64;
        let x0 = origin_vox[0] as f64 * v;
        let z0 = origin_vox[2] as f64 * v;
        let y0 = origin_vox[1] as f64 * v;
        let size_m = size_vox as f64 * v;
        let (mn, mx) = self.height_bounds(x0, z0, size_m);
        if y0 >= mx {
            return RegionClass::Empty;
        }
        if y0 + size_m <= mn {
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
        let v = VOXEL_SIZE_M as f64;
        let cell_m = cell_vox as f64 * v;
        // column heights at the 16 xz cell centers
        let mut h = [0f64; 16];
        for cz in 0..4 {
            for cx in 0..4 {
                let x = (origin_vox[0] as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v;
                let z = (origin_vox[2] as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v;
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
        let mut mask = 0u64;
        for cz in 0..4usize {
            for cx in 0..4usize {
                let col = cz * 4 + cx;
                let hc = h[col];
                let slope = slope_at(col);
                let x = (origin_vox[0] as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v;
                let z = (origin_vox[2] as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v;
                for cy in 0..4usize {
                    let y_mid =
                        (origin_vox[1] as f64 + (cy as f64 + 0.5) * cell_vox as f64) * v;
                    if y_mid < hc {
                        let bit = cx + cy * 4 + cz * 16;
                        mask |= 1u64 << bit;
                        let y_top =
                            (origin_vox[1] as f64 + (cy as f64 + 1.0) * cell_vox as f64) * v;
                        mats[bit] = self.material_for(hc, y_top.min(hc), slope, x, z);
                    }
                }
            }
        }
        mask
    }
}
