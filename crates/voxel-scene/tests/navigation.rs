//! Exercise the normal scene composition, gameplay collision cache and character.
use glam::DVec3;
use std::path::Path;
use voxel_engine::edit::Shape;
use voxel_scene::{Change, Overrides, Registry, Scene};
use voxel_sim::character::Character;
use voxel_sim::navigation::{FollowStatus, GroundLimits, GroundRoute, GroundStatus};
use voxel_sim::voxels::WorldVoxels;

fn course() -> Scene {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/navigation/navigation.scene.ron");
    Scene::read(&file, &Registry::core(), &Overrides::default()).unwrap()
}

fn at(foot: DVec3) -> Character {
    let mut agent = Character::from_eye(foot + DVec3::Y * 1.625);
    agent.grounded = true;
    agent
}

fn paint(scene: &mut Scene, world: &mut WorldVoxels, lo: [i64; 3], hi: [i64; 3]) -> Change {
    let undo = scene
        .apply(Change::Voxels {
            layer: "course".into(),
            brush: Shape::Box { lo, hi },
            material: "stone".into(),
        })
        .unwrap();
    invalidate(scene, world);
    undo
}

fn invalidate(scene: &mut Scene, world: &mut WorldVoxels) {
    let boxes = scene.take_placement_boxes();
    assert!(!boxes.is_empty());
    for b in boxes {
        world.forget(b.lo, b.hi);
    }
}

fn query(
    world: &mut WorldVoxels,
    agent: Character,
    goal: DVec3,
    limits: GroundLimits,
) -> (GroundStatus, Option<GroundRoute>) {
    let mut search = world.ground_path(agent, goal, limits).unwrap();
    assert_eq!(search.advance(world, 0).unwrap(), search.status());
    while search.advance(world, 4).unwrap() == GroundStatus::Searching {}
    (search.status(), search.route().cloned())
}

fn walk(
    route: &GroundRoute,
    world: &mut WorldVoxels,
    mut agent: Character,
    gravity: f64,
) -> (DVec3, Vec<f64>) {
    let mut next = 0;
    let mut levels = Vec::new();
    for _ in 0..30_000 {
        match route
            .walk(&mut next, world, &mut agent, 4.5, gravity, 1. / 250.)
            .unwrap()
        {
            FollowStatus::Walking => {
                assert!(agent.grounded);
                let foot = agent.centre_m.y - agent.half_m.y;
                if levels.last() != Some(&foot) {
                    levels.push(foot);
                }
            }
            FollowStatus::Arrived => return (agent.centre_m - DVec3::Y * agent.half_m.y, levels),
            other => panic!(
                "unexpected {other:?} at waypoint {next}, centre {:?}",
                agent.centre_m
            ),
        }
    }
    panic!("failed to reach the goal");
}

#[test]
fn authored_obstruction_stairs_and_off_lattice_goal_are_walked_then_replanned_after_an_edit() {
    let mut scene = course();
    let (mut world, gravity) = scene.character_world().unwrap();
    let start = at(DVec3::ZERO);
    let goal = DVec3::new(4.75, 0.25, 0.1375);
    let limits = GroundLimits::default();
    let (_, route) = query(&mut world, start, goal, limits);
    let route = route.unwrap();
    let (end, levels) = walk(&route, &mut world, start, gravity);
    assert!(end.abs_diff_eq(goal, 1e-9));
    assert!(levels.iter().any(|&level| level == 0.0625));
    assert_eq!(levels.last(), Some(&0.25));
    let side = route
        .feet_m()
        .iter()
        .find(|p| p.z.abs() >= 1.)
        .unwrap()
        .z
        .signum();
    let mut pending = world.ground_path(start, goal, limits).unwrap();
    assert_eq!(
        pending.advance(&mut world, 1).unwrap(),
        GroundStatus::Searching
    );
    let (lo, hi) = if side < 0. { (-255, -12) } else { (11, 255) };
    let undo = paint(&mut scene, &mut world, [24, 0, lo], [31, 31, hi]);
    assert!(!route.is_current(&world));
    assert_eq!(
        pending.advance(&mut world, 4).unwrap(),
        GroundStatus::Invalidated
    );
    assert_eq!(
        route
            .walk(&mut 0, &mut world, &mut start.clone(), 4.5, gravity, 0.004)
            .unwrap(),
        FollowStatus::Invalidated
    );
    let (_, alternative) = query(&mut world, start, goal, limits);
    let alternative = alternative.unwrap();
    assert!(alternative.feet_m().iter().any(|p| p.z * side <= -1.));
    assert!(walk(&alternative, &mut world, start, gravity)
        .0
        .abs_diff_eq(goal, 1e-9));
    scene.apply(undo).unwrap();
    invalidate(&mut scene, &mut world);
    let restored = query(&mut world, start, goal, limits).1.unwrap();
    assert_eq!(restored.feet_m(), route.feet_m());
    assert!(!restored.is_current(&scene.character_world().unwrap().0));
}

