//! An authored flight with seven one-metre treads and a one-voxel-thick
//! terminal wall. The viewer can open the very same scene with F6.
use glam::DVec3;
use std::path::Path;
use voxel_scene::{Overrides, Registry, Scene};
use voxel_sim::character::Character;

fn stairs() -> Scene {
    Scene::read(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/stairs/stairs.scene.ron"),
        &Registry::core(),
        &Overrides::default(),
    )
    .unwrap()
}

#[test]
fn a_file_backed_staircase_keeps_the_player_grounded_over_each_riser_and_drop() {
    let scene = stairs();
    let (mut world, gravity) = scene.character_world().unwrap();
    let mut player = Character::from_eye(DVec3::Y * 1.625);
    let mut levels = vec![0];
    for _ in 0..650 {
        let hit = player
            .step(&mut world, DVec3::X * 4.5, false, gravity, 1. / 250.)
            .unwrap();
        assert!(hit.floor && player.grounded && !hit.inside);
        let height = (player.eye().y - 1.625) * 16.;
        assert_eq!(height, height.round());
        if *levels.last().unwrap() != height as i32 {
            levels.push(height as i32);
        }
    }
    assert_eq!(levels, [0, 1, 2, 3, 4, 3, 2, 1, 0]);
    assert_eq!(player.centre_m.x, 10. - player.half_m.x);

    let mut disabled = Character::from_eye(DVec3::Y * 1.625);
    disabled.max_step_m = 0.;
    for _ in 0..250 {
        disabled
            .step(&mut world, DVec3::X * 4.5, false, gravity, 1. / 250.)
            .unwrap();
    }
    assert_eq!(disabled.centre_m.x, 1. - disabled.half_m.x);
    assert_eq!(disabled.eye().y, 1.625);
}

#[test]
#[ignore = "CPU step timings, run with --release --ignored --nocapture"]
fn measure_grounded_voxel_step_cost() {
    let scene = stairs();
    let cases = [
        ("flat, steps off", 3., 0., false),
        ("flat, steps on", 3., Character::DEFAULT_STEP_M, false),
        ("authored stairs", 0., Character::DEFAULT_STEP_M, false),
        (
            "against the wall, steps on",
            0.,
            Character::DEFAULT_STEP_M,
            true,
        ),
        ("against the wall, steps off", 0., 0., true),
    ];
    for (name, z, max_step, wall) in cases.into_iter().chain(cases.into_iter().rev()) {
        let (mut world, gravity) = scene.character_world().unwrap();
        let mut player = Character::from_eye(DVec3::new(if wall { 9.6875 } else { 0. }, 1.625, z));
        player.max_step_m = max_step;
        let mut direction = 1.;
        let mut timings = Vec::new();
        let mut risers = 0;
        for i in 0..14_000 {
            if !wall && player.centre_m.x >= 9. {
                direction = -1.;
            }
            if player.centre_m.x <= 0. {
                direction = 1.;
            }
            let height = player.eye().y;
            let start = std::time::Instant::now();
            let m = player
                .step(
                    &mut world,
                    DVec3::X * (4.5 * direction),
                    false,
                    gravity,
                    1. / 250.,
                )
                .unwrap();
            let ns = start.elapsed().as_nanos();
            assert!(m.floor);
            if i >= 2000 {
                timings.push(ns);
                risers += usize::from(player.eye().y != height);
            }
        }
        timings.sort_unstable();
        let n = timings.len();
        eprintln!(
            "{name}: {n} steps, {risers} height changes, p50 {:.3} µs, p99 {:.3} µs",
            timings[n / 2] as f64 / 1000.,
            timings[n * 99 / 100] as f64 / 1000.
        );
    }
}
