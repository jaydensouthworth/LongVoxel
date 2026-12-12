use anyhow::Result;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use voxel_scene::{
    game::{GameLoop, State, TimePolicy},
    Overrides, Registry, Scene,
};
use voxel_sim::app::StepSet;

fn open(path: &str) -> Scene {
    Scene::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join(path),
        &Registry::core(),
        &Overrides::default(),
    )
    .unwrap()
}
const COURSE: &str = "../../assets/scenes/walk-course/walk-course.scene.ron";
const STATIC: &str = "tests/data/stairs/stairs.scene.ron";

#[derive(Debug, PartialEq)]
struct Trace {
    positions: Vec<[u64; 3]>,
    scores: Vec<i32>,
}

fn play(fps: u64, multiplier: f64) -> Trace {
    let mut scene = open(COURSE);
    let scores = Arc::new(Mutex::new(Vec::new()));
    let out = scores.clone();
    let mut game = GameLoop::start_with(&mut scene, TimePolicy::default(), |_, sim| {
        sim.sim.world.insert_resource(0i32);
        sim.sim.on_step(StepSet::Control, move |world| {
            out.lock().unwrap().push(*world.resource::<i32>());
        });
        Ok(())
    })
    .unwrap();
    game.set_time_scale(multiplier).unwrap();
    for (tick, value) in [(2, 2), (2, 3), (37, 4), (119, 5)] {
        game.command_at(tick, value).unwrap();
    }
    let mut positions = Vec::new();
    let mut last = 0;
    let mut last_snapshot = None;
    let mut empty_frames = 0;
    let mut interpolated = false;
    let mut previous_display = None;
    let frames = (2. * fps as f64 / multiplier) as u64;
    let mut seconds = 0.;
    for frame in 1..=frames {
        let end = frame * 1_000_000_000 / fps;
        let result = game
            .advance(Duration::from_nanos(end - last), |scene, tick, commands| {
                let before = scene.snapshot().unwrap();
                assert_eq!(before.step + 1, tick.number);
                positions.push(before.bodies[0].cur.pos.to_array().map(f64::to_bits));
                for &v in commands {
                    scene.act(move |w| {
                        let mut score = w.resource_mut::<i32>();
                        *score = 10 * *score + v;
                    })?;
                }
                Ok(())
            })
            .unwrap();
        assert!(result.alpha >= 0. && result.alpha <= 1.);
        assert_eq!(result.tick, result.snapshot.as_ref().unwrap().step);
        assert_eq!(result.discarded, 0);
        assert!(result.sample_seconds >= seconds);
        seconds = result.sample_seconds;
        let displayed = result.snapshot.as_ref().unwrap().bodies[0]
            .at(result.alpha as f32)
            .pos;
        if result.tick > 1 && result.steps == 0 {
            interpolated |= previous_display.is_some_and(|p| displayed != p);
        }
        previous_display = Some(displayed);
        empty_frames += usize::from(result.steps == 0);
        last_snapshot = result.snapshot;
        last = end;
    }
    assert_eq!(game.tick(), 120);
    if fps as f64 > 60. * multiplier {
        assert!(empty_frames > 0 && interpolated);
    }
    positions.push(
        last_snapshot.unwrap().bodies[0]
            .cur
            .pos
            .to_array()
            .map(f64::to_bits),
    );
    assert_ne!(positions.first(), positions.last());
    let s = scores.lock().unwrap().clone();
    assert_eq!((s[0], s[1], s[36], s[118]), (0, 23, 234, 2345));
    game.stop().unwrap();
    assert!(!scene.playing());
    Trace {
        positions,
        scores: s,
    }
}

#[test]
fn physics_and_game_commands_are_identical_at_different_presentation_rates() {
    let baseline = play(30, 1.);
    for fps in [60, 144, 250, 1000] {
        assert_eq!(play(fps, 1.), baseline);
    }
    for speed in [0.25, 0.5, 4., 16.] {
        assert_eq!(play(256, speed), baseline);
    }
}