#[test]
fn distinguishes_limits_blocked_endpoints_headroom_and_exhaustion() {
    let mut scene = course();
    let (mut world, _) = scene.character_world().unwrap();
    let start = at(DVec3::ZERO);
    let limits = GroundLimits {
        radius_voxels: 64,
        ..Default::default()
    };
    assert_eq!(
        query(&mut world, start, DVec3::X * 5., limits).0,
        GroundStatus::OutsideBounds
    );
    assert_eq!(
        query(&mut world, at(DVec3::Y * 0.5), DVec3::ZERO, limits).0,
        GroundStatus::BlockedStart
    );
    assert_eq!(
        query(&mut world, start, DVec3::new(1.6, 0.125, 0.), limits).0,
        GroundStatus::BlockedGoal
    );
    assert_eq!(
        query(
            &mut world,
            start,
            DVec3::Z * 2.,
            GroundLimits {
                max_expansions: 1,
                ..limits
            }
        )
        .0,
        GroundStatus::BudgetExhausted
    );
    // A solid wall from one side of the local search box to the other
    // includes an aperture only 1.5 m high. A shorter agent fits.
    paint(&mut scene, &mut world, [-5, 0, 16], [64, 31, 16]);
    paint(&mut scene, &mut world, [-64, 0, 16], [-21, 31, 16]);
    paint(&mut scene, &mut world, [-20, 24, 16], [-6, 31, 16]);
    let goal = DVec3::Z * 3.;
    assert_eq!(
        query(&mut world, start, goal, limits).0,
        GroundStatus::Unreachable
    );
    let short = Character {
        centre_m: DVec3::Y * 0.625,
        half_m: DVec3::new(0.3125, 0.625, 0.3125),
        ..start
    };
    assert_eq!(
        query(&mut world, short, goal, limits).0,
        GroundStatus::Unreachable
    );
    // The centre of the narrow doorway falls between the default grid lines.
    let fine = GroundLimits {
        stride_voxels: 4,
        ..limits
    };
    assert_eq!(
        query(&mut world, start, goal, fine).0,
        GroundStatus::Unreachable
    );
    let route = query(&mut world, short, goal, fine).1.unwrap();
    assert!(walk(&route, &mut world, short, -9.81)
        .0
        .abs_diff_eq(goal, 1e-9));
    let steps_off = Character {
        max_step_m: 0.,
        ..start
    };
    assert_eq!(
        query(&mut world, steps_off, DVec3::new(3.5, 0.1875, 0.), limits).0,
        GroundStatus::Unreachable
    );
}

