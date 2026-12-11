//! Soft things: a cloth, a lump of jelly - points held to their
//! neighbours by links that give a little, falling under their own
//! weight and lying on or draping over the world's voxels.
//!
//! A soft thing is drawn in voxels like everything else: it is made of
//! small rigid pieces - a tile of a cloth, a block of a jelly, each one
//! of the library's models - and every piece rides on the points at its
//! corners, placed and turned as they are. What bends is the thing, not
//! its voxels.
//!
//! Solved by position (XPBD in small steps): each sub-step the points
//! move as they were moving, links pull or push their two ends back
//! toward their length by as much as their give allows, a point inside
//! the world's voxels is put back outside, and what a point then turns
//! out to have moved is its speed.
//!
//! Not yet: soft things and bodies do not meet each other, nor does a
//! soft thing meet itself; a cloth does not tear.

use crate::app::{Plugin, Sim, StepSet, Time};
use crate::ecs::World;
use crate::physics::{nearest, Cut, PhysicsConfig, Pose};
use crate::runner::{BodyPose, SnapshotOut};
use crate::shape::VoxelShape;
use crate::voxels::WorldVoxels;
use crate::VOXEL_M;
use glam::{DVec3, IVec3, Mat3, Quat, Vec3};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub pos: DVec3,
    prev: DVec3,
    pub vel: Vec3,
    /// 1 / kilograms; 0: held where it is.
    pub inv_mass: f32,
}

/// Two points kept `rest` metres apart, giving `give` metres to a newton.
#[derive(Clone, Copy, Debug)]
struct Link {
    a: u32,
    b: u32,
    rest: f32,
    give: f32,
}

/// What is drawn of it: a model riding on points - placed at their
/// middle, its x along `x.1 - x.0` (and the pair beside it), its z along
/// `z.1 - z.0` likewise.
#[derive(Clone, Debug)]
struct Piece {
    points: Vec<u32>,
    x: [(u32, u32); 2],
    z: [(u32, u32); 2],
    prev: Pose,
    cur: Pose,
}

/// How a kind of soft thing is made (see `data`: the scene's file names
/// them).
#[derive(Clone, Copy, Debug)]
pub struct SoftKind {
    /// Its points are this far apart, voxels (a piece's width).
    pub spacing: u32,
    /// Kilograms a point.
    pub mass: f32,
    /// How much its links give, metres to a newton: along the grid,
    /// across its squares, and (a cloth's) against folding.
    pub stretch: f32,
    pub shear: f32,
    pub bend: f32,
    /// The share of its speed a point loses a second.
    pub damping: f32,
    /// How much of its sliding a point on the ground loses (0..1).
    pub friction: f32,
}

impl Default for SoftKind {
    fn default() -> Self {
        Self { spacing: 4, mass: 0.5, stretch: 1e-6, shear: 2e-5, bend: 2e-3, damping: 0.4, friction: 0.6 }
    }
}

pub struct SoftBody {
    pub points: Vec<Point>,
    links: Vec<Link>,
    pieces: Vec<Piece>,
    /// The model each piece is drawn as, and that model's shape.
    pub model: u32,
    shape: Arc<VoxelShape>,
    /// A point meets the world as a ball this wide (metres).
    radius: f32,
    kind: SoftKind,
    still_s: f32,
    pub asleep: bool,
}

impl SoftBody {
    fn new(points: Vec<DVec3>, kind: SoftKind, model: u32, shape: Arc<VoxelShape>) -> Self {
        Self {
            points: points
                .into_iter()
                .map(|p| Point { pos: p, prev: p, vel: Vec3::ZERO, inv_mass: 1.0 / kind.mass.max(1e-3) })
                .collect(),
            links: Vec::new(),
            pieces: Vec::new(),
            model,
            shape,
            // (half a voxel: its points are its pieces' corners, and a
            // tile a voxel thick lies on the ground it lies on)
            radius: 0.5 * VOXEL_M,
            kind,
            still_s: 0.0,
            asleep: false,
        }
    }

    fn link(&mut self, a: usize, b: usize, give: f32) {
        let rest = (self.points[a].pos - self.points[b].pos).length() as f32;
        self.links.push(Link { a: a as u32, b: b as u32, rest, give });
    }

    fn piece(&mut self, points: Vec<u32>, x: [(u32, u32); 2], z: [(u32, u32); 2]) {
        let pose = Pose { pos: DVec3::ZERO, rot: Quat::IDENTITY };
        self.pieces.push(Piece { points, x, z, prev: pose, cur: pose });
        let k = self.pieces.len() - 1;
        let p = self.pose_of(k);
        self.pieces[k].prev = p;
        self.pieces[k].cur = p;
    }

