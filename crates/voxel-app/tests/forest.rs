//! Run with cargo test -p voxel-app --test forest -- --ignored --nocapture
use anyhow::Result;
use glam::{DVec3, Vec3Swizzles};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::Instant,
};
use voxel_engine::{crowd::Frame, types::Camera};
use voxel_scene::{crowd::Unit, Overrides, Registry, Scene};

fn scene(name: &str) -> Result<Scene> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../assets/scenes/{name}/{name}.scene.ron"));
    let mut reg = Registry::core();
    alpine::register(&mut reg);
    Scene::read(&file, &reg, &Overrides::default())
}

#[test]
#[ignore = "uses the full procedural forest and 32,768 units"]
fn forest_routes() -> Result<()> {
    for name in ["switchback", "ridgeline"] {
        routes(name, 32_768, 45)?;
    }
    Ok(())
}

#[test]
#[ignore = "exercises a complete 65,536 walker circuit through Alpine terrain"]
fn forest_double() -> Result<()> {
    routes("ridgeline64", 65_536, 135)
}

fn routes(name: &str, total: usize, seconds: usize) -> Result<()> {
    let scene = scene(name)?;
    let (mut voxels, _) = scene.character_world()?;
    let mut clashes = 0;
    let mut floating = 0;
    let mut probes = 0;
    let mut stuck = 0;
    let view = scene.start();
    let yaw = view.yaw_deg.to_radians();
    eprintln!("Checking {name}");
    let start = Instant::now();
    let mut crowd = scene.crowd()?;
    let stats = crowd.walk_stats();
    let rig = &crowd.models()[0];
    let height = rig.half_size().y * 2.;
    assert!((1.65..1.95).contains(&height));
    assert!((rig.center_y() - height * 0.5).abs() < 1e-5);
    eprintln!("posed envelope {height:.3} m");
    eprintln!("{stats:?} built in {:.3}s", start.elapsed().as_secs_f64());
    assert_eq!(crowd.len(), total);
    assert_eq!(stats.grounded, total);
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
        pos: DVec3::from(scene.anchor()),
        yaw,
        pitch: view.pitch_deg.to_radians(),
        fov_y: view.fov_deg.to_radians(),
    };
    let mut moves = vec![];
    let mut uploads = vec![];
    let mut both = vec![];
    let mut min_submitted = usize::MAX;
    let mut max_overlaps = 0;
    let mut max_close = 0;
    let mut heads: HashMap<(i64, i64), usize> = HashMap::new();
    let mut points: Vec<(glam::DVec2, Option<usize>)> = Vec::new();
    let mut clipped = 0u64;
    let mut fast = 0u64;
    let mut max_step = 0f64;
    let mut max_bias = 0f64;
    const DT: f64 = 1. / 60.;
    let mut outbound = vec![false; total];
    let mut returned = vec![false; total];
    for i in 1..=seconds * 60 {
        camera.yaw = yaw + 0.045 * (i as f32 * 0.014).sin();
        let a = Instant::now();
        crowd.step(DT)?;
        let b = Instant::now();
        crowd.frame(camera, [2560, 1440], 0.5, &mut frame)?;
        std::hint::black_box(&frame);
        let c = Instant::now();
        min_submitted = min_submitted.min(frame.counts().submitted());
        if i > 120 {
            moves.push((b - a).as_nanos());
            uploads.push((c - b).as_nanos());
            both.push((c - a).as_nanos());
        }
        // Check every swept step, not just the once-per-second images.
        for (_, u) in crowd.world().read::<Unit>().iter() {
            let at = u.position().xz();
            let from = u.interpolated(0.).xz();
            let step = from.distance(at);
            max_step = max_step.max(step);
            if step > 4. * DT {
                fast += 1;
            }
            max_bias = max_bias.max(at.distance_squared(u.guide().xz()));
            if (from * 2.).floor() != (at * 2.).floor()
                && !crowd.walk_map(u.id()).unwrap().straight(from, at)
            {
                clipped += 1;
            }
        }
        if i % 60 == 0 {
            heads.clear();
            points.clear();
            let mut close = 0;
            let mut overlaps = 0;
            let mut max_height_error = 0f64;
            for (k, (_, u)) in crowd.world().read::<Unit>().iter().enumerate() {
                let map = crowd.walk_map(u.id()).unwrap();
                let at = u.position();
                let cell = map.surface(at.xz()).expect("walker moved through obstacle");
                max_height_error = max_height_error.max((cell.height - at.y).abs());
                // Measure Euclidean spacing across cell boundaries too.
                let [x, z] = (at.xz() * 2.).floor().as_i64vec2().to_array();
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        let mut peer = heads.get(&(x + dx, z + dz)).copied();
                        while let Some(p) = peer {
                            let (other, next) = points[p];
                            if at.xz().distance_squared(other) < 0.35 * 0.35 {
                                close += 1;
                            }
                            peer = next;
                        }
                    }
                }
                let prev = heads.insert((x, z), points.len());
                points.push((at.xz(), prev));
                overlaps += usize::from(prev.is_some());
                // Independently probe the actual 6.25 cm physics voxels
                // at a staggered instant along every walker's route. The
                // broad outdoor grid must catch trees even near cell edges.
                if k % seconds == i / 60 - 1 {
                    let [x, y, z] = (at * 16.).floor().as_i64vec3().to_array();
                    probes += 1;
                    if voxels.any_solid([x - 3, y + 7, z - 3], [x + 3, y + 27, z + 3]) {
                        if clashes < 3 {
                            eprintln!("walker {k} meets solid voxels at {at}");
                        }
                        clashes += 1;
                    }
                    if !voxels.any_solid([x - 2, y - 6, z - 2], [x + 2, y + 3, z + 2]) {
                        if floating < 3 {
                            eprintln!("walker {k} on unsupported ground at {at}");
                        }
                        floating += 1;
                    }
                }
                let displacement = at.xz().distance(starts[k].xz());
                outbound[k] |= displacement > 30.;
                returned[k] |= outbound[k] && displacement < 8.;
                if i == 600 && at.distance(starts[k]) <= 3. {
                    if stuck < 2 {
                        eprintln!(
                            "short walk at {k}, from {} to {at}, guide {}",
                            starts[k],
                            u.guide()
                        );
                    }
                    stuck += 1;
                }
            }
            assert!(max_height_error < 1e-7);
            max_overlaps = max_overlaps.max(overlaps);
            max_close = max_close.max(close);
        }
    }
    eprintln!("{fast} over 4 m/s, {clipped} cut a blocked corner, longest step {max_step:.4}, max bias {:.4}",max_bias.sqrt());
    eprintln!("min submitted {min_submitted}, max repeated half-metre cells {max_overlaps}, max pairs closer than 35 cm {max_close}");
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
        .map(|(_, u)| u.guide())
        .collect::<Vec<_>>();
    crowd.seek_patrol((seconds * 60) as u64, DT)?;
    let error = crowd
        .world()
        .read::<Unit>()
        .iter()
        .zip(replay)
        .map(|((_, u), at)| u.guide().distance(at))
        .fold(0., f64::max);
    eprintln!("max guide replay displacement {error:.8} m");
    assert!(error < 1e-6);
    eprintln!("{probes} voxel probes, {clashes} intersections, {floating} unsupported");
    eprintln!("{stuck} of {total} moved less than 3 m by 10 s");
    if seconds >= 135 {
        // Even the company crossing the longest detour must make it
        // back. Holding ranks stationary would make spacing trivial.
        let completed = returned.iter().filter(|&&back| back).count();
        eprintln!("{completed} walked out and returned near the start");
        assert_eq!(completed, total);
    }
    assert_eq!(stuck, 0);
    assert_eq!(probes, total);
    assert_eq!(clashes, 0);
    assert_eq!(floating, 0);
    assert_eq!(min_submitted, total);
    assert_eq!(fast, 0);
    assert_eq!(clipped, 0);
    assert!(max_overlaps <= 16);
    assert!(max_close <= 16);
    assert!(max_bias.sqrt() < 10.);
    Ok(())
}

