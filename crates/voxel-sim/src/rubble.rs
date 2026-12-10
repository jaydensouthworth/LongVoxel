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
//!
//! **Nothing is written but what lies**: at rest, with the world under
//! it. What is written is world for good - nothing steps it again - so a
//! thing written while it moved, or asleep on a body that has since
//! gone, hangs where it was for as long as the world lasts. A thing is
//! asked how it lies when it would be written ([`crate::physics::lies`]),
//! and its voxels, as they would be written, what is under them
//! ([`undersides`]); one that fails either is woken and left a body.
//! Liquid is not the world under it: a thing afloat is left a body too,
//! asleep, until its water is gone and it lies on the bed
//! (`AFLOAT_AGAIN_S`) - while one that has sunk is written where it
//! lies, under whatever stands over it, and liquid lying there in
//! sheets has the ground under it found again.
//! And nothing is written where a change to the world is afoot that the
//! simulation has not been told of (`Edited::afoot`): what it knows of
//! the ground there may be the ground as it was before a dig took it.
//! (Until 2026-12-09 more than eight trees down at once were written
//! two seconds after they fell wherever they then were, to be rid of
//! their cost: of the 83 that twelve blasts in a row felled, 73 were
//! written moving and 6 with nothing within half a metre under them. A
//! felled tree now costs little to step - `VoxelShape::as_felled` - and
//! all of them are let come to rest.)
//!
//! **What bears** a thing is something with some body to it
//! (`Window::bears`): not the bough of a standing tree, a line of bark
//! one voxel through, on which a lump came to rest and was written up
//! in the crown.
//!
//! **Each thing written is remembered** by itself (`fracture::Settled`),
//! for whoever changes the world near it to ask again whether it lies -
//! and here, for what was written afloat: when the liquid that bore it
//! has gone, that is said (`Settling::stranded`).

use crate::app::{Plugin, Sim, StepSet, Time};
use crate::ecs::{Entity, World};
use crate::physics::{Pose, RigidBody, Sleep, Velocity};
use crate::voxels::{Phase, WorldVoxels};
use crate::VOXEL_M;
use glam::{DVec3, IVec3, Mat3};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use voxel_engine::edit::{Edited, Keyed};

/// A body that becomes world again when it has slept long enough.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rubble {
    /// Seconds it has been asleep - or, with liquid by it or a long
    /// while a body (`LIE_LATE_S`), all but still: what floats rocks on
    /// the water long after it has come to rest there, and never
    /// sleeps; nor does a lump that trembles where it lies, between a
    /// slope too steep for it and the foot of it (one in a run of
    /// twelve blasts in two did, a tenth of a metre a second, for as
    /// long as it was looked at).
    pub asleep_s: f32,
    /// Seconds since it broke off.
    pub age_s: f32,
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
    /// Each thing written, by itself: shared with whoever digs.
    pub settled: Arc<Settled>,
    /// The boxes of things that were written afloat and that liquid
    /// bears no longer: for whoever digs to take, and ask how they lie
    /// (`fracture::cut_loose`).
    pub stranded: Arc<Mutex<Vec<([i64; 3], [i64; 3])>>>,
}

/// A thing of the world's that came down whole, which becomes world
/// again where it comes to rest: which of the source's prefabs it is.
#[derive(Clone, Copy, Debug)]
pub struct Fallen {
    pub prefab: u32,
    /// Seconds it has stayed where `at` has it.
    pub still_s: f32,
    /// Seconds since it came down.
    pub age_s: f32,
    /// 0: coming down, or lying. 1: being worked out. 2: written, and
    /// gone when `still_s` has run out.
    pub stage: u8,
    /// Where it was when it last stirred - or, being worked out, where
    /// it was when that was begun.
    at: Option<Pose>,
    /// Liquid bears it up (as it was found when the working out began).
    afloat: bool,
    /// Which working out of it is awaited: an answer to an earlier one
    /// is for a tree that has stirred since, and is let drop.
    ask: u32,
}

impl Fallen {
    pub fn of(prefab: u32) -> Self {
        Self { prefab, still_s: 0.0, age_s: 0.0, stage: 0, at: None, afloat: false, ask: 0 }
    }

    /// Which working out of it was last begun.
    #[cfg(test)]
    pub(crate) fn asked(&self) -> u32 {
        self.ask
    }
}

/// A thing lies still while its middle is no further than this from
/// where it was (metres: half a voxel), and no point of it further than
/// `LIE_TURN` by its turning - and it goes no faster than `LIE_SPEED`
/// (m/s, at its middle and at its furthest point).
///
/// At rest, not merely slow: a tree going over is slow for its first
/// second or two - under the metre and a half a second and two radians
/// that "calm" came to after five seconds, by which trees were written
/// standing in craters, a quarter of the way down. A thing that stays
/// within half a voxel for a second is not falling (it would be five
/// metres lower), and what rocks a little where it lies - as a tree on a
/// slope does, long enough never to fall asleep - still lies there.
const LIE_SLIP: f32 = 0.5 * VOXEL_M;
const LIE_TURN: f32 = VOXEL_M;
const LIE_SPEED: f32 = 0.1;
/// A thing that has been down this long (seconds) without lying so
/// still is asked less of: four times the slip, the turn and the speed.
/// What is left a body for good has to be stepped and drawn for good -
/// a tree afloat on water that will not be still, one pinched where it
/// trembles, one creeping down a bank - and at the most there may be
/// (`scene_sim`) the next tree felled has no room to come down. It
/// still has to be held up by something to be written.
const LIE_LATE_S: f32 = 20.0;
const LIE_LATE: f32 = 4.0;