#[test]
fn non_physics_game_pause_single_step_hitch_and_stop_restore_authored_data() -> Result<()> {
    let mut scene = open(STATIC);
    let target = [448, 2, 448];
    assert_eq!(scene.voxels()?.read(|l| l.get(target)), None);
    let mut game = GameLoop::start(
        &mut scene,
        TimePolicy {
            max_steps_per_frame: 2,
            fallback_hz: 25,
        },
    )?;
    assert!(game.scene().playing());
    let mut received = Vec::new();
    let mut control = |scene: &mut Scene, tick: voxel_scene::game::FixedTick, cmds: &[i32]| {
        received.extend(cmds.iter().map(|v| (tick.number, *v)));
        if tick.number == 1 {
            scene.voxels()?.edit(|layer| {
                layer.set(target, 2);
            });
        }
        Ok(())
    };
    game.command(7)?;
    game.command_at(3, 8)?;
    let partial = game.advance(Duration::from_millis(55), &mut control)?;
    assert_eq!(partial.steps, 1);
    assert_eq!(partial.alpha, 0.375);
    assert!(partial.snapshot.is_none());
    assert!(game.command_at(1, 9).is_err());
    game.set_paused(true)?;
    let idle = game.advance(Duration::from_secs(30), &mut control)?;
    assert_eq!((idle.tick, idle.alpha, idle.discarded), (1, 0.375, 0));
    let single = game.step_once(&mut control)?;
    assert_eq!((single.tick, single.alpha), (2, 1.));
    game.set_paused(false)?;
    assert_eq!(
        game.advance(Duration::from_millis(10), &mut control)?.alpha,
        1.
    );
    let hitch = game.advance(Duration::from_millis(205), &mut control)?;
    assert_eq!(
        (hitch.tick, hitch.steps, hitch.discarded, hitch.alpha),
        (4, 2, 3, 0.375)
    );
    assert_eq!(
        game.advance(Duration::from_millis(25), &mut control)?.tick,
        5
    );
    assert_eq!(received, [(1, 7), (3, 8)]);
    assert!(game.scene().voxels()?.read(|l| l.get(target)).is_some());
    let dirty = game.stop()?;
    assert!(!dirty.is_empty());
    assert_eq!(scene.voxels()?.read(|l| l.get(target)), None);
    assert!(!scene.playing());
    Ok(())
}

#[test]
fn failed_setup_or_partial_tick_can_be_stopped_without_replaying_side_effects() {
    let mut scene = open(COURSE);
    let failed = GameLoop::<()>::start_with(&mut scene, TimePolicy::default(), |_, _| {
        anyhow::bail!("bad setup")
    });
    assert!(failed.is_err());
    drop(failed);
    assert!(!scene.playing());
    {
        let mut game = GameLoop::<()>::start(&mut scene, TimePolicy::default()).unwrap();
        let mut calls = 0;
        let mut bad = |_: &mut Scene, _: voxel_scene::game::FixedTick, _: &[()]| {
            calls += 1;
            anyhow::bail!("bad input")
        };
        assert!(game.advance(Duration::from_millis(20), &mut bad).is_err());
        assert_eq!(game.state(), State::Failed);
        assert!(game.advance(Duration::from_secs(2), &mut bad).is_err());
        assert!(game.command(()).is_err());
        assert_eq!(calls, 1);
    }
    assert!(!scene.playing());
}