#[test]
#[ignore = "compares a 65,536-unit incremental planning pass against a fresh forest solve"]
fn forest_change_one_route() -> Result<()> {
    use voxel_scene::crowd::Formation;
    let mut scene = scene("ridgeline64")?;
    let initial = scene.crowd()?;
    let id = scene.id("lake.1").unwrap();
    let mut orders = scene.typed::<Formation>(id).unwrap().clone();
    orders.patrol = vec![[43., 0., 5.]];
    scene.set(id, &orders)?;
    let start = Instant::now();
    let mut shared = scene.plan_crowd(Some(&initial))?.run()?;
    let planned = start.elapsed();
    let start = Instant::now();
    let mut full = scene.crowd()?;
    let fresh = start.elapsed();
    let stats = shared.walk_stats();
    eprintln!("one route changed: shared {planned:?}, fresh {fresh:?}, {stats:?}");
    assert!(shared.shares_models(&initial));
    assert_eq!(stats.reused_maps, 1);
    assert_eq!(stats.reused_paths, 65536 - 4096);
    assert_eq!(stats.segments, full.walk_stats().segments);
    assert_eq!(stats.relocated, full.walk_stats().relocated);
    assert_eq!(stats.diverted, full.walk_stats().diverted);
    assert_eq!(full.len(), 65536);
    assert_eq!(shared.len(), full.len());
    for tick in [0, 809, 3277, 4725, 8100] {
        shared.seek_patrol(tick, 1. / 60.)?;
        full.seek_patrol(tick, 1. / 60.)?;
        for ((_, a), (_, b)) in shared
            .world()
            .read::<Unit>()
            .iter()
            .zip(full.world().read::<Unit>().iter())
        {
            assert_eq!(a.position(), b.position(), "tick {tick}");
        }
    }
    Ok(())
}

