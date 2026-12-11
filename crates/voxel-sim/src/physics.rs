//! Rigid bodies made of voxels, among the voxels of the world.
//!
//! **What touches what.** A body meets things with its surface voxels,
//! each taken as a ball of half a voxel round its middle; what it meets -
//! the world, or another body's grid - is taken as the cubes it is. A
//! ball against cubes has a nearest point and a direction to it wherever
//! it is, flat faces lie flat on flat faces exactly, and nothing but the
//! voxels themselves has to be known about either side: any shape will
//! do, and a body broken in two is two bodies with nothing to work out
//! again but their mass. (What it costs: a body's edges and corners are
//! rounded by up to a third of a voxel.) Two bodies are each tested with
//! their balls against the other's cubes.
//!
//! **How it is solved.** Contacts are found once a step (more often for
//! what moves more than a voxel in that time), reduced to the few a
//! resting face needs, and solved as soft constraints over several
//! sub-steps: velocities first with a pull toward no overlap, positions
//! moved, then velocities again without the pull - the "soft step" of
//! Box2D 3, which holds stacks up without many iterations. Impulses are
//! remembered from step to step by which voxel touched.
//!
//! **Liquid.** A cell of liquid lifts the part of a body that is in it by
//! the weight of what it displaces, and drags on it.
//!
//! **Rubble.** What a blast breaks off, and what it brings down whole,
//! there are hundreds of at once: such a body meets the world at a few
//! of its voxels only and other rubble not at all (`VoxelShape::
//! as_rubble`, `as_felled`), and is kept from rolling on those few
//! points as if it were round ([`unroll`]). It is a body until it lies
//! ([`lies`]); then it is world again (`rubble`).
//!
//! **What a body lay on.** A body asleep is not stepped. When the world
//! under it changes it is woken by whoever changed it ([`world_changed`]);
//! when a body goes that it may have lain on - taken away, or written
//! into the world - it is woken here, at the next step.

use crate::app::{Sim, StepSet, Time};
use crate::ecs::{Bundle, Entity, World};
use crate::joints::Joint;
use crate::runner::{BodyPose, SnapshotOut};
use crate::shape::VoxelShape;
use crate::voxels::{Phase, Window, WorldVoxels};
use crate::VOXEL_M;
use glam::{DVec3, IVec3, Mat3, Quat, Vec3};
use std::collections::HashMap;
use std::sync::Arc;

/// The physical side of a material.
#[derive(Clone, Copy, Debug)]
pub struct Matter {
    pub phase: Phase,
    /// kg/m³.
    pub density: f32,
    pub friction: f32,
    /// How much of the speed of a blow comes back (0: none).
    pub restitution: f32,
}

impl Default for Matter {
    fn default() -> Self {
        Self { phase: Phase::Solid, density: 1500.0, friction: 0.6, restitution: 0.05 }
    }
}

/// [`Matter`] by material id.
#[derive(Clone)]
pub struct Matters(pub Box<[Matter; 256]>);

impl Matters {
    pub fn phases(&self) -> [Phase; 256] {
        self.0.each_ref().map(|m| m.phase)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PhysicsConfig {
    pub gravity: Vec3,
    /// Sub-steps a step is solved in.
    pub substeps: u32,
    /// Fraction of its speed and of its spin a body loses a second to the
    /// air.
    pub air_drag: f32,
    pub spin_drag: f32,
    /// Below this (m/s, for half a second) a body is put to sleep.
    pub sleep_speed: f32,
    /// Lower than this (metres) and a body is taken out of the world.
    pub floor_y: f64,
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            gravity: Vec3::new(0.0, -9.81, 0.0),
            substeps: 4,
            air_drag: 0.02,
            spin_drag: 0.08,
            sleep_speed: 0.06,
            floor_y: -1000.0,
        }
    }
}

/// What the last step did.
#[derive(Clone, Copy, Debug, Default)]
pub struct PhysStats {
    pub bodies: u32,
    pub awake: u32,
    pub contacts: u32,
    /// Balls tested against cubes.
    pub tests: u32,
    /// Chunks of the world held.
    pub chunks: u32,
    /// Wall-clock milliseconds the step took.
    pub step_ms: f32,
}

/// A rigid body: which voxels (and which model the renderer draws for
/// them).
#[derive(Clone)]
pub struct RigidBody {
    pub shape: Arc<VoxelShape>,
    pub model: u32,
    /// What of its model is not there (for whoever draws it): see
    /// [`Cut`].
    pub cut: Cut,
}

/// What of a body's model is not of the body: a tree that has come down
/// is its whole model but for the ball a blast took out of it and the
/// stump it left standing. In the model's own voxels, from its corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    /// A ball taken out of it: its middle and its radius (0: none).
    pub ball: [f32; 4],
    /// Nothing of it lower than this.
    pub below: f32,
}

impl Default for Cut {
    fn default() -> Self {
        Self { ball: [0.0; 4], below: -1e9 }
    }
}

/// Where a body's centre of mass is (metres, world) and how it is turned.
#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
pub struct Pose {
    pub pos: DVec3,
    pub rot: Quat,
}

/// Its pose a step ago (what is shown is between the two).
#[derive(Clone, Copy, Debug)]
pub struct PrevPose(pub Pose);

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct Velocity {
    pub lin: Vec3,
    pub ang: Vec3,
}

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct Sleep {
    /// Seconds it has been all but still.
    pub still_s: f32,
    pub asleep: bool,
    /// Of rubble: where it was when it last stirred from its place, and
    /// the seconds it has stayed there since ([`STAYS_S`]).
    pub at: Option<Pose>,
    pub stays_s: f32,
    /// Liquid stood within a metre of it when it was last looked for
    /// (every step it is awake, twice a second asleep): only then can
    /// any of it be seen through water from the air, and whoever draws
    /// it need ask the world nothing about what of it is hidden.
    pub wet: bool,
}

/// What of a body was in liquid when it was last looked at. Kept by the
/// step for every body that has been in any, or had liquid lying in
/// sheets about it ([`crate::sheet`]); a body that has not, has none.
///
/// Apart from [`Sleep`], which is made anew whenever a body is woken:
/// this is not to be forgotten then. A body asleep is asked twice a
/// second whether the liquid about it stands as it did (`part`) - a
/// sheet has no voxels of the world's to change, and nobody else would
/// tell it that a wave has come or its pond has run out.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct Soak {
    /// The share of it that is in liquid, 0..1.
    pub part: f32,
    /// Liquid lying in sheets was about it - or a body of the world's
    /// that the sheets have taken, whether any of it is left there or
    /// not. (For whoever draws it: such liquid is not in the world's
    /// voxels, and what of the world's is there may be gone.)
    pub sheet: bool,
    /// `part` is of the body as it lies asleep: found at the first step
    /// it is asleep in. (Until then it is of the body as it was at the
    /// start of its last step awake - a hair from where it came to
    /// rest, and a crate afloat has a layer of its voxels at the
    /// surface: asked against that, it was woken twice a second by a
    /// pond that had not moved.)
    pub lain: bool,
    /// Cubic metres of it that were in a sheet's liquid a step ago; of
    /// those that have gone into it as it went down, the ones the sheet
    /// has not yet been shouldered aside for; and whether it has done
    /// its going in - it shoulders nothing more until it has been out
    /// of the sheet (see `step`, where a body is immersed).
    pub sunk: f32,
    pub owed: f32,
    pub plunged: bool,
}

/// Everything a body needs, to spawn one with.
pub struct BodyBundle {
    pub body: RigidBody,
    pub pose: Pose,
    pub prev: PrevPose,
    pub velocity: Velocity,
    pub sleep: Sleep,
}

impl Bundle for BodyBundle {
    fn give(self, world: &mut World, e: Entity) {
        (self.body, self.pose, self.prev, self.velocity, self.sleep).give(world, e);
    }
}

impl BodyBundle {
    pub fn new(shape: Arc<VoxelShape>, model: u32, pos: DVec3, rot: Quat) -> Self {
        let pose = Pose { pos, rot };
        Self {
            body: RigidBody { shape, model, cut: Cut::default() },
            pose,
            prev: PrevPose(pose),
            velocity: Velocity::default(),
            sleep: Sleep::default(),
        }
    }

    pub fn with_velocity(mut self, lin: Vec3, ang: Vec3) -> Self {
        self.velocity = Velocity { lin, ang };
        self
    }

    pub fn with_cut(mut self, cut: Cut) -> Self {
        self.body.cut = cut;
        self
    }
}

pub struct PhysicsPlugin {
    pub config: PhysicsConfig,
    pub matters: Matters,
    pub voxels: WorldVoxels,
}

impl crate::app::Plugin for PhysicsPlugin {
    fn build(self, sim: &mut Sim) {
        sim.world.insert_resource(self.config);
        sim.world.insert_resource(self.matters);
        sim.world.insert_resource(self.voxels);
        sim.world.insert_resource(PhysStats::default());
        sim.world.insert_resource(SnapshotOut::default());
        sim.world.insert_resource(Scratch::default());
        sim.world.register::<RigidBody>();
        sim.world.register::<Pose>();
        sim.world.register::<PrevPose>();
        sim.world.register::<Velocity>();
        sim.world.register::<Sleep>();
        sim.world.register::<Soak>();
        sim.world.register::<Joint>();
        sim.on_step(StepSet::Physics, step);
        sim.on_extract(extract);
    }
}

// ---------------------------------------------------------------------
// contacts

/// Radius of a surface voxel's ball, voxels.
const BALL: f32 = 0.5;
/// A ball this near a cube (voxels, from its middle) is a contact, though
/// it may not touch yet: what it must not pass through this step.
const REACH: f32 = 1.0;
/// How far into solid a ball's middle is looked for a way out, cells.
const ESCAPE: i32 = 3;
const WORLD: u32 = u32::MAX;
/// Overlap left alone, metres.
const SLOP: f32 = 0.004;
/// Fastest two things are pushed apart, m/s.
const PUSH_MAX: f32 = 3.0;
/// A blow slower than this does not bounce, m/s.
const BOUNCE_MIN: f32 = 1.0;
/// A body asleep is woken when the share of it that is in liquid is
/// this much more or less than when it fell asleep: a voxel's rise or
/// fall of the surface about a crate (a twelfth of it).
const WAKE_PART: f32 = 0.06;
/// A body shoulders a sheet aside for no less of itself come to be in
/// it than this - so many cubic metres, or this share of the body,
/// whichever is more - nor more at once than `SHOULDER_MOST`; and only
/// while it goes down this fast, m/s.
const SHOULDER_M3: f32 = 0.01;
const SHOULDER_PART: f32 = 0.04;
const SHOULDER_MOST: f32 = 0.5;
const SHOULDER_SPEED: f32 = 0.25;

