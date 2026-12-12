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
