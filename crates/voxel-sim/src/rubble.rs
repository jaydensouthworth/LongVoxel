//! What has broken off the world goes back into it.
//!
//! A piece of the ground that a blast threw out is a body while it moves.
//! Once it has lain still a while it is ground again: its voxels are
//! written into the world's edit layer where they lie - turned as the
//! piece came to rest, into whatever voxels of the world they fall in -
//! and the body is gone. A pit's spoil becomes a heap beside it that can
//! be stood on, dug again, and costs nothing to keep.
//!
//! So does a thing of the world's that came down whole - a tree a blast
//! cut through ([`Fallen`]): where it lies it is written back voxel for
//! voxel, from the model it is one of, and is forest floor like any other
//! fallen tree. That is a few tens of thousands of voxels looked up
//! through a turned box of millions, so it is worked out on a thread of
//! its own and taken in when it is done; the body is drawn for a moment
//! longer, until whoever draws the world has the tree in it.

use crate::app::{Plugin, Sim, StepSet, Time};
use crate::ecs::{Entity, World};
use crate::physics::{Pose, RigidBody, Sleep};
use crate::voxels::WorldVoxels;
use crate::VOXEL_M;
use glam::{DVec3, IVec3, Mat3};
use std::sync::{Arc, Mutex};
use voxel_engine::edit::Edited;

/// A body that becomes world again when it has slept long enough.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rubble {
    /// Seconds it has been asleep.
    pub asleep_s: f32,
}

/// Where rubble settles to, and how.
pub struct Settling {
    /// The world's edit layer.
    pub edits: Arc<Edited>,
    /// Seconds asleep before a piece is taken for settled.
    pub after_s: f32,
    /// Most pieces settled in a step (each is a change to the world that
    /// has to be drawn again).
    pub most: usize,
    /// The boxes of the world's voxels this has changed, for whoever
    /// draws it to take (`Edited::reach` of each: what to build again).
    pub changed: Arc<Mutex<Vec<([i64; 3], [i64; 3])>>>,
    /// Things come down whole that are being written back, and what has
    /// been worked out of them (see [`Fallen`]).
    pub writing: Writing,
}

/// A thing of the world's that came down whole, which becomes world
/// again where it comes to rest: which of the source's prefabs it is.
#[derive(Clone, Copy, Debug)]
pub struct Fallen {
    pub prefab: u32,
    /// Seconds it has lain still - asleep, or as good as: a tree on a
    /// slope among others rocks a little for a long time, and one that
    /// waited to be fast asleep lay there as a body for good.
    pub asleep_s: f32,
    /// Seconds since it came down.
    pub age_s: f32,
    /// 0: lying. 1: being worked out. 2: written, and gone when
    /// `asleep_s` has run out.
    pub stage: u8,
}

impl Fallen {
    pub fn of(prefab: u32) -> Self {
        Self { prefab, asleep_s: 0.0, age_s: 0.0, stage: 0 }
    }
}

/// The most things come down whole that are left to come to rest in
/// their own time (see `settle_fallen`).
const FALLEN_AT_ONCE: usize = 8;

/// Is a body moving so little that it may be taken to lie where it is?
fn calm(sleep: &Sleep, vel: Option<&crate::physics::Velocity>, by: f32) -> bool {
    sleep.asleep || vel.is_some_and(|v| v.lin.length() < 0.5 * by && v.ang.length() < 0.7 * by)
}

/// The voxels of a fallen thing as it lies, worked out on other threads.
pub struct Writing {
    tx: std::sync::mpsc::Sender<(Entity, Vec<([i64; 3], u8)>)>,
    rx: Mutex<std::sync::mpsc::Receiver<(Entity, Vec<([i64; 3], u8)>)>>,
    going: usize,
}

impl Default for Writing {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { tx, rx: Mutex::new(rx), going: 0 }
    }
}

