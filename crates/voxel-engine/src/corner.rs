//! What a tree's corner is to whoever draws the tree.
//!
//! A tree is a window on a world that has no edge (window.rs): the
//! streamer moves it in whole shift cells. The near walk keeps the
//! floating-point eye relative to a drawing origin on the camera's grid
//! and translates its integer voxel into the tree. The far walk draws
//! from its own root. Both origins also locate world-space detail: the
//! grain of a voxel and the key of a lighting texel (hashes of a cell),
//! the tint that drifts over metres and the ripples of still water
//! (lattices of noise), the wind's waves and the swash on a shore
//! (phases). Made of the window's coordinates alone, each of those would
//! move by a shift cell when the window does, and the picture with it.
//!
//! So the corner goes into each - and this is the arithmetic that puts it
//! there, done once a frame, in f64 and in whole numbers, so that what a
//! shader has to do is add a number it is handed (renderer.rs,
//! `frame_params`; frame.glsl). At the corner every tree had before
//! windows moved - the world's origin - every one of these numbers is
//! what adds nothing: a picture drawn from there is the picture it was.
//!
//! A lattice or a wave is reduced by itself. The corner is taken in that
//! lattice's cells, or that wave's turns, and split there into a whole
//! number and a rest; the whole number goes to the hash (or is dropped:
//! a wave is the same a whole turn on) and only the rest, which is under
//! one, is added to an f32. Reducing the corner once and scaling the
//! rest for each would be wrong for all but one of them: 4,096 m is not
//! a whole number of 9 m cells, nor of anything else here.

use glam::{DVec3, Vec3};

/// What the shaders' lattices of noise multiply a cell's two whole
/// numbers by before hashing their sum (svo.glsl `valueNoise2`,
/// water.glsl `noiseGrad`).
pub const LATTICE_X: u32 = 374761393;
pub const LATTICE_Z: u32 = 668265263;

/// A lattice of noise laid over the world, `per_m` cells to a metre, as
/// it is seen from a corner `corner_m` metres from the world's origin (x
/// and z): what a place said from that corner has to have added to it to
/// be the place it is in the lattice.
///
/// The first is the rest, under one cell on each axis, for the place
/// itself. The second is for the hash: a cell's hash is of `x * LATTICE_X
/// + z * LATTICE_Z` in 32 bits, which is the same sum for the cell seen
/// from the corner with this added - the whole cells the corner is
/// along, multiplied out. (So the lattice goes on for ever: its whole
/// numbers wrap where the hash's would.)
///
/// `per_m` is the shader's own number, an f32 made wider: a lattice of
/// "9 m" is one of `1.0 / (1.0f32 / 9.0)` m there, and a corner a
/// thousand kilometres out is 3 mm further along that than along 9.
pub fn lattice(corner_m: [f64; 2], per_m: f64) -> ([f64; 2], u32) {
    let at = corner_m.map(|c| c * per_m);
    let whole = at.map(f64::floor);
    let rest = [at[0] - whole[0], at[1] - whole[1]];
    // (the whole part, in 32 bits as the shader's `uint(int)` has it)
    let low = |w: f64| w.rem_euclid(4294967296.0) as u64 as u32;
    (rest, low(whole[0]).wrapping_mul(LATTICE_X).wrapping_add(low(whole[1]).wrapping_mul(LATTICE_Z)))
}

/// Moving ripples have longer crests across the wind. Reduce the
/// projected origin and the travel at the same precision as the other
/// lattices. No clock reset or window shift should restart a crest.
pub fn water_lattices(
    origin_m: [f64; 2], direction: [f32; 2], travel_m: f64,
) -> [([f32; 2], u32); 3] {
    let [x, z] = origin_m;
    let [u, v] = direction.map(f64::from);
    let along = x * u + z * v;
    let across = (z * u - x * v) * 0.625;
    // Wavelengths also used by water.glsl. Long waves outrun the chop.
    std::array::from_fn(|i| {
        let scale = 1.0f32 / [4.25, 1.125, 0.3125][i];
        let advance = travel_m * [0.163, 0.077, 0.036][i];
        let drift = advance * [0.077, -0.113, 0.093][i];
        let (rest, k) = lattice([along - advance, across - drift], f64::from(scale));
        (rest.map(|v| v as f32), k.wrapping_add((i + 1) as u32 * 471_109))
    })
}

