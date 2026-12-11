use super::*;
use std::collections::HashSet;

#[test]
fn dense_import_keeps_exact_bounds_bytes_and_pivot() {
    let size = [17, 5, 7];
    let bytes: Vec<_> = (0..17 * 5 * 7).map(|i| if i % 11 == 0 { 255 } else { (i % 5) as u8 }).collect();
    let model = VoxelModel::from_voxels(size, 16, bytes.clone()).unwrap().with_pivot([3.25, -1.0, 7.5]).unwrap();
    assert_eq!(model.dims(), [2, 1, 1]);
    assert_eq!(model.at([-1, 0, 0]), 0);
    assert_eq!(model.at([17, 4, 6]), 0);
    let copy = VoxelModel::bake(&model, 16).unwrap();
    assert_eq!(copy.grid(), model.grid());
    assert_eq!(copy.voxels(), bytes);
    let empty = VoxelModel::from_voxels([1, 2, 3], 64, vec![0; 6]).unwrap();
    assert_eq!(empty.grid().pivot, [0.5, 0.0, 1.5]);
}

struct Procedural;

impl Prefab for Procedural {
    fn dims(&self) -> [u32; 3] {
        [1, 2, 1]
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
        assert_eq!(cell, 1);
        assert!(o.iter().all(|v| v % 4 == 0));
        // Misses may leave arbitrary material bytes; only mask bits are authoritative.
        mats.fill(77);
        let mut mask = 0;
        for (i, m) in mats.iter_mut().enumerate() {
            let [x, y, z] = [o[0] + (i & 3) as i64, o[1] + (i >> 2 & 3) as i64, o[2] + (i >> 4) as i64];
            if x < 3 || (z == 15 && y > 21) {
                *m = if y > 15 { 255 } else { 19 };
                mask |= 1u64 << i;
            }
        }
        mask
    }
}

#[test]
fn procedural_bake_matches_fine_voxels_and_every_coarse_view() {
    let model = VoxelModel::bake(&Procedural, 16).unwrap();
    assert_eq!(model.grid(), PrefabGrid { size: [16, 32, 16], block: 16, pivot: [8., 0., 8.] });
    for z in 0..16 {
        for y in 0..32 {
            for x in 0..16 {
                let wanted = if x < 3 || (z == 15 && y > 21) {
                    if y > 15 {
                        255
                    } else {
                        19
                    }
                } else {
                    0
                };
                assert_eq!(model.at([x, y, z]), wanted);
            }
        }
    }
    let old = ModelLod::build(&Procedural, 16);
    let new = ModelLod::build(&model, 16);
    for size in [4, 16, 64] {
        for y in (0..32).step_by(size as usize) {
            for z in (0..16).step_by(size as usize) {
                for x in (0..16).step_by(size as usize) {
                    let p = [x, y, z];
                    assert_eq!(new.cell(p, size), old.cell(p, size));
                }
            }
        }
        assert_eq!(new.gain(size), old.gain(size));
    }
    let (before, after) = (old.band(0, 64), new.band(0, 64));
    assert_eq!((before.area, before.mats, before.share), (after.area, after.mats, after.share));
}

#[test]
fn every_cube_rotation_keeps_each_voxel_about_the_authored_pivot() {
    let size = [2, 3, 5];
    let model =
        VoxelModel::from_fn(size, 16, |x, y, z| (1 + x + 2 * y + 6 * z) as u8).with_pivot([-0.25, 2.5, 1.75]).unwrap();
    let all: HashSet<_> = AxisRotation::all().collect();
    assert_eq!(all.len(), 24);
    for rot in [glam::Quat::from_rotation_x(0.1), glam::Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)] {
        assert!(AxisRotation::from_quat(rot).is_none());
    }
    assert_eq!(
        AxisRotation::from_quat(glam::Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2)).unwrap().axes(),
        [-3, 2, 1]
    );
    assert!(all.contains(&AxisRotation::IDENTITY));
    assert!(AxisRotation::from_axes([-1, 2, 3]).is_none());
    assert!(AxisRotation::from_axes([2, 2, 3]).is_none());
    for turn in all {
        assert_eq!(AxisRotation::from_axes(turn.axes()), Some(turn));
        let axes = turn.axes();
        let rows = axes.map(|n| {
            let mut axis = glam::Vec3::ZERO;
            axis[n.unsigned_abs() as usize - 1] = f32::from(n.signum());
            axis
        });
        let q = glam::Quat::from_mat3(&glam::Mat3::from_cols(rows[0], rows[1], rows[2]).transpose());
        assert_eq!(AxisRotation::from_quat(q), Some(turn));
        assert_eq!(AxisRotation::from_quat(-q), Some(turn));
        let rotated = model.rotated(turn).unwrap();
        let grid = rotated.grid();
        assert_eq!(grid.size, axes.map(|a| size[a.unsigned_abs() as usize - 1]));
        for z in 0..size[2] {
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let p = [x, y, z];
                    let local: [f64; 3] = std::array::from_fn(|i| p[i] as f64 + 0.5 - model.grid().pivot[i]);
                    let turned = axes.map(|a| local[a.unsigned_abs() as usize - 1] * f64::from(a.signum()));
                    let to = std::array::from_fn(|i| (turned[i] + grid.pivot[i]).floor() as i64);
                    assert_eq!(rotated.at(to), model.at(p.map(i64::from)));
                }
            }
        }
    }
}