/// A thing found afloat - asleep or still, borne by liquid, with nothing
/// of the world under it - is not written into the world where it
/// floats: the liquid may run out, and what was written would hang
/// where the surface was. (It was written: `afloat` stood for "held".
/// On a lake that nothing could lower that was a log frozen into the
/// water; a sheet, or a lake the sheets have taken, falls.) It stays a
/// body, asleep, and is looked at again so many seconds on - when its
/// water has gone it lies on the bed, and is written there.
const AFLOAT_AGAIN_S: f32 = 4.0;

/// How much less is asked of a thing that has been down `age_s`.
fn late(age_s: f32) -> f32 {
    if age_s > LIE_LATE_S { LIE_LATE } else { 1.0 }
}

/// ... and of how slow it is to be: twice as long down, and it has only
/// to stay where it is. (A tree in a run of thirty blasts trembled
/// where it lay for two minutes, never out of its place, its top going
/// at seven tenths of a metre a second.)
fn late_speed(age_s: f32) -> f32 {
    if age_s > 2.0 * LIE_LATE_S { f32::INFINITY } else { late(age_s) }
}

fn stays(at: &Pose, now: &Pose, radius: f32, ease: f32) -> bool {
    (now.pos - at.pos).length() as f32 <= LIE_SLIP * ease && now.rot.angle_between(at.rot) * radius <= LIE_TURN * ease
}

fn slow(vel: Option<&Velocity>, radius: f32, ease: f32) -> bool {
    // (its furthest point: at least a metre out, so that a thing a
    // hand across is not let spin)
    vel.is_none_or(|v| v.lin.length() <= LIE_SPEED * ease && v.ang.length() * radius.max(1.0) <= LIE_SPEED * ease)
}

/// The box of the world's voxels a body is in, all that it can reach.
fn reach_of(pose: &Pose, radius: f32) -> ([i64; 3], [i64; 3]) {
    let (c, r) = (pose.pos / VOXEL_M as f64, radius as f64 / VOXEL_M as f64 + 1.0);
    (
        [(c.x - r).floor() as i64, (c.y - r).floor() as i64, (c.z - r).floor() as i64],
        [(c.x + r).ceil() as i64, (c.y + r).ceil() as i64, (c.z + r).ceil() as i64],
    )
}

/// Wake a body: something is to be asked of it again.
fn wake(world: &World, e: Entity) {
    if let Some(mut s) = world.get_mut::<Sleep>(e) {
        *s = Sleep { wet: s.wet, ..Sleep::default() };
    }
}

/// What has been written into the world, counted - for a test to ask
/// whether any of it was written in the air or on the move. Of each
/// pair, the first is of pieces, the second of things come down whole.
#[derive(Default)]
pub struct Census {
    pub written: [u32; 2],
    /// ... of them, those that were moving when they were written (more
    /// than a tenth of a metre, or of a radian, a second).
    pub moving: [u32; 2],
    /// ... those with nothing solid of the world within two voxels under
    /// any of their undersides (nor liquid bearing them),
    pub unheld: [u32; 2],
    /// ... and, of those, with nothing within half a metre.
    pub adrift: [u32; 2],
    /// Found asleep or still with nothing of the world under them, and
    /// woken instead of being written (as often as it was found of them).
    pub refused: [u32; 2],
    /// Taken out of the simulation unwritten, wherever they were, for
    /// want of room. (None, since 2026-12-10: what there is no room for
    /// is never made a body - `scene_sim`.)
    pub dropped: [u32; 2],
    /// Things that came down whole written though they did not lie as
    /// still as is asked at first (`LIE_LATE_S`).
    pub late: u32,
    /// ... and written where the simulation held them though nothing
    /// bore them under their middle: said to lie on nothing, to be
    /// looked at again and come down in pieces.
    pub broke: u32,
    /// Where each thing that came down whole was written (its middle,
    /// metres), how far its length (its own y) is from level (the y of
    /// that, turned: 0 lying, 1 standing), and how long it had been
    /// down, seconds: for whoever would look at them.
    pub lain: Vec<([f64; 3], f32, f32)>,
}

/// How far under a thing the world is looked into for what holds it,
/// voxels (half a metre).
pub const UNDER_FAR: u32 = 8;

/// A thing that lies with the world so many voxels under it, or fewer,
/// is let down onto it as it is written. What lies on ground too steep
/// for it lies on a plane over that ground's stairs (`physics::steep`),
/// up to a voxel over the treads - and came to rest so, where the plane
/// ends at the foot of a slope: a voxel or two of air under all of it.
/// (Written there, a tree in a run of thirty blasts in two was found to
/// hang at the end of the run; and a lump was refused, woken and found
/// again for as long as it was looked at.)
const SET_DOWN: u32 = 3;