#[derive(Clone, Copy)]
struct Contact {
    a: u32,
    b: u32,
    /// The point of contact from each centre of mass, world axes, as
    /// found - and in each body's own axes.
    ra: Vec3,
    rb: Vec3,
    la: Vec3,
    lb: Vec3,
    /// From b toward a.
    n: Vec3,
    t1: Vec3,
    t2: Vec3,
    /// Gap when found (negative: overlap), and how far each body had
    /// moved this step by then.
    sep0: f32,
    dpa0: Vec3,
    dpb0: Vec3,
    mu: f32,
    rest: f32,
    key: u64,
    mn: f32,
    mt1: f32,
    mt2: f32,
    jn: f32,
    jt1: f32,
    jt2: f32,
    jn_max: f32,
    /// Speed along `n` when found.
    vn0: f32,
}

/// The nearest cubes to a ball at `pv`, of radius `r` (units of the grid
/// `solid` answers for): up to two, of different directions, given to
/// `found` as (direction from the cube to the ball, gap in cells, the
/// cube's cell). A ball whose middle is inside a cube gets the nearest
/// way out instead.
#[inline]
pub(crate) fn nearest(pv: Vec3, r: f32, solid: &impl Fn(IVec3) -> bool, mut found: impl FnMut(Vec3, f32, IVec3)) {
    let c = pv.floor().as_ivec3();
    if solid(c) {
        let mut best = (f32::MAX, Vec3::ZERO);
        for dz in -ESCAPE..=ESCAPE {
            for dy in -ESCAPE..=ESCAPE {
                for dx in -ESCAPE..=ESCAPE {
                    let n = c + IVec3::new(dx, dy, dz);
                    if solid(n) {
                        continue;
                    }
                    let lo = n.as_vec3();
                    let q = pv.clamp(lo, lo + 1.0);
                    let d2 = pv.distance_squared(q);
                    if d2 < best.0 {
                        best = (d2, q);
                    }
                }
            }
        }
        if best.0 < f32::MAX {
            let d = best.0.sqrt();
            if d > 1e-5 {
                found((best.1 - pv) / d, -(d + r), c);
            }
        } else {
            // Deeper in than that, with solid all round: the way out is
            // up. (Without this a piece shoved a hand's breadth into the
            // ground by its neighbours - forty of them breaking off at
            // once - met nothing at all, and fell through the world.)
            found(Vec3::Y, -(ESCAPE as f32 + r), c);
        }
        return;
    }
    // (as far as the ball reaches, and as far again as a voxel's ball
    // looks: a ball of half a cell looks at the cells round its own)
    let reach = r + REACH - BALL;
    let span = reach.ceil() as i32;
    let mut first = (reach * reach, Vec3::ZERO, IVec3::ZERO);
    let mut second = first;
    for dz in -span..=span {
        for dy in -span..=span {
            for dx in -span..=span {
                let n = c + IVec3::new(dx, dy, dz);
                if !solid(n) {
                    continue;
                }
                let lo = n.as_vec3();
                let q = pv.clamp(lo, lo + 1.0);
                let d2 = pv.distance_squared(q);
                if d2 < first.0 {
                    second = first;
                    first = (d2, q, n);
                } else if d2 < second.0 {
                    second = (d2, q, n);
                }
            }
        }
    }
    if first.0 >= reach * reach {
        return;
    }
    let d1 = first.0.sqrt().max(1e-5);
    let n1 = (pv - first.1) / d1;
    found(n1, d1 - r, first.2);
    // a second one only if it holds the ball from another side (a floor
    // and a wall), not the next cube of the same face
    if second.0 < reach * reach {
        let d2 = second.0.sqrt().max(1e-5);
        let n2 = (pv - second.1) / d2;
        if n1.dot(n2) < 0.5 {
            found(n2, d2 - r, second.2);
        }
    }
}

/// As [`nearest`], but that a ball whose middle is inside a cube is sent
/// up out of it, if up is a way out at all (within `ESCAPE` cells) -
/// not the nearest way, whichever that is.
///
/// For rubble, which has few points and finds itself inside the world
/// without having been driven there: a trunk lying through another (they
/// do not meet as bodies) when the other is written into the world has
/// a ring of its points inside the other's voxels - those on its one
/// side nearest out that way, those on its other side the other way.
/// Sent each its nearest way they held it between them for good, never
/// still and never written (one tree in twenty felled in a crowd, in a
/// run in six). Sent up, it comes to lie across the other.
#[inline]
fn nearest_or_up(pv: Vec3, r: f32, solid: &impl Fn(IVec3) -> bool, mut found: impl FnMut(Vec3, f32, IVec3)) {
    let c = pv.floor().as_ivec3();
    if solid(c) {
        for up in 1..=ESCAPE {
            if !solid(c + IVec3::new(0, up, 0)) {
                found(Vec3::Y, -((c.y + up) as f32 - pv.y + r), c);
                return;
            }
        }
    }
    nearest(pv, r, solid, found)
}

pub(crate) struct Solid {
    pub(crate) pos: DVec3,
    pub(crate) rot: Quat,
    pub(crate) lin: Vec3,
    pub(crate) ang: Vec3,
    pub(crate) inv_mass: f32,
    pub(crate) inv_i: Mat3,
    shape: Arc<VoxelShape>,
    /// How far it has moved this step.
    dp: Vec3,
    asleep: bool,
    wake: bool,
    /// Finds its contacts afresh every this many sub-steps.
    stride: u32,
    id: u32,
    /// Push and twist of what liquid it is in, per kilogram and through
    /// its inertia: velocity gained a second.
    lift: Vec3,
    twist: Vec3,
    /// Fraction of speed and spin lost a second to air and liquid.
    drag: f32,
    spin_drag: f32,
    /// The share of it that is in liquid (as [`Soak::part`]).
    part: f32,
    /// What the liquid it is in gives it of the liquid's own speed:
    /// velocity gained a second, against `drag` (see [`immerse`]).
    wash: Vec3,
    /// Cubic metres of it that are in a sheet's liquid, and where the
    /// middle of that is (metres, world).
    sunk: f32,
    sunk_at: DVec3,
}

impl Solid {
    #[inline]
    pub(crate) fn vel_at(&self, r: Vec3) -> Vec3 {
        self.lin + self.ang.cross(r)
    }

    #[inline]
    pub(crate) fn push(&mut self, r: Vec3, j: Vec3) {
        self.lin += j * self.inv_mass;
        self.ang += self.inv_i * r.cross(j);
    }

    fn turned(&mut self) {
        if self.asleep {
            self.inv_i = Mat3::ZERO;
            return;
        }
        let r = Mat3::from_quat(self.rot);
        self.inv_i = r * self.shape.inv_inertia * r.transpose();
    }
}

/// The box of the world's voxels a body may meet in a step of `dt`: all
/// that is within its reach, whichever way it is turned - or, of a thing
/// that touches the world at few points far apart (a felled tree:
/// `VoxelShape::as_felled`), the box those points lie in as it is turned
/// now, with the points its volume is felt at, and as far round that as
/// it can move or turn in the step.
///
/// (A tree's trunk is fifteen metres of pole: the cube round all it
/// could reach is some eight thousand chunks of a metre, nearly all of
/// them air, to be looked up for every tree at every step; the box it
/// lies in is a few dozen to a few hundred. With felled trees left to
/// come to rest and the cube looked up for each, twelve blasts in a row
/// took 13.1 s to step, physics up to 54 and 65 ms a step; with the
/// box, 8.9 s, and under 19 ms in all but one two-second spell of it.)
fn about(pos: DVec3, rot: Quat, lin: Vec3, ang: Vec3, shape: &VoxelShape, dt: f32) -> ([i64; 3], [i64; 3]) {
    let v = VOXEL_M as f64;
    let c = pos / v;
    if shape.rubble && shape.radius > 1.0 {
        let turn = Mat3::from_quat(rot);
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        for p in shape.shell.iter().chain(&shape.samples) {
            let w = turn * *p;
            lo = lo.min(w);
            hi = hi.max(w);
        }
        // (as far out as a point buried in the ground looks for the way
        // out of it: `ESCAPE`)
        let more = ((lin.length() + ang.length() * shape.radius) * dt + shape.ball) as f64 / v + ESCAPE as f64 + 1.0;
        let (lo, hi) = (c + lo.as_dvec3() / v - more, c + hi.as_dvec3() / v + more);
        return (
            [lo.x.floor() as i64, lo.y.floor() as i64, lo.z.floor() as i64],
            [hi.x.floor() as i64, hi.y.floor() as i64, hi.z.floor() as i64],
        );
    }
    let reach = (shape.radius + lin.length() * dt) as f64 / v + 2.0;
    (
        [(c.x - reach).floor() as i64, (c.y - reach).floor() as i64, (c.z - reach).floor() as i64],
        [(c.x + reach).floor() as i64, (c.y + reach).floor() as i64, (c.z + reach).floor() as i64],
    )
}

