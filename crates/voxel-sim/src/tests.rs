use crate::app::Sim;
use crate::data::{BodyLibrary, PhysicsDefs, BUILTIN};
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
    let defs = PhysicsDefs::parse(BUILTIN).unwrap();
    assert!(defs.bodies.len() >= 4);
    let reg = voxel_engine::alpine::materials();
    let matters = defs.matters(&reg);
    let named = |n: &str| matters.0[(1..reg.len()).find(|&i| reg.name(i as u8) == n).unwrap()];
    assert_eq!(named("water").phase, Phase::Liquid);
    assert_eq!(named("water").density, 1000.0);
    assert_eq!(named("grass").phase, Phase::Solid);
    assert_eq!(named("grass-blade").phase, Phase::Nothing);
    assert_eq!(named("spruce").phase, Phase::Nothing);
    assert_eq!(named("rock").density, 2700.0);
    for name in defs.materials.keys() {
        assert!((1..reg.len()).any(|i| reg.name(i as u8) == name), "no material {name}");
    }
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
        flow.step(voxels);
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
    flow.disturbed_ball(&mut voxels, c, r);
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
    GasKind { rise: 0.0, settle: 0.0, spread: 0.3, press: 0.0, swirl: 0.0, fade: 0.0, cool: 0.0, drift: 0.0, ..GasKind::default() }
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
    let defs = PhysicsDefs::parse(BUILTIN).expect("the scene's physics file");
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
    // blast's smoke in cells of a metre and of four, and the other's,
    // three hundred metres off, only in the grid of sixteen.
    let snap = &sim.world.resource::<crate::runner::SnapshotOut>().0;
    let sizes: Vec<i64> = snap.gases.iter().map(|g| g.cell).collect();
    assert_eq!(sizes, [16, 64, 256], "a grid of each size");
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
    let far = &snap.gases[2];
    let at_x = ((300.0 / v - far.origin[0] as f64) / far.cell as f64) as usize;
    let any = (0..GAS_DIMS[1]).any(|y| (0..GAS_DIMS[2]).any(|z| far.cells[4 * (at_x + GAS_DIMS[0] * (y + GAS_DIMS[1] * z))] > 0));
    assert!(any, "the far puff is in the grid of sixteen metres");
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
        let tops: Vec<f32> = (0..TILE * TILE).filter(|&c| t.depth[c] > 0.02).map(|c| t.ground[c] + t.depth[c]).collect();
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
        let second: f32 = s.tile([1, 0]).unwrap().depth.iter().sum::<f32>() * 0.25;
        assert!(second > 15.0, "{second} m3 in the second tile");
    }

    #[test]
    fn a_lake_feeds_what_is_dug_beside_it_and_no_more_than_fills_it() {
        let mut s = Sheets::new(quiet());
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
        // ... and a sheet armed with it lets the lake into a pit dug in the shore
        let mut s = Sheets::new(quiet());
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

/// A block of wood written where it floats is remembered as afloat;
/// when the water has gone from under it, that is said, and asked how
/// it lies it is found to lie on nothing, and comes down. (It hung
/// where the water had been.)
#[test]
fn what_was_written_afloat_comes_down_when_the_water_has_gone() {
    let edits = Arc::new(Edited::new(Arc::new(Layers { ground: 0, water: 40 })));
    let mut s = settling_sim(&edits, phases());
    let v = VOXEL_M as f64;
    let e = s.world.spawn(BodyBundle::new(Arc::new(VoxelShape::cuboid([8, 6, 8], WOOD, 600.0).as_rubble()), 0, DVec3::new(3.0, 41.0 * v, 3.0), Quat::IDENTITY));
    s.world.insert(e, Rubble::default());
    run(&mut s, 900);
    assert!(
        !s.world.is_alive(e),
        "it has come to rest on the water and is written: {:?} {:?} {:?} refused {:?}",
        pose(&s, e),
        s.world.get::<Velocity>(e).map(|v| *v),
        s.world.get::<Sleep>(e).map(|v| *v),
        s.world.resource::<Census>().refused
    );
    let (settled, stranded) = (settled(&s), s.world.resource::<Settling>().stranded.clone());
    assert_eq!((settled.len(), settled.hanging(&edits, &phases())), (1, [0, 0]));
    let c = [(3.0 / v) as i64, 0, (3.0 / v) as i64];
    let wood = |edits: &Edited| {
        let all = (20..50i64).flat_map(|y| (-8..8i64).flat_map(move |z| (-8..8i64).map(move |x| [c[0] + x, y, c[2] + z])));
        all.filter(|p| edits.voxel(*p) == WOOD).count()
    };
    assert!(wood(&edits) > 300);
    run(&mut s, 64);
    assert!(stranded.lock().unwrap().is_empty(), "while the water bears it nothing is said");
    // the water about it is taken away
    let (lo, hi) = ([c[0] - 24, 0, c[2] - 24], [c[0] + 24, 39, c[2] + 24]);
    let water: Vec<[i64; 3]> = (lo[1]..=hi[1])
        .flat_map(|y| (lo[2]..=hi[2]).flat_map(move |z| (lo[0]..=hi[0]).map(move |x| [x, y, z])))
        .filter(|p| edits.voxel(*p) == WATER)
        .collect();
    edits.edit(|l| water.iter().for_each(|p| l.set(*p, 0)));
    world_changed(&mut s.world, lo, hi);
    run(&mut s, 64);
    let said = std::mem::take(&mut *stranded.lock().unwrap());
    assert_eq!(said.len(), 1, "it is said to float no longer, once");
    assert_eq!(settled.hanging(&edits, &phases()), [1, 0]);
    let cut = cut_loose(&edits, &phases(), Some(&settled), None, Some(said[0]), &LIMITS);
    assert_eq!(cut.things.len(), 1);
    assert!(cut.things[0].hung && cut.things[0].solid.len() > 300);
    assert_eq!((wood(&edits), settled.len()), (0, 0), "it is out of the world, to fall");
    run(&mut s, 64);
    assert!(stranded.lock().unwrap().is_empty());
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