use crate::fracture::{Settled, UNDER};

/// Of a thing's solid voxels as they are written, those with none of its
/// own under them - its undersides; and how many voxels there are
/// between the nearest of them and something of the world under it that
/// bears, straight down or a voxel aside (0: it lies on it; `UNDER_FAR`:
/// nothing that near). `world_bears` is asked about the world as it is
/// without the thing.
pub fn undersides(
    put: &[([i64; 3], u8)],
    phase: &[Phase; 256],
    world_bears: &mut dyn FnMut([i64; 3]) -> bool,
) -> (Vec<[i64; 3]>, u32) {
    let own: HashSet<[i64; 3], Keyed> =
        put.iter().filter(|(_, m)| phase[*m as usize] == Phase::Solid).map(|(p, _)| *p).collect();
    let (mut under, mut gap) = (Vec::new(), UNDER_FAR);
    for (p, m) in put {
        if phase[*m as usize] != Phase::Solid || own.contains(&[p[0], p[1] - 1, p[2]]) {
            continue;
        }
        under.push(*p);
        'down: for k in 0..gap {
            for (dx, dz) in UNDER {
                if world_bears([p[0] + dx, p[1] - 1 - k as i64, p[2] + dz]) {
                    gap = k;
                    break 'down;
                }
            }
        }
    }
    (under, gap)
}

impl Census {
    /// A thing has been written: `under`, its undersides (was there
    /// any?) and how far under them the world was ([`undersides`]).
    fn count(&mut self, whole: bool, moving: bool, under: (bool, u32), afloat: bool) {
        let k = whole as usize;
        self.written[k] += 1;
        self.moving[k] += moving as u32;
        // (a thing all of which went into what was there already has no
        // undersides, and hangs nowhere)
        if under.0 && !afloat {
            self.unheld[k] += (under.1 >= 2) as u32;
            self.adrift[k] += (under.1 >= UNDER_FAR) as u32;
        }
    }
}

/// The slots the models of pieces are in, for whoever draws them (a
/// model a slot; `scene_sim`'s `Breaker` gives them out): which are in
/// use. A piece has its slot from when it breaks off until it is ground
/// again; a blast gets as many pieces as there are slots free, its
/// largest, and the rest of what it broke is the rubble thrown up as
/// particles - at the moment of the blast.
///
/// (The slots were given out in turn, round and round, and a piece
/// still about when its slot came round again - two blasts later, of
/// 512 slots and up to 240 pieces a blast - was taken out of the
/// simulation where it was: in the air, or on the ground a moment
/// before it would have been written. Of the pieces of twelve blasts
/// in a row 1,631 went so and 572 came to rest; of thirty, 4,582 and
/// 736.)
pub struct Slots {
    /// Of each: 0 free; 1 given out, its piece on the way to the
    /// simulation; 2 its piece in the simulation.
    state: Mutex<Vec<u8>>,
    /// The model index of the first of them.
    first: u32,
    /// Things come down whole: how many are bodies, and how many are on
    /// the way to the simulation.
    wholes: std::sync::atomic::AtomicUsize,
    coming: std::sync::atomic::AtomicUsize,
}

impl Slots {
    /// `n` of them, the first for the model `first`.
    pub fn new(first: u32, n: usize) -> Self {
        Self { state: Mutex::new(vec![0; n]), first, wholes: Default::default(), coming: Default::default() }
    }

    /// Up to `most` free slots, given out.
    pub fn take(&self, most: usize) -> Vec<usize> {
        let mut state = self.state.lock().unwrap();
        let mut out = Vec::new();
        for (slot, s) in state.iter_mut().enumerate() {
            if out.len() >= most {
                break;
            }
            if *s == 0 {
                *s = 1;
                out.push(slot);
            }
        }
        out
    }