/// Rubble that has stayed in its place so long (seconds) is asleep,
/// whatever its speed is said to be: no further from where it was than
/// `STAY_SLIP` (metres: half a voxel), no point of it further by its
/// turning than `STAY_TURN` - what `rubble` asks of a thing that is to
/// be written: that it lie still, not that it be slow.
///
/// A body sleeps when it is slow, and what is slow is told from the
/// speed the last step left it with. A lump with a trunk written
/// through it - felled trees pass through other rubble, and are written
/// where they lie - is pushed out of the trunk's voxels one way by its
/// points on the one side and the other way by those on the other; one
/// at the foot of ground too steep to lie on is on the slope's plane
/// at one step and on a cube that stands out of it at the next
/// ([`meets`]). Neither goes anywhere, and neither is ever slow: a
/// tenth of a metre a second and more, this way and that, for as long
/// as it was looked at. (They were left bodies until they had been
/// down twenty seconds, and then written though they moved - one or
/// two lumps and trees of every thirty blasts' three thousand. What
/// does not leave its place in a second is at rest, and is found so
/// at once.)
const STAYS_S: f32 = 1.0;
const STAY_SLIP: f32 = 0.5 * VOXEL_M;
const STAY_TURN: f32 = VOXEL_M;
/// ... and rubble is slow enough to sleep at so many times the speed
/// anything else is: a lump kept from rolling ([`unroll`]) on a
/// hillside crept down it at seven hundredths of a metre a second,
/// neither held nor let go, for as long as it was looked at.
const RUBBLE_SLEEPS: f32 = 2.5;

/// A long thing all of whose bearing is further over its middle than
/// this (metres) hangs: see [`against_world`].
const HANGS: f32 = 0.5;

/// The steepest ground rubble comes to rest on: its rise over its run
/// (a slope of some forty degrees - the benchmark's hillside is of
/// thirty-three, and what a blast throws out is to lie on that).
const STEEP: f32 = 0.8;
/// ... and how much less it rubs on steeper ground than on a floor.
const STEEP_RUBS: f32 = 0.5;
/// What keeps rubble from rolling holds it as hard as so many times its
/// weight would, at the most (see [`unroll`]).
const ROLL_HOLD: f32 = 3.0;

/// The lie of the ground about the cell `c` of `win`, where it is
/// steeper than rubble comes to rest on: the way straight out of it,
/// and a place on it (from the window's corner, voxels) - a plane laid
/// on the stairs the slope is of where `c` is, turned as what bears
/// stands higher or lower four voxels to each side.
///
/// The world is voxels, and a slope of it is stairs: whatever the
/// slope, what stands on a tread is pushed straight up by it and
/// nothing pushes it down the stairs. So a lump lay where it landed on
/// the wall of a crater, sixty degrees steep and steeper, and a felled
/// tree lay on the same wall, its top up the slope - which is a tree
/// leaning in a crater to anyone who looks at it (of thirty-three felled
/// by twelve blasts, thirteen lay steeper than forty-nine degrees).
/// On ground this steep, rubble meets the slope and not its stairs: it
/// slides, to where the ground is less steep. So it does off a heap of
/// its own kind, whose sides are no steeper for it.
///
/// (Pushed the slope's way by each tread it met - the stairs still
/// there to go down one by one, a fall and a blow at each - a lump
/// crept down a slope of fifty degrees at a third of a metre a second
/// and stopped half way. With the plane laid through the middle of the
/// stairs, so that what lay on it lay half sunk in the treads, the
/// voxels of a tread to either side of a point held it between them:
/// the plane lies on the stairs' corners - half the rise of a voxel's
/// run over the top of the voxel at `c` - and what is under it is no
/// obstacle. And laid on the highest of the corners for four voxels
/// round, it stood over whatever lay in a hollow, beside a heap or at
/// the foot of a slope, and threw it out, again and again: one lump in
/// a run of twelve blasts in two never came to rest.)
fn steep(win: &Window, c: IVec3) -> Option<(Vec3, Vec3)> {
    const RUN: i32 = 4;
    const RISE: i32 = 7;
    let top = |x: i32, z: i32| (c.y - RISE..=c.y + RISE).rev().find(|&y| win.bears(IVec3::new(x, y, z))).unwrap_or(c.y - RISE - 1);
    let gx = (top(c.x + RUN, c.z) - top(c.x - RUN, c.z)) as f32 / (2 * RUN) as f32;
    let gz = (top(c.x, c.z + RUN) - top(c.x, c.z - RUN)) as f32 / (2 * RUN) as f32;
    let g = (gx * gx + gz * gz).sqrt();
    if g <= STEEP {
        return None;
    }
    let high = top(c.x, c.z) as f32 + 1.0 + 0.5 * g.min(2.0);
    Some((Vec3::new(-gx, 1.0, -gz).normalize(), Vec3::new(c.x as f32 + 0.5, high, c.z as f32 + 0.5)))
}

/// What a ball at `pv`, of radius `r` (voxels, from the corner of `win`),
/// meets of the world: up to three things, each the way out of it, the
/// gap to it, the cell of it, and how much less the ball rubs on it than
/// on a floor (1: no less). The cubes nearest it ([`nearest`]) - or, of
/// rubble, what bears; and where what is under it is steep, the slope
/// and not its stairs ([`steep`]): then of the cubes only one that
/// stands out of the slope - a wall, a trunk.
///
/// What is under it: what bears in its own column, from a voxel over
/// its middle to three under. (Asked of the cubes within its reach - a
/// voxel - the slope was there while the ball was near a tread and gone
/// when the plane, which stands up to a voxel over the treads, had
/// pushed it out of reach of them: a lump lay trembling between the
/// two for as long as it was looked at, one in a run of twelve blasts
/// in six.)
fn meets(win: &Window, pv: Vec3, r: f32, rubble: bool) -> ([(Vec3, f32, IVec3, f32); 3], usize) {
    // (rubble is borne only by what has some body to it - not by the
    // bough of a standing tree, through which it falls: `Window::bears`)
    let solid = |c: IVec3| if rubble { win.bears(c) } else { win.solid(c) };
    let mut met = [(Vec3::ZERO, 0f32, IVec3::ZERO, 1f32); 3];
    let mut n_met = 0;
    let mut found = |n: Vec3, gap: f32, cell: IVec3| {
        if n_met < 2 {
            met[n_met] = (n, gap, cell, 1.0);
            n_met += 1;
        }
    };
    if !rubble {
        nearest(pv, r, &solid, &mut found);
        return (met, n_met);
    }
    nearest_or_up(pv, r, &solid, &mut found);
    let c = pv.floor().as_ivec3();
    let under = (c.y - 3..=c.y + 1).rev().map(|y| IVec3::new(c.x, y, c.z)).find(|&cell| win.bears(cell));
    let Some((cell, (n, on))) = under.and_then(|cell| steep(win, cell).map(|s| (cell, s))) else { return (met, n_met) };
    // (it rubs half as hard as on a floor: the plane is laid on stairs,
    // and jolts what slides on it at every one - which was as good as
    // rubbing twice as hard: a trunk went down a slope of fifty degrees
    // in fits, a fifth of a metre a second)
    let mut out = [(n, (pv - on).dot(n) - r, cell, STEEP_RUBS), met[0], met[1]];
    let mut n_out = 1;
    for m in &met[..n_met] {
        if (m.2.as_vec3() + 0.5 - on).dot(n) > 0.0 {
            out[n_out] = *m;
            n_out += 1;
        }
    }
    (out, n_out)
}

/// Contacts of body `i` with the world's voxels.
fn against_world(i: usize, b: &Solid, win: &Window, matters: &Matters, out: &mut Vec<Contact>) -> u32 {
    if !win.any_solid {
        return 0;
    }
    let base = DVec3::new(win.base[0] as f64, win.base[1] as f64, win.base[2] as f64);
    let org = (b.pos / VOXEL_M as f64 - base).as_vec3();
    let rot = Mat3::from_quat(b.rot);
    // (the body's balls: half a cell of its own each, whatever its cells
    // - or what the shape says: see `VoxelShape::ball`)
    let ball = b.shape.ball;
    let start = out.len();
    // (what a thing that has lost its hold rubs with, wherever it
    // touches: `VoxelShape::slick`)
    let grip = b.shape.grip;
    for (k, p) in b.shape.shell.iter().enumerate() {
        let w = rot * *p;
        let (met, n_met) = meets(win, org + w / VOXEL_M, ball / VOXEL_M, b.shape.rubble);
        for &(n, gap, cell, rubs) in &met[..n_met] {
            let ma = matters.0[b.shape.shell_mat[k] as usize];
            let mb = matters.0[win.material(cell) as usize];
            out.push(contact(
                i as u32,
                WORLD,
                w - n * ball,
                Vec3::ZERO,
                n,
                gap * VOXEL_M,
                // (it rubs the harder - a felled tree's boughs dig in -
                // on what it lies on, not on what it leans against, nor
                // on ground too steep to lie on: a trunk propped on a
                // standing one slides off it)
                (ma.friction * mb.friction).sqrt() * rubs * if grip < 1.0 || n.y > 0.8 { grip } else { 1.0 },
                ma.restitution.max(mb.restitution),
                ((b.id as u64) << 32) | ((k as u64 & 0xFFFFF) << 12) | 0xFFF,
            ));
        }
    }
    // A pole does not hang. A felled tree touches the world at a few
    // points of its trunk, three quarters of a metre apart along it:
    // the edge of a crater's lip passes between two rings of them, the
    // topmost comes to rest on the lip, and the tree hangs there by its
    // top, straight down into the crater, swinging - for two minutes,
    // in the run it was found in, and for good (2026-12-10; `lies`
    // called it held, its one point being right over its middle). What
    // bears a long thing up at points that are all well over its
    // middle bears nothing a pole could hang by: it is let go, and
    // falls until something under its middle meets it.
    if b.shape.long {
        let bears = |c: &Contact| c.n.y > 0.3 && c.sep0 <= 0.25 * VOXEL_M;
        let hung = out[start..].iter().filter(|c| bears(c)).count();
        if hung > 0 && out[start..].iter().filter(|c| bears(c)).all(|c| c.ra.y > HANGS) {
            let rest: Vec<Contact> = out.drain(start..).filter(|c| !bears(c)).collect();
            out.extend(rest);
        }
    }
    b.shape.shell.len() as u32
}

