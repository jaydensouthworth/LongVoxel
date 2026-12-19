//! Articulated falls for animated skeletons. One free trunk and a tree of
//! revolute joints. A second axis at the same pivot makes a universal joint.
//!
//! Work in reduced coordinates. Bone lengths and attachment points remain
//! exact even with very light links on a heavy body. Couple all branches
//! through the floating base. The mass matrix is factored once per step,
//! shared by free motion, stops, sliding contacts and self collisions.
//!
//! A solver is scratch space per worker. Only moving bodies need dynamic
//! state. Freeze the final transforms into the ordinary pose cache on sleep.

use glam::{Mat3, Quat, Vec3};
use std::ops::RangeInclusive;

const STEP: f32 = 1. / 120.;
pub const MAX_LINKS: usize = 43;
const DOFS: usize = MAX_LINKS + 5;
type Row = [f32; DOFS];

#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
    pub position: Vec3,
    pub rotation: Quat,
}

impl Frame {
    pub fn point(self, offset: Vec3) -> Vec3 {
        self.position + self.rotation * offset
    }
    pub fn relative(self, child: Self) -> Self {
        let inv = self.rotation.conjugate();
        Self {
            position: inv * (child.position - self.position),
            rotation: inv * child.rotation,
        }
    }
    pub fn compose(self, child: Self) -> Self {
        Self {
            position: self.point(child.position),
            rotation: (self.rotation * child.rotation).normalize(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Mass {
    pub kg: f32,
    /// Offset from the joint, expressed in the link frame.
    pub centre: Vec3,
    /// Principal moments about the mass centre in kg m².
    pub inertia: Vec3,
}

impl Mass {
    pub fn box_at(kg: f32, centre: Vec3, extent: Vec3) -> Self {
        let square = extent * extent;
        Self {
            kg,
            centre,
            inertia: (Vec3::splat(square.element_sum()) - square) * (kg / 12.),
        }
    }
}

/// Radians relative to the pose at release. Stiffness is Nm/rad and
/// damping is Nm s/rad. Springs here are passive, with no target clock.
#[derive(Clone, Debug)]
pub struct Hinge {
    pub axis: Vec3,
    pub limits: RangeInclusive<f32>,
    pub rest: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub rate: f32,
    /// Rotational inertia reflected through this joint, in kg m².
    pub armature: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Surface {
    /// Unit normal pointing away from the obstacle.
    pub normal: Vec3,
    /// Signed clearance of the sphere from the surface, in metres.
    pub gap: f32,
    pub friction: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Report {
    /// Highest closing speed (metres per second) at an external contact.
    pub impact: f32,
    pub sleeping: bool,
}

struct Link {
    parent: usize,
    local: Frame,
    frame: Frame,
    mass: Mass,
    link: Hinge,
    angle: f32,
    before: f32,
}

#[derive(Clone, Copy)]
struct Sphere {
    link: usize,
    position: Vec3,
    radius: f32,
}

/// Coordinate zero is the free root. Return values of attach() can be
/// used as parent indices and to retrieve the resulting link transforms.
pub struct Ragdoll {
    links: Vec<Link>,
    spheres: Vec<Sphere>,
    pairs: Vec<(usize, usize)>,
    velocity: Row,
    previous: Frame,
    carry: f64,
    resting: u16,
}

impl Ragdoll {
    pub fn new(root: Frame, mass: Mass, speed: Vec3, spin: Vec3) -> Self {
        assert!(mass.kg > 0. && mass.inertia.min_element() > 0.);
        let mut velocity = [0.; DOFS];
        velocity[0..3].copy_from_slice(&speed.to_array());
        velocity[3..6].copy_from_slice(&spin.to_array());
        let link = Hinge {
            axis: Vec3::X,
            limits: 0.0..=0.,
            rest: 0.,
            stiffness: 0.,
            damping: 0.,
            rate: 0.,
            armature: 0.,
        };
        Self {
            links: vec![Link {
                parent: 0,
                local: Frame::default(),
                frame: root,
                mass,
                link,
                angle: 0.,
                before: 0.,
            }],
            spheres: Vec::new(),
            pairs: Vec::new(),
            velocity,
            previous: root,
            carry: 0.,
            resting: 0,
        }
    }
    pub fn attach(&mut self, parent: usize, pose: Frame, mass: Mass, link: Hinge) -> usize {
        let k = self.links.len();
        assert!(k + 5 < DOFS && link.axis.is_normalized() && link.limits.contains(&0.));
        assert!(
            mass.kg >= 0.
                && mass.inertia.min_element() >= 0.
                && link.armature >= 0.
                && link.damping >= 0.
                && link.stiffness >= 0.
        );
        let local = self.links[parent].frame.relative(pose);
        self.velocity[k + 5] = link.rate;
        self.links.push(Link {
            parent,
            local,
            frame: pose,
            mass,
            link,
            angle: 0.,
            before: 0.,
        });
        k
    }
    pub fn sphere(&mut self, link: usize, position: Vec3, radius: f32) -> usize {
        assert!(link < self.links.len() && radius > 0.);
        let id = self.spheres.len();
        self.spheres.push(Sphere {
            link,
            position,
            radius,
        });
        id
    }
    /// Only register pairs that can meet, e.g. opposite limbs.
    pub fn separate(&mut self, a: usize, b: usize) {
        assert!(self.spheres[a].link != self.spheres[b].link);
        self.pairs.push((a, b));
    }

    pub fn frame(&self, link: usize) -> Frame {
        self.links[link].frame
    }
    pub fn bones(&self) -> usize {
        self.links.len()
    }
    pub fn asleep(&self) -> bool {
        self.resting >= 24
    }

    fn joined(parent: Frame, node: &Link, angle: f32) -> Frame {
        let bend = Quat::from_axis_angle(node.link.axis, angle);
        parent.compose(Frame {
            position: node.local.position,
            rotation: bend * node.local.rotation,
        })
    }

    /// Interpolate the generalized coordinates before posing the hierarchy.
    /// This avoids both stair stepping and changing the length of a bone.
    pub fn sample(&self, poses: &mut [Frame]) {
        let t = if self.asleep() {
            1.
        } else {
            (self.carry as f32 / STEP).clamp(0., 1.)
        };
        let root = self.links[0].frame;
        poses[0] = Frame {
            position: self.previous.position.lerp(root.position, t),
            rotation: self.previous.rotation.lerp(root.rotation, t),
        };
        for (i, node) in self.links.iter().enumerate().skip(1) {
            poses[i] = Self::joined(
                poses[node.parent],
                node,
                node.before + (node.angle - node.before) * t,
            );
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Pivot {
    axis: Vec3,
    at: Vec3,
    omega: Vec3,
    alpha: Vec3,
    accel: Vec3,
}

/// A contact or angular stop. The response column converts a unit
/// impulse to velocity changes for the entire skeleton.
struct Constraint {
    axis: Row,
    response: Row,
    bias: f32,
    total: f32,
    scale: f32,
    friction: f32,
}

impl Constraint {
    fn solve(&mut self, velocity: &mut [f32], lo: f32, hi: f32) {
        let next =
            (self.total + (self.bias - dot(&self.axis, velocity)) * self.scale).clamp(lo, hi);
        let change = next - self.total;
        self.total = next;
        if change != 0. {
            for (v, &x) in velocity.iter_mut().zip(&self.response) {
                *v += x * change;
            }
        }
    }
}

fn dot(axis: &Row, v: &[f32]) -> f32 {
    axis.iter().zip(v).map(|(&q, &w)| q * w).sum()
}

#[derive(Default)]
pub struct Solver {
    inertia: Vec<Row>,
    pivots: Vec<Pivot>,
    contacts: Vec<Constraint>,
    centres: Vec<Vec3>,
}

impl Solver {
    // LDLᵀ, eliminating leaves first. A sibling cannot create fill
    // in another branch. The upper triangle is never touched.
    fn factor(&mut self) {
        for k in (0..self.inertia.len()).rev() {
            let (rest, tail) = self.inertia.split_at_mut(k);
            let row = &mut tail[0];
            let inv = row[k].max(1e-7).recip();
            row[k] = inv;
            for j in (0..k).rev() {
                if row[j] == 0. {
                    continue;
                }
                let a = row[j] * inv;
                for (r, &q) in rest[j][..=j].iter_mut().zip(&row[..=j]) {
                    *r -= a * q;
                }
                row[j] = a;
            }
        }
    }
    fn solve_one(inertia: &[Row], x: &mut Row) {
        for (k, row) in inertia.iter().enumerate().rev() {
            let value = x[k];
            if value != 0. {
                for (q, &a) in x[..k].iter_mut().zip(row) {
                    *q -= a * value;
                }
            }
        }
        for (k, row) in inertia.iter().enumerate() {
            x[k] = x[k] * row[k] - dot(row, &x[..k]);
        }
    }

    /// Assemble Jᵀ M J and Jᵀ (F − M J' v) over the mass centres.
    /// Each mass only touches its own chain and the six root columns.
    fn free_motion(&mut self, doll: &mut Ragdoll, g: Vec3) {
        let n = doll.links.len() + 5;
        self.inertia.resize(n, [0.; DOFS]);
        self.inertia.fill([0.; DOFS]);
        self.pivots.resize(n, Pivot::default());
        for j in 0..3 {
            self.pivots[j + 3] = Pivot {
                axis: Vec3::AXES[j],
                at: doll.links[0].frame.position,
                ..Default::default()
            };
        }
        self.pivots[5].omega = Vec3::from_slice(&doll.velocity[3..6]);
        let mut force = [0.; DOFS];
        let mut cols = [0usize; DOFS];
        let mut linear = [Vec3::ZERO; DOFS];
        // Column 5 doubles as the parent for the whole floating base.
        for (id, node) in doll.links.iter().enumerate() {
            let k = 5 + id;
            if id != 0 {
                let up = &doll.links[node.parent];
                let parent = self.pivots[5 + node.parent];
                let world = up.frame.rotation * node.link.axis;
                let q = world * doll.velocity[k];
                let arm = node.frame.position - up.frame.position;
                self.pivots[k] = Pivot {
                    at: node.frame.position,
                    axis: world,
                    omega: parent.omega + q,
                    alpha: parent.alpha + parent.omega.cross(q),
                    accel: parent.accel
                        + parent.alpha.cross(arm)
                        + parent.omega.cross(parent.omega.cross(arm)),
                };
                let spring = node.link.stiffness;
                let drag = node.link.damping + STEP * spring;
                // A small rotor inertia regularizes coincident gimbal axes.
                self.inertia[k][k] = 0.00015 + node.link.armature + STEP * drag;
                force[k] = spring * (node.link.rest - node.angle) - drag * doll.velocity[k];
            }
            let m = node.mass;
            if m.kg == 0. {
                continue;
            }
            let joint = self.pivots[k];
            let r = node.frame.rotation * m.centre;
            let c = node.frame.position + r;
            let rot = Mat3::from_quat(node.frame.rotation);
            let moment = rot * Mat3::from_diagonal(m.inertia) * rot.transpose();
            let f =
                (g - joint.accel - joint.alpha.cross(r) - joint.omega.cross(joint.omega.cross(r)))
                    * m.kg;
            let torque = -(moment * joint.alpha + joint.omega.cross(moment * joint.omega));
            let mut count = 0;
            let mut j = id;
            while j != 0 {
                cols[count] = j + 5;
                j = doll.links[j].parent;
                count += 1;
            }
            cols[count..count + 6].copy_from_slice(&[5, 4, 3, 2, 1, 0]);
            let chain = &cols[..count + 6];
            for &a in chain {
                let p = self.pivots[a];
                linear[a] = if a < 3 {
                    Vec3::AXES[a]
                } else {
                    p.axis.cross(c - p.at)
                };
                force[a] += linear[a].dot(f) + p.axis.dot(torque);
            }
            for (j, &a) in chain.iter().enumerate() {
                let spin = moment * self.pivots[a].axis;
                let mass = m.kg * linear[a];
                let row = &mut self.inertia[a];
                for &b in &chain[j..] {
                    row[b] += mass.dot(linear[b]) + spin.dot(self.pivots[b].axis);
                }
            }
        }
        self.factor();
        Self::solve_one(&self.inertia, &mut force);
        for (v, a) in doll.velocity[..n].iter_mut().zip(force) {
            *v += STEP * a;
        }
    }

    fn constrain(&mut self, axis: Row, bias: f32, friction: f32) {
        self.contacts.push(Constraint {
            axis,
            response: [0.; DOFS],
            bias,
            friction,
            total: 0.,
            scale: 0.,
        });
    }

    // Solve up to eight contact right-hand sides together. The mass
    // matrix was factored only once. Transposing the contact axes lets
    // each independent lane use that same factor in precisely the
    // scalar accumulation order. Elimination leaves whole sibling
    // subtrees at zero, especially for stops near the root.
    fn responses(&mut self) {
        const LANES: usize = 8;
        let n = self.inertia.len();
        for group in self.contacts.chunks_mut(LANES) {
            if group.len() == 1 {
                let c = &mut group[0];
                c.response = c.axis;
                Self::solve_one(&self.inertia, &mut c.response);
                c.scale = 1. / dot(&c.axis, &c.response[..n]).max(1e-7);
                continue;
            }
            let mut work = [[0.; LANES]; DOFS];
            for (lane, c) in group.iter().enumerate() {
                for k in 0..n {
                    work[k][lane] = c.axis[k];
                }
            }
            for (k, row) in self.inertia.iter().enumerate().rev() {
                let gain = work[k];
                if gain == [0.; LANES] {
                    continue;
                }
                for (q, &a) in work[..k].iter_mut().zip(row) {
                    if a == 0. {
                        continue;
                    }
                    for l in 0..LANES {
                        q[l] -= a * gain[l];
                    }
                }
            }
            for (k, row) in self.inertia.iter().enumerate() {
                let mut d = [0.; LANES];
                for (x, &a) in work[..k].iter().zip(row) {
                    if a == 0. {
                        continue;
                    }
                    for l in 0..LANES {
                        d[l] += a * x[l];
                    }
                }
                for l in 0..LANES {
                    work[k][l] = work[k][l] * row[k] - d[l];
                }
            }
            for (lane, c) in group.iter_mut().enumerate() {
                for k in 0..n {
                    c.response[k] = work[k][lane];
                }
                c.scale = 1. / dot(&c.axis, &c.response[..n]).max(1e-7);
            }
        }
    }

    fn axis(&self, doll: &Ragdoll, id: usize, other: Option<usize>, p: Vec3, n: Vec3) -> Row {
        let mut jac = [0.; DOFS];
        if other.is_none() {
            jac[..3].copy_from_slice(&n.to_array());
            jac[3..6].copy_from_slice(&(p - self.pivots[5].at).cross(n).to_array());
        }
        let mut accumulate = |mut j: usize, direction: Vec3| {
            while j != 0 {
                let v = self.pivots[j + 5];
                jac[j + 5] += v.axis.dot((p - v.at).cross(direction));
                j = doll.links[j].parent;
            }
        };
        accumulate(id, n);
        if let Some(k) = other {
            accumulate(k, -n);
        }
        jac
    }

    fn contact(
        &mut self,
        doll: &Ragdoll,
        a: usize,
        b: Option<usize>,
        at: Vec3,
        hit: Surface,
    ) -> f32 {
        let normal = hit.normal;
        let jac = self.axis(doll, a, b, at, normal);
        let speed = -dot(&jac, &doll.velocity[..self.inertia.len()]);
        if hit.gap > 0.018 + STEP * (speed + 0.8).max(0.) {
            return 0.;
        }
        let bias = if hit.gap >= 0. {
            -hit.gap / STEP
        } else {
            (-hit.gap * (0.33 / STEP)).min(2.1)
        };
        let bias = if speed > 1.3 && hit.gap < 0.007 {
            bias.max(0.065 * speed)
        } else {
            bias
        };
        self.constrain(jac, bias, hit.friction);
        if hit.friction > 0. {
            let side = normal.any_orthonormal_vector();
            for tangent in [side, normal.cross(side)] {
                self.constrain(self.axis(doll, a, b, at, tangent), 0., 0.);
            }
        }
        if hit.gap <= speed * STEP {
            speed.max(0.)
        } else {
            0.
        }
    }

    fn project(
        &mut self,
        doll: &mut Ragdoll,
        ground: &mut impl FnMut(Vec3, f32) -> Option<Surface>,
    ) {
        // A loaded joint can be driven into its stop by a contact on
        // another branch during the last velocity iteration. Split the
        // small remaining position error from kinetic motion. Distribute
        // it along the affected chain, omitting any blocked axes. No
        // change in velocity, impulse or link length.
        for &sample in &doll.spheres {
            let centre = doll.links[sample.link].frame.point(sample.position);
            let Some(hit) = ground(centre, sample.radius) else {
                continue;
            };
            if hit.gap >= -0.004 {
                continue;
            }
            let mut j = sample.link;
            let mut denom = 0.114;
            let mut terms = [0.; DOFS];
            while j != 0 {
                let node = &doll.links[j];
                let axis = doll.links[node.parent].frame.rotation * node.link.axis;
                let gradient = hit.normal.dot(axis.cross(centre - node.frame.position));
                let limit = if gradient > 0. {
                    *node.link.limits.end() - node.angle
                } else {
                    node.angle - *node.link.limits.start()
                };
                let weight = (limit * 11.).clamp(0., 1.) * 1. / (0.18 + node.mass.kg * 0.013);
                terms[j] = weight * gradient;
                denom += gradient * terms[j];
                j = node.parent;
            }
            let shift = (-hit.gap - 0.002).min(0.08) / denom;
            doll.links[0].frame.position += hit.normal * (shift * 0.114);
            for (k, term) in terms.iter().enumerate().take(doll.links.len()).skip(1) {
                let parent = doll.links[doll.links[k].parent].frame;
                let n = &mut doll.links[k];
                n.angle =
                    (n.angle + term * shift).clamp(*n.link.limits.start(), *n.link.limits.end());
                n.frame = Ragdoll::joined(parent, n, n.angle);
            }
        }
    }

    fn step(
        &mut self,
        doll: &mut Ragdoll,
        g: Vec3,
        ground: &mut impl FnMut(Vec3, f32) -> Option<Surface>,
    ) -> f32 {
        self.free_motion(doll, g);
        self.contacts.clear();
        for (k, node) in doll.links.iter().enumerate().skip(1) {
            let h = &node.link;
            let near = *h.limits.start() - node.angle;
            let far = *h.limits.end() - node.angle;
            let rate = doll.velocity[k + 5] * STEP;
            if near > rate.min(0.) - 0.067 || far < rate.max(0.) + 0.067 {
                let mut axis = [0.; DOFS];
                let sign = if near + far <= 2. * rate { -1. } else { 1. };
                axis[k + 5] = sign;
                self.constrain(axis, if sign < 0. { -far / STEP } else { near / STEP }, 0.);
            }
        }
        let mut impact = 0.0f32;
        let mut bearing = false;
        self.centres.clear();
        for &s in &doll.spheres {
            let c = doll.links[s.link].frame.point(s.position);
            self.centres.push(c);
            if let Some(hit) = ground(c, s.radius) {
                bearing |= hit.gap < 0.006;
                impact =
                    impact.max(self.contact(doll, s.link, None, c - hit.normal * s.radius, hit));
            }
        }
        for &(a, b) in &doll.pairs {
            let first = doll.spheres[a];
            let second = doll.spheres[b];
            let delta = self.centres[a] - self.centres[b];
            let rr = first.radius + second.radius;
            if delta.length_squared() > (rr + 0.12).powi(2) {
                continue;
            }
            let normal = delta.normalize_or(Vec3::Y);
            let surface = Surface {
                normal,
                gap: delta.length() - rr,
                friction: 0.,
            };
            self.contact(
                doll,
                first.link,
                Some(second.link),
                self.centres[a] - normal * first.radius,
                surface,
            );
        }

        self.responses();
        let velocity = &mut doll.velocity[..self.inertia.len()];
        for _ in 0..if impact > 1. { 12 } else { 6 } {
            let mut rows = self.contacts.iter_mut();
            while let Some(row) = rows.next() {
                row.solve(velocity, 0., f32::INFINITY);
                if row.friction > 0. {
                    let limit = row.friction * row.total;
                    let tangent = rows.next().unwrap();
                    let side = rows.next().unwrap();
                    let allowance = |v: f32| (limit * limit - v * v).max(0.).sqrt();
                    tangent.solve(velocity, -limit, limit);
                    let lat = allowance(tangent.total);
                    side.solve(velocity, -lat, lat);
                }
            }
        }
        let root = &mut doll.links[0];
        doll.previous = root.frame;
        let v = Vec3::from_slice(velocity);
        let w = Vec3::from_slice(&velocity[3..6]).clamp_length_max(19.);
        velocity[3..6].copy_from_slice(&w.to_array());
        root.frame.position += v * STEP;
        root.frame.rotation = (Quat::from_scaled_axis(w * STEP) * root.frame.rotation).normalize();
        let mut quiet =
            bearing && v.length_squared() < 0.045 * 0.045 && w.length_squared() < 0.14 * 0.14;
        for k in 1..doll.links.len() {
            let parent = doll.links[doll.links[k].parent].frame;
            let node = &mut doll.links[k];
            let rate = &mut velocity[k + 5];
            let min = *node.link.limits.start();
            let max = *node.link.limits.end();
            node.before = node.angle;
            node.angle = (node.before + STEP * rate.clamp(-32., 32.)).clamp(min, max);
            *rate = (node.angle - node.before) / STEP;
            node.frame = Ragdoll::joined(parent, node, node.angle);
            // Compare motion of the mass centre, not an absolute spin
            // threshold shared by short end links and long bones.
            let arm_sq = if node.mass.kg > 0. {
                node.mass.centre.length_squared().max(0.012)
            } else {
                0.28 * 0.28
            };
            quiet &= *rate * *rate * arm_sq < 0.088 * 0.088;
        }
        if !quiet && !self.contacts.is_empty() {
            self.project(doll, ground);
        }
        doll.resting = if quiet { doll.resting + 1 } else { 0 };
        impact
    }

    /// Consume real seconds at a fixed rate, including fractional render
    /// frames. The callback may reject spheres outside the terrain band.
    pub fn advance(
        &mut self,
        doll: &mut Ragdoll,
        dt: f32,
        gravity: Vec3,
        mut ground: impl FnMut(Vec3, f32) -> Option<Surface>,
    ) -> Report {
        let mut impact = 0.0f32;
        doll.carry += dt.clamp(0., 0.25) as f64;
        while doll.carry + 1e-8 >= 1. / 120. && !doll.asleep() {
            doll.carry -= 1. / 120.;
            impact = impact.max(self.step(doll, gravity, &mut ground));
        }
        Report {
            impact,
            sleeping: doll.asleep(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grouped_contacts_match_individual_solves_across_branches() {
        // Full and partial packets, single tail, and leading empty rows.
        let mut solver = Solver::default();
        for n in [6, 14, 28, DOFS] {
            solver.inertia.clear();
            for k in 0..n {
                let mut row = [0.; DOFS];
                for j in 0..k {
                    if j < 6 || j / 6 == k / 6 {
                        row[j] = ((k * 71 + j * 7 + 11) % 157) as f32 * 0.0003;
                    }
                }
                row[k] = 1. + k as f32 * 0.08;
                solver.inertia.push(row);
            }
            solver.factor();
            solver.contacts.clear();
            for i in 0..27 {
                let mut axis = [0.; DOFS];
                for (j, q) in axis[..n].iter_mut().enumerate() {
                    if j < 6 || j / 6 == i / 6 {
                        *q = ((i * 3 + j * 41 + 34) % 71) as f32 * 0.031 - 1.;
                    }
                }
                solver.constrain(axis, 0., 0.);
            }
            for size in [27, 25, 16, 7, 1] {
                solver.contacts.truncate(size);
                solver.responses();
                for c in &solver.contacts {
                    let mut response = c.axis;
                    Solver::solve_one(&solver.inertia, &mut response);
                    assert_eq!(response, c.response);
                    assert_eq!(c.scale, 1. / dot(&c.axis, &response[..n]).max(1e-7));
                }
            }
        }
    }

    fn pair(p: Vec3, v: Vec3) -> Ragdoll {
        let root = Frame {
            position: p,
            rotation: Quat::IDENTITY,
        };
        let mut d = Ragdoll::new(
            root,
            Mass::box_at(5., Vec3::ZERO, Vec3::splat(0.42)),
            v,
            Vec3::ZERO,
        );
        let pin = Hinge {
            axis: Vec3::Z,
            limits: -1.4..=0.55,
            rest: 0.,
            stiffness: 0.68,
            damping: 0.31,
            rate: 0.,
            armature: 0.,
        };
        let branch = d.attach(
            0,
            Frame {
                position: p + Vec3::X * 0.2,
                ..root
            },
            Mass::box_at(1., Vec3::X * 0.25, Vec3::new(0.5, 0.12, 0.12)),
            pin,
        );
        for x in [-0.14, 0.14] {
            for z in [-0.13, 0.13] {
                d.sphere(0, Vec3::new(x, 0., z), 0.2);
            }
        }
        d.sphere(branch, Vec3::X * 0.48, 0.072);
        d
    }

    #[test]
    fn ballistics_preserve_a_free_hinge_and_the_attachment() {
        let mut s = Solver::default();
        let start = Vec3::new(2., 3., 4.);
        let speed = Vec3::new(6., 3., 0.1);
        let mut d = pair(start, speed);
        let g = Vec3::NEG_Y * 9.81;
        let mut poses = [Frame::default(); 2];
        for _ in 0..180 {
            s.advance(&mut d, 1. / 180., g, |_, _| None);
            d.sample(&mut poses);
            assert!(poses[0].point(Vec3::X * 0.2).distance(poses[1].position) < 1e-5);
        }
        assert!(!d.asleep());
        assert!(
            d.frame(0)
                .position
                .distance(start + speed + g * (0.5 + 0.5 * STEP))
                < 0.0005
        );
        assert!(d.links[1].angle.abs() < 0.001);
    }

    #[test]
    fn contact_has_friction_limits_and_sleep_at_any_frame_rate() {
        let drop = |fps: usize| {
            let mut d = pair(Vec3::Y * 1.63, Vec3::X * 4.);
            d.velocity[5] = -1.73;
            let mut solver = Solver::default();
            let mut impact = 0.0f32;
            for _ in 0..fps * 5 {
                let report = solver.advance(&mut d, 1. / fps as f32, Vec3::NEG_Y * 9.81, |p, r| {
                    Some(Surface {
                        normal: Vec3::Y,
                        gap: p.y - r,
                        friction: 0.72,
                    })
                });
                assert!(d.links[1].link.limits.contains(&d.links[1].angle));
                impact = impact.max(report.impact);
                if report.sleeping {
                    break;
                }
            }
            assert!(impact > 3.);
            assert!(d.asleep(), "{:?}", &d.velocity[..7]);
            for sample in &d.spheres {
                assert!(d.frame(sample.link).point(sample.position).y > sample.radius - 0.009);
            }
            assert!((1.4..6.0).contains(&d.frame(0).position.x));
            d.frame(1).position
        };
        let reference = drop(30);
        for fps in [60, 120, 144, 180] {
            assert!(reference.distance(drop(fps)) < 1e-4);
        }
    }
}