    /// How many there are, and how many are free.
    pub fn len(&self) -> usize {
        self.state.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn free(&self) -> usize {
        self.state.lock().unwrap().iter().filter(|s| **s == 0).count()
    }

    fn set(&self, model: u32, to: u8) {
        if let Some(s) = self.state.lock().unwrap().get_mut(model.wrapping_sub(self.first) as usize) {
            *s = to;
        }
    }

    /// The piece of the model `model` is in the simulation: its slot is
    /// its own until it is a body no longer ([`sweep_slots`]).
    pub fn live(&self, model: u32) {
        self.set(model, 2);
    }

    /// The piece of the model `model` was not made a body after all.
    pub fn give_back(&self, model: u32) {
        self.set(model, 0);
    }

    /// How many things that came down whole are bodies, or on the way
    /// to the simulation.
    pub fn wholes(&self) -> usize {
        use std::sync::atomic::Ordering::Relaxed;
        self.wholes.load(Relaxed) + self.coming.load(Relaxed)
    }

    /// So many more are on the way to the simulation; and so many have
    /// come to it.
    pub fn coming(&self, n: usize) {
        self.coming.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn came(&self, n: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        // (counted among the bodies from now, not at the next step)
        self.wholes.fetch_add(n, Relaxed);
        let _ = self.coming.fetch_update(Relaxed, Relaxed, |c| Some(c.saturating_sub(n)));
    }
}

/// The slots of pieces that are bodies no longer - ground again, or
/// fallen out of the world - are free again; and how many things that
/// came down whole are bodies is said. (Once a step, of a few hundred
/// bodies. For a simulation that has an `Arc<Slots>` among its
/// resources.)
pub fn sweep_slots(world: &mut World) {
    if !world.has_resource::<Arc<Slots>>() {
        return;
    }
    let slots = world.resource::<Arc<Slots>>().clone();
    let bodies = world.read::<RigidBody>();
    let mut state = slots.state.lock().unwrap();
    let mut live = vec![false; state.len()];
    let mut wholes = 0;
    for (_, b) in bodies.iter() {
        if b.model >= voxel_engine::bodies::PREFAB_BASE {
            wholes += 1;
        } else if let Some(l) = live.get_mut(b.model.wrapping_sub(slots.first) as usize) {
            *l = true;
        }
    }
    for (s, live) in state.iter_mut().zip(live) {
        if *s == 2 && !live {
            *s = 0;
        }
    }
    slots.wholes.store(wholes, std::sync::atomic::Ordering::Relaxed);
}

/// A fallen thing as it lay when it was looked at, worked out: where
/// that was, its voxels, its undersides, and how far under them the
/// world is solid ([`undersides`]).
struct Lain {
    e: Entity,
    /// (which asking of it this answers: `Fallen::ask`)
    ask: u32,
    pose: Pose,
    put: Vec<([i64; 3], u8)>,
    under: Vec<[i64; 3]>,
    gap: u32,
    /// (how far under `pose` it was let down onto the world, to be
    /// written: see [`SET_DOWN`])
    down: f64,
}

/// The voxels of a fallen thing as it lies, worked out on other threads.
pub struct Writing {
    tx: std::sync::mpsc::Sender<Lain>,
    rx: Mutex<std::sync::mpsc::Receiver<Lain>>,
    going: usize,
}

impl Default for Writing {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { tx, rx: Mutex::new(rx), going: 0 }
    }
}

#[cfg(test)]
impl Writing {
    /// An answer comes in to the asking `ask` of `e`, as it lay at
    /// `pose`: one that has nothing to write, with the world right
    /// under it.
    pub(crate) fn answer(&mut self, e: Entity, ask: u32, pose: Pose) {
        self.going += 1;
        let _ = self.tx.send(Lain { e, ask, pose, put: Vec::new(), under: Vec::new(), gap: 0, down: 0.0 });
    }
}

/// The world's voxels a thing of prefab `model` covers as it lies at
/// `pose` (`com`: its centre of mass from the model's corner, metres;
/// `cut`: what of the model is not of it), but for those the world fills
/// already. Each voxel of the world in the box it lies in is asked which
/// voxel of the model its middle is in. With them, what [`undersides`]
/// says of them.
fn lying(
    model: &dyn voxel_engine::source::Prefab,
    block: i64,
    pose: Pose,
    com: glam::Vec3,
    cut: crate::physics::Cut,
    world: &Edited,
    phase: &[Phase; 256],
) -> (Vec<([i64; 3], u8)>, Vec<[i64; 3]>, u32) {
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
    // (blocks of four voxels each way, of the model and of the world -
    // of the world, what is anything and what is solid - as they are
    // asked for)
    let mut of_model: HashMap<[i64; 3], (u64, [u8; 64]), Keyed> = HashMap::default();
    let mut of_world: HashMap<[i64; 3], (u64, u64), Keyed> = HashMap::default();
    let there = |of_world: &mut HashMap<[i64; 3], (u64, u64), Keyed>, p: [i64; 3]| -> (bool, bool) {
        let wkey = p.map(|c| c >> 2);
        let (any, solid) = *of_world.entry(wkey).or_insert_with(|| {
            let (mut mats, mut under, mut normal) = ([0u8; 64], [0u8; 64], [0f32; 3]);
            let shown = world.sample_block(wkey.map(|c| c * 4), 1, &mut mats, &mut normal);
            let buried = world.buried(wkey.map(|c| c * 4), 1, &mut under);
            let mut solid = 0u64;
            for bit in 0..64 {
                let m = if (shown >> bit) & 1 != 0 { mats[bit] } else { under[bit] };
                if ((shown | buried) >> bit) & 1 != 0 && phase[m as usize] == Phase::Solid {
                    solid |= 1 << bit;
                }
            }
            (shown | buried, solid)
        });
        let bit = (p[0] & 3) + 4 * (p[1] & 3) + 16 * (p[2] & 3);
        ((any >> bit) & 1 != 0, (solid >> bit) & 1 != 0)
    };
    let ball = glam::Vec3::new(cut.ball[0], cut.ball[1], cut.ball[2]);
    let mut put = Vec::new();
    let mut normal = [0f32; 3];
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
                // (where the world is something already, it stays so -
                // but what is solid of the thing, its trunk, goes into
                // whatever is not: a blade of grass, another's needles.
                // A trunk written round the grass it lay in had its
                // underside two or three voxels off the ground, and was
                // taken to hang there.)
                let (any, solid) = there(&mut of_world, [x, y, z]);
                if if phase[m as usize] == Phase::Solid { !solid } else { !any } {
                    put.push(([x, y, z], m));
                }
            }
        }
    }
    // (what bears: solid, with something solid at three or more of its
    // six faces - `Window::bears`)
    let (under, gap) = undersides(&put, phase, &mut |p| {
        there(&mut of_world, p).1
            && [(0, 1), (0, -1), (1, 1), (1, -1), (2, 1), (2, -1)]
                .iter()
                .filter(|&&(a, d)| {
                    let mut q = p;
                    q[a] += d;
                    there(&mut of_world, q).1
                })
                .count()
                >= 3
    });
    (put, under, gap)
}