/// The world's voxels a thing of prefab `model` covers as it lies at
/// `pose` (`com`: its centre of mass from the model's corner, metres;
/// `cut`: what of the model is not of it), but for those the world fills
/// already. Each voxel of the world in the box it lies in is asked which
/// voxel of the model its middle is in.
fn lying(
    model: &dyn voxel_engine::source::Prefab,
    block: i64,
    pose: Pose,
    com: glam::Vec3,
    cut: crate::physics::Cut,
    world: &Edited,
) -> Vec<([i64; 3], u8)> {
    use std::collections::HashMap;
    use voxel_engine::source::VoxelSource;
    let v = VOXEL_M as f64;
    let dims = model.dims().map(|d| d as i64 * block);
    let rot = Mat3::from_quat(pose.rot);
    let back = rot.transpose();
    let (mut lo, mut hi) = (DVec3::MAX, DVec3::MIN);
    for corner in 0..8u32 {
        let g = glam::Vec3::new(
            if corner & 1 != 0 { dims[0] as f32 } else { 0.0 },
            if corner & 2 != 0 { dims[1] as f32 } else { cut.below.max(0.0) },
            if corner & 4 != 0 { dims[2] as f32 } else { 0.0 },
        ) * VOXEL_M;
        let w = pose.pos + (rot * (g - com)).as_dvec3();
        lo = lo.min(w);
        hi = hi.max(w);
    }
    let (lo, hi) = ((lo / v).floor().as_i64vec3(), (hi / v).ceil().as_i64vec3());
    // (blocks of four voxels each way, of the model and of the world,
    // as they are asked for)
    let mut of_model: HashMap<[i64; 3], (u64, [u8; 64])> = HashMap::new();
    let mut of_world: HashMap<[i64; 3], u64> = HashMap::new();
    let mut normal = [0f32; 3];
    let ball = glam::Vec3::new(cut.ball[0], cut.ball[1], cut.ball[2]);
    let mut put = Vec::new();
    for z in lo.z..=hi.z {
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let middle = (DVec3::new(x as f64, y as f64, z as f64) + 0.5) * v;
                let local = (back * (middle - pose.pos).as_vec3() + com) / VOXEL_M;
                let l = [local.x.floor() as i64, local.y.floor() as i64, local.z.floor() as i64];
                if (0..3).any(|a| l[a] < 0 || l[a] >= dims[a]) || local.y < cut.below {
                    continue;
                }
                if cut.ball[3] > 0.0 && local.distance_squared(ball) < cut.ball[3] * cut.ball[3] {
                    continue;
                }
                let key = l.map(|c| c >> 2);
                let (mask, mats) = of_model.entry(key).or_insert_with(|| {
                    let mut mats = [0u8; 64];
                    let mask = model.sample_block(key.map(|c| c * 4), 1, &mut mats, &mut normal);
                    (mask, mats)
                });
                let bit = ((l[0] & 3) + 4 * (l[1] & 3) + 16 * (l[2] & 3)) as usize;
                if (*mask >> bit) & 1 == 0 {
                    continue;
                }
                let m = mats[bit];
                // (where the world is something already, it stays so)
                let p = [x, y, z];
                let wkey = p.map(|c| c >> 2);
                let there = *of_world.entry(wkey).or_insert_with(|| {
                    let mut mats = [0u8; 64];
                    world.sample_block(wkey.map(|c| c * 4), 1, &mut mats, &mut normal)
                        | world.buried(wkey.map(|c| c * 4), 1, &mut mats)
                });
                if (there >> ((x & 3) + 4 * (y & 3) + 16 * (z & 3))) & 1 == 0 {
                    put.push((p, m));
                }
            }
        }
    }
    put
}

pub struct RubblePlugin(pub Settling);

impl Plugin for RubblePlugin {
    fn build(self, sim: &mut Sim) {
        sim.world.insert_resource(self.0);
        sim.world.register::<Rubble>();
        sim.world.register::<Fallen>();
        sim.on_step(StepSet::After, settle);
    }
}