#[test]
fn fractional_authored_tick_rate_retains_its_phase() -> Result<()> {
    let mut scene = open(COURSE);
    let mut game = GameLoop::<()>::start_with(
        &mut scene,
        TimePolicy {
            max_steps_per_frame: 70,
            ..Default::default()
        },
        |_, simulation| {
            simulation
                .sim
                .world
                .resource_mut::<voxel_sim::app::Time>()
                .dt = 1. / 59.94;
            Ok(())
        },
    )?;
    let first = game.advance(Duration::from_secs(1), |_, _, _| Ok(()))?;
    assert_eq!(first.steps, 59);
    assert!((first.alpha - 0.94).abs() < 1e-10);
    let rest = game.advance(Duration::from_millis(2), |_, _, _| Ok(()))?;
    assert_eq!(rest.tick, 60);
    assert!((rest.alpha - 0.05988).abs() < 1e-10);
    Ok(())
}

#[test]
#[ignore = "CPU frame and fixed update costs, run in release mode"]
fn measure_game_frames() {
    let mut scene = open(COURSE);
    let mut idle = Vec::new();
    let mut active = Vec::new();
    let mut asleep = Vec::new();
    for _ in 0..16 {
        let mut game = GameLoop::<()>::start(&mut scene, TimePolicy::default()).unwrap();
        for frame in 0..1250 {
            let start = std::time::Instant::now();
            let f = game
                .advance(Duration::from_millis(4), |_, _, _| Ok(()))
                .unwrap();
            let us = start.elapsed().as_secs_f64() * 1e6;
            if frame < 16 {
                continue;
            }
            if f.steps == 0 {
                idle.push(us);
            } else if f.snapshot.unwrap().bodies[0].asleep {
                asleep.push(us);
            } else {
                active.push(us);
            }
        }
        game.stop().unwrap();
    }
    for (name, mut samples) in [
        ("presentation only", idle),
        ("one tick, moving crate", active),
        ("one tick, sleeping crate", asleep),
    ] {
        samples.sort_by(f64::total_cmp);
        eprintln!(
            "{name}: {} frames, p50 {:.3} µs, p99 {:.3} µs",
            samples.len(),
            samples[samples.len() / 2],
            samples[samples.len() * 99 / 100]
        );
    }
}

#[test]
fn checkpoint_resumes_paused_fractional_clock_and_same_tick_order() -> Result<()> {
    let mut scene = open(STATIC);
    let mut game = GameLoop::start(&mut scene, TimePolicy::default())?;
    game.command_at(2, 7)?;
    game.command_at(2, 8)?;
    let original = game.advance(Duration::from_millis(25), |_, _, _| Ok(()))?;
    assert_eq!((original.tick, original.alpha), (1, 0.5));
    game.set_paused(true)?;
    let saved = ron::to_string(&game.clock()?)?;
    game.stop()?;
    let mut game = GameLoop::<i32>::start(&mut scene, TimePolicy::default())?;
    game.restore_clock(ron::from_str(&saved)?)?;
    assert_eq!(game.state(), State::Paused);
    let frozen = game.advance(Duration::from_secs(2), |_, _, _| panic!("paused"))?;
    assert_eq!((frozen.tick, frozen.alpha), (1, 0.5));
    game.set_paused(false)?;
    let mut received = Vec::new();
    let resumed = game.advance(Duration::from_millis(9), |_, tick, inputs| {
        assert_eq!(tick.number, 2);
        received.extend_from_slice(inputs);
        Ok(())
    })?;
    assert_eq!(received, [7, 8]);
    assert_eq!((resumed.tick, resumed.alpha), (2, 0.04));
    game.stop()?;
    Ok(())
}

