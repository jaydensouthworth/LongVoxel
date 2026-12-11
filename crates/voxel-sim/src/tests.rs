use crate::app::Sim;
use crate::data::{BodyLibrary, PhysicsDefs};

const TEST_PHYSICS: &str = include_str!("../tests/data/physics.ron");
use crate::physics::*;
use crate::runner::SimHandle;
use crate::shape::VoxelShape;
use crate::voxels::{Phase, WorldVoxels};
use crate::VOXEL_M;
use crate::ecs::{Entity, World};
use glam::{DVec3, IVec3, Quat, Vec3};
use std::sync::Arc;
use voxel_engine::source::{RegionClass, VoxelSource};

const STONE: u8 = 1;
const WOOD: u8 = 2;
const WATER: u8 = 3;

/// Stone below voxel height `ground`, water from there up to `water`.
struct Layers {
    ground: i64,
    water: i64,
}

impl Layers {
    fn at(&self, y: i64) -> u8 {
        if y < self.ground {
            STONE
        } else if y < self.water {
            WATER
        } else {
            0
        }
    }
}

impl VoxelSource for Layers {
    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        let (lo, hi) = (o[1], o[1] + s);
        if hi <= self.ground {
            RegionClass::Solid(STONE)
        } else if lo >= self.ground.max(self.water) {
            RegionClass::Empty
        } else if lo >= self.ground && hi <= self.water {
            RegionClass::Solid(WATER)
        } else {
            RegionClass::Mixed
        }
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64usize {
            let m = self.at(o[1] + ((i >> 2) & 3) as i64 * cell);
            if m != 0 {
                mask |= 1 << i;
                mats[i] = m;
            }
        }
        mask
    }
}

fn phases() -> [Phase; 256] {
    let mut p = [Phase::Solid; 256];
    p[WATER as usize] = Phase::Liquid;
    p
}

fn matters() -> Matters {
    let mut table = Box::new([Matter::default(); 256]);
    table[STONE as usize] = Matter { phase: Phase::Solid, density: 2600.0, friction: 0.7, restitution: 0.0 };
    table[WOOD as usize] = Matter { phase: Phase::Solid, density: 600.0, friction: 0.5, restitution: 0.0 };
    table[WATER as usize] = Matter { phase: Phase::Liquid, density: 1000.0, friction: 0.0, restitution: 0.0 };
    Matters(table)
}

fn sim(ground: i64, water: i64) -> Sim {
    let mut sim = Sim::new(60.0);
    sim.add_plugin(PhysicsPlugin {
        config: PhysicsConfig::default(),
        matters: matters(),
        voxels: WorldVoxels::new(Arc::new(Layers { ground, water }), phases()),
    });
    sim
}

fn wood_crate() -> Arc<VoxelShape> {
    Arc::new(VoxelShape::cuboid([12; 3], WOOD, 600.0))
}

fn stone_ball() -> Arc<VoxelShape> {
    Arc::new(VoxelShape::ball(6.0, STONE, 2600.0))
}

fn put(sim: &mut Sim, shape: &Arc<VoxelShape>, pos: [f64; 3]) -> Entity {
    sim.world.spawn(BodyBundle::new(shape.clone(), 0, DVec3::from(pos), Quat::IDENTITY))
}

fn pose(sim: &Sim, e: Entity) -> Pose {
    *sim.world.get::<Pose>(e).unwrap()
}

fn run(sim: &mut Sim, steps: u32) {
    for _ in 0..steps {
        sim.step();
    }
}

#[test]
fn shape_of_a_crate() {
    let s = wood_crate();
    let side = 12.0 * VOXEL_M;
    assert!((s.mass - 600.0 * side.powi(3)).abs() < 0.01 * s.mass);
    assert!((s.com - Vec3::splat(side / 2.0)).length() < 1e-4);
    // a cube's inertia: m s² / 6
    let i = s.mass * side * side / 6.0;
    assert!((1.0 / s.inv_inertia.x_axis.x - i).abs() < 0.01 * i);
    assert_eq!(s.shell.len(), 12 * 12 * 12 - 10 * 10 * 10);
    assert!((s.samples.len() as f32 * s.sample_volume - side.powi(3)).abs() < 1e-4);
}

#[test]
fn gameplay_rays_filter_liquid_and_follow_patched_collision_voxels() {
    let mut world = WorldVoxels::new(Arc::new(Layers { ground: 0, water: 2 }), phases());
    for x in [-2_000_000.0, 2_000_000.0] {
        let start = DVec3::new(x + 0.09375, 0.1875, -x + 0.03125);
        let down = DVec3::NEG_Y;
        let first = world.raycast(start, down, 1.0, |_, _| true).unwrap().unwrap();
        assert_eq!((first.distance_m, first.value), (0.0625, WATER));
        assert_eq!(first.entry_normal, [0, 1, 0]);
        let solid = |phase, _| phase == Phase::Solid;
        let floor = world.raycast(start, down, 1.0, solid).unwrap().unwrap();
        assert_eq!((floor.voxel[1], floor.distance_m, floor.value), (-1, 0.1875, STONE));
        world.patch(first.voxel, WOOD);
        let patched = world.raycast(start, down, 1.0, solid).unwrap().unwrap();
        assert_eq!((patched.voxel, patched.distance_m, patched.value), (first.voxel, 0.0625, WOOD));
        world.forget(first.voxel, first.voxel);
        assert_eq!(world.raycast(start, down, 1.0, solid).unwrap().unwrap(), floor);
    }
}

#[test]
fn window_is_the_source() {
    let mut w = WorldVoxels::new(Arc::new(Layers { ground: 3, water: 9 }), phases());
    let win = w.window([-20, -20, -20], [30, 30, 30]);
    for y in -20..=30i64 {
        for (x, z) in [(-20i64, 5i64), (0, 0), (17, -3), (30, 30)] {
            let c = IVec3::new((x - win.base[0]) as i32, (y - win.base[1]) as i32, (z - win.base[2]) as i32);
            assert_eq!(win.solid(c), y < 3, "solid at {y}");
            assert_eq!(win.liquid(c), (3..9).contains(&y), "liquid at {y}");
            assert_eq!(win.material(c), if y < 3 { STONE } else if y < 9 { WATER } else { 0 });
        }
    }
    assert!(win.any_solid && win.any_liquid);
}

#[test]
fn a_crate_comes_to_rest_on_the_ground() {
    let mut sim = sim(0, 0);
    let e = put(&mut sim, &wood_crate(), [0.1, 1.375, 0.2]);
    run(&mut sim, 240);
    let p = pose(&sim, e);
    assert!((p.pos.y - 0.375).abs() < 0.01, "rests at {}", p.pos.y);
    assert!((p.pos.x - 0.1).abs() < 0.01 && (p.pos.z - 0.2).abs() < 0.01, "drifted to {:?}, turned {:?}", p.pos, p.rot);
    assert!(p.rot.w.abs() > 0.9995, "turned: {:?}", p.rot);
    assert!(sim.world.get::<Sleep>(e).unwrap().asleep, "still awake");
}

#[test]
fn a_tilted_crate_falls_flat() {
    let mut sim = sim(0, 0);
    let e = put(&mut sim, &wood_crate(), [0.0, 1.0, 0.0]);
    sim.world.get_mut::<Pose>(e).unwrap().rot = Quat::from_euler(glam::EulerRot::XYZ, 0.5, 0.3, 0.2);
    run(&mut sim, 480);
    let p = pose(&sim, e);
    // on a face: its middle half its side up (edges are rounded by the
    // balls, so a hair lower while it is on one)
    assert!((p.pos.y - 0.375).abs() < 0.015, "rests at {}", p.pos.y);
    assert!(sim.world.get::<Sleep>(e).unwrap().asleep, "still awake");
}

#[test]
fn a_stack_stands() {
    let mut sim = sim(0, 0);
    let c = wood_crate();
    let es: Vec<Entity> = (0..4).map(|i| put(&mut sim, &c, [0.0, 0.375 + 0.76 * i as f64 + 0.01, 0.0])).collect();
    run(&mut sim, 600);
    for (i, e) in es.iter().enumerate() {
        let p = pose(&sim, *e);
        assert!((p.pos.y - (0.375 + 0.75 * i as f64)).abs() < 0.03, "crate {i} at {}", p.pos.y);
        assert!(p.pos.x.abs() < 0.03 && p.pos.z.abs() < 0.03, "crate {i} slid to {:?}", p.pos);
    }
}

#[test]
fn a_slab_slides_to_a_stop() {
    let mut sim = sim(0, 0);
    let slab = Arc::new(VoxelShape::cuboid([24, 5, 16], WOOD, 600.0));
    let e = put(&mut sim, &slab, [0.0, 2.5 * VOXEL_M as f64, 0.0]);
    sim.world.get_mut::<Velocity>(e).unwrap().lin = Vec3::new(3.0, 0.0, 0.0);
    run(&mut sim, 300);
    let p = pose(&sim, e);
    // v² / (2 μ g), μ the mean of wood's and stone's
    let expect = 9.0 / (2.0 * (0.5f64 * 0.7).sqrt() * 9.81);
    assert!((p.pos.x - expect).abs() < 0.3 * expect, "slid {} of {expect}", p.pos.x);
    assert!((p.pos.y - 2.5 * VOXEL_M as f64).abs() < 0.01 && p.pos.z.abs() < 0.05);
}

#[test]
fn a_fast_fall_does_not_pass_through() {
    let mut sim = sim(0, 0);
    let e = put(&mut sim, &stone_ball(), [0.0, 5.0, 0.0]);
    sim.world.get_mut::<Velocity>(e).unwrap().lin = Vec3::new(0.0, -40.0, 0.0);
    let mut lowest = f64::MAX;
    for _ in 0..180 {
        sim.step();
        lowest = lowest.min(pose(&sim, e).pos.y);
    }
    assert!(lowest > 0.375 - 0.2, "went down to {lowest}");
    // (a ball of voxels has facets, and lies on whichever it came to
    // rest on: its middle is not always the same height)
    let y = pose(&sim, e).pos.y;
    assert!(y > 0.36 && y < 0.42, "rests at {y}");
}

#[test]
fn a_ball_rests_on_a_crate() {
    let mut sim = sim(0, 0);
    let c = put(&mut sim, &wood_crate(), [0.0, 0.375, 0.0]);
    let b = put(&mut sim, &stone_ball(), [0.02, 0.75 + 0.375 + 0.3, 0.01]);
    run(&mut sim, 360);
    assert!((pose(&sim, b).pos.y - 1.125).abs() < 0.02, "ball at {}", pose(&sim, b).pos.y);
    assert!((pose(&sim, c).pos.y - 0.375).abs() < 0.01, "crate at {}", pose(&sim, c).pos.y);
}

#[test]
fn wood_floats_and_stone_sinks() {
    let mut sim = sim(-64, 0);
    let w = put(&mut sim, &wood_crate(), [0.0, 0.8, 0.0]);
    let s = put(&mut sim, &stone_ball(), [3.0, 0.8, 0.0]);
    run(&mut sim, 900);
    // six tenths of it under: its middle 7.5 cm below the surface
    let y = pose(&sim, w).pos.y;
    assert!(y > -0.2 && y < 0.06, "wood at {y}");
    assert!(sim.world.get::<Velocity>(w).unwrap().lin.length() < 0.2);
    let y = pose(&sim, s).pos.y;
    assert!((y - (-4.0 + 0.375)).abs() < 0.02, "stone at {y}");
}

#[test]
fn a_crate_afloat_on_the_worlds_own_water_comes_to_rest() {
    // The crate of `wood_floats_and_stone_sinks`, looked at for longer.
    // Its weight is borne up at 216 points, each standing for a block
    // of it two voxels high. A point was in the water or out of it with
    // its block's middle voxel, so a whole layer of them - a sixth of
    // the crate's lift - went in and out together: twenty seconds on
    // the crate was rocking still, at up to a quarter of a radian a
    // second, and it never fell asleep. Borne up by as much of each
    // block as is under the surface, it lies still with six tenths of
    // it under.
    let mut sim = sim(-64, 0);
    let w = put(&mut sim, &wood_crate(), [0.0, 0.8, 0.0]);
    let mut slept = None;
    for k in 0..1800 {
        sim.step();
        if slept.is_none() && sim.world.get::<Sleep>(w).unwrap().asleep {
            slept = Some(k as f32 / 60.0);
        }
    }
    let (part, y) = (sim.world.get::<Soak>(w).unwrap().part, pose(&sim, w).pos.y);
    println!("a crate let fall on a lake: asleep after {slept:?} s, {part:.3} of it under, its middle at {y:.3} m");
    assert!(slept.is_some_and(|t| t < 20.0) && sim.world.get::<Sleep>(w).unwrap().asleep, "asleep after {slept:?} s");
    assert!((part - 0.6).abs() < 0.02 && y > -0.25 && y < 0.05, "{part} of it under, its middle at {y} m");
}

#[test]
fn a_thin_light_thing_afloat_lies_still() {
    // A tile of snow, one voxel thick and four across (the scene's
    // "tile": what a cloth is made of), let fall on a lake. All its
    // lift comes on within its own thickness, and the lift was found
    // where the tile lay at the start of a step and held through the
    // step: it hopped on the water for as long as anyone looked, in it
    // and out of it at a metre a second. Borne up as it will lie half
    // a step on, it floats, four tenths of it under, and falls asleep.
    //
    // And as it will be turned half a step on: let fall askew and
    // tumbling, and no longer hopping, it rocked where it floated at
    // seven radians a second - the liquid rights what tips, and that
    // too gained at every swing.
    let mut sim = sim(-64, 0);
    let tile = Arc::new(VoxelShape::cuboid([4, 1, 4], WOOD, 400.0));
    let flat = put(&mut sim, &tile, [0.0, 0.5, 0.0]);
    let askew = sim.world.spawn(
        BodyBundle::new(tile.clone(), 0, DVec3::new(3.0, 0.9, 0.0), Quat::from_euler(glam::EulerRot::XYZ, 0.7, 1.3, 0.4))
            .with_velocity(Vec3::ZERO, Vec3::new(3.0, 1.0, -2.0)),
    );
    let (mut slept, mut fastest) = ([None; 2], 0f32);
    for k in 0..1800 {
        sim.step();
        for (i, e) in [flat, askew].into_iter().enumerate() {
            let v = *sim.world.get::<Velocity>(e).unwrap();
            if k > 600 {
                fastest = fastest.max(v.lin.length()).max(v.ang.length() * 0.2);
            }
            if slept[i].is_none() && sim.world.get::<Sleep>(e).unwrap().asleep {
                slept[i] = Some(k as f32 / 60.0);
            }
        }
    }
    for (i, e) in [flat, askew].into_iter().enumerate() {
        let (part, y) = (sim.world.get::<Soak>(e).unwrap().part, pose(&sim, e).pos.y);
        println!("a tile let fall on a lake{}: asleep after {:?} s, {part:.3} of it under, its middle at {:.1} mm", if i == 1 { ", tumbling" } else { "" }, slept[i], y * 1e3);
        assert!(slept[i].is_some() && sim.world.get::<Sleep>(e).unwrap().asleep, "tile {i}: asleep after {:?} s", slept[i]);
        assert!((part - 0.4).abs() < 0.05 && y.abs() < 0.04, "tile {i}: {part} of it under, its middle at {y} m");
    }
    assert!(fastest < 0.1, "from ten seconds on they go at up to {fastest} m/s (at their rims, turning)");
}

#[test]
fn the_ground_dug_from_under_a_sleeping_body() {
    use voxel_engine::edit::Edited;
    // the same layers, with an edit layer over them
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 0 })));
    let mut s = Sim::new(60.0);
    s.add_plugin(PhysicsPlugin {
        config: PhysicsConfig::default(),
        matters: matters(),
        voxels: WorldVoxels::new(edits.clone(), phases()),
    });
    let e = put(&mut s, &wood_crate(), [2.0, 1.0, 2.0]);
    run(&mut s, 240);
    let rest = pose(&s, e).pos.y;
    assert!(s.world.read::<Sleep>().get(e).unwrap().asleep, "at rest, and asleep");
    // a pit under it, a metre and a half deep and wider than the crate
    let c = [2.0 / VOXEL_M as f64, -12.0, 2.0 / VOXEL_M as f64];
    let (lo, hi) = edits.edit(|layer| {
        let (mut lo, mut hi) = ([i64::MAX; 3], [i64::MIN; 3]);
        for z in -16i64..16 {
            for y in -24i64..0 {
                for x in -16i64..16 {
                    let p = [c[0] as i64 + x, y, c[2] as i64 + z];
                    layer.set(p, 0);
                    lo = [0, 1, 2].map(|a| lo[a].min(p[a]));
                    hi = [0, 1, 2].map(|a| hi[a].max(p[a]));
                }
            }
        }
        (lo, hi)
    });
    // untold, the simulation still has the ground it asked about before
    run(&mut s, 30);
    assert!((pose(&s, e).pos.y - rest).abs() < 1e-6, "nothing has been said yet");
    world_changed(&mut s.world, lo, hi);
    run(&mut s, 240);
    let fell = rest - pose(&s, e).pos.y;
    assert!((fell - 1.5).abs() < 0.05, "it fell {fell:.3} m into a pit of 1.5");
}

#[test]
fn a_ball_dropped_into_a_dug_pit_rests_on_its_floor() {
    use voxel_engine::edit::Edited;
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 0 })));
    let mut s = Sim::new(60.0);
    s.add_plugin(PhysicsPlugin {
        config: PhysicsConfig::default(),
        matters: matters(),
        voxels: WorldVoxels::new(edits.clone(), phases()),
    });
    // a round pit, 1.2 m across the middle, its middle at the surface
    let c = [40.0, 0.0, 40.0];
    let (lo, hi) = edits.edit(|layer| layer.fill_sphere(c, 19.2, 0));
    world_changed(&mut s.world, lo, hi);
    let e = put(&mut s, &stone_ball(), [40.0 * VOXEL_M as f64, 1.0, 40.0 * VOXEL_M as f64]);
    run(&mut s, 360);
    let y = pose(&s, e).pos.y;
    // the pit is 1.2 m deep; the ball (radius 6 voxels) lies on its floor
    let floor = -19.2 * VOXEL_M as f64;
    assert!((y - (floor + 6.0 * VOXEL_M as f64)).abs() < 0.08, "the ball is at {y:.3} m; the pit's floor at {floor:.3}");
}

#[test]
fn a_piece_at_rest_becomes_ground_again() {
    use crate::rubble::{Rubble, RubblePlugin, Settling};
    use voxel_engine::edit::Edited;
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 0 })));
    let changed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut s = Sim::new(60.0);
    s.add_plugin(PhysicsPlugin {
        config: PhysicsConfig::default(),
        matters: matters(),
        voxels: WorldVoxels::new(edits.clone(), phases()),
    });
    s.add_plugin(RubblePlugin(Settling {
        edits: edits.clone(),
        after_s: 1.0,
        most: 4,
        changed: changed.clone(),
        writing: Default::default(),
        settled: Default::default(),
        stranded: Default::default(),
    }));
    // a wooden block let fall askew, and a ball beside it that is no rubble
    let shape = Arc::new(VoxelShape::cuboid([8, 6, 8], WOOD, 600.0));
    let e = s.world.spawn(BodyBundle::new(shape.clone(), 0, DVec3::new(3.0, 0.8, 3.0), Quat::from_rotation_z(0.5)));
    s.world.insert(e, Rubble::default());
    let ball = put(&mut s, &stone_ball(), [6.0, 0.8, 6.0]);
    run(&mut s, 600);
    assert!(!s.world.is_alive(e), "the block is a body no longer");
    assert!(s.world.is_alive(ball), "the ball still is");
    // its voxels are in the world, about as many as it had, on the ground
    let c = [(3.0 / VOXEL_M) as i64, 0, (3.0 / VOXEL_M) as i64];
    let (mut wood, mut middle, mut top) = (0i64, [0i64; 2], 0i64);
    for z in -12..12 {
        for y in 0..14 {
            for x in -12..12 {
                if edits.voxel([c[0] + x, y, c[2] + z]) == WOOD {
                    wood += 1;
                    middle = [middle[0] + c[0] + x, middle[1] + c[2] + z];
                    top = top.max(y + 1);
                }
            }
        }
    }
    assert!((wood - 384).abs() < 60, "{wood} voxels of wood in the world; the block had 384");
    assert_eq!(edits.voxel([c[0], -1, c[2]]), STONE, "the ground under it is as it was");
    assert_eq!(changed.lock().unwrap().len(), 1, "one change to draw");
    // ... and something dropped on the middle of it comes to rest on it
    let v = VOXEL_M as f64;
    let (mx, mz) = (middle[0] as f64 / wood as f64 * v + 0.5 * v, middle[1] as f64 / wood as f64 * v + 0.5 * v);
    let on = put(&mut s, &stone_ball(), [mx, top as f64 * v + 0.6, mz]);
    run(&mut s, 300);
    let y = pose(&s, on).pos.y;
    let want = top as f64 * v + 6.0 * v;
    assert!((y - want).abs() < 0.08, "a ball dropped on the settled block rests at {y:.3} m; on top of it is {want:.3}");
}

#[test]
fn a_blast_throws_what_lies_near_and_leaves_what_lies_far() {
    let mut s = sim(0, 0);
    let near = put(&mut s, &wood_crate(), [2.0, 0.5, 0.0]);
    let far = put(&mut s, &wood_crate(), [30.0, 0.5, 0.0]);
    run(&mut s, 240);
    let (was_near, was_far) = (pose(&s, near).pos, pose(&s, far).pos);
    assert!(s.world.read::<Sleep>().get(near).unwrap().asleep);
    blast(&mut s.world, DVec3::new(0.0, 0.3, 0.0), 6.0, 8.0);
    run(&mut s, 20);
    assert!(pose(&s, near).pos.y > was_near.y + 0.1, "the near one is in the air");
    run(&mut s, 400);
    let moved = pose(&s, near).pos.x - was_near.x;
    assert!(moved > 0.5, "the near one was thrown {moved:.2} m from the blast");
    assert!((pose(&s, far).pos - was_far).length() < 1e-6, "the far one has not stirred");
    assert!(s.world.read::<Sleep>().get(far).unwrap().asleep);
}

#[test]
fn the_scene_file_is_read() {
    let files = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let missing = files.join("missing.ron");
    let error = PhysicsDefs::load(&missing).unwrap_err().to_string();
    assert!(error.contains(missing.to_str().unwrap()));
    let defs = PhysicsDefs::load(&files.join("physics.ron")).unwrap();
    assert!(defs.bodies.len() >= 4);
    let mut reg = voxel_engine::material::MaterialRegistry::new();
    for name in defs.materials.keys() {
        reg.add(name, voxel_engine::material::Material::solid([0.5; 3], 0.0, 0.0));
    }
    let matters = defs.matters(&reg);
    let named = |n: &str| matters.0[(1..reg.len()).find(|&i| reg.name(i as u8) == n).unwrap()];
    assert_eq!(named("water").phase, Phase::Liquid);
    assert_eq!(named("water").density, 1000.0);
    assert_eq!(named("soil").phase, Phase::Solid);
    assert_eq!(named("decoration").phase, Phase::Nothing);
    assert_eq!(named("rock").density, 2700.0);
    let lib = defs.library(&reg, &matters);
    assert_eq!(lib.models.len(), defs.bodies.len());
    assert!(lib.body("crate", DVec3::ZERO, Quat::IDENTITY).is_some());
    assert!(PhysicsDefs::parse("(tick_hz: 60.0, nonsense: 1)").is_err());
}

#[test]
fn the_thread_steps_and_publishes() {
    let sim = sim(0, 0);
    let handle = SimHandle::spawn(sim);
    let c = wood_crate();
    handle.send(move |world: &mut World| {
        world.spawn(BodyBundle::new(c, 7, DVec3::new(0.0, 2.0, 0.0), Quat::IDENTITY));
    });
    let began = std::time::Instant::now();
    loop {
        let snap = handle.snapshot();
        if snap.step > 12 && snap.bodies.len() == 1 {
            let b = snap.bodies[0];
            assert_eq!(b.model, 7);
            assert!(b.cur.pos.y < 2.0 && b.prev.pos.y >= b.cur.pos.y);
            let mid = b.at(0.5).pos.y;
            assert!(mid <= b.prev.pos.y && mid >= b.cur.pos.y);
            break;
        }
        assert!(began.elapsed().as_secs() < 5, "no step published");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = BodyLibrary::default();
}

#[test]
fn extracted_bodies_keep_their_owners_scene_id() {
    use crate::runner::SnapshotOut;
    use voxel_ecs::id::Id;

    let mut sim = sim(0, 0);
    sim.add_plugin(crate::soft::SoftPlugin);
    let shape = wood_crate();
    let rigid = |model| BodyBundle::new(shape.clone(), model, DVec3::Y, Quat::IDENTITY);
    let cloth = |model| {
        SoftBody::cloth(SoftKind::default(), model, shape.clone(), DVec3::Y, Vec3::X, Vec3::Z, (2, 2), |_, _| false)
    };
    let rigid_id = Id(0x9234_5678_9abc_def0);
    let cloth_id = Id(0x1234_5678_9abc_def0);
    let tagged = sim.world.spawn_id(rigid_id, rigid(1));
    sim.world.spawn(rigid(2));
    sim.world.spawn_id(cloth_id, (cloth(3),));
    sim.world.spawn((cloth(4),));
    sim.extract();
    {
        let snapshot = sim.world.resource::<SnapshotOut>();
        for (model, id, count) in [(1, rigid_id.0, 1), (2, 0, 1), (3, cloth_id.0, 4), (4, 0, 4)] {
            let mut piece_ids = std::collections::HashSet::new();
            for body in snapshot.0.bodies.iter().filter(|b| b.model == model) {
                assert_eq!(body.scene, id);
                assert!(piece_ids.insert(body.id));
            }
            assert_eq!(piece_ids.len(), count);
        }
    }
    // A new body can immediately take the old render slot.
    assert!(sim.world.despawn(tagged));
    assert_eq!(sim.world.spawn(rigid(1)).index, tagged.index);
    sim.extract();
    let snapshot = sim.world.resource::<SnapshotOut>();
    assert_eq!(snapshot.0.bodies.iter().find(|b| b.model == 1).unwrap().scene, 0);
}

/// A paused scene shows startup and edits without integrating. Each manual
/// tick completes in queue order and exposes its final pose immediately.
#[test]
fn the_paused_thread_publishes_edits_and_single_steps() {
    use crate::app::StepSet;
    use crate::runner::Snapshot;
    use std::time::{Duration, Instant};

    let mut sim = sim(0, 0);
    let shape = wood_crate();
    sim.on_startup(move |w| {
        w.spawn(BodyBundle::new(shape.clone(), 7, DVec3::new(0.0, 3.0, 0.0), Quat::IDENTITY));
    });
    // Manual ticks have no wall-clock deadline.
    sim.on_step(StepSet::Control, |w| assert!(!w.has_resource::<crate::runner::RealTime>()));
    let handle = SimHandle::spawn_paused(sim);
    let first = handle.snapshot();
    assert_eq!(first.step, 0);
    assert_eq!(first.bodies.len(), 1);
    assert_eq!(first.bodies[0].cur.pos.y, 3.0);
    let shape = wood_crate();
    handle.send(move |w| {
        w.spawn(BodyBundle::new(shape, 12, DVec3::new(2.0, 4.0, 0.0), Quat::IDENTITY));
    });
    let wait_for = |predicate: fn(&Snapshot) -> bool| {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let snap = handle.snapshot();
            if predicate(&snap) {
                return snap;
            }
            assert!(Instant::now() < until, "paused edit was never published");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let edited = wait_for(|snap| snap.bodies.len() == 2);
    assert_eq!(edited.step, 0);
    assert!(edited.at.is_none());
    handle.send(|w| {
        let drop = w.read::<crate::physics::RigidBody>().entities()[0];
        w.despawn_later(drop);
    });
    let one = handle.step_once().unwrap();
    assert_eq!((one.step, one.bodies.len(), one.bodies[0].model), (1, 1, 12));
    assert!(one.bodies[0].cur.pos.y < 4.0);
    assert_eq!(one.alpha(Instant::now()), 1.0);
    let two = handle.step_once().unwrap();
    assert_eq!(two.step, 2);
    assert!(two.bodies[0].cur.pos.y < one.bodies[0].cur.pos.y);
    // Editing after a manual tick publishes again at the same step.
    handle.send(|w| {
        let e = w.read::<crate::physics::RigidBody>().entities()[0];
        w.despawn_later(e);
    });
    assert_eq!(wait_for(|snap| snap.bodies.is_empty()).step, 2);
}

#[test]
fn a_resumed_worker_can_be_paused_and_stepped_again() {
    use crate::runner::RealTime;
    use std::sync::mpsc;
    use std::time::Duration;

    let mut sim = Sim::new(60.0);
    let (clock, steps) = mpsc::channel();
    sim.on_step(crate::app::StepSet::Control, move |w| {
        clock.send(w.has_resource::<RealTime>()).unwrap();
    });
    let handle = SimHandle::spawn_paused(sim);
    handle.set_paused(false);
    assert!(steps.recv_timeout(Duration::from_secs(3)).unwrap());
    handle.set_paused(true);
    let (reply, response) = mpsc::channel();
    handle.send(move |w| reply.send(w.resource::<crate::app::Time>().step).unwrap());
    let paused_step = response.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(steps.try_iter().all(|realtime| realtime));

    let manual = handle.step_once().unwrap();
    assert_eq!(manual.step, paused_step + 1);
    assert!(manual.at.is_none());
    assert!(!steps.recv_timeout(Duration::from_secs(3)).unwrap());
    handle.set_paused(false);
    assert!(steps.recv_timeout(Duration::from_secs(3)).unwrap());
}

/// `cargo test --release -p voxel-sim pile -- --ignored --nocapture`
#[test]
#[ignore]
fn pile() {
    let mut sim = sim(0, 0);
    let (c, b) = (wood_crate(), stone_ball());
    let mut k = 0;
    for layer in 0..8 {
        for x in 0..5 {
            for z in 0..5 {
                let shape = if (x + z + layer) % 3 == 0 { &b } else { &c };
                let jig = ((k * 37) % 11) as f64 * 0.02;
                put(&mut sim, shape, [x as f64 * 0.9 + jig, 0.6 + layer as f64 * 1.0, z as f64 * 0.9 - jig]);
                k += 1;
            }
        }
    }
    let (mut worst, mut total) = (0f32, 0f32);
    for i in 0..900 {
        sim.step();
        let st = *sim.world.resource::<PhysStats>();
        worst = worst.max(st.step_ms);
        total += st.step_ms;
        if i % 100 == 99 {
            println!("step {i}: {} bodies, {} awake, {} contacts, {} tests, {:.2} ms", st.bodies, st.awake, st.contacts, st.tests, st.step_ms);
        }
    }
    println!("mean {:.2} ms, worst {:.2} ms a step", total / 900.0, worst);
}

// ---- liquids ----

/// A lake beside land: where x < 0 the ground is `bed` high and water
/// stands on it up to `water`; where x >= 0 the ground is `land` high.
struct Shore {
    bed: i64,
    water: i64,
    land: i64,
}

impl Shore {
    fn at(&self, x: i64, y: i64) -> u8 {
        if x < 0 {
            if y < self.bed {
                STONE
            } else if y < self.water {
                WATER
            } else {
                0
            }
        } else if y < self.land {
            STONE
        } else {
            0
        }
    }
}

impl VoxelSource for Shore {
    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        let first = self.at(o[0], o[1]);
        for x in [o[0], o[0] + s - 1] {
            for y in o[1]..o[1] + s {
                if self.at(x, y) != first {
                    return RegionClass::Mixed;
                }
            }
        }
        if (o[0] < 0) != (o[0] + s - 1 < 0) {
            return RegionClass::Mixed;
        }
        if first == 0 {
            RegionClass::Empty
        } else {
            RegionClass::Solid(first)
        }
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64usize {
            let m = self.at(o[0] + (i & 3) as i64 * cell, o[1] + ((i >> 2) & 3) as i64 * cell);
            if m != 0 {
                mask |= 1 << i;
                mats[i] = m;
            }
        }
        mask
    }
}

use crate::fluid::Flow;
use voxel_engine::edit::Edited;

/// A shore with an edit layer over it, what the simulation knows of it,
/// and its liquids.
fn shore(bed: i64, water: i64, land: i64) -> (Arc<Edited>, WorldVoxels, Flow) {
    let edits = Arc::new(Edited::new(Arc::new(Shore { bed, water, land })));
    let voxels = WorldVoxels::new(edits.clone(), phases());
    let flow = Flow::new(edits.clone());
    (edits, voxels, flow)
}

/// Make the voxels `lo..=hi` be `m`, and tell the simulation.
fn set_box(edits: &Edited, voxels: &mut WorldVoxels, flow: &mut Flow, lo: [i64; 3], hi: [i64; 3], m: u8) {
    edits.edit(|l| {
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    l.set([x, y, z], m);
                }
            }
        }
    });
    voxels.forget(lo, hi);
    flow.disturbed(voxels, lo, hi);
}

/// Step until nothing moves (at most `most` steps); the steps it took.
fn settle(voxels: &mut WorldVoxels, flow: &mut Flow, most: u32) -> u32 {
    for i in 0..most {
        if flow.awake() == 0 {
            return i;
        }
        flow.step(voxels, None);
    }
    most
}

fn liquid_in(voxels: &mut WorldVoxels, lo: [i64; 3], hi: [i64; 3]) -> usize {
    let mut n = 0;
    voxels.liquid_in(lo, hi, |_| n += 1);
    n
}

#[test]
fn a_trench_dug_from_a_lake_fills_to_the_lakes_level() {
    // water stands 8 voxels deep; the land beside it is 12 high
    let (edits, mut voxels, mut flow) = shore(0, 8, 12);
    // a trench from the shore inland: 10 long, 3 wide, down to 4
    set_box(&edits, &mut voxels, &mut flow, [0, 4, 0], [9, 11, 2], 0);
    let steps = settle(&mut voxels, &mut flow, 400);
    assert!(steps < 400, "the water never came to rest");
    // full to the lake's surface and no higher
    assert_eq!(liquid_in(&mut voxels, [0, 4, 0], [9, 7, 2]), 10 * 4 * 3);
    assert_eq!(liquid_in(&mut voxels, [0, 8, 0], [9, 11, 2]), 0);
    assert_eq!(flow.made(), 10 * 4 * 3);
    // ... and the world has it: what draws it reads the same voxels
    assert_eq!(edits.voxel([9, 4, 1]), WATER);
    assert_eq!(edits.voxel([9, 8, 1]), 0);
    // it came in a voxel a step along the floor, each layer behind the
    // one under it - not all at once
    assert!((13..=20).contains(&steps), "a trench ten long and four deep filled in {steps} steps");
}

#[test]
fn a_crater_in_a_lakes_shore_fills_as_one_shape() {
    use voxel_engine::edit::Shape;
    // water stands 40 voxels deep; the land beside it is 60 high. A ball
    // of 64 voxels' radius is taken out of the shore, its middle at the
    // water's level
    let (edits, mut voxels, mut flow) = shore(0, 40, 60);
    let (c, r) = ([30.0, 40.0, 0.0], 64.0);
    let (lo, hi) = edits.edit(|l| l.fill(Shape::Ball { c, r }, 0));
    voxels.forget(lo, hi);
    flow.disturbed_ball(&mut voxels, c, r, None);
    assert_eq!(flow.floods(), 1, "the lake stands at its rim: it fills as a shape");
    // it rises, and is not there at once
    let mut seconds = 0.0;
    flow.flood(&mut voxels, 0.25);
    assert_eq!(edits.voxel([30, -20, 0]), WATER, "its bottom is under water first");
    assert_eq!(edits.voxel([30, 30, 0]), 0, "and its top not yet");
    while flow.floods() > 0 && seconds < 60.0 {
        flow.flood(&mut voxels, 1.0 / 60.0);
        seconds += 1.0 / 60.0;
    }
    assert!((1.0..20.0).contains(&seconds), "it filled in {seconds:.1} s");
    // full to the lake's surface and no higher, to its far wall; the
    // simulation and whatever draws it read the same
    for (p, m) in [([30, 39, 0], WATER), ([30, 40, 0], 0), ([80, 39, 20], WATER), ([30, -23, 0], WATER), ([30, -25, 0], STONE)] {
        assert_eq!(edits.voxel(p), m, "the world at {p:?}");
    }
    assert_eq!(liquid_in(&mut voxels, [60, 30, -8], [67, 39, 7]), 8 * 10 * 16);
    assert_eq!(liquid_in(&mut voxels, [60, 40, -8], [67, 47, 7]), 0);
    // ... and it is kept as two shapes, however many voxels it is of
    // (what ran in over the edge meanwhile apart)
    assert_eq!(edits.read(|l| l.size()).2, 2);
}

#[test]
fn a_hole_dug_in_a_lake_bed_fills_and_water_taken_out_comes_back() {
    let (edits, mut voxels, mut flow) = shore(0, 8, 12);
    // a pit in the bed, under the water
    set_box(&edits, &mut voxels, &mut flow, [-9, -5, 0], [-6, -1, 3], 0);
    // ... and a box of the lake itself taken out
    set_box(&edits, &mut voxels, &mut flow, [-20, 2, 0], [-17, 7, 3], 0);
    assert!(settle(&mut voxels, &mut flow, 400) < 400);
    assert_eq!(liquid_in(&mut voxels, [-9, -5, 0], [-6, -1, 3]), 4 * 5 * 4);
    assert_eq!(liquid_in(&mut voxels, [-20, 2, 0], [-17, 7, 3]), 4 * 6 * 4);
    // nothing stands above the lake
    assert_eq!(liquid_in(&mut voxels, [-24, 8, -2], [-2, 12, 6]), 0);
}

#[test]
fn water_shut_in_rises_to_the_lakes_level_and_no_higher() {
    let (edits, mut voxels, mut flow) = shore(0, 8, 12);
    // a passage under the land at the lake's bed, and a shaft up from
    // its far end to the open air
    set_box(&edits, &mut voxels, &mut flow, [0, 0, 0], [7, 1, 1], 0);
    set_box(&edits, &mut voxels, &mut flow, [6, 2, 0], [7, 11, 1], 0);
    assert!(settle(&mut voxels, &mut flow, 600) < 600);
    assert_eq!(liquid_in(&mut voxels, [6, 2, 0], [7, 7, 1]), 2 * 6 * 2);
    assert_eq!(liquid_in(&mut voxels, [6, 8, 0], [7, 11, 1]), 0);
}

#[test]
fn poured_water_falls_and_lies_a_voxel_deep() {
    // no lake here: land everywhere we look
    let (edits, mut voxels, mut flow) = shore(0, 0, 12);
    // a block of water let go in the air over the land
    set_box(&edits, &mut voxels, &mut flow, [40, 20, 40], [43, 23, 43], WATER);
    assert!(settle(&mut voxels, &mut flow, 2000) < 2000, "it never lay still");
    // all of it is there, on the ground, one deep
    assert_eq!(liquid_in(&mut voxels, [0, 12, 0], [90, 12, 90]), 64);
    assert_eq!(liquid_in(&mut voxels, [0, 13, 0], [90, 40, 90]), 0);
    assert_eq!(flow.made(), 0);
}

#[test]
fn authored_water_feeds_a_new_hole_only_when_the_pond_is_standing() {
    use voxel_engine::edit::{EditLayer, SessionVoxels, Shape};
    for standing in [false, true] {
        let ground = Arc::new(Shore { bed: 0, water: 0, land: 12 });
        let mut pond = EditLayer::default();
        pond.fill(Shape::Box { lo: [40, 8, 40], hi: [43, 11, 43] }, WATER);
        let layers = SessionVoxels::from_layers(ground, vec![(pond, false, standing)]);
        layers.begin();
        let edits = layers.edits();
        let mut voxels = WorldVoxels::new(edits.clone(), phases());
        let mut flow = Flow::new(edits.clone());
        set_box(&edits, &mut voxels, &mut flow, [44, 8, 40], [47, 11, 43], 0);
        assert!(settle(&mut voxels, &mut flow, 2000) < 2000);
        assert_eq!(liquid_in(&mut voxels, [40,8,40], [47,11,43]), if standing { 128 } else { 64 });
        assert_eq!(flow.made() != 0, standing);
    }
}

#[test]
fn poured_water_runs_into_a_pit_and_stays_what_it_was() {
    let (edits, mut voxels, mut flow) = shore(0, 0, 12);
    // a pit 6 x 6 and 4 deep, and 100 voxels of water let go over its rim
    set_box(&edits, &mut voxels, &mut flow, [40, 8, 40], [45, 11, 45], 0);
    set_box(&edits, &mut voxels, &mut flow, [44, 14, 42], [48, 17, 46], WATER);
    assert!(settle(&mut voxels, &mut flow, 4000) < 4000, "it never lay still");
    let (pit, around) = (
        liquid_in(&mut voxels, [40, 8, 40], [45, 11, 45]),
        liquid_in(&mut voxels, [20, 12, 20], [70, 30, 70]),
    );
    assert_eq!(pit + around, 100, "water was made or lost");
    // most of it went down the hole; what lies about lies a voxel deep
    assert!(pit >= 60, "{pit} of 100 in the pit");
    assert_eq!(liquid_in(&mut voxels, [20, 13, 20], [70, 30, 70]), 0);
}

#[test]
fn water_poured_on_a_lake_becomes_lake() {
    let (edits, mut voxels, mut flow) = shore(0, 8, 12);
    set_box(&edits, &mut voxels, &mut flow, [-30, 14, 10], [-27, 17, 13], WATER);
    assert!(settle(&mut voxels, &mut flow, 400) < 400);
    assert_eq!(liquid_in(&mut voxels, [-40, 8, 0], [-20, 30, 24]), 0, "water stands on the lake");
}

#[test]
fn a_crate_asleep_in_a_trench_floats_when_the_lake_comes_in() {
    let edits = Arc::new(Edited::new(Arc::new(Shore { bed: 0, water: 40, land: 44 })));
    let mut sim = Sim::new(60.0);
    sim.add_plugin(PhysicsPlugin {
        config: PhysicsConfig::default(),
        matters: matters(),
        voxels: WorldVoxels::new(edits.clone(), phases()),
    });
    sim.add_plugin(crate::fluid::FlowPlugin(Flow::new(edits.clone())));
    // a pit beside the lake, 2 voxels of land left between them
    edits.edit(|l| {
        for z in 0..24 {
            for y in 8..44 {
                for x in 2..26 {
                    l.set([x, y, z], 0);
                }
            }
        }
    });
    crate::fluid::world_changed(&mut sim.world, [2, 8, 0], [25, 43, 23]);
    let v = VOXEL_M as f64;
    let e = put(&mut sim, &wood_crate(), [14.0 * v, 15.0 * v, 12.0 * v]);
    run(&mut sim, 240);
    let low = pose(&sim, e).pos.y;
    assert!((low - 14.0 * v).abs() < 0.03, "the crate lies at {low}");
    // the wall between is taken away
    edits.edit(|l| {
        for z in 0..24 {
            for y in 8..44 {
                for x in 0..2 {
                    l.set([x, y, z], 0);
                }
            }
        }
    });
    crate::fluid::world_changed(&mut sim.world, [0, 8, 0], [1, 43, 23]);
    run(&mut sim, 1500);
    // the pit is full to the lake's level, and the crate rides on it
    let high = pose(&sim, e).pos.y;
    assert!(high > 30.0 * v && high < 42.0 * v, "the crate is at {} voxels", high / v);
    assert_eq!(sim.world.resource::<Flow>().awake(), 0);
}

// ---- what comes loose ----

const NEEDLE: u8 = 4;

/// Stone ground below 0, and on it a post of wood 4 x 4 and `tall` high
/// at the origin, with a cuff of needles round its top. Only the stone is
/// ground.
struct Post {
    tall: i64,
}

impl Post {
    fn at(&self, p: [i64; 3]) -> u8 {
        let [x, y, z] = p;
        if y < 0 {
            STONE
        } else if y < self.tall && (0..4).contains(&x) && (0..4).contains(&z) {
            WOOD
        } else if (self.tall - 6..self.tall).contains(&y) && (-3..7).contains(&x) && (-3..7).contains(&z) {
            NEEDLE
        } else {
            0
        }
    }
}

impl VoxelSource for Post {
    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        if o[1] + s <= 0 {
            RegionClass::Solid(STONE)
        } else if o[1] >= self.tall.max(0) || o[0] >= 7 || o[0] + s <= -3 || o[2] >= 7 || o[2] + s <= -3 {
            if o[1] >= 0 { RegionClass::Empty } else { RegionClass::Mixed }
        } else {
            RegionClass::Mixed
        }
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64i64 {
            let m = self.at([o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell, o[2] + (i >> 4) * cell]);
            if m != 0 {
                mask |= 1 << i;
                mats[i as usize] = m;
            }
        }
        mask
    }

    fn grounded(&self, o: [i64; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64i64 {
            if o[1] + ((i >> 2) & 3) < 0 {
                mask |= 1 << i;
            }
        }
        mask
    }
}

fn post_phases() -> [Phase; 256] {
    let mut p = phases();
    p[NEEDLE as usize] = Phase::Nothing;
    p
}

#[test]
fn a_post_cut_through_comes_loose_above_the_cut_and_stands_below_it() {
    let edits = Edited::new(Arc::new(Post { tall: 40 }));
    let phase = post_phases();
    // nothing is loose to begin with, though the post is not ground
    assert!(crate::fracture::loose(&edits, &phase, [-2, 8, -2], [6, 11, 6], &|_| true, 10_000, 10_000).is_empty());
    // a notch half through it: it still stands
    edits.edit(|l| {
        for y in 8..12 {
            for z in 0..4 {
                for x in 0..2 {
                    l.set([x, y, z], 0);
                }
            }
        }
    });
    assert!(crate::fracture::loose(&edits, &phase, [0, 8, 0], [1, 11, 3], &|_| true, 10_000, 10_000).is_empty());
    // ... and the rest of the way
    edits.edit(|l| {
        for y in 8..12 {
            for z in 0..4 {
                for x in 2..4 {
                    l.set([x, y, z], 0);
                }
            }
        }
    });
    let loose = crate::fracture::loose(&edits, &phase, [0, 8, 0], [3, 11, 3], &|_| true, 10_000, 10_000);
    assert_eq!(loose.len(), 1, "one thing comes loose: what is above the cut");
    // all the wood above the cut and none below it
    assert_eq!(loose[0].solid.len(), 4 * 4 * (40 - 12));
    assert!(loose[0].solid.iter().all(|(p, m)| p[1] >= 12 && *m == WOOD));
    // and the needles round its top go with it
    assert_eq!(loose[0].slight.len(), 10 * 10 * 6 - 4 * 4 * 6);
}

#[test]
fn what_is_built_stands_while_it_reaches_the_ground_and_a_great_thing_is_left_alone() {
    let edits = Edited::new(Arc::new(Post { tall: 0 }));
    let phase = post_phases();
    // a pillar built on the ground and a slab on top of it
    edits.edit(|l| {
        for y in 0..10 {
            l.set([20, y, 20], STONE);
        }
        for z in 16..25 {
            for x in 16..25 {
                l.set([x, 10, z], STONE);
            }
        }
    });
    assert!(crate::fracture::loose(&edits, &phase, [16, 0, 16], [24, 10, 24], &|_| true, 10_000, 10_000).is_empty());
    // the pillar knocked out from under it
    edits.edit(|l| {
        for y in 3..6 {
            l.set([20, y, 20], 0);
        }
    });
    let loose = crate::fracture::loose(&edits, &phase, [20, 3, 20], [20, 5, 20], &|_| true, 10_000, 10_000);
    assert_eq!(loose.len(), 1);
    assert_eq!(loose[0].solid.len(), 9 * 9 + 4, "the slab and the top of the pillar");
    // ... but a thing too large to break up is taken to stand
    assert!(crate::fracture::loose(&edits, &phase, [20, 3, 20], [20, 5, 20], &|_| true, 50, 10_000).is_empty());
}

/// A ball's rim, gone along directly, is every voxel of its box that
/// is just outside it - once each.
#[test]
fn the_rim_of_a_ball() {
    type Cell = [i64; 3];
    for (c, r) in [([3.3, -7.0, 10.6], 9.4), ([0.0, 0.0, 0.0], 0.4), ([100.5, 3.2, -40.1], 41.0)] {
        let got: Vec<Cell> = crate::fracture::rim_of_ball(c, r, 2.0).collect();
        let set: std::collections::HashSet<Cell> = got.iter().copied().collect();
        assert_eq!(set.len(), got.len(), "none twice");
        let (lo, hi) = (c.map(|v: f64| (v - r).floor() as i64 - 4), c.map(|v: f64| (v + r).ceil() as i64 + 4));
        let mut n = 0;
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    let d2: f64 = (0..3).map(|a| ([x, y, z][a] as f64 + 0.5 - c[a]).powi(2)).sum();
                    if d2 > r * r && d2 <= (r + 2.0) * (r + 2.0) {
                        n += 1;
                        assert!(set.contains(&[x, y, z]), "{:?} is of the rim", [x, y, z]);
                    }
                }
            }
        }
        assert_eq!(n, got.len());
    }
}

// ---- joints ----

use crate::joints::{Joint, JointKind};

/// Join `a` to `b` (none: the world) as they stand, holding them at the
/// places `on_a` and `on_b` (metres).
fn join(sim: &mut Sim, kind: JointKind, a: Entity, on_a: [f64; 3], b: Option<Entity>, on_b: [f64; 3], axis: Vec3) -> Entity {
    let pa = pose(sim, a);
    let pb = b.map(|b| pose(sim, b));
    let j = Joint::new(kind, (a, &pa), DVec3::from(on_a), b.zip(pb.as_ref()), DVec3::from(on_b), axis);
    sim.world.spawn((j,))
}

#[test]
fn a_ball_on_a_rod_swings_as_a_pendulum() {
    let mut sim = sim(0, 0);
    // two metres of rod from a point six metres up, let go twenty
    // degrees off the plumb
    let (anchor, len, off) = (DVec3::new(0.0, 6.0, 0.0), 2.0f64, 20f64.to_radians());
    let at = anchor + DVec3::new(off.sin(), -off.cos(), 0.0) * len;
    let ball = put(&mut sim, &stone_ball(), at.into());
    join(&mut sim, JointKind::Rod(len as f32), ball, at.into(), None, anchor.into(), Vec3::Y);
    // the times it passes under the point it hangs from
    let (mut crossings, mut was) = (Vec::new(), pose(&sim, ball).pos.x);
    for step in 0..240 {
        sim.step();
        let p = pose(&sim, ball).pos;
        assert!(((p - anchor).length() - len).abs() < 0.01, "the rod is {:.3} m long at step {step}", (p - anchor).length());
        if (p.x > 0.0) != (was > 0.0) {
            crossings.push(step as f64 / 60.0);
        }
        was = p.x;
    }
    // half a swing: pi sqrt(l / g), and a little more for the width of it
    let half = std::f64::consts::PI * (len / 9.81).sqrt() * (1.0 + off * off / 16.0);
    assert!(crossings.len() >= 2, "it swung through {} times in four seconds", crossings.len());
    let took = crossings[1] - crossings[0];
    assert!((took - half).abs() < 0.05, "half a swing took {took:.3} s, not {half:.3}");
}

#[test]
fn a_chain_holds_together() {
    let mut sim = sim(0, 0);
    let shape = wood_crate();
    let top = DVec3::new(0.0, 10.0, 0.0);
    // five crates a metre apart under a point, each held to the one over
    // it half way between them
    let links: Vec<Entity> = (0..5).map(|i| put(&mut sim, &shape, [0.0, 9.5 - i as f64, 0.0])).collect();
    let mut holds = Vec::new();
    for (i, &e) in links.iter().enumerate() {
        let at = [0.0, 10.0 - i as f64, 0.0];
        let j = join(&mut sim, JointKind::Ball, e, at, (i > 0).then(|| links[i - 1]), at, Vec3::Y);
        holds.push(j);
    }
    // the lowest struck sideways
    sim.world.get_mut::<Velocity>(links[4]).unwrap().lin = Vec3::new(4.0, 0.0, 1.0);
    let mut fastest = 0f32;
    for step in 0..300 {
        sim.step();
        // every joint's two anchors are one place
        for (i, &j) in holds.iter().enumerate() {
            let joint = *sim.world.get::<Joint>(j).expect("no link gives way");
            let a = pose(&sim, joint.a);
            let on_a = a.pos + (a.rot * joint.at_a).as_dvec3();
            let on_b = match joint.b {
                Some(b) => {
                    let b = pose(&sim, b);
                    b.pos + (b.rot * joint.at_b.as_vec3()).as_dvec3()
                }
                None => joint.at_b,
            };
            assert!((on_a - on_b).length() < 0.02, "link {i} is {:.3} m apart at step {step}", (on_a - on_b).length());
        }
        fastest = fastest.max(sim.world.get::<Velocity>(links[4]).unwrap().lin.length());
    }
    assert!(fastest < 6.0, "the chain did not take off ({fastest:.1} m/s)");
    assert!((pose(&sim, links[0]).pos - (top - DVec3::Y * 0.5)).length() < 0.6, "it still hangs from where it hung");
}

#[test]
fn two_crates_fixed_are_one_thing() {
    let mut sim = sim(0, 0);
    let shape = wood_crate();
    // one held fast in the air, the other fixed to its side
    let a = put(&mut sim, &shape, [0.0, 5.0, 0.0]);
    let b = put(&mut sim, &shape, [0.75, 5.0, 0.0]);
    join(&mut sim, JointKind::Fixed, a, [0.0, 5.0, 0.0], None, [0.0, 5.0, 0.0], Vec3::Y);
    join(&mut sim, JointKind::Fixed, b, [0.375, 5.0, 0.0], Some(a), [0.375, 5.0, 0.0], Vec3::Y);
    run(&mut sim, 180);
    for (e, at) in [(a, [0.0, 5.0, 0.0]), (b, [0.75, 5.0, 0.0])] {
        let p = pose(&sim, e);
        assert!((p.pos - DVec3::from(at)).length() < 0.02, "it has moved to {:?}", p.pos);
        assert!(p.rot.angle_between(Quat::IDENTITY).to_degrees() < 1.5, "it has turned {:.2} degrees", p.rot.angle_between(Quat::IDENTITY).to_degrees());
    }
}

#[test]
fn a_rod_too_weak_for_its_load_gives_way() {
    for (holds_n, holds) in [(2000.0, false), (20000.0, true)] {
        let mut sim = sim(0, 0);
        // a stone ball of some 570 kg: 5.6 kN of it
        let ball = put(&mut sim, &stone_ball(), [0.0, 6.0, 0.0]);
        let pa = pose(&sim, ball);
        let rod = Joint::new(JointKind::Rod(1.0), (ball, &pa), pa.pos, None, DVec3::new(0.0, 7.0, 0.0), Vec3::Y).breaking_at(holds_n);
        let rod = sim.world.spawn((rod,));
        run(&mut sim, 60);
        assert_eq!(sim.world.is_alive(rod), holds, "a rod good for {holds_n} N");
        let y = pose(&sim, ball).pos.y;
        assert_eq!(y > 5.9, holds, "the ball is {y:.2} m up");
    }
}

#[test]
fn a_plank_on_a_hinge_swings_in_its_plane() {
    let mut sim = sim(0, 0);
    let plank = Arc::new(VoxelShape::cuboid([24, 4, 8], WOOD, 600.0));
    // level, hinged at one end about the axis across it; struck sideways
    // too, which a hinge does not give to
    let e = put(&mut sim, &plank, [0.75, 5.0, 0.0]);
    join(&mut sim, JointKind::Hinge, e, [0.0, 5.0, 0.0], None, [0.0, 5.0, 0.0], Vec3::Z);
    sim.world.get_mut::<Velocity>(e).unwrap().lin = Vec3::new(0.0, 0.0, 2.0);
    let mut lowest = f64::MAX;
    for step in 0..150 {
        sim.step();
        let p = pose(&sim, e);
        assert!(p.pos.z.abs() < 0.02, "it is {:.3} m out of its plane at step {step}", p.pos.z);
        assert!((p.rot * Vec3::Z).angle_between(Vec3::Z).to_degrees() < 2.0, "its axis has tipped at step {step}");
        let arm = (p.pos - DVec3::new(0.0, 5.0, 0.0)).length();
        assert!((arm - 0.75).abs() < 0.02, "it has come off its hinge at step {step}: {arm:.3} m from it");
        lowest = lowest.min(p.pos.y);
    }
    assert!(lowest < 4.4, "it swung down ({lowest:.2} m)");
}

#[test]
fn a_thing_of_coarse_cells_lies_on_the_ground_and_bears_a_crate() {
    let mut sim = sim(0, 0);
    // a trunk four metres long and half a metre through, of cells four
    // voxels wide: let fall from a little above the ground
    let cell = 4.0 * VOXEL_M;
    let trunk = Arc::new(VoxelShape::of_cells([16, 2, 2], cell, |_, _, _| WOOD, |_| 600.0).unwrap());
    assert!((trunk.mass - 600.0 * 4.0 * 0.5 * 0.5).abs() < 1.0);
    let e = put(&mut sim, &trunk, [0.0, 0.45, 0.0]);
    run(&mut sim, 180);
    let p = pose(&sim, e);
    assert!((p.pos.y - 0.25).abs() < 0.03, "its middle lies {:.3} m up", p.pos.y);
    assert!(p.rot.angle_between(Quat::IDENTITY).to_degrees() < 3.0, "it lies as it fell");
    // ... and a crate of voxels let fall on it lies on it
    let c = put(&mut sim, &wood_crate(), [0.3, 1.1, 0.0]);
    run(&mut sim, 240);
    let top = pose(&sim, e).pos.y + 0.25 + 0.375;
    assert!((pose(&sim, c).pos.y - top).abs() < 0.04, "the crate's middle is {:.3} m up, the trunk's top {:.3}", pose(&sim, c).pos.y, top - 0.375);
    // ... and the trunk, let fall on a crate, lies on that
    let mut sim = self::sim(0, 0);
    let c = put(&mut sim, &wood_crate(), [0.0, 0.375, 0.0]);
    run(&mut sim, 60);
    let e = put(&mut sim, &trunk, [0.0, 1.2, 0.0]);
    run(&mut sim, 30);
    assert!(pose(&sim, e).pos.y > pose(&sim, c).pos.y + 0.375, "the trunk has not gone through the crate");
}

// ---- soft things ----

use crate::soft::{SoftBody, SoftKind};

fn soft_world() -> WorldVoxels {
    WorldVoxels::new(Arc::new(Layers { ground: 0, water: 0 }), phases())
}

fn run_soft(body: &mut SoftBody, voxels: &mut WorldVoxels, steps: u32) {
    for _ in 0..steps {
        body.step(voxels, Vec3::new(0.0, -9.81, 0.0), 1.0 / 60.0, 8);
    }
}

#[test]
fn a_cloth_held_by_its_top_hangs_from_it() {
    let mut voxels = soft_world();
    let tile = Arc::new(VoxelShape::cuboid([4, 1, 4], WOOD, 300.0));
    // two metres wide and three long, held level by one edge five metres
    // up, and let go
    let mut cloth = SoftBody::cloth(
        SoftKind::default(),
        0,
        tile,
        DVec3::new(0.0, 5.0, 0.0),
        Vec3::Z,
        Vec3::X,
        (8, 12),
        |_, j| j == 0,
    );
    assert_eq!(cloth.pieces(), 96);
    run_soft(&mut cloth, &mut voxels, 360);
    assert!(cloth.points.iter().all(|p| p.pos.is_finite()));
    assert!(cloth.strain() < 0.12, "its links are {:.0}% off their length", cloth.strain() * 100.0);
    let lowest = cloth.points.iter().map(|p| p.pos.y).fold(f64::MAX, f64::min);
    assert!((lowest - 2.0).abs() < 0.4, "it hangs down to {lowest:.2} m (three metres under five)");
    // the edge it is held by is where it was
    assert!(cloth.points.iter().take(9).all(|p| (p.pos.y - 5.0).abs() < 1e-9 && p.pos.x.abs() < 1e-9));
    // and it has all but stopped swinging
    let fastest = cloth.points.iter().map(|p| p.vel.length()).fold(0.0f32, f32::max);
    assert!(fastest < 1.5, "after six seconds it still moves at {fastest:.2} m/s");
}

#[test]
fn a_cloth_let_fall_lies_on_the_ground() {
    let mut voxels = soft_world();
    let tile = Arc::new(VoxelShape::cuboid([4, 1, 4], WOOD, 300.0));
    let mut cloth =
        SoftBody::cloth(SoftKind::default(), 0, tile, DVec3::new(0.0, 1.0, 0.0), Vec3::X, Vec3::Z, (8, 8), |_, _| false);
    run_soft(&mut cloth, &mut voxels, 300);
    let r = 0.5 * VOXEL_M as f64;
    for p in &cloth.points {
        assert!(p.pos.y > r - 0.01 && p.pos.y < r + 0.03, "a point of it is {:.3} m up", p.pos.y);
    }
    assert!(cloth.strain() < 0.05);
    assert!(cloth.asleep, "it has come to rest");
}

#[test]
fn a_lump_let_fall_keeps_its_shape_on_the_ground() {
    let mut voxels = soft_world();
    let block = Arc::new(VoxelShape::cuboid([4, 4, 4], WOOD, 300.0));
    // three blocks each way - three quarters of a metre - from a metre up
    let kind = SoftKind { stretch: 2e-5, shear: 4e-5, ..SoftKind::default() };
    let mut lump = SoftBody::lump(kind, 0, block, DVec3::new(0.0, 1.0, 0.0), [3, 3, 3]);
    assert_eq!(lump.pieces(), 27);
    let mut squashed = f64::MAX;
    for _ in 0..240 {
        run_soft(&mut lump, &mut voxels, 1);
        let (lo, hi) = lump.points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.pos.y), hi.max(p.pos.y)));
        assert!(lo > 0.0, "it has gone into the ground: {lo:.3} m");
        squashed = squashed.min(hi - lo);
    }
    let (lo, hi) = lump.points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.pos.y), hi.max(p.pos.y)));
    assert!(lo < 0.06, "it lies on the ground ({lo:.3} m)");
    assert!((hi - lo) > 0.6 && (hi - lo) < 0.8, "it is {:.2} m high at rest, of 0.75", hi - lo);
    assert!(squashed < 0.74, "it gave when it landed ({squashed:.2} m at its flattest)");
}


// ---- gases ---------------------------------------------------------------

use crate::gas::{self, GasKind, GasKinds, GasPlugin, GasVolume, GAS_DIMS};

/// Stone below voxel height 0, and a roof of it from `roof` up.
struct Room {
    roof: i64,
}

impl Room {
    fn at(&self, y: i64) -> u8 {
        if y < 0 || y >= self.roof { STONE } else { 0 }
    }
}

impl VoxelSource for Room {
    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        if o[1] + s <= 0 || o[1] >= self.roof {
            RegionClass::Solid(STONE)
        } else if o[1] >= 0 && o[1] + s <= self.roof {
            RegionClass::Empty
        } else {
            RegionClass::Mixed
        }
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64usize {
            let m = self.at(o[1] + ((i >> 2) & 3) as i64 * cell);
            if m != 0 {
                mask |= 1 << i;
                mats[i] = m;
            }
        }
        mask
    }
}

/// A simulation with one kind of gas in it, under a roof at `roof`
/// voxels (far overhead: none).
fn gas_sim(kind: GasKind, roof: i64) -> Sim {
    let mut sim = Sim::new(60.0);
    sim.add_plugin(PhysicsPlugin {
        config: PhysicsConfig::default(),
        matters: matters(),
        voxels: WorldVoxels::new(Arc::new(Room { roof }), phases()),
    });
    sim.add_plugin(GasPlugin { kinds: vec![("gas".into(), kind)], steps_hz: 30.0 });
    sim
}

/// (all there is of it, the height of its middle in metres, how far it
/// lies about its middle sideways in metres, and the least height any of
/// it is at)
fn gas_state(sim: &Sim) -> (f32, f64, f64, f64) {
    let volumes = sim.world.read::<GasVolume>();
    let (mut all, mut up, mut wide, mut low) = (0f32, 0f64, 0f64, f64::MAX);
    for (_, v) in volumes.iter() {
        let cm = v.cell_m() as f64;
        let mid = v.middle();
        let mut spread = 0f64;
        for z in 0..GAS_DIMS[2] {
            for y in 0..GAS_DIMS[1] {
                for x in 0..GAS_DIMS[0] {
                    let r = v.rho[x + GAS_DIMS[0] * (y + GAS_DIMS[1] * z)] as f64;
                    if r > 0.0 {
                        let p = [x, y, z].map(|c| c as f64 + 0.5);
                        let d = [0usize, 2].map(|a| v.origin[a] as f64 / v.cell as f64 + p[a] - mid[a] / v.cell as f64);
                        spread += r * (d[0] * d[0] + d[1] * d[1]);
                        low = low.min((v.origin[1] as f64 / v.cell as f64 + y as f64) * cm);
                    }
                }
            }
        }
        // (cubic metres, so that puffs of different cells add up)
        all += v.mass * (cm * cm * cm) as f32;
        up += mid[1] * VOXEL_M as f64;
        wide += (spread / v.mass.max(1e-9) as f64).sqrt() * cm;
    }
    (all, up, wide, low)
}

fn still() -> GasKind {
    GasKind { rise: 0.0, settle: 0.0, spread: 0.3, press: 0.0, swirl: 0.0, fade: 0.0, gone: 0.0, cool: 0.0, drift: 0.0, ..GasKind::default() }
}

#[test]
fn hot_gas_rises_and_none_is_lost() {
    let mut sim = gas_sim(GasKind { rise: 3.0, ..still() }, 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 2.0, 0.0), 8.0, 1.0, 1.0);
    let (m0, y0, ..) = gas_state(&sim);
    assert!((m0 - 8.0).abs() < 0.01, "all of it is there: {m0}");
    run(&mut sim, 120);
    let (m1, y1, ..) = gas_state(&sim);
    assert!(y1 > y0 + 3.0, "two seconds at 3 m/s: from {y0:.2} m to {y1:.2}");
    assert!((m1 - m0).abs() < 0.02 * m0, "none lost on the way: {m0} then {m1}");
}

#[test]
fn gas_spreads_and_stays_out_of_the_ground() {
    let mut sim = gas_sim(GasKind { press: 2.0, ..still() }, 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 0.3, 0.0), 6.0, 0.6, 0.0);
    let (m0, _, w0, _) = gas_state(&sim);
    run(&mut sim, 240);
    let (m1, _, w1, low) = gas_state(&sim);
    assert!(w1 > 1.5 * w0, "it has spread: {w0:.2} m about its middle, then {w1:.2}");
    assert!(low >= -1e-6, "none of it is under the ground: {low}");
    assert!((m1 - m0).abs() < 0.02 * m0, "and none is lost: {m0} then {m1}");
}

#[test]
fn cold_heavy_gas_sinks_to_the_floor_and_lies_there() {
    let mut sim = gas_sim(GasKind { settle: 2.0, ..still() }, 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 4.0, 0.0), 6.0, 0.8, 0.0);
    let (m0, y0, ..) = gas_state(&sim);
    run(&mut sim, 360);
    let (m1, y1, _, low) = gas_state(&sim);
    assert!(y1 < 1.2 && y1 < y0 - 2.5, "it lies on the floor: from {y0:.2} m to {y1:.2}");
    assert!(low >= -1e-6, "and not under it: {low}");
    assert!((m1 - m0).abs() < 0.02 * m0, "all of it: {m0} then {m1}");
}

#[test]
fn smoke_gathers_under_a_roof_and_runs_out_along_it() {
    // a roof three metres up
    let roof = 48;
    let mut sim = gas_sim(GasKind { rise: 3.0, press: 2.0, ..still() }, roof);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 0.8, 0.0), 10.0, 0.6, 1.0);
    let (m0, _, w0, _) = gas_state(&sim);
    run(&mut sim, 360);
    let (m1, y1, w1, _) = gas_state(&sim);
    assert!(y1 > 1.8 && y1 < 3.0, "it is up under the roof, not through it: {y1:.2} m");
    assert!(w1 > 2.0 * w0, "and has run out along it: {w0:.2} m, then {w1:.2}");
    assert!((m1 - m0).abs() < 0.02 * m0, "all of it: {m0} then {m1}");
    let volumes = sim.world.read::<GasVolume>();
    for (_, v) in volumes.iter() {
        assert_eq!(v.density_at([0.0, roof as f64 + v.cell as f64 * 0.5, 0.0]), 0.0, "none in the roof");
    }
}

#[test]
fn a_puff_thins_and_is_gone() {
    let mut sim = gas_sim(GasKind { fade: 1.5, ..still() }, 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 2.0, 0.0), 2.0, 0.5, 0.0);
    assert_eq!(sim.world.read::<GasVolume>().len(), 1);
    run(&mut sim, 60);
    let (m1, ..) = gas_state(&sim);
    assert!(m1 > 0.2 && m1 < 0.9, "a second on, e^-1.5 of two cubic metres is left: {m1}");
    run(&mut sim, 600);
    assert_eq!(sim.world.read::<GasVolume>().len(), 0, "and then none, and no grid for it");
}

#[test]
fn a_grid_follows_its_gas() {
    let mut sim = gas_sim(GasKind { rise: 4.0, ..still() }, 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 2.0, 0.0), 4.0, 0.5, 1.0);
    let o0 = sim.world.read::<GasVolume>().iter().next().unwrap().1.origin;
    let (m0, ..) = gas_state(&sim);
    // (ten seconds: forty metres up, in a grid ten metres high)
    run(&mut sim, 600);
    let (m1, y1, ..) = gas_state(&sim);
    let o1 = sim.world.read::<GasVolume>().iter().next().unwrap().1.origin;
    assert!(o1[1] > o0[1], "the grid has gone up with it: {o0:?} then {o1:?}");
    assert!(y1 > 30.0, "it is {y1:.1} m up");
    assert!(m1 > 0.9 * m0, "and most of it came along: {m0} then {m1}");
}

#[test]
fn gases_are_data_and_are_shown() {
    let defs = PhysicsDefs::parse(TEST_PHYSICS).expect("the scene's physics file");
    assert!(defs.gases.contains_key("smoke") && defs.gases.contains_key("dust"));
    let mut sim = defs.into_sim(&voxel_engine::material::MaterialRegistry::default(), Arc::new(Room { roof: 1 << 20 }));
    let smoke = sim.world.resource::<GasKinds>().named("smoke").expect("smoke");
    // a great blast's worth: cells of four metres
    gas::emit(&mut sim.world, smoke, DVec3::new(10.0, 3.0, -4.0), 20000.0, 30.0, 1.0);
    // ... and a lesser one's, somewhere else: a grid of its own
    gas::emit(&mut sim.world, smoke, DVec3::new(300.0, 1.0, 0.0), 2000.0, 8.0, 0.5);
    // (seen from where the first is)
    let v = VOXEL_M as f64;
    sim.world.insert_resource(gas::GasEye(Some([10.0 / v, 3.0 / v, -4.0 / v])));
    run(&mut sim, 30);
    // (the puffs: one of cells of four metres, one of a metre)
    let mut cells: Vec<i64> = sim.world.read::<GasVolume>().iter().map(|(_, v)| v.cell).collect();
    cells.sort();
    assert_eq!(cells, [16, 64]);
    // What is shown is not the puffs but grids about the eye: the
    // blast's smoke in cells of a metre and upward, and the other's,
    // three hundred metres off, only in the grid of the widest.
    let snap = &sim.world.resource::<crate::runner::SnapshotOut>().0;
    let sizes: Vec<i64> = snap.gases.iter().map(|g| g.cell).collect();
    assert_eq!(sizes, [16, 48, 144, 432], "a grid of each size");
    for g in &snap.gases {
        assert_eq!(g.cells.len(), 4 * GAS_DIMS[0] * GAS_DIMS[1] * GAS_DIMS[2]);
        assert!((0..3).all(|a| g.lo[a] < g.hi[a]));
        // (the blast is within every one of them)
        let c = [10.0 / v, 3.0 / v, -4.0 / v];
        assert!((0..3).all(|a| c[a] >= g.origin[a] as f64 && c[a] < (g.origin[a] + GAS_DIMS[a] as i64 * g.cell) as f64));
    }
    // (in the finest: something there, and its sunny side brighter than
    // its far side)
    let lit: Vec<u8> = snap.gases[0].cells.chunks(4).filter(|c| c[0] > 0).map(|c| c[1]).collect();
    assert!(!lit.is_empty());
    assert!(lit.iter().max() > lit.iter().min(), "it shades itself");
    // (the far one holds the other blast's smoke, 290 m from the first)
    let far = &snap.gases[3];
    let at_x = ((300.0 / v - far.origin[0] as f64) / far.cell as f64) as usize;
    let any = (0..GAS_DIMS[1]).any(|y| (0..GAS_DIMS[2]).any(|z| far.cells[4 * (at_x + GAS_DIMS[0] * (y + GAS_DIMS[1] * z))] > 0));
    assert!(any, "the far puff is in the grid of the widest cells");
}

/// The most any cell at a puff's edge holds - one with some in it beside
/// one with none - and how many puffs there are.
fn gas_edge(sim: &Sim) -> (f32, usize) {
    let volumes = sim.world.read::<GasVolume>();
    let mut most = 0f32;
    let step = [1, GAS_DIMS[0], GAS_DIMS[0] * GAS_DIMS[1]];
    for (_, v) in volumes.iter() {
        for z in 1..GAS_DIMS[2] - 1 {
            for y in 1..GAS_DIMS[1] - 1 {
                for x in 1..GAS_DIMS[0] - 1 {
                    let i = x + GAS_DIMS[0] * (y + GAS_DIMS[1] * z);
                    if v.rho[i] > 0.0 && step.iter().any(|s| v.rho[i - s] <= 0.0 || v.rho[i + s] <= 0.0) {
                        most = most.max(v.rho[i]);
                    }
                }
            }
        }
    }
    (most, volumes.len())
}

/// Cold smoke as the scene has it, in still air.
fn cold_smoke() -> GasKind {
    GasKind { rise: 0.0, settle: 0.0, spread: 0.35, press: 1.6, swirl: 0.0, drift: 0.0, fade: 0.07, cool: 0.35, gone: 0.002, ..GasKind::default() }
}

#[test]
fn a_cold_puffs_edge_thins_away_and_the_puff_is_gone() {
    let mut sim = gas_sim(cold_smoke(), 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 12.0, 0.0), 300.0, 3.0, 0.0);
    // Once it has done billowing, its outermost cells hold next to
    // nothing: it goes on spreading however thin it is. (They held 0.04
    // to 0.07, beside cells that held none - a cliff five times what is
    // seen - and only faded.)
    run(&mut sim, 60 * 8);
    let (edge, n) = gas_edge(&sim);
    assert_eq!(n, 1);
    assert!(edge < 0.012, "the most a cell at its edge holds, 8 s on: {edge}");
    run(&mut sim, 60 * 8);
    let (edge, _) = gas_edge(&sim);
    assert!(edge < 0.012, "... and 16 s on: {edge}");
    // ... and it does not hang about: what a share lost a second leaves
    // for a minute, the little lost besides ends
    run(&mut sim, 60 * 44);
    assert_eq!(sim.world.read::<GasVolume>().len(), 0, "gone within a minute");
}

#[test]
fn a_change_to_the_world_does_not_hold_the_gas() {
    // A puff of a thousand cells and more, going up - and the world
    // about it said to have changed, every step (as where blasts come one
    // on another): it rises as it would have. (What was known of a
    // changed cell was forgotten, and a cell of which nothing is known
    // neither gives nor takes; with 800 asked about a step, most of this
    // puff would never move at all.)
    let rise = |disturbed: bool| -> (f32, f64) {
        let mut sim = gas_sim(GasKind { rise: 3.0, ..still() }, 1 << 20);
        gas::emit(&mut sim.world, 0, DVec3::new(0.0, 10.0, 0.0), 2000.0, 7.0, 1.0);
        for _ in 0..120 {
            if disturbed {
                gas::world_changed(&sim.world, [-400, -400, -400], [400, 1200, 400]);
            }
            sim.step();
        }
        let (m, y, ..) = gas_state(&sim);
        (m, y)
    };
    let ((m0, y0), (m1, y1)) = (rise(false), rise(true));
    assert!(y0 > 14.0, "left alone it has risen: {y0:.2} m");
    assert!((y1 - y0).abs() < 0.01 && (m1 - m0).abs() < 1e-3 * m0, "and no less with the world changing about it: {y1:.2} m for {y0:.2}");
}

/// What is shown of a simulation's gases after its last step.
fn shots(sim: &Sim) -> Vec<gas::GasShot> {
    sim.world.resource::<crate::runner::SnapshotOut>().0.gases.clone()
}

#[test]
fn kinds_in_one_place_are_shown_as_one_gas_whichever_there_is_more_of() {
    let defs = PhysicsDefs::parse(TEST_PHYSICS).expect("the scene's physics file");
    let (smoke_colour, dust_colour) = (defs.gases["smoke"].colour, defs.gases["dust"].colour);
    let mut sim = defs.into_sim(&voxel_engine::material::MaterialRegistry::default(), Arc::new(Room { roof: 1 << 20 }));
    let smoke = sim.world.resource::<GasKinds>().named("smoke").expect("smoke");
    let dust = sim.world.resource::<GasKinds>().named("dust").expect("dust");
    let v = VOXEL_M as f64;
    sim.world.insert_resource(gas::GasEye(Some([0.0, 4.0 / v, 0.0])));
    // more dust than smoke, in the same place
    gas::emit(&mut sim.world, smoke, DVec3::new(0.0, 6.0, 0.0), 100.0, 3.0, 0.0);
    gas::emit(&mut sim.world, dust, DVec3::new(0.0, 6.0, 0.0), 300.0, 3.0, 0.0);
    run(&mut sim, 2);
    let first = shots(&sim);
    // a grid to each size of cell, the finest first - not one to a kind
    assert_eq!(first.iter().map(|g| (g.id, g.cell)).collect::<Vec<_>>(), [(0, 16), (1, 48), (2, 144), (3, 432)]);
    // (where both are, the colour is between the two)
    let mid = |g: &gas::GasShot| -> [u8; 4] {
        let c = [0, 1, 2].map(|a| (([0.0, 6.0 / v, 0.0][a] - g.origin[a] as f64) / g.cell as f64) as usize);
        let i = 4 * (c[0] + GAS_DIMS[0] * (c[1] + GAS_DIMS[1] * c[2]));
        [g.tints[i], g.tints[i + 1], g.tints[i + 2], g.cells[i]]
    };
    let between = |t: [u8; 4]| (0..3).all(|k| {
        let (a, b) = ((smoke_colour[k] * 255.0) as i32, (dust_colour[k] * 255.0) as i32);
        (t[k] as i32) > a.min(b) && (t[k] as i32) < a.max(b)
    });
    let t0 = mid(&first[0]);
    assert!(t0[3] > 0 && between(t0), "a cell with both in it: {t0:?}");
    // Now far more smoke than dust: the same grids in the same order,
    // and the cell a darker shade of the same - nothing changes places.
    gas::emit(&mut sim.world, smoke, DVec3::new(0.0, 6.0, 0.0), 2000.0, 3.0, 0.0);
    run(&mut sim, 2);
    let second = shots(&sim);
    assert_eq!(second.iter().map(|g| (g.id, g.cell)).collect::<Vec<_>>(), [(0, 16), (1, 48), (2, 144), (3, 432)]);
    let t1 = mid(&second[0]);
    assert!(between(t1) && t1[0] < t0[0], "darker for the smoke: {t1:?} after {t0:?}");
}

#[test]
fn what_is_shown_has_the_state_before_with_it_and_every_size_shows_the_same() {
    let mut sim = gas_sim(GasKind { rise: 2.0, press: 1.0, ..still() }, 1 << 20);
    let v = VOXEL_M as f64;
    sim.world.insert_resource(gas::GasEye(Some([0.0, 4.0 / v, 0.0])));
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 6.0, 0.0), 1500.0, 5.0, 1.0);
    // (twenty-one steps: the gases were stepped in the last of them)
    run(&mut sim, 21);
    let a = shots(&sim);
    // (the gases are stepped every other step of the simulation)
    run(&mut sim, 2);
    let b = shots(&sim);
    assert_eq!(a.len(), 4);
    assert_eq!(b[0].since, a[0].since + 2, "a state of the gas every two steps");
    assert!((b[0].over - 2.0 / 60.0).abs() < 1e-6);
    assert_eq!(a[0].origin, b[0].origin);
    // what each cell held a step of the gases ago is what was shown then
    let n = GAS_DIMS[0] * GAS_DIMS[1] * GAS_DIMS[2];
    let moved = (0..n).filter(|&i| b[0].cells[4 * i] != b[0].cells[4 * i + 2]).count();
    assert!(moved > 20, "and the gas has moved on since: {moved} cells");
    for i in 0..n {
        assert_eq!(b[0].cells[4 * i + 2], a[0].cells[4 * i], "cell {i}: as it was");
    }
    // The eye a little way off, the gas as it was: the same two states,
    // told from another corner - not the newer one twice.
    sim.world.insert_resource(gas::GasEye(Some([8.0 / v, 4.0 / v, 0.0])));
    run(&mut sim, 1);
    let c = shots(&sim);
    assert_eq!(c[0].since, b[0].since);
    let by = ((c[0].origin[0] - b[0].origin[0]) / 16) as usize;
    assert_eq!(by, 8);
    for z in 0..GAS_DIMS[2] {
        for y in 0..GAS_DIMS[1] {
            for x in 0..GAS_DIMS[0] - by {
                let (i, j) = (x + GAS_DIMS[0] * (y + GAS_DIMS[1] * z), x + by + GAS_DIMS[0] * (y + GAS_DIMS[1] * z));
                assert_eq!(c[0].cells[4 * i..4 * i + 4], b[0].cells[4 * j..4 * j + 4]);
            }
        }
    }
    // Every size of cell shows as much: what the cells of a metre hide
    // between them is what those of three do, and of nine. (Each had a
    // least of its own, and thin smoke shown in the wide cells was not
    // in the narrow ones.)
    let all = |g: &gas::GasShot| -> f64 {
        let m = (g.cell as f64 * v).powi(3);
        g.cells.chunks(4).map(|c| (c[0] as f64 / 255.0).powi(2) * gas::SHOWN_FULL as f64 * m).sum()
    };
    let (fine, mid, coarse) = (all(&b[0]), all(&b[1]), all(&b[2]));
    assert!(fine > 100.0);
    assert!((mid - fine).abs() < 0.1 * fine && (coarse - fine).abs() < 0.15 * fine, "{fine:.0}, {mid:.0}, {coarse:.0}");
}

#[test]
fn one_puff_too_many_is_let_go_not_dropped() {
    let mut sim = gas_sim(still(), 1 << 20);
    // as many puffs as there may be, each out of the others' reach - the
    // first the thinnest
    for k in 0..gas::MAX_GAS {
        let at = DVec3::new(100.0 * (k % 16) as f64, 6.0, 100.0 * (k / 16) as f64);
        gas::emit(&mut sim.world, 0, at, if k == 0 { 20.0 } else { 40.0 }, 1.5, 0.0);
    }
    run(&mut sim, 2);
    assert_eq!(sim.world.read::<GasVolume>().len(), gas::MAX_GAS);
    // one more: the thinnest is still there, and all of it - on its way
    // out
    gas::emit(&mut sim.world, 0, DVec3::new(-200.0, 6.0, 0.0), 40.0, 1.5, 0.0);
    {
        let volumes = sim.world.read::<GasVolume>();
        assert_eq!(volumes.len(), gas::MAX_GAS + 1);
        let going: Vec<f32> = volumes.iter().filter(|(_, v)| v.going).map(|(_, v)| v.mass).collect();
        assert_eq!(going.len(), 1);
        assert!((going[0] - 20.0).abs() < 0.5, "it holds what it held: {}", going[0]);
    }
    // half a second on there is some of it yet; in two seconds none
    run(&mut sim, 30);
    let left: f32 = sim.world.read::<GasVolume>().iter().filter(|(_, v)| v.going).map(|(_, v)| v.mass).sum();
    assert!(left > 1.0 && left < 6.0, "half a second on: {left}");
    run(&mut sim, 120);
    assert_eq!(sim.world.read::<GasVolume>().len(), gas::MAX_GAS);
    assert!(sim.world.read::<GasVolume>().iter().all(|(_, v)| !v.going));
}

#[test]
fn a_grid_goes_after_its_gas_before_the_gas_is_at_its_side() {
    // (A ball two cells through is not so hot at its rim as at its
    // middle - `GasVolume::add` - and its middle goes up the faster: a
    // gas that never cooled would be drawn out into a column taller than
    // its grid, which can go after its head only by letting go of its
    // tail. This one cools as smoke does, a little.)
    let mut sim = gas_sim(GasKind { rise: 4.0, cool: 0.1, ..still() }, 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 2.0, 0.0), 60.0, 2.0, 1.0);
    // The four cells next to a side are shown the fainter the nearer the
    // side: gas that rose into them dimmed, and came back at full
    // strength in one step when the grid moved up after it.
    let mut most = 0f32;
    for _ in 0..600 {
        sim.step();
        let volumes = sim.world.read::<GasVolume>();
        let (_, v) = volumes.iter().next().unwrap();
        let top: f32 = (GAS_DIMS[1] - 4..GAS_DIMS[1])
            .map(|y| (0..GAS_DIMS[2]).map(|z| (0..GAS_DIMS[0]).map(|x| v.rho[x + GAS_DIMS[0] * (y + GAS_DIMS[1] * z)]).sum::<f32>()).sum::<f32>())
            .sum();
        most = most.max(top / v.mass);
    }
    let (m, y, ..) = gas_state(&sim);
    assert!(y > 14.0 && m > 50.0, "it went up, and most of it came along: {y:.1} m, {m:.1}");
    assert!(most < 0.02, "the most of it ever in the four cells under the top: {most}");
}

#[test]
fn a_grid_that_has_gone_after_its_gas_does_not_go_back() {
    // A column drawn out taller than the room a grid has between the
    // cells near its top and those near its bottom: the grid went up ten
    // cells after its head in one step and down ten after its tail in
    // the next, for as long as the column stood.
    let mut sim = gas_sim(GasKind { rise: 4.0, cool: 0.1, ..still() }, 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 2.0, 0.0), 60.0, 2.0, 1.0);
    let mut was = sim.world.read::<GasVolume>().iter().next().unwrap().1.origin[1];
    let (mut ups, mut downs) = (0, 0);
    for _ in 0..900 {
        sim.step();
        let now = sim.world.read::<GasVolume>().iter().next().unwrap().1.origin[1];
        ups += (now > was) as u32;
        downs += (now < was) as u32;
        was = now;
    }
    assert!(ups >= 2, "the grid went up after it: {ups} times");
    assert_eq!(downs, 0, "and never back down");
}

#[test]
fn a_ball_of_gas_is_thickest_and_hottest_at_its_middle_and_rounds_over_as_it_rises() {
    let mut sim = gas_sim(GasKind { rise: 3.0, cool: 0.3, ..still() }, 1 << 20);
    let v = VOXEL_M as f64;
    gas::emit(&mut sim.world, 0, DVec3::new(0.5, 10.5, 0.5), 2000.0, 8.0, 1.0);
    let at = |sim: &Sim, x: f64, y: f64| sim.world.read::<GasVolume>().iter().next().unwrap().1.density_at([x / v, y / v, 0.5 / v]) as f64;
    let (middle, rim) = (at(&sim, 0.5, 10.5), at(&sim, 6.5, 10.5));
    assert!(middle > 2.0 * rim && rim > 0.0, "more of it at the middle than six metres out: {middle} and {rim}");
    let (m0, ..) = gas_state(&sim);
    assert!((m0 - 2000.0).abs() < 1.0, "and all of it there: {m0}");
    // (how high the gas over a place stands, taken all together)
    let height = |sim: &Sim, x: f64| {
        let (mut sum, mut all) = (0.0, 0.0);
        for y in 0..80 {
            let r = at(sim, x, y as f64 + 0.5);
            sum += r * (y as f64 + 0.5);
            all += r;
        }
        sum / all.max(1e-9)
    };
    let (middle0, rim0) = (height(&sim, 0.5), height(&sim, 5.5));
    run(&mut sim, 120);
    let (middle1, rim1) = (height(&sim, 0.5), height(&sim, 5.5));
    // As hot all through, it went up as a slab, flat on top; with the
    // middle the hotter, the middle goes up first.
    assert!(rim1 > rim0 + 1.0, "it has gone up five metres out: from {rim0:.1} m to {rim1:.1}");
    assert!(middle1 - middle0 > rim1 - rim0 + 0.8, "and further at the middle: {:.1} m for {:.1}", middle1 - middle0, rim1 - rim0);
}

#[test]
fn what_is_shown_says_how_much_gas_there_is_near_each_cell() {
    let mut sim = gas_sim(GasKind { spread: 0.1, ..still() }, 1 << 20);
    let v = VOXEL_M as f64;
    sim.world.insert_resource(gas::GasEye(Some([0.0, 6.0 / v, 0.0])));
    gas::emit(&mut sim.world, 0, DVec3::new(0.5, 6.5, 0.5), 60.0, 2.0, 0.0);
    run(&mut sim, 2);
    let i = |c: [usize; 3]| 4 * (c[0] + GAS_DIMS[0] * (c[1] + GAS_DIMS[1] * c[2]));
    for (g, near) in shots(&sim).iter().zip([2usize, 1, 1, 1]) {
        let mut some = 0;
        for z in 0..GAS_DIMS[2] {
            for y in 0..GAS_DIMS[1] {
                for x in 0..GAS_DIMS[0] {
                    let here = g.cells[i([x, y, z])].max(g.cells[i([x, y, z]) + 2]);
                    if here == 0 {
                        continue;
                    }
                    some += 1;
                    // (whoever looks for cubes of gas looks wherever this
                    // says there is enough near: a cube is drawn by the
                    // gas up to a metre and more to one side of it)
                    for (dx, dy, dz) in [(near, 0, 0), (0, near, 0), (0, 0, near), (near, near, near)] {
                        for sign in [-1i64, 1] {
                            let c = [x as i64 + sign * dx as i64, y as i64 + sign * dy as i64, z as i64 + sign * dz as i64];
                            if (0..3).all(|a| c[a] >= 0 && c[a] < GAS_DIMS[a] as i64) {
                                let said = g.tints[i(c.map(|c| c as usize)) + 3];
                                assert!(said >= here, "grid {}: {said} said {near} cells from a cell that holds {here}", g.id);
                            }
                        }
                    }
                }
            }
        }
        assert!(some > 0, "grid {} holds some", g.id);
        // (and far from all of it: nothing, and a ray may pass by)
        assert_eq!(g.tints[i([1, 1, 1]) + 3], 0, "grid {}: a corner of it", g.id);
    }
}

#[test]
fn what_is_shown_is_not_made_anew_for_a_step_with_another_at_its_heels() {
    let mut sim = gas_sim(GasKind { rise: 2.0, ..still() }, 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.5, 6.5, 0.5), 60.0, 2.0, 1.0);
    run(&mut sim, 4);
    let before = shots(&sim)[0].version;
    // (the simulation's thread is late, and says so: `runner`)
    sim.world.insert_resource(gas::GasHurry(true));
    run(&mut sim, 4);
    assert_eq!(shots(&sim)[0].version, before, "late: what was shown stands");
    sim.world.insert_resource(gas::GasHurry(false));
    run(&mut sim, 2);
    assert_ne!(shots(&sim)[0].version, before, "caught up: the gas as it is now");
}

#[test]
fn a_blast_by_the_side_of_an_older_ones_grid_is_a_puff_of_its_own() {
    let mut sim = gas_sim(still(), 1 << 20);
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 8.0, 0.0), 500.0, 7.0, 0.0);
    // five metres from the first: within its grid with room to spare
    gas::emit(&mut sim.world, 0, DVec3::new(5.0, 8.0, 0.0), 500.0, 7.0, 0.0);
    assert_eq!(sim.world.read::<GasVolume>().len(), 1);
    // seventeen metres from it: its middle is in the grid (24 m to the
    // side), its ball is not - a puff of its own, and none of it cut off
    gas::emit(&mut sim.world, 0, DVec3::new(17.0, 8.0, 0.0), 500.0, 7.0, 0.0);
    assert_eq!(sim.world.read::<GasVolume>().len(), 2);
    let (m, ..) = gas_state(&sim);
    assert!((m - 1500.0).abs() < 1.0, "all of all three: {m}");
}

#[test]
fn smoke_over_the_finest_grid_shades_what_is_in_it() {
    let mut sim = gas_sim(GasKind { thick: 1.2, ..still() }, 1 << 20);
    let v = VOXEL_M as f64;
    // a ball of smoke forty metres through, from 10 m up to 50; the eye
    // on the ground under it - whose grid of metre cells ends 20 m up
    sim.world.insert_resource(gas::GasEye(Some([0.0, 2.0 / v, 0.0])));
    gas::emit(&mut sim.world, 0, DVec3::new(0.0, 30.0, 0.0), 30000.0, 20.0, 0.0);
    run(&mut sim, 2);
    let g = &shots(&sim)[0];
    assert_eq!(g.cell, 16);
    assert!(g.origin[1] + GAS_DIMS[1] as i64 * 16 <= (21.0 / v) as i64, "its top is at 20 m");
    // the topmost of its cells that hold any, over the eye: thirty
    // metres of smoke stand between them and the sun, in the grid of
    // four-metre cells about this one. (Each grid was lit by its own
    // cells alone: these were in full sun.)
    let x = ((0.5 / v - g.origin[0] as f64) / 16.0) as usize;
    let z = ((0.5 / v - g.origin[2] as f64) / 16.0) as usize;
    let top = (0..GAS_DIMS[1]).rev().map(|y| 4 * (x + GAS_DIMS[0] * (y + GAS_DIMS[1] * z))).find(|&i| g.cells[i] > 0).expect("smoke over the eye");
    assert!(g.cells[top] > 60, "thick smoke: {}", g.cells[top]);
    assert!(g.cells[top + 1] < 40, "and dark, under what is above it: {} of 255", g.cells[top + 1]);
}


// ---- joints: springs, limits, motors -------------------------------------

/// How far a hinge between `e` and the world is turned.
fn hinge_angle(sim: &Sim, joint: Entity, e: Entity) -> f32 {
    let j = *sim.world.get::<Joint>(joint).unwrap();
    j.angle(pose(sim, e).rot, Quat::IDENTITY)
}

#[test]
fn a_weight_on_a_spring_bobs_at_its_own_rate_and_comes_to_rest() {
    let mut sim = sim(0, 0);
    // a ball hung from a point six metres up by a spring a metre long:
    // stiff enough that the ball's weight draws it out 10 cm
    let ball = put(&mut sim, &stone_ball(), [0.0, 5.0, 0.0]);
    let mass = sim.world.get::<RigidBody>(ball).unwrap().shape.mass;
    let stiffness = mass * 9.81 / 0.1;
    let spring = JointKind::Spring { length: 1.0, stiffness, damping: 0.0 };
    join(&mut sim, spring, ball, [0.0, 5.0, 0.0], None, [0.0, 6.0, 0.0], Vec3::Y);
    // (let go at the spring's own length: it bobs about 10 cm lower,
    // once round in 2 pi sqrt(m / k) = 0.634 s)
    let (mut low, mut crossings, mut was) = (f64::MAX, Vec::new(), 0.0f64);
    for step in 0..240 {
        sim.step();
        let y = pose(&sim, ball).pos.y - 4.9;
        low = low.min(y);
        if step > 0 && was < 0.0 && y >= 0.0 {
            crossings.push(step as f64 / 60.0);
        }
        was = y;
    }
    assert!((low + 0.1).abs() < 0.03, "it goes down 20 cm from where it was let go: {:.3} m", low + 4.9 - 5.0);
    assert!(crossings.len() >= 4, "it bobs: {crossings:?}");
    let period = (crossings[crossings.len() - 1] - crossings[0]) / (crossings.len() - 1) as f64;
    assert!((period - 0.634).abs() < 0.05, "once in {period:.3} s");
    // the same with a damper on it: at rest, 10 cm down
    let mut sim = self::sim(0, 0);
    let ball = put(&mut sim, &stone_ball(), [0.0, 5.0, 0.0]);
    let spring = JointKind::Spring { length: 1.0, stiffness, damping: 2.0 * (stiffness * mass).sqrt() };
    join(&mut sim, spring, ball, [0.0, 5.0, 0.0], None, [0.0, 6.0, 0.0], Vec3::Y);
    run(&mut sim, 180);
    let y = pose(&sim, ball).pos.y;
    assert!((y - 4.9).abs() < 0.01, "it hangs 10 cm down: {y:.3}");
    let v = sim.world.get::<Velocity>(ball).unwrap().lin.length();
    assert!(v < 0.02, "and is still: {v:.3} m/s");
}

#[test]
fn a_hinge_stops_at_its_limits() {
    let mut sim = sim(0, 0);
    // a plank level, hinged at one end, let fall: it may go down no more
    // than thirty degrees (and up no more than ten)
    let plank = Arc::new(VoxelShape::cuboid([24, 4, 8], WOOD, 600.0));
    let e = put(&mut sim, &plank, [0.75, 5.0, 0.0]);
    let pa = pose(&sim, e);
    let hinge = Joint::new(JointKind::Hinge, (e, &pa), DVec3::new(0.0, 5.0, 0.0), None, DVec3::new(0.0, 5.0, 0.0), Vec3::Z)
        .with_limits(-30f32.to_radians(), 10f32.to_radians());
    let joint = sim.world.spawn((hinge,));
    let mut least = f32::MAX;
    for _ in 0..300 {
        sim.step();
        least = least.min(hinge_angle(&sim, joint, e).to_degrees());
    }
    let angle = hinge_angle(&sim, joint, e).to_degrees();
    // (the world is `b` here, so it is the world that is turned as the
    // plank has it: the plank going down is the angle going up)
    let down = -angle.min(least).abs();
    assert!(least > -33.0 && angle.abs() < 33.0, "it went no further than its limit: {least:.1}, then {angle:.1} degrees");
    let y = pose(&sim, e).pos.y;
    assert!(y < 4.9 && y > 5.0 - 0.75 * 33f64.to_radians().sin() - 0.01, "and hangs there: {y:.3} m ({down:.1})");
    let w = sim.world.get::<Velocity>(e).unwrap().ang.length();
    assert!(w < 0.05, "at rest: {w:.3} rad/s");
}

#[test]
fn a_motor_turns_a_wheel_and_a_weak_one_is_stopped() {
    // a wheel on an axle through its middle, driven at 3 rad/s
    let wheel = Arc::new(VoxelShape::cuboid([16, 16, 4], WOOD, 600.0));
    let turned = |torque: f32, load: bool| -> (f32, f32) {
        let mut sim = sim(0, 0);
        let e = put(&mut sim, &wheel, [0.0, 5.0, 0.0]);
        let pa = pose(&sim, e);
        let at = DVec3::new(0.0, 5.0, 0.0);
        let hinge = Joint::new(JointKind::Hinge, (e, &pa), at, None, at, Vec3::Z).with_motor(3.0, torque);
        sim.world.spawn((hinge,));
        if load {
            // (a stone hung from its rim: 0.45 m out)
            let ball = put(&mut sim, &stone_ball(), [0.45, 4.0, 0.0]);
            join(&mut sim, JointKind::Rod(1.0), ball, [0.45, 4.0, 0.0], Some(e), [0.45, 5.0, 0.0], Vec3::Y);
        }
        run(&mut sim, 120);
        let w = sim.world.get::<Velocity>(e).unwrap().ang;
        let stone = stone_ball().mass;
        (w.z.abs(), stone * 9.81 * 0.45)
    };
    let (free, _) = turned(50.0, false);
    assert!((free - 3.0).abs() < 0.1, "free, it turns at its speed: {free:.2} rad/s");
    let (_, needs) = turned(1.0, true);
    let (weak, _) = turned(0.2 * needs, true);
    assert!(weak < 0.5, "a fifth of the torque the stone's weight takes ({needs:.0} N m) does not turn it: {weak:.2} rad/s");
}


// ---- liquid in bodies (sheet.rs) --------------------------------------------

mod sheets {
    use crate::sheet::{SheetConfig, Sheets, NONE, TILE};

    fn quiet() -> SheetConfig {
        // (no ground that drinks: what is poured is all there afterwards)
        SheetConfig { soak_m_s: 0.0, cell_m: 0.5, ..SheetConfig::default() }
    }

    /// A tile whose ground is `f(x, z)` metres up at each cell (cells
    /// counted across the whole world), with no body of the world's.
    fn land(s: &mut Sheets, key: [i64; 2], f: impl Fn(i64, i64) -> f32) {
        let n = TILE as i64;
        let mut ground = Vec::with_capacity(TILE * TILE);
        for z in 0..n {
            for x in 0..n {
                ground.push(f(key[0] * n + x, key[1] * n + z));
            }
        }
        s.arm(key, ground, vec![NONE; TILE * TILE]);
    }

    fn run(s: &mut Sheets, seconds: f32) {
        for _ in 0..(seconds * 60.0) as usize {
            s.step(1.0 / 60.0);
        }
    }

    /// The world's bodies are held whatever leaves them, as a lake is
    /// that goes on beyond the tiles there may be: none is small enough
    /// to be taken whole, and none is taken for what it has given.
    fn held_for_ever(cfg: SheetConfig) -> SheetConfig {
        SheetConfig { pond_cells: 0, release_m: f32::INFINITY, ..cfg }
    }

    #[test]
    fn what_is_poured_into_a_bowl_lies_level_and_is_all_there() {
        let mut s = Sheets::new(quiet());
        // a bowl: two metres deep in the middle of a 32 m tile, walls at its edge
        let bowl = |x: i64, z: i64| {
            let (dx, dz) = ((x - 32) as f32 * 0.5, (z - 32) as f32 * 0.5);
            if x == 0 || z == 0 || x == 63 || z == 63 {
                50.0
            } else {
                10.0 + (dx * dx + dz * dz) * 0.008
            }
        };
        land(&mut s, [0, 0], bowl);
        // forty cubic metres, all at one side
        for _ in 0..40 {
            assert!(s.pour(8.0, 16.0, 1.0));
        }
        run(&mut s, 60.0);
        assert!((s.volume() - 40.0).abs() < 0.01, "{} m3 of 40 left", s.volume());
        // level: every wet cell's surface within two centimetres of the rest
        let t = s.tile([0, 0]).unwrap();
        let tops: Vec<f32> = (0..TILE * TILE).filter(|&c| t.depth(c) > 0.02).map(|c| t.ground(c) + t.depth(c)).collect();
        let (lo, hi) = tops.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(tops.len() > 200 && hi - lo < 0.02, "{} cells wet, surface from {lo} to {hi}", tops.len());
        // ... and in the middle of the bowl, not where it was poured
        assert!(s.depth_at(16.0, 16.0) > s.depth_at(8.0, 16.0));
    }

    #[test]
    fn it_runs_downhill_and_a_ridge_stops_it() {
        let mut s = Sheets::new(quiet());
        // a slope down along x, a ridge across it at x = 24 m, walls round
        let slope = |x: i64, z: i64| {
            if x == 0 || z == 0 || x == 63 || z == 63 {
                80.0
            } else if x == 48 {
                24.0
            } else {
                20.0 - x as f32 * 0.5 * 0.1
            }
        };
        land(&mut s, [0, 0], slope);
        for k in 0..20 {
            s.pour(2.0, 6.0 + k as f64, 1.0);
        }
        run(&mut s, 40.0);
        assert!((s.volume() - 20.0).abs() < 0.01);
        // it lies against the ridge, on the side it came from; nothing beyond
        assert!(s.depth_at(23.0, 16.0) > 0.2, "{} m deep at the ridge's foot", s.depth_at(23.0, 16.0));
        assert!(s.depth_at(2.0, 16.0) < 0.01);
        assert!(s.depth_at(26.0, 16.0) == 0.0);
    }

    #[test]
    fn it_goes_from_tile_to_tile_once_the_next_is_there() {
        let mut s = Sheets::new(quiet());
        let slope = |x: i64, z: i64| if z % 64 == 0 || z % 64 == 63 { 90.0 } else { 40.0 - x as f32 * 0.05 };
        land(&mut s, [0, 0], slope);
        for k in 0..30 {
            s.pour(4.0 + k as f64 * 0.1, 16.0, 1.0);
        }
        let mut asked = false;
        for _ in 0..(40.0 * 60.0) as usize {
            let note = s.step(1.0 / 60.0);
            for key in note.wants {
                asked |= key == [1, 0];
                if key == [1, 0] && !s.has(key) {
                    land(&mut s, key, slope);
                }
            }
        }
        assert!(asked, "the sheet came to the tile's edge and did not ask for the next");
        assert!((s.volume() - 30.0).abs() < 0.02, "{} m3 of 30", s.volume());
        // most of it is in the second tile by now (the slope goes on)
        let t = s.tile([1, 0]).unwrap();
        let second: f32 = (0..TILE * TILE).map(|c| t.depth(c)).sum::<f32>() * 0.25;
        assert!(second > 15.0, "{second} m3 in the second tile");
    }

    #[test]
    fn a_lake_feeds_what_is_dug_beside_it_and_no_more_than_fills_it() {
        // (A lake that is held: as it was before a lake could be taken -
        // and as one still is that reaches beyond the tiles there may
        // be. This one lies wholly in its tile, and left to the rule it
        // is taken whole and falls as the pit fills: see
        // `a_pond_gives_what_it_has_and_falls`.)
        let mut s = Sheets::new(held_for_ever(quiet()));
        // a lake standing at 30 m over the low half (x < 16 m); beside it
        // ground at 31 m with a pit in it down to 28 m; walls round
        let n = TILE as i64;
        let (mut ground, mut fixed) = (Vec::new(), Vec::new());
        for z in 0..n {
            for x in 0..n {
                let wall = x == 0 || z == 0 || x == n - 1 || z == n - 1;
                let lake = x < 32;
                let pit = (36..48).contains(&x) && (20..44).contains(&z);
                // (a channel four metres wide from the lake to the pit, cut to 29.5 m)
                let cut = (32..36).contains(&x) && (28..36).contains(&z);
                ground.push(if wall { 60.0 } else if lake { 25.0 } else if pit { 28.0 } else if cut { 29.5 } else { 31.0 });
                fixed.push(if lake && !wall { 30.0 } else { NONE });
            }
        }
        s.arm([0, 0], ground, fixed);
        run(&mut s, 120.0);
        // the pit stands at the lake's level, and what is in it is what the lake gave
        let top = s.surface_at(21.0, 16.0).unwrap();
        assert!((top - 30.0).abs() < 0.03, "the pit's water stands at {top} m, the lake at 30");
        assert!((s.volume() - (s.given - s.taken)).abs() < 0.05, "{} m3 lying, {} given, {} taken", s.volume(), s.given, s.taken);
        // 12 x 24 cells of pit two metres deep, and the channel
        assert!(s.volume() > 144.0 && s.volume() < 152.0, "{} m3", s.volume());
        // ... and with nothing moving any more, nothing is stepped
        let given = s.given;
        run(&mut s, 120.0);
        assert_eq!(s.awake(), 0, "{} m3 more given in two minutes after it was full", s.given - given);
    }

    /// Level ground at `floor` metres under every cell of the tiles `keys`,
    /// and `deep` metres of liquid over it.
    fn flat(s: &mut Sheets, keys: &[[i64; 2]], floor: f32, deep: f32) {
        let cell = s.cfg.cell_m as f64;
        for &key in keys {
            land(s, key, |_, _| floor);
            for z in 0..TILE as i64 {
                for x in 0..TILE as i64 {
                    let (px, pz) = ((key[0] * TILE as i64 + x) as f64 + 0.5, (key[1] * TILE as i64 + z) as f64 + 0.5);
                    s.pour(px * cell, pz * cell, deep * (cell * cell) as f32);
                }
            }
        }
    }

    #[test]
    fn a_hump_on_still_water_travels_at_the_speed_of_a_wave() {
        // Two metres of water on level ground, three tiles of metre cells
        // in a row, and a ridge of water 20 cm high across the middle. On
        // shallow water a wave goes at the square root of gravity times
        // the depth - 4.43 m/s here. (As sheets were, a flow was dropped
        // the moment the slope against it turned: the ridge sagged where
        // it stood, its crest in the middle still after six seconds.)
        let mut s = Sheets::new(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        let keys = [[0, 0], [1, 0], [2, 0]];
        flat(&mut s, &keys, 100.0, 2.0);
        let mid = 96.0f64;
        for z in 0..TILE {
            for x in 0..3 * TILE {
                let dx = x as f64 + 0.5 - mid;
                s.pour(x as f64 + 0.5, z as f64 + 0.5, (0.2 * (-dx * dx / 18.0).exp()) as f32);
            }
        }
        let before = s.volume();
        // where the crest is, of what has gone toward +x: the highest surface beyond the middle
        let crest = |s: &Sheets| {
            let (mut at, mut top) = (0.0f64, f32::MIN);
            for x in 96..3 * TILE {
                let h = s.surface_at(x as f64 + 0.5, 32.5).unwrap();
                if h > top {
                    (at, top) = (x as f64 + 0.5 - mid, h);
                }
            }
            (at, top - 102.0)
        };
        let speed = (9.81f64 * 2.0).sqrt();
        let mut t = 0.0;
        for until in [1.0, 3.0, 6.0, 12.0] {
            run(&mut s, until - t);
            t = until;
            let (at, high) = crest(&s);
            let want = speed * until as f64;
            println!("after {until:>4} s the crest is {at:5.1} m out ({want:5.1} m for a wave), {high:.3} m high");
            assert!((at - want).abs() < 0.12 * want + 1.5, "after {until} s the crest is {at:.1} m out, {high:.3} m high: a wave is {want:.1} m out");
            // (half the ridge goes each way, and it loses a little as it goes)
            assert!(high > 0.04 && high < 0.12, "after {until} s the crest stands {high:.3} m over the water");
        }
        assert!((s.volume() - before).abs() < 1e-3 * before, "{} m3 of {before}", s.volume());
    }

    #[test]
    fn nothing_is_made_or_lost_between_cells_or_between_tiles() {
        // Four tiles of rough ground with a wall round all of them, water
        // heaped in one corner: it runs through every border there is,
        // wets and leaves cells, and sloshes. To the rounding of the
        // numbers it is all there at every step.
        let mut s = Sheets::new(quiet());
        let rough = |x: i64, z: i64| {
            if x == 0 || z == 0 || x == 127 || z == 127 {
                60.0
            } else {
                20.0 + 0.3 * ((x as f32 * 0.37).sin() + (z as f32 * 0.23).cos()) + 0.01 * (x + z) as f32
            }
        };
        for key in [[0, 0], [1, 0], [0, 1], [1, 1]] {
            land(&mut s, key, rough);
        }
        for z in 40..80 {
            for x in 90..126 {
                s.pour(x as f64 * 0.5 + 0.25, z as f64 * 0.5 + 0.25, 0.4);
            }
        }
        let before = s.volume();
        assert!((before - 576.0).abs() < 1e-3);
        let mut worst = 0f64;
        for _ in 0..3600 {
            s.step(1.0 / 60.0);
            worst = worst.max((s.volume() - before).abs());
        }
        assert!(worst < 2e-3, "{worst} m3 of {before} made or lost at some step");
        // (and it has been through all four)
        for key in [[0, 0], [1, 0], [0, 1], [1, 1]] {
            assert!(s.tile(key).unwrap().wet > 100, "tile {key:?} has {} wet cells", s.tile(key).unwrap().wet);
        }
    }

    #[test]
    fn a_pond_stirred_comes_to_rest_and_is_no_longer_stepped() {
        // A pond a metre deep in a walled tile, a heap of water let fall
        // in it. It rocks - the heap goes out as a ring and comes back off
        // the walls - and what it loses each second leaves it still.
        let mut s = Sheets::new(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        land(&mut s, [0, 0], |x, z| if x == 0 || z == 0 || x == 63 || z == 63 { 30.0 } else { 10.0 });
        for z in 1..63 {
            for x in 1..63 {
                s.pour(x as f64 + 0.5, z as f64 + 0.5, 1.0);
            }
        }
        for z in 18..24 {
            for x in 18..24 {
                s.pour(x as f64 + 0.5, z as f64 + 0.5, 0.5);
            }
        }
        let before = s.volume();
        // it is rocking after ten seconds: the surface is not level yet
        run(&mut s, 10.0);
        let span = |s: &Sheets| {
            let t = s.tile([0, 0]).unwrap();
            let tops: Vec<f32> = (0..TILE * TILE).filter(|&c| t.depth(c) > 0.0).map(|c| t.surface(c).unwrap()).collect();
            tops.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)))
        };
        let (lo, hi) = span(&s);
        assert!(hi - lo > 0.002 && s.awake() == 1, "after 10 s the surface is from {lo} to {hi}");
        let mut slept = None;
        for second in 10..400 {
            run(&mut s, 1.0);
            if s.awake() == 0 {
                slept = Some(second + 1);
                break;
            }
        }
        let (lo, hi) = span(&s);
        assert!(slept.is_some_and(|t| t < 240), "still stepped after {slept:?} s; the surface is from {lo} to {hi}");
        assert!(hi - lo < 0.005, "asleep with its surface from {lo} to {hi}");
        assert!((s.volume() - before).abs() < 1e-3, "{} m3 of {before}", s.volume());
        println!("the pond slept after {slept:?} s, level to {:.2} mm", (hi - lo) * 1e3);
    }

    #[test]
    fn no_step_is_too_long_for_it() {
        // Twenty metres of water with a heap on it, stepped twice a
        // second: a wave on it would cross five cells a step. A pipe
        // counts for no deeper than a wave can cross half a cell in, and
        // carries no more than a quarter of its cell: it goes slowly, and
        // it does not blow up.
        let mut s = Sheets::new(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        land(&mut s, [0, 0], |x, z| if x == 0 || z == 0 || x == 63 || z == 63 { 90.0 } else { 10.0 });
        for z in 1..63 {
            for x in 1..63 {
                s.pour(x as f64 + 0.5, z as f64 + 0.5, 20.0);
            }
        }
        for z in 28..36 {
            for x in 28..36 {
                s.pour(x as f64 + 0.5, z as f64 + 0.5, 3.0);
            }
        }
        let before = s.volume();
        for _ in 0..240 {
            s.step(0.5);
            let t = s.tile([0, 0]).unwrap();
            let high = (0..TILE * TILE).filter(|&c| t.depth(c) > 0.0).map(|c| t.surface(c).unwrap()).fold(f32::MIN, f32::max);
            assert!(high.is_finite() && high < 33.5, "the surface stands at {high} m");
        }
        assert!((s.volume() - before).abs() < 1e-2, "{} m3 of {before}", s.volume());
        // ... and two minutes on it is level to a few centimetres
        let t = s.tile([0, 0]).unwrap();
        let tops: Vec<f32> = (0..TILE * TILE).filter(|&c| t.depth(c) > 0.0).map(|c| t.surface(c).unwrap()).collect();
        let (lo, hi) = tops.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(hi - lo < 0.05, "the surface is from {lo} to {hi}");
    }

    /// A hillside falling along x (a voxel down every eight along), with a
    /// lake standing at voxel height 160 over what of it lies lower.
    struct Shore;
    impl Shore {
        fn ground(x: i64) -> i64 {
            200 - x.div_euclid(8)
        }
    }
    impl voxel_engine::source::VoxelSource for Shore {
        fn classify(&self, o: [i64; 3], s: i64) -> voxel_engine::source::RegionClass {
            use voxel_engine::source::RegionClass::*;
            let (g_hi, g_lo) = (Self::ground(o[0]), Self::ground(o[0] + s - 1));
            if o[1] + s <= g_lo {
                Solid(super::STONE)
            } else if o[1] >= g_hi.max(160) {
                Empty
            } else if o[1] >= g_hi && o[1] + s <= 160 {
                Solid(super::WATER)
            } else {
                Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            let mut mask = 0u64;
            for z in 0..4 {
                for y in 0..4 {
                    for x in 0..4 {
                        // (a cell is of what its lowest voxels are)
                        let (px, py) = (o[0] + x * cell, o[1] + y * cell);
                        let m = if py < Self::ground(px) { super::STONE } else if py < 160 { super::WATER } else { 0 };
                        if m != 0 {
                            let bit = (x + 4 * y + 16 * z) as usize;
                            mats[bit] = m;
                            mask |= 1 << bit;
                        }
                    }
                }
            }
            mask
        }
    }

    #[test]
    fn the_ground_and_the_lake_under_a_tile_are_found_from_the_world() {
        let mut phase = [crate::voxels::Phase::Solid; 256];
        phase[super::WATER as usize] = crate::voxels::Phase::Liquid;
        let voxels = crate::voxels::WorldVoxels::new(std::sync::Arc::new(Shore), phase);
        // a tile of half-metre cells from x = 0: the ground falls from
        // 12.5 m to 8.5 m across it, the lake stands at 10 m
        let (ground, lake) = voxels.tops(0, 0, TILE, 8, 400, 0);
        let v = crate::VOXEL_M;
        for (cx, cz) in [(0usize, 0usize), (10, 40), (31, 7), (50, 63), (63, 20)] {
            let c = cx + TILE * cz;
            let want = Shore::ground(cx as i64 * 8) as f32 * v;
            assert!((ground[c] - want).abs() <= 0.26, "ground at cell {cx},{cz}: {} m for {want}", ground[c]);
            // (the lake's edge is where the ground falls under 160 voxels:
            // x = 320 voxels, cell 40)
            if cx >= 42 {
                assert!((lake[c] - 160.0 * v).abs() <= 0.26, "the lake at cell {cx},{cz}: {} m", lake[c]);
            } else if cx <= 38 {
                assert!(lake[c] == NONE, "a lake at cell {cx},{cz}, uphill of its shore: {} m", lake[c]);
            }
        }
        // ... and a sheet armed with it lets the lake into a pit dug in
        // the shore (a lake that is held, as one that goes on beyond the
        // tile: this much of one alone would be taken whole)
        let mut s = Sheets::new(held_for_ever(quiet()));
        let mut dug = ground.clone();
        // (dug through the shore: as far as the cells the lake stands over)
        for cz in 20..44 {
            for cx in 30..44 {
                dug[cx + TILE * cz] = 9.0;
            }
        }
        // (walls round the tile: nothing is known beyond it)
        let mut fixed = lake.clone();
        for c in 0..TILE {
            for i in [c, c + TILE * (TILE - 1), TILE * c, TILE * c + TILE - 1] {
                dug[i] = 90.0;
                fixed[i] = NONE;
            }
        }
        s.arm([0, 0], dug, fixed);
        run(&mut s, 60.0);
        let top = s.surface_at(17.0, 16.0).unwrap_or(0.0);
        assert!((top - 10.0).abs() < 0.05, "the pit's water stands at {top} m, the lake at 10");
    }

    /// A hillside rising a voxel for every voxel along x, drawn as a
    /// source may draw its ground: a skin three cells thick, whatever the
    /// cells' size, with nothing drawn under it - and said to be earth
    /// all the same (`buried`).
    struct Hill;
    impl Hill {
        fn top(x: i64) -> i64 {
            x
        }
    }
    impl voxel_engine::source::VoxelSource for Hill {
        fn classify(&self, o: [i64; 3], s: i64) -> voxel_engine::source::RegionClass {
            use voxel_engine::source::RegionClass::*;
            let (lo, hi) = (Self::top(o[0]), Self::top(o[0] + s - 1));
            if o[1] >= hi || o[1] + s <= lo - 3 * (s / 4) {
                Empty
            } else {
                Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64i64 {
                let (x, y) = (o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell);
                let top = Self::top(x);
                if y < top && y >= top - 3 * cell {
                    mask |= 1 << i;
                    mats[i as usize] = super::STONE;
                }
            }
            mask
        }
        fn buried(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64i64 {
                if o[1] + ((i >> 2) & 3) * cell < Self::top(o[0] + (i & 3) * cell) {
                    mask |= 1 << i;
                    mats[i as usize] = super::STONE;
                }
            }
            mask
        }
    }

    #[test]
    fn ground_above_or_below_where_it_was_looked_for_is_found_and_no_pit_is_made_up() {
        let voxels = crate::voxels::WorldVoxels::new(std::sync::Arc::new(Hill), super::phases());
        let v = crate::VOXEL_M;
        // A tile of metre cells up the hillside: its ground climbs 64 m
        // across it. Looked for between 12.5 m up and 37.5 m down - as for
        // a tile armed beside a spring low on the slope - most of it is
        // above that: begun inside the hill, where the source draws
        // nothing, the look downward found nothing, and the bottom of
        // the band was given for ground (37.5 m down under every such cell).
        let (ground, _) = voxels.tops(0, 0, TILE, 16, 200, -600);
        for (cx, cz) in [(0usize, 0usize), (5, 9), (13, 40), (14, 3), (20, 20), (40, 63), (63, 31)] {
            let want = (cx as f32 * 16.0 + 8.0) * v;
            let got = ground[cx + TILE * cz];
            assert!((got - want).abs() < 0.6, "ground at cell {cx},{cz}: {got} m for {want}");
        }
        // ... and looked for wholly above it, it is followed down
        let (ground, _) = voxels.tops(0, 0, TILE, 16, 3000, 2600);
        for cx in [0usize, 17, 63] {
            let want = (cx as f32 * 16.0 + 8.0) * v;
            assert!((ground[cx + TILE * 7] - want).abs() < 0.6, "ground at cell {cx}: {} m for {want}", ground[cx + TILE * 7]);
        }
    }

    /// Level stone below 0. On it a trunk half a metre square and eight
    /// metres tall, and from the trunk a bough a quarter of a metre thick
    /// three metres up, running off along x.
    struct Wooded;
    impl Wooded {
        fn at(p: [i64; 3]) -> u8 {
            let [x, y, z] = p;
            if y < 0 {
                super::STONE
            } else if (16..24).contains(&z) && ((16..24).contains(&x) && y < 128 || (24..80).contains(&x) && (48..52).contains(&y)) {
                super::WOOD
            } else {
                0
            }
        }
    }
    impl voxel_engine::source::VoxelSource for Wooded {
        fn classify(&self, o: [i64; 3], s: i64) -> voxel_engine::source::RegionClass {
            use voxel_engine::source::RegionClass::*;
            if o[1] + s <= 0 {
                Solid(super::STONE)
            } else if o[1] >= 128 || o[2] >= 24 || o[2] + s <= 16 || o[0] >= 80 || o[0] + s <= 16 {
                if o[1] >= 0 { Empty } else { Mixed }
            } else {
                Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64i64 {
                // (a cell is filled if anything in it is: as a source's cells are)
                let c = [o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell, o[2] + (i >> 4) * cell];
                let mut m = 0;
                for dy in 0..cell {
                    m = m.max(Self::at([c[0], c[1] + dy, c[2]]));
                }
                if m != 0 {
                    mask |= 1 << i;
                    mats[i as usize] = m;
                }
            }
            mask
        }
    }

    #[test]
    fn a_trunk_in_a_cell_and_a_bough_over_it_are_not_its_ground() {
        let voxels = crate::voxels::WorldVoxels::new(std::sync::Arc::new(Wooded), super::phases());
        let (ground, _) = voxels.tops(0, 0, 8, 16, 256, -64);
        // The cell the trunk stands in: four of its sixteen quarter-metre
        // columns are trunk, eight metres up. Their mean with the rest
        // was two metres of ground that is not there - a dry square a
        // metre across round every tree a stream runs past.
        assert!(ground[1 + 8].abs() < 0.05, "the ground round the trunk is at {} m", ground[1 + 8]);
        // The cells the bough passes over, three metres up: it covers
        // half of each, and was their ground from above.
        for cx in 2..5 {
            assert!(ground[cx + 8].abs() < 0.05, "the ground under the bough (cell {cx}) is at {} m", ground[cx + 8]);
        }
        // (and where neither is, as it was)
        assert!(ground[6 + 8 * 5].abs() < 0.05);
    }

    #[test]
    fn water_that_was_poured_is_not_taken_for_a_lake() {
        use voxel_engine::edit::Edited;
        // Dry level stone, and water poured on it: a puddle two metres
        // square and one voxel deep. Read through the edit layer, a
        // quarter-metre cell with one voxel of water in it is water: the
        // puddle was found as a body of the world's a quarter of a metre
        // high, standing at that however much ran out of it.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(super::Layers { ground: 0, water: 0 })));
        edits.edit(|l| {
            for z in 32..64 {
                for x in 32..64 {
                    l.set([x, 0, z], super::WATER);
                }
            }
        });
        let mut voxels = crate::voxels::WorldVoxels::new(edits.clone(), super::phases());
        voxels.edits = Some(edits.clone());
        let (ground, lake) = voxels.tops(0, 0, 8, 16, 128, -128);
        for cz in 2..4 {
            for cx in 2..4 {
                assert!(lake[cx + 8 * cz] == NONE, "the puddle (cell {cx},{cz}) is a lake standing at {} m", lake[cx + 8 * cz]);
                assert!(ground[cx + 8 * cz].abs() < 0.01, "the ground under it is at {} m", ground[cx + 8 * cz]);
            }
        }
        // A lake the world gives is one still, where the layer has
        // changed things beside it and under it; and where its water
        // has been taken out it stands at its level all the same - the
        // level is the world's - with none of it left there (see
        // `a_lake_dug_into_keeps_its_level_and_what_is_left_of_it_is_said`;
        // this used to ask for no lake there at all, which made a
        // crater in a lake a body with a step in it).
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(super::Layers { ground: 0, water: 16 })));
        edits.edit(|l| {
            // (a pit in its bed)
            for z in 32..48 {
                for x in 32..48 {
                    for y in -8..0 {
                        l.set([x, y, z], 0);
                    }
                }
            }
            // (and a box of it taken away, bed and all the water over it)
            for z in 80..96 {
                for x in 80..96 {
                    for y in 0..16 {
                        l.set([x, y, z], 0);
                    }
                }
            }
        });
        let mut voxels = crate::voxels::WorldVoxels::new(edits.clone(), super::phases());
        voxels.edits = Some(edits.clone());
        let (ground, lake, left) = voxels.grounds().tops_left(0, 0, [8, 8], 16, 128, -128);
        assert!((lake[0] - 1.0).abs() < 1e-6 && (lake[2 + 8 * 2] - 1.0).abs() < 1e-6, "the lake stands at {} and {} m", lake[0], lake[2 + 8 * 2]);
        assert!((ground[2 + 8 * 2] + 0.5).abs() < 0.01 && left[2 + 8 * 2] == lake[2 + 8 * 2], "the pit's floor is at {} m, and {} m of the lake left over it", ground[2 + 8 * 2], left[2 + 8 * 2]);
        assert!(lake[5 + 8 * 5] == 1.0 && left[5 + 8 * 5].abs() < 0.01 && ground[5 + 8 * 5].abs() < 0.01, "where the water was taken out: the lake at {} m, {} left of it over ground at {}", lake[5 + 8 * 5], left[5 + 8 * 5], ground[5 + 8 * 5]);
    }

    #[test]
    fn liquid_is_not_lost_into_a_tile_that_is_not_stepped() {
        // Three tiles in a row. The first is shut in by walls, with a lake
        // in it that runs for ever down a channel into a lower one: that
        // tile is never at rest. The second and third are a gentle slope
        // away from it with a film of water on the second, creeping: too
        // slowly to count as moving, so the second goes to sleep - and is
        // stepped all the same, beside the first - and the third is not
        // stepped at all. What crept over the border between them was
        // taken from the second and given to nobody.
        let mut s = Sheets::new(held_for_ever(quiet()));
        let n = TILE as i64;
        let (mut ground, mut fixed) = (Vec::new(), Vec::new());
        for z in 0..n {
            for x in 0..n {
                let wall = x == 0 || z == 0 || x == n - 1 || z == n - 1;
                let (high, low) = (x < 20, x >= 44);
                ground.push(if wall { 60.0 } else if high { 25.0 } else if low { 20.0 } else if (28..36).contains(&z) { 29.0 - 0.1 * (x - 20) as f32 } else { 40.0 });
                fixed.push(if wall { NONE } else if high { 30.0 } else if low { 24.0 } else { NONE });
            }
        }
        s.arm([0, 0], ground, fixed);
        let slope = |x: i64, z: i64| if z == 0 || z == 63 || x == 191 { 60.0 } else { 40.0 - x as f32 * 0.01 };
        land(&mut s, [1, 0], slope);
        land(&mut s, [2, 0], slope);
        for z in 1..63 {
            for x in 64..128 {
                s.pour(x as f64 * 0.5 + 0.25, z as f64 * 0.5 + 0.25, 0.003 * 0.25);
            }
        }
        let film = s.volume();
        let mut least_awake = usize::MAX;
        for _ in 0..120 * 60 {
            s.step(1.0 / 60.0);
            least_awake = least_awake.min(s.awake());
        }
        // (the first tile was never at rest; the film has crept into the third)
        assert!(least_awake >= 1 && s.given > 100.0, "{least_awake} tiles stepped at the least, {} m3 through the channel", s.given);
        assert!(s.tile([2, 0]).unwrap().wet > 0, "none of the film has come over into the third tile");
        // what lies is what was poured and what the lake has given, less what it has taken back
        let books = film + s.given - s.taken;
        assert!((s.volume() - books).abs() < 2e-3, "{} m3 lying, {books} by the books: {} m3 made or lost", s.volume(), s.volume() - books);
    }

    /// A gully running down along x: its floor falls a voxel in every
    /// eight, and its sides rise a voxel in every two from the line
    /// z = 512. Stone all the way down. With a gate, nothing can be asked
    /// of it until the gate is opened (whoever asks, waits).
    struct Gully {
        gate: Option<std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>>,
    }
    impl Gully {
        fn top(x: i64, z: i64) -> i64 {
            4000 - x.div_euclid(8) + (z - 512).abs() / 2
        }
        fn wait(&self) {
            if let Some(g) = &self.gate {
                let mut open = g.0.lock().unwrap();
                while !*open {
                    open = g.1.wait(open).unwrap();
                }
            }
        }
    }
    impl voxel_engine::source::VoxelSource for Gully {
        fn classify(&self, o: [i64; 3], s: i64) -> voxel_engine::source::RegionClass {
            use voxel_engine::source::RegionClass::*;
            self.wait();
            let near = 512i64.clamp(o[2], o[2] + s - 1);
            let far = if (o[2] - 512).abs() > (o[2] + s - 1 - 512).abs() { o[2] } else { o[2] + s - 1 };
            let (lo, hi) = (Self::top(o[0] + s - 1, near), Self::top(o[0], far));
            if o[1] + s <= lo {
                Solid(super::STONE)
            } else if o[1] >= hi {
                Empty
            } else {
                Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            self.wait();
            let mut mask = 0u64;
            for i in 0..64i64 {
                if o[1] + ((i >> 2) & 3) * cell < Self::top(o[0] + (i & 3) * cell, o[2] + (i >> 4) * cell) {
                    mask |= 1 << i;
                    mats[i as usize] = super::STONE;
                }
            }
            mask
        }
    }

    /// A simulation of `source` with nothing in it but the sheets.
    fn world(source: std::sync::Arc<dyn voxel_engine::source::VoxelSource + Send + Sync>, cfg: SheetConfig) -> crate::app::Sim {
        let mut sim = crate::app::Sim::new(60.0);
        sim.add_plugin(crate::physics::PhysicsPlugin {
            config: crate::physics::PhysicsConfig::default(),
            matters: super::matters(),
            voxels: crate::voxels::WorldVoxels::new(source, super::phases()),
        });
        sim.add_plugin(crate::sheet::SheetPlugin(cfg));
        sim
    }

    use crate::sheet::Sheeted;

    #[test]
    fn a_step_does_not_wait_for_the_ground_of_a_tile() {
        // The world is shut: whoever asks it anything waits until the
        // gate is opened. A simulation that runs by the clock pours water
        // where no tile is. Its steps go on - the ground is being asked
        // for on another thread, and the pouring waits for it - where a
        // step used to find the ground itself, 15 to 25 ms of the test
        // scene's hillside a tile: here it would never have come back.
        let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let mut sim = world(std::sync::Arc::new(Gully { gate: Some(gate.clone()) }), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        sim.world.insert_resource(crate::runner::RealTime);
        let v = crate::VOXEL_M as f64;
        sim.world.resource_mut::<Sheeted>().pour([20.0, 3990.0 * v, 32.0], 30.0);
        // (were a step to wait, the gate is opened three seconds on, so that the test ends)
        let opener = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                *gate.0.lock().unwrap() = true;
                gate.1.notify_all();
            })
        };
        let began = std::time::Instant::now();
        for _ in 0..30 {
            sim.step();
        }
        let took = began.elapsed().as_secs_f32();
        {
            let sheeted = sim.world.resource::<Sheeted>();
            assert!(took < 1.0, "thirty steps took {took} s with the world shut");
            assert!(sheeted.sheets.tiles().is_empty() && sheeted.stats.asked == 1, "{} tiles, asked {} times", sheeted.sheets.tiles().len(), sheeted.stats.asked);
        }
        // the gate opens: the ground comes, and the water is poured on it
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        let mut steps = 0;
        while sim.world.resource::<Sheeted>().sheets.volume() < 29.9 && steps < 2000 {
            sim.step();
            steps += 1;
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let sheeted = sim.world.resource::<Sheeted>();
        assert!((sheeted.sheets.volume() - 30.0).abs() < 1e-3, "{} m3 of 30 lying after {steps} more steps", sheeted.sheets.volume());
        opener.join().unwrap();
    }

    #[test]
    fn tiles_a_stream_has_left_are_let_go_and_the_furthest_first_when_there_are_too_many() {
        // Water let go at the head of the gully runs down it, tile after
        // tile, and what it leaves behind as a film the ground drinks. No
        // more than three tiles may be kept. Tiles were never let go: at
        // the third the water stopped as at a wall, and every tile it
        // had touched was kept for good.
        let mut sim = world(std::sync::Arc::new(Gully { gate: None }), SheetConfig::default());
        let v = crate::VOXEL_M as f64;
        {
            let mut sheeted = sim.world.resource_mut::<Sheeted>();
            sheeted.most_tiles = 3;
            sheeted.pour([8.0, 4000.0 * v, 32.0], 300.0);
        }
        let (mut most, mut furthest) = (0, 0);
        for k in 0..300 * 60 {
            sim.step();
            let sheeted = sim.world.resource::<Sheeted>();
            most = most.max(sheeted.sheets.tiles().len());
            furthest = furthest.max(sheeted.sheets.tiles().iter().filter(|t| t.wet > 0).map(|t| t.key[0]).max().unwrap_or(0));
            if k % 3600 == 3599 {
                println!("{} s: {:?}, {:.1} m3 lying, {:.1} drunk", (k + 1) / 60, sheeted.sheets.tiles().iter().map(|t| (t.key[0], t.wet, t.is_awake())).collect::<Vec<_>>(), sheeted.sheets.volume(), sheeted.sheets.soaked);
            }
        }
        let sheeted = sim.world.resource::<Sheeted>();
        assert!(most <= 3, "{most} tiles at once");
        // (the tile uphill of where it was poured and the first three of
        // the gully were all there could have been, and the water would
        // have stood at the second's far edge)
        assert!(furthest >= 4, "the water got no further than tile {furthest}");
        assert!(sheeted.stats.dropped >= 3, "{} tiles let go", sheeted.stats.dropped);
        // (nothing was lost with them: a tile is let go dry)
        let s = &sheeted.sheets;
        assert!(s.lost < 1e-6 && (s.volume() + s.soaked - 300.0).abs() < 0.05, "{} m3 lying, {} drunk, {} lost", s.volume(), s.soaked, s.lost);
        // ... and a tile left dry with none wet beside it goes without being asked to
        let mut sim = world(std::sync::Arc::new(super::Layers { ground: 0, water: 0 }), SheetConfig::default());
        sim.world.resource_mut::<Sheeted>().pour([20.0, 0.0, 20.0], 0.2);
        let mut had = 0;
        for _ in 0..90 * 60 {
            sim.step();
            had = had.max(sim.world.resource::<Sheeted>().sheets.tiles().len());
        }
        let sheeted = sim.world.resource::<Sheeted>();
        assert!(had >= 1 && sheeted.sheets.tiles().is_empty(), "{} tiles kept of {had} (the water was all drunk: {} m3)", sheeted.sheets.tiles().len(), sheeted.sheets.soaked);
    }

    #[test]
    fn a_dig_has_the_ground_found_again_under_what_it_changed_once_a_tile() {
        use voxel_engine::edit::Edited;
        // Level stone four metres up, a pool poured on it. Then eight
        // pits dug close together in one step. The ground is asked for
        // again once, of the cells about the pits - not eight times of
        // all the tile, which is what every box told of used to cost.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(super::Layers { ground: 64, water: 0 })));
        let mut sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        sim.world.resource_mut::<Sheeted>().pour([32.5, 4.0, 32.5], 20.0);
        for _ in 0..120 {
            sim.step();
        }
        let before = sim.world.resource::<Sheeted>().stats;
        assert!(before.asked == 1 && before.asked_cells == (TILE * TILE) as u64 && before.armed == 1, "{before:?}");
        assert!(sim.world.resource::<Sheeted>().sheets.tile([0, 0]).unwrap().wet > 20);
        // eight pits a metre square and a metre deep, in two rows
        for k in 0..8i64 {
            let (x0, z0) = (464 + 32 * (k % 4), 480 + 32 * (k / 4));
            let (lo, hi) = ([x0, 48, z0], [x0 + 15, 63, z0 + 15]);
            edits.edit(|l| {
                for z in lo[2]..=hi[2] {
                    for y in lo[1]..=hi[1] {
                        for x in lo[0]..=hi[0] {
                            l.set([x, y, z], 0);
                        }
                    }
                }
            });
            sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
            crate::sheet::disturbed(&sim.world, lo, hi);
        }
        for _ in 0..8 {
            sim.step();
        }
        let after = sim.world.resource::<Sheeted>().stats;
        assert!(after.asked == 2 && after.armed == 1, "ground asked for {} times, {} tiles armed", after.asked, after.armed);
        // (the pits lie within 7 by 3 cells: with one more all round, 45)
        assert!(after.asked_cells - before.asked_cells <= 45, "{} cells asked about again", after.asked_cells - before.asked_cells);
        for _ in 0..600 {
            sim.step();
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let t = sheeted.sheets.tile([0, 0]).unwrap();
        // a pit's floor is three metres up now, and the pool has run into it
        let pit = 29 + TILE * 30;
        assert!((t.ground(pit) - 3.0).abs() < 0.01 && (t.ground(28 + TILE * 29) - 4.0).abs() < 0.01, "a pit's floor at {} m, the ground beside it at {}", t.ground(pit), t.ground(28 + TILE * 29));
        assert!(t.depth(pit) > 0.5, "{} m of water in the pit", t.depth(pit));
        assert!((sheeted.sheets.volume() - 20.0).abs() < 1e-3, "{} m3 of 20", sheeted.sheets.volume());
    }

    #[test]
    fn a_puddle_under_a_sheet_gives_nothing() {
        use voxel_engine::edit::Edited;
        // (see `water_that_was_poured_is_not_taken_for_a_lake`: the
        // puddle armed as a lake let water out for as long as it was
        // looked at)
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(super::Layers { ground: 0, water: 0 })));
        edits.edit(|l| {
            for z in 32..64 {
                for x in 32..64 {
                    l.set([x, 0, z], super::WATER);
                }
            }
        });
        let mut sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        sim.world.resource_mut::<Sheeted>().pour([20.5, 0.0, 20.5], 1.0);
        for _ in 0..600 {
            sim.step();
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let t = sheeted.sheets.tile([0, 0]).unwrap();
        assert!((0..TILE * TILE).all(|c| !t.is_held(c)), "the puddle is held as a body of the world's");
        assert!(sheeted.sheets.given == 0.0 && (sheeted.sheets.volume() - 1.0).abs() < 1e-4, "{} m3 given, {} lying", sheeted.sheets.given, sheeted.sheets.volume());
    }

    // ---- the world's bodies, held and taken ----

    #[test]
    fn a_pond_gives_what_it_has_and_falls() {
        // The lake and the pit of `a_lake_feeds_what_is_dug_beside_it`,
        // left to the rule: a body that lies wholly within its tile is
        // taken whole when the tile is armed. It fills the pit with its
        // own water, and they come to rest level with each other, lower
        // than the lake stood - by what the pit holds over what the two
        // have of surface.
        let mut s = Sheets::new(quiet());
        let n = TILE as i64;
        let (mut ground, mut fixed) = (Vec::new(), Vec::new());
        for z in 0..n {
            for x in 0..n {
                let wall = x == 0 || z == 0 || x == n - 1 || z == n - 1;
                let lake = x < 32;
                let pit = (36..48).contains(&x) && (20..44).contains(&z);
                let cut = (32..36).contains(&x) && (28..36).contains(&z);
                ground.push(if wall { 60.0 } else if lake { 25.0 } else if pit { 28.0 } else if cut { 29.5 } else { 31.0 });
                fixed.push(if lake && !wall { 30.0 } else { NONE });
            }
        }
        s.arm([0, 0], ground, fixed);
        let t = s.tile([0, 0]).unwrap();
        assert!(t.taken() && t.held_cells() == 0, "the pond is held over {} cells", t.held_cells());
        // (31 by 62 cells of a quarter of a square metre, five metres deep)
        let lake = 31.0 * 62.0 * 0.25 * 5.0;
        assert!((s.volume() - lake).abs() < 1e-2 && (s.released - lake).abs() < 1e-2, "{} m3 taken of {lake}", s.released);
        let mut worst = 0f64;
        for _ in 0..240 * 60 {
            s.step(1.0 / 60.0);
            worst = worst.max((s.volume() - s.books()).abs());
        }
        // lake 480.5 m2, pit 72 m2 two metres under it, channel 8 m2 half a metre under
        let fall = (72.0 * 2.0 + 8.0 * 0.5) / (480.5 + 72.0 + 8.0);
        let (pond, pit) = (s.surface_at(8.0, 16.0).unwrap(), s.surface_at(21.0, 16.0).unwrap());
        assert!((pond - (30.0 - fall)).abs() < 0.01 && (pit - pond).abs() < 0.01, "the pond stands at {pond} m and the pit at {pit}: {} is level", 30.0 - fall);
        assert!(worst < 2e-3 && s.given == 0.0 && (s.volume() - lake).abs() < 2e-2, "{worst} m3 off the books at the worst, {} given, {} lying of {lake}", s.given, s.volume());
        assert_eq!(s.awake(), 0);
    }

    /// The world's bodies as a sea has them: none is a pond, and none is
    /// judged as one body - each held tile by itself, by what it has
    /// given less a trickle (`SheetConfig::body_tiles`). What these
    /// tests were written of, before a body within reach was judged as
    /// one; and what a body is still that goes on beyond the tiles
    /// there may be.
    fn sea_cfg() -> SheetConfig {
        SheetConfig { soak_m_s: 0.0, pond_cells: 0, body_tiles: 0, ..SheetConfig::default() }
    }

    /// A tile of a sea: a level bed at 0 and the world's body 5 m deep
    /// over all of it.
    fn sea(s: &mut Sheets, key: [i64; 2]) {
        s.arm(key, vec![0.0; TILE * TILE], vec![5.0; TILE * TILE]);
    }

    /// Step a sea, arming the tiles it asks for (within `reach` tiles of
    /// the origin: beyond is the most there may be); the largest the
    /// volume was ever off the books.
    fn run_sea(s: &mut Sheets, seconds: f32, reach: i64) -> f64 {
        let mut worst = 0f64;
        for _ in 0..(seconds * 60.0) as usize {
            for key in s.step(1.0 / 60.0).wants {
                if key[0].abs() <= reach && key[1].abs() <= reach && !s.has(key) {
                    sea(s, key);
                }
            }
            worst = worst.max((s.volume() - s.books()).abs());
        }
        worst
    }

    /// A heap of water let fall in the middle of the tile at the origin:
    /// `high` metres at its middle, falling off over `wide`.
    fn heap(s: &mut Sheets, high: f32, wide: f64) {
        for z in 0..TILE {
            for x in 0..TILE {
                let (dx, dz) = (x as f64 + 0.5 - 32.0, z as f64 + 0.5 - 32.0);
                let h = high * (-(dx * dx + dz * dz) / (2.0 * wide * wide)).exp() as f32;
                if h > 1e-5 {
                    s.pour(x as f64 + 0.5, z as f64 + 0.5, h);
                }
            }
        }
    }

    /// How far the surface of the tile at the origin stands off 5 m, at the most.
    fn off_level(s: &Sheets) -> f32 {
        let t = s.tile([0, 0]).unwrap();
        (0..TILE * TILE).map(|c| (t.surface(c).unwrap() - 5.0).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn a_ripple_leaves_by_the_held_rim_and_takes_no_tile() {
        // One tile of a sea is taken, the eight about it held. A heap a
        // centimetre and a half high is let fall in its middle: under
        // what a held tile leaves be. It goes out as a ring, comes to
        // the held cells, and is gone - they are open water to it, not a
        // wall: a second on from when a wall would have sent it back to
        // the middle, a tenth of it is not to be found.
        let mut s = Sheets::new(sea_cfg());
        for kz in -1..=1 {
            for kx in -1..=1 {
                sea(&mut s, [kx, kz]);
            }
        }
        assert!(s.take_tile([0, 0]) && s.taken_tiles() == 1);
        heap(&mut s, 0.015, 3.0);
        let poured = s.poured;
        let mut worst = run_sea(&mut s, 3.0, 4);
        let ring = off_level(&s);
        assert!(ring > 0.001, "after 3 s the ring stands {ring} m off the level");
        // (the rim is 32 m off and a wave goes at 7 m/s: out by 4.6 s, back by 9.1)
        worst = worst.max(run_sea(&mut s, 9.0, 4));
        let left = off_level(&s);
        assert!(left < 0.0015, "at 12 s the surface is still {left} m off the level");
        assert_eq!(s.taken_tiles(), 1, "a ripple had a held tile taken");
        assert!(s.tiles().len() == 9 && worst < 1e-2, "{} tiles; {worst} m3 off the books", s.tiles().len());
        // (what was let fall has gone into the sea: taken by the held cells)
        assert!((s.taken - s.given - poured).abs() < 0.3 * poured, "{} m3 taken, {} given, {poured} let fall", s.taken, s.given);
    }

    #[test]
    fn a_great_wave_takes_the_held_tiles_it_reaches_and_they_are_given_back_when_it_has_gone() {
        // The same, and half a metre of water heaped up six metres wide:
        // a wave that stands decimetres over the level where it meets
        // the held tiles. They are taken, and those beyond them asked
        // for; it goes on as far as it is more than a held tile leaves
        // be, and no further - not the sea. When it has gone and the
        // tiles lie still at the world's level, they are held again.
        let mut s = Sheets::new(sea_cfg());
        for kz in -1..=1 {
            for kx in -1..=1 {
                sea(&mut s, [kx, kz]);
            }
        }
        assert!(s.take_tile([0, 0]));
        heap(&mut s, 0.5, 6.0);
        let mut worst = run_sea(&mut s, 10.0, 6);
        let reached = s.taken_tiles();
        assert!(reached >= 5, "ten seconds on, {reached} tiles are taken");
        let mut most = reached;
        for _ in 0..50 {
            worst = worst.max(run_sea(&mut s, 1.0, 6));
            most = most.max(s.taken_tiles());
        }
        assert!(most <= 60 && s.tiles().len() < 169, "{most} tiles taken at the most, {} armed of the 169 there may be", s.tiles().len());
        worst = worst.max(run_sea(&mut s, 240.0, 6));
        assert!(s.taken_tiles() == 0 && s.awake() == 0, "five minutes on, {} tiles are still taken and {} stepped", s.taken_tiles(), s.awake());
        // nothing lies as a sheet any more, and all of it is accounted for
        assert!(s.volume() < 1e-6 && worst < 0.05, "{} m3 lying; {worst} m3 off the books at the worst", s.volume());
        println!("a 57 m3 heap: {most} tiles taken at the most; released {:.0} m3, returned {:.0}, written off {:.2}", s.released, s.returned, s.written_off);
    }

    #[test]
    fn a_spring_over_a_lake_has_it_taken_and_raises_it_tile_by_tile() {
        // 300 m3 a second poured on the middle of a held sea. It used to
        // be refused: a held cell took nothing, and knew nothing of it.
        // Now what is poured is the body's, counted as lent to its tile:
        // the tile is taken, the water stands on it, and runs out to the
        // tiles about it, which are taken in their turn.
        let mut s = Sheets::new(sea_cfg());
        sea(&mut s, [0, 0]);
        let (mut worst, mut took) = (0f64, Vec::new());
        for second in 1..=60 {
            for _ in 0..60 {
                for z in 28..36 {
                    for x in 28..36 {
                        assert!(s.pour(x as f64 + 0.5, z as f64 + 0.5, 300.0 / 64.0 / 60.0));
                    }
                }
                worst = worst.max(run_sea(&mut s, 1.0 / 60.0, 8));
            }
            if [1, 5, 20, 60].contains(&second) {
                took.push((second, s.taken_tiles(), s.surface_at(32.5, 32.5).unwrap()));
            }
        }
        println!("a spring of 300 m3/s over a sea: (seconds, tiles taken, the surface over it) {took:?}; {:.0} m3 lying over the level of 18,000 poured", s.volume() - s.released + s.returned);
        assert!(took[0].1 == 1 && took[1].1 >= 5 && took[3].1 > took[1].1, "tiles taken: {took:?}");
        assert!(took.iter().all(|t| t.2 > 5.01), "the surface over the spring: {took:?}");
        assert!(worst < 0.5, "{worst} m3 off the books at the worst");
    }

    #[test]
    fn a_lake_whose_shore_is_cut_runs_out_to_the_cut_and_all_of_it_falls_as_one() {
        // A lake three tiles long and 4 m deep, more than is taken whole
        // (no pond: `pond_cells` 0), in a valley with walls. Its east
        // shore is cut 20 m wide down to 1.5 m under its level, into a
        // basin beyond that can hold it all. The tile at the cut is
        // taken - water is running out of it faster than a trickle -
        // then the next, then the last: the whole lake is the
        // simulation's, and falls to the cut's sill.
        let mut s = Sheets::new(sea_cfg());
        let land = |key: [i64; 2], cut: bool| {
            let (mut ground, mut fixed) = (Vec::new(), Vec::new());
            for z in 0..TILE as i64 {
                for x in 0..TILE as i64 {
                    let x = key[0] * TILE as i64 + x;
                    let shore = z < 2 || z >= 62 || x < 2;
                    let (lake, basin) = (x < 180 && !shore, x >= 183 && !shore && x < 254);
                    let notch = cut && (180..183).contains(&x) && (22..42).contains(&z);
                    ground.push(if lake { 96.0 } else if notch { 98.5 } else if basin { 60.0 } else { 104.0 });
                    fixed.push(if lake { 100.0 } else { NONE });
                }
            }
            (ground, fixed)
        };
        for k in 0..4 {
            let (g, f) = land([k, 0], false);
            s.arm([k, 0], g, f);
        }
        run(&mut s, 5.0);
        assert!(s.taken_tiles() == 0 && s.awake() == 0 && s.volume() == 0.0, "a lake nothing has touched: {} tiles taken, {} stepped", s.taken_tiles(), s.awake());
        let stood = 4.0 * (178.0 * 60.0);
        // the shore is cut
        let (g, f) = land([2, 0], true);
        s.arm([2, 0], g, f);
        let (mut worst, mut took) = (0f64, Vec::new());
        for second in 1..=900 {
            for _ in 0..60 {
                s.step(1.0 / 60.0);
                worst = worst.max((s.volume() - s.books()).abs());
            }
            if took.len() < s.taken_tiles() {
                took.push(second);
            }
        }
        assert!(took.len() == 3, "tiles taken after {took:?} s");
        let levels: Vec<f32> = [10.5, 70.5, 130.5, 170.5].iter().map(|&x| s.surface_at(x, 32.5).unwrap()).collect();
        let (lo, hi) = levels.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        println!("the lake's tiles were taken after {took:?} s; a quarter of an hour on it stands at {levels:?}, the sill at 98.5");
        // (it is running out still, more slowly the lower it stands over
        // the sill - as over any weir: 20 m of it pass some 3 m3/s with
        // 20 cm of head, a millimetre every four seconds off this lake)
        assert!(hi - lo < 0.02, "the lake stands at {levels:?} along its length");
        assert!(lo > 98.5 && hi < 98.75, "the lake stands at {levels:?}, the sill at 98.5");
        // what has left the lake lies in the basin: none made, none lost
        let basin: f64 = s.tiles().iter().map(|t| (0..TILE * TILE).filter(|&c| t.ground(c) < 70.0).map(|c| t.depth(c) as f64).sum::<f64>()).sum();
        let fell = (100.0 - lo as f64) * 178.0 * 60.0;
        assert!((basin - fell).abs() < 0.03 * fell, "{basin:.0} m3 in the basin; the lake fell by {fell:.0} m3 of its {stood:.0}");
        assert!(worst < 0.5 && s.written_off.abs() < 0.02 * 178.0 * 60.0, "{worst} m3 off the books at the worst; {} m3 written off", s.written_off);
    }

    /// A tarn on a table of rock: a bowl 30 m across, ten metres deep at
    /// its middle, with water in it to two metres under its rim; the
    /// table 40 m across, and round it a moat twenty metres deep.
    struct Tarn;
    impl Tarn {
        const MID: i64 = 1024;
        const LEVEL: i64 = 288;
        fn top(x: i64, z: i64) -> i64 {
            let r2 = (x - Self::MID).pow(2) + (z - Self::MID).pow(2);
            if r2 < 240 * 240 {
                160 + 160 * r2 / (240 * 240)
            } else if r2 < 320 * 320 || r2 >= 480 * 480 {
                320
            } else {
                -320
            }
        }
        fn at(p: [i64; 3]) -> u8 {
            let top = Self::top(p[0], p[2]);
            if p[1] < top {
                super::STONE
            } else if p[1] < Self::LEVEL && top < Self::LEVEL && top > 0 {
                super::WATER
            } else {
                0
            }
        }
    }
    impl voxel_engine::source::VoxelSource for Tarn {
        fn classify(&self, o: [i64; 3], s: i64) -> voxel_engine::source::RegionClass {
            use voxel_engine::source::RegionClass::*;
            // (by its corners and its middle: right for cubes of 16 and
            // under, which is all that is taken on trust here)
            if s > 16 {
                return if o[1] >= 320 { Empty } else if o[1] + s <= -320 { Solid(super::STONE) } else { Mixed };
            }
            let first = Self::at(o);
            for x in [o[0], o[0] + s / 2, o[0] + s - 1] {
                for z in [o[2], o[2] + s / 2, o[2] + s - 1] {
                    for y in [o[1], o[1] + s - 1] {
                        if Self::at([x, y, z]) != first {
                            return Mixed;
                        }
                    }
                }
            }
            if first == 0 { Empty } else { Solid(first) }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64i64 {
                let m = Self::at([o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell, o[2] + (i >> 4) * cell]);
                if m != 0 {
                    mask |= 1 << i;
                    mats[i as usize] = m;
                }
            }
            mask
        }
    }

    #[test]
    fn a_tarn_whose_rim_is_cut_runs_out_to_the_cut_and_comes_to_rest() {
        use voxel_engine::edit::Edited;
        // The tarn in a simulation's world, with nothing armed: nobody
        // has had cause to look at it. Then its rim is cut through, 16 m
        // wide, to two metres under the water - and the simulation is
        // told of the dig, as the application tells it. The cut is found
        // to be beside a body of the world's; its tiles are armed; the
        // tarn, small and whole within them, is taken; and it runs out
        // through the cut into the moat until it stands at the cut's
        // sill. What left it lies in the moat.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(Tarn)));
        // (Ground that drinks nothing, and smooth: over turf the last
        // decimetre runs off a sill as a film for hours - a tarn four
        // times this one's size stood 4 cm over its sill after 18
        // minutes, falling 0.7 cm in 100 s - and where the ground
        // drinks, the film it feeds is never at rest.)
        let mut sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, rough: 0.015, ..SheetConfig::default() });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        for _ in 0..60 {
            sim.step();
        }
        assert!(sim.world.resource::<Sheeted>().sheets.tiles().is_empty());
        // (a sill two metres long at the water's edge, and beyond it a
        // way cut six metres deeper out to the moat)
        let (lo, hi) = ([Tarn::MID + 192, 160, Tarn::MID - 128], [Tarn::MID + 352, 330, Tarn::MID + 127]);
        edits.edit(|l| {
            l.fill(voxel_engine::edit::Shape::Box { lo: [lo[0], 256, lo[2]], hi: [lo[0] + 31, hi[1], hi[2]] }, 0);
            l.fill(voxel_engine::edit::Shape::Box { lo: [lo[0] + 32, lo[1], lo[2]], hi }, 0);
        });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
        crate::sheet::disturbed(&sim.world, lo, hi);
        let v = crate::VOXEL_M as f64;
        let mid = Tarn::MID as f64 * v;
        let (mut worst, mut stood, mut slept) = (0f64, 0f64, None);
        for k in 0..3600 * 60 {
            sim.step();
            let sheeted = sim.world.resource::<Sheeted>();
            let s = &sheeted.sheets;
            worst = worst.max((s.volume() - s.books()).abs());
            stood = stood.max(s.released);
            if k > 600 && s.awake() == 0 {
                slept = Some(k / 60);
                break;
            }
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let s = &sheeted.sheets;
        // (a paraboloid 13.4 m from its middle to the water's edge and 8 m deep: half its cylinder)
        let whole = 0.5 * std::f64::consts::PI * 13.42 * 13.42 * 8.0;
        // (with the little its first tile gave before the rest of it had
        // been found, and it could be known for a pond: that came off it)
        let stood = stood + s.given;
        assert!((stood - whole).abs() < 0.06 * whole, "{stood:.0} m3 taken as the tarn, {whole:.0} by its shape");
        let level = s.surface_at(mid, mid).unwrap();
        // (the sill: the highest ground on the lowest way out - the bowl's
        // own floor where the cut begins, as the cells have it)
        let sill = {
            let t = s.tile([1, 0]).unwrap();
            (60..64).map(|z| (9..14).map(|x| t.ground(x + TILE * z)).fold(f32::MIN, f32::max)).fold(f32::MAX, f32::min)
        };
        println!("the tarn ({stood:.0} m3) came to rest after {slept:?} s at {level:.3} m, its sill at {sill}; {:.0} m3 lying in all, {:.1} drunk, {} tiles", s.volume(), s.soaked, s.tiles().len());
        assert!(slept.is_some(), "it is still running after an hour, at {level} m");
        assert!(level > sill && level < sill + 0.015, "the tarn stands at {level} m, its sill at {sill}");
        // what it lost is in the moat
        let moat: f64 = s.tiles().iter().map(|t| (0..TILE * TILE).filter(|&c| t.ground(c) < 0.0).map(|c| t.depth(c) as f64).sum::<f64>()).sum();
        let left: f64 = s.volume() - moat;
        assert!((moat + left + s.soaked - stood).abs() < 0.5 && moat > 0.35 * stood, "{moat:.0} m3 in the moat, {left:.0} left in the tarn, {:.1} drunk, of {stood:.0}", s.soaked);
        assert!(worst < 0.5 && s.given < 0.01 * stood && s.written_off.abs() < 0.5, "{worst} m3 off the books at the worst; {} m3 given before it was taken, {} written off", s.given, s.written_off);
    }

    // ---- what is handed to whoever draws ----

    fn shots(sim: &crate::app::Sim) -> Vec<crate::sheet::SheetShot> {
        sim.world.resource::<crate::runner::SnapshotOut>().0.sheets.clone()
    }

    #[test]
    fn a_tile_at_rest_is_shown_as_it_was_and_one_that_moves_only_when_a_cell_has_moved_an_eighth_of_a_voxel() {
        use voxel_engine::edit::Edited;
        // A pit eight metres square and a metre deep in level stone, and
        // 40 m3 of water poured into it.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(super::Layers { ground: 64, water: 0 })));
        edits.edit(|l| {
            l.fill(voxel_engine::edit::Shape::Box { lo: [448, 48, 448], hi: [575, 63, 575] }, 0);
        });
        let mut sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        sim.world.resource_mut::<Sheeted>().pour([32.0, 4.0, 32.0], 40.0);
        let (mut versions, mut ran) = (0, false);
        let mut last = 0;
        for k in 0..240 * 60 {
            sim.step();
            let shots = shots(&sim);
            if let Some(t) = shots.first() {
                versions += (t.version != last) as u32;
                last = t.version;
                ran |= t.runs;
            }
            if k > 600 && sim.world.resource::<Sheeted>().sheets.awake() == 0 {
                break;
            }
        }
        assert_eq!(sim.world.resource::<Sheeted>().sheets.awake(), 0, "the pool is still rocking");
        // (it came in as a column forty metres high, and rocked: shown
        // anew whenever a cell of it had moved an eighth of a voxel, and
        // said to be running)
        assert!(ran && versions > 5, "shown anew {versions} times");
        let rest = shots(&sim);
        assert_eq!(rest.len(), 1);
        let t = &rest[0];
        let v = crate::VOXEL_M;
        // the pool: 64 cells, 62.5 cm deep, its surface at 3.625 m - as
        // shown, to the eighth of a voxel a shot is good for; no films,
        // nothing of the world's
        let pit = 30 + TILE * 30;
        let near = 0.125 * v;
        assert!((t.deep[pit] - 0.625).abs() < near && (t.top[pit] - 3.625).abs() < near, "{} m deep, to {} m", t.deep[pit], t.top[pit]);
        assert!(t.top[0] == NONE && t.deep[0] == 0.0 && t.level.is_none() && !t.taken && !t.runs);
        // (what splashed out of the pit lies about it as a film: wet
        // stone, said to be so and not a surface to draw)
        let films: u32 = t.film.iter().map(|r| r.count_ones()).sum();
        assert!(t.held.iter().all(|&r| r == 0) && (t.film[30] >> 30) & 1 == 0 && films > 0, "{films} cells of film");
        assert!((t.span[0] - 3.625).abs() < near && t.span[1] < 4.0 + 0.5 * v, "{:?}", t.span);
        // At rest: the same shot, the same slices, step after step.
        for _ in 0..120 {
            sim.step();
        }
        let again = shots(&sim);
        assert!(again[0].version == t.version && std::sync::Arc::ptr_eq(&again[0].top, &t.top) && std::sync::Arc::ptr_eq(&again[0].deep, &t.deep));
        // A millimetre more over all of it (64 litres): it runs, it comes
        // to rest, and nothing that is drawn has changed - no new shot.
        let rain = |sim: &mut crate::app::Sim, m: f32| {
            let mut sheeted = sim.world.resource_mut::<Sheeted>();
            for z in 28..36 {
                for x in 28..36 {
                    sheeted.pour([x as f64 + 0.5, 4.0, z as f64 + 0.5], m);
                }
            }
        };
        rain(&mut sim, 0.001);
        // (it is said to be running while it runs, the same shot though
        // it is: `runs` used to say that what is drawn had changed, and
        // of this - as of a river that stands where it stood - said no)
        for _ in 0..5 {
            sim.step();
        }
        let wet = shots(&sim);
        assert!(wet[0].runs && wet[0].version == t.version, "a millimetre of rain on it: running {}, shown anew {}", wet[0].runs, wet[0].version != t.version);
        for _ in 0..40 * 60 {
            sim.step();
        }
        let more = shots(&sim);
        assert!(more[0].version == t.version && std::sync::Arc::ptr_eq(&more[0].top, &t.top) && !more[0].runs, "a millimetre was shown anew");
        // ... and at rest again nothing is so much as looked at: the
        // list handed over is the one that was
        for _ in 0..30 {
            sim.step();
            assert!(!sim.world.resource_mut::<Sheeted>().show(), "a list made anew of tiles at rest");
        }
        // Two centimetres more: a third of a voxel. Shown anew, and said to be running while it is.
        rain(&mut sim, 0.02);
        let mut ran = false;
        for _ in 0..60 * 60 {
            sim.step();
            ran |= shots(&sim)[0].runs;
        }
        let risen = shots(&sim);
        assert!(risen[0].version > t.version && ran && !risen[0].runs, "two centimetres were not shown");
        assert!((risen[0].top[pit] - 3.646).abs() < near, "shown at {} m", risen[0].top[pit]);
    }

    #[test]
    fn what_is_taken_of_the_worlds_body_is_shown_as_the_worlds_until_it_has_moved_a_voxel() {
        use voxel_engine::edit::Edited;
        // The tarn again. A spadeful is dug on the table beside it: its
        // tiles are armed and the tarn, a pond, is taken whole - the
        // simulation's now. Nothing of it has moved: there is nothing for
        // the simulation to draw, and nothing is handed over at all. The
        // world draws its water as it did.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(Tarn)));
        let mut sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, rough: 0.015, ..SheetConfig::default() });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        let dig = |sim: &mut crate::app::Sim, lo: [i64; 3], hi: [i64; 3]| {
            edits.edit(|l| {
                l.fill(voxel_engine::edit::Shape::Box { lo, hi }, 0);
            });
            sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
            crate::sheet::disturbed(&sim.world, lo, hi);
        };
        dig(&mut sim, [Tarn::MID + 250, 312, Tarn::MID - 8], [Tarn::MID + 265, 319, Tarn::MID + 7]);
        let mut most = 0;
        for _ in 0..60 {
            sim.step();
            most = most.max(sim.world.resource::<Sheeted>().sheets.taken_tiles());
            assert!(shots(&sim).is_empty(), "{} tiles handed over of a tarn that has not moved", shots(&sim).len());
        }
        assert!(most == 4 && sim.world.resource::<Sheeted>().sheets.volume() > 2000.0, "{most} tiles of the tarn taken");
        // (... and ten seconds on, lying as the world gave it, it has
        // been given back, and its tiles let go: it costs nothing)
        for _ in 0..600 {
            sim.step();
        }
        assert!(sim.world.resource::<Sheeted>().sheets.tiles().is_empty() && shots(&sim).is_empty());
        // Then its rim is cut. It falls; and when it would be drawn a
        // voxel lower its tiles are handed over as taken: the world's
        // water there is to be treated as gone, and here is where it stands.
        dig(&mut sim, [Tarn::MID + 192, 256, Tarn::MID - 128], [Tarn::MID + 352, 330, Tarn::MID + 127]);
        for _ in 0..30 * 60 {
            sim.step();
        }
        let v = crate::VOXEL_M;
        let now = shots(&sim);
        assert_eq!(now.len(), 4);
        // the tile to +x, +z of the tarn's middle, and a cell near that middle
        let t = now.iter().find(|t| t.key == [1, 1]).unwrap();
        let c = 2 + TILE * 2;
        assert!(t.taken && t.runs, "taken {}, running {}", t.taken, t.runs);
        assert!((t.held[2] >> 2) & 1 == 0 && t.top[c] < 18.0 - 0.5 * v && t.top[c] > 16.0, "its surface is shown at {} m", t.top[c]);
        // (the bowl's floor is at 10.55 m there)
        assert!((t.top[c] - t.deep[c] - 10.55).abs() < 0.15, "{} m of water to {} m", t.deep[c], t.top[c]);
        // (the table beside it is dry, and the tile is not one level all over)
        assert!(t.top[40 + TILE * 40] == NONE && t.level.is_none());
    }

    #[test]
    fn a_film_on_a_hillside_is_drunk_by_the_ground() {
        let mut s = Sheets::new(SheetConfig { cell_m: 0.5, ..SheetConfig::default() });
        land(&mut s, [0, 0], |x, z| if x == 0 || z == 0 || x == 63 || z == 63 { 70.0 } else { 20.0 });
        // (a bucketful, spread thin: over a square of cells, half a
        // centimetre deep)
        for z in 0..20 {
            for x in 0..20 {
                s.pour(11.0 + x as f64 * 0.5, 11.0 + z as f64 * 0.5, 0.005 * 0.25);
            }
        }
        run(&mut s, 60.0);
        assert!(s.volume() < 0.001, "{} m3 still lying", s.volume());
        assert!((s.taken - 0.5).abs() < 0.01, "{} m3 taken of half a cubic metre", s.taken);
        // ... and the tile, dry and still, is no longer stepped
        run(&mut s, 5.0);
        assert_eq!(s.awake(), 0);
    }

    // ---- what a review of all this found ----

    #[test]
    fn a_lake_dug_into_keeps_its_level_and_what_is_left_of_it_is_said() {
        use voxel_engine::edit::Edited;
        // A sea ten metres deep, and a ball of air twelve metres across
        // cut from its surface - what a blast leaves: the edit layer
        // takes the lake's water out with the rest. The lake's level was
        // read off what the layer had left: under the ball it "stood"
        // where the ball's cut began, four metres up at the middle - a
        // body with a bowl in it, held there for ever.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(super::Layers { ground: 0, water: 160 })));
        edits.edit(|l| l.fill_sphere([512.0, 160.0, 512.0], 96.0, 0));
        let mut voxels = crate::voxels::WorldVoxels::new(edits.clone(), super::phases());
        voxels.edits = Some(edits.clone());
        let (ground, lake) = voxels.tops(0, 0, 64, 16, 256, -128);
        for c in 0..TILE * TILE {
            assert!(ground[c].abs() < 0.01, "the bed under cell {},{} is at {} m", c % TILE, c / TILE, ground[c]);
            assert!((lake[c] - 10.0).abs() < 1e-6, "the sea stands at {} m over cell {},{}", lake[c], c % TILE, c / TILE);
        }
        // ... and what is left of it is said apart: four metres at the
        // middle of the ball, all of it away from it, between the two
        // under its rim (from five metres out to six the ball is 3.3 m
        // deep to nothing)
        let (_, lake, left) = voxels.grounds().tops_left(0, 0, [TILE, TILE], 16, 256, -128);
        let at = |x: usize, z: usize| left[x + TILE * z];
        assert!((at(32, 32) - 4.0).abs() < 0.26, "{} m left at the middle", at(32, 32));
        assert!(at(37, 32) > 7.0 && at(37, 32) < 9.0 && at(35, 32) < at(37, 32), "{} m left three metres out, {} five", at(35, 32), at(37, 32));
        assert!(at(2, 2) == lake[2 + TILE * 2] && at(40, 32) == 10.0, "{} and {} m left where nothing was cut", at(2, 2), at(40, 32));
        // (nothing is left where the bed itself is dug out, water and all)
        edits.edit(|l| l.fill(voxel_engine::edit::Shape::Box { lo: [64, -64, 64], hi: [127, 400, 127] }, 0));
        let (ground, lake, left) = voxels.grounds().tops_left(0, 0, [TILE, TILE], 16, 256, -128);
        let c = 5 + TILE * 5;
        assert!((ground[c] + 4.0).abs() < 0.01 && lake[c] == 10.0 && (left[c] - ground[c]).abs() < 1e-3, "a shaft through the sea and its bed: ground {} m, the sea at {}, {} left", ground[c], lake[c], left[c]);
    }

    #[test]
    fn a_blast_in_open_water_makes_a_wave_and_the_hole_fills() {
        use voxel_engine::edit::Edited;
        // The same ball, cut while the simulation looks on and told as
        // the application tells it. The cells under it are columns of
        // what is left; the sea round them, held at its level, is open
        // water to them: it runs in, its tiles are taken, and a minute
        // on the surface over the hole is the sea's again. (It was a
        // bowl of held cells, lower in the middle: nothing beside them
        // was a column, so nothing ran, no tile was taken, and the tile
        // was let go half a second later - the sea made no wave.)
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(super::Layers { ground: 0, water: 160 })));
        let mut sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, body_tiles: 0, ..SheetConfig::default() });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        for _ in 0..60 {
            sim.step();
        }
        assert!(sim.world.resource::<Sheeted>().sheets.tiles().is_empty());
        let (lo, hi) = edits.edit(|l| l.fill_sphere([512.0, 160.0, 512.0], 96.0, 0));
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
        crate::sheet::disturbed(&sim.world, lo, hi);
        let (mut worst, mut most, mut low) = (0f64, 0usize, f32::MAX);
        for k in 0..60 * 60 {
            sim.step();
            let sheeted = sim.world.resource::<Sheeted>();
            let s = &sheeted.sheets;
            worst = worst.max((s.volume() - s.books()).abs());
            most = most.max(s.taken_tiles());
            if let Some(h) = s.surface_at(32.5, 32.5) {
                low = low.min(h);
            }
            if k == 59 {
                assert!(s.taken_tiles() >= 1 && s.dug_tiles() == 1, "a second on, {} tiles of the sea are taken and {} dug into", s.taken_tiles(), s.dug_tiles());
                let t = s.tile([0, 0]).unwrap();
                assert!(t.is_cut(32 + TILE * 32) && !t.is_held(32 + TILE * 32) && !t.is_cut(2 + TILE * 2));
            }
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let s = &sheeted.sheets;
        let mid = s.surface_at(32.5, 32.5).unwrap();
        println!("a 6 m ball cut from a sea: its floor stood at {low:.2} m, a minute on at {mid:.3}; {most} tiles taken at the most, {} now, {} armed; {:.0} m3 given by the sea, {worst:.4} m3 off the books at the worst", s.taken_tiles(), s.tiles().len(), s.given - s.taken);
        assert!(low < 6.0, "the hole was never seen: the lowest the surface stood over it was {low} m");
        assert!((mid - 10.0).abs() < 0.02, "a minute on the surface over the hole stands at {mid} m, the sea at 10");
        assert!(worst < 0.05, "{worst} m3 off the books at the worst");
        // (the cells dug into are columns still, and are for good: the
        // world has no water there; the tile is not let go)
        let t = s.tile([0, 0]).unwrap();
        assert!(t.is_cut(32 + TILE * 32) && t.dug() && (t.depth(32 + TILE * 32) - 10.0).abs() < 0.02);
    }

    #[test]
    fn a_piece_of_a_lake_cut_off_within_its_tile_is_no_pond() {
        // A shore tile whose water is in two pieces: the lake proper
        // west of a spit of land (x < 40), and a bay east of it that is
        // shut in on every side but the north, where it joins the lake
        // through the tile beyond. The lake goes on south for fourteen
        // tiles more: far more than a pond. Looking for ponds from the shore
        // tile, the first piece is followed out into the lake until it
        // is known for more than a pond, and no further - and the second
        // was then followed only as far as the cells the first had
        // marked: it counted its own few cells and what of the tile to
        // the north the first had not come to, met no edge with nothing
        // beyond, and was taken for a pond. So were (measured on the
        // real lake's shore) 41 cells of one tile, 200 of another.
        let mut s = Sheets::new(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        for k in 1..=14 {
            sea(&mut s, [0, -k]);
        }
        // (the tile to the north: sea, with land along its far sides)
        let n = TILE;
        let north: Vec<f32> = (0..n * n).map(|c| if c % n == n - 1 || c / n == n - 1 { 9.0 } else { 0.0 }).collect();
        s.arm([0, 1], north.clone(), north.iter().map(|&g| if g > 5.0 { NONE } else { 5.0 }).collect());
        assert_eq!(s.taken_tiles(), 0);
        let shore: Vec<f32> = (0..n * n)
            .map(|c| {
                let (x, z) = (c % n, c / n);
                if x == 40 || x == n - 1 || (z == 0 && x >= 40) { 9.0 } else { 0.0 }
            })
            .collect();
        s.arm([0, 0], shore.clone(), shore.iter().map(|&g| if g > 5.0 { NONE } else { 5.0 }).collect());
        let (here, there) = (s.tile([0, 0]).unwrap(), s.tile([0, 1]).unwrap());
        assert!(
            s.taken_tiles() == 0 && s.released == 0.0,
            "{} tiles taken for a pond's: {} cells of the shore tile's {} and {} of the {} to the north, {:.0} m3",
            s.taken_tiles(), here.body_cells() - here.held_cells(), here.body_cells(), there.body_cells() - there.held_cells(), there.body_cells(), s.released
        );
    }

    #[test]
    fn a_pond_that_comes_to_its_tiles_edge_and_no_further_is_taken_when_the_tile_beyond_has_come() {
        // A pond whose water reaches the last column of its tile, with
        // dry land beyond. It may go on there, so the tile beyond is
        // asked for, and the pond looked at again when that comes - but
        // it was looked at only from a tile that itself had held cells:
        // the land came, and the pond stayed held, a spring without end
        // to anything dug beside it.
        let mut s = Sheets::new(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        let n = TILE;
        let ground: Vec<f32> = (0..n * n).map(|c| if (40..n).contains(&(c % n)) && (20..40).contains(&(c / n)) { 0.0 } else { 9.0 }).collect();
        s.arm([0, 0], ground.clone(), ground.iter().map(|&g| if g > 5.0 { NONE } else { 5.0 }).collect());
        assert_eq!(s.taken_tiles(), 0, "it may go on east: not yet known for a pond");
        let wants = s.step(1.0 / 60.0).wants;
        assert_eq!(wants, vec![[1, 0]], "the tile beyond is asked for");
        land(&mut s, [1, 0], |_, _| 9.0);
        assert!(s.taken_tiles() == 1 && s.tile([0, 0]).unwrap().held_cells() == 0, "the land beyond has come, and the pond is held still over {} cells", s.tile([0, 0]).unwrap().held_cells());
        assert!((s.volume() - 24.0 * 20.0 * 5.0).abs() < 1e-3 && (s.volume() - s.books()).abs() < 1e-6);
    }

    #[test]
    fn what_is_left_held_of_a_lake_that_has_been_taken_is_taken_too() {
        // A lake in one tile, shut in by its shores but for a gap in the
        // east one three cells wide, where it goes on into the next tile
        // as a shelf of three cells 20 cm deep. The lake's tile is taken
        // (a sea's rule: tile by tile), and stands 5 cm low. The shelf
        // was left held: under what a tile is taken for, too shallow to
        // strain, it gave 0.1 m3/s to the lake for ever - a spring, and
        // the lake's tiles stepped for as long as anyone looked (`voxel
        // --lake-test 420 --dig 30`: 213 of 237 tiles at 420 s).
        let mut s = Sheets::new(sea_cfg());
        let n = TILE;
        let gap = |z: usize| (30..33).contains(&z);
        let lake: Vec<f32> = (0..n * n)
            .map(|c| {
                let (x, z) = (c % n, c / n);
                if x == 0 || z == 0 || z == n - 1 || (x == n - 1 && !gap(z)) { 9.0 } else { 0.0 }
            })
            .collect();
        let shelf: Vec<f32> = (0..n * n).map(|c| if c % n == 0 && gap(c / n) { 4.8 } else { 9.0 }).collect();
        let over = |g: &[f32]| g.iter().map(|&g| if g > 5.0 { NONE } else { 5.0 }).collect::<Vec<f32>>();
        s.arm([0, 0], lake.clone(), over(&lake));
        s.arm([1, 0], shelf.clone(), over(&shelf));
        assert!(s.tile([1, 0]).unwrap().held_cells() == 3 && s.taken_tiles() == 0);
        assert!(s.take_tile([0, 0]));
        // (five centimetres off all of it, as if it had run out somewhere)
        for c in (0..n * n).filter(|&c| lake[c] < 5.0) {
            s.pour((c % n) as f64 + 0.5, (c / n) as f64 + 0.5, -0.05);
        }
        let (mut worst, mut slept) = (0f64, None);
        for k in 0..180 * 60 {
            s.step(1.0 / 60.0);
            worst = worst.max((s.volume() - s.books()).abs());
            if s.awake() == 0 {
                slept = Some(k / 60);
                break;
            }
        }
        let held: u32 = s.tiles().iter().map(|t| t.held_cells()).sum();
        println!("what was left held of a lake taken: {held} cells held, asleep after {slept:?} s, {:.3} m3 given", s.given);
        assert!(held == 0 && slept.is_some(), "three minutes on {held} cells are held still, and {} tiles stepped; {:.2} m3 given", s.awake(), s.given);
        assert!(s.given < 0.05 && worst < 1e-3, "{} m3 given by what was left held; {worst} m3 off the books", s.given);
        let level = s.surface_at(32.5, 32.5).unwrap();
        assert!((level - 4.95).abs() < 0.002, "the lake stands at {level} m");
    }

    /// A tile of a lake `n` tiles square - its bed at 96 m, its level
    /// 100, land at 104 round it - or of the tile of land east of its
    /// first row, which has a pit in it `wide` cells square, down to
    /// `floor`. `cut`: a way through the shore from the lake to the
    /// pit, (how high its sill, how many cells wide).
    fn lake_tile(n: i64, key: [i64; 2], wide: i64, floor: f32, cut: Option<(f32, i64)>) -> (Vec<f32>, Vec<f32>) {
        let t = TILE as i64;
        let (mut ground, mut fixed) = (Vec::new(), Vec::new());
        for z in 0..t {
            for x in 0..t {
                let (gx, gz) = (key[0] * t + x, key[1] * t + z);
                let lake = gx > 0 && gz > 0 && gx < n * t - 1 && gz < n * t - 1;
                let pit = gx >= n * t + 4 && gx < n * t + 4 + wide && gz >= 32 - wide / 2 && gz < 32 + (wide + 1) / 2;
                let way = cut.is_some_and(|(_, gap)| gx >= n * t - 1 && gx < n * t + 4 && gz >= 30 && gz < 30 + gap);
                ground.push(if lake { 96.0 } else if pit { floor } else if way { cut.unwrap().0 } else { 104.0 });
                fixed.push(if lake { 100.0 } else { NONE });
            }
        }
        (ground, fixed)
    }

    /// The lake and its pit ([`lake_tile`]) armed, lying still; then the
    /// shore cut. Stepped for `seconds`. Returns the most tiles of it
    /// that were taken at once, and the furthest the volume was off the
    /// books.
    fn cut_lake(s: &mut Sheets, n: i64, wide: i64, floor: f32, cut: (f32, i64), seconds: u32) -> (usize, f64) {
        for kz in 0..n {
            for kx in 0..n {
                let (g, f) = lake_tile(n, [kx, kz], wide, floor, None);
                s.arm([kx, kz], g, f);
            }
        }
        let (g, f) = lake_tile(n, [n, 0], wide, floor, None);
        s.arm([n, 0], g, f);
        run(s, 3.0);
        assert!(s.taken_tiles() == 0 && s.awake() == 0 && s.volume() == 0.0, "a lake nothing has touched: {} tiles taken, {} stepped", s.taken_tiles(), s.awake());
        for kx in [n - 1, n] {
            let (g, f) = lake_tile(n, [kx, 0], wide, floor, Some(cut));
            s.arm([kx, 0], g, f);
        }
        let (mut most, mut worst) = (0, 0f64);
        for _ in 0..seconds * 60 {
            s.step(1.0 / 60.0);
            most = most.max(s.taken_tiles());
            worst = worst.max((s.volume() - s.books()).abs());
        }
        (most, worst)
    }

    #[test]
    fn a_crater_at_its_shore_takes_none_of_a_lake_but_what_the_wave_reaches() {
        // A lake seven tiles square, four metres deep: 198,916 cells.
        // Its shore is cut six metres wide into a pit that holds 1,500
        // m3 - three quarters of a centimetre of the lake. The lake is
        // one body, all of it here: it is a reservoir to the pit until
        // it has given two centimetres of itself, which it never does.
        // Only the tiles the inrush strains are taken, and they are
        // given back when it is over.
        let whole = SheetConfig { soak_m_s: 0.0, pond_cells: 0, ..SheetConfig::default() };
        let mut s = Sheets::new(whole);
        let (most, worst) = cut_lake(&mut s, 7, 20, 96.25, (98.5, 6), 300);
        let pit = s.surface_at(7.0 * 64.0 + 14.5, 32.5).unwrap();
        println!("a 1,500 m3 pit at the shore of a lake of 49 tiles, judged as one body: {most} tiles taken at the most, {} at the end, {} stepped; {:.0} m3 given by the lake, the pit at {pit:.3} m; {worst:.4} m3 off the books at the worst", s.taken_tiles(), s.awake(), s.given - s.taken);
        assert!(most >= 1 && most <= 8, "{most} tiles of the lake taken at the most");
        assert!(s.taken_tiles() == 0 && s.awake() == 0, "five minutes on, {} tiles are taken still and {} stepped", s.taken_tiles(), s.awake());
        assert!((pit - 100.0).abs() < 0.01 && worst < 0.05, "the pit stands at {pit} m; {worst} m3 off the books");
        // (what lies in the pit and the way to it is what the lake gave,
        // less the little its tiles stood off the level by when they
        // were given back)
        // (the pit's 1,500 m3 and the 45 of the way to it. The lake gave
        // a little more: what the tiles that were taken had paid of it
        // themselves, made up to them before they were given back)
        assert!((s.volume() - 1545.0).abs() < 2.0 && s.given - s.taken >= s.volume() && s.given - s.taken < 1600.0, "{} m3 lying, {} given net, {} written off", s.volume(), s.given - s.taken, s.written_off);
        // Judged tile by tile, as a sea is, each tile that has passed a
        // tile's two centimetres on to the pit is taken in its turn: the
        // same pit has many times the tiles taken, and they are refilled
        // by what is still held at a trickle a tile (the review's
        // measurement on the real lake: 113 tiles for the viewer's X,
        // seven minutes to rest).
        let mut sea = Sheets::new(SheetConfig { body_tiles: 0, ..whole });
        let (as_sea, _) = cut_lake(&mut sea, 7, 20, 96.25, (98.5, 6), 300);
        println!("... and judged tile by tile: {as_sea} tiles taken at the most, {} at the end, {} stepped", sea.taken_tiles(), sea.awake());
        assert!(as_sea > 2 * most, "{as_sea} tiles taken tile by tile, {most} as one body");
    }

    #[test]
    fn a_lake_that_has_lost_two_centimetres_of_itself_is_taken_whole_however_slowly_it_went() {
        // A lake two tiles square (15,876 cells), and a notch in its
        // shore six cells wide and 20 cm deep, into a pit that never
        // fills: some tenths of a cubic metre a second - under the
        // trickle a held tile forgets in a sea, and too shallow to
        // strain. Judged
        // tile by tile such a lake gave for ever and never fell. Judged
        // as one body nothing is forgotten: when it has given two
        // centimetres of all its cells (317.5 m3) all of it is taken at
        // once, two centimetres lower, and falls from there as water does.
        let whole = SheetConfig { soak_m_s: 0.0, pond_cells: 0, ..SheetConfig::default() };
        let mut s = Sheets::new(whole);
        let (most, _) = cut_lake(&mut s, 2, 50, 40.0, (99.8, 6), 120);
        let rate = (s.given - s.taken) / 120.0;
        assert!(most == 0 && s.surface_at(64.5, 64.5) == Some(100.0) && rate > 0.1 && rate < 1.0, "two minutes on, {most} tiles have been taken; it gives {rate} m3/s");
        let (mut worst, mut took, mut at_once) = (0f64, None, 0);
        for k in 0..2280 * 60 {
            s.step(1.0 / 60.0);
            worst = worst.max((s.volume() - s.books()).abs());
            if took.is_none() && s.taken_tiles() > 0 {
                (took, at_once) = (Some(120 + k / 60), s.taken_tiles());
                let held: u32 = s.tiles().iter().map(|t| t.held_cells()).sum();
                // (what it had given came off it, to the litre: nothing
                // was made by the taking)
                let level = s.surface_at(64.5, 64.5).unwrap();
                assert!(held == 0 && (level - 99.98).abs() < 1e-3, "taken with {held} cells held still, standing at {level} m");
                assert!(s.written_off.abs() < 0.5 && (s.given - s.taken - 317.5).abs() < 2.0, "{} m3 given by then, {} written off", s.given - s.taken, s.written_off);
            }
        }
        let level = s.surface_at(64.5, 64.5).unwrap();
        println!("a lake of four tiles losing {rate:.2} m3/s: taken whole ({at_once} tiles at once) after {took:?} s; at 40 minutes it stands at {level:.3} m; {worst:.4} m3 off the books at the worst");
        assert!(at_once == 4 && took.is_some_and(|t| t > 300 && t < 2300), "taken after {took:?} s, {at_once} tiles at once");
        assert!(level < 99.98 && level > 99.8 && worst < 0.05, "it stands at {level} m; {worst} m3 off the books");
        // ... and as a sea: never, and it stands where it stood
        let mut sea = Sheets::new(SheetConfig { body_tiles: 0, ..whole });
        let (most, _) = cut_lake(&mut sea, 2, 50, 40.0, (99.8, 6), 2400);
        println!("... and judged tile by tile: {most} tiles taken in 40 minutes, {:.0} m3 given, the lake at {:?} m", sea.given - sea.taken, sea.surface_at(64.5, 64.5));
        assert!(most == 0 && sea.surface_at(64.5, 64.5) == Some(100.0) && sea.given - sea.taken > 400.0, "as a sea: {most} tiles taken, {} m3 given", sea.given - sea.taken);
    }

    #[test]
    fn a_body_that_cannot_be_had_whole_is_judged_tile_by_tile() {
        // The spring over a sea again, with no more than seven tiles by
        // seven to be had (the most there may be, say). The body is
        // asked for, tile after tile, while it has not been found
        // whole; when no tile has come for it for ten seconds it is a
        // sea, and its tiles are taken one by one as they are filled.
        let mut s = Sheets::new(SheetConfig { soak_m_s: 0.0, pond_cells: 0, ..SheetConfig::default() });
        sea(&mut s, [0, 0]);
        let mut took = Vec::new();
        for second in 1..=30 {
            for _ in 0..60 {
                for z in 28..36 {
                    for x in 28..36 {
                        assert!(s.pour(x as f64 + 0.5, z as f64 + 0.5, 300.0 / 64.0 / 60.0));
                    }
                }
                run_sea(&mut s, 1.0 / 60.0, 3);
            }
            took.push((second, s.tiles().len(), s.taken_tiles()));
        }
        assert!(took[2] == (3, 49, 0) && took[8].2 == 0, "three seconds on, and nine (tiles, taken): {took:?}");
        assert!(took[14].2 >= 1 && took[29].2 > took[14].2, "(seconds, tiles, taken): {took:?}");
    }

    #[test]
    fn a_pond_that_has_run_out_is_not_made_again_and_is_said_to_be_gone() {
        use voxel_engine::edit::Edited;
        // The tarn, and a trench cut from its middle out to the moat,
        // down under its floor: all of it runs out. What is left of it
        // is its bed, wet at the most - and its tiles are the only word
        // there is that the world's water is gone from there. Let go
        // (a tile nothing lies on used to be), they would be armed again
        // from the world at the next touch, the tarn full as the world
        // has it: made again. And not handed over, whoever draws the
        // world draws the world's water over the dry bed.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(Tarn)));
        let mut sim = world(edits.clone(), SheetConfig { rough: 0.015, ..SheetConfig::default() });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        let dig = |sim: &mut crate::app::Sim, lo: [i64; 3], hi: [i64; 3]| {
            edits.edit(|l| {
                l.fill(voxel_engine::edit::Shape::Box { lo, hi }, 0);
            });
            sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
            crate::sheet::disturbed(&sim.world, lo, hi);
        };
        dig(&mut sim, [Tarn::MID - 32, 144, Tarn::MID - 64], [Tarn::MID + 352, 330, Tarn::MID + 63]);
        let mut stood = 0f64;
        for _ in 0..600 * 60 {
            sim.step();
            stood = stood.max(sim.world.resource::<Sheeted>().sheets.released);
        }
        let v = crate::VOXEL_M;
        let mid = Tarn::MID as f64 * v as f64;
        {
            let sheeted = sim.world.resource::<Sheeted>();
            let s = &sheeted.sheets;
            let moat: f64 = s.tiles().iter().map(|t| (0..TILE * TILE).filter(|&c| t.ground(c) < 0.0).map(|c| t.depth(c) as f64).sum::<f64>()).sum();
            let left = s.volume() - moat;
            println!("the tarn ({stood:.0} m3) cut to its floor: ten minutes on {moat:.0} m3 in the moat, {left:.1} m3 left on its bed, {} tiles ({} taken, {} stepped)", s.tiles().len(), s.tiles().iter().filter(|t| t.taken()).count(), s.awake());
            assert!(stood > 1500.0 && left < 0.02 * stood, "{left} m3 of {stood} left in the tarn");
            // its four tiles are there still, and taken
            for key in [[0, 0], [1, 0], [0, 1], [1, 1]] {
                assert!(s.tile(key).is_some_and(|t| t.taken()), "the tarn's tile {key:?} is {}", if s.has(key) { "held" } else { "gone" });
            }
        }
        // they are handed over as taken: the world's water there is to
        // be treated as gone - and where the bed is bare, no surface
        let now = shots(&sim);
        for key in [[0, 0], [1, 0], [0, 1], [1, 1]] {
            let t = now.iter().find(|t| t.key == key).unwrap_or_else(|| panic!("the tarn's tile {key:?} is not handed over"));
            assert!(t.taken && t.held.iter().all(|&r| r == 0), "tile {key:?}: taken {}", t.taken);
        }
        // (a cell up the bowl's side, four metres from its middle: its
        // bed is 71 cm over the floor, and under 7.3 m of the world's water)
        let t = now.iter().find(|t| t.key == [1, 1]).unwrap();
        let c = 4 + TILE * 2;
        assert!(t.top[c] == NONE || (t.film[2] >> 4) & 1 != 0, "the bed is shown under {} m of water to {} m", t.deep[c], t.top[c]);
        // A spadeful dug on the table beside it: nothing of the tarn is
        // made again.
        let before = sim.world.resource::<Sheeted>().sheets.released;
        dig(&mut sim, [Tarn::MID - 265, 312, Tarn::MID - 8], [Tarn::MID - 250, 319, Tarn::MID + 7]);
        for _ in 0..600 {
            sim.step();
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let s = &sheeted.sheets;
        assert!(s.released - before < 0.5, "{} m3 of the tarn made again by a dig beside it", s.released - before);
        assert!(s.surface_at(mid + 4.5, mid + 2.5).is_none_or(|h| h < 12.0), "the tarn stands again, at {:?} m", s.surface_at(mid + 4.5, mid + 2.5));
    }

    #[test]
    fn who_is_beside_whom_is_kept_as_tiles_come_and_go() {
        // (It was found again over all the tiles for each that came or
        // went; now only the tile, those beside it, and the tile moved
        // into the place of one that went are touched.)
        let mut s = Sheets::new(quiet());
        let mut seed = 12345u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) as i64
        };
        let (mut came, mut went) = (0, 0);
        for _ in 0..3000 {
            let key = [next() % 7, next() % 7];
            if !s.has(key) {
                land(&mut s, key, |_, _| 0.0);
                came += 1;
            } else if next() % 2 == 0 {
                s.drop_tile(key);
                went += 1;
            }
            assert!(s.beside_is_right(), "after {came} tiles came and {went} went");
        }
        assert!(came > 100 && went > 100);
        // ... and liquid still goes from a tile to the one beside it
        for key in [[20, 0], [21, 0]] {
            land(&mut s, key, |x, _| 30.0 - x as f32 * 0.02);
        }
        s.pour(20.0 * 32.0 + 30.0, 16.0, 5.0);
        run(&mut s, 30.0);
        assert!(s.tile([21, 0]).unwrap().wet > 0 && (s.volume() - 5.0).abs() < 1e-3);
    }

    #[test]
    fn where_no_more_tiles_may_be_kept_the_rim_of_what_is_taken_is_not_given_up() {
        // One tile of a sea taken, the four about it held and asleep,
        // and no more than five tiles to be kept. Then liquid is poured
        // far off, where no tile is. The furthest idle tile used to be
        // given up for it - a tile of the rim: dry, asleep, and the only
        // thing between the taken water and nothing.
        let cfg = SheetConfig { hold_after_s: f32::INFINITY, ..sea_cfg() };
        let mut sim = world(std::sync::Arc::new(super::Layers { ground: 0, water: 160 }), cfg);
        let ring = [[1, 0], [-1, 0], [0, 1], [0, -1]];
        {
            let mut sheeted = sim.world.resource_mut::<Sheeted>();
            for key in ring.iter().chain(&[[0, 0]]) {
                sheeted.sheets.arm(*key, vec![0.0; TILE * TILE], vec![10.0; TILE * TILE]);
            }
            assert!(sheeted.sheets.take_tile([0, 0]));
            sheeted.most_tiles = 5;
        }
        for _ in 0..300 {
            sim.step();
        }
        {
            let sheeted = sim.world.resource::<Sheeted>();
            assert!(sheeted.sheets.tiles().len() == 5 && sheeted.sheets.awake() == 0 && sheeted.sheets.taken_tiles() == 1);
        }
        sim.world.resource_mut::<Sheeted>().pour([700.0, 10.0, 32.0], 1.0);
        for _ in 0..120 {
            sim.step();
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let gone: Vec<_> = ring.iter().filter(|k| !sheeted.sheets.has(**k)).collect();
        assert!(gone.is_empty(), "given up for a tile far off: {gone:?} of the rim");
        // (and it is said that there was no room)
        assert!(sheeted.stats.walled > 0 && !sheeted.sheets.has([10, 0]) && sheeted.stats.dropped == 0, "{:?}", sheeted.stats);
    }

    /// Land eleven metres up west of voxel `shore` along x, and east of
    /// it a sea ten metres deep on a bed at 0. (At 1024 the shore runs
    /// along a tile's edge.)
    struct Cliff {
        shore: i64,
    }
    impl Cliff {
        fn at(&self, p: [i64; 3]) -> u8 {
            let top = if p[0] < self.shore { 176 } else { 0 };
            if p[1] < top {
                super::STONE
            } else if p[1] < 160 && top < 160 {
                super::WATER
            } else {
                0
            }
        }
    }
    impl voxel_engine::source::VoxelSource for Cliff {
        fn classify(&self, o: [i64; 3], s: i64) -> voxel_engine::source::RegionClass {
            use voxel_engine::source::RegionClass::*;
            let (lo, hi) = (o[1], o[1] + s);
            if o[0] + s <= self.shore {
                if hi <= 176 { Solid(super::STONE) } else if lo >= 176 { Empty } else { Mixed }
            } else if o[0] >= self.shore {
                if hi <= 0 { Solid(super::STONE) } else if lo >= 160 { Empty } else if lo >= 0 && hi <= 160 { Solid(super::WATER) } else { Mixed }
            } else {
                Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64i64 {
                let m = self.at([o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell, o[2] + (i >> 4) * cell]);
                if m != 0 {
                    mask |= 1 << i;
                    mats[i as usize] = m;
                }
            }
            mask
        }
    }

    #[test]
    fn a_pit_dug_at_a_tiles_edge_finds_the_lake_that_begins_in_the_next() {
        use voxel_engine::edit::Edited;
        // A pit dug in the land up to its tile's last column, five
        // metres under the sea that begins in the next tile's first.
        // Whether the world has liquid beside a change is asked of the
        // cells about it - and they stopped at the tile's edge: no
        // liquid was found, the pit's tile was not armed, and the sea's
        // tile, all held and nothing beside it to run into, was let go.
        // The pit stayed dry against the sea.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(Cliff { shore: 1024 })));
        let mut sim = world(edits.clone(), sea_cfg());
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        for _ in 0..60 {
            sim.step();
        }
        let (lo, hi) = ([992, 80, 480], [1023, 200, 527]);
        edits.edit(|l| {
            l.fill(voxel_engine::edit::Shape::Box { lo, hi }, 0);
        });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
        crate::sheet::disturbed(&sim.world, lo, hi);
        for _ in 0..20 * 60 {
            sim.step();
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let s = &sheeted.sheets;
        let pit = s.surface_at(63.5, 31.5);
        assert!(pit.is_some_and(|h| (h - 10.0).abs() < 0.05), "twenty seconds on the pit's water stands at {pit:?} m, the sea beside it at 10 ({} tiles armed)", s.tiles().len());
        assert!((s.volume() - s.books()).abs() < 1e-3);
    }

    /// Level stone four metres up - and whoever asks about the column
    /// of it between 40 and 44 m along x and 28 and 32 m along z waits
    /// while the gate is shut.
    struct Stall {
        gate: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    }
    impl Stall {
        fn wait(&self, o: [i64; 3]) {
            if (640..704).contains(&o[0]) && (448..512).contains(&o[2]) {
                let mut open = self.gate.0.lock().unwrap();
                while !*open {
                    open = self.gate.1.wait(open).unwrap();
                }
            }
        }
    }
    impl voxel_engine::source::VoxelSource for Stall {
        fn classify(&self, o: [i64; 3], s: i64) -> voxel_engine::source::RegionClass {
            self.wait(o);
            super::Layers { ground: 64, water: 0 }.classify(o, s)
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], n: &mut [f32; 3]) -> u64 {
            self.wait(o);
            super::Layers { ground: 64, water: 0 }.sample_block(o, cell, mats, n)
        }
    }

    #[test]
    fn ground_asked_for_later_is_not_overlaid_by_ground_asked_for_before_it() {
        use voxel_engine::edit::Edited;
        // Stepped by the clock, ground is taken in as it comes. Two
        // pits are dug in one step, one of them where the world is slow
        // to answer; a step later the other is dug deeper. The second
        // asking, a few cells, is back at once; the first, which read
        // the first pit before it was deepened, comes back when the
        // world lets it - and used to be laid over the second: the pit
        // a metre shallower than it had been dug, until something else
        // disturbed it.
        let gate = std::sync::Arc::new((std::sync::Mutex::new(true), std::sync::Condvar::new()));
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(Stall { gate: gate.clone() })));
        let mut sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        sim.world.insert_resource(crate::runner::RealTime);
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        sim.world.resource_mut::<Sheeted>().pour([20.5, 4.0, 20.5], 5.0);
        let pause = |ms: u64| std::thread::sleep(std::time::Duration::from_millis(ms));
        for _ in 0..2000 {
            sim.step();
            if sim.world.resource::<Sheeted>().sheets.volume() > 4.9 {
                break;
            }
            pause(1);
        }
        assert!(sim.world.resource::<Sheeted>().sheets.has([0, 0]));
        let dig = |sim: &mut crate::app::Sim, lo: [i64; 3], hi: [i64; 3]| {
            edits.edit(|l| {
                l.fill(voxel_engine::edit::Shape::Box { lo, hi }, 0);
            });
            sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
            crate::sheet::disturbed(&sim.world, lo, hi);
        };
        // the gate is shut; two pits a metre deep, the second in the slow column
        *gate.0.lock().unwrap() = false;
        dig(&mut sim, [480, 48, 480], [495, 63, 495]);
        dig(&mut sim, [672, 48, 480], [687, 63, 495]);
        sim.step();
        pause(200);
        // the first pit, a metre deeper
        dig(&mut sim, [480, 32, 480], [495, 47, 495]);
        for _ in 0..40 {
            sim.step();
            pause(5);
        }
        // (were anything to wait for ever, the test would: the gate opens)
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        for _ in 0..2000 {
            sim.step();
            pause(1);
            if sim.world.resource::<Sheeted>().sheets.tile([0, 0]).unwrap().ground(42 + TILE * 30) < 3.5 {
                break;
            }
        }
        for _ in 0..10 {
            sim.step();
            pause(1);
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let t = sheeted.sheets.tile([0, 0]).unwrap();
        assert!((t.ground(42 + TILE * 30) - 3.0).abs() < 0.01, "the pit where the world was slow: its floor at {} m", t.ground(42 + TILE * 30));
        assert!((t.ground(30 + TILE * 30) - 2.0).abs() < 0.01, "the pit dug two metres deep has its floor at {} m", t.ground(30 + TILE * 30));
    }

    #[test]
    fn ground_dug_from_under_the_worlds_water_is_shown_as_deeper() {
        use voxel_engine::edit::Edited;
        // A tile with land in its west half and the sea in its east, and
        // a pool lying still in a pit on the land, so that there is a
        // shot of the tile. Then the sea's bed is dug two metres deeper
        // under one cell, from below: the water over it is the world's
        // still, held at its level - its surface has not moved, and so
        // the shot was not made anew: the depth it gave was two metres
        // short.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(Cliff { shore: 1536 })));
        let mut sim = world(edits.clone(), sea_cfg());
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        let dig = |sim: &mut crate::app::Sim, lo: [i64; 3], hi: [i64; 3]| {
            edits.edit(|l| {
                l.fill(voxel_engine::edit::Shape::Box { lo, hi }, 0);
            });
            sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
            crate::sheet::disturbed(&sim.world, lo, hi);
        };
        // (a pit two metres square and one deep, half a metre of water
        // let down into each of its cells: nothing splashes, nothing creeps)
        dig(&mut sim, [1024 + 96, 160, 480], [1024 + 127, 175, 511]);
        for (x, z) in [(70.5, 30.5), (71.5, 30.5), (70.5, 31.5), (71.5, 31.5)] {
            sim.world.resource_mut::<Sheeted>().pour([x, 11.0, z], 0.5);
        }
        for _ in 0..10 * 60 {
            sim.step();
        }
        let before = shots(&sim);
        let c = 40 + TILE * 30;
        let t = before.iter().find(|t| t.key == [1, 0]).expect("the tile is handed over");
        assert!(sim.world.resource::<Sheeted>().sheets.awake() == 0 && (t.top[6 + TILE * 30] - 10.5).abs() < 1e-3, "the pool stands at {} m", t.top[6 + TILE * 30]);
        assert!((t.held[30] >> 40) & 1 != 0 && t.top[c] == 10.0 && (t.deep[c] - 10.0).abs() < 1e-3 && !t.taken, "the sea over the cell: to {} m, {} m deep", t.top[c], t.deep[c]);
        dig(&mut sim, [1024 + 640, -32, 480], [1024 + 655, -1, 495]);
        for _ in 0..120 {
            sim.step();
        }
        let after = shots(&sim);
        let now = after.iter().find(|t| t.key == [1, 0]).unwrap();
        assert!((now.held[30] >> 40) & 1 != 0 && now.top[c] == 10.0, "the cell is the world's still, to {} m", now.top[c]);
        assert!(now.version != t.version && (now.deep[c] - 12.0).abs() < 1e-3, "two metres dug from under it: shown anew {}, {} m deep", now.version != t.version, now.deep[c]);
    }

    #[test]
    fn a_pond_baled_dry_is_kept_and_said_to_be_gone() {
        use voxel_engine::edit::Edited;
        // The tarn, taken whole because a spadeful was dug beside it,
        // and then baled out to the last drop (no sheet runs so dry by
        // itself: a film is left on the bed - but a tile may come to
        // have nothing on it). Its tiles used to be let go for dry ones,
        // and the next spadeful armed them again from the world: the
        // tarn full, made again. And they were handed to nobody: the
        // world's water was drawn over the dry bed.
        let edits = std::sync::Arc::new(Edited::new(std::sync::Arc::new(Tarn)));
        let mut sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
        sim.world.resource_mut::<crate::voxels::WorldVoxels>().edits = Some(edits.clone());
        let dig = |sim: &mut crate::app::Sim, lo: [i64; 3], hi: [i64; 3]| {
            edits.edit(|l| {
                l.fill(voxel_engine::edit::Shape::Box { lo, hi }, 0);
            });
            sim.world.resource_mut::<crate::voxels::WorldVoxels>().forget(lo, hi);
            crate::sheet::disturbed(&sim.world, lo, hi);
        };
        dig(&mut sim, [Tarn::MID + 250, 312, Tarn::MID - 8], [Tarn::MID + 265, 319, Tarn::MID + 7]);
        for _ in 0..600 {
            sim.step();
            if sim.world.resource::<Sheeted>().sheets.taken_tiles() == 4 {
                break;
            }
        }
        let stood = {
            let mut sheeted = sim.world.resource_mut::<Sheeted>();
            assert_eq!(sheeted.sheets.taken_tiles(), 4);
            let stood = sheeted.sheets.volume();
            let wet: Vec<(f64, f64, f32)> = sheeted
                .sheets
                .tiles()
                .iter()
                .flat_map(|t| (0..TILE * TILE).filter(|&c| t.depth(c) > 0.0).map(|c| ((t.key[0] * 64) as f64 + (c % TILE) as f64 + 0.5, (t.key[1] * 64) as f64 + (c / TILE) as f64 + 0.5, t.depth(c))))
                .collect();
            for (x, z, d) in wet {
                sheeted.sheets.pour(x, z, -d);
            }
            assert!(stood > 2000.0 && sheeted.sheets.volume() == 0.0, "{stood} m3 stood in it, {} left", sheeted.sheets.volume());
            stood
        };
        for _ in 0..20 * 60 {
            sim.step();
        }
        {
            let sheeted = sim.world.resource::<Sheeted>();
            let s = &sheeted.sheets;
            for key in [[0, 0], [1, 0], [0, 1], [1, 1]] {
                assert!(s.tile(key).is_some_and(|t| t.taken() && t.wet == 0), "the tarn's tile {key:?} is {}", if s.has(key) { "held, or wet" } else { "gone" });
            }
        }
        // handed over as taken, with no surface anywhere
        let now = shots(&sim);
        assert_eq!(now.len(), 4, "{} tiles handed over", now.len());
        for t in &now {
            assert!(t.taken && t.top.iter().all(|&h| h == NONE) && t.span == [NONE, NONE] && t.level.is_none() && !t.runs, "tile {:?}: taken {}, span {:?}", t.key, t.taken, t.span);
        }
        // another spadeful beside it makes none of it again
        let before = sim.world.resource::<Sheeted>().sheets.released;
        dig(&mut sim, [Tarn::MID - 265, 312, Tarn::MID - 8], [Tarn::MID - 250, 319, Tarn::MID + 7]);
        for _ in 0..600 {
            sim.step();
        }
        let sheeted = sim.world.resource::<Sheeted>();
        let s = &sheeted.sheets;
        assert!(s.released - before < 0.5 && s.volume() < 0.5, "{} m3 of the tarn's {stood:.0} made again by a dig beside it; {} lying", s.released - before, s.volume());
    }

    #[test]
    fn a_shelf_of_a_lake_that_stands_low_is_not_held_again() {
        // The lake of `what_is_left_held_of_a_lake...` again, taken and
        // standing 5 cm low, but its shelf in the next tile only a
        // centimetre and a half deep. Whether a taken tile lies as the
        // world gave it is not asked of its shallows (a film creeps on a
        // shelf long after everything is asleep) - so a tile that has
        // nothing but shallows always did, and was held again, whatever
        // the lake beside it: the shelf stood at the world's level over
        // a lake 5 cm down and ran into it without end. (On the test
        // scene: one such cell, 3 l/s through each of two faces, and
        // four tiles of the lake stepped for as long as anyone looked:
        // `voxel --lake-test 2400 --dig 30`.)
        let mut s = Sheets::new(sea_cfg());
        let n = TILE;
        let gap = |z: usize| (30..33).contains(&z);
        let lake: Vec<f32> = (0..n * n)
            .map(|c| {
                let (x, z) = (c % n, c / n);
                if x == 0 || z == 0 || z == n - 1 || (x == n - 1 && !gap(z)) { 9.0 } else { 0.0 }
            })
            .collect();
        let shelf: Vec<f32> = (0..n * n).map(|c| if c % n == 0 && gap(c / n) { 4.985 } else { 9.0 }).collect();
        let over = |g: &[f32]| g.iter().map(|&g| if g > 5.0 { NONE } else { 5.0 }).collect::<Vec<f32>>();
        s.arm([0, 0], lake.clone(), over(&lake));
        s.arm([1, 0], shelf.clone(), over(&shelf));
        assert!(s.take_tile([0, 0]));
        for c in (0..n * n).filter(|&c| lake[c] < 5.0) {
            s.pour((c % n) as f64 + 0.5, (c / n) as f64 + 0.5, -0.05);
        }
        let (mut most_held, mut slept) = (0, None);
        for k in 0..300 * 60 {
            s.step(1.0 / 60.0);
            // (once it has been taken with the lake)
            if k > 60 {
                most_held = most_held.max(s.tile([1, 0]).unwrap().held_cells());
            }
            if s.awake() == 0 && slept.is_none() {
                slept = Some(k / 60);
            }
        }
        assert!(most_held == 0, "the shelf was held again over {most_held} cells, beside a lake standing at {:?} m; {:.2} m3 given", s.surface_at(32.5, 32.5), s.given);
        assert!(slept.is_some() && s.awake() == 0 && s.given < 0.01, "asleep after {slept:?} s, {} tiles stepped at the end, {} m3 given", s.awake(), s.given);
    }

    // ---- what a body feels of a sheet, and a sheet of a body ----

    #[test]
    fn the_speed_of_a_stream_is_what_passes_over_its_depth() {
        // A channel of metre cells, eight wide, falling two centimetres
        // a cell along x between walls, with a lake held at its foot to
        // run into; 2 m3/s poured in at its head. Once it runs steadily,
        // what its speed (`Sheets::run`: from what passes through the
        // faces) carries past any place across it is what was poured.
        let mut s = Sheets::new(held_for_ever(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() }));
        let n = TILE as i64;
        let (mut ground, mut fixed) = (Vec::new(), Vec::new());
        for z in 0..n {
            for x in 0..n {
                let (channel, foot) = ((28..36).contains(&z) && x >= 1, x >= n - 2);
                ground.push(if !channel { 60.0 } else if foot { 5.0 } else { 20.0 - 0.02 * x as f32 });
                fixed.push(if channel && foot { 10.0 } else { NONE });
            }
        }
        s.arm([0, 0], ground, fixed);
        for _ in 0..120 * 60 {
            for z in 28..36 {
                for x in 2..5 {
                    s.pour(x as f64 + 0.5, z as f64 + 0.5, 2.0 / 60.0 / 24.0);
                }
            }
            s.step(1.0 / 60.0);
        }
        for x in [20.5, 32.5, 50.5] {
            let (mut through, mut deep, mut fast, mut across) = (0f32, 0f32, 0f32, 0f32);
            for z in 28..36 {
                let (u, d) = (s.run(x, z as f64 + 0.5), s.depth_at(x, z as f64 + 0.5));
                through += u[0] * d;
                deep += d / 8.0;
                fast += u[0] / 8.0;
                across = across.max(u[1].abs());
            }
            println!("at {x} m down the channel: {deep:.3} m deep, running at {fast:.2} m/s: {through:.3} m3/s past");
            assert!((through - 2.0).abs() < 0.2, "{through} m3/s past {x} m, of 2 poured");
            assert!(fast > 0.3 && fast < 5.0 && across < 0.05, "it runs at {fast} m/s along the channel and {across} across it");
        }
        // ... and where nothing runs - a pond at rest, dry ground, no tile - none
        assert_eq!(s.run(32.5, 10.5), [0.0; 2]);
        assert_eq!(s.run(-500.0, 10.5), [0.0; 2]);
    }

    #[test]
    fn what_is_shouldered_aside_goes_to_the_cells_beside_and_none_is_made() {
        // A pool a metre deep between walls, a bank along one side of
        // it and a lake held along another. So much is moved out of a
        // cell into those beside it, equally - not on to the bank,
        // which stands over the pool, nor into the held lake, nor more
        // than the cell has; and drawn back the same way.
        let mut s = Sheets::new(held_for_ever(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() }));
        let n = TILE as i64;
        let (mut ground, mut fixed) = (Vec::new(), Vec::new());
        for z in 0..n {
            for x in 0..n {
                let wall = x == 0 || z == 0 || x == n - 1 || z == n - 1;
                ground.push(if wall { 60.0 } else if x < 20 { 12.0 } else { 10.0 });
                fixed.push(if !wall && z >= 40 && x >= 20 { 11.0 } else { NONE });
            }
        }
        s.arm([0, 0], ground, fixed);
        for z in 1..40 {
            for x in 20..n - 1 {
                s.pour(x as f64 + 0.5, z as f64 + 0.5, 1.0);
            }
        }
        let all = s.volume();
        let at = |s: &Sheets, x: i64, z: i64| s.depth_at(x as f64 + 0.5, z as f64 + 0.5);
        // in open water: a quarter each way
        assert_eq!(s.shoulder(30.5, 20.5, 0.4), 0.4);
        assert!((at(&s, 30, 20) - 0.6).abs() < 1e-6 && [(31, 20), (29, 20), (30, 21), (30, 19)].iter().all(|&(x, z)| (at(&s, x, z) - 1.1).abs() < 1e-6));
        assert!((s.volume() - all).abs() < 1e-5);
        // ... and back
        assert_eq!(s.shoulder(30.5, 20.5, -0.4), -0.4);
        assert!((at(&s, 30, 20) - 1.0).abs() < 1e-6 && (at(&s, 31, 20) - 1.0).abs() < 1e-6);
        // beside the bank (two metres over the pool's floor): three ways
        s.shoulder(20.5, 20.5, 0.3);
        assert!(at(&s, 19, 20) == 0.0 && (at(&s, 21, 20) - 1.1).abs() < 1e-6 && (at(&s, 20, 20) - 0.7).abs() < 1e-6, "{} m on the bank", at(&s, 19, 20));
        // beside the held lake: not into it; and out of it, nothing
        s.shoulder(30.5, 39.5, 0.3);
        assert!((at(&s, 30, 39) - 0.7).abs() < 1e-6 && (at(&s, 30, 38) - 1.1).abs() < 1e-6 && s.taken == 0.0);
        assert_eq!(s.shoulder(30.5, 41.5, 0.3), 0.0);
        // no more than the cell has over its film; from a dry cell, none
        let moved = s.shoulder(40.5, 10.5, 5.0);
        assert!((moved - (1.0 - s.cfg.film_m)).abs() < 1e-5 && (at(&s, 40, 10) - s.cfg.film_m).abs() < 1e-6, "{moved} m3 moved of the cubic metre there");
        assert_eq!(s.shoulder(10.5, 10.5, 0.3), 0.0);
        assert!((s.volume() - all).abs() < 1e-4 && s.awake() == 1, "{} m3 of {all}", s.volume());
        // and the pool comes to rest level again, all of it there
        run(&mut s, 120.0);
        assert!((s.volume() - all).abs() < 1e-3 && (at(&s, 30, 20) - at(&s, 40, 10)).abs() < 0.01, "{} m3 of {all}; {} and {} m deep", s.volume(), at(&s, 30, 20), at(&s, 40, 10));
    }

    // ---- one water, one owner: the sheets, and the liquid that runs a voxel at a time ----

    mod owners {
        use super::super::{liquid_in, matters, phases, run, Layers, Shore, WATER};
        use super::world;
        use crate::fluid::{Flow, FlowPlugin};
        use crate::physics::{PhysicsConfig, PhysicsPlugin};
        use crate::sheet::{SheetConfig, SheetPlugin, Sheeted, TILE};
        use crate::voxels::WorldVoxels;
        use crate::VOXEL_M;
        use std::sync::Arc;
        use voxel_engine::edit::{Edited, Shape};
        use voxel_engine::source::VoxelSource;

        /// A simulation of `source` under an edit layer, with bodies,
        /// the liquid that runs a voxel at a time and the sheets - as
        /// the application has them. The world's bodies are a sea's:
        /// held, and taken tile by tile (`sea_cfg`).
        fn both(source: Arc<dyn VoxelSource + Send + Sync>) -> (crate::app::Sim, Arc<Edited>) {
            let edits = Arc::new(Edited::new(source));
            let mut sim = crate::app::Sim::new(60.0);
            sim.add_plugin(PhysicsPlugin { config: PhysicsConfig::default(), matters: matters(), voxels: WorldVoxels::new(edits.clone(), phases()) });
            sim.world.resource_mut::<WorldVoxels>().edits = Some(edits.clone());
            sim.add_plugin(FlowPlugin(Flow::new(edits.clone())));
            sim.add_plugin(SheetPlugin(super::sea_cfg()));
            (sim, edits)
        }

        /// Take the voxels `lo..=hi` out of the world, and tell the
        /// simulation as the application does.
        fn dig(sim: &mut crate::app::Sim, edits: &Edited, lo: [i64; 3], hi: [i64; 3]) {
            edits.edit(|l| {
                l.fill(Shape::Box { lo, hi }, 0);
            });
            crate::fluid::world_changed(&mut sim.world, lo, hi);
        }

        fn wet(sim: &crate::app::Sim, lo: [i64; 3], hi: [i64; 3]) -> usize {
            liquid_in(&mut sim.world.resource_mut::<WorldVoxels>(), lo, hi)
        }

        fn twice(sim: &crate::app::Sim) -> usize {
            sim.world.resource::<Flow>().twice(&mut sim.world.resource_mut::<WorldVoxels>(), &sim.world.resource::<Sheeted>())
        }

        #[test]
        fn a_crater_at_a_lakes_shore_is_filled_once() {
            // A lake 2.5 m deep beside land that stands 1.25 m over it,
            // and a ball of four metres blown out of the shore, its
            // middle at the water's level: told as the application
            // tells it (`scene_sim::Change::apply`). It was filled
            // twice - a shape of the world's own liquid rising in it
            // from below, with what ran in over the rim a voxel at a
            // time, and the sheets filling the same hollow from the
            // lake's tiles. Now the sheets alone do.
            let (mut sim, edits) = both(Arc::new(Shore { bed: 0, water: 40, land: 60 }));
            run(&mut sim, 30);
            let (c, r) = ([30.0, 40.0, 500.0], 64.0);
            let (lo, hi) = edits.edit(|l| l.fill(Shape::Ball { c, r }, 0));
            let (lo, hi) = Edited::reach(lo, hi);
            crate::physics::world_changed(&mut sim.world, lo, hi);
            crate::sheet::disturbed(&sim.world, lo, hi);
            crate::fluid::disturbed_ball(&sim.world, c, r);
            let mut worst = 0f64;
            for _ in 0..120 * 60 {
                sim.step();
                let sheeted = sim.world.resource::<Sheeted>();
                worst = worst.max((sheeted.sheets.volume() - sheeted.sheets.books()).abs());
            }
            // what there is to fill: the ball under the water's level,
            // where the land was (x from 0)
            let hollow = {
                let ball = Shape::Ball { c, r };
                let mut n = 0u32;
                for z in 436..=564 {
                    for y in -24..40 {
                        for x in 0..=94 {
                            n += ball.holds([x, y, z]) as u32;
                        }
                    }
                }
                n as f64 * (VOXEL_M as f64).powi(3)
            };
            let made = sim.world.resource::<Flow>().made();
            let inland = wet(&sim, [0, -30, 430], [100, 70, 570]);
            // (... of them in the open hollow: all of it but the ring
            // under the rim's lip, three voxels wide)
            let open = wet(&sim, [0, -30, 462], [68, 70, 538]);
            let (flooded, stood, looked) = {
                let flow = sim.world.resource::<Flow>();
                (flow.flooded(), flow.stood, flow.awake())
            };
            let sheeted = sim.world.resource::<Sheeted>();
            let s = &sheeted.sheets;
            // (the sheet over the land's side of the crater: by cells)
            let mut lying = 0f64;
            for cz in 26..36 {
                for cx in 0..6 {
                    lying += s.depth_at(cx as f64 + 0.5, cz as f64 + 0.5) as f64;
                }
            }
            let top = s.surface_at(2.5, 31.5).unwrap_or(f32::NAN);
            println!(
                "a crater of 4 m at a lake's shore, two minutes on: {hollow:.1} m3 of it under the lake's level where the land was, {lying:.1} m3 lying there in sheets, standing at {top:.3} m (the lake at 2.5); {made} voxels let out of the lake a voxel at a time, {inland} voxels of liquid in the world there and {open} of them in the open hollow, {flooded} shapes flooded; room left to the sheets {stood} times; {} tiles stepped, {worst:.4} m3 off the books at the worst",
                s.awake()
            );
            // No shape, and no voxel of liquid in the open hollow. What
            // is let out a voxel at a time is what a sheet cannot hold:
            // the ball's middle is at the water's level and the land
            // stands 1.25 m over that, so round the crater's rim the
            // ball has left a lip of land with a ring under it, three
            // voxels wide and under the lake's level - under the ground.
            // That fills from the lake as any such place does (6,076
            // voxels: 1.5 m3 of the crater's 111). And what the ball
            // left of the lake under it - the world's liquid still,
            // with a surface where it was cut - lets nothing out: over
            // those cells it is a column of the sheets'. (It ran on
            // into the crater's floor from there: 1,500 voxels more.)
            assert!(flooded == 0 && open == 0 && made < 10_000, "{flooded} shapes flooded, {made} voxels made, {open} voxels of liquid in the open hollow");
            assert!(stood > 100 && looked == 0, "room was left to the sheets {stood} times; {looked} voxels are looked at still");
            assert!((top - 2.5).abs() < 0.03, "the crater's water stands at {top} m");
            assert!((lying - hollow).abs() < 0.15 * hollow, "{lying} m3 lies in a hollow of {hollow}");
            assert!(worst < 0.05, "{worst} m3 off the books");
            assert_eq!(twice(&sim), 0);
        }

        #[test]
        fn a_ball_wholly_under_a_lakes_surface_is_still_flooded_as_a_shape() {
            // (`a_crater_in_a_lakes_shore_fills_as_one_shape` is the
            // same with no sheets at all, and floods as it did.) With
            // sheets, the crater open to the sky is theirs; a bubble
            // blown in the lake, twelve metres down and six across, has
            // the world's water over it and is nothing a sheet can know
            // of: it fills from below as a shape.
            let sheeted = Sheeted::new(SheetConfig::default());
            let edits = Arc::new(Edited::new(Arc::new(Shore { bed: 0, water: 200, land: 220 })));
            let mut voxels = WorldVoxels::new(edits.clone(), phases());
            for (c, r, shapes) in [([30.0, 200.0, 0.0], 64.0, 0), ([-100.0, 60.0, 0.0], 48.0, 1)] {
                let mut flow = Flow::new(edits.clone());
                let (lo, hi) = edits.edit(|l| l.fill(Shape::Ball { c, r }, 0));
                voxels.forget(lo, hi);
                flow.disturbed_ball(&mut voxels, c, r, Some(&sheeted));
                assert_eq!(flow.flooded(), shapes, "a ball of {r} voxels at {c:?}");
                // (and with no sheets, both)
                let mut flow = Flow::new(edits.clone());
                flow.disturbed_ball(&mut voxels, c, r, None);
                assert_eq!(flow.flooded(), 1);
            }
        }

        #[test]
        fn what_a_sheet_cannot_hold_still_fills_a_voxel_at_a_time() {
            // A lake half a metre deep beside land a quarter of a metre
            // over it, and three places no field of heights can hold:
            // a passage under the land with a shaft up from its end, a
            // pit in the lake's bed, and a pit a spade's width across
            // dug down through the bank at the water's edge. Each fills
            // to the lake's level as it did before there were sheets -
            // and the sheets have none of it.
            let (mut sim, edits) = both(Arc::new(Shore { bed: 0, water: 8, land: 12 }));
            dig(&mut sim, &edits, [0, 0, 500], [7, 1, 501]);
            dig(&mut sim, &edits, [6, 2, 500], [7, 11, 501]);
            dig(&mut sim, &edits, [-9, -5, 540], [-6, -1, 543]);
            dig(&mut sim, &edits, [0, 2, 580], [5, 11, 585]);
            run(&mut sim, 20 * 60);
            assert_eq!(wet(&sim, [0, 0, 500], [7, 1, 501]), 8 * 2 * 2, "the passage");
            assert_eq!((wet(&sim, [6, 2, 500], [7, 7, 501]), wet(&sim, [6, 8, 500], [7, 11, 501])), (2 * 6 * 2, 0), "the shaft, to the lake's level and over it");
            assert_eq!(wet(&sim, [-9, -5, 540], [-6, -1, 543]), 4 * 5 * 4, "the pit in the bed");
            assert_eq!((wet(&sim, [0, 2, 580], [5, 7, 585]), wet(&sim, [0, 8, 580], [5, 11, 585])), (6 * 6 * 6, 0), "the spade's pit, to the lake's level and over it");
            let flow = sim.world.resource::<Flow>();
            assert_eq!((flow.made(), flow.awake(), flow.flooded()), (32 + 24 + 80 + 216, 0, 0));
            let sheeted = sim.world.resource::<Sheeted>();
            assert!(sheeted.sheets.volume() < 1e-3 && sheeted.sheets.given < 1e-3, "{} m3 in sheets, {} given by the lake", sheeted.sheets.volume(), sheeted.sheets.given);
            drop((flow, sheeted));
            assert_eq!(twice(&sim), 0);
        }

        #[test]
        fn a_hollow_under_a_ledge_fills_a_voxel_at_a_time_and_the_sheet_lies_on_the_ledge() {
            // The lake 2.5 m deep, land 1.25 m over it. A shelf four
            // metres square is cut into the land a metre under the
            // lake's level, and under the shelf - a slab a metre thick -
            // a hollow half a metre high, open to the lake. The water
            // over the shelf is in the open: a sheet, and no voxel of
            // it. The hollow under the slab is under the ground: no
            // sheet can know of it, and it fills from the lake a voxel
            // at a time.
            let (mut sim, edits) = both(Arc::new(Shore { bed: 0, water: 40, land: 60 }));
            dig(&mut sim, &edits, [0, 24, 480], [63, 59, 543]);
            dig(&mut sim, &edits, [0, 0, 480], [63, 7, 543]);
            run(&mut sim, 60 * 60);
            assert_eq!(wet(&sim, [0, 0, 480], [63, 7, 543]), 64 * 8 * 64, "the hollow under the slab");
            assert_eq!(wet(&sim, [0, 24, 480], [63, 59, 543]), 0, "voxels of liquid over the shelf");
            let flow = sim.world.resource::<Flow>();
            assert!(flow.made() == 64 * 8 * 64 && flow.stood > 0 && flow.awake() == 0, "{} voxels made, room left to the sheets {} times, {} looked at still", flow.made(), flow.stood, flow.awake());
            let sheeted = sim.world.resource::<Sheeted>();
            let (top, deep) = (sheeted.sheets.surface_at(2.5, 32.5).unwrap_or(f32::NAN), sheeted.sheets.depth_at(2.5, 32.5));
            assert!((top - 2.5).abs() < 0.03 && (deep - 1.0).abs() < 0.03, "over the shelf the sheet stands at {top} m, {deep} m deep");
            drop((flow, sheeted));
            assert_eq!(twice(&sim), 0);
        }

        #[test]
        fn loose_water_in_the_open_is_poured_into_the_sheets_and_all_of_it_is_there() {
            // Water put into the world as voxels over open ground - a
            // block of it a metre up, and a ball of half a metre: told
            // of, it is the sheets'. Every voxel is taken out of the
            // world and its volume poured into the sheet over the cell
            // it was over.
            let (mut sim, edits) = both(Arc::new(Layers { ground: 0, water: 0 }));
            let (lo, hi) = edits.edit(|l| {
                for z in 320..324 {
                    for y in 16..20 {
                        for x in 320..324 {
                            l.set([x, y, z], WATER);
                        }
                    }
                }
                ([320, 16, 320], [323, 19, 323])
            });
            crate::fluid::world_changed(&mut sim.world, lo, hi);
            let (lo, hi) = edits.edit(|l| l.fill_sphere([400.5, 12.0, 400.5], 8.0, WATER));
            crate::fluid::world_changed(&mut sim.world, lo, hi);
            let voxels = wet(&sim, [300, 0, 300], [420, 40, 420]);
            assert!(voxels > 64 + 2000, "{voxels} voxels of water put there");
            run(&mut sim, 120);
            assert_eq!(wet(&sim, [200, -8, 200], [520, 60, 520]), 0, "voxels of liquid left in the world");
            let flow = sim.world.resource::<Flow>();
            assert_eq!((flow.handed, flow.awake(), flow.made()), (voxels as u64, 0, 0));
            let sheeted = sim.world.resource::<Sheeted>();
            let all = voxels as f64 * (VOXEL_M as f64).powi(3);
            assert!((sheeted.sheets.volume() - all).abs() < 1e-5 && (sheeted.sheets.poured - all).abs() < 1e-5, "{} m3 in sheets ({} poured) of {all}", sheeted.sheets.volume(), sheeted.sheets.poured);
            // (where it was: about the block, and about the ball)
            assert!(sheeted.sheets.depth_at(20.2, 20.2) > 0.0 && sheeted.sheets.depth_at(25.03, 25.03) > 0.0);
        }

        #[test]
        fn a_ball_of_water_poured_on_a_hillside_runs_as_a_sheet_and_all_of_it_is_there() {
            // What the application's pouring does (`Sheeted::pour_ball`):
            // a ball of two metres let go on a hillside that falls three
            // in ten. No voxel of the world is made liquid; the ball's
            // 33.5 m3 lie in sheets from the first step that has the
            // ground, and run down the hill.
            let mut sim = world(Arc::new(super::super::Hill { rise: 30 }), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
            let v = VOXEL_M as f64;
            let at = [40.0, 640.0 * 0.3 * v + 2.3, 30.0];
            let all = sim.world.resource_mut::<Sheeted>().pour_ball(at, 2.0);
            assert!((all - 4.0 / 3.0 * std::f64::consts::PI * 8.0).abs() < 1e-9);
            let mid = |sim: &crate::app::Sim| {
                let sheeted = sim.world.resource::<Sheeted>();
                let (mut x, mut n) = (0f64, 0f64);
                for t in sheeted.sheets.tiles() {
                    for c in (0..TILE * TILE).filter(|&c| t.depth(c) > 0.0) {
                        x += (t.key[0] as f64 * TILE as f64 + (c % TILE) as f64 + 0.5) * t.depth(c) as f64;
                        n += t.depth(c) as f64;
                    }
                }
                (x / n.max(1e-9), n)
            };
            run(&mut sim, 8);
            let (x0, lying) = mid(&sim);
            assert!((lying - all).abs() < 1e-3 && (x0 - 40.0).abs() < 0.5, "{lying} m3 lying about {x0} m, of {all} poured at 40");
            run(&mut sim, 10 * 60);
            let (x1, lying) = mid(&sim);
            let sheeted = sim.world.resource::<Sheeted>();
            println!("a ball of {all:.1} m3 poured on a hillside: ten seconds on its middle has run {:.1} m down it, over {} cells; {lying:.2} m3 lie in sheets", x0 - x1, sheeted.stats.wet_cells);
            assert!(x0 - x1 > 8.0, "it ran {} m down the hill", x0 - x1);
            assert!((lying - all).abs() < 0.01 && (sheeted.sheets.poured - all).abs() < 1e-3, "{lying} m3 of {all}");
            assert_eq!(wet(&sim, [0, 0, 300], [1100, 400, 660]), 0, "voxels of liquid in the world");
        }
    }

    mod bodies {
        use super::super::{pose, put, run, stone_ball, wood_crate, Layers, STONE, WATER, WOOD};
        use super::{world, Tarn};
        use crate::physics::*;
        use crate::shape::VoxelShape;
        use crate::sheet::{SheetConfig, Sheeted, NONE};
        use crate::voxels::WorldVoxels;
        use crate::VOXEL_M;
        use glam::IVec3;
        use std::sync::Arc;
        use voxel_engine::edit::{Edited, Shape};

        /// Level stone at 0 with the box `lo..=hi` taken out of it, in a
        /// simulation with bodies and sheets (no ground that drinks).
        fn basin(lo: [i64; 3], hi: [i64; 3]) -> (crate::app::Sim, Arc<Edited>) {
            let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 0 })));
            edits.edit(|l| l.fill(Shape::Box { lo, hi }, 0));
            let sim = world(edits.clone(), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
            sim.world.resource_mut::<WorldVoxels>().edits = Some(edits.clone());
            (sim, edits)
        }

        /// Pour `deep` metres over each metre cell of `x`, `z` (metres),
        /// at the next step that has the ground there.
        fn flood(sim: &mut crate::app::Sim, x: std::ops::Range<i64>, z: std::ops::Range<i64>, deep: f32) {
            let mut sheeted = sim.world.resource_mut::<Sheeted>();
            for cz in z {
                for cx in x.clone() {
                    sheeted.pour([cx as f64 + 0.5, 0.0, cz as f64 + 0.5], deep);
                }
            }
        }

        /// Step until no tile of the sheets is stepped any more and
        /// every one of `bodies` is asleep - `most` seconds at the most.
        /// How long that took, if it came to it.
        fn rest(sim: &mut crate::app::Sim, bodies: &[crate::ecs::Entity], most: f32) -> Option<f32> {
            for k in 0..(most * 60.0) as u32 {
                sim.step();
                if k > 60 && sim.world.resource::<Sheeted>().sheets.awake() == 0 && bodies.iter().all(|&e| sim.world.get::<Sleep>(e).is_some_and(|s| s.asleep)) {
                    return Some(k as f32 / 60.0);
                }
            }
            None
        }

        /// Have the tile at the origin armed.
        fn armed(sim: &mut crate::app::Sim) {
            sim.world.resource_mut::<Sheeted>().pour([1.5, 0.0, 1.5], 0.0);
            run(sim, 8);
            assert!(sim.world.resource::<Sheeted>().sheets.has([0, 0]));
        }

        #[test]
        fn a_window_answers_for_a_sheet_as_it_is_drawn() {
            // Level stone, and on eight metres square of it a sheet that
            // stands otherwise over every cell (poured, and not stepped).
            // What a body's window of the world says is liquid there is
            // set against what is handed over to be drawn, taken as
            // `sheet.glsl` takes it (`sheetAt`): at the middle of each
            // voxel's column the four cells whose middles lie about it,
            // weighed - those that have a surface - to the nearest
            // voxel; and none where the column's own cell has none.
            let (mut sim, _) = basin([0, -8, 0], [0, -8, 0]);
            armed(&mut sim);
            {
                let mut sheeted = sim.world.resource_mut::<Sheeted>();
                for cz in 20..28i64 {
                    for cx in 20..28i64 {
                        sheeted.sheets.pour(cx as f64 + 0.5, cz as f64 + 0.5, 0.3 + 0.07 * ((cx * 7 + cz * 13) % 11) as f32);
                    }
                }
            }
            let shot = sim.world.resource_mut::<Sheeted>().shots().into_iter().find(|t| t.key == [0, 0]).expect("the tile is handed over");
            let top = |c: [i64; 2]| if (0..64).contains(&c[0]) && (0..64).contains(&c[1]) { shot.top[(c[0] + 64 * c[1]) as usize] } else { NONE };
            // (as the shader has it: in cells from the middle of the first)
            let drawn = |vx: i64, vz: i64| -> Option<f32> {
                let g = [(vx as f32 + 0.5) * VOXEL_M / shot.cell_m - 0.5, (vz as f32 + 0.5) * VOXEL_M / shot.cell_m - 0.5];
                let base = [g[0].floor(), g[1].floor()];
                let f = [g[0] - base[0], g[1] - base[1]];
                let cell = |i: usize| [base[0] as i64 + (i & 1) as i64, base[1] as i64 + (i >> 1) as i64];
                if top(cell((f[0] >= 0.5) as usize + 2 * (f[1] >= 0.5) as usize)) == NONE {
                    return None;
                }
                let (mut sum, mut height) = (0f32, 0f32);
                for i in 0..4 {
                    let t = top(cell(i));
                    if t == NONE {
                        continue;
                    }
                    let k = (if i & 1 != 0 { f[0] } else { 1.0 - f[0] }) * (if i >> 1 != 0 { f[1] } else { 1.0 - f[1] });
                    sum += k;
                    height += k * t;
                }
                Some(height / (sum * VOXEL_M) + 0.5)
            };
            let (lo, hi) = ([300, -20, 300], [470, 40, 470]);
            let mut voxels = sim.world.resource_mut::<WorldVoxels>();
            let mut win = voxels.window(lo, hi);
            let sheeted = sim.world.resource::<Sheeted>();
            win.lay(sheeted.over(win.base, hi).expect("a sheet lies there"));
            assert!(win.any_liquid && win.sheeted());
            let (mut wet, mut ties) = (0, 0);
            for vz in 304..466i64 {
                for vx in 304..466i64 {
                    let level = drawn(vx, vz);
                    for y in -20..=40i64 {
                        let c = IVec3::new((vx - win.base[0]) as i32, (y - win.base[1]) as i32, (vz - win.base[2]) as i32);
                        assert_eq!(win.solid(c), y < 0);
                        let want = level.is_some_and(|l| y >= 0 && (y as f32) < l.floor());
                        // (a surface that stands at the half between two
                        // voxels to the last bit may be either's)
                        if level.is_some_and(|l| (l - l.round()).abs() < 1e-3 && (y as f32 - l.round()).abs() < 1.5) {
                            ties += 1;
                            continue;
                        }
                        assert_eq!(win.liquid(c), want, "the voxel {vx},{y},{vz}: the surface is drawn at {level:?} voxels there");
                        assert_eq!(win.material(c), if y < 0 { STONE } else if want { WATER } else { 0 });
                        assert_eq!(win.in_liquid(c).map(|l| (l.0, l.2)), want.then_some((WATER, true)));
                        wet += want as u32;
                    }
                }
            }
            // (eight metres square, some sixty-five centimetres deep: 170,000 voxels)
            assert!(wet > 150_000 && ties < 2000, "{wet} voxels of it, {ties} left out");
            // ... and where no sheet is, nothing is laid over a window
            assert!(sheeted.over([-4000, -64, -4000], [-3900, 64, -3900]).is_none());
            assert!(sheeted.over([832, -64, 832], [900, 64, 900]).is_none());
        }

        #[test]
        fn a_crate_floats_on_a_pond_of_sheet_water_where_its_surface_is_drawn_and_a_stone_sinks_in_it() {
            // A pit six metres square and two deep, and a metre and a
            // half of water poured into it: a pond that is a sheet - no
            // voxel of the world is liquid. `wood_floats_and_stone_sinks`
            // on it: until a body's window answered for sheets, both
            // fell through it to the floor, dry.
            let (mut sim, _) = basin([320, -32, 320], [415, -1, 415]);
            armed(&mut sim);
            flood(&mut sim, 20..26, 20..26, 1.5);
            let w = put(&mut sim, &wood_crate(), [22.0, 0.8, 23.0]);
            let s = put(&mut sim, &stone_ball(), [24.5, 0.8, 23.0]);
            // (Both go in with a splash - a body going into a sheet
            // shoulders the water aside - and so small a pond rocks for
            // two minutes: until it lies still, and both of them. The
            // stone too: rolled by the rocking water on to the edge
            // between two of its facets, a ball of voxels went on
            // tilting there at 0.07 m/s, a hair over what is put to
            // sleep, with the pond long at rest - until a body was borne
            // up as it will be turned half a step on, `immerse`.)
            let rested = rest(&mut sim, &[w, s], 300.0);
            assert!(rested.is_some(), "the pond, the crate and the stone never came to rest");
            // the surface stands half a metre under the ground; six
            // tenths of the crate under it: its middle 7.5 cm lower
            let y = pose(&sim, w).pos.y;
            assert!(y > -0.70 && y < -0.44, "wood at {y}");
            let y = pose(&sim, s).pos.y;
            assert!((y - (-2.0 + 0.375)).abs() < 0.02, "stone at {y}");
            for e in [w, s] {
                assert!(sim.world.get::<Sleep>(e).unwrap().wet, "liquid stands by it");
                assert!(sim.world.get::<Soak>(e).unwrap().sheet, "... and it is a sheet's");
            }
            assert!((sim.world.get::<Soak>(w).unwrap().part - 0.6).abs() < 0.2 && sim.world.get::<Soak>(s).unwrap().part > 0.99);
            {
                let out = &sim.world.resource::<crate::runner::SnapshotOut>().0;
                assert!(out.bodies.len() == 2 && out.bodies.iter().all(|b| b.wet && b.sheet), "it is said of both to whoever draws them");
            }
            {
                let sheeted = sim.world.resource::<Sheeted>();
                assert!((sheeted.sheets.volume() - 54.0).abs() < 0.01, "{} m3 of 54", sheeted.sheets.volume());
                assert!((sheeted.sheets.surface_at(22.5, 23.5).unwrap() + 0.5).abs() < 0.03);
            }
            let lies = crate::physics::lies_in(&sim.world, &pose(&sim, w), &wood_crate());
            assert!(lies.points == 0 && lies.wet > 0.4, "it lies on nothing but the water: {lies:?}");
            assert!(sim.world.get::<Sleep>(w).unwrap().asleep && sim.world.get::<Sleep>(s).unwrap().asleep);
            println!("a crate and a stone let fall into a pond six metres square: the pond and both of them at rest after {rested:?} s");
        }

        #[test]
        fn a_crate_asleep_on_the_floor_of_a_pit_floats_when_a_sheet_comes_in() {
            // (as `a_crate_asleep_in_a_trench_floats_when_the_lake_comes_in`,
            // where the liquid that comes changes voxels of the world and
            // wakes what lies near them: a sheet changes none, and what
            // is asleep is asked whether liquid stands about it now)
            let (mut sim, _) = basin([320, -32, 320], [415, -1, 415]);
            armed(&mut sim);
            let e = put(&mut sim, &wood_crate(), [23.0, -1.5, 23.0]);
            run(&mut sim, 240);
            assert!(sim.world.get::<Sleep>(e).unwrap().asleep && (pose(&sim, e).pos.y + 1.625).abs() < 0.02, "asleep on the floor: at {}", pose(&sim, e).pos.y);
            flood(&mut sim, 20..26, 20..26, 1.5);
            run(&mut sim, 900);
            let y = pose(&sim, e).pos.y;
            assert!(y > -0.70 && y < -0.44, "the crate is at {y}: the pond's surface at -0.5");
        }

        #[test]
        fn a_wave_passing_under_a_floating_crate_lifts_it() {
            // A channel forty metres long, eight wide, a metre of water
            // in it at rest, and a crate afloat near one end: asleep,
            // and its tile no longer stepped. Then as much again is
            // poured over four metres of the other end. The wave comes
            // along the channel and the crate rides up on it - woken by
            // nothing but the surface standing otherwise about it - is
            // taken along by what runs under it, and ends afloat on a
            // pond that stands a tenth of a metre higher.
            let (mut sim, _) = basin([160, -32, 320], [799, -1, 447]);
            armed(&mut sim);
            flood(&mut sim, 10..50, 20..28, 1.0);
            let e = put(&mut sim, &wood_crate(), [40.0, -0.6, 24.0]);
            assert!(rest(&mut sim, &[e], 300.0).is_some(), "the crate and the pond never came to rest");
            let afloat = pose(&sim, e).pos.y;
            assert!((afloat - (-1.075)).abs() < 0.13, "afloat at {afloat}");
            assert!(
                sim.world.get::<Sleep>(e).unwrap().asleep && sim.world.resource::<Sheeted>().sheets.awake() == 0,
                "at rest, and the pond with it: {:?}, {} tiles stepped",
                sim.world.get::<Sleep>(e).map(|s| *s),
                sim.world.resource::<Sheeted>().sheets.awake()
            );
            flood(&mut sim, 10..14, 20..28, 1.0);
            let (mut high, mut woke, mut slept) = (afloat, None, None);
            let was = pose(&sim, e).pos;
            let mut went = 0f64;
            for k in 0..600 * 60 {
                sim.step();
                high = high.max(pose(&sim, e).pos.y);
                went = went.max((pose(&sim, e).pos.x - was.x).abs());
                if woke.is_none() && !sim.world.get::<Sleep>(e).unwrap().asleep {
                    woke = Some(k as f32 / 60.0);
                }
                // (until the pond lies still again, and the crate on it)
                if k > 600 && sim.world.resource::<Sheeted>().sheets.awake() == 0 && sim.world.get::<Sleep>(e).unwrap().asleep {
                    slept = Some(k as f32 / 60.0);
                    break;
                }
            }
            let (end, part) = (pose(&sim, e).pos, sim.world.get::<Soak>(e).unwrap().part);
            let surface = sim.world.resource::<Sheeted>().sheets.surface_at(end.x, end.z).unwrap();
            println!(
                "a crate afloat at {afloat:.3} m: woken {woke:?} s after the wave set off 28 m away, lifted to {high:.3} m at the most, taken {went:.1} m along; at rest again after {slept:?} s at {:.3} m, {part:.2} of it under a surface at {surface:.3} m",
                end.y
            );
            // (a wave on a metre of water runs at 3.1 m/s)
            assert!(woke.is_some_and(|t| t > 4.0 && t < 14.0), "woken after {woke:?} s");
            assert!(high > afloat + 0.12 && went > 0.3, "the wave lifted it {} m and took it {went} m along", high - afloat);
            // (32 m3 more over 320 m2: a tenth of a metre. A cube of
            // six tenths the water's weight does not float flat - it
            // may lie on the pond another way up than it did: what is
            // asked is that it is afloat, six tenths of it under)
            assert!(slept.is_some(), "the pond never lay still again");
            assert!((surface + 0.9).abs() < 0.02 && (part - 0.6).abs() < 0.05 && (end.y - surface as f64).abs() < 0.3, "at {} m, {part} of it under a surface at {surface} m", end.y);
        }

        #[test]
        fn a_stone_dropped_in_a_pond_sends_a_ring_out_and_a_crate_riding_on_it_lets_it_sleep() {
            // A pond sixteen metres square and a metre and a half deep,
            // at rest. A ball of stone let fall into it shoulders the
            // water aside as it goes under: a ring goes out from where
            // it went in, nothing is made or lost, and the pond comes to
            // rest again over a stone asleep on its bed. Then a crate:
            // it goes in, bobs, and rides - and once it rides it moves
            // no more water, so the pond's tile is no longer stepped
            // and the crate falls asleep on it.
            let (mut sim, _) = basin([320, -32, 320], [575, -1, 575]);
            flood(&mut sim, 20..36, 20..36, 1.5);
            run(&mut sim, 300);
            let (still, level) = {
                let sheeted = sim.world.resource::<Sheeted>();
                (sheeted.sheets.volume(), sheeted.sheets.surface_at(31.5, 28.5).unwrap())
            };
            assert!((still - 384.0).abs() < 1e-3 && sim.world.resource::<Sheeted>().sheets.awake() == 0, "{still} m3 at rest");
            let s = put(&mut sim, &stone_ball(), [28.5, 2.5, 28.5]);
            let (mut ring, mut off, mut dip, mut rested) = (0f32, 0f64, 0f32, None);
            for k in 0..240 * 60 {
                sim.step();
                let sheeted = sim.world.resource::<Sheeted>();
                ring = ring.max(sheeted.sheets.surface_at(31.5, 28.5).unwrap() - level);
                dip = dip.max(level - sheeted.sheets.surface_at(28.5, 28.5).unwrap());
                off = off.max((sheeted.sheets.volume() - still).abs());
                if k > 120 && sheeted.sheets.awake() == 0 {
                    rested = Some(k as f32 / 60.0);
                    break;
                }
            }
            println!("a stone of 0.2 m3 let fall into a pond: the water where it went in dipped {dip:.3} m, and three metres off it rose {:.1} mm; {off:.6} m3 made or lost at the worst; the pond at rest again after {rested:?} s", ring * 1e3);
            assert!(dip > 0.05 && ring > 0.003, "where it went in the water dipped {dip} m; three metres off it rose {ring} m");
            assert!(off < 1e-3, "{off} m3 made or lost");
            assert!((pose(&sim, s).pos.y - (-2.0 + 0.375)).abs() < 0.02 && sim.world.get::<Sleep>(s).unwrap().asleep, "the stone is at {}", pose(&sim, s).pos.y);
            assert_eq!(sim.world.resource::<Sheeted>().sheets.awake(), 0, "the pond is stepped still");
            // the crate
            let c = put(&mut sim, &wood_crate(), [24.5, 1.0, 30.5]);
            let (mut stepped, mut slept, mut crate_slept) = (0u32, None, None);
            for k in 0..300 * 60 {
                sim.step();
                let awake = sim.world.resource::<Sheeted>().sheets.awake() > 0;
                stepped += awake as u32;
                if crate_slept.is_none() && sim.world.get::<Sleep>(c).unwrap().asleep {
                    crate_slept = Some(k as f32 / 60.0);
                }
                if slept.is_none() && k > 120 && !awake && sim.world.get::<Sleep>(c).unwrap().asleep {
                    slept = Some(k as f32 / 60.0);
                }
            }
            let (y, part) = (pose(&sim, c).pos.y, sim.world.get::<Soak>(c).unwrap().part);
            let sheeted = sim.world.resource::<Sheeted>();
            println!("a crate let fall on it: asleep after {crate_slept:?} s, and the pond no longer stepped after {slept:?} s ({:.1} s of five minutes stepped); the crate at {y:.3} m with {part:.2} of it under", stepped as f32 / 60.0);
            assert!(stepped > 30, "the crate went in and the pond was stepped for {stepped} steps only: it moved no water");
            // (a pond this size rocks for two minutes after a stone or a
            // crate has gone into it: so it did after the stone, which
            // lay on its bed from the third second)
            assert!(slept.is_some_and(|t| t < 200.0) && sheeted.sheets.awake() == 0 && sim.world.get::<Sleep>(c).unwrap().asleep, "at rest after {slept:?} s; {} tiles stepped at the end", sheeted.sheets.awake());
            assert!((part - 0.6).abs() < 0.05 && (y - (-0.5 - 0.075)).abs() < 0.2, "the crate is at {y} m, {part} of it under");
            assert!((sheeted.sheets.volume() - still).abs() < 1e-3, "{} m3 of {still}", sheeted.sheets.volume());
        }

        #[test]
        fn a_piece_afloat_is_not_written_into_the_world_and_one_that_has_sunk_is() {
            // The pond, and two pieces of rubble let fall into it: one
            // of wood, one of stone. The stone sinks, lies on the bed,
            // and is ground again a second later - under the sheet,
            // whose ground is found again under the cells it lies in
            // and no others: the water over it is lifted by as much,
            // and none is made or lost. The wood floats, and is left a
            // body however long it lies still: written where it
            // floated (as it was - liquid counted as what held it) it
            // would hang there when the water went. Then the pond is
            // baled out: the wood comes down with the water, lies on
            // the bed, and is written there.
            use crate::rubble::{Census, Rubble, RubblePlugin, Settling};
            let (mut sim, edits) = basin([320, -32, 320], [415, -1, 415]);
            sim.add_plugin(RubblePlugin(Settling { edits: edits.clone(), after_s: 1.0, most: 4, changed: Default::default(), writing: Default::default(), settled: Default::default(), stranded: Default::default() }));
            armed(&mut sim);
            flood(&mut sim, 20..26, 20..26, 1.5);
            run(&mut sim, 30);
            let piece = |sim: &mut crate::app::Sim, mat: u8, density: f32, at: [f64; 3]| {
                let e = put(sim, &Arc::new(VoxelShape::cuboid([8, 6, 8], mat, density)), at);
                sim.world.insert(e, Rubble::default());
                e
            };
            let (asked, armed_tiles) = {
                let st = sim.world.resource::<Sheeted>().stats;
                (st.asked_cells, st.armed)
            };
            let stone = piece(&mut sim, STONE, 2600.0, [24.5, 0.3, 23.5]);
            let wood = piece(&mut sim, WOOD, 600.0, [21.5, 0.3, 22.5]);
            // (the pond rocks for a couple of minutes after them)
            assert!(rest(&mut sim, &[wood], 300.0).is_some(), "the pond and the piece afloat on it never came to rest");
            run(&mut sim, 20 * 60);
            let count = |mat: u8, y: std::ops::Range<i64>| {
                let mut n = 0;
                for z in 320..416 {
                    for yy in y.clone() {
                        for x in 320..416 {
                            n += (edits.voxel([x, yy, z]) == mat) as u32;
                        }
                    }
                }
                n
            };
            // the stone: ground again, on the bed
            assert!(!sim.world.is_alive(stone), "the stone is a body still");
            let (low, high) = (count(STONE, -32..-24), count(STONE, -24..16));
            assert!((low as i64 - 384).abs() < 80 && high == 0, "{low} voxels of the stone on the bed, {high} higher: it had 384");
            // the wood: a body, afloat, and no voxel of it in the world
            let y = pose(&sim, wood).pos.y;
            assert!(sim.world.is_alive(wood) && sim.world.get::<Sleep>(wood).unwrap().asleep && y > -0.75 && y < -0.5, "the wood: alive {}, at {y} m", sim.world.is_alive(wood));
            assert_eq!(count(WOOD, -32..16), 0, "voxels of the piece afloat written into the world");
            {
                let census = sim.world.resource::<Census>();
                assert!(census.written == [1, 0] && census.refused == [0, 0], "{} written, {} refused and woken", census.written[0], census.refused[0]);
                let sheeted = sim.world.resource::<Sheeted>();
                let st = sheeted.stats;
                // (the bed under the stone: found again, of the nine
                // cells about it - not of the tile)
                let g = sheeted.sheets.tile([0, 0]).unwrap().ground(24 + crate::sheet::TILE * 23);
                assert!(g > -1.99 && g < -1.6, "the sheet's ground under the stone is at {g} m: the bed is at -2, the stone 0.375 high over a quarter of the cell");
                assert!(st.armed == armed_tiles && st.asked_cells - asked <= 16, "{} cells of ground asked for again, {} tiles armed since", st.asked_cells - asked, st.armed - armed_tiles);
                assert!((sheeted.sheets.volume() - 54.0).abs() < 1e-3, "{} m3 of 54", sheeted.sheets.volume());
            }
            // the pond is baled out, to five centimetres
            flood(&mut sim, 20..26, 20..26, -1.45);
            run(&mut sim, 30 * 60);
            assert!(!sim.world.is_alive(wood), "the wood is a body still, at {:?}", sim.world.get::<Pose>(wood).map(|p| p.pos));
            let (low, high) = (count(WOOD, -32..-20), count(WOOD, -20..16));
            assert!((low as i64 - 384).abs() < 80 && high == 0, "{low} voxels of the wood on the bed, {high} higher: it had 384");
        }

        #[test]
        fn a_felled_tree_afloat_is_not_written_until_its_water_has_gone() {
            // The same of a thing come down whole: a tree's trunk, six
            // metres of it, let fall along a pond twelve metres long.
            // It floats, and lies still on the water - and is not
            // worked out and written into the world there, as it was
            // (liquid that bore it up counted as holding it). Baled out,
            // the pond lets it down on to its bed, and there it is
            // written.
            use super::super::{post_phases, settling_sim, Pine, Stand};
            use crate::rubble::{Census, Fallen};
            let edits = Arc::new(Edited::new(Arc::new(Stand)));
            edits.edit(|l| l.fill(Shape::Box { lo: [320, -32, 320], hi: [511, -1, 415] }, 0));
            let mut sim = settling_sim(&edits, post_phases());
            sim.world.resource_mut::<WorldVoxels>().edits = Some(edits.clone());
            sim.add_plugin(crate::sheet::SheetPlugin(SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() }));
            flood(&mut sim, 20..32, 20..26, 1.5);
            run(&mut sim, 30);
            let own: Vec<([i32; 3], u8)> = (0..96).flat_map(|y| (14..18).flat_map(move |z| (14..18).map(move |x| ([x, y, z], WOOD)))).collect();
            let cells = VoxelShape::of_cells(
                [8, 24, 8],
                4.0 * VOXEL_M,
                |x, y, z| if Pine::at([x as i64 * 4 + 2, y as i64 * 4, z as i64 * 4 + 2]) == WOOD { WOOD } else { 0 },
                |_| 600.0,
            )
            .unwrap();
            let tree = Arc::new(cells.as_felled(&VoxelShape::points_along(&own, 1, 12), 0.5));
            let e = sim.world.spawn(BodyBundle::new(tree.clone(), 0, glam::DVec3::new(26.0, -0.3, 23.0), glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)));
            sim.world.insert(e, Fallen::of(0));
            let trunk = |y: std::ops::Range<i64>| {
                let mut n = 0;
                for z in 320..416 {
                    for yy in y.clone() {
                        for x in 320..512 {
                            n += (edits.voxel([x, yy, z]) == WOOD) as u32;
                        }
                    }
                }
                n
            };
            // (what is worked out of it is a thread's: a step waits for it)
            let steps = |sim: &mut crate::app::Sim, n: u32| {
                for _ in 0..n {
                    sim.step();
                    while sim.world.get::<Fallen>(e).is_some_and(|f| f.stage == 1) {
                        std::thread::sleep(std::time::Duration::from_micros(300));
                        sim.step();
                    }
                }
            };
            steps(&mut sim, 240 * 60);
            let (y, part) = (pose(&sim, e).pos.y, sim.world.get::<Soak>(e).map_or(0.0, |s| s.part));
            assert!(sim.world.is_alive(e) && y > -0.75 && y < -0.4 && (part - 0.6).abs() < 0.1, "the trunk: alive {}, at {y} m, {part} of it under", sim.world.is_alive(e));
            assert!(sim.world.resource::<Census>().written == [0, 0] && trunk(-32..16) == 0, "written afloat: {} voxels of it in the world", trunk(-32..16));
            assert!(sim.world.resource::<Sheeted>().sheets.awake() == 0, "the pond is stepped still, four minutes on");
            flood(&mut sim, 20..32, 20..26, -1.45);
            steps(&mut sim, 30 * 60);
            assert!(!sim.world.is_alive(e), "the trunk is a body still, at {:?}", sim.world.get::<Pose>(e).map(|p| p.pos));
            let (low, high) = (trunk(-32..-24), trunk(-24..16));
            assert!(low > 1000 && high == 0 && sim.world.resource::<Census>().written == [0, 1], "{low} voxels of the trunk on the bed, {high} higher (it has 1,536)");
        }

        /// A channel eight metres wide (z from 28 m to 36) that falls two
        /// centimetres in every metre along x, between banks three
        /// metres higher: stone all the way down.
        struct Flume;
        impl Flume {
            fn floor(x: i64) -> i64 {
                320 - x.div_euclid(50)
            }
            fn top(x: i64, z: i64) -> i64 {
                Self::floor(x) + if (448..576).contains(&z) { 0 } else { 48 }
            }
        }
        impl voxel_engine::source::VoxelSource for Flume {
            fn classify(&self, o: [i64; 3], s: i64) -> voxel_engine::source::RegionClass {
                use voxel_engine::source::RegionClass::*;
                let (all_in, any_in) = (o[2] >= 448 && o[2] + s <= 576, o[2] < 576 && o[2] + s > 448);
                let hi = Self::floor(o[0]) + if all_in { 0 } else { 48 };
                let lo = Self::floor(o[0] + s - 1) + if any_in { 0 } else { 48 };
                if o[1] + s <= lo {
                    Solid(STONE)
                } else if o[1] >= hi {
                    Empty
                } else {
                    Mixed
                }
            }
            fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
                let mut mask = 0u64;
                for i in 0..64i64 {
                    if o[1] + ((i >> 2) & 3) * cell < Self::top(o[0] + (i & 3) * cell, o[2] + (i >> 4) * cell) {
                        mask |= 1 << i;
                        mats[i as usize] = STONE;
                    }
                }
                mask
            }
        }

        #[test]
        fn a_stream_carries_a_crate_and_leaves_a_boulder_lying() {
            // A spring of 16 m3/s at the head of the flume: twenty
            // seconds on it runs some 0.9 m deep at over 2 m/s. A crate
            // let fall into it goes with it; a block of stone as large,
            // let fall beside it, lies where it came down - the liquid's
            // drag draws it toward a part of the stream's speed only
            // (`physics::carry`), and the bed holds it against that.
            let mut sim = world(Arc::new(Flume), SheetConfig { soak_m_s: 0.0, ..SheetConfig::default() });
            sim.world.resource_mut::<Sheeted>().spring([6.0, 21.0, 32.0], 24.0);
            run(&mut sim, 30 * 60);
            let v = VOXEL_M as f64;
            let (deep, runs) = {
                let sheeted = sim.world.resource::<Sheeted>();
                (sheeted.sheets.depth_at(24.5, 32.5), sheeted.sheets.run(24.5, 32.5))
            };
            assert!(deep > 0.7 && runs[0] > 1.5 && runs[0] < 4.0 && runs[1].abs() < 0.2, "the stream is {deep} m deep and runs at {runs:?} m/s");
            let floor = |x: f64| Flume::floor((x / v) as i64) as f64 * v;
            let block = Arc::new(VoxelShape::cuboid([12, 10, 12], STONE, 2600.0));
            let c = put(&mut sim, &wood_crate(), [20.0, floor(20.0) + 1.3, 31.0]);
            let b = put(&mut sim, &block, [20.0, floor(20.0) + 0.5, 33.5]);
            // (two seconds to come down in it)
            run(&mut sim, 120);
            let (c0, b0) = (pose(&sim, c).pos, pose(&sim, b).pos);
            run(&mut sim, 10 * 60);
            let (c1, b1) = (pose(&sim, c).pos, pose(&sim, b).pos);
            let speed = sim.world.get::<Velocity>(c).unwrap().lin;
            println!(
                "a stream {deep:.2} m deep running at {:.2} m/s: in ten seconds the crate went {:.1} m down it (now at {:.2} m/s, afloat {:.2} m over the bed) and the block of stone {:.2} m",
                runs[0], c1.x - c0.x, speed.x, c1.y - floor(c1.x), b1.x - b0.x
            );
            assert!(c1.x - c0.x > 12.0 && speed.x > 0.7 * runs[0], "the crate went {} m, and goes at {} m/s", c1.x - c0.x, speed.x);
            assert!((c1.z - 32.0).abs() < 4.0 && c1.y - floor(c1.x) > 0.3, "it left the stream: at {c1:?}");
            assert!((b1 - b0).length() < 0.3 && (b1.y - floor(b1.x) - 0.3125).abs() < 0.1, "the block went {} m, and lies at {b1:?}", (b1 - b0).length());
            assert!(sim.world.get::<Sleep>(b).unwrap().asleep, "the block is still awake");
        }

        #[test]
        fn a_log_on_a_lake_that_is_taken_and_runs_out_comes_to_lie_on_its_bed() {
            // The tarn, eight metres deep, as the world gives it: its
            // water is in the world's voxels, and a log floats on it
            // with no sheet anywhere. Then a trench is cut from its
            // middle out through its rim, down under its floor. The
            // tarn is taken - it is the simulation's from then on - and
            // all of it runs out. The world's voxels have its water
            // still, as high as ever: a body that asked only them
            // floated on in the air over a dry bed.
            let edits = Arc::new(Edited::new(Arc::new(Tarn)));
            let mut sim = world(edits.clone(), SheetConfig { rough: 0.015, ..SheetConfig::default() });
            sim.world.resource_mut::<WorldVoxels>().edits = Some(edits.clone());
            let v = VOXEL_M as f64;
            let mid = Tarn::MID as f64 * v;
            let log = Arc::new(VoxelShape::cuboid([8, 8, 36], WOOD, 600.0));
            // (west of the middle; the trench runs east from it)
            let e = put(&mut sim, &log, [mid - 8.0, Tarn::LEVEL as f64 * v + 0.3, mid]);
            run(&mut sim, 600);
            let afloat = pose(&sim, e).pos.y;
            assert!((afloat - Tarn::LEVEL as f64 * v).abs() < 0.3 && sim.world.resource::<Sheeted>().sheets.tiles().is_empty(), "afloat at {afloat} m on the world's own water");
            let (lo, hi) = ([Tarn::MID - 32, 144, Tarn::MID - 64], [Tarn::MID + 352, 330, Tarn::MID + 63]);
            edits.edit(|l| {
                l.fill(Shape::Box { lo, hi }, 0);
            });
            crate::physics::world_changed(&mut sim.world, lo, hi);
            crate::sheet::disturbed(&sim.world, lo, hi);
            run(&mut sim, 600 * 60);
            let at = pose(&sim, e);
            let lies = crate::physics::lies_in(&sim.world, &at, &log);
            let left = sim.world.resource::<Sheeted>().sheets.surface_at(at.pos.x, at.pos.z);
            println!("the log, afloat at {afloat:.2} m, lies at {:.1},{:.2},{:.1} ten minutes after the tarn was cut ({} of its points on the ground, {:.2} of it in liquid; the sheet's surface there: {left:?})", at.pos.x, at.pos.y, at.pos.z, lies.points, lies.wet);
            // (on the bowl's floor or in the trench: on the ground,
            // wherever it came down, in no more than the film that is
            // still running off the bowl)
            assert!(at.pos.y < afloat - 3.0, "it is at {} m: the tarn stood at {afloat}", at.pos.y);
            assert!(lies.points > 0 && lies.over && lies.wet < 0.3, "{} points on the ground, {} of it in liquid", lies.points, lies.wet);
            let under = (0..400).map(|k| (at.pos.y / v) as i64 - k).find(|&y| edits.voxel([(at.pos.x / v) as i64, y, (at.pos.z / v) as i64]) == STONE).unwrap();
            assert!(at.pos.y - (under + 1) as f64 * v < 1.0, "the ground under its middle is at {} m", (under + 1) as f64 * v);
            assert!(sim.world.get::<Soak>(e).unwrap().sheet, "the world's water is gone from about it, and that is said");
        }
    }
}

// ---- what comes down whole, what lies, and what is left hanging ----

use crate::rubble::{Census, Fallen, Rubble, RubblePlugin, Settling};

/// Stone under a slope that rises `rise` voxels in every hundred along
/// x (0: level ground at height 0), the same all along z.
struct Hill {
    rise: i64,
}

impl Hill {
    fn top(&self, x: i64) -> i64 {
        (x * self.rise).div_euclid(100)
    }
}

impl VoxelSource for Hill {
    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        let (a, b) = (self.top(o[0]), self.top(o[0] + s - 1));
        if o[1] + s <= a.min(b) {
            RegionClass::Solid(STONE)
        } else if o[1] >= a.max(b) {
            RegionClass::Empty
        } else {
            RegionClass::Mixed
        }
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64usize {
            let (x, y) = (o[0] + (i & 3) as i64 * cell, o[1] + ((i >> 2) & 3) as i64 * cell);
            if y < self.top(x) {
                mask |= 1 << i;
                mats[i] = STONE;
            }
        }
        mask
    }
}

/// A trunk `long` voxels long and four through, felt as a felled tree is
/// (`VoxelShape::as_felled`): standing along its y.
fn felled_trunk(long: u32) -> Arc<VoxelShape> {
    let own: Vec<([i32; 3], u8)> = (0..long as i32)
        .flat_map(|y| (0..4).flat_map(move |z| (0..4).map(move |x| ([x, y, z], WOOD))))
        .collect();
    let shape = VoxelShape::of_cells([1, long / 4, 1], 4.0 * VOXEL_M, |_, _, _| WOOD, |_| 600.0).unwrap();
    Arc::new(shape.as_felled(&VoxelShape::points_along(&own, 1, 12), 1.0))
}

/// A trunk ten metres long, let fall along a slope and across it: it
/// comes to rest, on a hillside as steep as thirty-three degrees, and
/// stays where it came to rest. (As a pole of nothing but its outermost
/// points it rolled down a slope of seventeen degrees for good, and slid
/// down one of thirty-three at thirteen metres a second.)
#[test]
fn a_felled_trunk_comes_to_rest_on_a_hillside() {
    for rise in [0i64, 30, 65] {
        for across in [false, true] {
            let mut s = Sim::new(60.0);
            s.add_plugin(PhysicsPlugin {
                config: PhysicsConfig::default(),
                matters: matters(),
                voxels: WorldVoxels::new(Arc::new(Hill { rise }), phases()),
            });
            let rot = if across { Quat::from_rotation_x(1.5) } else { Quat::from_rotation_z(1.5 - (rise as f32 / 100.0).atan()) };
            let at = DVec3::new(10.0, 10.0 * rise as f64 / 100.0 + 1.5, 0.0);
            let e = s.world.spawn(BodyBundle::new(felled_trunk(160), 0, at, rot));
            run(&mut s, 480);
            let lay = pose(&s, e);
            assert!((lay.pos - at).length() < 3.0, "rise {rise}, across {across}: it went {:.1} m", (lay.pos - at).length());
            run(&mut s, 240);
            let (now, v) = (pose(&s, e), *s.world.get::<Velocity>(e).unwrap());
            assert!(
                (now.pos - lay.pos).length() < 0.03 && now.rot.angle_between(lay.rot) < 0.01,
                "rise {rise}, across {across}: it has not come to rest - {:.3} m and {:.3} rad in four seconds",
                (now.pos - lay.pos).length(),
                now.rot.angle_between(lay.rot)
            );
            assert!(v.lin.length() < 0.1 && v.ang.length() < 0.02, "rise {rise}, across {across}: still going at {v:?}");
        }
    }
}

/// Level stone ground, and a model to be felled on it: a trunk 4 x 4
/// voxels through and 96 high in the middle of a box of 2 x 6 x 2 blocks
/// of 16 voxels, with needles round its upper half.
struct Stand;
struct Pine;

impl Pine {
    fn at(p: [i64; 3]) -> u8 {
        let [x, y, z] = p;
        if !(0..96).contains(&y) || !(0..32).contains(&x) || !(0..32).contains(&z) {
            0
        } else if (14..18).contains(&x) && (14..18).contains(&z) {
            WOOD
        } else if y >= 48 && (8..24).contains(&x) && (8..24).contains(&z) {
            NEEDLE
        } else {
            0
        }
    }
}

impl voxel_engine::source::Prefab for Pine {
    fn dims(&self) -> [u32; 3] {
        [2, 6, 2]
    }

    fn sample_block(&self, o: [i64; 3], _cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64i64 {
            let m = Self::at([o[0] + (i & 3), o[1] + ((i >> 2) & 3), o[2] + (i >> 4)]);
            if m != 0 {
                mask |= 1 << i;
                mats[i as usize] = m;
            }
        }
        mask
    }
}

impl VoxelSource for Stand {
    fn instance_block(&self) -> i64 {
        16
    }

    fn prefabs(&self) -> Vec<Arc<dyn voxel_engine::source::Prefab>> {
        vec![Arc::new(Pine)]
    }

    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        Layers { ground: 0, water: 0 }.classify(o, s)
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], n: &mut [f32; 3]) -> u64 {
        Layers { ground: 0, water: 0 }.sample_block(o, cell, mats, n)
    }
}

/// A simulation over `edits` in which what breaks off settles back into
/// them.
fn settling_sim(edits: &Arc<Edited>, phase: [Phase; 256]) -> Sim {
    let mut s = Sim::new(60.0);
    let mut matters = matters();
    matters.0[NEEDLE as usize].phase = phase[NEEDLE as usize];
    s.add_plugin(PhysicsPlugin { config: PhysicsConfig::default(), matters, voxels: WorldVoxels::new(edits.clone(), phase) });
    s.add_plugin(RubblePlugin(Settling {
        edits: edits.clone(),
        after_s: 1.0,
        most: 8,
        changed: Default::default(),
        writing: Default::default(),
        settled: Default::default(),
        stranded: Default::default(),
    }));
    s
}

/// The things `s` has written into the world, each by itself.
fn settled(s: &Sim) -> Arc<crate::fracture::Settled> {
    s.world.resource::<Settling>().settled.clone()
}

/// Twenty trees standing in a crowd, each pushed over its own way: they
/// fall through one another, and every one of them has come to rest ON
/// the ground - lying, still - when it is written into the world; none
/// is written where it stood, or on the way down. (More than eight down
/// at once used to be written after two seconds wherever they then
/// were.)
#[test]
fn a_tree_tipped_over_in_a_crowd_lies_on_the_ground_before_it_is_written() {
    let edits = Arc::new(Edited::new(Arc::new(Stand)));
    let mut s = settling_sim(&edits, post_phases());
    // the tree as a body: felt in cells of four voxels, touching the
    // world with voxels of its trunk
    let own: Vec<([i32; 3], u8)> = (0..96)
        .flat_map(|y| (14..18).flat_map(move |z| (14..18).map(move |x| ([x, y, z], WOOD))))
        .collect();
    let cells = VoxelShape::of_cells(
        [8, 24, 8],
        4.0 * VOXEL_M,
        |x, y, z| if Pine::at([x as i64 * 4 + 2, y as i64 * 4, z as i64 * 4 + 2]) == WOOD { WOOD } else { 0 },
        |_| 600.0,
    )
    .unwrap();
    let tree = Arc::new(cells.as_felled(&VoxelShape::points_along(&own, 1, 12), 0.5));
    assert!(tree.rubble && tree.shell.len() < 100, "it touches the world at {} points", tree.shell.len());
    let mut trees = Vec::new();
    for i in 0..20 {
        let corner = DVec3::new((i % 5) as f64 * 2.5, 0.0, (i / 5) as f64 * 2.5);
        // (each over its own way, about its foot)
        let turn = i as f32 * 2.4;
        let ang = Vec3::new(turn.cos(), 0.0, turn.sin()) * 0.6;
        let e = s.world.spawn(
            BodyBundle::new(tree.clone(), 0, corner + tree.com.as_dvec3(), Quat::IDENTITY)
                .with_velocity(ang.cross(Vec3::new(0.0, tree.com.y, 0.0)), ang),
        );
        s.world.insert(e, Fallen::of(0));
        trees.push(e);
    }
    // where each was, and how fast, a step before; and those written
    let mut before: Vec<Option<(Pose, Velocity)>> = vec![None; trees.len()];
    let mut written = vec![false; trees.len()];
    let began = std::time::Instant::now();
    // (steps taken while no tree was being worked out: those are the
    // simulation's own time; the others wait on a thread)
    let mut steps = 0;
    loop {
        assert!(
            steps < 60 * 60 && began.elapsed().as_secs() < 120,
            "after {steps} steps and {:.0} s, {} of them are written; the rest: {:?}",
            began.elapsed().as_secs_f32(),
            written.iter().filter(|w| **w).count(),
            trees
                .iter()
                .zip(&written)
                .filter(|(_, w)| !**w)
                .map(|(e, _)| (pose(&s, *e).pos, *s.world.get::<Velocity>(*e).unwrap(), *s.world.get::<Fallen>(*e).unwrap()))
                .collect::<Vec<_>>()
        );
        s.step();
        let mut working = false;
        for (k, &e) in trees.iter().enumerate() {
            let stage = s.world.get::<Fallen>(e).map(|f| f.stage);
            working |= stage == Some(1);
            if !written[k] && stage != Some(0) && stage != Some(1) {
                // written in this step (or gone, which it is not before)
                written[k] = true;
                let (was, v) = before[k].expect("none is written in its first step");
                assert!(was.pos.y < 0.5, "tree {k} was written with its middle {:.2} m up", was.pos.y);
                assert!((was.rot * Vec3::Y).y.abs() < 0.2, "tree {k} was written leaning: its trunk {:?}", was.rot * Vec3::Y);
                assert!(v.lin.length() < 0.15 && v.ang.length() < 0.15, "tree {k} was written moving: {v:?}");
            }
            if !written[k] {
                before[k] = Some((pose(&s, e), *s.world.get::<Velocity>(e).unwrap()));
            }
        }
        if written.iter().all(|w| *w) {
            break;
        }
        // (the working out of where a tree lies is a thread's: the
        // steps wait for it, as a second of them is no time at all here)
        if working {
            std::thread::sleep(std::time::Duration::from_micros(300));
        } else {
            steps += 1;
        }
    }
    {
        let census = s.world.resource::<Census>();
        assert_eq!(census.written[1], 20);
        assert_eq!((census.moving[1], census.unheld[1], census.adrift[1]), (0, 0, 0), "moving, with nothing under them, in the air");
    }
    // their trunks are in the world, on the ground: none of it higher
    // than a trunk lying across another
    let (mut wood, mut top) = (0, 0);
    for z in -120..260i64 {
        for y in 0..100i64 {
            for x in -120..300i64 {
                if edits.voxel([x, y, z]) == WOOD {
                    wood += 1;
                    top = top.max(y);
                }
            }
        }
    }
    assert!(wood > 20 * 96 * 16 * 6 / 10, "{wood} voxels of trunk in the world, of twenty trunks of 1536");
    assert!(top < 16, "trunk as high as {top} voxels up");
}

/// A piece that came to rest on a crate is asleep, and is not written
/// into the world where it lies - the crate is no ground; when the crate
/// is taken away it wakes, falls, and is written on the ground.
#[test]
fn a_piece_asleep_on_a_body_that_is_removed_falls() {
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 0 })));
    let mut s = settling_sim(&edits, phases());
    let c = put(&mut s, &wood_crate(), [3.0, 0.375, 3.0]);
    let piece = Arc::new(VoxelShape::cuboid([6, 6, 6], STONE, 2600.0).as_rubble());
    let e = s.world.spawn(BodyBundle::new(piece, 0, DVec3::new(3.0, 0.75 + 0.19 + 0.05, 3.0), Quat::IDENTITY));
    s.world.insert(e, Rubble::default());
    // (and a ball that is no rubble on a crate of its own: nothing would
    // ever ask how it lies)
    let c2 = put(&mut s, &wood_crate(), [6.0, 0.375, 6.0]);
    let ball = put(&mut s, &stone_ball(), [6.0, 0.75 + 0.375 + 0.05, 6.0]);
    run(&mut s, 400);
    assert!(s.world.is_alive(e), "the piece is still a body: what it lies on is one");
    let on = pose(&s, e).pos.y;
    assert!((on - (0.75 + 0.1875)).abs() < 0.03, "it lies on the crate, its middle {on:.3} m up");
    assert!(s.world.resource::<Census>().refused[0] > 0, "it was asked, and not written");
    assert_eq!(s.world.resource::<Census>().written[0], 0);
    // (asleep, by now or in a moment)
    for _ in 0..120 {
        if s.world.get::<Sleep>(e).unwrap().asleep {
            break;
        }
        s.step();
    }
    assert!(s.world.get::<Sleep>(e).unwrap().asleep, "it sleeps there");
    let ball_on = pose(&s, ball).pos.y;
    assert!(s.world.get::<Sleep>(ball).unwrap().asleep && (ball_on - 1.125).abs() < 0.03, "the ball sleeps on its crate, at {ball_on:.3} m");
    s.world.despawn(c);
    s.world.despawn(c2);
    run(&mut s, 60);
    let fell = on - pose(&s, e).pos.y;
    assert!((fell - 0.75).abs() < 0.05, "a second after the crate went it has fallen {fell:.3} m of 0.75");
    let fell = ball_on - pose(&s, ball).pos.y;
    assert!((fell - 0.75).abs() < 0.05, "... and the ball {fell:.3} m of 0.75");
    run(&mut s, 240);
    assert!(!s.world.is_alive(e), "... and on the ground it is ground");
    let census = s.world.resource::<Census>();
    assert_eq!((census.written[0], census.moving[0], census.unheld[0]), (1, 0, 0));
    let c = [(3.0 / VOXEL_M) as i64, 0, (3.0 / VOXEL_M) as i64];
    let (mut stone, mut top) = (0, 0);
    for z in -8..8 {
        for y in 0..24 {
            for x in -8..8 {
                if edits.voxel([c[0] + x, y, c[2] + z]) == STONE {
                    stone += 1;
                    top = top.max(y);
                }
            }
        }
    }
    assert!((stone - 216i64).abs() < 40 && top < 8, "{stone} voxels of it in the world, up to {top} voxels up");
}

/// Every voxel of `lo..=hi` made `m`.
fn set(edits: &Edited, lo: [i64; 3], hi: [i64; 3], m: u8) {
    edits.edit(|l| {
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    l.set([x, y, z], m);
                }
            }
        }
    });
}

/// The cells of four voxels the voxels `lo..=hi` are in.
fn cells_of(lo: [i64; 3], hi: [i64; 3]) -> Vec<[i64; 3]> {
    let (a, b) = (lo.map(|v| v >> 2), hi.map(|v| v >> 2));
    (a[2]..=b[2]).flat_map(|z| (a[1]..=b[1]).flat_map(move |y| (a[0]..=b[0]).map(move |x| [x, y, z]))).collect()
}

/// A pit dug round a block of the ground: the block stands while a stalk
/// of it reaches the pit's floor, and while a beam of it reaches the
/// pit's side; cut through, it is an island - found, taken out of the
/// world, let fall as pieces, and ground again on the floor of the pit.
#[test]
fn a_block_of_the_ground_left_hanging_by_a_dig_comes_down() {
    use crate::fracture::{islands, Reader, DEEP};
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 0 })));
    let phase = phases();
    // the pit: 40 voxels square and 28 deep; in it a block of 16 each
    // way, its top at the surface, on a stalk and with a beam to the side
    let (pit_lo, pit_hi) = ([-12, -28, -12], [27, -1, 27]);
    set(&edits, pit_lo, pit_hi, 0);
    set(&edits, [0, -16, 0], [15, -1, 15], STONE);
    set(&edits, [6, -28, 6], [9, -17, 9], STONE);
    set(&edits, [16, -8, 6], [27, -5, 9], STONE);
    let about = || cells_of([-16, -32, -16], [31, 3, 31]);
    let hangs = |edits: &Edited| islands(&mut Reader::over(edits, &phase), &mut about().into_iter(), None, DEEP, 4096, 1000);
    assert!(hangs(&edits).is_empty(), "it stands on its stalk and by its beam");
    set(&edits, [6, -20, 6], [9, -18, 9], 0);
    assert!(hangs(&edits).is_empty(), "the stalk cut: it stands by its beam, from the pit's side");
    set(&edits, [20, -8, 6], [23, -5, 9], 0);
    let found = hangs(&edits);
    assert_eq!(found.len(), 1, "the beam cut too: one thing hangs");
    let island = &found[0];
    // the block, what is left on it of the stalk and of the beam
    assert_eq!(island.solid.len(), 16 * 16 * 16 + 4 * 4 + 4 * 4 * 4);
    assert_eq!(island.ground, 0, "(what was put there is not the ground)");
    assert!(island.solid.iter().all(|(p, m)| *m == STONE && p[1] >= -17 && p[0] < 20));
    // ... and a thing too large to be broken up is left where it is
    assert!(islands(&mut Reader::over(&edits, &phase), &mut about().into_iter(), None, DEEP, 40, 1000).is_empty());

    // It is taken out of the world and comes down in pieces of eight
    // voxels each way, as a dig's own rubble does.
    let mut s = settling_sim(&edits, phase);
    edits.edit(|l| {
        for (p, _) in &island.solid {
            l.set(*p, 0);
        }
    });
    world_changed(&mut s.world, pit_lo, pit_hi);
    let mut grids: std::collections::HashMap<[i64; 3], Box<[u8; 512]>> = Default::default();
    for (p, m) in &island.solid {
        let (k, l) = (p.map(|v| v.div_euclid(8)), p.map(|v| v.rem_euclid(8) as usize));
        grids.entry(k).or_insert_with(|| Box::new([0; 512]))[l[0] + 8 * (l[1] + 8 * l[2])] = *m;
    }
    let mut pieces = Vec::new();
    for (k, grid) in grids {
        let Some(shape) = VoxelShape::from_fn([8, 8, 8], |x, y, z| grid[(x + 8 * (y + 8 * z)) as usize], |_| 2600.0) else { continue };
        let shape = Arc::new(shape.as_rubble());
        let at = DVec3::new(k[0] as f64, k[1] as f64, k[2] as f64) * 8.0 * VOXEL_M as f64 + shape.com.as_dvec3();
        let e = s.world.spawn(BodyBundle::new(shape, 0, at, Quat::IDENTITY));
        s.world.insert(e, Rubble::default());
        pieces.push(e);
    }
    assert!(pieces.len() >= 8);
    run(&mut s, 600);
    assert!(pieces.iter().all(|e| !s.world.is_alive(*e)), "every piece of it has come to rest and is ground again");
    {
        let census = s.world.resource::<Census>();
        assert_eq!((census.moving[0], census.unheld[0]), (0, 0), "none written moving, or with nothing under it");
    }
    // nothing of it is left where it hung; it lies on the floor of the
    // pit, twelve voxels under where its underside was
    let (mut lying, mut top) = (0, i64::MIN);
    for z in pit_lo[2]..=pit_hi[2] {
        for y in pit_lo[1]..=pit_hi[1] + 8 {
            for x in pit_lo[0]..=19 {
                if edits.voxel([x, y, z]) == STONE && !((6..10).contains(&x) && (6..10).contains(&z) && y <= -21) {
                    lying += 1;
                    top = top.max(y);
                }
            }
        }
    }
    assert!(lying > 1500, "{lying} voxels of it lie in the pit");
    assert!(top < -28 + 16 + 4, "the highest of it is at {top}: the floor is at -28, and it hung from -16 up");
    assert_eq!(settled(&s).hanging(&edits, &phase), [0, 0]);
}

/// The ground itself, cut round: a lump of it with a post standing on
/// it hangs, where the post alone, the ground under it whole, does not.
/// The lump is an island - the ground only: what the world's source set
/// on it is no part of it - and the post, found when the lump has gone,
/// is a thing of its own with its needles. And the cells of a ball's
/// rim are every cell a voxel of its rim is in.
#[test]
fn a_lump_of_the_ground_cut_round_hangs_with_what_stands_on_it() {
    use crate::fracture::{cut_loose, islands, rim_cells_of_ball, rim_of_ball, Limits, Reader, DEEP};
    let edits = Edited::new(Arc::new(Post { tall: 40 }));
    let phase = post_phases();
    let about = || cells_of([-20, -24, -20], [23, 43, 23]);
    assert!(islands(&mut Reader::over(&edits, &phase), &mut about().into_iter(), None, DEEP, 4096, 10_000).is_empty());
    // a trench round the post's foot, eight voxels deep: the lump it
    // leaves is still of the ground under it
    for (lo, hi) in [([-12, -8, -12], [-5, -1, 15]), ([8, -8, -12], [15, -1, 15]), ([-4, -8, -12], [7, -1, -5]), ([-4, -8, 8], [7, -1, 15])] {
        set(&edits, lo, hi, 0);
    }
    assert!(islands(&mut Reader::over(&edits, &phase), &mut about().into_iter(), None, DEEP, 4096, 10_000).is_empty());
    // ... and cut under
    set(&edits, [-12, -12, -12], [15, -9, 15], 0);
    let found = islands(&mut Reader::over(&edits, &phase), &mut about().into_iter(), None, DEEP, 4096, 10_000);
    assert_eq!(found.len(), 1);
    let island = &found[0];
    assert_eq!(island.ground, 12 * 8 * 12, "the lump");
    assert_eq!(island.solid.len(), island.ground, "... and nothing of the post, which is the world's own");
    assert!(island.solid.iter().all(|(p, m)| *m == STONE && (-8..0).contains(&p[1])));
    assert!(island.hung && island.slight.is_empty());

    // A spadeful taken beside it - a ball that touches neither - and
    // all of it comes loose: the lump, and the post that stood on it.
    let ball = ([-8.0, -4.0, 2.0], 2.5);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    let limits = Limits { solid: 60_000, slight: 100_000, cells: 4096, deep: DEEP };
    let cut = cut_loose(&edits, &phase, None, Some(ball), None, &limits);
    assert_eq!(cut.things.len(), 2, "the lump and the post");
    let (lump, post) = (&cut.things[0], &cut.things[1]);
    assert_eq!((lump.ground, lump.solid.len()), (12 * 8 * 12, 12 * 8 * 12));
    assert_eq!((post.ground, post.solid.len()), (0, 4 * 4 * 40));
    assert!(post.solid.iter().all(|(p, m)| *m == WOOD && p[1] >= 0));
    assert_eq!(post.slight.len(), 10 * 10 * 6 - 4 * 4 * 6, "the needles");
    assert!(lump.hung && post.hung, "neither was cut through: they drop where they are");
    // ... and is out of the world
    assert!((0..40).all(|y| edits.voxel([1, y, 1]) == 0) && edits.voxel([1, -3, 1]) == 0);
    assert_eq!(edits.voxel([1, -13, 1]), STONE);

    for (c, r) in [([3.3, -7.0, 10.6], 9.4), ([100.5, 3.2, -40.1], 41.0)] {
        let cells: std::collections::HashSet<[i64; 3]> = rim_cells_of_ball(c, r, 2.0).into_iter().collect();
        assert!(rim_of_ball(c, r, 2.0).all(|p| cells.contains(&p.map(|v| v >> 2))));
        // (and few besides: no more cells than the rim has voxels)
        assert!(cells.len() <= rim_of_ball(c, r, 2.0).count());
    }
}

// ---- each thing by itself: trees whose boughs touch, what stood on a
// lump, what was written, what bears ----

use crate::fracture::{cut_loose, Limits, Loose, DEEP};

/// A tree for a grove: a trunk 4 x 4 voxels through and 96 high in the
/// middle of a box of 3 x 6 x 3 blocks of 16 voxels; a bough right
/// across the box - a line of wood one voxel through, from side to side
/// along x, `bough` voxels up - with needles beside it all along; and a
/// cuff of needles round its top.
struct Limbed {
    bough: i64,
}

impl Limbed {
    fn at(&self, p: [i64; 3]) -> u8 {
        let [x, y, z] = p;
        if !(0..48).contains(&x) || !(0..96).contains(&y) || !(0..48).contains(&z) {
            0
        } else if (22..26).contains(&x) && (22..26).contains(&z) {
            WOOD
        } else if y == self.bough && z == 24 {
            WOOD
        } else if y == self.bough && z == 25 {
            NEEDLE
        } else if y >= 80 && (16..32).contains(&x) && (16..32).contains(&z) {
            NEEDLE
        } else {
            0
        }
    }

    /// Its voxels of the material `m`, from its corner.
    fn voxels(&self, m: u8) -> Vec<[i64; 3]> {
        let all = (0..96i64).flat_map(|y| (0..48i64).flat_map(move |z| (0..48i64).map(move |x| [x, y, z])));
        all.filter(|p| self.at(*p) == m).collect()
    }
}

impl voxel_engine::source::Prefab for Limbed {
    fn dims(&self) -> [u32; 3] {
        [3, 6, 3]
    }

    fn sample_block(&self, o: [i64; 3], _cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64i64 {
            let m = self.at([o[0] + (i & 3), o[1] + ((i >> 2) & 3), o[2] + (i >> 4)]);
            if m != 0 {
                mask |= 1 << i;
                mats[i as usize] = m;
            }
        }
        mask
    }
}

/// Level stone ground, and two such trees on it, two metres apart: the
/// one with its bough 40 voxels up, at the origin, the other with its
/// bough 41 up, so near that the boughs lie one on the other for a
/// metre of their length - in a block that is neither tree's alone.
struct Grove;

/// (which model, and the corner it stands from)
const GROVE: [(u32, [i64; 3]); 2] = [(0, [0, 0, 0]), (1, [32, 0, 0])];

impl Grove {
    fn model(k: u32) -> Limbed {
        Limbed { bough: 40 + k as i64 }
    }

    fn at(p: [i64; 3]) -> u8 {
        if p[1] < 0 {
            return STONE;
        }
        GROVE.iter().map(|(k, c)| Self::model(*k).at([p[0] - c[0], p[1] - c[1], p[2] - c[2]])).find(|m| *m != 0).unwrap_or(0)
    }

    /// How many voxels of the material `m` of the tree `k` are in the
    /// world `edits`, where the tree has them.
    fn left(edits: &Edited, k: usize, m: u8) -> usize {
        let c = GROVE[k].1;
        Self::model(k as u32).voxels(m).iter().filter(|p| edits.voxel([p[0] + c[0], p[1] + c[1], p[2] + c[2]]) == m).count()
    }
}

impl VoxelSource for Grove {
    fn instance_block(&self) -> i64 {
        16
    }

    fn prefabs(&self) -> Vec<Arc<dyn voxel_engine::source::Prefab>> {
        vec![Arc::new(Self::model(0)), Arc::new(Self::model(1))]
    }

    fn instance_at(&self, o: [i64; 3]) -> Option<voxel_engine::source::InstanceRef> {
        if o[1] < 0 {
            return None;
        }
        // (the trees that have a voxel in the block: one, and it is its own)
        let mut here = GROVE.iter().filter(|(k, c)| {
            let model = Self::model(*k);
            (0..4096i64).any(|i| model.at([o[0] + (i & 15) - c[0], o[1] + ((i >> 4) & 15) - c[1], o[2] + (i >> 8) - c[2]]) != 0)
        });
        match (here.next(), here.next()) {
            (Some((k, c)), None) => {
                Some(voxel_engine::source::InstanceRef { prefab: *k, block: [0, 1, 2].map(|a| ((o[a] - c[a]) / 16) as u32) })
            }
            _ => None,
        }
    }

    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        if o[1] + s <= 0 {
            RegionClass::Solid(STONE)
        } else if o[1] >= 0 && (o[1] >= 96 || o[0] >= 80 || o[0] + s <= 0 || o[2] >= 48 || o[2] + s <= 0) {
            RegionClass::Empty
        } else {
            RegionClass::Mixed
        }
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64i64 {
            let m = Self::at([o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell, o[2] + (i >> 4) * cell]);
            if m != 0 {
                mask |= 1 << i;
                mats[i as usize] = m;
            }
        }
        mask
    }

    fn grounded(&self, o: [i64; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64i64 {
            if o[1] + ((i >> 2) & 3) < 0 {
                mask |= 1 << i;
            }
        }
        mask
    }
}

const LIMITS: Limits = Limits { solid: 60_000, slight: 100_000, cells: 4096, deep: DEEP };

/// A tree cut through comes down by itself, whole, with its own needles
/// - though its bough lies on its neighbour's for a metre. (Followed
/// wherever voxels touch, the two were one thing: it reached the ground
/// by the neighbour's roots, and either hung there or took the
/// neighbour down with it; and whatever needles touched its own went
/// with it, the neighbour's too.)
#[test]
fn a_tree_cut_through_comes_down_by_itself_though_its_bough_touches_its_neighbours() {
    let edits = Edited::new(Arc::new(Grove));
    let phase = post_phases();
    let (wood, needles) = ([0, 1].map(|k| Grove::left(&edits, k, WOOD)), [0, 1].map(|k| Grove::left(&edits, k, NEEDLE)));
    assert!(wood[0] > 16 * 96 && needles[0] > 1000 && wood[1] == wood[0]);
    // (they touch: the one's bough lies on the other's)
    assert_eq!((edits.voxel([40, 40, 24]), edits.voxel([40, 41, 24])), (WOOD, WOOD));
    // nothing is loose as they stand
    let all = (0..96i64).flat_map(|y| (0..48i64).flat_map(move |z| (0..80i64).map(move |x| [x, y, z])));
    assert!(crate::fracture::loose_in(&mut crate::fracture::Reader::over(&edits, &phase), &mut all.clone(), None, 60_000, 100_000).is_empty());
    // a ball through the first one's trunk, low down
    let ball = ([24.0, 8.0, 24.0], 6.0);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    let cut = cut_loose(&edits, &phase, None, Some(ball), None, &LIMITS);
    let solid: Vec<&Loose> = cut.things.iter().filter(|t| !t.solid.is_empty()).collect();
    assert_eq!(solid.len(), 1, "one thing comes loose: what is left of the tree above the cut");
    let top = solid[0];
    assert_eq!(top.of, Some((0, [0, 0, 0])), "it is known for the tree it is of");
    assert!(!top.hung);
    // (the ball took the trunk from 2 to 13 voxels up, all of it)
    assert_eq!(top.solid.len(), wood[0] - 16 * 14, "all of its wood above the cut, its bough too");
    assert!(top.solid.iter().all(|(p, m)| *m == WOOD && p[1] >= 14 && Grove::model(0).at(*p) == WOOD), "... and none of its neighbour's");
    assert_eq!(top.slight.len(), needles[0], "its needles go with it");
    assert_eq!(cut.things.len(), 1);
    // it is out of the world but for its stump; its neighbour stands as it stood
    assert_eq!((Grove::left(&edits, 0, WOOD), Grove::left(&edits, 0, NEEDLE)), (16 * 2, 0));
    assert_eq!((Grove::left(&edits, 1, WOOD), Grove::left(&edits, 1, NEEDLE)), (wood[1], needles[1]));
}

/// A lump of the ground cut round, a tree standing on it with rubble
/// lying against its foot, its bough on its neighbour's: the lump drops
/// with the rubble, and the tree is a thing of its own - all of it, and
/// nothing but it - to come down whole. The neighbour stands. (The lump
/// was held up through the boughs by the neighbour's roots; or, with no
/// neighbour, everything on it was made one thing: a tree with rubble
/// at its foot came down in pieces.)
#[test]
fn what_stood_on_a_lump_that_hangs_is_each_thing_by_itself() {
    let edits = Edited::new(Arc::new(Grove));
    let phase = post_phases();
    let (wood, needles) = ([0, 1].map(|k| Grove::left(&edits, k, WOOD)), [0, 1].map(|k| Grove::left(&edits, k, NEEDLE)));
    // rubble against the first tree's foot (put there: not the world's own)
    set(&edits, [26, 0, 22], [29, 3, 25], STONE);
    // a trench round the lump it stands on - 16 voxels square, 8 deep -
    // and the lump cut under
    for (lo, hi) in [([8, -8, 8], [15, -1, 39]), ([32, -8, 8], [39, -1, 39]), ([16, -8, 8], [31, -1, 15]), ([16, -8, 32], [31, -1, 39])] {
        set(&edits, lo, hi, 0);
    }
    set(&edits, [8, -12, 8], [39, -9, 39], 0);
    // a spadeful of air taken in the trench beside it
    let ball = ([12.0, -4.0, 24.0], 2.5);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    let cut = cut_loose(&edits, &phase, None, Some(ball), None, &LIMITS);
    assert_eq!(cut.things.len(), 2, "the lump, and the tree");
    let (lump, tree) = (&cut.things[0], &cut.things[1]);
    assert_eq!(lump.ground, 16 * 8 * 16);
    assert_eq!(lump.solid.len() - lump.ground, 4 * 4 * 4, "the rubble goes with the lump it lay on");
    assert!(lump.solid.iter().all(|(_, m)| *m == STONE) && lump.hung && lump.of.is_none());
    assert_eq!(tree.of, Some((0, [0, 0, 0])));
    assert_eq!((tree.solid.len(), tree.slight.len()), (wood[0], needles[0]), "all of the tree, and its needles");
    assert!(tree.solid.iter().all(|(p, m)| *m == WOOD && Grove::model(0).at(*p) == WOOD), "... and nothing but the tree");
    assert!(tree.hung, "it was not cut: it goes down with what it stood on");
    assert_eq!((Grove::left(&edits, 0, WOOD), Grove::left(&edits, 0, NEEDLE)), (0, 0));
    assert_eq!((Grove::left(&edits, 1, WOOD), Grove::left(&edits, 1, NEEDLE)), (wood[1], needles[1]), "the neighbour stands as it stood");
}

/// The needles of a top whose wood a ball took are left with nothing to
/// hang on, and go: nothing solid is left of them to be found loose.
/// (They stood in the air over the crater for good.) Those that still
/// hang on wood that stands are left.
#[test]
fn needles_left_with_nothing_to_hang_on_are_adrift() {
    let edits = Edited::new(Arc::new(Post { tall: 40 }));
    let phase = post_phases();
    let needles = |edits: &Edited| {
        let all = (30..42i64).flat_map(|y| (-4..8i64).flat_map(move |z| (-4..8i64).map(move |x| [x, y, z])));
        all.filter(|p| edits.voxel(*p) == NEEDLE).count()
    };
    assert_eq!(needles(&edits), 10 * 10 * 6 - 4 * 4 * 6);
    // a ball about the top of the post: it takes the wood the cuff of
    // needles is round, and the middle of the cuff
    let ball = ([2.0, 37.0, 2.0], 4.2);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    let left = needles(&edits);
    assert!(left > 100, "{left} needles are left about the ball");
    assert!((33..40).all(|y| edits.voxel([1, y, 1]) == 0) && edits.voxel([1, 31, 1]) == WOOD);
    let cut = cut_loose(&edits, &phase, None, Some(ball), None, &LIMITS);
    assert!(!cut.things.is_empty() && cut.things.iter().all(|t| t.solid.is_empty()), "nothing solid came loose");
    assert_eq!(cut.things.iter().map(|t| t.slight.len()).sum::<usize>(), left, "every needle left is adrift");
    assert_eq!(needles(&edits), 0, "... and out of the world");
    assert_eq!(edits.voxel([1, 31, 1]), WOOD, "the post stands");

    // ... but a ball that only bites into the cuff from the side leaves
    // the rest of it on the post
    let edits = Edited::new(Arc::new(Post { tall: 40 }));
    let ball = ([8.0, 37.0, 2.0], 3.0);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    let left = needles(&edits);
    assert!(left < 10 * 10 * 6 - 4 * 4 * 6 && left > 300);
    assert!(cut_loose(&edits, &phase, None, Some(ball), None, &LIMITS).things.is_empty());
    assert_eq!(needles(&edits), left);
}

/// A lump of the ground with more of itself under it than a lump was
/// taken to have - a column six metres high, cut round and cut under -
/// hangs, and is found where ground is taken for deep only deeper than
/// that; and a lump a search left, for being more than it follows, is
/// found by the asking at a test's end.
#[test]
fn a_tall_lump_of_the_ground_hangs_and_what_a_search_leaves_is_found() {
    use crate::fracture::{islands, left_hanging, Reader};
    let edits = Edited::new(Arc::new(Layers { ground: 0, water: 0 }));
    let phase = phases();
    // a moat round a column 16 voxels square and 100 high, and the
    // column cut under
    for (lo, hi) in [([-8, -100, -8], [-1, -1, 23]), ([16, -100, -8], [23, -1, 23]), ([0, -100, -8], [15, -1, -1]), ([0, -100, 16], [15, -1, 23])] {
        set(&edits, lo, hi, 0);
    }
    set(&edits, [-8, -104, -8], [23, -101, 23], 0);
    let about = || cells_of([-12, -108, -12], [27, 3, 27]);
    // (four metres of itself under its top: taken to stand, as it was)
    assert!(islands(&mut Reader::over(&edits, &phase), &mut about().into_iter(), None, DEEP, 16_384, 0).is_empty());
    let found = islands(&mut Reader::over(&edits, &phase), &mut about().into_iter(), None, 2 * DEEP, 16_384, 0);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].ground, found[0].solid.len()), (16 * 16 * 100, 16 * 16 * 100));
    // a ball taken in the moat beside it; a search that follows a lump
    // no further than 40 cells leaves it, and the asking finds it
    let ball = ([-4.0, -50.0, 8.0], 3.0);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    let small = Limits { cells: 40, deep: 2 * DEEP, ..LIMITS };
    assert!(cut_loose(&edits, &phase, None, Some(ball), None, &small).things.is_empty());
    let (things, lumps) = left_hanging(&edits, &phase, None, &[ball], &small);
    assert!(things.is_empty() && lumps.len() == 1, "the lump is said to be left: {lumps:?}");
    // ... and one that follows it to its end takes it, and nothing is left
    let cut = cut_loose(&edits, &phase, None, Some(ball), None, &Limits { deep: 2 * DEEP, cells: 16_384, ..LIMITS });
    assert_eq!(cut.things.len(), 1);
    assert_eq!(cut.things[0].solid.len(), 16 * 16 * 100);
    let (things, lumps) = left_hanging(&edits, &phase, None, &[ball], &small);
    assert!(things.is_empty() && lumps.is_empty());
    assert_eq!(edits.voxel([8, -50, 8]), 0);
}

/// Rubble is borne by what has some body to it, not by a bough: a lump
/// let fall edge-on along a line of wood one voxel through - on which,
/// kept from rolling, it came to rest and was written, two metres up -
/// goes through it and lies on the ground; one let fall on a slab lies
/// on the slab.
#[test]
fn rubble_falls_through_a_bough_and_lies_on_the_ground() {
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 0 })));
    set(&edits, [0, 32, 20], [60, 32, 20], WOOD);
    set(&edits, [0, 32, 52], [60, 35, 75], WOOD);
    {
        let mut voxels = WorldVoxels::new(edits.clone(), phases());
        let win = voxels.window([0, -16, 0], [79, 47, 79]);
        let at = |p: [i64; 3]| IVec3::new((p[0] - win.base[0]) as i32, (p[1] - win.base[1]) as i32, (p[2] - win.base[2]) as i32);
        assert!(win.solid(at([30, 32, 20])) && !win.bears(at([30, 32, 20])), "a bough is there, and bears nothing");
        assert!(win.bears(at([30, 35, 60])) && win.bears(at([31, 35, 64])), "a slab bears");
        assert!(win.bears(at([30, -1, 30])) && win.bears(at([31, -1, 33])) && win.bears(at([30, -9, 30])), "the ground bears");
        assert!(!win.bears(at([30, 5, 30])), "air bears nothing");
        let mut r = crate::fracture::Reader::over(&edits, &phases());
        assert!(!r.bears([30, 32, 20]) && r.bears([30, 35, 60]) && r.bears([30, -1, 30]) && r.bears([16, -1, 16]));
    }
    let mut s = settling_sim(&edits, phases());
    let v = VOXEL_M as f64;
    let piece = || Arc::new(VoxelShape::cuboid([6, 6, 6], STONE, 2600.0).as_rubble());
    // (turned an eighth about x: its lowest edge lies along the bough)
    let on_bough = s.world.spawn(BodyBundle::new(piece(), 0, DVec3::new(30.0 * v, 40.0 * v, 20.5 * v), Quat::from_rotation_x(std::f32::consts::FRAC_PI_4)));
    let on_slab = s.world.spawn(BodyBundle::new(piece(), 0, DVec3::new(30.0 * v, 42.0 * v, 64.0 * v), Quat::IDENTITY));
    for e in [on_bough, on_slab] {
        s.world.insert(e, Rubble::default());
    }
    run(&mut s, 600);
    assert!(!s.world.is_alive(on_bough) && !s.world.is_alive(on_slab), "both have come to rest and are written");
    {
        let census = s.world.resource::<Census>();
        assert_eq!((census.written[0], census.moving[0], census.unheld[0]), (2, 0, 0));
    }
    let stone = |lo: [i64; 3], hi: [i64; 3]| {
        let all = (lo[1]..=hi[1]).flat_map(|y| (lo[2]..=hi[2]).flat_map(move |z| (lo[0]..=hi[0]).map(move |x| [x, y, z])));
        all.filter(|p| edits.voxel(*p) == STONE).count()
    };
    assert_eq!(stone([10, 8, 0], [50, 47, 45]), 0, "nothing of the one is left up by the bough");
    assert!(stone([10, 0, 0], [50, 7, 45]) > 150, "it lies on the ground under it");
    assert!(stone([10, 36, 52], [50, 44, 75]) > 150, "the other lies on the slab");
    assert_eq!(settled(&s).hanging(&edits, &phases()), [0, 0]);
}

/// A post to be cut twice, whose top - the block of it 20 voxels up -
/// the first to ask about has to wait at for a second asker (or a third
/// of a second): two searches that go on at once have both read the top
/// before either takes anything out of the world.
struct Gate {
    post: Post,
    askers: std::sync::Mutex<(usize, bool)>,
    come: std::sync::Condvar,
}

impl VoxelSource for Gate {
    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        self.post.classify(o, s)
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], n: &mut [f32; 3]) -> u64 {
        if cell == 1 && o == [0, 20, 0] {
            let mut askers = self.askers.lock().unwrap();
            askers.0 += 1;
            if askers.0 >= 2 {
                askers.1 = true;
                self.come.notify_all();
            }
            while !askers.1 {
                let (back, wait) = self.come.wait_timeout(askers, std::time::Duration::from_millis(330)).unwrap();
                askers = back;
                askers.1 |= wait.timed_out();
            }
        }
        self.post.sample_block(o, cell, mats, n)
    }

    fn grounded(&self, o: [i64; 3]) -> u64 {
        self.post.grounded(o)
    }
}

/// Two digs side by side, their searches begun at once - the one cuts
/// the post through, the other takes a notch out of it higher up: what
/// is over the cut is at the rim of both, and comes loose once. (Each
/// read the world before the other had taken anything out of it, each
/// found the same top loose, and each sent it to come down.)
#[test]
fn two_searches_at_once_do_not_both_take_the_same_thing() {
    let gate = Gate { post: Post { tall: 40 }, askers: Default::default(), come: Default::default() };
    let edits = Arc::new(Edited::new(Arc::new(gate)));
    let phase = post_phases();
    let settled = Arc::new(crate::fracture::Settled::default());
    let balls = [([2.0, 6.0, 2.0], 3.5), ([5.5, 14.0, 2.0], 3.0)];
    for ball in balls {
        edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    }
    let searches: Vec<_> = balls
        .into_iter()
        .map(|ball| {
            let (edits, settled) = (edits.clone(), settled.clone());
            std::thread::spawn(move || cut_loose(&edits, &phase, Some(&settled), Some(ball), None, &LIMITS))
        })
        .collect();
    let cuts: Vec<_> = searches.into_iter().map(|s| s.join().unwrap()).collect();
    let all: Vec<[i64; 3]> = cuts.iter().flat_map(|c| &c.things).flat_map(|t| t.solid.iter().map(|s| s.0)).collect();
    let once: std::collections::HashSet<[i64; 3]> = all.iter().copied().collect();
    assert_eq!(all.len(), once.len(), "no voxel came loose twice");
    // all of the post above the cut: 30 voxels of its height, but for
    // the notch
    assert!(once.len() > 16 * 30 - 40 && once.iter().all(|p| p[1] > 8), "{} voxels came loose", once.len());
    assert!((10..40).all(|y| once.contains(&[1, y, 1])) && edits.voxel([1, 30, 1]) == 0);
    assert_eq!(edits.voxel([1, 0, 1]), WOOD, "the stump stands");
}

/// The pine of [`Stand`] as a body come down whole.
fn felled_pine() -> Arc<VoxelShape> {
    let own: Vec<([i32; 3], u8)> = (0..96)
        .flat_map(|y| (14..18).flat_map(move |z| (14..18).map(move |x| ([x, y, z], WOOD))))
        .collect();
    let cells = VoxelShape::of_cells(
        [8, 24, 8],
        4.0 * VOXEL_M,
        |x, y, z| if Pine::at([x as i64 * 4 + 2, y as i64 * 4, z as i64 * 4 + 2]) == WOOD { WOOD } else { 0 },
        |_| 600.0,
    )
    .unwrap();
    Arc::new(cells.as_felled(&VoxelShape::points_along(&own, 1, 12), 0.5))
}

/// A felled pine laid on the level ground of `Stand` at `x`, `z`
/// (metres), along x: in the simulation `s`, to be written when it has
/// lain its while.
fn lay_pine(s: &mut Sim, x: f64, z: f64) -> Entity {
    let e = s.world.spawn(BodyBundle::new(felled_pine(), 0, DVec3::new(x, 0.2, z), Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)));
    s.world.insert(e, Fallen::of(0));
    e
}

/// Step until the tree `e` is at `stage` (a minute of steps at the
/// most; the working out of where it lies is a thread's, which the
/// steps wait for).
fn until_stage(s: &mut Sim, e: Entity, stage: u8) {
    for _ in 0..3600 {
        let now = s.world.get::<Fallen>(e).map(|f| f.stage);
        if now == Some(stage) {
            return;
        }
        assert!(now.is_some(), "the tree is gone before it came to stage {stage}");
        if now == Some(1) {
            std::thread::sleep(std::time::Duration::from_micros(300));
        }
        s.step();
    }
    panic!("the tree never came to stage {stage}: {:?}", s.world.get::<Fallen>(e).map(|f| *f));
}

/// The voxels of wood in the world `edits` within three metres of the
/// ground, about `x`, `z` (metres).
fn wood_about(edits: &Edited, x: f64, z: f64) -> usize {
    let c = [(x / VOXEL_M as f64) as i64, 0, (z / VOXEL_M as f64) as i64];
    let all = (0..48i64).flat_map(|y| (-70..70i64).flat_map(move |dz| (-70..70i64).map(move |dx| [c[0] + dx, y, c[2] + dz])));
    all.filter(|p| edits.voxel(*p) == WOOD).count()
}

/// An answer about a fallen tree that is not to the asking awaited - an
/// earlier one, the tree having stirred since - is let drop: the tree
/// is written once, by the answer awaited, and is then gone from among
/// the bodies. (It was taken for the answer awaited, and wrote the tree
/// as it found it - this one, nothing; and an answer finding the tree
/// written set it back to a tree coming down, to be written again.)
#[test]
fn a_late_answer_about_a_fallen_tree_is_let_drop() {
    let edits = Arc::new(Edited::new(Arc::new(Stand)));
    let mut s = settling_sim(&edits, post_phases());
    // while it is being worked out
    let e = lay_pine(&mut s, 5.0, 5.0);
    until_stage(&mut s, e, 1);
    let (asked, at) = (s.world.get::<Fallen>(e).unwrap().asked(), pose(&s, e));
    s.world.resource_mut::<Settling>().writing.answer(e, asked.wrapping_sub(1), at);
    until_stage(&mut s, e, 2);
    assert_eq!(s.world.resource::<Census>().written[1], 1);
    assert!(wood_about(&edits, 5.0, 5.0) > 1000, "it was written by the answer awaited: its trunk is in the world");
    // and when it has been written
    let asked = s.world.get::<Fallen>(e).unwrap().asked();
    s.world.resource_mut::<Settling>().writing.answer(e, asked.wrapping_sub(1), at);
    s.world.resource_mut::<Settling>().writing.answer(e, asked, at);
    s.step();
    assert_eq!(s.world.get::<Fallen>(e).map(|f| f.stage), Some(2), "it is written, and stays so");
    run(&mut s, 60);
    assert!(!s.world.is_alive(e), "... and is gone from among the bodies in its time");
    run(&mut s, 240);
    assert_eq!(s.world.resource::<Census>().written[1], 1, "it was written once");
    assert_eq!(settled(&s).len(), 1);
}

/// A blast in the moment between a tree's being written and its going
/// from among the bodies does not move it: it is the world's. (It was
/// thrown, flew for a step - a third of a metre - and was drawn there,
/// beside its own voxels.)
#[test]
fn a_blast_does_not_move_a_tree_that_has_just_been_written() {
    let edits = Arc::new(Edited::new(Arc::new(Stand)));
    let mut s = settling_sim(&edits, post_phases());
    let e = lay_pine(&mut s, 5.0, 5.0);
    until_stage(&mut s, e, 2);
    let at = pose(&s, e);
    for _ in 0..3 {
        blast(&mut s.world, at.pos + DVec3::new(0.5, -0.5, 1.0), 20.0, 22.0);
        s.step();
        let (now, v) = (pose(&s, e), *s.world.get::<Velocity>(e).unwrap());
        assert!((now.pos - at.pos).length() < 1e-6 && now.rot.angle_between(at.rot) < 1e-4, "it is {:.3} m from where it was written", (now.pos - at.pos).length());
        assert_eq!((v.lin, v.ang), (Vec3::ZERO, Vec3::ZERO));
    }
}

/// A tree that will not lie as still as is asked - it creeps four
/// centimetres a second, more than half a voxel in the second it is to
/// be still for - is a body for twenty seconds and no longer: then less
/// is asked, and it is written where it is. (Nothing bounded how long:
/// every such tree was stepped and drawn for good.)
#[test]
fn a_tree_that_will_not_lie_still_is_written_in_the_end() {
    let edits = Arc::new(Edited::new(Arc::new(Stand)));
    let mut s = settling_sim(&edits, post_phases());
    let e = lay_pine(&mut s, 5.0, 5.0);
    run(&mut s, 30);
    let mut steps = 30;
    while s.world.is_alive(e) && steps < 60 * 40 {
        if s.world.get::<Fallen>(e).is_some_and(|f| f.stage < 2) {
            s.world.get_mut::<Pose>(e).unwrap().pos.x += 0.0007;
        }
        if s.world.get::<Fallen>(e).is_some_and(|f| f.stage == 1) {
            std::thread::sleep(std::time::Duration::from_micros(300));
        }
        s.step();
        steps += 1;
        if steps == 60 * 19 {
            assert_eq!(s.world.resource::<Census>().written[1], 0, "not while it may yet come to rest");
        }
    }
    let census = s.world.resource::<Census>();
    assert!(!s.world.is_alive(e), "it is a body still after {steps} steps");
    assert_eq!((census.written[1], census.late, census.unheld[1]), (1, 1, 0));
    assert!(steps < 60 * 30, "it was written after {:.0} s", steps as f32 / 60.0);
    assert!(wood_about(&edits, 5.0, 5.0) > 1000);
}

/// A felled tree touches the world with its trunk, not with the tips of
/// its boughs: let fall with a bough straight down, it comes to rest
/// with its trunk on the ground. (On the bough's tip its trunk lay a
/// metre and more up.)
#[test]
fn a_felled_tree_lies_on_its_trunk_not_on_its_boughs() {
    let model = Limbed { bough: 40 };
    let own: Vec<([i32; 3], u8)> = model.voxels(WOOD).iter().map(|p| (p.map(|v| v as i32), WOOD)).collect();
    let trunk = VoxelShape::trunk_of(&own);
    assert_eq!(trunk.len(), 16 * 94, "the trunk, but for its two ends");
    assert!(trunk.iter().all(|(p, _)| (22..26).contains(&p[0]) && (22..26).contains(&p[2])));
    // (a thing that is all boughs: all of it)
    let twig: Vec<([i32; 3], u8)> = (0..40).map(|x| ([x, 0, 0], WOOD)).collect();
    assert_eq!(VoxelShape::trunk_of(&twig).len(), 40);
    let cells = VoxelShape::of_cells([12, 24, 12], 4.0 * VOXEL_M, |x, y, z| model.at([x as i64 * 4 + 2, y as i64 * 4, z as i64 * 4 + 2]), |_| 600.0).unwrap();
    let lying = glam::Mat3::from_cols(Vec3::NEG_Y, Vec3::Z, Vec3::NEG_X);
    for (points, on_trunk) in [(&trunk, true), (&own, false)] {
        let tree = Arc::new(cells.clone().as_felled(&VoxelShape::points_along(points, 1, 12), 0.5));
        let mut s = sim(0, 0);
        // (its own x, the way its bough runs, straight down)
        let e = s.world.spawn(BodyBundle::new(tree, 0, DVec3::new(5.0, 1.6, 5.0), Quat::from_mat3(&lying)));
        run(&mut s, 400);
        let lay = pose(&s, e);
        // (its trunk is two voxels from its middle to its side)
        if on_trunk {
            assert!(lay.pos.y < 0.25 && (lay.rot * Vec3::Y).y.abs() < 0.05, "its middle is {:.2} m up, its trunk {:?}", lay.pos.y, lay.rot * Vec3::Y);
        } else {
            assert!(lay.pos.y > 0.4, "(with the tips of its boughs to lie on it does not come down to the ground: {:.2} m)", lay.pos.y);
        }
    }
}

/// A piece that came to rest beside a heap, touching it, over ground
/// that a crater then takes: to anyone following voxels it is one thing
/// with the heap, which stands; remembered by itself, it is asked
/// whether anything is under it, and comes down. And what lay on it
/// comes down after it.
#[test]
fn a_piece_written_beside_a_heap_falls_when_its_own_bed_is_dug_away() {
    let edits = Edited::new(Arc::new(Layers { ground: 0, water: 0 }));
    let phase = phases();
    let settled = crate::fracture::Settled::default();
    let cube = |lo: [i64; 3], n: i64| -> Vec<[i64; 3]> {
        (0..n).flat_map(|y| (0..n).flat_map(move |z| (0..n).map(move |x| [lo[0] + x, lo[1] + y, lo[2] + z]))).collect()
    };
    // a heap, a piece beside it and touching it, and a piece on that one
    let (heap, beside, upon) = (cube([0, 0, 0], 12), cube([12, 0, 3], 6), cube([13, 6, 4], 4));
    for thing in [&heap, &beside, &upon] {
        edits.edit(|l| thing.iter().for_each(|p| l.set(*p, STONE)));
        settled.add(thing.clone(), false, false);
    }
    assert_eq!(settled.hanging(&edits, &phase), [0, 0]);
    // a pit dug under the piece beside the heap: the heap keeps all
    // but the edge of its bed
    let (pit_lo, pit_hi) = ([11, -8, 0], [26, -1, 11]);
    set(&edits, pit_lo, pit_hi, 0);
    assert_eq!(settled.hanging(&edits, &phase), [1, 0], "the piece beside the heap has nothing under it");
    // (followed as voxels it is one thing with the heap, and stands)
    let gone = |p: [i64; 3]| (0..3).all(|a| p[a] >= pit_lo[a] && p[a] <= pit_hi[a]);
    let about = (pit_lo[1] - 1..=pit_hi[1] + 2).flat_map(|y| (pit_lo[2] - 1..=pit_hi[2] + 1).flat_map(move |z| (pit_lo[0] - 1..=pit_hi[0] + 1).map(move |x| [x, y, z])));
    let as_voxels = crate::fracture::loose_in(&mut crate::fracture::Reader::over(&edits, &phase), &mut about.clone(), Some(&gone), 60_000, 0);
    assert!(as_voxels.is_empty());
    let cut = cut_loose(&edits, &phase, Some(&settled), None, Some((pit_lo, pit_hi)), &LIMITS);
    assert_eq!(cut.things.len(), 2, "the piece, and then the one that lay on it");
    assert_eq!((cut.things[0].solid.len(), cut.things[1].solid.len()), (216, 64));
    assert!(cut.things.iter().all(|t| t.hung));
    assert!(beside.iter().chain(&upon).all(|p| edits.voxel(*p) == 0), "they are out of the world");
    assert!(heap.iter().all(|p| edits.voxel(*p) == STONE), "the heap stands");
    assert_eq!((settled.len(), settled.hanging(&edits, &phase)), (1, [0, 0]));
}

/// A block of wood afloat is not written into the world where it floats:
/// it stays a body, asleep on the water, and when the water has gone
/// from under it it comes down and is written where it then lies.
///
/// (The two branches that met here answered one fault two ways - a
/// thing written where it floated hung there when the water went. One
/// wrote it all the same and remembered that it floated, to be cut loose
/// again when its water was taken away: `Settling::stranded`. The other
/// does not write it: `rubble::AFLOAT_AGAIN_S`. Liquid that lies in
/// sheets is no voxel of the world, and what was written afloat on it
/// could only ever be found hanging - so the second stands for all
/// liquid, and this test, which was the first's, asks the same of it:
/// nothing of the block is left where the water was.)
#[test]
fn what_floats_is_not_written_until_the_water_has_gone() {
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 40 })));
    let mut s = settling_sim(&edits, phases());
    let v = VOXEL_M as f64;
    let e = s.world.spawn(BodyBundle::new(Arc::new(VoxelShape::cuboid([8, 6, 8], WOOD, 600.0).as_rubble()), 0, DVec3::new(3.0, 41.0 * v, 3.0), Quat::IDENTITY));
    s.world.insert(e, Rubble::default());
    let c = [(3.0 / v) as i64, 0, (3.0 / v) as i64];
    let wood = |edits: &Edited, from: i64, to: i64| {
        let all = (from..to).flat_map(|y| (-12..12i64).flat_map(move |z| (-12..12i64).map(move |x| [c[0] + x, y, c[2] + z])));
        all.filter(|p| edits.voxel(*p) == WOOD).count()
    };
    run(&mut s, 900);
    assert!(s.world.is_alive(e), "afloat, it is a body still");
    let sleep = *s.world.get::<Sleep>(e).unwrap();
    assert!(sleep.asleep && sleep.wet, "... asleep on the water: {sleep:?}");
    assert_eq!((wood(&edits, 0, 60), settled(&s).len()), (0, 0), "and nothing of it is written");
    // the water about it is taken away
    let (lo, hi) = ([c[0] - 24, 0, c[2] - 24], [c[0] + 24, 39, c[2] + 24]);
    let water: Vec<[i64; 3]> = (lo[1]..=hi[1])
        .flat_map(|y| (lo[2]..=hi[2]).flat_map(move |z| (lo[0]..=hi[0]).map(move |x| [x, y, z])))
        .filter(|p| edits.voxel(*p) == WATER)
        .collect();
    edits.edit(|l| water.iter().for_each(|p| l.set(*p, 0)));
    world_changed(&mut s.world, lo, hi);
    run(&mut s, 900);
    assert!(
        !s.world.is_alive(e),
        "it has come down and is written: {:?} {:?} refused {:?}",
        pose(&s, e),
        s.world.get::<Sleep>(e).map(|v| *v),
        s.world.resource::<Census>().refused
    );
    assert!(wood(&edits, 0, 12) > 300, "on the bed: {} voxels of it", wood(&edits, 0, 12));
    assert_eq!(wood(&edits, 12, 60), 0, "and none of it where the water was");
    let settled = settled(&s);
    assert_eq!((settled.len(), settled.hanging(&edits, &phases())), (1, [0, 0]));
    assert!(s.world.resource::<Settling>().stranded.lock().unwrap().is_empty());
}

/// A piece has the slot its model is in from when it breaks off until
/// it is ground again: a blast is given the slots that are free, and
/// no piece is taken out of the simulation to make room. (The slots
/// went round and round: two blasts on, a piece still in the air was
/// taken out for the model of another.)
#[test]
fn a_piece_keeps_the_slot_of_its_model_until_it_is_ground_again() {
    use crate::rubble::{sweep_slots, Slots};
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 0 })));
    let mut s = settling_sim(&edits, phases());
    let slots = Arc::new(Slots::new(10, 4));
    s.world.insert_resource(slots.clone());
    s.on_step(crate::app::StepSet::After, sweep_slots);
    // a blast of six pieces: four of them have slots
    let given = slots.take(6);
    assert_eq!((given.clone(), slots.free()), (vec![0, 1, 2, 3], 0));
    let pieces: Vec<Entity> = given
        .iter()
        .map(|&slot| {
            let piece = Arc::new(VoxelShape::cuboid([6, 6, 6], STONE, 2600.0).as_rubble());
            let e = s.world.spawn(BodyBundle::new(piece, 10 + slot as u32, DVec3::new(2.0 + slot as f64, 3.0, 2.0), Quat::IDENTITY));
            s.world.insert(e, Rubble::default());
            slots.live(10 + slot as u32);
            e
        })
        .collect();
    // the next, while they are in the air: none, and they fall on
    run(&mut s, 20);
    assert!(slots.take(4).is_empty());
    assert!(pieces.iter().all(|e| s.world.is_alive(*e)));
    // they come to rest and are ground: their slots are free again
    run(&mut s, 600);
    assert!(pieces.iter().all(|e| !s.world.is_alive(*e)));
    assert_eq!((s.world.resource::<Census>().written[0], slots.free()), (4, 4));
    // a slot given out is kept while its piece is on the way to the
    // simulation, and free again if the piece is not made a body
    let given = slots.take(2);
    run(&mut s, 5);
    assert_eq!(slots.free(), 2);
    slots.give_back(10 + given[0] as u32);
    assert_eq!(slots.free(), 3);
    // things come down whole are counted from when they are sent
    assert_eq!(slots.wholes(), 0);
    slots.coming(2);
    assert_eq!(slots.wholes(), 2);
    let tree = s.world.spawn(BodyBundle::new(felled_pine(), voxel_engine::bodies::PREFAB_BASE, DVec3::new(9.0, 0.3, 9.0), Quat::from_rotation_z(1.57)));
    slots.came(1);
    assert_eq!(slots.wholes(), 2);
    run(&mut s, 2);
    assert_eq!(slots.wholes(), 2, "one a body, one on the way");
    s.world.despawn(tree);
    run(&mut s, 1);
    assert_eq!(slots.wholes(), 1);
}

/// A tree that comes down on its cut end goes over and lies: nothing
/// keeps a long thing from turning while it stands on end. (What keeps
/// a lying tree from pivoting on a hump kept this one standing - on the
/// wall of a crater, where it was written so.)
#[test]
fn a_tree_that_lands_on_its_cut_end_goes_over() {
    let edits = Arc::new(Edited::new(Arc::new(Stand)));
    let mut s = settling_sim(&edits, post_phases());
    let tree = felled_pine();
    assert!(tree.long);
    // (let fall from a metre up, three degrees from upright)
    let e = s.world.spawn(BodyBundle::new(tree.clone(), 0, DVec3::new(5.0, tree.com.y as f64 + 1.0, 5.0), Quat::from_rotation_z(0.05)));
    s.world.insert(e, Fallen::of(0));
    let mut lay = None;
    for _ in 0..1800 {
        if let Some(f) = s.world.get::<Fallen>(e).map(|f| *f) {
            if f.stage == 2 && lay.is_none() {
                lay = Some(pose(&s, e));
            }
            if f.stage == 1 {
                std::thread::sleep(std::time::Duration::from_micros(300));
            }
        }
        s.step();
    }
    let lay = lay.expect("it was written");
    assert!((lay.rot * Vec3::Y).y.abs() < 0.1 && lay.pos.y < 0.3, "it was written {:?} from level, its middle {:.2} m up", lay.rot * Vec3::Y, lay.pos.y);
    let census = s.world.resource::<Census>();
    assert_eq!((census.written[1], census.moving[1], census.unheld[1]), (1, 0, 0));
    assert!(census.lain[0].1 < 0.1);
    assert_eq!(census.refused[1], 0, "it went over by itself: it was never found on end and pushed");
}

/// Level stone ground at height 0 where x is under 0, and from there a
/// slope that rises `rise` voxels in every hundred along x.
struct Ramp {
    rise: i64,
}

impl Ramp {
    fn top(&self, x: i64) -> i64 {
        (x * self.rise).div_euclid(100).max(0)
    }
}

impl VoxelSource for Ramp {
    fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
        let (a, b) = (self.top(o[0]), self.top(o[0] + s - 1));
        if o[1] + s <= a.min(b) {
            RegionClass::Solid(STONE)
        } else if o[1] >= a.max(b) {
            RegionClass::Empty
        } else {
            RegionClass::Mixed
        }
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64usize {
            let (x, y) = (o[0] + (i & 3) as i64 * cell, o[1] + ((i >> 2) & 3) as i64 * cell);
            if y < self.top(x) {
                mask |= 1 << i;
                mats[i] = STONE;
            }
        }
        mask
    }
}

/// Rubble does not lie on ground steeper than some forty degrees: a
/// lump and a felled trunk let down on a slope of fifty slide to the
/// foot of it and are written there, on the level; on a slope of
/// thirty-three they lie where they came down. (The slope is stairs,
/// and held whatever stood on a tread: a tree lay on the wall of a
/// crater, sixty degrees steep, its top up the slope.)
#[test]
fn rubble_slides_down_ground_too_steep_to_lie_on() {
    for (rise, slides) in [(120i64, true), (65, false)] {
        let edits = Arc::new(Edited::new(Arc::new(Ramp { rise })));
        let mut s = settling_sim(&edits, phases());
        // (five metres along from the foot of the slope, a little over it)
        let up = |x: f64| x * rise as f64 / 100.0;
        let piece = Arc::new(VoxelShape::cuboid([6, 6, 6], STONE, 2600.0).as_rubble());
        let lump = s.world.spawn(BodyBundle::new(piece, 0, DVec3::new(5.0, up(5.0) + 0.5, 0.0), Quat::IDENTITY));
        s.world.insert(lump, Rubble::default());
        // (the trunk lies along the fall of the slope, its foot down it)
        let along = Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2 + (rise as f32 / 100.0).atan());
        let trunk = s.world.spawn(BodyBundle::new(felled_trunk(96), 0, DVec3::new(8.0, up(8.0) + 0.6, 6.0), along));
        let mut at = [pose(&s, lump), pose(&s, trunk)];
        for _ in 0..60 * 30 {
            s.step();
            for (k, e) in [lump, trunk].into_iter().enumerate() {
                if s.world.is_alive(e) {
                    at[k] = pose(&s, e);
                }
            }
        }
        let (lump_x, trunk_x) = (at[0].pos.x, at[1].pos.x);
        if slides {
            assert!(!s.world.is_alive(lump), "the lump has come to rest and is written");
            assert!(lump_x < 0.5, "the lump lies {lump_x:.2} m along: on the level, at the foot of the slope");
            assert!(trunk_x < 4.0 && at[1].pos.y < 3.0, "the trunk has slid down: its middle is {trunk_x:.2} m along, {:.2} m up", at[1].pos.y);
            // (and nothing of the lump is left up on the slope)
            let stone_up = (40..200i64).flat_map(|x| (-12..12i64).map(move |z| (x, z))).filter(|&(x, z)| edits.voxel([x, Ramp { rise }.top(x), z]) == STONE).count();
            assert_eq!(stone_up, 0);
        } else {
            assert!(!s.world.is_alive(lump));
            assert!((lump_x - 5.0).abs() < 1.0, "the lump lies {lump_x:.2} m along: where it came down");
            assert!((trunk_x - 8.0).abs() < 1.5, "the trunk lies {trunk_x:.2} m along: where it came down");
        }
    }
}

/// The roof a ball leaves over its hollow comes down where it leans
/// out further than it rises; and a slab of the ground over a wide
/// gallery, joined to firm ground at both its ends, is no island - and
/// falls, but for what the gallery's walls prop. (Such an arch of turf
/// between two craters stood, a metre thick and fifteen long.)
#[test]
fn a_roof_with_nothing_under_it_comes_down() {
    use crate::fracture::{islands, unpropped, Reader};
    let phase = phases();
    // a ball of 40 voxels, its middle 24 under the ground: the sides of
    // the pit it leaves lean in no more than a bank stands at (37
    // degrees at the lip), and all of it stands
    let edits = Edited::new(Arc::new(Layers { ground: 0, water: 0 }));
    let ball = ([0.5, -24.0, 0.5], 40.0);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    assert!(unpropped(&mut Reader::over(&edits, &phase), ball.0, ball.1, 16_384, 0).is_none());
    assert!(cut_loose(&edits, &phase, None, Some(ball), None, &LIMITS).things.is_empty());
    // ... its middle a little more than its radius under: the roof it
    // leaves is a plate thin at its middle, where it leans in further
    // than that - and the middle of it comes down
    let edits = Edited::new(Arc::new(Layers { ground: 0, water: 0 }));
    let ball = ([0.5, -40.5, 0.5], 40.0);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    assert_eq!((edits.voxel([8, -1, 0]), edits.voxel([0, -3, 0])), (STONE, 0), "(the roof, and the hollow under it)");
    let cut = cut_loose(&edits, &phase, None, Some(ball), None, &LIMITS);
    assert_eq!(cut.things.len(), 1);
    let roof = &cut.things[0];
    assert!(roof.hung && roof.ground == roof.solid.len() && roof.solid.len() > 800, "{} voxels of it came down", roof.solid.len());
    let far = roof.solid.iter().map(|(p, _)| p[0].abs().max(p[2].abs())).max().unwrap();
    assert!((10..36).contains(&far) && roof.solid.iter().all(|(p, _)| (-16..0).contains(&p[1])), "the middle of the roof, as far out as {far}");
    assert_eq!(edits.voxel([8, -1, 0]), 0);
    assert_eq!(edits.voxel([44, -1, 0]), STONE, "the ground beyond the hollow stands");
    assert!(unpropped(&mut Reader::over(&edits, &phase), ball.0, ball.1, 16_384, 0).is_none(), "what is left stands");

    // a gallery 29 voxels wide and 8 high under a slab 4 thick, and a
    // spadeful of air taken in the gallery: the slab is joined to the
    // ground at both ends, and is no island
    let edits = Edited::new(Arc::new(Layers { ground: 0, water: 0 }));
    set(&edits, [-40, -12, -14], [40, -5, 14], 0);
    let ball = ([0.5, -8.5, 0.5], 3.0);
    edits.edit(|l| l.fill_sphere(ball.0, ball.1, 0));
    let about = cells_of([-16, -16, -16], [15, 3, 15]);
    assert!(islands(&mut Reader::over(&edits, &phase), &mut about.into_iter(), None, DEEP, 16_384, 0).is_empty());
    let cut = cut_loose(&edits, &phase, None, Some(ball), None, &LIMITS);
    assert_eq!(cut.things.len(), 1);
    let slab = &cut.things[0];
    assert!(slab.hung && slab.solid.len() >= 12 * 64, "{} voxels of the slab came down", slab.solid.len());
    assert!(slab.solid.iter().all(|(p, _)| (-4..0).contains(&p[1]) && p[2].abs() <= 14), "of the slab over the gallery, and nothing else");
    assert_eq!(edits.voxel([0, -2, 0]), 0, "the middle of the span is gone");
    assert_eq!((edits.voxel([0, -2, 20]), edits.voxel([0, -14, 0])), (STONE, STONE), "the ground beside the gallery and under it stands");
}

// ---- what will not lie still ----

/// A pole does not hang: a felled tree whose top has come to rest on a
/// ledge that passes between two of the rings of points it touches the
/// world with - its trunk through the ledge, its foot in the air - is
/// let go, comes down, goes over and lies on the ground. (It hung there
/// by its top and swung, for good: all that bore it was right over its
/// middle, and it was taken to be held.)
#[test]
fn a_felled_tree_does_not_hang_by_its_top() {
    let edits = Arc::new(Edited::new(Arc::new(Stand)));
    let phase = post_phases();
    // a ledge four voxels thick, six metres up; the tree upright, its
    // foot three quarters of a metre off the ground: its topmost point
    // is three voxels over the ledge, the ring of points under that
    // three and a half under it
    set(&edits, [60, 100, 60], [140, 103, 140], STONE);
    let mut s = settling_sim(&edits, phase);
    let tree = felled_pine();
    let v = VOXEL_M as f64;
    let at = DVec3::new(100.0 * v, 12.0 * v, 100.0 * v) - DVec3::new(16.0 * v, 0.0, 16.0 * v) + tree.com.as_dvec3();
    let e = s.world.spawn(BodyBundle::new(tree.clone(), 0, at, Quat::IDENTITY));
    s.world.insert(e, Fallen::of(0));
    run(&mut s, 30);
    let foot = pose(&s, e).pos.y - tree.com.y as f64;
    assert!(foot < 0.3, "half a second on its foot is {foot:.2} m up: it has not been caught by its top (it hung with its foot 0.56 m up)");
    for _ in 0..1800 {
        if s.world.get::<Fallen>(e).is_some_and(|f| f.stage == 1) {
            std::thread::sleep(std::time::Duration::from_micros(300));
        }
        s.step();
    }
    assert!(!s.world.is_alive(e), "it has come to rest and is written: {:?} {:?}", s.world.get::<Pose>(e).map(|p| *p), s.world.get::<Fallen>(e).map(|f| *f));
    let census = s.world.resource::<Census>();
    assert_eq!((census.written[1], census.moving[1], census.unheld[1]), (1, 0, 0));
    assert!(census.lain[0].1 < 0.2 && census.lain[0].0[1] < 0.4, "it lies on the ground: {:?}", census.lain[0]);
}

/// Rubble that stays where it is is asleep, however fast it is said to
/// go: a lump shaken half a metre a second this way and that,
/// step by step - as one is that the world pushes two ways at once -
/// never leaves its place, and sleeps in a second; one that goes as
/// fast one way does not.
#[test]
fn rubble_that_stays_where_it_is_sleeps_though_it_is_not_slow() {
    let mut s = sim(0, 0);
    let piece = Arc::new(VoxelShape::cuboid([6, 6, 6], STONE, 2600.0).as_rubble());
    let shaken = s.world.spawn(BodyBundle::new(piece.clone(), 0, DVec3::new(3.0, 0.19, 3.0), Quat::IDENTITY));
    let going = s.world.spawn(BodyBundle::new(piece.clone(), 0, DVec3::new(3.0, 0.19, 9.0), Quat::IDENTITY));
    // (a crate is no rubble: shaken so, it is awake)
    let other = put(&mut s, &wood_crate(), [9.0, 0.38, 3.0]);
    let mut slept = None;
    for step in 0..180 {
        // (half a metre a second, of which what it rubs with leaves
        // four tenths at the end of a step)
        let way = if step % 2 == 0 { 0.5 } else { -0.5 };
        for e in [shaken, other] {
            if !s.world.get::<Sleep>(e).unwrap().asleep {
                s.world.get_mut::<Velocity>(e).unwrap().lin.x = way;
            }
        }
        s.world.get_mut::<Velocity>(going).unwrap().lin.x = 0.5;
        s.step();
        if slept.is_none() && s.world.get::<Sleep>(shaken).unwrap().asleep {
            slept = Some(step);
        }
    }
    assert!(slept.is_some_and(|at| (50..120).contains(&at)), "the lump that is shaken where it lies sleeps: at step {slept:?}");
    assert!((pose(&s, shaken).pos - DVec3::new(3.0, 0.19, 3.0)).length() < 0.03);
    assert!(!s.world.get::<Sleep>(other).unwrap().asleep, "a crate is not put to sleep so");
    assert!(pose(&s, going).pos.x > 3.6 && !s.world.get::<Sleep>(going).unwrap().asleep, "the one that goes, goes");
}