/// Things come down whole: those that have lain still long enough are
/// worked out (a thread each, a few at a time), what has been worked out
/// is written into the world, and what was written a moment ago is gone
/// from among the bodies.
fn settle_fallen(world: &mut World) {
    let dt = world.resource::<Time>().dt;
    let (after, edits) = {
        let s = world.resource::<Settling>();
        (s.after_s, s.edits.clone())
    };
    // what has been worked out since the last step
    let done: Vec<(Entity, Vec<([i64; 3], u8)>)> = {
        let s = world.resource::<Settling>();
        let rx = s.writing.rx.lock().unwrap();
        rx.try_iter().take(3).collect()
    };
    for (e, put) in done {
        world.resource_mut::<Settling>().writing.going -= 1;
        if !world.is_alive(e) {
            continue;
        }
        // (stirred since it was begun: it is begun again when it lies)
        let lies = {
            let vels = world.read::<crate::physics::Velocity>();
            let crowded = world.read::<Fallen>().len() > FALLEN_AT_ONCE;
            // (in a crowd it is written where it was found, moving or not)
            crowded || world.get::<Sleep>(e).is_some_and(|s| calm(&s, vels.get(e), 1.5))
        };
        if let Some(mut f) = world.get_mut::<Fallen>(e) {
            if !lies {
                (f.stage, f.asleep_s) = (0, 0.0);
                continue;
            }
            (f.stage, f.asleep_s) = (2, 0.0);
        }
        // (it is where it was written: it moves no more)
        if let Some(mut s) = world.get_mut::<Sleep>(e) {
            s.asleep = true;
        }
        if let Some(mut v) = world.get_mut::<crate::physics::Velocity>(e) {
            (v.lin, v.ang) = (glam::Vec3::ZERO, glam::Vec3::ZERO);
        }
        if put.is_empty() {
            continue;
        }
        let (mut blo, mut bhi) = ([i64::MAX; 3], [i64::MIN; 3]);
        edits.edit(|layer| {
            for &(p, m) in &put {
                layer.set(p, m);
                blo = [0, 1, 2].map(|a| blo[a].min(p[a]));
                bhi = [0, 1, 2].map(|a| bhi[a].max(p[a]));
            }
        });
        world.resource_mut::<WorldVoxels>().forget(blo, bhi);
        // (it is ground now to liquid lying in sheets: a trunk across a
        // stream turns it)
        crate::sheet::disturbed(world, blo, bhi);
        world.resource::<Settling>().changed.lock().unwrap().push(Edited::reach(blo, bhi));
    }
    // those that lie, and those written a moment ago
    let mut begin: Vec<(Entity, u32, Pose, glam::Vec3, crate::physics::Cut)> = Vec::new();
    let mut gone: Vec<Entity> = Vec::new();
    {
        let (bodies, poses, sleeps) = (world.read::<RigidBody>(), world.read::<Pose>(), world.read::<Sleep>());
        let vels = world.read::<crate::physics::Velocity>();
        let going = world.resource::<Settling>().writing.going;
        let mut fallen = world.write::<Fallen>();
        // Where more than so many lie about as bodies, the longest down
        // are written where they are, still or not: a forest coming
        // down is dozens of trees at once, each a body to step and to
        // draw, and what has been down two seconds is mostly rocking
        // where it will lie.
        let crowd = fallen.iter().filter(|(_, f)| f.stage == 0).count();
        let mut ages: Vec<f32> = fallen.iter().filter(|(_, f)| f.stage == 0).map(|(_, f)| f.age_s).collect();
        ages.sort_by(|a, b| b.total_cmp(a));
        let old = if crowd > FALLEN_AT_ONCE { ages[crowd - FALLEN_AT_ONCE - 1].max(2.0) } else { f32::MAX };
        for (e, f) in fallen.iter_mut() {
            let (Some(sleep), Some(pose), Some(body)) = (sleeps.get(e), poses.get(e), bodies.get(e)) else { continue };
            match f.stage {
                0 => {
                    f.age_s += dt;
                    // (the longer it has been down, the less still it
                    // has to be: none is a body for long)
                    let by = if f.age_s > 5.0 { 3.0 } else { 1.0 };
                    f.asleep_s = if calm(sleep, vels.get(e), by) { f.asleep_s + dt } else { 0.0 };
                    if (f.asleep_s >= after || f.age_s >= old) && going + begin.len() < 6 {
                        f.stage = 1;
                        begin.push((e, f.prefab, *pose, body.shape.com, body.cut));
                    }
                }
                2 => {
                    // (drawn a little longer: whoever draws the world
                    // has first to build the tree into it)
                    f.asleep_s += dt;
                    if f.asleep_s >= 0.6 {
                        gone.push(e);
                    }
                }
                _ => {}
            }
        }
    }
    for e in gone {
        world.despawn(e);
    }
    if begin.is_empty() {
        return;
    }
    let prefabs = edits.inner().prefabs();
    let block = edits.inner().instance_block();
    for (e, prefab, pose, com, cut) in begin {
        let Some(model) = prefabs.get(prefab as usize).cloned() else { continue };
        let (edits, tx) = (edits.clone(), world.resource::<Settling>().writing.tx.clone());
        world.resource_mut::<Settling>().writing.going += 1;
        std::thread::spawn(move || {
            let put = lying(model.as_ref(), block, pose, com, cut, &edits);
            let _ = tx.send((e, put));
        });
    }
}