/// Contacts of the balls of `a` with the cubes of `b`.
fn against_body(ai: usize, a: &Solid, bi: usize, b: &Solid, matters: &Matters, out: &mut Vec<Contact>) -> u32 {
    let ra = Mat3::from_quat(a.rot);
    let rb = Mat3::from_quat(b.rot);
    let rb_inv = rb.transpose();
    let d = (a.pos - b.pos).as_vec3();
    let into = rb_inv * ra;
    // (in b's cells, which may not be a's size: a's balls are as large
    // in them as they are)
    let size = b.shape.cell;
    let ball = a.shape.ball;
    let r = ball / size;
    let reach = r + REACH - BALL;
    let org = (rb_inv * d + b.shape.com) / size;
    let hi = Vec3::new(b.shape.dims[0] as f32, b.shape.dims[1] as f32, b.shape.dims[2] as f32) + reach;
    let solid = |c: IVec3| b.shape.solid(c);
    let mut tests = 0;
    for (k, p) in a.shape.shell.iter().enumerate() {
        let g = org + (into * *p) / size;
        if g.cmplt(Vec3::splat(-reach)).any() || g.cmpgt(hi).any() {
            continue;
        }
        tests += 1;
        nearest(g, r, &solid, |nb, gap, cell| {
            let n = rb * nb;
            let ma = matters.0[a.shape.shell_mat[k] as usize];
            let mb = matters.0[b.shape.material(cell) as usize];
            let at_a = ra * *p - n * ball;
            out.push(contact(
                ai as u32,
                bi as u32,
                at_a,
                d + at_a - n * (gap * size),
                n,
                gap * size,
                (ma.friction * mb.friction).sqrt(),
                ma.restitution.max(mb.restitution),
                ((a.id as u64) << 32) | ((k as u64 & 0xFFFFF) << 12) | (b.id as u64 & 0xFFF),
            ));
        });
    }
    tests
}

#[allow(clippy::too_many_arguments)]
fn contact(a: u32, b: u32, ra: Vec3, rb: Vec3, n: Vec3, sep0: f32, mu: f32, rest: f32, key: u64) -> Contact {
    let (t1, t2) = n.any_orthonormal_pair();
    Contact {
        a,
        b,
        ra,
        rb,
        la: Vec3::ZERO,
        lb: Vec3::ZERO,
        n,
        t1,
        t2,
        sep0,
        dpa0: Vec3::ZERO,
        dpb0: Vec3::ZERO,
        mu,
        rest,
        key,
        mn: 0.0,
        mt1: 0.0,
        mt2: 0.0,
        jn: 0.0,
        jt1: 0.0,
        jt2: 0.0,
        jn_max: 0.0,
        vn0: 0.0,
    }
}

/// Of the contacts from `start` on - one body's with the world, or with
/// one other body - keep what a resting face needs: for each direction
/// they push in, the deepest and the outermost eight ways round.
fn reduce(contacts: &mut Vec<Contact>, start: usize) {
    const KEEP: usize = 9;
    if contacts.len() - start <= KEEP {
        return;
    }
    struct Group {
        n: Vec3,
        t1: Vec3,
        t2: Vec3,
        best: [(f32, usize); KEEP],
    }
    let mut groups: Vec<Group> = Vec::new();
    for i in start..contacts.len() {
        let c = &contacts[i];
        let g = match groups.iter().position(|g| g.n.dot(c.n) > 0.9) {
            Some(g) => g,
            None if groups.len() < 8 => {
                let (t1, t2) = c.n.any_orthonormal_pair();
                groups.push(Group { n: c.n, t1, t2, best: [(f32::MAX, usize::MAX); KEEP] });
                groups.len() - 1
            }
            // more directions than are kept: with the nearest
            None => {
                let mut near = 0;
                for (k, g) in groups.iter().enumerate() {
                    if g.n.dot(c.n) > groups[near].n.dot(c.n) {
                        near = k;
                    }
                }
                near
            }
        };
        let g = &mut groups[g];
        let (u, v) = (c.ra.dot(g.t1), c.ra.dot(g.t2));
        // smaller is better in every slot: the gap, then how far out the
        // point is each of eight ways (negated)
        let score = [c.sep0, -u, u, -v, v, -(u + v), u + v, -(u - v), u - v];
        for (slot, s) in score.iter().enumerate() {
            if *s < g.best[slot].0 {
                g.best[slot] = (*s, i);
            }
        }
    }
    let mut keep: Vec<usize> = groups.iter().flat_map(|g| g.best.iter().map(|b| b.1)).filter(|&i| i != usize::MAX).collect();
    keep.sort_unstable();
    keep.dedup();
    let kept: Vec<Contact> = keep.iter().map(|&i| contacts[i]).collect();
    contacts.truncate(start);
    contacts.extend(kept);
}

/// Masses along the contact's three directions, and where it is in each
/// body's own axes.
fn prepare(c: &mut Contact, bodies: &[Solid], warm: &HashMap<u64, Vec3>) {
    let a = &bodies[c.a as usize];
    let along = |a: &Solid, r: Vec3, d: Vec3| a.inv_mass + d.dot((a.inv_i * r.cross(d)).cross(r));
    let (mut kn, mut k1, mut k2) = (along(a, c.ra, c.n), along(a, c.ra, c.t1), along(a, c.ra, c.t2));
    c.la = a.rot.inverse() * c.ra;
    c.dpa0 = a.dp;
    let mut v = a.vel_at(c.ra);
    if c.b != WORLD {
        let b = &bodies[c.b as usize];
        kn += along(b, c.rb, c.n);
        k1 += along(b, c.rb, c.t1);
        k2 += along(b, c.rb, c.t2);
        c.lb = b.rot.inverse() * c.rb;
        c.dpb0 = b.dp;
        v -= b.vel_at(c.rb);
    }
    let inv = |k: f32| if k > 1e-12 { 1.0 / k } else { 0.0 };
    c.mn = inv(kn);
    c.mt1 = inv(k1);
    c.mt2 = inv(k2);
    c.vn0 = v.dot(c.n);
    if let Some(j) = warm.get(&c.key) {
        c.jn = j.dot(c.n).max(0.0);
        let lim = c.mu * c.jn;
        c.jt1 = j.dot(c.t1).clamp(-lim, lim);
        c.jt2 = j.dot(c.t2).clamp(-lim, lim);
    }
}

#[inline]
fn apply(c: &Contact, bodies: &mut [Solid], j: Vec3) {
    bodies[c.a as usize].push(c.ra, j);
    if c.b != WORLD {
        bodies[c.b as usize].push(c.rb, -j);
    }
}

#[inline]
fn relative(c: &Contact, bodies: &[Solid]) -> Vec3 {
    let v = bodies[c.a as usize].vel_at(c.ra);
    if c.b != WORLD {
        v - bodies[c.b as usize].vel_at(c.rb)
    } else {
        v
    }
}

pub(crate) struct Soft {
    pub(crate) bias_rate: f32,
    pub(crate) mass_scale: f32,
    pub(crate) impulse_scale: f32,
}

pub(crate) fn soft(hertz: f32, zeta: f32, h: f32) -> Soft {
    let omega = 2.0 * std::f32::consts::PI * hertz;
    let a1 = 2.0 * zeta + h * omega;
    let a2 = h * omega * a1;
    let a3 = 1.0 / (1.0 + a2);
    Soft { bias_rate: omega / a1, mass_scale: a2 * a3, impulse_scale: a3 }
}

fn solve(contacts: &mut [Contact], bodies: &mut [Solid], h: f32, pull: bool) {
    let hertz = (0.25 / h).min(30.0);
    let (among, on_world) = (soft(hertz, 10.0, h), soft(2.0 * hertz, 10.0, h));
    // One way through the list with the pull and the other way without:
    // each contact is solved knowing only what those before it did, and a
    // crate landing flat would take the blow on the corner that happens
    // to be first, rock, and walk a centimetre or two toward it.
    let n = contacts.len();
    for k in 0..n {
        let c = &mut contacts[if pull { k } else { n - 1 - k }];
        // rubbing first: what holds a thing up is solved last and holds
        let lim = c.mu * c.jn;
        let v = relative(c, bodies);
        let j1 = (c.jt1 - c.mt1 * v.dot(c.t1)).clamp(-lim, lim);
        let j2 = (c.jt2 - c.mt2 * v.dot(c.t2)).clamp(-lim, lim);
        let j = c.t1 * (j1 - c.jt1) + c.t2 * (j2 - c.jt2);
        c.jt1 = j1;
        c.jt2 = j2;
        apply(c, bodies, j);

        // the gap as it is now
        let a = &bodies[c.a as usize];
        let mut d = a.dp - c.dpa0 + a.rot * c.la - c.ra;
        if c.b != WORLD {
            let b = &bodies[c.b as usize];
            d -= b.dp - c.dpb0 + b.rot * c.lb - c.rb;
        }
        let s = c.sep0 + d.dot(c.n);
        let sf = if c.b == WORLD { &on_world } else { &among };
        let (bias, mass_scale, impulse_scale) = if s > 0.0 {
            // not touching yet: may close the gap this sub-step, no more
            (s / h, 1.0, 0.0)
        } else if pull {
            ((sf.bias_rate * (s + SLOP).min(0.0)).max(-PUSH_MAX), sf.mass_scale, sf.impulse_scale)
        } else {
            (0.0, 1.0, 0.0)
        };
        let vn = relative(c, bodies).dot(c.n);
        let dj = -c.mn * mass_scale * (vn + bias) - impulse_scale * c.jn;
        let jn = (c.jn + dj).max(0.0);
        let j = c.n * (jn - c.jn);
        c.jn = jn;
        c.jn_max = c.jn_max.max(jn);
        apply(c, bodies, j);
    }
}