/// The wind's three waves (svo.glsl `leanAt`, wind.glsl `gustAt`) at a
/// corner `corner_vox` voxels from the world's origin (x and z): how far
/// along each the corner is, in turns under one - the gust, the swell
/// that lets runs of gusts through, and the tremble of a blade held
/// over. `dir`: where the wind blows to, and `turns_per_vox`: the gust's
/// wave - both as the shaders have them, f32.
///
/// Each by itself: they are three different sums of how far the corner
/// is along the wind and across it.
pub fn wind_phases(dir: [f32; 2], turns_per_vox: f32, corner_vox: [i64; 2]) -> [f64; 3] {
    let (dx, dz, k) = (dir[0] as f64, dir[1] as f64, turns_per_vox as f64);
    let (cx, cz) = (corner_vox[0] as f64, corner_vox[1] as f64);
    let along = (dx * cx + dz * cz) * k;
    let across = (-dz * cx + dx * cz) * k;
    [
        along.rem_euclid(1.0),
        (across * 0.37f32 as f64 + along * 0.21f32 as f64).rem_euclid(1.0),
        (along + across * 0.7f32 as f64).rem_euclid(1.0),
    ]
}

/// The two waves a front of swash is bent by along a shore
/// (particle.vert), at a corner `corner_m` metres from the world's origin
/// (x and z): radians under a turn.
pub fn swash_phases(corner_m: [f64; 2]) -> [f64; 2] {
    let tau = std::f64::consts::TAU;
    [
        (corner_m[0] * 0.23f32 as f64 + corner_m[1] * 0.31f32 as f64).rem_euclid(tau),
        (corner_m[0] * 0.9f32 as f64 - corner_m[1] * 0.7f32 as f64).rem_euclid(tau),
    ]
}

/// A tree's corner (its own units) as the shaders are given it: in 32
/// bits, wrapped. A cell of `2^level` units a side that a shader has at
/// `q` of the window is cell `q + (corner >> level)` of the world
/// ([`cell_of_world`]) - the same cell from whichever corner it is seen,
/// for as long as the corner stays within 2^31 units of the origin
/// (134,000 km for the detailed tree) and, past that, between one
/// wrapping and the next: there the lighting's texels are found anew
/// and the grain is another, once.
pub fn wrapped(corner: [i64; 3]) -> [i32; 3] {
    corner.map(|c| c as i32)
}

/// The world's cell that the window's cell `q` is, for cells of
/// `2^level` units, from a corner as [`wrapped`] gives it: what the
/// shaders hash for a voxel's grain and key a lighting texel by
/// (trace.comp, mirror.comp, sheet.comp). A corner is a whole number of
/// shift cells, and no cell that is hashed is larger than one: nothing
/// is lost in the shift.
pub fn cell_of_world(q: [i32; 3], corner: [i32; 3], level: u32) -> [i32; 3] {
    [0, 1, 2].map(|a| q[a].wrapping_add(corner[a] >> level))
}

/// Origin for the floating-point coordinates used to draw a frame. It
/// follows the camera on a grid one root wide, independently of when the
/// streamer slides a tree. A stationary camera therefore keeps the same
/// subvoxel fraction on both sides of a shift. The nearest grid point
/// can be 1.5 widths from a root containing the camera. Allow two widths
/// before clamping, to keep even a distant fixed root representable.
pub fn draw_origin(eye: DVec3, tree: [i64; 3], size_vox: i64) -> [i64; 3] {
    if size_vox == 0 {
        return tree;
    }
    let width_m = size_vox as f64 * crate::VOXEL_SIZE_M as f64;
    let limit = size_vox.saturating_mul(2);
    std::array::from_fn(|i| {
        let nearest = (eye[i] / width_m).round() as i64;
        nearest.saturating_mul(size_vox)
            .clamp(tree[i].saturating_sub(limit), tree[i].saturating_add(limit))
    })
}

