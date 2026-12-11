use anyhow::Result;
use glam::DVec3;
use std::path::Path;
use voxel_scene::{animation::Animations, Layer, Overrides, Registry, Scene, Stack};

const FILE: &str = include_str!("../../../assets/scenes/walker/walker.scene.ron");
fn load(text: &str) -> Result<Animations> {
    let reg = Registry::core();
    let over = Overrides::default();
    let layer = Layer::parse(Path::new("walker.scene.ron"), text)?;
    let scene = Scene::of(Stack::open_layer(layer, &reg, &over)?, &reg, &over)?;
    assert!(!scene.simulates());
    let mut animations = scene.animations()?;
    for actor in &mut animations.actors {
        actor.root.at = [0.; 3];
    }
    Ok(animations)
}

#[test]
fn duplicate_delete_and_undo_update_actors_with_the_same_compiled_models() -> Result<()> {
    let reg = Registry::core();
    let over = Overrides::default();
    let layer = Layer::parse(Path::new("walker.scene.ron"), FILE)?;
    let mut scene = Scene::of(Stack::open_layer(layer, &reg, &over)?, &reg, &over)?;
    let mut a = scene.animations()?;
    let original = scene.id("worker").unwrap();
    let (change, copy) = scene.duplicate_branch(original)?;
    scene.apply(change)?;
    a.sync_instances(&scene)?;
    assert_eq!(a.actors.len(), 2);
    assert!(a.actors.iter().any(|actor| actor.id == copy));
    let undo = scene.apply(scene.delete_branch(original)?)?;
    scene.apply(scene.delete_branch(copy)?)?;
    a.sync_instances(&scene)?;
    assert!(a.actors.is_empty());
    scene.apply(undo)?;
    a.sync_instances(&scene)?;
    assert_eq!(a.actors[0].id, original);
    assert_eq!(a.models().count(), 11);
    Ok(())
}

#[test]
fn hierarchy_rotates_about_joint_interpolates_and_wraps_in_either_direction() -> Result<()> {
    let a = load(FILE)?;
    assert_eq!(a.actors.len(), 1);
    assert_eq!(a.models().count(), 11);
    let (mut zero, mut mid, mut opposite) = (Vec::new(), Vec::new(), Vec::new());
    a.pose(0., &mut zero)?;
    a.pose(0.25, &mut mid)?;
    a.pose(0.5, &mut opposite)?;
    assert_eq!(mid.len(), 16);
    // The midpoint upper leg is upright. Its child shin follows the knee joint.
    let leg = 8;
    let shin = 9;
    assert!((mid[leg].rotation * DVec3::Y).abs_diff_eq(DVec3::Y, 1e-6));
    for poses in [&zero, &mid, &opposite] {
        assert!(
            (poses[leg].joint + poses[leg].rotation * (DVec3::NEG_Y * 0.3125))
                .abs_diff_eq(poses[shin].joint, 1e-9)
        );
        assert_eq!(
            Animations::bounds(poses, poses[0].entity).unwrap().lo[1],
            0.
        );
    }
    assert!(
        (zero[shin].joint - zero[leg].joint).x * (opposite[shin].joint - opposite[leg].joint).x
            < 0.
    );
    for t in [-2_000_000.0 + 0.25, -1.75, 2.25, 2_000_000.25] {
        let mut sample = Vec::new();
        a.pose(t, &mut sample)?;
        for (l, r) in mid.iter().zip(sample) {
            assert_eq!(l.joint, r.joint);
            assert_eq!(l.rotation, r.rotation);
        }
    }
    let once = load(&FILE.replace("looping: true", "looping: false"))?;
    once.pose(3., &mut mid)?;
    once.pose(100., &mut opposite)?;
    assert_eq!(mid[shin].joint, opposite[shin].joint);
    Ok(())
}

