//! Retarget captured limbs to a reachable point and constrain contacts
//! after the root has moved. Only the character's rigid displacement
//! and local positions are needed, even in a double precision world.

use glam::{Quat, Vec3};

/// An analytic limb with a pole vector in model space. The end point is
/// part of the result. A target beyond reach must not detach the shoe,
/// hand or held object from the chain.
#[derive(Clone, Copy, Debug)]
pub struct TwoBone {
    pub joint: Vec3,
    pub end: Vec3,
}

impl TwoBone {
    /// Ease a free end toward full extension. The slope is one where
    /// the soft zone begins and tends to zero as the target recedes.
    /// Use before solving a swing. Leave planted contacts exact.
    pub fn soft_target(origin: Vec3, target: Vec3, length: f32, cushion: f32) -> Vec3 {
        debug_assert!(length > 0. && (0. ..=length).contains(&cushion));
        let ray = target - origin;
        let d = ray.length();
        if d <= length - cushion {
            return target;
        }
        let excess = d - (length - cushion);
        let span = length - cushion * cushion / (cushion + excess);
        origin + ray * (span / d)
    }

    /// Nearest common target for two chains of equal reach, e.g. two
    /// hands holding a rigid object. Subtract the respective offsets of
    /// the end effectors from the roots before calling. With disjoint
    /// reach spheres return None so the caller can regrip or let go.
    pub fn common_target(a: Vec3, b: Vec3, target: Vec3, reach: f32) -> Option<Vec3> {
        debug_assert!(reach > 0.);
        let r2 = reach * reach;
        let da = target.distance_squared(a);
        let db = target.distance_squared(b);
        if da.max(db) <= r2 {
            return Some(target);
        }
        // If projection onto the farther sphere lies inside the
        // nearer one it already minimizes distance to the request.
        let (far, near) = if da > db { (a, b) } else { (b, a) };
        let closest = far + (target - far) * (reach / da.max(db).sqrt());
        if closest.distance_squared(near) <= r2 || near == far {
            return Some(closest);
        }
        // Both constraints bind. Project onto the intersection circle.
        let span = b - a;
        let radius2 = r2 - span.length_squared() * 0.25;
        if radius2 < 0. {
            return None;
        }
        let middle = (a + b) * 0.5;
        let axis = span.normalize_or(Vec3::X);
        let radial = (target - middle).reject_from_normalized(axis);
        Some(middle + radial.normalize_or(axis.any_orthonormal_vector()) * radius2.sqrt())
    }

    /// `pole` is a *direction* towards the inner joint, e.g. a knee
    /// sampled from a locomotion clip. A tiny residual flexion keeps
    /// the triangle well conditioned when fully extended.
    pub fn solve(origin: Vec3, target: Vec3, pole: Vec3, upper: f32, lower: f32) -> Self {
        debug_assert!(upper > 0. && lower > 0.);
        let ray = target - origin;
        let len = ray.length();
        let dir = if len > 1e-7 { ray / len } else { Vec3::NEG_Y };
        let eps = upper.min(lower) * 0.0002;
        let span = len.clamp((upper - lower).abs() + eps, upper + lower - eps);
        let bend = (pole - dir * dir.dot(pole))
            .try_normalize()
            .unwrap_or_else(|| dir.any_orthonormal_vector());
        let along = 0.5 * (span + (upper * upper - lower * lower) / span);
        let height = (upper * upper - along * along).max(0.).sqrt();
        Self {
            joint: origin + dir * along + bend * height,
            end: origin + dir * span,
        }
    }
}

/// One heel, toe, handhold, etc. The anchor is stored relative to the
/// last root so origin rebasing never changes the contact. Lock the
/// *bearing point* of a rolling foot, not its ankle.
#[derive(Clone, Copy, Debug, Default)]
pub struct FootLock {
    local: Vec3,
    weight: f32,
}

impl FootLock {
    pub fn release(&mut self) {
        self.weight = 0.;
    }

    /// Correct a sampled contact after movement and collision. The
    /// rotation maps the preceding root axes into the current frame.
    /// Displacement is the actual root travel expressed in that frame.
    /// Maximum correction bounds stretch on a push, turn or teleport.
    pub fn update(
        &mut self,
        point: Vec3,
        weight: f32,
        displacement: Vec3,
        rotation: Quat,
        max_error: f32,
    ) -> Vec3 {
        let weight = weight.clamp(0., 1.);
        let error = if self.weight <= 0. || weight <= 0. {
            Vec3::ZERO
        } else {
            let fixed = rotation * self.local - displacement;
            (fixed - point).clamp_length_max(max_error.max(0.))
        };
        self.local = point + error;
        self.weight = weight;
        point + error * weight
    }
}

/// Fit a chain against a supporting plane without stretching any of its
/// links. Each pad specifies its minimum height above the chain origin
/// along the unit normal. The final link can be a hand or a foot.
///
/// A projection of just the last link onto a cone about the vertical
/// flips sides when a forearm points straight down. Instead distribute
/// each correction over the angular tangents of all preceding links.
/// The caller supplies a preferred direction of flexion per link for
/// fully extended singularities. Returns new unit directions.
pub fn support_plane<const N:usize>(
    normal: Vec3,
    mut links: [Vec3;N],
    lengths: [f32;N],
    pads: [f32;N],
    flex: [Vec3;N],
) -> [Vec3;N] {
    for _ in 0..6 {
        let mut height=0.;
        let mut changed=false;
        for end in 0..N {
            height+=lengths[end]*normal.dot(links[end]);
            let error=pads[end]-height;
            if error<=0.0001 {continue}
            changed=true;
            let mut gradients=[Vec3::ZERO;N];
            let mut weight=0.;
            for i in 0..=end {
                let v=links[i];
                let g=normal-v*normal.dot(v);
                let confidence=(1.-g.length_squared()*21.).max(0.);
                let pole=flex[i]-v*flex[i].dot(v);
                let g=(g+pole*(0.175*confidence))*lengths[i];
                gradients[i]=g;
                weight+=g.length_squared();
            }
            let gain=error/(weight+0.00004);
            height=0.;
            for i in 0..=end {
                links[i]=(links[i]+(gradients[i]*gain).clamp_length_max(0.55)).normalize();
                height+=lengths[i]*normal.dot(links[i]);
            }
        }
        if !changed {break}
    }
    links
}