/// The eye as the shaders have it, for a camera that is to be at
/// `target` (metres of the world) in a window whose corner is at
/// `corner_m`: where it is in the window, in f32 - and the place of the
/// world that is, exactly, which is not `target` but within a step of
/// the f32 of it (2 mm on x and z at the window's middle, 4 mm past it).
///
/// Everything laid over the tree from the eye (bodies, the gases' grids,
/// the sheets' map, the particles' boxes) is to be laid from the second,
/// or it sits that far off the voxels and moves against them as the
/// camera does.
pub fn window_eye(target: DVec3, corner_m: DVec3) -> (Vec3, DVec3) {
    let seen = (target - corner_m).as_vec3();
    (seen, corner_m + seen.as_dvec3())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shader's lattice hash input for the cell (x, z), as svo.glsl
    /// writes it.
    fn hashed(x: i64, z: i64) -> u32 {
        (x as u32).wrapping_mul(LATTICE_X).wrapping_add((z as u32).wrapping_mul(LATTICE_Z))
    }

    /// From the world's origin nothing is added to anything: a picture
    /// drawn with no window moved is the picture it was.
    #[test]
    fn the_origin_adds_nothing() {
        for per_m in [(1.0f32 / 9.0) as f64, (1.0f32 / 47.0) as f64, 1.0 / 1.7f32 as f64, 1.0 / 0.19f32 as f64] {
            assert_eq!(lattice([0.0; 2], per_m), ([0.0; 2], 0));
        }
        assert_eq!(wind_phases([0.6, -0.8], 0.0123, [0; 2]), [0.0; 3]);
        assert_eq!(swash_phases([0.0; 2]), [0.0; 2]);
        assert_eq!(wrapped([0; 3]), [0; 3]);
        // (the key of a lighting texel, and the cell a grain is hashed
        // of, are the window's own numbers)
        for level in 0..=16 {
            assert_eq!(cell_of_world([1234, 5, 987_654], wrapped([0; 3]), level), [1234, 5, 987_654]);
        }
        // (and an f32 camera is the eye it was)
        let at = Vec3::new(30128.0, 1354.223, 30788.0);
        assert_eq!(window_eye(at.as_dvec3(), DVec3::ZERO), (at, at.as_dvec3()));
    }

    /// A place said from two corners is one cell of a lattice, and the
    /// same way into it - whether the corners are a shift cell apart or a
    /// thousand kilometres, and on either side of the origin.
    #[test]
    fn a_lattice_is_the_worlds_from_any_corner() {
        // (the world's place, metres; f64 has it to a nanometre here)
        let place = [1_003_217.613f64, -41_233.208];
        for per_m in [(1.0f32 / 9.0) as f64, (1.0f32 / 47.0) as f64, 1.0 / 1.7f32 as f64, 1.0 / 0.52f32 as f64, 1.0 / 0.19f32 as f64] {
            let truth = place.map(|p| p * per_m);
            let cell = truth.map(|t| t.floor() as i64);
            for corner_cells in [[244i64, -11], [245, -11], [245, -10], [0, 0], [-3, 7]] {
                let corner_m = corner_cells.map(|c| c as f64 * 4096.0);
                let (rest, k) = lattice(corner_m, per_m);
                assert!(rest.iter().all(|r| (0.0..1.0).contains(r)));
                // as the shader has it: the place from the corner, in
                // cells, with the rest added - then floored and hashed
                let seen = [0, 1].map(|a| (place[a] - corner_m[a]) * per_m + rest[a]);
                let (ix, iz) = (seen[0].floor() as i64, seen[1].floor() as i64);
                assert_eq!(hashed(ix, iz).wrapping_add(k), hashed(cell[0], cell[1]), "corner {corner_cells:?}, {per_m} cells a metre");
                for a in 0..2 {
                    let within = seen[a] - seen[a].floor();
                    assert!((within - (truth[a] - truth[a].floor())).abs() < 1e-6, "corner {corner_cells:?}: {within} into the cell");
                }
            }
        }
    }

    /// The whole cells a corner is along a lattice wrap as the hash's
    /// do: a million kilometres out the hash is still the world's.
    #[test]
    fn a_lattice_wraps_as_its_hash_does() {
        let per_m = 1.0 / 0.19f32 as f64;
        let corner_m = [4096.0 * 250_000_000.0, -4096.0 * 3.0];
        let (_, k) = lattice(corner_m, per_m);
        let whole = corner_m.map(|c| (c * per_m).floor());
        assert!(whole[0] > 4294967296.0);
        let low = |w: f64| w.rem_euclid(4294967296.0) as u64 as i64;
        assert_eq!(k, hashed(low(whole[0]), low(whole[1])));
    }

    /// The wind's waves at a place are the same turn of each from any
    /// corner; and reducing the corner first and scaling the rest - one
    /// number for all three - is not.
    #[test]
    fn the_winds_waves_are_reduced_each_by_itself() {
        let (dir, k) = ([0.8f32, 0.6], std::f32::consts::TAU * 0.0625 / 38.0 * 0.15915494);
        // (voxels of the world)
        let place = [16_052_113.0f64, -660_311.0];
        let waves = |p: [f64; 2]| {
            let along = (dir[0] as f64 * p[0] + dir[1] as f64 * p[1]) * k as f64;
            let across = (-dir[1] as f64 * p[0] + dir[0] as f64 * p[1]) * k as f64;
            [along, across * 0.37f32 as f64 + along * 0.21f32 as f64, along + across * 0.7f32 as f64]
        };
        let truth = waves(place).map(|w| w.rem_euclid(1.0));
        let near = |a: f64, b: f64| {
            let d = (a - b).rem_euclid(1.0);
            d.min(1.0 - d) < 1e-6
        };
        for corner_cells in [[244i64, -11], [245, -10], [0, 0], [-3, 7]] {
            let corner = corner_cells.map(|c| c * 65536);
            let phases = wind_phases(dir, k, corner);
            assert!(phases.iter().all(|p| (0.0..1.0).contains(p)));
            let seen = waves([place[0] - corner[0] as f64, place[1] - corner[1] as f64]);
            for w in 0..3 {
                assert!(near(seen[w] + phases[w], truth[w]), "corner {corner_cells:?}, wave {w}: {} for {}", seen[w] + phases[w], truth[w]);
            }
        }
        // (the tremble's turn is not the gust's turn and seven tenths of
        // the swell's: a corner's phases are not one another's)
        let p = wind_phases(dir, k, [245 * 65536, -10 * 65536]);
        assert!(!near(p[2], p[0] + 0.7 * p[1]));
    }

    #[test]
    fn wind_water_keeps_its_lattice_between_drawing_origins() {
        let dir = [0.8f32, -0.6];
        let sample = [3_427_815.75, -1_271_604.5];
        let time = 12_345.625;
        let direct = water_lattices(sample, dir, time);
        assert_ne!(direct, water_lattices(sample, dir, time + 0.25));
        for offset in [[-4096., 16.], [8192., 4096.], [-64., -16.]] {
            let [x, z] = offset;
            let [u, v] = dir.map(f64::from);
            let delta = [x * u + z * v, (z * u - x * v) * 0.625];
            let other = water_lattices([sample[0] - x, sample[1] - z], dir, time);
            for i in 0..3 {
                let scale = 1.0f32 / [4.25, 1.125, 0.3125][i];
                let (at, key) = other[i];
                let q = [0, 1].map(|k| f64::from(at[k]) + delta[k] * f64::from(scale));
                let hash = key.wrapping_add(hashed(q[0].floor() as i64, q[1].floor() as i64));
                assert_eq!(hash, direct[i].1);
                for k in 0..2 {
                    assert!((q[k].rem_euclid(1.) - f64::from(direct[i].0[k])).abs() < 1e-5);
                }
            }
        }
    }

    #[test]
    fn the_swash_is_the_worlds_from_any_corner() {
        let place = [1_003_217.613f64, -41_233.208];
        let waves = |p: [f64; 2]| [p[0] * 0.23f32 as f64 + p[1] * 0.31f32 as f64, p[0] * 0.9f32 as f64 - p[1] * 0.7f32 as f64];
        let truth = waves(place);
        for corner_cells in [[244i64, -11], [245, -10], [0, 0]] {
            let corner_m = corner_cells.map(|c| c as f64 * 4096.0);
            let phases = swash_phases(corner_m);
            let seen = waves([place[0] - corner_m[0], place[1] - corner_m[1]]);
            for w in 0..2 {
                // (the same place of the wave: a whole number of turns apart)
                let apart = (seen[w] + phases[w] - truth[w]).rem_euclid(std::f64::consts::TAU);
                assert!(apart.min(std::f64::consts::TAU - apart) < 1e-6, "corner {corner_cells:?}, wave {w}: {apart} apart");
            }
        }
    }

    /// A cell of the world is one cell from every corner it is seen
    /// from, at every size a cell can be - a texel's key, a grain - and
    /// its parents are that key shifted down, as the shaders take them.
    #[test]
    fn a_cell_is_the_worlds_from_any_corner() {
        // (a voxel of the world, the detailed tree's units)
        let voxel = [16_052_113i64, 21_700, -660_311];
        for level in 0..=16u32 {
            let truth = voxel.map(|v| (v >> level) as i32);
            for corner_cells in [[244i64, 0, -11], [245, -1, -10], [0, 0, 0], [-3, 1, 7]] {
                let corner = corner_cells.map(|c| c * 65536);
                let q = [0, 1, 2].map(|a| ((voxel[a] - corner[a]) >> level) as i32);
                let key = cell_of_world(q, wrapped(corner), level);
                assert_eq!(key, truth, "level {level}, corner {corner_cells:?}");
                for up in 1..=3 {
                    assert_eq!(key.map(|k| k >> up), voxel.map(|v| (v >> (level + up)) as i32));
                }
            }
        }
        // (the far tree's: cells of 16 m, shift cells of 16,384 of them)
        let far = [62_703i64, 84, -2_579];
        for level in 0..=14u32 {
            for corner_cells in [[4i64, 0, -1], [0, 0, 0]] {
                let corner = corner_cells.map(|c| c * 16384);
                let q = [0, 1, 2].map(|a| ((far[a] - corner[a]) >> level) as i32);
                assert_eq!(cell_of_world(q, wrapped(corner), level), far.map(|v| (v >> level) as i32));
            }
        }
    }

    /// A corner past where 32 bits wrap is still one corner to every
    /// place seen from it: two windows on either side of a shift agree.
    #[test]
    fn a_wrapped_corner_is_still_one_corner() {
        let voxel = [3_000_000_000i64 + 77_531, 21_700, 9];
        let truth = |level: u32, corner: [i64; 3]| {
            let q = [0, 1, 2].map(|a| ((voxel[a] - corner[a]) >> level) as i32);
            cell_of_world(q, wrapped(corner), level)
        };
        for level in [0u32, 3, 8, 16] {
            let a = truth(level, [45_776 * 65536, 0, 0]);
            let b = truth(level, [45_777 * 65536, 0, 0]);
            assert_eq!(a, b, "level {level}");
        }
    }

    /// The camera made the window's and back: what the shaders are given
    /// is within half a step of the f32 of where it was to be, and the
    /// eye that goes with it is that place of the world to the last bit.
    #[test]
    fn the_eye_is_the_windows_f32_and_back() {
        let target = DVec3::new(1_003_217.613_271, 1_354.223_457, -41_233.208_113);
        // (windows that have it about their middle, eight cells in)
        for corner_cells in [[237i64, 0, -18], [238, 0, -17], [237, -1, -18]] {
            let corner_m = DVec3::from(corner_cells.map(|c| c as f64 * 4096.0));
            let (seen, eye) = window_eye(target, corner_m);
            // (in the window: within 65.5 km of its corner on each axis)
            assert!(seen.max_element() < 65536.0 && seen.min_element() >= 0.0, "{seen:?}");
            let off = eye - target;
            for a in 0..3 {
                let step = (f32::from_bits(seen[a].to_bits() + 1) - seen[a]) as f64;
                assert!(off[a].abs() <= step * 0.5 + 1e-12, "axis {a}: {} off, a step is {step}", off[a]);
            }
            // back: the eye, seen from the same corner, is the same f32
            assert_eq!(window_eye(eye, corner_m), (seen, eye));
            // ... and from a window a shift cell on, on an axis where
            // that is the same or a finer step, the same place exactly
            let on = corner_m + DVec3::new(4096.0, 0.0, 0.0);
            let (seen_on, eye_on) = window_eye(eye, on);
            if seen_on.x.abs() <= seen.x.abs() {
                assert_eq!(eye_on, eye);
            }
        }
        // a place that is a whole number of sixteenths of a voxel is
        // exact from every corner that has it in its window
        let fine = DVec3::new(35_000.0 + 3.0 / 256.0, 60_000.0 + 1.0 / 256.0, 1.0 / 256.0);
        for corner in [DVec3::ZERO, DVec3::new(4096.0, 0.0, -4096.0), DVec3::new(-28672.0, 0.0, -61440.0)] {
            assert_eq!(window_eye(fine, corner).1, fine);
        }
    }

    #[test]
    fn owners_of_an_overlapping_voxel_draw_from_the_same_origin() {
        let size = 1 << 20;
        let shift = size / 16;
        let width_m = size as f64 * crate::VOXEL_SIZE_M as f64;
        for cell in -32..32 {
            let low = cell * shift;
            for fraction in [1.0 / 16.0, 0.5, 15.0 / 16.0] {
                let eye_m = low as f64 * crate::VOXEL_SIZE_M as f64 + fraction * width_m;
                let eye = DVec3::splat(eye_m);
                let want = (eye_m / width_m).round() as i64 * size;
                for by in [-shift, 0, shift] {
                    assert_eq!(draw_origin(eye, [low + by; 3], size), [want; 3]);
                }
            }
        }
    }

    #[test]
    fn a_moving_tree_preserves_the_eye_and_its_subvoxel_fraction() {
        let size = 1 << 20;
        let step = size / 16;
        for eye in [
            DVec3::new(30128.001953125, 1354.2227783203125, 30788.001953125),
            DVec3::new(29781.7, 1153.8, 30121.2),
            DVec3::new(-1_026_920.002, 1237.4, -29_688.003),
        ] {
            let width_m = size as f64 * crate::VOXEL_SIZE_M as f64;
            let origin = eye.to_array().map(|m| (m / width_m).round() as i64 * size);
            let render_at = DVec3::from(origin.map(|v| v as f64 * crate::VOXEL_SIZE_M as f64));
            let (seen, physical) = window_eye(eye, render_at);
            for axis in 0..3 {
                for by in [-step, step] {
                    let mut tree = origin;
                    tree[axis] += by;
                    assert_eq!(draw_origin(eye, tree, size), origin);
                    // The traversal receives one integer and one fraction.
                    // Applying its root offset to the integer cannot round
                    // any part of the fractional eye position.
                    let vox = seen[axis] / crate::VOXEL_SIZE_M;
                    let local = (vox.floor() as i64 - by) as f64 + (vox - vox.floor()) as f64;
                    assert_eq!((tree[axis] as f64 + local) * crate::VOXEL_SIZE_M as f64, physical[axis]);
                }
            }
        }
    }
}