    /// A cloth of `nx` by `nz` tiles: from `corner`, `across` (a unit
    /// way) and `along` (another, square to it), each tile one of
    /// `model`. `held(i, j)`: whether the point at tile corner (i, j) is
    /// held where it is - a flag's hoist, a curtain's rail.
    #[allow(clippy::too_many_arguments)]
    pub fn cloth(
        kind: SoftKind,
        model: u32,
        shape: Arc<VoxelShape>,
        corner: DVec3,
        across: Vec3,
        along: Vec3,
        (nx, nz): (usize, usize),
        held: impl Fn(usize, usize) -> bool,
    ) -> Self {
        let s = kind.spacing as f32 * VOXEL_M;
        let at = |i: usize, j: usize| i + (nx + 1) * j;
        let mut points = Vec::new();
        for j in 0..=nz {
            for i in 0..=nx {
                points.push(corner + (across * (i as f32 * s) + along * (j as f32 * s)).as_dvec3());
            }
        }
        let mut b = Self::new(points, kind, model, shape);
        for j in 0..=nz {
            for i in 0..=nx {
                if held(i, j) {
                    b.points[at(i, j)].inv_mass = 0.0;
                }
                if i < nx {
                    b.link(at(i, j), at(i + 1, j), kind.stretch);
                }
                if j < nz {
                    b.link(at(i, j), at(i, j + 1), kind.stretch);
                }
                if i < nx && j < nz {
                    b.link(at(i, j), at(i + 1, j + 1), kind.shear);
                    b.link(at(i + 1, j), at(i, j + 1), kind.shear);
                }
                if i + 2 <= nx {
                    b.link(at(i, j), at(i + 2, j), kind.bend);
                }
                if j + 2 <= nz {
                    b.link(at(i, j), at(i, j + 2), kind.bend);
                }
            }
        }
        for j in 0..nz {
            for i in 0..nx {
                let c = [at(i, j) as u32, at(i + 1, j) as u32, at(i, j + 1) as u32, at(i + 1, j + 1) as u32];
                b.piece(c.to_vec(), [(c[0], c[1]), (c[2], c[3])], [(c[0], c[2]), (c[1], c[3])]);
            }
        }
        b
    }

    /// A lump of `n` blocks each way, its lowest corner at `corner`,
    /// each block one of `model`.
    pub fn lump(kind: SoftKind, model: u32, shape: Arc<VoxelShape>, corner: DVec3, n: [usize; 3]) -> Self {
        let s = kind.spacing as f32 * VOXEL_M;
        let at = |i: usize, j: usize, k: usize| i + (n[0] + 1) * (j + (n[1] + 1) * k);
        let mut points = Vec::new();
        for k in 0..=n[2] {
            for j in 0..=n[1] {
                for i in 0..=n[0] {
                    points.push(corner + DVec3::new(i as f64, j as f64, k as f64) * s as f64);
                }
            }
        }
        let mut b = Self::new(points, kind, model, shape);
        for k in 0..=n[2] {
            for j in 0..=n[1] {
                for i in 0..=n[0] {
                    let here = at(i, j, k);
                    // along the grid, across its squares, and corner to
                    // corner through its cubes: what keeps a cube a cube
                    for (d, give) in [
                        ([1, 0, 0], kind.stretch),
                        ([0, 1, 0], kind.stretch),
                        ([0, 0, 1], kind.stretch),
                        ([1, 1, 0], kind.shear),
                        ([1, -1, 0], kind.shear),
                        ([1, 0, 1], kind.shear),
                        ([1, 0, -1], kind.shear),
                        ([0, 1, 1], kind.shear),
                        ([0, 1, -1], kind.shear),
                        ([1, 1, 1], kind.shear),
                        ([1, 1, -1], kind.shear),
                        ([1, -1, 1], kind.shear),
                        ([1, -1, -1], kind.shear),
                    ] {
                        let (x, y, z) = (i as i64 + d[0], j as i64 + d[1], k as i64 + d[2]);
                        if x < 0 || y < 0 || z < 0 || x > n[0] as i64 || y > n[1] as i64 || z > n[2] as i64 {
                            continue;
                        }
                        b.link(here, at(x as usize, y as usize, z as usize), give);
                    }
                }
            }
        }
        for k in 0..n[2] {
            for j in 0..n[1] {
                for i in 0..n[0] {
                    let c: Vec<u32> = (0..8usize).map(|q| at(i + (q & 1), j + ((q >> 1) & 1), k + (q >> 2)) as u32).collect();
                    b.piece(c.clone(), [(c[0], c[1]), (c[6], c[7])], [(c[0], c[4]), (c[3], c[7])]);
                }
            }
        }
        b
    }