/// What lies on few points is kept from rolling on them as if it were
/// round ([`VoxelShape::roll`]): of its turning about each of its own
/// axes, as much is taken as a push on the world as hard as the one that
/// bears it up, so far from under its middle, would take - no more than
/// there is of it. So a lump on a slope stays where a cube would and
/// turns over where a cube would.
///
/// As hard as the one that bears it up - three times its weight at the
/// most (`ROLL_HOLD`), not as hard as the blow it lands with: taken by
/// that, a lump thrown twenty metres lost all its turning where it came
/// down and lay there at once, as if it had stuck (seen ten pictures to
/// the second, 2026-12-10). Held by so much it rolls on where it lands:
/// a lump that comes down at ten metres a second some five metres on
/// the level and ten down a hillside of thirty-three degrees, and lies.
/// (By twice its weight: one seen rolling ten metres and more on the
/// level, out of the picture.)
///
/// (Tried, 2026-12-10: the hold growing with every second a lump has
/// been awake past three, for those that bound on down the benchmark's
/// hillside - of thirty blasts' three thousand pieces some sixty are
/// still going sixteen seconds after their blast, the furthest fifty
/// to a hundred metres down. It made little of it: fifty still going,
/// as far. They do not roll, they bound - a slope of thirty-three
/// degrees is all but as steep as earth rubs on earth - and each blast
/// within three times its radius wakes them anew. Taken out again.)
fn unroll(contacts: &[Contact], bodies: &mut [Solid], borne: &mut Vec<f32>, weigh: f32) {
    borne.clear();
    borne.resize(bodies.len(), 0.0);
    let mut any = false;
    for c in contacts {
        if c.b == WORLD && c.jn > 0.0 && bodies[c.a as usize].shape.roll != Vec3::ZERO {
            borne[c.a as usize] += c.jn;
            any = true;
        }
    }
    if !any {
        return;
    }
    for (b, &push) in bodies.iter_mut().zip(borne.iter()) {
        if push <= 0.0 || b.asleep {
            continue;
        }
        let push = push.min(ROLL_HOLD * weigh / b.inv_mass.max(1e-9));
        let rot = Mat3::from_quat(b.rot);
        let mut own = rot.transpose() * b.ang;
        let (roll, inv) = (b.shape.roll, b.shape.inv_inertia);
        // (about each axis by itself: the shape's own axes are near
        // enough the ones it turns most easily about)
        let mut most = Vec3::new(inv.x_axis.x, inv.y_axis.y, inv.z_axis.z) * roll * push;
        if b.shape.long {
            // (a long thing is kept from pivoting as far as it lies:
            // on end it is a pole on its foot, and goes over)
            let up = rot.y_axis.y;
            most.x *= 1.0 - up * up;
            most.z *= 1.0 - up * up;
        }
        own -= own.clamp(-most, most);
        b.ang = rot * own;
    }
}

/// Lift and drag of the liquid a body is in - the world's own, in its
/// voxels, or a sheet's laid over the window (`Window::lay`) - and the
/// drag of the air.
fn immerse(b: &mut Solid, win: &Window, matters: &Matters, cfg: &PhysicsConfig, dt: f32) {
    b.lift = Vec3::ZERO;
    b.twist = Vec3::ZERO;
    b.drag = cfg.air_drag;
    b.spin_drag = cfg.spin_drag;
    b.part = 0.0;
    b.wash = Vec3::ZERO;
    b.sunk = 0.0;
    if !win.any_liquid {
        return;
    }
    let base = DVec3::new(win.base[0] as f64, win.base[1] as f64, win.base[2] as f64);
    // It is borne up as it will lie half a step on, by the way it is
    // going - not as it lies now. The lift is found once a step and
    // held through it, and the deeper a thing is the more it is lifted:
    // a spring, stepped forward from where it stands, that gains at
    // every swing unless the liquid's drag takes more - which it does
    // of a crate, and does not of a thin light thing, whose lift is all
    // there within a voxel. (A tile of snow one voxel thick hopped on
    // a pond for as long as anyone looked, a metre a second up and
    // down, in the water and out of it. From half a step on, the swing
    // neither gains nor loses by the stepping, and the drag ends it.)
    // And as it will be turned half a step on, for the same reason:
    // the liquid rights a thing that tips, and the same tile, kept from
    // hopping, rocked at seven radians a second where it floated.
    let org = ((b.pos + (b.lin * (0.5 * dt)).as_dvec3()) / VOXEL_M as f64 - base).as_vec3();
    let rot = {
        let w = b.ang * (0.25 * dt);
        let dq = Quat::from_xyzw(w.x, w.y, w.z, 0.0) * b.rot;
        Mat3::from_quat(Quat::from_xyzw(b.rot.x + dq.x, b.rot.y + dq.y, b.rot.z + dq.z, b.rot.w + dq.w).normalize())
    };
    let (mut force, mut torque, mut wet) = (Vec3::ZERO, Vec3::ZERO, 0f32);
    // Each of the points its volume is felt at stands for a block of it,
    // so many voxels high, and is borne up by as much of the block as
    // is under the liquid's surface (`Window::immersed`). (All or
    // nothing with the block's middle voxel, a crate afloat had a layer
    // of its points at the surface, a sixth of its lift, on and off: it
    // rocked there for as long as anyone looked and never fell asleep.)
    let tall = sample_tall(&b.shape);
    // (how the liquid runs past it: summed over what of it is in liquid,
    // with where each part is from its middle - and how heavy the liquid is)
    let (mut run, mut turn, mut lever, mut heavy) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, 0f32);
    // (... and how much of it is in a sheet's liquid, about where)
    let (mut sunk, mut sunk_at) = (0f32, Vec3::ZERO);
    for p in &b.shape.samples {
        let w = rot * *p;
        let Some((share, mat, u, sheet)) = win.immersed(org + w / VOXEL_M, tall) else { continue };
        // (a sheet whose keeper has not said what it is of: water)
        let rho = if mat == 0 { 1000.0 } else { matters.0[mat as usize].density };
        let f = -cfg.gravity * (rho * b.shape.sample_volume * share);
        force += f;
        torque += w.cross(f);
        wet += share;
        heavy += rho * share;
        if sheet {
            sunk += share;
            sunk_at += w * share;
        }
        if u != [0.0; 2] {
            let u = Vec3::new(u[0], 0.0, u[1]) * share;
            run += u;
            turn += w.cross(u);
            lever += w * share;
        }
    }
    if wet == 0.0 {
        return;
    }
    let n = b.shape.samples.len() as f32;
    let part = wet / n;
    b.part = part;
    if sunk > 0.0 {
        b.sunk = sunk * b.shape.sample_volume;
        b.sunk_at = b.pos + (sunk_at / sunk).as_dvec3();
    }
    b.lift = force * b.inv_mass;
    b.twist = b.inv_i * torque;
    // water takes most of a body's speed in a second, and of its spin
    b.drag += 2.5 * part;
    b.spin_drag += 2.5 * part;
    // ... of its speed through the water: where the liquid runs, its
    // drag is toward the liquid's own speed, and what is in it goes
    // with it - as far as the liquid can carry it ([`carry`]).
    if run != Vec3::ZERO {
        let carry = carry(&b.shape, heavy / wet);
        b.wash = run * (2.5 * carry / n);
        // And where it runs faster past one end of a thing than past
        // the other, it turns it about the upright: a log lying across
        // a stream is brought round. (Not about the level: the liquid
        // is known to run one way from its bed to its surface, and
        // what is half out of it is not to be rolled over by that.)
        let shear = turn - lever.cross(run) / wet;
        b.twist += b.inv_i * Vec3::new(0.0, shear.y * (2.5 * carry * b.shape.mass / n), 0.0);
    }
}

/// What a body's size is to a liquid running past it, metres: a thing
/// heavier than the liquid by as much again and this large is taken
/// along at half the liquid's speed.
const CARRY_M: f32 = 0.75;

/// The share of a liquid's speed that a body in it is drawn toward
/// (`rho`: what the liquid weighs, kg/m3). All of it, for what is no
/// heavier than the liquid: flotsam goes with a stream at the stream's
/// own speed, a crate or a tree. For what is heavier, the less the
/// heavier it is and the larger: by `(its weight for the liquid's - 1)
/// x its size / CARRY_M`, over one more than that.
///
/// A force with the body's size in it, and not the bare rate the
/// liquid's drag is. By the rate alone - toward the liquid's speed for
/// everything - a pebble and a boulder of one stone begin to slide at
/// the same stream, 1.7 m/s over them (2.5 a second of it, against
/// what a bed holds stone under water by: 0.7 x 6 m/s2). A real
/// stream's push is by the face a thing shows it and its hold on the
/// bed by its weight - one over its size between them - and that is
/// what a boulder staying means. By this reckoning a pebble of a
/// hand's breadth still goes at 2 m/s, a stone the size of a crate at
/// 4, a boulder of three metres at 12; and what sinks through a stream
/// is taken along at a part of its speed until it lies.
///
/// (Measured, `a_stream_carries_a_crate_and_leaves_a_boulder_lying`: a
/// stream a metre deep at 1.9 m/s, and on its bed a block of stone
/// 0.75 m square and 0.63 high. By the rate alone it crept 1.2 m down
/// the stream in ten seconds; with this it lies where it came down
/// and falls asleep, while a crate afloat beside it goes 17 m.)
///
/// In still liquid nothing is changed by it: the drag there is what it
/// was, for everything.
fn carry(shape: &VoxelShape, rho: f32) -> f32 {
    let volume = shape.samples.len() as f32 * shape.sample_volume;
    let heavier = shape.mass / (volume * rho.max(1.0)) - 1.0;
    if heavier <= 0.0 {
        return 1.0;
    }
    1.0 / (1.0 + heavier * volume.cbrt() / CARRY_M)
}

/// How many voxels high the block is that each of a shape's sample
/// points stands for.
fn sample_tall(shape: &VoxelShape) -> f32 {
    (shape.sample_volume.cbrt() / VOXEL_M).max(1.0)
}

/// The share of a body that is in liquid, as the window has it (as
/// [`immerse`] finds it).
fn wet_part(pos: DVec3, rot: Quat, shape: &VoxelShape, win: &Window) -> f32 {
    if !win.any_liquid || shape.samples.is_empty() {
        return 0.0;
    }
    let base = DVec3::new(win.base[0] as f64, win.base[1] as f64, win.base[2] as f64);
    let org = (pos / VOXEL_M as f64 - base).as_vec3();
    let rot = Mat3::from_quat(rot);
    let tall = sample_tall(shape);
    let wet: f32 = shape.samples.iter().filter_map(|p| win.immersed(org + rot * *p / VOXEL_M, tall)).map(|l| l.0).sum();
    wet / shape.samples.len() as f32
}

#[derive(Default)]
pub struct Scratch {
    bodies: Vec<Solid>,
    entities: Vec<Entity>,
    contacts: Vec<Contact>,
    windows: Vec<Option<Window>>,
    pairs: Vec<(u32, u32)>,
    order: Vec<u32>,
    warm: HashMap<u64, Vec3>,
    joints: Vec<crate::joints::Live>,
    /// Pairs of bodies a joint keeps from striking each other.
    apart: std::collections::HashSet<(u32, u32)>,
    /// How hard the world pushed up on each body this sub-step (see
    /// `unroll`).
    borne: Vec<f32>,
    /// Where bodies have gone into a sheet's liquid this step or come
    /// out of it (metres: x, z), and by how many cubic metres.
    shoulders: Vec<([f64; 2], f32)>,
}

