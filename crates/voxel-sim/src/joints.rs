//! Joints: two bodies, or a body and the world, held to each other - at
//! a point they both turn about ([`JointKind::Ball`]), about one axis
//! only ([`JointKind::Hinge`]), not turning at all ([`JointKind::Fixed`]),
//! or no further apart than a length ([`JointKind::Rope`]) or just that
//! far ([`JointKind::Rod`]). A chain, a door, a bridge of planks, a
//! boulder on a rope, a thing built of several pieces.
//!
//! A joint is an entity of its own with a [`Joint`] on it; the physics
//! step solves them with its contacts, in the same sub-steps and by the
//! same soft rule (`physics::soft`), so a chain neither stretches under a
//! load nor rings. One that has to hold more than `breaks_at` gives way:
//! it is taken out of the world, and what it held goes its own way.

use crate::ecs::Entity;
use crate::physics::{soft, Pose, Solid};
use glam::{DVec3, Mat3, Quat, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JointKind {
    /// The two anchors are kept together; the bodies turn freely.
    Ball,
    /// ... and turn against each other only about an axis.
    Hinge,
    /// ... and do not turn against each other at all: one thing of two.
    Fixed,
    /// The anchors are kept no further apart than this (metres).
    Rope(f32),
    /// The anchors are kept this far apart.
    Rod(f32),
}

#[derive(Clone, Copy, Debug)]
pub struct Joint {
    pub kind: JointKind,
    pub a: Entity,
    /// The other body - or none: the world.
    pub b: Option<Entity>,
    /// Where it holds `a`: from its centre of mass, in its own axes.
    pub at_a: Vec3,
    /// Where it holds `b`, likewise - or, of the world, the place itself
    /// (metres).
    pub at_b: DVec3,
    /// A hinge's axis in each one's own axes (the world's, for the world).
    pub axis_a: Vec3,
    pub axis_b: Vec3,
    /// How `b` is turned as `a` has it, when the joint is at rest.
    pub rest: Quat,
    /// It gives way when it has to hold more than this (newtons; 0: it
    /// never does).
    pub breaks_at: f32,
    /// Whether the two still strike each other (links of a chain do not).
    pub collide: bool,
    /// (what it pushed and twisted with last sub-step: begun from again)
    pub(crate) lin: Vec3,
    pub(crate) ang: Vec3,
}

impl Joint {
    /// A joint of `kind` between `a` and `b` (none: the world) as they
    /// now are: holding `a` at `on_a` and `b` at `on_b` (metres, world -
    /// the same place, but for a rope or a rod). `axis`: a hinge's, in
    /// the world's axes.
    pub fn new(kind: JointKind, a: (Entity, &Pose), on_a: DVec3, b: Option<(Entity, &Pose)>, on_b: DVec3, axis: Vec3) -> Self {
        let inv_a = a.1.rot.inverse();
        let axis = axis.normalize_or(Vec3::Y);
        let (at_b, axis_b, rest) = match b {
            Some((_, p)) => {
                let inv_b = p.rot.inverse();
                ((inv_b * (on_b - p.pos).as_vec3()).as_dvec3(), inv_b * axis, inv_a * p.rot)
            }
            None => (on_b, axis, inv_a),
        };
        Self {
            kind,
            a: a.0,
            b: b.map(|b| b.0),
            at_a: inv_a * (on_a - a.1.pos).as_vec3(),
            at_b,
            axis_a: inv_a * axis,
            axis_b,
            rest,
            breaks_at: 0.0,
            collide: false,
            lin: Vec3::ZERO,
            ang: Vec3::ZERO,
        }
    }

    pub fn breaking_at(mut self, newtons: f32) -> Self {
        self.breaks_at = newtons;
        self
    }
}

/// A joint as a step has it: the bodies it is between, by their place in
/// the step's list.
pub(crate) struct Live {
    pub entity: Entity,
    pub a: usize,
    pub b: Option<usize>,
    pub j: Joint,
    /// The most it has had to hold this step, newtons.
    pub force: f32,
}

/// `r` x, as a matrix.
fn skew(r: Vec3) -> Mat3 {
    Mat3::from_cols(Vec3::new(0.0, r.z, -r.y), Vec3::new(-r.z, 0.0, r.x), Vec3::new(r.y, -r.x, 0.0))
}

/// The other body's part in a joint: where it is, its arm to the anchor,
/// and what it gives to a push (nothing, of the world).
fn other(l: &Live, bodies: &[Solid]) -> (DVec3, Vec3, f32, Mat3, Quat, Vec3, Vec3) {
    match l.b {
        Some(b) => {
            let b = &bodies[b];
            (b.pos, b.rot * l.j.at_b.as_vec3(), b.inv_mass, b.inv_i, b.rot, b.lin, b.ang)
        }
        None => (l.j.at_b, Vec3::ZERO, 0.0, Mat3::ZERO, Quat::IDENTITY, Vec3::ZERO, Vec3::ZERO),
    }
}

fn push(l: &Live, bodies: &mut [Solid], ra: Vec3, rb: Vec3, j: Vec3) {
    bodies[l.a].push(ra, j);
    if let Some(b) = l.b {
        bodies[b].push(rb, -j);
    }
}

fn twist(l: &Live, bodies: &mut [Solid], j: Vec3) {
    let a = &mut bodies[l.a];
    a.ang += a.inv_i * j;
    if let Some(b) = l.b {
        let b = &mut bodies[b];
        b.ang -= b.inv_i * j;
    }
}

/// What each joint pushed with last sub-step, it pushes with again.
pub(crate) fn begin(joints: &[Live], bodies: &mut [Solid]) {
    for l in joints {
        let ra = bodies[l.a].rot * l.j.at_a;
        let (_, rb, ..) = other(l, bodies);
        push(l, bodies, ra, rb, l.j.lin);
        twist(l, bodies, l.j.ang);
    }
}

/// One pass over the joints, in a sub-step `h` long: with `pull`, what
/// has come apart is drawn together again (softly); without, only what
/// is moving apart is stopped.
pub(crate) fn solve(joints: &mut [Live], bodies: &mut [Solid], h: f32, pull: bool) {
    let sf = soft((0.25 / h).min(60.0), 2.0, h);
    let (rate, mass_scale, impulse_scale) = if pull { (sf.bias_rate, sf.mass_scale, sf.impulse_scale) } else { (0.0, 1.0, 0.0) };
    for l in joints.iter_mut() {
        let (a_im, a_ii, a_rot, a_pos) = {
            let a = &bodies[l.a];
            (a.inv_mass, a.inv_i, a.rot, a.pos)
        };
        let (b_pos, rb, b_im, b_ii, b_rot, ..) = other(l, bodies);
        if a_im + b_im <= 0.0 {
            continue; // (both asleep, or one asleep on the world)
        }
        let ra = a_rot * l.j.at_a;

        // turning: none at all, or none but about the axis
        match l.j.kind {
            JointKind::Fixed => {
                let q = (a_rot * l.j.rest) * b_rot.inverse();
                let q = if q.w < 0.0 { -q } else { q };
                let c = 2.0 * Vec3::new(q.x, q.y, q.z);
                let w = bodies[l.a].ang - l.b.map_or(Vec3::ZERO, |b| bodies[b].ang);
                let k = a_ii + b_ii;
                if k.determinant().abs() > 1e-12 {
                    let dj = -(k.inverse() * (w + c * rate)) * mass_scale - l.j.ang * impulse_scale;
                    l.j.ang += dj;
                    twist(l, bodies, dj);
                }
            }
            JointKind::Hinge => {
                let (ua, ub) = (a_rot * l.j.axis_a, b_rot * l.j.axis_b);
                // (how far, and which way, a's axis is off b's)
                let c = ua.cross(ub);
                let t1 = ua.any_orthonormal_vector();
                let t2 = ua.cross(t1);
                let mut acc = l.j.ang - ua * l.j.ang.dot(ua);
                for t in [t1, t2] {
                    let w = (bodies[l.a].ang - l.b.map_or(Vec3::ZERO, |b| bodies[b].ang)).dot(t);
                    let k = t.dot((a_ii + b_ii) * t);
                    if k > 1e-12 {
                        let was = acc.dot(t);
                        let dj = -(w - c.dot(t) * rate) / k * mass_scale - was * impulse_scale;
                        acc += t * dj;
                        twist(l, bodies, t * dj);
                    }
                }
                l.j.ang = acc;
            }
            _ => {}
        }

        // the anchors
        let c = (a_pos - b_pos).as_vec3() + ra - rb;
        let v = bodies[l.a].vel_at(ra) - l.b.map_or(Vec3::ZERO, |b| bodies[b].vel_at(rb));
        let (sa, sb) = (skew(ra), skew(rb));
        let k = Mat3::from_diagonal(Vec3::splat(a_im + b_im)) - sa * a_ii * sa - sb * b_ii * sb;
        match l.j.kind {
            JointKind::Rope(length) | JointKind::Rod(length) => {
                let dist = c.length();
                if dist < 1e-6 {
                    continue;
                }
                let d = c / dist;
                let kd = d.dot(k * d);
                if kd <= 1e-12 {
                    continue;
                }
                let over = dist - length;
                let rope = matches!(l.j.kind, JointKind::Rope(_));
                let was = l.j.lin.dot(d);
                let dj = if rope && over < 0.0 {
                    // slack: it may close this sub-step, no more
                    -(v.dot(d) + over / h) / kd
                } else {
                    -(v.dot(d) + over * rate) / kd * mass_scale - was * impulse_scale
                };
                // (a rope only pulls)
                let now = if rope { (was + dj).min(0.0) } else { was + dj };
                l.j.lin = d * now;
                push(l, bodies, ra, rb, d * (now - was));
            }
            _ => {
                if k.determinant().abs() <= 1e-12 {
                    continue;
                }
                let dj = -(k.inverse() * (v + c * rate)) * mass_scale - l.j.lin * impulse_scale;
                l.j.lin += dj;
                push(l, bodies, ra, rb, dj);
            }
        }
        l.force = l.force.max(l.j.lin.length() / h);
    }
}