    /// Place or restore a soft body without stepping time. Both render poses
    /// start at the new points, including when the editor is paused.
    pub fn place_points(&mut self, mut place: impl FnMut(usize, DVec3) -> DVec3) {
        for (i, point) in self.points.iter_mut().enumerate() {
            point.pos = place(i, point.pos);
            point.prev = point.pos;
        }
        for k in 0..self.pieces.len() {
            let pose = self.pose_of(k);
            self.pieces[k].prev = pose;
            self.pieces[k].cur = pose;
        }
    }

    /// Where a piece is and how it is turned, as its points now are.
    fn pose_of(&self, k: usize) -> Pose {
        let p = &self.pieces[k];
        let mid = p.points.iter().fold(DVec3::ZERO, |s, &i| s + self.points[i as usize].pos) / p.points.len() as f64;
        let way = |pairs: &[(u32, u32); 2]| {
            pairs.iter().fold(Vec3::ZERO, |s, &(a, b)| s + (self.points[b as usize].pos - self.points[a as usize].pos).as_vec3())
        };
        let x = way(&p.x).normalize_or(Vec3::X);
        let z = way(&p.z);
        let z = (z - x * z.dot(x)).normalize_or(x.any_orthonormal_vector());
        let y = z.cross(x);
        Pose { pos: mid, rot: Quat::from_mat3(&Mat3::from_cols(x, y, z)).normalize() }
    }

    /// The box its points are in, voxels (both corners included).
    fn reach(&self, grow: f64) -> ([i64; 3], [i64; 3]) {
        let (mut lo, mut hi) = (DVec3::MAX, DVec3::MIN);
        for p in &self.points {
            lo = lo.min(p.pos);
            hi = hi.max(p.pos);
        }
        let v = VOXEL_M as f64;
        (((lo - grow) / v).floor().as_i64vec3().to_array(), ((hi + grow) / v).ceil().as_i64vec3().to_array())
    }

    /// One step of `dt` seconds in `subs` sub-steps, under `gravity`,
    /// among the world's voxels.
    pub fn step(&mut self, voxels: &mut WorldVoxels, gravity: Vec3, dt: f32, subs: u32) {
        if self.asleep {
            return;
        }
        let h = dt / subs.max(1) as f32;
        let fastest = self.points.iter().map(|p| p.vel.length()).fold(0.0f32, f32::max);
        let (lo, hi) = self.reach((self.radius + fastest * dt) as f64 + 2.0 * VOXEL_M as f64);
        let win = voxels.window(lo, hi);
        let base = DVec3::new(win.base[0] as f64, win.base[1] as f64, win.base[2] as f64);
        let solid = |c: IVec3| win.solid(c);
        let ball = self.radius / VOXEL_M;
        let keep = (1.0 - self.kind.damping * h).max(0.0);
        for _ in 0..subs.max(1) {
            for p in self.points.iter_mut().filter(|p| p.inv_mass > 0.0) {
                p.vel = (p.vel + gravity * h) * keep;
                p.prev = p.pos;
                p.pos += (p.vel * h).as_dvec3();
            }
            for l in &self.links {
                let (a, b) = (self.points[l.a as usize], self.points[l.b as usize]);
                let w = a.inv_mass + b.inv_mass;
                if w <= 0.0 {
                    continue;
                }
                let d = (a.pos - b.pos).as_vec3();
                let len = d.length();
                if len < 1e-6 {
                    continue;
                }
                let push = -(len - l.rest) / (w + l.give / (h * h));
                let n = d / len;
                self.points[l.a as usize].pos += (n * (push * a.inv_mass)).as_dvec3();
                self.points[l.b as usize].pos -= (n * (push * b.inv_mass)).as_dvec3();
            }
            if win.any_solid {
                let friction = self.kind.friction;
                for p in self.points.iter_mut().filter(|p| p.inv_mass > 0.0) {
                    let pv = (p.pos / VOXEL_M as f64 - base).as_vec3();
                    let (mut out, mut hit) = (Vec3::ZERO, None);
                    nearest(pv, ball, &solid, |n, gap, _| {
                        if gap < 0.0 {
                            out -= n * gap;
                            hit = Some(n);
                        }
                    });
                    if let Some(n) = hit {
                        p.pos += (out * VOXEL_M).as_dvec3();
                        // what it slid along the ground this sub-step,
                        // it slides less of
                        let moved = (p.pos - p.prev).as_vec3();
                        let along = moved - n * moved.dot(n);
                        p.pos -= (along * friction).as_dvec3();
                    }
                }
            }
            for p in self.points.iter_mut().filter(|p| p.inv_mass > 0.0) {
                p.vel = ((p.pos - p.prev) / h as f64).as_vec3();
            }
        }
        for k in 0..self.pieces.len() {
            let now = self.pose_of(k);
            self.pieces[k].prev = self.pieces[k].cur;
            self.pieces[k].cur = now;
        }
        // (asleep once nothing of it has moved to speak of for a second)
        let fastest = self.points.iter().map(|p| p.vel.length()).fold(0.0f32, f32::max);
        self.still_s = if fastest < 0.03 { self.still_s + dt } else { 0.0 };
        if self.still_s > 1.0 {
            self.asleep = true;
            for p in &mut self.points {
                p.vel = Vec3::ZERO;
            }
            for piece in &mut self.pieces {
                piece.prev = piece.cur;
            }
        }
    }