#[test]
fn posed_voxel_picking_and_ground_plane_remain_exact_at_signed_204_km() -> Result<()> {
    let mut a = load(FILE)?;
    let mut local = Vec::new();
    a.pose(0.25, &mut local)?;
    let view = local[5].joint + local[5].rotation * (DVec3::new(0.03125, 0.03125, 0.));
    let d = DVec3::NEG_X;
    let hit = a.pick(&local, view + DVec3::X * 3., d, 5.)?.unwrap();
    assert_eq!(hit.part, 5);
    assert_eq!(hit.material, 4);
    assert!(a
        .pick(&local, view + DVec3::Y * 3., DVec3::X, 5.)?
        .is_none());
    for sign in [-1., 1.] {
        let shift = DVec3::new(sign * 204_800.03125, 12.0625, -sign * 204_800.0625);
        a.actors[0].root.at = shift.to_array();
        let mut far = Vec::new();
        a.pose(0.25, &mut far)?;
        let bound = Animations::bounds(&far, a.actors[0].id).unwrap();
        assert!((bound.lo[1] - shift.y).abs() < 1e-10);
        for (old, new) in local.iter().zip(&far) {
            assert!((new.joint - shift).abs_diff_eq(old.joint, 1e-9));
        }
        let seen = a.pick(&far, view + shift + DVec3::X * 3., d, 5.)?.unwrap();
        assert_eq!(
            (seen.entity, seen.part, seen.material),
            (hit.entity, hit.part, hit.material)
        );
        assert!((seen.distance_m - hit.distance_m).abs() < 1e-9);
        assert!(a
            .pick(&far, view + shift + DVec3::X * 3., d, 0.5)?
            .is_none());
    }
    Ok(())
}

#[test]
fn sparse_rotated_parts_ground_on_an_occupied_cell_and_keep_empty_corners_pickable_through(
) -> Result<()> {
    let mut a = load(
        &FILE
            .replace(
                "size: (5, 10, 8), material: \"shell\"",
                "radius: 3.0, material: \"shell\"",
            )
            .replacen("core:box", "core:ball", 1),
    )?;
    a.actors[0].root.rot = glam::Quat::from_rotation_z(0.43);
    let mut poses = Vec::new();
    a.pose(0.25, &mut poses)?;
    let models: Vec<_> = a.models().collect();
    for p in &poses {
        let (dims, mats) = models[p.model];
        let sx = dims[0] as usize;
        let sy = dims[1] as usize;
        let up = p.rotation.conjugate() * DVec3::Y;
        let mut lowest = f64::INFINITY;
        for (i, &m) in mats.iter().enumerate() {
            if m == 0 {
                continue;
            }
            let centre = (DVec3::new((i % sx) as f64, (i / sx % sy) as f64, (i / sx / sy) as f64)
                + DVec3::splat(0.5))
                / 16.;
            lowest =
                lowest.min(p.joint.y + up.dot(centre - p.pivot_m) - up.abs().element_sum() / 32.);
        }
        assert!((lowest - p.bounds.lo[1]).abs() < 1e-9);
    }
    let ball = poses[0];
    let from = ball.joint + ball.rotation * (DVec3::new(-1., 0.03125, 0.03125) - ball.pivot_m);
    assert!(a
        .pick(&poses[..1], from, ball.rotation * DVec3::X, 2.)?
        .is_none());
    Ok(())
}

#[test]
fn rejects_missing_assets_bad_hierarchies_and_ambiguous_times() {
    for (from, to) in [
        ("parent: Some(\"torso\")", "parent: Some(\"missing\")"),
        ("clip: \"march\"", "clip: \"missing\""),
        ("t: 0.5, rot:", "t: 0.0, rot:"),
        ("model: \"shoe\"", "model: \"missing\""),
        ("seconds: 2.0", "seconds: 0.0"),
    ] {
        assert!(load(&FILE.replace(from, to)).is_err(), "{from}");
    }
}

#[test]
#[ignore = "release CPU pose costs"]
fn measure_rigid_pose() -> Result<()> {
    let a = load(FILE)?;
    let mut p = Vec::new();
    let mut t = Vec::new();
    for i in 0..15000 {
        let start = std::time::Instant::now();
        a.pose(i as f64 / 250., &mut p)?;
        std::hint::black_box(&p);
        let ns = start.elapsed().as_nanos();
        if i >= 1000 {
            t.push(ns)
        }
    }
    t.sort_unstable();
    eprintln!(
        "{} parts {} warm poses, p50 {:.3} us p99 {:.3} us",
        p.len(),
        t.len(),
        t[t.len() / 2] as f64 / 1e3,
        t[t.len() * 99 / 100] as f64 / 1e3
    );
    Ok(())
}