fn step(world: &mut World) {
    let began = std::time::Instant::now();
    let dt = world.resource::<Time>().dt;
    let cfg = *world.resource::<PhysicsConfig>();
    let matters = world.resource::<Matters>();
    let mut voxels = world.resource_mut::<WorldVoxels>();
    let mut sc = world.resource_mut::<Scratch>();
    let sc = &mut *sc;
    let shapes = world.read::<RigidBody>();
    let mut poses = world.write::<Pose>();
    let mut prevs = world.write::<PrevPose>();
    let mut vels = world.write::<Velocity>();
    let mut sleeps = world.write::<Sleep>();
    let mut soaks = world.write::<Soak>();
    // (liquid lying in sheets, as their last step left it: it is not in
    // the world's voxels, and is laid over each body's window of them)
    let sheets = world.has_resource::<crate::sheet::Sheeted>().then(|| world.resource::<crate::sheet::Sheeted>());
    let subs = cfg.substeps.max(1);
    let h = dt / subs as f32;
    let step_no = world.resource::<Time>().step;

    // What was a body a step ago and is one no longer - taken out of the
    // simulation, or written into the world - may have had something
    // asleep on it, which nothing else would tell: that is woken, to
    // fall or to lie on what is there now. (Rubble lies on no rubble,
    // and is not looked at for rubble that has gone: eight pieces a step
    // become ground while a hillside settles.)
    for (b, e) in sc.bodies.iter().zip(&sc.entities) {
        if shapes.contains(*e) {
            continue;
        }
        for (other, body) in shapes.iter() {
            if b.shape.rubble && body.shape.rubble {
                continue;
            }
            let (Some(pose), Some(sleep)) = (poses.get(other), sleeps.get_mut(other)) else { continue };
            let reach = (b.shape.radius + body.shape.radius + 2.0 * VOXEL_M) as f64;
            if sleep.asleep && pose.pos.distance_squared(b.pos) < reach * reach {
                *sleep = Sleep { wet: sleep.wet, ..Sleep::default() };
            }
        }
    }
    sc.bodies.clear();
    sc.entities.clear();
    for (e, body) in shapes.iter() {
        let (Some(pose), Some(prev), Some(vel), Some(sleep)) = (poses.get(e), prevs.get_mut(e), vels.get(e), sleeps.get(e))
        else {
            continue;
        };
        prev.0 = *pose;
        let mut b = Solid {
            pos: pose.pos,
            rot: pose.rot,
            lin: vel.lin,
            ang: vel.ang,
            inv_mass: if sleep.asleep { 0.0 } else { 1.0 / body.shape.mass },
            inv_i: Mat3::ZERO,
            shape: body.shape.clone(),
            dp: Vec3::ZERO,
            asleep: sleep.asleep,
            wake: false,
            stride: subs,
            id: e.index,
            lift: Vec3::ZERO,
            twist: Vec3::ZERO,
            drag: 0.0,
            spin_drag: 0.0,
            part: 0.0,
            wash: Vec3::ZERO,
            sunk: 0.0,
            sunk_at: DVec3::ZERO,
        };
        b.turned();
        // how far its fastest point goes in a step, in voxels: more than
        // most of one, and its contacts are found afresh within the step
        let travel = (b.lin.length() + b.ang.length() * b.shape.radius) * dt / VOXEL_M;
        while b.stride > 1 && travel * b.stride as f32 / subs as f32 > 0.75 {
            b.stride /= 2;
        }
        sc.bodies.push(b);
        sc.entities.push(e);
    }
    let n = sc.bodies.len();

    // the joints between them (one whose body is gone is gone with it)
    let mut joints = world.write::<Joint>();
    sc.joints.clear();
    sc.apart.clear();
    if !joints.is_empty() {
        let place: HashMap<Entity, usize> = sc.entities.iter().enumerate().map(|(i, &e)| (e, i)).collect();
        for (e, j) in joints.iter() {
            let (a, b) = (place.get(&j.a).copied(), j.b.map(|b| place.get(&b).copied()));
            let (Some(a), Some(b)) = (a, match b {
                Some(None) => None,
                Some(Some(b)) => Some(Some(b)),
                None => Some(None),
            }) else {
                world.despawn_later(e);
                continue;
            };
            if let (Some(b), false) = (b, j.collide) {
                sc.apart.insert((a.min(b) as u32, a.max(b) as u32));
            }
            sc.joints.push(crate::joints::Live { entity: e, a, b, j: *j, force: 0.0 });
        }
    }

    // the world round each body that is awake, wide enough for the step
    // (what of it has not been asked about before is asked for first,
    // all of it together: see `WorldVoxels::prepare`)
    let round = |b: &Solid| about(b.pos, b.rot, b.lin, b.ang, &b.shape, dt);
    // (a body asleep is looked at twice a second, for liquid that has
    // come to stand about it since: see `Sleep::wet`)
    // (... and at once when it has just fallen asleep where liquid lies
    // in sheets: how much of it is in liquid as it lies is what it is
    // asked again from then on - see `Soak::lain`)
    let looked = |b: &Solid, soak: Option<&Soak>| {
        !b.asleep || (b.id as u64).wrapping_add(step_no) % 32 == 0 || soak.is_some_and(|s| s.sheet && !s.lain)
    };
    let boxes: Vec<([i64; 3], [i64; 3])> =
        sc.bodies.iter().zip(&sc.entities).filter(|(b, e)| looked(b, soaks.get(**e))).map(|(b, _)| round(b)).collect();
    voxels.prepare(&boxes);
    sc.windows.clear();
    for (b, &e) in sc.bodies.iter_mut().zip(&sc.entities) {
        if !looked(b, soaks.get(e)) {
            sc.windows.push(None);
            continue;
        }
        let (min, max) = round(b);
        let mut win = voxels.window(min, max);
        if let Some(lying) = sheets.as_ref().and_then(|s| s.over(win.base, max)) {
            win.lay(lying);
        }
        if let Some(sleep) = sleeps.get_mut(e) {
            sleep.wet = win.any_liquid;
        }
        let was = soaks.get(e).copied();
        if b.asleep {
            // Asleep, and the liquid about it stands otherwise than it
            // did - a sheet has come to it, a wave is passing under it,
            // the pond it floated on has run out: it is woken. (Asked
            // only where sheets are or were: liquid in the world's own
            // voxels wakes what is near when it changes, `fluid`.)
            if win.sheeted() || was.is_some_and(|s| s.sheet) {
                let part = wet_part(b.pos, b.rot, &b.shape, &win);
                match was {
                    // (the first look at it since it fell asleep: as it lies)
                    Some(s) if s.sheet && !s.lain => {
                        soaks.insert(e, Soak { part, lain: true, ..s });
                    }
                    _ => b.wake = (part - was.map_or(0.0, |s| s.part)).abs() > WAKE_PART,
                }
            }
            sc.windows.push(None);
            continue;
        }
        immerse(b, &win, &matters, &cfg, dt);
        if b.part > 0.0 || win.sheeted() || was.is_some() {
            // A body going into a sheet shoulders the liquid aside: by
            // as much more of it as is in the sheet than a step ago,
            // while it goes down into it at a quarter of a metre a
            // second or more - moved when it comes to a hundredth of a
            // cubic metre, or a twenty-fifth of the body, and no more
            // than half a cubic metre at once.
            //
            // Once for each time it goes in: from when it stops going
            // down until it has been out of the sheet altogether, it
            // moves no water. The sheet does not know a body stands in
            // it, so what is shouldered aside is taken from under the
            // body itself, and the body is borne up the less for it
            // while it is going down. Done for every dip of a thing
            // afloat, and undone as it rose, that drove the bobbing it
            // came from: a crate let fall into a pond six metres square
            // had the pond rocking 22 cm either way a quarter of a
            // minute later, ten shoulderings a second, and never slept.
            // (So one that rides on a sheet moves none of it, and the
            // tile it rides on comes to rest.)
            let (before, mut owed, mut plunged) = was.map_or((0.0, 0.0, false), |s| (s.sunk, s.owed, s.plunged));
            if !win.sheeted() || b.sunk <= 0.0 {
                (owed, plunged) = (0.0, false);
            } else if !plunged {
                if b.lin.y < -SHOULDER_SPEED {
                    owed += (b.sunk - before).max(0.0);
                } else {
                    (owed, plunged) = (0.0, true);
                }
            }
            if owed > SHOULDER_M3.max(SHOULDER_PART * b.shape.samples.len() as f32 * b.shape.sample_volume) {
                sc.shoulders.push(([b.sunk_at.x, b.sunk_at.z], owed.min(SHOULDER_MOST)));
                owed = 0.0;
            }
            soaks.insert(e, Soak { part: b.part, sheet: win.sheeted(), lain: false, sunk: b.sunk, owed, plunged });
        }
        sc.windows.push(Some(win));
    }
    drop(sheets);
    if !sc.shoulders.is_empty() {
        let mut sheeted = world.resource_mut::<crate::sheet::Sheeted>();
        for (at, m3) in sc.shoulders.drain(..) {
            sheeted.sheets.shoulder(at[0], at[1], m3);
        }
    }

    // which bodies may touch this step: balls round each, swept along x
    sc.order.clear();
    sc.order.extend(0..n as u32);
    let span = |b: &Solid| b.shape.radius + b.lin.length() * dt + VOXEL_M;
    {
        let bodies = &sc.bodies;
        sc.order.sort_unstable_by(|&i, &j| {
            let (a, b) = (&bodies[i as usize], &bodies[j as usize]);
            (a.pos.x - span(a) as f64).total_cmp(&(b.pos.x - span(b) as f64))
        });
    }
    sc.pairs.clear();
    for (k, &i) in sc.order.iter().enumerate() {
        let a = &sc.bodies[i as usize];
        let (ra, far) = (span(a), a.pos.x + span(a) as f64);
        for &j in &sc.order[k + 1..] {
            let b = &sc.bodies[j as usize];
            let rb = span(b);
            if b.pos.x - rb as f64 > far {
                break;
            }
            if a.asleep && b.asleep {
                continue;
            }
            // (rubble passes through rubble: see `VoxelShape::as_rubble`)
            if a.shape.rubble && b.shape.rubble {
                continue;
            }
            if a.pos.distance_squared(b.pos) < ((ra + rb) as f64).powi(2) && !sc.apart.contains(&(i.min(j), i.max(j))) {
                sc.pairs.push((i.min(j), i.max(j)));
            }
        }
    }

    sc.contacts.clear();
    let mut tests = 0;
    for s in 0..subs {
        // contacts: all of them at the start of the step, and again for
        // what moves fast
        let again = |b: &Solid| !b.asleep && s % b.stride == 0;
        if s > 0 {
            let (bodies, warm) = (&sc.bodies, &mut sc.warm);
            sc.contacts.retain(|c| {
                let stale = again(&bodies[c.a as usize]) || (c.b != WORLD && again(&bodies[c.b as usize]));
                if stale {
                    warm.insert(c.key, c.n * c.jn + c.t1 * c.jt1 + c.t2 * c.jt2);
                }
                !stale
            });
        }
        let fresh = sc.contacts.len();
        {
            // Finding what touches what is most of a step with many
            // bodies about (four times the solving of it, in a heap of a
            // hundred pieces), and each body's and each pair's part of it
            // is its own: they are found side by side, and taken in the
            // order they would have been found in one after another -
            // the same contacts in the same order, whatever the threads.
            use rayon::prelude::*;
            let (bodies, windows, matters): (&[Solid], &[Option<Window>], &Matters) = (&sc.bodies, &sc.windows, &matters);
            let world_of = |i: usize| -> (u32, Vec<Contact>) {
                let mut list = Vec::new();
                let mut t = 0;
                if let Some(win) = &windows[i] {
                    t = against_world(i, &bodies[i], win, matters, &mut list);
                }
                reduce(&mut list, 0);
                (t, list)
            };
            let pair_of = |&(i, j): &(u32, u32)| -> (u32, Vec<Contact>) {
                let (a, b) = (&bodies[i as usize], &bodies[j as usize]);
                let mut list = Vec::new();
                let mut t = against_body(i as usize, a, j as usize, b, matters, &mut list);
                reduce(&mut list, 0);
                let start = list.len();
                t += against_body(j as usize, b, i as usize, a, matters, &mut list);
                reduce(&mut list, start);
                (t, list)
            };
            let singles: Vec<usize> = (0..n).filter(|&i| again(&bodies[i])).collect();
            let pairs: Vec<(u32, u32)> = sc
                .pairs
                .iter()
                .copied()
                .filter(|&(i, j)| {
                    let (a, b) = (&bodies[i as usize], &bodies[j as usize]);
                    (again(a) || again(b)) && !(s > 0 && a.stride == subs && b.stride == subs)
                })
                .collect();
            // (a few are sooner done than handed out)
            let aside = singles.len() + pairs.len() >= 24;
            let found: Vec<(u32, Vec<Contact>)> = if aside {
                let mut f: Vec<_> = singles.par_iter().map(|&i| world_of(i)).collect();
                f.par_extend(pairs.par_iter().map(pair_of));
                f
            } else {
                singles.iter().map(|&i| world_of(i)).chain(pairs.iter().map(pair_of)).collect()
            };
            for (t, list) in found {
                tests += t;
                sc.contacts.extend(list);
            }
        }
        {
            let (bodies, warm) = (&sc.bodies, &sc.warm);
            for c in &mut sc.contacts[fresh..] {
                prepare(c, bodies, warm);
            }
        }

        // forces
        for b in sc.bodies.iter_mut().filter(|b| !b.asleep) {
            b.lin += (cfg.gravity + b.lift) * h;
            b.ang += b.twist * h;
            // (the liquid's drag is toward the liquid's speed: `immerse`)
            if b.wash != Vec3::ZERO {
                b.lin += b.wash * h;
            }
            b.lin *= 1.0 / (1.0 + h * b.drag);
            b.ang *= 1.0 / (1.0 + h * b.spin_drag);
        }
        // what was pushed with last time is pushed with again, to begin
        for i in 0..sc.contacts.len() {
            let c = sc.contacts[i];
            apply(&c, &mut sc.bodies, c.n * c.jn + c.t1 * c.jt1 + c.t2 * c.jt2);
        }
        // (joints before contacts: what holds a thing up is solved last,
        // and holds)
        crate::joints::begin(&mut sc.joints, &mut sc.bodies);
        crate::joints::solve(&mut sc.joints, &mut sc.bodies, h, true);
        solve(&mut sc.contacts, &mut sc.bodies, h, true);
        for b in sc.bodies.iter_mut().filter(|b| !b.asleep) {
            let step = b.lin * h;
            b.pos += step.as_dvec3();
            b.dp += step;
            let w = b.ang * (0.5 * h);
            let dq = Quat::from_xyzw(w.x, w.y, w.z, 0.0) * b.rot;
            b.rot = Quat::from_xyzw(b.rot.x + dq.x, b.rot.y + dq.y, b.rot.z + dq.z, b.rot.w + dq.w).normalize();
            b.turned();
        }
        crate::joints::solve(&mut sc.joints, &mut sc.bodies, h, false);
        solve(&mut sc.contacts, &mut sc.bodies, h, false);
        // (of the turning it is left with once the pull toward no
        // overlap is out of it: taken from the turning it had with the
        // pull in it, a trunk lying on level ground was kept from ever
        // settling the overlap, and crept four centimetres a second)
        unroll(&sc.contacts, &mut sc.bodies, &mut sc.borne, cfg.gravity.length() * h);
    }

    // joints: what each pushed with is kept for the next step; one that
    // had more to hold than it can gives way; and of two things joined,
    // one asleep is woken by the other's moving
    {
        let wake = 4.0 * cfg.sleep_speed;
        for l in &sc.joints {
            if l.j.breaks_at > 0.0 && l.force > l.j.breaks_at {
                world.despawn_later(l.entity);
                continue;
            }
            if let Some(j) = joints.get_mut(l.entity) {
                j.lin = l.j.lin;
                j.ang = l.j.ang;
            }
            let Some(b) = l.b else { continue };
            let fast = |b: &Solid| !b.asleep && b.lin.length() + b.ang.length() * b.shape.radius > wake;
            if sc.bodies[l.a].asleep && fast(&sc.bodies[b]) {
                sc.bodies[l.a].wake = true;
            }
            if sc.bodies[b].asleep && fast(&sc.bodies[l.a]) {
                sc.bodies[b].wake = true;
            }
        }
    }

    // a blow gives back part of its speed
    for i in 0..sc.contacts.len() {
        let c = sc.contacts[i];
        if c.rest <= 0.0 || c.vn0 > -BOUNCE_MIN || c.jn_max <= 0.0 {
            continue;
        }
        let vn = relative(&c, &sc.bodies).dot(c.n);
        let jn = (c.jn - c.mn * (vn + c.rest * c.vn0)).max(0.0);
        apply(&c, &mut sc.bodies, c.n * (jn - c.jn));
        sc.contacts[i].jn = jn;
    }

    // remembered for the next step; and what is asleep is woken by
    // anything that moves against it
    sc.warm.clear();
    let wake = 4.0 * cfg.sleep_speed;
    for c in &sc.contacts {
        sc.warm.insert(c.key, c.n * c.jn + c.t1 * c.jt1 + c.t2 * c.jt2);
        if c.b == WORLD || c.sep0 > SLOP + 0.25 * VOXEL_M {
            continue;
        }
        let (ia, ib) = (c.a as usize, c.b as usize);
        let fast = |b: &Solid| !b.asleep && b.lin.length() + b.ang.length() * b.shape.radius > wake;
        if sc.bodies[ia].asleep && fast(&sc.bodies[ib]) {
            sc.bodies[ia].wake = true;
        }
        if sc.bodies[ib].asleep && fast(&sc.bodies[ia]) {
            sc.bodies[ib].wake = true;
        }
    }

    let mut awake = 0;
    for (b, &e) in sc.bodies.iter().zip(&sc.entities) {
        let (Some(pose), Some(vel), Some(sleep)) = (poses.get_mut(e), vels.get_mut(e), sleeps.get_mut(e)) else {
            continue;
        };
        if b.pos.y < cfg.floor_y || !b.pos.is_finite() {
            world.despawn_later(e);
            continue;
        }
        if b.asleep {
            if b.wake {
                *sleep = Sleep { wet: sleep.wet, ..Sleep::default() };
                awake += 1;
            }
            continue;
        }
        pose.pos = b.pos;
        pose.rot = b.rot;
        let speed = b.lin.length() + b.ang.length() * b.shape.radius;
        sleep.still_s = if speed < cfg.sleep_speed * if b.shape.rubble { RUBBLE_SLEEPS } else { 1.0 } { sleep.still_s + dt } else { 0.0 };
        if b.shape.rubble {
            match sleep.at {
                Some(at) if (b.pos - at.pos).length() as f32 <= STAY_SLIP && b.rot.angle_between(at.rot) * b.shape.radius <= STAY_TURN => {
                    sleep.stays_s += dt
                }
                _ => (sleep.at, sleep.stays_s) = (Some(Pose { pos: b.pos, rot: b.rot }), 0.0),
            }
        }
        if sleep.still_s > 0.5 || sleep.stays_s > STAYS_S {
            sleep.asleep = true;
            *vel = Velocity::default();
        } else {
            vel.lin = b.lin;
            vel.ang = b.ang;
            awake += 1;
        }
    }
    *world.resource_mut::<PhysStats>() = PhysStats {
        bodies: n as u32,
        awake,
        contacts: sc.contacts.len() as u32,
        tests,
        chunks: voxels.len() as u32,
        step_ms: began.elapsed().as_secs_f32() * 1e3,
    };
    sc.windows.clear();
}