#[test]
fn rotated_lods_follow_the_turned_materials_and_directional_cover() {
    let model = VoxelModel::from_fn([4; 3], 16, |x, y, _| {
        if x != 0 {
            0
        } else if y < 2 {
            246
        } else {
            230
        }
    });
    // Local X becomes world Y, so the thin vertical wall becomes horizontal.
    let rotated = model.rotated(AxisRotation::from_axes([2, 1, -3]).unwrap()).unwrap();
    let (old, new) = (ModelLod::build(&model, 16), ModelLod::build(&rotated, 16));
    for size in [4, 16, 64] {
        let (a, b) = (old.cell([0; 3], size), new.cell([0; 3], size));
        assert_eq!(b.cover, [a.cover[1], a.cover[0], a.cover[2]]);
        assert_eq!(b.mats, a.mats);
        assert_eq!(b.share, a.share);
    }
    assert_eq!(new.cell([0; 3], 4).cover, [64, 255, 64]);
    assert_eq!((old.band(0, 64).area, new.band(0, 64).area), (4., 16.));
}

#[test]
fn invalid_model_sizes_and_metadata_fail_before_allocation_or_sampling() {
    for (size, block) in [([0, 1, 1], 16), ([u32::MAX; 3], 16), ([1; 3], 0), ([1; 3], 32), ([1; 3], 1 << 62)] {
        assert!(VoxelModel::from_voxels(size, block, Vec::new()).is_err());
    }
    assert!(VoxelModel::from_voxels([2, 2, 2], 16, vec![1; 7]).is_err());
    assert!(VoxelModel::from_voxels([1; 3], 16, vec![0]).unwrap().with_pivot([0., f64::NAN, 0.]).is_err());

    struct Malformed([u32; 3], Option<PrefabGrid>);
    impl Prefab for Malformed {
        fn dims(&self) -> [u32; 3] {
            self.0
        }
        fn voxel_grid(&self) -> Option<PrefabGrid> {
            self.1
        }
        fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            panic!("invalid grid was sampled")
        }
    }
    assert!(VoxelModel::bake(&Malformed([u32::MAX; 3], None), 16).is_err());
    let grid = PrefabGrid { size: [17; 3], block: 16, pivot: [0.; 3] };
    assert!(VoxelModel::bake(&Malformed([1; 3], Some(grid)), 16).is_err());
    assert!(VoxelModel::bake(&Malformed([2; 3], Some(grid)), 64).is_err());
}

#[test]
fn arbitrary_turn_stays_on_the_world_lattice_about_an_offset_pivot() {
    let m = VoxelModel::from_fn([1, 2, 9], 16, |_, y, z| if y == 1 && z == 8 { 211 } else { 3 })
        .with_pivot([0.125, 0., 1.25]).unwrap();
    let q = glam::Quat::from_rotation_y(0.63) * glam::Quat::from_rotation_x(0.27);
    let phase = [0.3, 0.125, 0.875];
    let turned = m.transformed(q, 1.5, phase).unwrap();
    let corner = [0, 1, 2].map(|a| phase[a] - turned.pivot[a]);
    assert!(corner.iter().all(|v| (v - v.round()).abs() < 1e-12));
    let p = glam::DVec3::from_array([0.5, 1.5, 8.5]) - glam::DVec3::from_array(m.pivot);
    let end = (q.as_dquat().normalize() * (p * 1.5) + glam::DVec3::from_array(turned.pivot)).floor().as_i64vec3().to_array();
    assert_eq!(turned.at(end), 211);
    assert_eq!(turned.at([0; 3]), 0);
    assert_ne!(turned.grid().size, m.grid().size);
    assert!(turned.voxels().contains(&211));
}

