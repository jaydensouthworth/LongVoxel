use anyhow::Result;
use glam::DVec3;
use std::path::Path;
use voxel_engine::{crowd::Frame, types::Camera};
use voxel_scene::{
    crowd::{IdMint, Unit},
    spatial::{Selection, SelectionFrustum},
    Id, Layer, Overrides, Registry, Scene, Stack,
};

const SOURCE: &str = include_str!("../../../assets/scenes/muster/muster.scene.ron");
const COUNT: usize = 32_768;
const VIEW: [u32; 2] = [2560, 1440];
const DT: f64 = 1. / 60.;

fn scene(body: &str) -> Result<Scene> {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/muster/muster.scene.ron");
    let reg = Registry::core();
    let over = Overrides::default();
    Scene::of(
        Stack::open_layer(Layer::parse(&file, body)?, &reg, &over)?,
        &reg,
        &over,
    )
}
fn overview() -> Camera {
    Camera {
        pos: DVec3::new(366., 274., 512.),
        yaw: 0.,
        pitch: (-66.5_f32).to_radians(),
        fov_y: 60_f32.to_radians(),
    }
}

#[test]
fn one_rig_and_a_full_screen_of_independent_entities() -> Result<()> {
    let s = scene(SOURCE)?;
    let ids = IdMint::new();
    let first = ids.mint();
    let mut units = s.crowd_with(&ids)?;
    assert_eq!(units.len(), COUNT);
    assert_eq!(units.models().len(), 1);
    let asset = &units.models()[0];
    assert_eq!(asset.triangle_count(), 192);
    assert_eq!(asset.part_count(), 16);
    assert!(asset.bytes() < 10 * 1024 * 1024);
    assert_eq!(units.world().ids().len(), COUNT);
    assert!(units.unit(first).is_none());
    assert_eq!(ids.mint().0, first.0 + COUNT as u64 + 1);
    let mut frame = Frame::default();
    for pitch in [-0.05, 0., 0.05] {
        for yaw in [-0.06, 0., 0.06] {
            let mut camera = overview();
            camera.yaw += yaw;
            camera.pitch += pitch;
            units.frame(camera, VIEW, 1., &mut frame)?;
            let stats = frame.counts();
            assert_eq!(stats.distant, COUNT, "{pitch} {yaw} {stats:?}");
            assert_eq!(stats.total(), COUNT);
        }
    }
    let mut all = Vec::new();
    let volume = SelectionFrustum::new(&overview(), VIEW, [0., 0.], [2560., 1440.], 0., 2000.)?;
    units.select(&volume, Selection::Contained, 1., &mut all)?;
    assert_eq!(all.len(), COUNT);
    assert!(all.windows(2).all(|ids| ids[0] < ids[1]));
    let id = all[0];
    let other = all[1];
    let at = units.unit(id).unwrap().position();
    let other_at = units.unit(other).unwrap().position();
    let formation = units.formation(id);
    assert_eq!(formation, s.id("lake.1"));
    assert_eq!(units.team(id), Some(1));
    assert_eq!(units.team(all[COUNT - 1]), Some(2));
    assert_eq!(
        units
            .pick(at + DVec3::Y * 5., -DVec3::Y, 5., 1.)?
            .unwrap()
            .id,
        id
    );
    assert!(units.pick(at + DVec3::Y * 5., -DVec3::Y, 1., 1.)?.is_none());
    let eye = Camera {
        pos: at + DVec3::new(-4., 1., 0.),
        yaw: 0.,
        pitch: 0.,
        fov_y: 1.,
    };
    units.frame(eye, VIEW, 0.5, &mut frame)?;
    let stats = frame.counts();
    assert!(
        stats.geometry > 256 && stats.distant > 256 && stats.culled > 256,
        "{stats:?}"
    );
    assert_eq!(stats.total(), COUNT);

    let owner = units.world().by_id(id).unwrap();
    units.world_mut().insert(owner, 42_u16);
    units.unit_mut(id).unwrap().set_selected(true);
    assert!(units.move_by(&[id, Id(0)], DVec3::Z).is_err());
    assert!(units.unit(id).unwrap().on_patrol());
    units.move_by(&[id, id], DVec3::Z)?;
    assert_eq!(units.unit(id).unwrap().destination(), at + DVec3::Z);
    units.step_with(DT, |who, _, to| (who != id).then_some(to))?;
    assert_eq!(units.unit(id).unwrap().position(), at);
    assert!(units.unit(other).unwrap().position().x > other_at.x);
    units.step(DT)?;
    let z = units.unit(id).unwrap().interpolated(0.5).z;
    assert!((z - at.z - 0.5 * 1.4 * DT).abs() < 1e-8);
    for _ in 0..50 {
        units.step(DT)?;
    }
    assert_eq!(units.unit(id).unwrap().position(), at + DVec3::Z);
    assert!(units.unit(id).unwrap().selected());
    assert_eq!(*units.world().get::<u16>(owner).unwrap(), 42);
    // No dense index, formation member or GPU batch is an identity.
    assert!(units.world_mut().despawn(owner));
    let reused = units.world_mut().spawn(((),));
    assert_eq!(owner.index, reused.index);
    assert_ne!(owner, reused);
    assert!(units.unit(id).is_none());
    units.frame(overview(), VIEW, 0., &mut frame)?;
    assert_eq!(frame.counts().submitted(), COUNT - 1);
    Ok(())
}

