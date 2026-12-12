//! Run with cargo test -p voxel-app --test forest -- --ignored --nocapture
use anyhow::Result;
use glam::{DVec3, Vec3Swizzles};
use std::{collections::HashSet, path::Path, time::Instant};
use voxel_engine::{crowd::Frame, types::Camera};
use voxel_scene::{crowd::Unit, Overrides, Registry, Scene};

fn scene() -> Result<Scene> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/scenes/switchback/switchback.scene.ron");
    let mut reg = Registry::core();
    alpine::register(&mut reg);
    Scene::read(&file, &reg, &Overrides::default())
}

#[test]
#[ignore = "uses the full procedural forest and 32,768 units"]
fn forest_routes() -> Result<()> {
    let scene = scene()?;
    let start = Instant::now();
    let mut crowd = scene.crowd()?;
    let stats = crowd.walk_stats();
    eprintln!("{stats:?} built in {:.3}s", start.elapsed().as_secs_f64());
    assert_eq!(crowd.len(), 32768);
    assert_eq!(stats.grounded, 32768);
    assert!(stats.diverted > 500);
    let mut occupied = HashSet::new();
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    let mut starts = vec![];
    for (_, u) in crowd.world().read::<Unit>().iter() {
        let at = u.position();
        assert!(occupied.insert(((at.x * 2.) as i64, (at.z * 2.) as i64)));
        low = low.min(at.y);
        high = high.max(at.y);
        assert!(u.on_patrol());
        starts.push(at);
    }
    eprintln!("elevation {low:.2}..{high:.2}");
    assert!(high - low > 20.);
    let mut frame = Frame::default();
    let mut camera = Camera {
        pos: DVec3::new(28860., 1560., 30800.),
        yaw: 0.,
        pitch: (-66.5f32).to_radians(),
        fov_y: 60f32.to_radians(),
    };
    let mut moves = vec![];
    let mut uploads = vec![];
    let mut both = vec![];
    let mut min_submitted = usize::MAX;
    let mut max_overlaps = 0;
    const DT: f64 = 1. / 60.;
    for i in 1..=2700 {
        camera.yaw = 0.06 * (i as f32 * 0.014).sin();
        let a = Instant::now();
        crowd.step(DT)?;
        let b = Instant::now();
        crowd.frame(camera, [2560, 1440], 0.5, &mut frame)?;
        std::hint::black_box(&frame);
        let c = Instant::now();
        min_submitted = min_submitted.min(frame.counts().submitted());
        if i > 120 && i % 60 != 1 {
            moves.push((b - a).as_nanos());
            uploads.push((c - b).as_nanos());
            both.push((c - a).as_nanos());
        }
        if i % 60 == 0 {
            occupied.clear();
            let mut overlaps = 0;
            let mut max_height_error = 0f64;
            for (k, (_, u)) in crowd.world().read::<Unit>().iter().enumerate() {
                let map = crowd.walk_map(u.id()).unwrap();
                let at = u.position();
                let cell = map.surface(at.xz()).expect("walker moved through obstacle");
                max_height_error = max_height_error.max((cell.height - at.y).abs());
                if !occupied.insert(((at.x * 2.) as i64, (at.z * 2.) as i64)) {
                    overlaps += 1;
                }
                if i == 600 {
                    assert!(at.distance(starts[k]) > 3., "walker {k} stuck at {at}");
                }
            }
            assert!(max_height_error < 1e-7);
            max_overlaps = max_overlaps.max(overlaps);
        }
    }
    eprintln!("min submitted {min_submitted}, max repeated half-metre cells {max_overlaps}");
    for (name, v) in [
        ("movement", &mut moves),
        ("prepare", &mut uploads),
        ("both", &mut both),
    ] {
        v.sort_unstable();
        eprintln!(
            "{name} median {:.3} p99 {:.3} ms",
            v[v.len() / 2] as f64 * 1e-6,
            v[v.len() * 99 / 100] as f64 * 1e-6
        );
    }
    let replay = crowd
        .world()
        .read::<Unit>()
        .iter()
        .map(|(_, u)| u.position())
        .collect::<Vec<_>>();
    crowd.seek_patrol(2700, DT)?;
    let error = crowd
        .world()
        .read::<Unit>()
        .iter()
        .zip(replay)
        .map(|((_, u), at)| u.position().distance(at))
        .fold(0., f64::max);
    eprintln!("max replay displacement {error:.8} m");
    assert!(error < 1e-6);
    assert_eq!(min_submitted, 32768);
    Ok(())
}