/// Release CPU timing for generating a new model variant during a transform drag.
#[test]
#[ignore]
fn large_model_transform_profile() {
    use std::{hint::black_box, time::Instant};
    for (name, size) in [("gallery", [256, 128, 256]), ("striped", [96; 3])] {
        let model = VoxelModel::from_fn(size, 16, |x, y, z| {
            if name == "striped" { return if (x + y + z) % 2 == 0 { 21 } else { 42 }; }
            if y % 32 < 2 || (x % 32 < 2 && z % 32 < 2) { 21 }
            else if (x == 0 || z == 0) && y % 32 >= 18 { 42 } else { 0 }
        }).with_pivot([2.5, 0., 4.5]).unwrap();
        for (label, yaw, scale) in [("scale", 0., 1.125), ("quarter turn and scale", std::f32::consts::FRAC_PI_2, 1.125),
            ("free turn", 0.25, 1.)] {
            let mut samples = Vec::new();
            let mut hash = 0;
            for i in 0..13 {
                let start = Instant::now();
                let out = model.transformed(glam::Quat::from_rotation_y(yaw), scale, [0.25, 0., 0.5]).unwrap();
                let elapsed = start.elapsed();
                if i == 0 {
                    use std::hash::{DefaultHasher, Hash, Hasher};
                    let mut h = DefaultHasher::new();
                    out.voxels().hash(&mut h);
                    hash = h.finish();
                } else { samples.push(elapsed); }
                black_box(&out);
            }
            samples.sort();
            eprintln!("{name} {label} median {:?} worst {:?} hash {hash:016x}", samples[6], samples[11]);
        }
    }
}

#[test]
fn turned_and_scaled_grids_match_cell_centre_sampling() {
    let model = VoxelModel::from_fn([5, 9, 7], 16, |x, y, z| (x + 7 * y + 21 * z) as u8)
        .with_pivot([-1.5, 4.25, 8.])
        .unwrap();
    for turn in AxisRotation::all() {
        let turned = model.rotated(turn).unwrap();
        for scale in [0.01, 0.6, 1., 1.125, 2.5] {
            let grid = turned.grid().scaled(scale).unwrap();
            let output = model.resample_axes(turn, scale).unwrap();
            assert_eq!(output.grid(), grid);
            let source = |i: u32, axis: usize| {
                (((f64::from(i) + 0.5) / f64::from(scale)).floor() as i64).min(turned.size[axis] - 1)
            };
            let expected = VoxelModel::from_fn(grid.size, 16, |x, y, z| {
                turned.at([source(x, 0), source(y, 1), source(z, 2)])
            });
            assert_eq!(output.voxels(), expected.voxels());
        }
    }
    let wide = VoxelModel::from_fn([529, 31, 19], 16, |x, y, z| ((x + 7 * y + 19 * z) % 253) as u8);
    let out = wide.scaled(1.125).unwrap();
    for (i, &m) in out.voxels().iter().enumerate() {
        let i = i as i64;
        let [w, h, _] = out.size;
        let xyz = [i % w, i / w % h, i / (w * h)];
        let sample = std::array::from_fn(|a| {
            (((xyz[a] as f64 + 0.5) / 1.125).floor() as i64).min(wide.size[a] - 1)
        });
        assert_eq!(m, wide.at(sample));
    }

}

#[test]
fn parallel_turn_keeps_source_order_at_colliding_materials() {
    let model = VoxelModel::from_fn([513, 19, 31], 16, |x, y, z| {
        if (x + 7 * y + 13 * z) % 5 < 2 { (1 + (x + z * 3) % 247) as u8 } else { 0 }
    }).with_pivot([4.3, 0.2, -1.25]).unwrap();
    let yaw = glam::Quat::from_rotation_y(0.43);
    compare_scalar_turn(&model, glam::Quat::from_rotation_x(-0.36) * yaw, 0.78, true);
    // Pure yaw can reuse a column across many rows. Shrinking merges
    // several source rows into each destination, enlarging can skip rows.
    compare_scalar_turn(&model, yaw, 0.52, true);
    compare_scalar_turn(&model, -yaw, 1., false);
    compare_scalar_turn(&model, glam::Quat::from_rotation_y(-1.91), 1.17, false);
}