pub struct RubblePlugin(pub Settling);

impl Plugin for RubblePlugin {
    fn build(self, sim: &mut Sim) {
        sim.world.insert_resource(self.0);
        sim.world.register::<Rubble>();
        sim.world.register::<Fallen>();
        sim.world.insert_resource(Census::default());
        sim.on_step(StepSet::After, settle);
    }
}

/// Things come down whole: those that have lain still long enough, on
/// the world, are worked out (a thread each, a few at a time); what has
/// been worked out is written into the world, if the thing lies as it
/// did; and what was written a moment ago is gone from among the bodies.
fn settle_fallen(world: &mut World) {
    let dt = world.resource::<Time>().dt;
    let (after, edits, settled) = {
        let s = world.resource::<Settling>();
        (s.after_s, s.edits.clone(), s.settled.clone())
    };
    let phase = *world.resource::<WorldVoxels>().phases();
    // what has been worked out since the last step
    let done: Vec<Lain> = {
        let s = world.resource::<Settling>();
        let rx = s.writing.rx.lock().unwrap();
        rx.try_iter().take(3).collect()
    };
    for lain in done {
        world.resource_mut::<Settling>().writing.going -= 1;
        let e = lain.e;
        if !world.is_alive(e) {
            continue;
        }
        // An answer to a question no longer asked - the tree has stirred
        // since this was begun, and may have been asked again since, or
        // been written by an answer that came before this one: nothing
        // is done with it, and nothing is asked of the tree for it.
        // (Taken for the answer awaited, the answer to an older asking
        // wrote the tree where it had lain then; and the next, finding
        // it written, set it back to a tree coming down - a body again,
        // with its voxels in the world - to be asked and written a
        // second time, or thrown by the next blast and written whole
        // somewhere else: one tree, twice in the world. The working out
        // is a thread's, and the steps do not wait for it.)
        let Some((afloat, age)) =
            world.get::<Fallen>(e).filter(|f| f.stage == 1 && f.ask == lain.ask).map(|f| (f.afloat, f.age_s))
        else {
            continue;
        };
        // Does it lie as it did when this was begun, and as still? (One
        // stirred since is begun again when it lies.) And are its
        // voxels, as they would be written, on anything?
        let ease = late(age);
        let radius = world.get::<RigidBody>(e).map_or(0.0, |b| b.shape.radius);
        let (lies, moving) = {
            let vels = world.read::<Velocity>();
            match world.get::<Pose>(e) {
                Some(p) => (
                    stays(&lain.pose, &p, radius, ease) && slow(vels.get(e), radius, late_speed(age)),
                    vels.get(e).is_some_and(|v| v.lin.length() > 0.1 * late_speed(age) || v.ang.length() > 0.1 * late_speed(age)),
                ),
                None => (false, false),
            }
        };
        let held = lain.under.is_empty() || lain.gap < 2 || afloat;
        // (afloat, with nothing of the world under it as it would be
        // written: not written - `AFLOAT_AGAIN_S`)
        let floats = afloat && !(lain.under.is_empty() || lain.gap < 2);
        // (a dig begun about it since: worked out again when the
        // simulation has been told what the dig took)
        let (lo, hi) = reach_of(&lain.pose, radius);
        let afoot = edits.afoot(lo, hi);
        if lies && floats && !afoot {
            // (it lies still where it floats: left a body, asleep or
            // not as it was, and worked out again in a while)
            if let Some(mut f) = world.get_mut::<Fallen>(e) {
                (f.stage, f.still_s) = (0, -AFLOAT_AGAIN_S);
            }
            continue;
        }
        if !(lies && held) || afoot {
            if let Some(mut f) = world.get_mut::<Fallen>(e) {
                (f.stage, f.still_s, f.at) = (0, 0.0, None);
            }
            if lies && !held {
                // (still, with nothing of the world's under it: woken,
                // to fall or to lie on what is there)
                wake(world, e);
                world.resource_mut::<Census>().refused[1] += 1;
            }
            continue;
        }
        {
            let mut census = world.resource_mut::<Census>();
            census.count(true, moving, (!lain.under.is_empty(), lain.gap), afloat);
            census.late += (ease > 1.0) as u32;
            let up = (lain.pose.rot * glam::Vec3::Y).y.abs();
            census.lain.push((lain.pose.pos.to_array(), up, age));
        }
        // (it is where it was worked out: it moves no more)
        // (... let down onto the world, if it lay a voxel or two over it)
        let written = Pose { pos: lain.pose.pos - DVec3::Y * lain.down, rot: lain.pose.rot };
        if let Some(mut f) = world.get_mut::<Fallen>(e) {
            (f.stage, f.still_s, f.at) = (2, 0.0, Some(written));
        }
        if let Some(mut p) = world.get_mut::<Pose>(e) {
            *p = written;
        }
        if let Some(mut s) = world.get_mut::<Sleep>(e) {
            s.asleep = true;
        }
        if let Some(mut v) = world.get_mut::<Velocity>(e) {
            *v = Velocity::default();
        }
        if lain.put.is_empty() {
            continue;
        }
        let (mut blo, mut bhi) = ([i64::MAX; 3], [i64::MIN; 3]);
        edits.edit(|layer| {
            for &(p, m) in &lain.put {
                layer.set(p, m);
                blo = [0, 1, 2].map(|a| blo[a].min(p[a]));
                bhi = [0, 1, 2].map(|a| bhi[a].max(p[a]));
            }
        });
        let solid: Vec<[i64; 3]> = lain.put.iter().filter(|(_, m)| phase[*m as usize] == Phase::Solid).map(|(p, _)| *p).collect();
        // Does it lie, as whoever digs near it will ask of it - what
        // bears it under its middle (`fracture::rests`)? The simulation
        // may hold a tree where that does not: hung by its top over
        // the lip of a crater, propped on one end. Written so, it is
        // said at once to lie on nothing (as what was written afloat
        // is, when the water has gone): it is looked at again, and
        // comes down in pieces. (Three such in a run of thirty blasts
        // hung there at its end; left bodies until they lay better,
        // they were bodies for good.)
        if !afloat && !crate::fracture::rests(&mut crate::fracture::Reader::over(&edits, &phase), &solid, true).held {
            world.resource::<Settling>().stranded.lock().unwrap().push((blo, bhi));
            world.resource_mut::<Census>().broke += 1;
        }
        settled.add(solid, true, afloat);
        world.resource_mut::<WorldVoxels>().forget(blo, bhi);
        // (it is ground now to liquid lying in sheets: a trunk across a
        // stream turns it)
        crate::sheet::disturbed(world, blo, bhi);
        world.resource::<Settling>().changed.lock().unwrap().push(Edited::reach(blo, bhi));
    }
    // those that lie, and those written a moment ago
    let mut ask: Vec<Entity> = Vec::new();
    let mut gone: Vec<Entity> = Vec::new();
    {
        let bodies = world.read::<RigidBody>();
        let (mut poses, mut vels) = (world.write::<Pose>(), world.write::<Velocity>());
        let mut sleeps = world.write::<Sleep>();
        let mut fallen = world.write::<Fallen>();
        for (e, f) in fallen.iter_mut() {
            let (Some(sleep), Some(pose), Some(body)) = (sleeps.get_mut(e), poses.get_mut(e), bodies.get(e)) else { continue };
            let radius = body.shape.radius;
            match f.stage {
                0 | 1 => {
                    f.age_s += dt;
                    let ease = late(f.age_s);
                    match f.at {
                        Some(at) if stays(&at, pose, radius, ease) => f.still_s += dt,
                        // (it has stirred: counted again from where it
                        // is now, and what was being worked out of it is
                        // of no use)
                        _ => (f.at, f.still_s, f.stage) = (Some(*pose), 0.0, 0),
                    }
                    // (a dig afoot about it: not asked - nor let stand
                    // in the way of those that can be)
                    if f.stage == 0 && f.still_s >= after && slow(vels.get(e), radius, late_speed(f.age_s)) && ask.len() < 4 {
                        let (lo, hi) = reach_of(pose, radius);
                        if !edits.afoot(lo, hi) {
                            ask.push(e);
                        }
                    }
                }
                2 => {
                    // Drawn a little longer: whoever draws the world has
                    // first to build the tree into it. It is the world's
                    // now, whatever is thrown at it: where a blast in
                    // that time has put it (it is woken and thrown
                    // before this is come to, and stepped once) it is
                    // put back from. (It was only put to sleep again:
                    // a step's flight from its voxels - up to a third
                    // of a metre - and drawn there beside them.)
                    sleep.asleep = true;
                    if let Some(at) = f.at {
                        *pose = at;
                    }
                    if let Some(v) = vels.get_mut(e) {
                        *v = Velocity::default();
                    }
                    f.still_s += dt;
                    if f.still_s >= 0.6 {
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
    // Of those: is the world under them? One that lies on another body,
    // or asleep where what it lay on has gone, is not written - it is
    // woken, and asked again when it has lain a while longer.
    let mut begin: Vec<(Entity, u32, Pose, glam::Vec3, crate::physics::Cut, u32)> = Vec::new();
    for e in ask {
        if world.resource::<Settling>().writing.going + begin.len() >= 6 {
            break;
        }
        let (Some(pose), Some((shape, cut))) =
            (world.get::<Pose>(e).map(|p| *p), world.get::<RigidBody>(e).map(|b| (b.shape.clone(), b.cut)))
        else {
            continue;
        };
        // On end - its length nearer upright than 64 degrees from level:
        // it is not written so, whatever holds it there. It is pushed,
        // to go over. (A long while down and still on end, it is
        // wedged upright where it cannot fall: then it is.)
        let on_end = shape.long && (pose.rot * glam::Vec3::Y).y.abs() > 0.9;
        if on_end && world.get::<Fallen>(e).is_some_and(|f| f.age_s <= 2.0 * LIE_LATE_S) {
            if let Some(mut f) = world.get_mut::<Fallen>(e) {
                f.still_s = 0.0;
            }
            wake(world, e);
            if let Some(mut v) = world.get_mut::<Velocity>(e) {
                v.ang += pose.rot * glam::Vec3::X * 0.5;
            }
            world.resource_mut::<Census>().refused[1] += 1;
            continue;
        }
        // (as the simulation's world has it, liquid lying in sheets and
        // all: `physics::lies_in`)
        let lies = crate::physics::lies_in(world, &pose, &shape);
        let Some(mut f) = world.get_mut::<Fallen>(e) else { continue };
        if lies.wet > 0.25 && !(lies.points > 0 && lies.over) {
            // (afloat, and touching nothing that could hold it: not
            // worked out at all - `AFLOAT_AGAIN_S`)
            f.still_s = -AFLOAT_AGAIN_S;
            continue;
        }
        // (one that has been down a long while and is at rest where the
        // world touches it is taken at the simulation's word that it is
        // held there, whether or not its middle is over what holds it)
        if lies.held() || (f.age_s > 2.0 * LIE_LATE_S && lies.points > 0) {
            f.ask = f.ask.wrapping_add(1);
            (f.stage, f.at, f.afloat) = (1, Some(pose), lies.wet > 0.25);
            begin.push((e, f.prefab, pose, shape.com, cut, f.ask));
        } else {
            f.still_s = 0.0;
            drop(f);
            wake(world, e);
            world.resource_mut::<Census>().refused[1] += 1;
            // Still, touching the world, and not over what it touches:
            // it is caught - an end of it jammed in a notch of the
            // ground or between two trunks, held there by how hard a
            // felled tree rubs. It is not written so (a tree standing
            // out of a crater's wall into the air); it loses its hold,
            // and slips to where it can lie.
            if lies.points > 0 && shape.grip > 1.0 {
                if let Some(mut b) = world.get_mut::<RigidBody>(e) {
                    b.shape = Arc::new(shape.let_go());
                }
            }
        }
    }
    if begin.is_empty() {
        return;
    }
    let prefabs = edits.inner().prefabs();
    let block = edits.inner().instance_block();
    for (e, prefab, pose, com, cut, ask) in begin {
        let Some(model) = prefabs.get(prefab as usize).cloned() else { continue };
        let (edits, tx) = (edits.clone(), world.resource::<Settling>().writing.tx.clone());
        world.resource_mut::<Settling>().writing.going += 1;
        std::thread::spawn(move || {
            let (mut put, mut under, mut gap) = lying(model.as_ref(), block, pose, com, cut, &edits, &phase);
            let mut down = 0.0;
            if !under.is_empty() && (1..=SET_DOWN).contains(&gap) {
                down = gap as f64 * VOXEL_M as f64;
                let lower = Pose { pos: pose.pos - DVec3::Y * down, rot: pose.rot };
                (put, under, gap) = lying(model.as_ref(), block, lower, com, cut, &edits, &phase);
            }
            let _ = tx.send(Lain { e, ask, pose, put, under, gap, down });
        });
    }
}

/// Of things written afloat: is liquid still at or under any of the
/// voxels `some` of one?
fn still_afloat(voxels: &mut WorldVoxels, some: &[[i64; 3]]) -> bool {
    some.iter().any(|p| (0..=2).any(|k| voxels.at([p[0], p[1] - k, p[2]]).0 == Phase::Liquid))
}

fn settle(world: &mut World) {
    settle_fallen(world);
    let dt = world.resource::<Time>().dt;
    let (after, most, edits, settled) = {
        let s = world.resource::<Settling>();
        (s.after_s, s.most, s.edits.clone(), s.settled.clone())
    };
    // (twice a second: what was written afloat, and floats no longer)
    if world.resource::<Time>().step % 32 == 0 {
        let stranded = settled.stranded(|some| still_afloat(&mut world.resource_mut::<WorldVoxels>(), some));
        if !stranded.is_empty() {
            world.resource::<Settling>().stranded.lock().unwrap().extend(stranded);
        }
    }
    // those that have slept long enough
    // (and whether each is asleep, or only all but still by liquid)
    let mut due: Vec<(Entity, Pose, Arc<crate::shape::VoxelShape>, bool)> = Vec::new();
    {
        let (bodies, poses, sleeps) = (world.read::<RigidBody>(), world.read::<Pose>(), world.read::<Sleep>());
        let vels = world.read::<Velocity>();
        let mut rubble = world.write::<Rubble>();
        for (e, r) in rubble.iter_mut() {
            let (Some(sleep), Some(pose), Some(body)) = (sleeps.get(e), poses.get(e), bodies.get(e)) else { continue };
            // (a block of wood on a lake was a body for good: it rocks
            // there at a tenth of a radian a second, and what the
            // simulation calls asleep is stiller than that)
            r.age_s += dt;
            let rocks = (sleep.wet || r.age_s > LIE_LATE_S) && slow(vels.get(e), body.shape.radius, LIE_LATE);
            r.asleep_s = if sleep.asleep || rocks { r.asleep_s + dt } else { 0.0 };
            if r.asleep_s >= after && due.len() < most {
                // (a dig is afoot about it that the simulation has not
                // been told of: it waits - and is not counted among the
                // few a step takes, which it would keep others out of
                // for as long as the dig is afoot)
                let (lo, hi) = reach_of(pose, body.shape.radius);
                if !edits.afoot(lo, hi) {
                    due.push((e, *pose, body.shape.clone(), sleep.asleep || r.age_s > LIE_LATE_S));
                }
            }
        }
    }
    let phase = *world.resource::<WorldVoxels>().phases();
    for (e, pose, shape, asleep) in due {
        // Asleep is not yet at rest on the world: a body is put to sleep
        // for being slow, and what it slept on - another body - may have
        // gone since without a word to it.
        // (as the simulation's world has it, liquid lying in sheets and
        // all: `physics::lies_in`)
        let lies = crate::physics::lies_in(world, &pose, &shape);
        let afloat = lies.wet > 0.25;
        if !asleep && !afloat {
            // (all but still with liquid by it, and not in it: on the
            // shore, and to come to rest there as anything does)
            if let Some(mut r) = world.get_mut::<Rubble>(e) {
                r.asleep_s = 0.0;
            }
            continue;
        }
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
        // (... and as far under it as it is looked for what it lies on)
        let far = (UNDER_FAR + SET_DOWN) as i64;
        let win = world.resource_mut::<WorldVoxels>().window([lo.x - 2, lo.y - far - 1, lo.z - 2], [hi.x + 2, hi.y, hi.z + 2]);
        let at = |p: [i64; 3]| IVec3::new((p[0] - win.base[0]) as i32, (p[1] - win.base[1]) as i32, (p[2] - win.base[2]) as i32);
        // (as it lies, or let down so many voxels)
        let laid = |down: i64| {
            let mut put: Vec<([i64; 3], u8)> = Vec::new();
            let pos = pose.pos - DVec3::Y * (down as f64 * v);
            for z in lo.z..=hi.z {
                for y in lo.y - down..=hi.y {
                    for x in lo.x..=hi.x {
                        let middle = (DVec3::new(x as f64, y as f64, z as f64) + 0.5) * v;
                        let local = back * (middle - pos).as_vec3() + shape.com;
                        let cell = (local / VOXEL_M).floor().as_ivec3();
                        let m = shape.material(cell);
                        if m == 0 {
                            continue;
                        }
                        // (where the world is solid already, it stays as it is)
                        if !win.solid(at([x, y, z])) {
                            put.push(([x, y, z], m));
                        }
                    }
                }
            }
            let (under, gap) = undersides(&put, &phase, &mut |p| win.bears(at(p)));
            (put, under, gap)
        };
        let (mut put, mut under, mut gap) = laid(0);
        if !under.is_empty() && (1..=SET_DOWN).contains(&gap) && !afloat {
            (put, under, gap) = laid(gap as i64);
        }
        drop(win);
        if afloat && !(under.is_empty() || gap < 2) {
            // (afloat, with nothing of the world under it: it is not
            // written, nor woken - `AFLOAT_AGAIN_S`)
            if let Some(mut r) = world.get_mut::<Rubble>(e) {
                r.asleep_s = after - AFLOAT_AGAIN_S;
            }
            continue;
        }
        if !lies.held() || !(under.is_empty() || gap < 2 || afloat) {
            // (nothing of the world's under it: it is woken, to fall or
            // to lie on what is there, and looked at again when it has
            // slept as long again)
            wake(world, e);
            if let Some(mut r) = world.get_mut::<Rubble>(e) {
                r.asleep_s = 0.0;
            }
            world.resource_mut::<Census>().refused[0] += 1;
            continue;
        }
        // (what floats rocks where it floats: that is not on the move;
        // nor is what was taken, late, for lying though it trembles)
        let ease = if asleep && world.get::<Sleep>(e).is_some_and(|s| !s.asleep) { LIE_LATE } else { 1.0 };
        let moving =
            !afloat && world.get::<Velocity>(e).is_some_and(|v| v.lin.length() > 0.1 * ease || v.ang.length() > 0.1 * ease);
        world.resource_mut::<Census>().count(false, moving, (!under.is_empty(), gap), afloat);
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
        settled.add(put.iter().filter(|(_, m)| phase[*m as usize] == Phase::Solid).map(|(p, _)| *p).collect(), false, afloat);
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