#[test]
fn editor_play_voxel_checkpoint_restores_shapes_and_pages_without_authoring() -> Result<()> {
    use std::{
        fs,
        io::{Seek, Write},
    };
    use voxel_engine::edit::Shape;
    use voxel_scene::{SessionEdits, SimMode};
    let mut scene = open(COURSE);
    scene.set_edit_page_budget(0);
    let far = [1_600_001, 40, -1_600_003];
    let source = scene.streaming_voxels()?;
    let rendered_cell = |cell: [i64; 3]| {
        let mut materials = [0; 64];
        let origin = cell.map(|v| v.div_euclid(4) * 4);
        let local = [0, 1, 2].map(|i| (cell[i] - origin[i]) as usize);
        let bit = local[0] + 4 * local[1] + 16 * local[2];
        let mask = source.sample_block(origin, 1, &mut materials, &mut [0.; 3]);
        if mask & (1 << bit) == 0 {
            0
        } else {
            materials[bit]
        }
    };
    let authored = scene.voxels()?;
    assert_eq!(authored.voxel(far), 0);
    scene.session(SimMode::Stepped)?;
    scene.voxels()?.edit(|l| {
        l.fill(
            Shape::Box {
                lo: [-10, -10, -10],
                hi: [10, 10, 10],
            },
            0,
        );
        l.set(far, 2);
        l.set([far[0] + 1, far[1], far[2]], 0);
    });
    let pack = scene.capture_session_edits(None)?;
    let text = ron::to_string(&pack)?;
    let path = std::env::temp_dir().join(format!("lv-game-layer-{}", std::process::id()));
    let mut file = fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(b"prefix")?;
    let start = file.stream_position()?;
    pack.write_payload(&mut file)?;
    drop(file);
    assert!(!scene.stop()?.is_empty());
    assert_eq!(scene.voxels()?.voxel(far), 0);
    assert_eq!(scene.voxels()?.voxel([0, -1, 0]), 2);
    let mut restored: SessionEdits = ron::from_str(&text)?;
    restored.bind(fs::File::open(&path)?, start)?;
    // The retained handle survives replacement/removal of its user-visible name.
    fs::remove_file(&path)?;
    scene.session(SimMode::Stepped)?;
    scene.restore_session_edits(&restored)?;
    let live = scene.voxels()?;
    assert_eq!(live.read(|l| l.residency().payload_read_bytes), 0);
    assert_eq!(live.voxel([0, -1, 0]), 0);
    assert_eq!(rendered_cell(far), 2);
    assert_eq!(live.voxel(far), 2);
    assert_eq!(live.voxel([far[0] + 1, far[1], far[2]]), 0);
    assert_eq!(live.read(|l| l.residency().clean_bytes), 0);
    live.edit(|l| l.set(far, 0));
    let resaved = scene.capture_session_edits(Some(&restored))?;
    assert_ne!(ron::to_string(&resaved)?, text);
    assert!(scene
        .stop()?
        .iter()
        .any(|(lo, hi)| (0..3).all(|a| lo[a] <= far[a] && far[a] <= hi[a])));
    assert_eq!(scene.voxels()?.voxel(far), 0);
    assert_eq!(authored.voxel([0, -1, 0]), 2);
    assert_eq!(rendered_cell(far), 0);
    Ok(())
}

#[test]
fn scaling_time_only_changes_future_elapsed_and_never_spends_a_paused_frame() -> Result<()> {
    let mut scene = open(STATIC);
    let policy = TimePolicy {
        fallback_hz: 20,
        max_steps_per_frame: 4,
    };
    let mut game = GameLoop::<i32>::start(&mut scene, policy)?;
    let mut log = Vec::new();
    let mut tick = |_: &mut Scene, tick: voxel_scene::game::FixedTick, commands: &[i32]| {
        assert_eq!(tick.dt, 0.05);
        log.extend(commands.iter().map(|&n| (tick.number, n)));
        Ok(())
    };
    game.command_at(2, 14)?;
    game.command_at(2, 35)?;
    game.command_at(8, 52)?;
    assert_eq!(game.time_scale(), 1.);
    let original = ron::to_string(&game.clock()?)?;
    assert!(!original.contains("scale_ppm") && !original.contains("phase_remainder"));
    let a = game.advance(Duration::from_millis(75), &mut tick)?;
    assert_eq!((a.tick, a.alpha, a.sample_seconds), (1, 0.5, 0.025));
    game.set_time_scale(0.25)?;
    for speed in [0., -2., 0.0000001, f64::NAN, f64::INFINITY, f64::MAX] {
        assert!(game.set_time_scale(speed).is_err());
        assert_eq!(game.time_scale(), 0.25);
    }
    let slow = game.advance(Duration::from_millis(50), &mut tick)?;
    assert_eq!((slow.tick, slow.alpha), (1, 0.75));
    game.set_paused(true)?;
    game.set_time_scale(4.)?;
    let frozen = game.advance(Duration::MAX, &mut tick)?;
    assert_eq!(frozen.sample_seconds, slow.sample_seconds);
    let next = game.step_once(&mut tick)?;
    assert_eq!((next.tick, next.sample_seconds), (2, 0.1));
    game.set_paused(false)?;
    let hitch = game.advance(Duration::from_millis(103), &mut tick)?;
    assert_eq!((hitch.tick, hitch.discarded, hitch.alpha), (6, 4, 0.24));
    let caught = game.advance(Duration::from_millis(22), &mut tick)?;
    assert_eq!((caught.tick, caught.alpha), (8, 0.));
    assert_eq!(log, [(2, 14), (2, 35), (8, 52)]);
    game.stop()?;
    Ok(())
}