    pub fn wake(&mut self) {
        self.asleep = false;
        self.still_s = 0.0;
    }

    /// How far each link is from its length, at the worst (a fraction).
    pub fn strain(&self) -> f32 {
        self.links
            .iter()
            .map(|l| {
                let len = (self.points[l.a as usize].pos - self.points[l.b as usize].pos).length() as f32;
                ((len - l.rest) / l.rest).abs()
            })
            .fold(0.0, f32::max)
    }

    pub fn pieces(&self) -> usize {
        self.pieces.len()
    }
}

impl crate::data::BodyLibrary {
    /// A cloth of the kind `name`, `nx` by `nz` tiles (see
    /// [`SoftBody::cloth`]).
    pub fn cloth(
        &self,
        name: &str,
        corner: DVec3,
        across: Vec3,
        along: Vec3,
        n: (usize, usize),
        held: impl Fn(usize, usize) -> bool,
    ) -> Option<SoftBody> {
        let &(kind, model) = self.soft.get(name)?;
        Some(SoftBody::cloth(kind, model, self.models[model as usize].clone(), corner, across, along, n, held))
    }

    /// A lump of the kind `name`, `n` blocks each way.
    pub fn lump(&self, name: &str, corner: DVec3, n: [usize; 3]) -> Option<SoftBody> {
        let &(kind, model) = self.soft.get(name)?;
        Some(SoftBody::lump(kind, model, self.models[model as usize].clone(), corner, n))
    }
}

/// Soft things, in a simulation with physics in it (after it: they
/// take the world as the bodies' step left it).
pub struct SoftPlugin;

impl Plugin for SoftPlugin {
    fn build(self, sim: &mut Sim) {
        sim.world.register::<SoftBody>();
        sim.on_step(StepSet::After, step);
        sim.on_extract(extract);
    }
}

fn step(world: &mut World) {
    let dt = world.resource::<Time>().dt;
    let cfg = *world.resource::<PhysicsConfig>();
    let mut voxels = world.resource_mut::<WorldVoxels>();
    let mut soft = world.write::<SoftBody>();
    for (_, body) in soft.iter_mut() {
        // (twice the bodies' sub-steps: links are stiffer than contacts)
        body.step(&mut voxels, cfg.gravity, dt, 2 * cfg.substeps.max(1));
    }
}

/// Each piece of each soft thing goes into what is shown as a body of
/// its own.
fn extract(world: &mut World) {
    let soft = world.read::<SoftBody>();
    if soft.is_empty() {
        return;
    }
    let mut out = world.resource_mut::<SnapshotOut>();
    let ids = world.try_read::<voxel_ecs::id::Id>();
    for (e, body) in soft.iter() {
        let scene = ids.as_ref().and_then(|ids| ids.get(e)).map_or(0, |id| id.0);
        for (k, piece) in body.pieces.iter().enumerate() {
            out.0.bodies.push(BodyPose {
                id: 0x2000_0000 | (e.index << 11) | (k as u32 & 0x7FF),
                scene,
                model: body.model,
                prev: piece.prev,
                cur: piece.cur,
                asleep: body.asleep,
                com: body.shape.com,
                radius: body.shape.radius,
                cut: Cut::default(),
                // (not looked for: taken to be)
                wet: true,
                // (soft things do not feel liquid lying in sheets yet)
                sheet: false,
            });
        }
    }
}

/// Every soft thing near the voxels `lo..=hi` is woken: the world there
/// is not what it was.
pub fn wake_near(world: &World, lo: [i64; 3], hi: [i64; 3]) {
    let mut soft = world.write::<SoftBody>();
    for (_, body) in soft.iter_mut() {
        let (a, b) = body.reach(1.0);
        if (0..3).all(|k| a[k] <= hi[k] && b[k] >= lo[k]) {
            body.wake();
        }
    }
}