#[test]
fn keeps_voxel_corridors_and_steps_exact_at_both_signed_204_km_sites() {
    let mut scene = course();
    let (mut world, g) = scene.character_world().unwrap();
    for sign in [-1i64, 1] {
        let base = sign * 3_276_800;
        let cell = |x, y, z| [base + x, y, -base + z];
        paint(&mut scene, &mut world, cell(12, 0, -7), cell(15, 35, 7));
        paint(&mut scene, &mut world, cell(32, 0, -8), cell(48, 0, 8));
        let foot = DVec3::new(base as f64 / 16. + 0.008, 0., -base as f64 / 16. + 0.017);
        let goal = DVec3::new(base as f64 / 16. + 2.59, 0.0625, -base as f64 / 16. + 0.075);
        let start = at(foot);
        let route = query(&mut world, start, goal, GroundLimits::default())
            .1
            .unwrap();
        assert!(route.feet_m().iter().any(|p| (p.z - foot.z).abs() >= 0.5));
        assert!(walk(&route, &mut world, start, g).0.abs_diff_eq(goal, 1e-9));
    }
}

#[test]
fn checked_stride_rejects_a_pit_between_two_supported_endpoints() {
    let mut scene = course();
    let (mut world, gravity) = scene.character_world().unwrap();
    let start = at(DVec3::new(20., 0., 0.));
    let goal = DVec3::new(23., 0., 0.);
    let limits = GroundLimits {
        stride_voxels: 32,
        radius_voxels: 64,
        ..Default::default()
    };
    let lo = [333, -16, -80];
    let hi = [345, -1, 80];
    let undo = scene
        .apply(Change::Voxels {
            layer: "course".into(),
            brush: Shape::Box { lo, hi },
            material: "air".into(),
        })
        .unwrap();
    invalidate(&mut scene, &mut world);
    assert_eq!(
        query(&mut world, start, goal, limits).0,
        GroundStatus::Unreachable
    );
    scene.apply(undo).unwrap();
    invalidate(&mut scene, &mut world);
    let route = query(&mut world, start, goal, limits).1.unwrap();
    assert!(walk(&route, &mut world, start, gravity)
        .0
        .abs_diff_eq(goal, 1e-9));
}

#[test]
fn collision_edits_invalidate_routes_but_normal_chunk_eviction_does_not() {
    let scene = course();
    let (mut world, _) = scene.character_world().unwrap();
    let route = query(
        &mut world,
        at(DVec3::ZERO),
        DVec3::Z,
        GroundLimits::default(),
    )
    .1
    .unwrap();
    world.capacity = 1;
    let cell = [300, 2, 0];
    assert_eq!(world.at(cell).1, 0);
    assert!(route.is_current(&world));
    world.patch(cell, 0);
    assert!(route.is_current(&world));
    world.patch(cell, 2);
    assert!(!route.is_current(&world));
}

#[test]
#[ignore = "local CPU timings"]
fn measure_bounded_authored_route() {
    let scene = course();
    let (mut world, _) = scene.character_world().unwrap();
    let mut total = Vec::new();
    let mut slices = Vec::new();
    let mut first = 0.;
    let mut expanded = 0;
    for i in 0..64 {
        let now = std::time::Instant::now();
        let mut search = world
            .ground_path(
                at(DVec3::ZERO),
                DVec3::new(4.75, 0.25, 0.1375),
                GroundLimits::default(),
            )
            .unwrap();
        loop {
            let slice = std::time::Instant::now();
            let status = search.advance(&mut world, 4).unwrap();
            if i > 0 {
                slices.push(slice.elapsed().as_secs_f64() * 1000.);
            }
            if status != GroundStatus::Searching {
                assert_eq!(status, GroundStatus::Found);
                break;
            }
        }
        let ms = now.elapsed().as_secs_f64() * 1000.;
        expanded = search.expanded();
        if i == 0 {
            first = ms;
        } else {
            total.push(ms);
        }
    }
    total.sort_by(f64::total_cmp);
    slices.sort_by(f64::total_cmp);
    eprintln!("{expanded} expansions, cold {first:.3} ms, warm complete p50 {:.3} p99 {:.3} ms, four-entry slice p50 {:.3} p99 {:.3} ms",total[total.len()/2],total[total.len()*99/100],slices[slices.len()/2],slices[slices.len()*99/100]);
}