#[test]
fn fast_forward_is_bounded_even_for_the_largest_wall_duration() -> Result<()> {
    let mut scene = open(STATIC);
    let mut game = GameLoop::<()>::start(
        &mut scene,
        TimePolicy {
            fallback_hz: u16::MAX,
            max_steps_per_frame: 2,
        },
    )?;
    game.set_time_scale(4096.)?;
    let frame = game.advance(Duration::MAX, |_, _, _| Ok(()))?;
    let expected = Duration::MAX.as_nanos() * u128::from(u16::MAX) * 4096;
    assert_eq!(frame.tick, 2);
    assert_eq!(frame.discarded, expected / 1_000_000_000 - 2);
    let alpha = (expected % 1_000_000_000) as f64 / 1e9;
    assert!((frame.alpha - alpha).abs() < 1e-15);
    game.stop()?;
    Ok(())
}

#[test]
fn scaled_subnanosecond_progress_survives_partitions_and_clock_serialization() -> Result<()> {
    let mut scene = open(STATIC);
    let policy = TimePolicy {
        fallback_hz: 25,
        max_steps_per_frame: 8,
    };
    let mut game = GameLoop::<()>::start(&mut scene, policy)?;
    game.set_time_scale(0.333333)?;
    // One million nanoseconds is 333333 game ns. Partition it so that
    // the first save falls on a fractional nanosecond.
    game.advance(Duration::from_nanos(1), |_, _, _| Ok(()))?;
    let save = ron::to_string(&game.clock()?)?;
    // A quarter of one clock unit remains beyond the legacy phase.
    assert!(save.contains("phase_remainder:250000"));
    assert_eq!(game.clock()?.time_scale(), 0.333333);
    game.stop()?;
    let mut game = GameLoop::<()>::start(&mut scene, policy)?;
    for invalid in [
        save.replace("scale_ppm:333333", "scale_ppm:0"),
        save.replace("phase_remainder:250000", "phase_remainder:1000000"),
    ] {
        assert!(game.restore_clock(ron::from_str(&invalid)?).is_err());
    }
    game.restore_clock(ron::from_str(&save)?)?;
    assert_eq!(game.time_scale(), 0.333333);
    for _ in 0..999 {
        game.advance(Duration::from_nanos(1001), |_, _, _| Ok(()))?;
    }
    game.set_time_scale(1.)?;
    let almost = game.advance(Duration::from_nanos(39_666_666), |_, _, _| Ok(()))?;
    assert_eq!(almost.tick, 0);
    let finish = game.advance(Duration::from_nanos(1), |_, _, _| Ok(()))?;
    assert_eq!((finish.tick, finish.alpha), (1, 0.));
    game.stop()?;
    Ok(())
}