/// How a body lies on the world as it is (see [`lies`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct Lies {
    /// How many of the points it touches the world with touch it.
    pub points: u32,
    /// ... and its middle is over them - within reach of one, or with
    /// them on more sides of it than one: they can be all that holds it.
    pub over: bool,
    /// The part of it that is in liquid, 0..1.
    pub wet: f32,
}

impl Lies {
    /// Is it held up by the world - the ground, or liquid that bears it?
    pub fn held(&self) -> bool {
        (self.points > 0 && self.over) || self.wet > 0.25
    }
}

/// How the body of `shape` at `pose` lies on the world: asked of the
/// world's voxels as they are, whatever the last step made of it - a
/// body asleep is not stepped, and one that lay on another body may have
/// nothing under it now.
pub fn lies(voxels: &mut WorldVoxels, pose: &Pose, shape: &VoxelShape) -> Lies {
    lies_among(voxels, None, pose, shape)
}

/// [`lies`], asked of a simulation's world: with the liquid that lies
/// in sheets there, if it has any ([`crate::sheet`]). A thing afloat on
/// a stream is in liquid, and one on the bed of a lake that has been
/// taken and has run out is in none, though the world's voxels say
/// otherwise of both.
pub fn lies_in(world: &World, pose: &Pose, shape: &VoxelShape) -> Lies {
    let sheets = world.has_resource::<crate::sheet::Sheeted>().then(|| world.resource::<crate::sheet::Sheeted>());
    lies_among(&mut world.resource_mut::<WorldVoxels>(), sheets.as_deref(), pose, shape)
}