#[test]
fn bad_dimensions_and_materials_do_not_reserve_units() -> Result<()> {
    let ids = IdMint::new();
    for (from, to) in [
        ("(32, 64)", "(0,64)"),
        ("(32, 64)", "(4294967295,64)"),
        ("(32, 64)", "(4096,1024)"),
        ("stride_m: 3.0", "stride_m: 0.0"),
        (r#"("shell", "lake")"#, r#"("shell", "missing")"#),
        ("rot: Yaw(0.0)", "rot: YawPitch(5.0,1.0)"),
        (r#"clip: "march""#, r#"clip: "missing""#),
    ] {
        let changed = SOURCE.replacen(from, to, 1);
        assert_ne!(changed, SOURCE);
        assert!(
            scene(&changed).and_then(|s| s.crowd_with(&ids)).is_err(),
            "{to}"
        );
    }
    assert_eq!(ids.mint().0, Id::SESSION + 1);
    Ok(())
}

#[test]
#[ignore = "release throughput, simulation and render preparation only"]
fn measure_muster() -> Result<()> {
    use std::time::Instant;
    for count in [COUNT, COUNT * 2] {
        let s = scene(&SOURCE.replace("(32, 64)", &format!("(32, {})", count / 512)))?;
        let start = Instant::now();
        let mut crowd = s.crowd()?;
        eprintln!(
            "{} units, {} bytes of shared surfaces, poses and views, {:.3} ms startup",
            crowd.len(),
            crowd.models()[0].bytes(),
            start.elapsed().as_secs_f64() * 1e3
        );
        assert_eq!(crowd.world().read::<Unit>().len(), count);
        let mut frame = Frame::default();
        let mut clock = vec![];
        let mut draw = vec![];
        let mut total = vec![];
        let mut camera = overview();
        if count > COUNT {
            camera.pos.y += 200.;
            camera.pos.x -= 110.;
        }
        for i in 0..1650 {
            camera.yaw = 0.06 * (i as f32 * 0.007).sin();
            let a = Instant::now();
            crowd.step(DT)?;
            let b = Instant::now();
            crowd.frame(camera, VIEW, (i % 100) as f32 / 100., &mut frame)?;
            std::hint::black_box(&frame);
            let c = Instant::now();
            assert_eq!(frame.counts().submitted(), count);
            if i >= 150 {
                clock.push((b - a).as_nanos());
                draw.push((c - b).as_nanos());
                total.push((c - a).as_nanos());
            }
        }
        for (name, v) in [
            ("step", &mut clock),
            ("prepare", &mut draw),
            ("both", &mut total),
        ] {
            v.sort_unstable();
            eprintln!(
                "{count} {name} median {:.3} p99 {:.3} ms",
                v[v.len() / 2] as f64 * 1e-6,
                v[v.len() * 99 / 100] as f64 * 1e-6
            );
        }
    }
    Ok(())
}

#[test]
fn patrol_seek_matches_replay_across_turns_and_signed_world_positions() -> Result<()> {
    let source = SOURCE
        .replace("(32, 64)", "(1, 1)")
        .replace("(396, 8, 374)", "(-2000000, 8, 2000000)")
        .replace(
            "patrol: [(14.0, 0, 0)]",
            "patrol: [(1.37, 0, 0), (1.37, 0.2, 1.43), (0, 0.2, 1.43)]",
        );
    let s = scene(&source)?;
    let (mut play, mut seek) = (s.crowd()?, s.crowd()?);
    let mut previous = 0;
    for tick in [0, 1, 30, 59, 60, 61, 120, 290, 624, 1218, 1999, 5221, 9000] {
        for _ in previous..tick {
            play.step(DT)?;
        }
        previous = tick;
        seek.seek_patrol(tick, DT)?;
        for (_, unit) in play.world().read::<Unit>().iter() {
            let other = seek.unit(unit.id()).unwrap();
            let same = |a: DVec3, b: DVec3| {
                assert!(
                    a.distance(b) < 1e-6,
                    "tick {tick}, {:?}: {a:?} != {b:?}",
                    unit.id()
                )
            };
            same(other.position(), unit.position());
            same(other.interpolated(0.25), unit.interpolated(0.25));
            same(other.destination(), unit.destination());
            assert!(other.facing().distance(unit.facing()) < 1e-5, "tick {tick}");
        }
    }
    seek.seek_patrol(1_000_000_000, DT)?;
    assert!(seek
        .world()
        .read::<Unit>()
        .iter()
        .all(|(_, u)| u.position().is_finite()));
    Ok(())
}

#[test]
fn grounded_orders_route_around_a_voxel_wall_and_reject_a_crater() -> Result<()> {
    use glam::{DVec2, Vec3Swizzles};
    use voxel_engine::edit::Shape;
    use voxel_scene::crowd::PathSearch;
    let source = SOURCE.replace("(32, 64)", "(1, 1)").replacen(
        "rig: \"worker\"",
        "grounded: true, rig: \"worker\"",
        1,
    );
    let s = scene(&source)?;
    let voxels = s.voxels()?;
    voxels.edit(|layer| {
        layer.fill(
            Shape::Box {
                lo: [402 * 16, 128, 372 * 16],
                hi: [403 * 16 - 1, 172, 376 * 16 - 1],
            },
            1,
        );
        layer.fill(
            Shape::Box {
                lo: [394 * 16, 0, 377 * 16],
                hi: [398 * 16 - 1, 145, 380 * 16 - 1],
            },
            0,
        );
    });
    let mut play = s.crowd()?;
    let stats = play.walk_stats();
    assert_eq!(stats.grounded, 1);
    assert_eq!(stats.diverted, 1);
    let id = play.world().read::<Unit>().iter().next().unwrap().1.id();
    let map = play.walk_map(id).unwrap();
    let at = play.unit(id).unwrap().position();
    let goal = at + DVec3::X * 14.;
    assert!(!map.walkable(DVec2::new(402.5, 374.)));
    assert!(!map.walkable(DVec2::new(396., 378.)));
    assert!(!map.straight(at.xz(), goal.xz()));
    let mut search = PathSearch::default();
    assert!(play
        .navigate_to(id, DVec3::new(396., 8., 378.), &mut search)
        .is_err());
    assert!(play.unit(id).unwrap().on_patrol());
    let mut worst = 0f64;
    for tick in 1..=1500 {
        play.step(DT)?;
        let u = play.unit(id).unwrap();
        let p = u.position();
        assert!(play.walk_map(id).unwrap().walkable(p.xz()));
        worst = worst.max((p.z - at.z).abs());
        if tick % 91 == 0 {
            drop(u);
            play.seek_patrol(tick, DT)?;
            assert!(play.unit(id).unwrap().position().distance(p) < 1e-7);
        }
    }
    assert!(worst > 2.);
    play.seek_patrol(0, DT)?;
    play.navigate_to(id, goal, &mut search)?;
    for _ in 0..1000 {
        play.step(DT)?;
    }
    assert!(play.unit(id).unwrap().position().distance(goal) < 1e-7);
    assert!(!play.unit(id).unwrap().on_patrol());
    Ok(())
}

#[test]
fn distant_disjoint_maps_and_diagonal_corners_are_safe() -> Result<()> {
    use glam::{DVec2, Vec3Swizzles};
    use voxel_scene::crowd::{PathSearch, WalkMap};
    let mut search = PathSearch::default();
    let mut out = Vec::new();
    for sign in [-1., 1.] {
        let origin = DVec2::new(2e6 * sign, -2e6 * sign);
        let p = |x: f64, z: f64| origin + DVec2::new(x, z);
        let map = WalkMap::from_sampler(origin, p(12., 12.), |at| {
            let v = at - origin;
            (
                2e6 + v.x * 0.1 - v.y * 0.15,
                !(v.x >= 6. && v.x < 6.5 && v.y >= 3. && v.y < 3.5),
            )
        })?;
        let sample = map.surface(p(2.125, 3.6)).unwrap();
        assert!((sample.height - (2e6 + 2.125 * 0.1 - 3.6 * 0.15)).abs() < 1e-6);
        assert!((sample.gradient.x - 0.1).abs() < 1e-6 && (sample.gradient.y + 0.15).abs() < 1e-6);
        let a = p(5.25, 3.75);
        let b = p(5.75, 4.25);
        assert!(map.walkable(a) && map.walkable(b));
        assert!(!map.straight(a, b));
        assert!(!map.straight(b, a));
        for i in 0..30 {
            let mut previous = p(1.1, 1.25 + i as f64 * 0.31);
            let goal = p(10.65, 6.14 - i as f64 * 0.11);
            assert!(search.route(&map, previous, goal, &mut out));
            for target in &out {
                assert!(
                    map.straight(previous, target.xz()),
                    "{previous} => {target}"
                );
                previous = target.xz();
            }
            assert_eq!(previous, goal);
        }
        let split = WalkMap::from_sampler(origin, p(20., 20.), |at| {
            (0., (at.x - origin.x - 8.).abs() > 1.)
        })?;
        assert!(!search.route(&split, p(2., 2.), p(14., 4.), &mut out));
        assert!(out.is_empty());
        assert!(map.surface(DVec2::NAN).is_none());
    }
    assert!(WalkMap::from_sampler(DVec2::ZERO, DVec2::splat(1e9), |_| (0., true)).is_err());
    Ok(())
}

#[test]
fn preview_rejects_a_dense_reorder_before_copying_any_pose() -> Result<()> {
    use voxel_scene::crowd::Snapshot;
    let source = SOURCE.replace("(32, 64)", "(1, 1)");
    let mut live = scene(&source)?.crowd()?;
    let mut worker = live.fork_preview();
    let mut snapshot = Snapshot::default();
    worker.step(DT)?;
    snapshot.capture(&worker);
    let mut keys = live
        .world()
        .read::<Unit>()
        .iter()
        .map(|(_, u)| u.id())
        .collect::<Vec<_>>();
    let first = keys.remove(0);
    let at = live.unit(first).unwrap().position();
    let id = keys[0];
    let moved = live.unit(id).unwrap().clone();
    let entity = live.world().by_id(id).unwrap();
    live.world_mut().despawn(entity);
    live.world_mut().spawn_id(id, (moved,));
    assert_eq!(live.len(), snapshot.len());
    assert!(live.match_preview(&snapshot).is_err());
    assert_eq!(live.unit(first).unwrap().position(), at);
    Ok(())
}

#[test]
fn custom_collision_can_stop_a_separated_walker_at_a_waypoint() -> Result<()> {
    let source = SOURCE
        .replacen("(32, 64)", "(2, 1)", 1)
        .replace("(32, 64)", "(1, 1)")
        .replacen("rig: \"worker\"", "grounded: true, rig: \"worker\"", 1);
    let mut play = scene(&source)?.crowd()?;
    let pair: Vec<_> = play
        .world()
        .read::<Unit>()
        .iter()
        .filter(|(_, u)| u.position().z < 380. && u.position().x < 400.)
        .map(|(_, u)| (u.id(), u.position()))
        .collect();
    assert_eq!(pair.len(), 2);
    let (id, start) = pair[0];
    let goal = pair[1].1;
    play.unit_mut(pair[1].0).unwrap().halt();
    play.unit_mut(id).unwrap().move_to(goal)?;
    let mut saw_avoidance = false;
    for _ in 0..120 {
        let u = play.unit(id).unwrap();
        if !u.on_patrol() && u.guide() != u.position() {
            saw_avoidance = true;
            break;
        }
        drop(u);
        play.step(DT)?;
    }
    assert!(saw_avoidance);
    let at = play.unit(id).unwrap().position();
    let guide = play.unit(id).unwrap().guide();
    assert!(at.distance(start) > 0.1);
    let mut called = 0;
    play.step_with(1., |who, from, to| {
        if who != id {
            return Some(to);
        }
        called += 1;
        assert_eq!(from, at);
        assert!(to.distance(goal) > 0.3);
        None
    })?;
    assert_eq!(called, 1);
    assert_eq!(play.unit(id).unwrap().position(), at);
    assert_eq!(play.unit(id).unwrap().guide(), guide);
    assert_eq!(play.unit(id).unwrap().destination(), goal);
    let slide = at + DVec3::Z * 0.015;
    play.step_with(DT, |who, _, to| Some(if who == id { slide } else { to }))?;
    assert_eq!(play.unit(id).unwrap().position(), slide);
    play.step_with(DT, |_, _, _| Some(DVec3::NAN))?;
    assert_eq!(play.unit(id).unwrap().position(), slide);
    Ok(())
}

#[test]
fn walker_finishes_its_order_when_a_neighbour_vacates_the_destination() -> Result<()> {
    let source = SOURCE
        .replacen("(32, 64)", "(2, 1)", 1)
        .replace("(32, 64)", "(1, 1)")
        .replacen("rig: \"worker\"", "grounded: true, rig: \"worker\"", 1);
    let mut play = scene(&source)?.crowd()?;
    let pair: Vec<_> = play
        .world()
        .read::<Unit>()
        .iter()
        .filter(|(_, u)| u.position().z < 380. && u.position().x < 400.)
        .map(|(_, u)| (u.id(), u.position()))
        .collect();
    assert_eq!(pair.len(), 2);
    let (first, _) = pair[0];
    let (second, goal) = pair[1];
    play.unit_mut(second).unwrap().halt();
    play.unit_mut(first).unwrap().move_to(goal)?;
    for _ in 0..160 {
        play.step(DT)?;
    }
    assert_eq!(play.unit(first).unwrap().guide(), goal);
    assert!(play.unit(first).unwrap().position().distance(goal) > 0.65);
    assert_eq!(play.unit(second).unwrap().position(), goal);
    play.unit_mut(second)
        .unwrap()
        .move_to(goal + DVec3::Z * 4.)?;
    for _ in 0..400 {
        play.step(DT)?;
    }
    assert_eq!(play.unit(first).unwrap().position(), goal);
    Ok(())
}

#[test]
fn march_matches_grounded_patrol_durations_across_maps_but_leaves_orders_alone() -> Result<()> {
    let source = SOURCE
        .replace("(32, 64)", "(1, 1)")
        .replacen(
            "rig: \"worker\"",
            "grounded: true, march: Some(\"column\"), rig: \"worker\"",
            2,
        )
        .replacen("patrol: [(14.0", "patrol: [(7.0", 1);
    let mut play = scene(&source)?.crowd()?;
    assert_eq!(play.walk_stats().maps, 2);
    let mut walkers = play
        .world()
        .read::<Unit>()
        .iter()
        .filter(|(_, u)| play.walk_map(u.id()).is_some())
        .map(|(_, u)| (u.id(), u.position()))
        .collect::<Vec<_>>();
    walkers.sort_by(|a, b| a.1.z.total_cmp(&b.1.z));
    assert_eq!(walkers.len(), 2);
    let (a, from) = walkers[0];
    let (b, other) = walkers[1];
    for _ in 0..300 {
        play.step(DT)?;
    }
    let half_a = play.unit(a).unwrap().position();
    let half_b = play.unit(b).unwrap().position();
    assert!((half_a.x - from.x - 3.5).abs() < 1e-5);
    assert!((half_b.x - other.x - 7.).abs() < 1e-5);
    play.seek_patrol(300, DT)?;
    assert!(play.unit(a).unwrap().position().distance(half_a) < 1e-6);
    assert!(play.unit(b).unwrap().position().distance(half_b) < 1e-6);
    play.unit_mut(a).unwrap().move_to(from)?;
    for _ in 0..60 {
        play.step(DT)?;
    }
    assert!((half_a.x - play.unit(a).unwrap().position().x - 1.4).abs() < 1e-5);
    for bad in [
        source.replacen("grounded: true", "grounded: false", 1),
        source.replacen("\"column\"", "\" \"", 1),
        source.replacen("speed_mps: 1.40", "speed_mps: 0.0", 1),
        source.replacen("[(7.0, 0, 0)]", "[(0, 1, 0)]", 1),
    ] {
        assert!(scene(&bad).and_then(|s| s.crowd()).is_err());
    }
    Ok(())
}

#[test]
fn preview_reuses_exact_paths_repaces_pairs_and_forgets_edited_ground() -> Result<()> {
    use voxel_engine::edit::Shape;
    use voxel_scene::crowd::Formation;
    let source = SOURCE
        .replace("(32, 64)", "(2, 2)")
        .replacen(
            "rig: \"worker\"",
            "grounded: true, march: Some(\"pair\"), rig: \"worker\"",
            2,
        )
        .replacen("(396, 8, 466)", "(396, 8, 385)", 1)
        .replacen("speed_mps: 1.40", "speed_mps: 0.8", 1);
    let mut s = scene(&source)?;
    let prev = s.crowd()?;
    assert_eq!(prev.walk_stats().maps, 1);
    let id = s.id("lake.1").unwrap();
    let mut f = s.typed::<Formation>(id).unwrap().clone();
    f.patrol = vec![[8., 0., 0.]];
    s.set(id, &f)?;
    let mut shared = s.plan_crowd(Some(&prev))?.run()?;
    assert_eq!(shared.walk_stats().reused_maps, 1);
    assert_eq!(shared.walk_stats().reused_paths, 4);
    assert!(shared.try_sync_instances(&s)?);
    let mut fresh = s.crowd()?;
    for _ in 0..1100 {
        shared.step(DT)?;
        fresh.step(DT)?;
        for ((_, a), (_, b)) in shared
            .world()
            .read::<Unit>()
            .iter()
            .zip(fresh.world().read::<Unit>().iter())
        {
            assert_eq!(a.position(), b.position());
        }
    }
    // The same dimensions and matching revision numbers from another
    // composed world must never make that world a source of cached paths.
    assert_eq!(
        scene(&source)?
            .plan_crowd(Some(&shared))?
            .run()?
            .walk_stats()
            .reused_maps,
        0
    );
    let replay = s.plan_crowd(Some(&shared))?.run()?;
    assert_eq!(replay.walk_stats().reused_paths, 8);
    s.voxels()?.edit(|layer| {
        layer.fill(
            Shape::Box {
                lo: [402 * 16, 128, 372 * 16],
                hi: [403 * 16 - 1, 172, 378 * 16 - 1],
            },
            1,
        )
    });
    assert!(!shared.try_sync_instances(&s)?);
    let changed = s.plan_crowd(Some(&shared))?.run()?;
    assert_eq!(changed.walk_stats().reused_maps, 0);
    assert_eq!(changed.walk_stats().reused_paths, 0);
    assert!(changed.walk_stats().blocked > shared.walk_stats().blocked);
    assert!(changed.walk_stats().diverted > shared.walk_stats().diverted);
    Ok(())
}

#[test]
fn delayed_orders_survive_motion_but_yield_to_newer_intents() -> Result<()> {
    use voxel_scene::crowd::{Destination, PathSearch, Snapshot};
    let s = scene(&SOURCE.replace("(32, 64)", "(4, 4)"))?;
    let mut crowd = s.crowd()?;
    let group = s.id("lake.1").unwrap();
    assert_eq!(crowd.mark_formation(Some(group), false), 16);
    let ids = crowd
        .world()
        .read::<Unit>()
        .iter()
        .filter(|(_, u)| u.selected())
        .map(|(_, u)| u.id())
        .collect::<Vec<_>>();
    let mut march = crowd
        .plan_selected(Destination::Rally(DVec3::new(428., 8., 342.)))?
        .planner();
    assert_eq!(march.remaining(), 16);
    let mut search = PathSearch::default();
    let first = march.next_batch(4).unwrap();
    for _ in 0..180 {
        crowd.step(DT)?;
    }
    let mut report = crowd.apply_orders(first, &mut search);
    assert_eq!(report.accepted, 4);
    assert_eq!(crowd.mark_units(&[ids[5], ids[5], ids[9]], false), 2);
    assert_eq!(crowd.halt_selected(), 2);
    let hold = crowd.unit(ids[5]).unwrap().position();
    while let Some(batch) = march.next_batch(3) {
        report += crowd.apply_orders(batch, &mut search);
    }
    assert_eq!(
        (report.accepted, report.superseded, report.unreachable),
        (14, 2, 0)
    );
    for _ in 0..80 {
        crowd.step(DT)?;
    }
    assert_eq!(crowd.unit(ids[5]).unwrap().position(), hold);
    assert!(crowd.unit(ids[0]).unwrap().goal().z < 346.);
    let mut snapshot = Snapshot::default();
    snapshot.capture(&crowd);
    let rect = SelectionFrustum::new(&overview(), VIEW, [0., 0.], [1200., 1350.], 0., 2000.)?;
    let mut seen = Vec::new();
    let mut now = Vec::new();
    snapshot.select(&rect, Selection::Contained, 0.3, &mut seen)?;
    crowd.select(&rect, Selection::Contained, 0.3, &mut now)?;
    assert!(!seen.is_empty());
    assert_eq!(seen, now);
    let here = crowd.unit(ids[0]).unwrap().interpolated(0.3);
    let eye = here + 3. * DVec3::Y;
    for _ in 0..200 {
        crowd.step(DT)?;
    }
    assert_eq!(snapshot.pick(eye, -DVec3::Y, 4., 0.3)?.unwrap().id, ids[0]);
    assert!(snapshot.pick(eye, -DVec3::Y, 0.2, 0.3)?.is_none());
    let mut a = crowd.plan_selected(Destination::Rejoin)?.planner();
    let old = a.next_batch(2).unwrap();
    crowd.seek_patrol(200, DT)?;
    assert_eq!(crowd.apply_orders(old, &mut search).superseded, 2);
    let mut fork = crowd.fork_preview();
    let b = crowd
        .plan_selected(Destination::Rejoin)?
        .planner()
        .next_batch(2)
        .unwrap();
    assert_eq!(fork.apply_orders(b, &mut search).superseded, 2);
    Ok(())
}

#[test]
fn rally_slots_divert_around_voxel_walls_and_return_to_patrol() -> Result<()> {
    use glam::Vec3Swizzles;
    use voxel_scene::crowd::{Destination, OrderReport, PathSearch};
    let body = SOURCE.replace("(32, 64)", "(2, 4)").replacen(
        "rig: \"worker\"",
        "grounded: true, rig: \"worker\"",
        1,
    );
    let s = scene(&body)?;
    s.voxels()?.edit(|l| {
        l.fill(
            voxel_engine::edit::Shape::Box {
                lo: [401 * 16, 128, 371 * 16],
                hi: [403 * 16 - 1, 172, 377 * 16 - 1],
            },
            1,
        )
    });
    let mut c = s.crowd()?;
    assert_eq!(c.mark_formation(s.id("lake.1"), false), 8);
    let ids = c
        .world()
        .read::<Unit>()
        .iter()
        .filter(|(_, u)| u.selected())
        .map(|(_, u)| u.id())
        .collect::<Vec<_>>();
    let mut search = PathSearch::default();
    let outside = c
        .plan_selected(Destination::Translate(DVec3::Z * 200.))?
        .planner()
        .next_batch(10)
        .unwrap();
    assert_eq!(c.apply_orders(outside, &mut search).unreachable, 8);
    assert!(ids.iter().all(|&id| c.unit(id).unwrap().on_patrol()));
    let plan = c.plan_selected(Destination::Rally(DVec3::new(409., 0., 374.)))?;
    let mut builder = std::thread::spawn(move || plan.planner()).join().unwrap();
    let mut report = OrderReport::default();
    while let Some(batch) = builder.next_batch(3) {
        for _ in 0..40 {
            c.step(DT)?;
        }
        report += c.apply_orders(batch, &mut search);
    }
    assert_eq!(report.accepted, 8);
    assert!(report.diverted >= 4);
    for _ in 0..1200 {
        c.step(DT)?;
        for &id in &ids {
            let u = c.unit(id).unwrap();
            assert!(c
                .walk_map(id)
                .unwrap()
                .straight(u.interpolated(0.).xz(), u.position().xz()));
        }
    }
    let positions: Vec<_> = ids
        .iter()
        .map(|&id| c.unit(id).unwrap().position())
        .collect();
    for (i, p) in positions.iter().enumerate() {
        assert!(p.x > 406.);
        assert!(positions[..i].iter().all(|q| p.distance(*q) > 0.8));
    }
    let batch = c
        .plan_selected(Destination::Rejoin)?
        .planner()
        .next_batch(8)
        .unwrap();
    assert_eq!(c.apply_orders(batch, &mut search).accepted, 8);
    assert!(ids.iter().all(|&id| c.unit(id).unwrap().rejoining()));
    for _ in 0..1200 {
        c.step(DT)?;
    }
    assert!(ids.iter().all(|&id| c.unit(id).unwrap().on_patrol()));
    Ok(())
}

#[test]
fn roaming_keeps_patrol_spawns_and_opens_space_for_long_orders() -> Result<()> {
    use voxel_scene::crowd::{Destination, PathSearch};
    let template = SOURCE.replace("(32, 64)", "(1, 1)").replacen(
        "rig: \"worker\"",
        "grounded: true, roam_m: EXTRA, rig: \"worker\"",
        1,
    );
    let plan = |padding: &str| -> Result<_> {
        let stage = scene(&template.replace("EXTRA", padding))?;
        let mut crowd = stage.crowd()?;
        assert_eq!(crowd.mark_formation(stage.id("lake.1"), false), 1);
        let stats = crowd.walk_stats();
        let (id, spawn) = crowd
            .world()
            .read::<Unit>()
            .iter()
            .find(|(_, u)| u.selected())
            .map(|(_, u)| (u.id(), u.position()))
            .unwrap();
        let dest = spawn + 57. * DVec3::Z;
        let job = crowd
            .plan_selected(Destination::Rally(dest))?
            .planner()
            .next_batch(1)
            .unwrap();
        let report = crowd.apply_orders(job, &mut PathSearch::default());
        Ok((crowd, id, stats.cells, spawn, dest, report))
    };
    let (_, _, before, start, _, rejected) = plan("0")?;
    assert_eq!(rejected.unreachable, 1);
    let (mut wide, id, cells, spawn, dest, ok) = plan("56")?;
    assert!(cells > before);
    assert_eq!(spawn, start);
    assert_eq!(ok.accepted, 1);
    assert_eq!(wide.unit(id).unwrap().goal(), dest);
    for _ in 0..150 {
        wide.step(DT)?;
    }
    assert!(wide.unit(id).unwrap().position().z > spawn.z + 2.);
    assert!(plan("-1").is_err());
    assert!(plan("4096").is_err());
    Ok(())
}

#[test]
fn opposite_orders_pass_without_changing_places_in_the_roster() -> Result<()> {
    use voxel_scene::crowd::{Destination, PathSearch};
    let source = SOURCE
        .replacen("(32, 64)", "(2, 1)", 1)
        .replace("(32, 64)", "(1, 1)")
        .replacen("rig: \"worker\"", "grounded: true, rig: \"worker\"", 1);
    let mut play = scene(&source)?.crowd()?;
    let pair: Vec<_> = play
        .world()
        .read::<Unit>()
        .iter()
        .filter(|(_, u)| play.walk_map(u.id()).is_some())
        .map(|(_, u)| (u.id(), u.slot(), u.position()))
        .collect();
    assert_eq!(pair.len(), 2);
    let mut search = PathSearch::default();
    for i in 0..2 {
        play.mark_units(&[pair[i].0], false);
        let mut job = play
            .plan_selected(Destination::Rally(pair[1 - i].2))?
            .planner();
        let report = play.apply_orders(job.next_batch(1).unwrap(), &mut search);
        assert_eq!(report.accepted, 1);
        assert_eq!(report.relocated, 0);
    }
    for _ in 0..480 {
        play.step(DT)?;
        let a = play.unit(pair[0].0).unwrap().position();
        let b = play.unit(pair[1].0).unwrap().position();
        assert!(a.distance(b) > 0.40, "{a} and {b}");
    }
    for i in 0..2 {
        let u = play.unit(pair[i].0).unwrap();
        assert_eq!(u.slot(), pair[i].1);
        assert_eq!(u.position(), pair[1 - i].2);
    }
    let mut frame = voxel_scene::crowd::Snapshot::default();
    frame.capture(&play);
    assert_eq!(
        frame.arrivals(),
        voxel_scene::crowd::Arrivals {
            assigned: 1,
            arrived: 1
        }
    );
    // A later player Halt pins even an earlier rally member.
    let (fixed, _, _) = pair[1];
    let at = play.unit(fixed).unwrap().position();
    assert_eq!(play.halt_selected(), 1);
    frame.capture(&play);
    assert_eq!(frame.arrivals(), Default::default());
    play.unit_mut(pair[0].0).unwrap().move_to(at)?;
    for _ in 0..200 {
        play.step(DT)?;
        assert_eq!(play.unit(fixed).unwrap().position(), at);
    }
    Ok(())
}

#[test]
fn reservations_and_detours_are_independent_of_workers_and_batch_boundaries() -> Result<()> {
    use voxel_scene::crowd::{Destination, OrderReport, PathSearch};
    let body = SOURCE.replace("(32, 64)", "(8, 8)").replacen(
        "rig: \"worker\"",
        "grounded: true, rig: \"worker\"",
        1,
    );
    let s = scene(&body)?;
    s.voxels()?.edit(|l| {
        l.fill(
            voxel_engine::edit::Shape::Box {
                lo: [404 * 16, 128, 371 * 16],
                hi: [405 * 16 - 1, 172, 377 * 16 - 1],
            },
            1,
        )
    });
    let mut a = s.crowd()?;
    let mut b = s.crowd()?;
    let id = s.id("lake.1");
    assert_eq!(a.mark_formation(id, false), 64);
    assert_eq!(b.mark_formation(id, false), 64);
    let move_to = Destination::Rally(DVec3::new(410., 0., 374.));
    let mut one = a.plan_selected(move_to)?.planner();
    let mut many = b.plan_selected(move_to)?.planner();
    let mut workspaces = [
        PathSearch::default(),
        PathSearch::default(),
        PathSearch::default(),
    ];
    let mut glue = PathSearch::default();
    let mut ra = OrderReport::default();
    let mut rb = OrderReport::default();
    while let Some(batch) = one.next_batch(7) {
        ra += a.apply_orders(batch, &mut glue);
    }
    while let Some(batch) = many.next_batch_with(24, &mut workspaces) {
        rb += b.apply_orders(batch, &mut glue);
    }
    assert_eq!(ra, rb);
    assert_eq!(ra.accepted, 64);
    assert!(ra.diverted > 0);
    for i in 0..750 {
        if i % 15 == 0 {
            for (_, u) in a
                .world()
                .read::<Unit>()
                .iter()
                .filter(|(_, u)| u.selected())
            {
                let other = b.unit(u.id()).unwrap();
                assert_eq!(u.goal(), other.goal());
                assert_eq!(u.position(), other.position());
            }
        }
        a.step(DT)?;
        b.step(DT)?;
    }
    Ok(())
}
