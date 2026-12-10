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
    s.add_plugin(RubblePlugin(Settling { edits: edits.clone(), after_s: 1.0, most: 4, changed: changed.clone(), writing: Default::default() }));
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
    let defs = PhysicsDefs::parse(BUILTIN).expect("the scene's physics file");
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