fn lies_among(voxels: &mut WorldVoxels, sheets: Option<&crate::sheet::Sheeted>, pose: &Pose, shape: &VoxelShape) -> Lies {
    let c = pose.pos / VOXEL_M as f64;
    let (lo, hi) = about(pose.pos, pose.rot, Vec3::ZERO, Vec3::ZERO, shape, 0.0);
    let mut win = voxels.window(lo, hi);
    if let Some(lying) = sheets.and_then(|s| s.over(win.base, hi)) {
        win.lay(lying);
    }
    let base = DVec3::new(win.base[0] as f64, win.base[1] as f64, win.base[2] as f64);
    let org = (c - base).as_vec3();
    let rot = Mat3::from_quat(pose.rot);
    let mut out = Lies::default();
    if win.any_liquid && !shape.samples.is_empty() {
        let wet = shape.samples.iter().filter(|p| win.liquid((org + rot * **p / VOXEL_M).floor().as_ivec3())).count();
        out.wet = wet as f32 / shape.samples.len() as f32;
    }
    if !win.any_solid {
        return out;
    }
    // (a point touches if it is no further than a quarter of a voxel
    // from what it meets as a step has it meet it - `meets`: at rest it
    // is within the slop of it)
    let near = 0.25;
    // where they touch, level, from under its middle (metres)
    let mut at: Vec<(f32, f32)> = Vec::new();
    for p in &shape.shell {
        let w = rot * *p;
        let (met, n_met) = meets(&win, org + w / VOXEL_M, shape.ball / VOXEL_M, shape.rubble);
        if met[..n_met].iter().any(|m| m.1 <= near) {
            at.push((w.x, w.z));
        }
    }
    out.points = at.len() as u32;
    // Its middle is over them if one of them is as near under it as it
    // can be held from (`VoxelShape::roll`, and a voxel or two), or if
    // no half of the way round it is without one.
    let within = shape.roll.max_element() + 2.0 * VOXEL_M;
    out.over = at.iter().any(|a| a.0 * a.0 + a.1 * a.1 <= within * within);
    if !out.over && at.len() >= 2 {
        let mut turns: Vec<f32> = at.iter().map(|a| a.1.atan2(a.0)).collect();
        turns.sort_by(|a, b| a.total_cmp(b));
        let mut widest = turns[0] + std::f32::consts::TAU - turns[turns.len() - 1];
        for k in 1..turns.len() {
            widest = widest.max(turns[k] - turns[k - 1]);
        }
        out.over = widest < 200f32.to_radians();
    }
    out
}

/// What the body of `shape` at `pose` meets of the world, as a step has
/// it meet it ([`meets`]): of each of its points that is within a voxel
/// of something, where the point is from the body's middle (metres, as
/// the body is turned), the way out of what it meets, the gap to it
/// (voxels: under 0, it is in it), and how much less it rubs there than
/// on a floor (under 1: it is the plane laid on ground too steep to lie
/// on, not a voxel). For whoever would know why a body does not come to
/// rest.
pub fn touches(voxels: &mut WorldVoxels, pose: &Pose, shape: &VoxelShape) -> Vec<(Vec3, Vec3, f32, f32)> {
    let c = pose.pos / VOXEL_M as f64;
    let (lo, hi) = about(pose.pos, pose.rot, Vec3::ZERO, Vec3::ZERO, shape, 0.0);
    let win = voxels.window(lo, hi);
    let base = DVec3::new(win.base[0] as f64, win.base[1] as f64, win.base[2] as f64);
    let org = (c - base).as_vec3();
    let rot = Mat3::from_quat(pose.rot);
    let mut out = Vec::new();
    if !win.any_solid {
        return out;
    }
    for p in &shape.shell {
        let w = rot * *p;
        let (met, n_met) = meets(&win, org + w / VOXEL_M, shape.ball / VOXEL_M, shape.rubble);
        out.extend(met[..n_met].iter().filter(|m| m.1 <= 1.0).map(|m| (w, m.0, m.1, m.3)));
    }
    out
}

/// The world's voxels `lo..=hi` are no longer what they were (something
/// was dug, built or broken there): what the simulation knew of them is
/// forgotten, and every body asleep within reach of them is woken - what
/// it lay on may be gone, or something may have been put in its way.
pub fn world_changed(world: &mut World, lo: [i64; 3], hi: [i64; 3]) {
    world.resource_mut::<WorldVoxels>().forget(lo, hi);
    wake_near(world, lo, hi);
}

/// Every body asleep within reach of the voxels `lo..=hi` is woken.
pub fn wake_near(world: &World, lo: [i64; 3], hi: [i64; 3]) {
    let v = VOXEL_M as f64;
    let (lo, hi) = (
        DVec3::new(lo[0] as f64, lo[1] as f64, lo[2] as f64) * v,
        DVec3::new((hi[0] + 1) as f64, (hi[1] + 1) as f64, (hi[2] + 1) as f64) * v,
    );
    let (shapes, poses) = (world.read::<RigidBody>(), world.read::<Pose>());
    let mut sleeps = world.write::<Sleep>();
    for (e, body) in shapes.iter() {
        let (Some(pose), Some(sleep)) = (poses.get(e), sleeps.get_mut(e)) else { continue };
        if !sleep.asleep {
            continue;
        }
        // (how far its middle is from the box, against how far it reaches)
        let d = (lo - pose.pos).max(pose.pos - hi).max(DVec3::ZERO).length();
        if d <= body.shape.radius as f64 + 2.0 * v {
            *sleep = Sleep { wet: sleep.wet, ..Sleep::default() };
        }
    }
}

/// A blast at `centre` (metres): every body within `reach` of it is
/// woken and thrown from it - at `speed` (m/s) beside it, less with
/// distance, nothing at `reach` - with a turn of its own.
pub fn blast(world: &mut World, centre: DVec3, reach: f32, speed: f32) {
    let poses = world.read::<Pose>();
    let shapes = world.read::<RigidBody>();
    let mut vels = world.write::<Velocity>();
    let mut sleeps = world.write::<Sleep>();
    for (e, pose) in poses.iter() {
        let (Some(vel), Some(sleep)) = (vels.get_mut(e), sleeps.get_mut(e)) else { continue };
        let away = (pose.pos - centre).as_vec3();
        let d = away.length();
        if d >= reach {
            continue;
        }
        let push = speed * (1.0 - d / reach).powi(2);
        // (outward, and up: what lies on the ground beside it is lifted,
        // not driven along it)
        let dir = (away.normalize_or_zero() + Vec3::Y * 0.6).normalize_or_zero();
        vel.lin += dir * push;
        let h = e.index.wrapping_mul(0x9E37_79B9);
        let unit = |s: u32| ((h >> s) & 255) as f32 / 255.0 - 0.5;
        // (a turn that takes its furthest point no faster than it would
        // a piece's, a stride across: the same turn given to a felled
        // tree - eleven radians a second, beside a great blast - had
        // its top going at eighty metres a second)
        let size = shapes.get(e).map_or(1.0, |b| (0.4 / b.shape.radius).min(1.0));
        vel.ang += Vec3::new(unit(0), unit(8), unit(16)) * push * size;
        *sleep = Sleep { wet: sleep.wet, ..Sleep::default() };
    }
}

fn extract(world: &mut World) {
    let time = *world.resource::<Time>();
    let stats = *world.resource::<PhysStats>();
    let mut out = world.resource_mut::<SnapshotOut>();
    let (shapes, poses, prevs, sleeps) =
        (world.read::<RigidBody>(), world.read::<Pose>(), world.read::<PrevPose>(), world.read::<Sleep>());
    let soaks = world.read::<Soak>();
    let ids = world.try_read::<voxel_ecs::id::Id>();
    // (liquid on the move may stand in the air between the eye and a
    // body that is dry)
    let loose = world.has_resource::<crate::fluid::Flow>() && world.resource::<crate::fluid::Flow>().awake() > 0;
    let snap = &mut out.0;
    let paused_edit = snap.step == time.step;
    snap.step = time.step;
    snap.dt = time.dt;
    snap.stats = stats;
    snap.bodies.clear();
    for (e, body) in shapes.iter() {
        let (Some(pose), Some(prev), Some(sleep)) = (poses.get(e), prevs.get(e), sleeps.get(e)) else { continue };
        snap.bodies.push(BodyPose {
            id: e.index,
            scene: ids.as_ref().and_then(|ids| ids.get(e)).map_or(0, |id| id.0),
            model: body.model,
            prev: prev.0,
            cur: *pose,
            asleep: sleep.asleep,
            com: body.shape.com,
            radius: body.shape.radius,
            cut: body.cut,
            wet: sleep.wet || loose,
            sheet: soaks.get(e).is_some_and(|s| s.sheet),
        });
    }
    if paused_edit {
        // No physics step ran to count the current bodies.
        snap.stats.bodies = snap.bodies.len() as u32;
        snap.stats.awake = snap.bodies.iter().filter(|b| !b.asleep).count() as u32;
    }
}

mod checkpoint;
pub use checkpoint::RigidCheckpoint;