/// A separate traversal run for game orders. The CPU search works on an
/// immutable copy while all 65,536 units keep walking. Timing here is for
/// diagnosis. Native presentation is measured by the fullscreen viewer.
#[test]
#[ignore = "65,536 live orders on a wooded ridge, diversion and return"]
fn forest_player_orders() -> Result<()> {
    use voxel_scene::crowd::{Destination, OrderReport, PathSearch};
    let s = scene("ridgeline64")?;
    let mut crowd = s.crowd()?;
    let total = crowd.mark_formation(None, false);
    assert_eq!(total, 65536);
    let mut search = PathSearch::default();
    let dt = 1. / 60.;
    let mut ticks = 0;
    let mut checks = 0u64;
    let mut most = 0f64;
    let mut issue = |crowd: &mut voxel_scene::crowd::Crowd,
                     goal: Destination|
     -> Result<OrderReport> {
        let begin = Instant::now();
        let orders = crowd.plan_selected(goal)?;
        let count = orders.count();
        let captured = begin.elapsed();
        let (tx, rx) = std::sync::mpsc::sync_channel(3);
        let worker = std::thread::spawn(move || {
            let mut builder = orders.planner();
            while let Some(batch) = builder.next_batch(512) {
                if tx.send(batch).is_err() {
                    break;
                }
            }
        });
        let mut first = None;
        let mut report = OrderReport::default();
        let mut spent = vec![];
        loop {
            // One simulation frame, including orders, at a time.
            crowd.step(dt)?;
            ticks += 1;
            for (_, u) in crowd.world().read::<Unit>().iter() {
                let from = u.interpolated(0.);
                let p = u.position();
                let map = crowd.walk_map(u.id()).unwrap();
                assert!(map.straight(from.xz(), p.xz()));
                assert!((map.surface(p.xz()).unwrap().height - p.y).abs() < 1e-6);
                most = most.max(p.xz().distance(from.xz()) / dt);
                checks += 1;
            }
            match rx.try_recv() {
                Ok(batch) => {
                    first.get_or_insert_with(|| begin.elapsed());
                    let start = Instant::now();
                    report += crowd.apply_orders(batch, &mut search);
                    spent.push(start.elapsed());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
        worker.join().unwrap();
        spent.sort();
        eprintln!("{goal:?}  {report:?}   capture {captured:?} first {first:?} applied in {:?} batch p99 {:?}",
            begin.elapsed(),spent[spent.len()*99/100]);
        assert_eq!(report.total(), count);
        assert_eq!(report.superseded, 0);
        Ok(report)
    };
    let shift = issue(&mut crowd, Destination::Translate(DVec3::new(8., 0., 5.)))?;
    assert_eq!(shift.accepted, total);
    assert!(shift.diverted > 100 && shift.relocated > 100);
    let mut destinations = HashSet::new();
    for (_, u) in crowd.world().read::<Unit>().iter() {
        if !u.on_patrol() {
            let goal = u.goal();
            assert!(destinations.insert((goal.x.to_bits(), goal.z.to_bits())));
        }
    }
    assert_eq!(destinations.len(), total);
    let first = crowd.world().read::<Unit>().iter().next().unwrap().1.id();
    let group = crowd.formation(first).unwrap();
    assert_eq!(crowd.mark_formation(Some(group), false), 4096);
    let center = crowd
        .world()
        .read::<Unit>()
        .iter()
        .filter(|(_, u)| u.selected())
        .map(|(_, u)| u.position())
        .sum::<DVec3>()
        / 4096.;
    // A longer diversion with the surrounding companies still moving.
    let long = issue(
        &mut crowd,
        Destination::Rally(center + DVec3::new(75., 0., 33.)),
    )?;
    assert!(long.accepted > 3900 && long.diverted > 1000);
    crowd.mark_formation(None, false);
    let home = issue(&mut crowd, Destination::Rejoin)?;
    assert_eq!(home.accepted, total);
    eprintln!("{ticks} ticks   {checks} checked steps   {most:.5} m/s peak");
    assert!(most <= 4.01);
    Ok(())
}