fn compare_scalar_turn(model: &VoxelModel, rotation: glam::Quat, scale: f32, expect_collision: bool) {
    let phase = glam::DVec3::new(0.03, 0.85, 0.25);
    let actual = model.transformed(rotation, scale, phase.to_array()).unwrap();
    // Independent scalar reference. Forward-sampled voxels fill holes in
    // source order, including collisions across parallel job boundaries.
    let q = rotation.as_dquat().normalize();
    let pivot = glam::DVec3::from(model.pivot);
    let low = (phase - glam::DVec3::from(actual.pivot)).round();
    let size = actual.grid().size;
    let mut expected = VoxelModel::from_fn(size, 16, |x, y, z| {
        let centre = low + glam::DVec3::new(f64::from(x) + 0.5, f64::from(y) + 0.5, f64::from(z) + 0.5);
        let v = pivot + (q.conjugate() * (centre - phase)) / f64::from(scale);
        model.at(v.floor().as_i64vec3().to_array())
    });
    let mut claimed = std::collections::HashSet::new();
    let mut collisions = 0;
    for z in 0..model.size[2] {
        for y in 0..model.size[1] {
            for x in 0..model.size[0] {
                let m = model.at([x, y, z]);
                if m == 0 { continue; }
                let centre = glam::DVec3::new(x as f64 + 0.5, y as f64 + 0.5, z as f64 + 0.5);
                let v = (phase + q * ((centre - pivot) * f64::from(scale)) - low).floor().as_i64vec3();
                let [xx, yy, zz] = [0, 1, 2].map(|a| v[a].clamp(0, i64::from(size[a]) - 1));
                let cell = (xx + expected.size[0] * (yy + expected.size[1] * zz)) as usize;
                if expected.vox[cell] == 0 {
                    expected.vox[cell] = m;
                    claimed.insert(cell);
                } else if claimed.contains(&cell) && expected.vox[cell] != m {
                    collisions += 1;
                }
            }
        }
    }
    if expect_collision { assert!(collisions > 0); }
    assert_eq!(actual.voxels(), expected.voxels());
}

#[test]
fn dense_lods_equal_sampled_occupancy_exposure_and_calibration() {
    // This adapter forces the independent procedural builder to sample the
    // same grid. Compare every cell, including the padded edges.
    struct Sampled<'a>(&'a VoxelModel);
    impl Prefab for Sampled<'_> {
        fn dims(&self) -> [u32; 3] {
            self.0.dims()
        }
        fn sample_block(&self, o: [i64; 3], c: i64, m: &mut [u8; 64], n: &mut [f32; 3]) -> u64 {
            self.0.sample_block(o, c, m, n)
        }
    }
    for (shape, size, block) in [
        (0, [17, 33, 35], 16),
        (1, [65, 79, 69], 16),
        (2, [45, 47, 37], 16),
        (3, [16, 16, 16], 16),
        (4, [1, 1, 1], 16),
        (5, [17, 23, 19], 64),
    ] {
        let model = VoxelModel::from_fn(size, block, |x, y, z| match shape {
            0 => 251,
            1 if (x * 3 + y * 13 + z * 7) % 173 == 1 => 203,
            1 => 0,
            2 | 5 if (x * y + y * z + x * z) % 7 > 2 => {
                1 + ((x * 37 + y * 11 + z * 71) % 255) as u8
            }
            3 if x < 8 => 255,
            3 => 1,
            _ => 0,
        });
        let reference = ModelLod::build(&Sampled(&model), block);
        model.prepare_lod();
        let actual = model.lod.get().unwrap();
        assert_eq!(actual.solid, reference.solid);
        assert_eq!(actual.levels, reference.levels);
        assert_eq!(actual.gain, reference.gain);
        assert_eq!(actual.bands.len(), reference.bands.len());
        for (aa, rr) in actual.bands.iter().zip(&reference.bands) {
            assert_eq!(aa.len(), rr.len());
            for (a, r) in aa.iter().zip(rr) {
                assert_eq!(
                    (a.area.to_bits(), a.mats, a.share),
                    (r.area.to_bits(), r.mats, r.share)
                );
            }
        }
        for size in [64, 256] {
            assert_eq!(
                actual.cell([0, 0, 0], size),
                reference.cell([0, 0, 0], size)
            );
        }
    }
}