fn settle(world: &mut World) {
    settle_fallen(world);
    let dt = world.resource::<Time>().dt;
    let (after, most, edits) = {
        let s = world.resource::<Settling>();
        (s.after_s, s.most, s.edits.clone())
    };
    // those that have slept long enough
    let mut due: Vec<(Entity, Pose, Arc<crate::shape::VoxelShape>)> = Vec::new();
    {
        let (bodies, poses, sleeps) = (world.read::<RigidBody>(), world.read::<Pose>(), world.read::<Sleep>());
        let mut rubble = world.write::<Rubble>();
        for (e, r) in rubble.iter_mut() {
            let (Some(sleep), Some(pose), Some(body)) = (sleeps.get(e), poses.get(e), bodies.get(e)) else { continue };
            r.asleep_s = if sleep.asleep { r.asleep_s + dt } else { 0.0 };
            if r.asleep_s >= after && due.len() < most {
                due.push((e, *pose, body.shape.clone()));
            }
        }
    }
    for (e, pose, shape) in due {
        // The world's voxels the piece lies over: each is asked which
        // cell of the piece its middle is in (not the other way about,
        // which leaves holes in a piece that lies askew).
        let v = VOXEL_M as f64;
        let rot = Mat3::from_quat(pose.rot);
        let back = rot.transpose();
        let dims = shape.dims.map(|d| d as f32);
        let (mut lo, mut hi) = (DVec3::MAX, DVec3::MIN);
        for corner in 0..8u32 {
            let g = glam::Vec3::new(
                if corner & 1 != 0 { dims[0] } else { 0.0 },
                if corner & 2 != 0 { dims[1] } else { 0.0 },
                if corner & 4 != 0 { dims[2] } else { 0.0 },
            ) * VOXEL_M;
            let w = pose.pos + (rot * (g - shape.com)).as_dvec3();
            lo = lo.min(w);
            hi = hi.max(w);
        }
        let (lo, hi) = ((lo / v).floor().as_i64vec3(), (hi / v).ceil().as_i64vec3());
        let win = world.resource_mut::<WorldVoxels>().window(lo.to_array(), hi.to_array());
        let mut put: Vec<([i64; 3], u8)> = Vec::new();
        for z in lo.z..=hi.z {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    let middle = (DVec3::new(x as f64, y as f64, z as f64) + 0.5) * v;
                    let local = back * (middle - pose.pos).as_vec3() + shape.com;
                    let cell = (local / VOXEL_M).floor().as_ivec3();
                    let m = shape.material(cell);
                    if m == 0 {
                        continue;
                    }
                    // (where the world is solid already, it stays as it is)
                    let c = IVec3::new((x - win.base[0]) as i32, (y - win.base[1]) as i32, (z - win.base[2]) as i32);
                    if !win.solid(c) {
                        put.push(([x, y, z], m));
                    }
                }
            }
        }
        drop(win);
        world.despawn(e);
        if put.is_empty() {
            continue;
        }
        let (mut blo, mut bhi) = ([i64::MAX; 3], [i64::MIN; 3]);
        edits.edit(|layer| {
            for &(p, m) in &put {
                layer.set(p, m);
                blo = [0, 1, 2].map(|a| blo[a].min(p[a]));
                bhi = [0, 1, 2].map(|a| bhi[a].max(p[a]));
            }
        });
        // What the simulation had asked about those voxels is forgotten.
        // Nothing is woken for it: what lay on the piece lies on the same
        // voxels still, and is not asked about until something stirs it.
        // (Woken, a heap of forty pieces settled four at a time, each
        // four rousing the rest for another two seconds.)
        world.resource_mut::<WorldVoxels>().forget(blo, bhi);
        // (liquid it has come to lie in or beside has it to run round:
        // that lying in sheets finds the ground again under the cells it
        // lies over - `Sheeted`, once a tile a step however many pieces)
        crate::sheet::disturbed(world, blo, bhi);
        if world.has_resource::<crate::fluid::Flow>() {
            let mut flow = world.resource_mut::<crate::fluid::Flow>();
            let mut voxels = world.resource_mut::<WorldVoxels>();
            flow.disturbed(&mut voxels, blo, bhi);
        }
        world.resource::<Settling>().changed.lock().unwrap().push(Edited::reach(blo, bhi));
    }
}
