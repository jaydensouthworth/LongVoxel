//! What has broken off the world goes back into it.
//!
//! A piece of the ground that a blast threw out is a body while it moves.
//! Once it has lain still a while it is ground again: its voxels are
//! written into the world's edit layer where they lie - turned as the
//! piece came to rest, into whatever voxels of the world they fall in -
//! and the body is gone. A pit's spoil becomes a heap beside it that can
//! be stood on, dug again, and costs nothing to keep.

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
}

pub struct RubblePlugin(pub Settling);

impl Plugin for RubblePlugin {
    fn build(self, sim: &mut Sim) {
        sim.world.insert_resource(self.0);
        sim.world.register::<Rubble>();
        sim.on_step(StepSet::After, settle);
    }
}

fn settle(world: &mut World) {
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
        // (liquid it has come to lie in or beside has it to run round)
        if world.has_resource::<crate::fluid::Flow>() {
            let mut flow = world.resource_mut::<crate::fluid::Flow>();
            let mut voxels = world.resource_mut::<WorldVoxels>();
            flow.disturbed(&mut voxels, blo, bhi);
        }
        world.resource::<Settling>().changed.lock().unwrap().push(Edited::reach(blo, bhi));
    }
}
