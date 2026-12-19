//! Sample and adapt skeletal motion in metres. Each clip holds the
//! measured travel and duration of one motion and a sequence of poses
//! *relative* to that travel. A character controller can use the travel
//! as a request, then play the pose at the distance collision allowed.
//!
//! Rotations live in the model frame. That makes retargeting a matter
//! of fitting the wearer's own offsets between the pivot points. The
//! game supplies the joint order, bind frames, clip selection, and
//! meaning of the scalar tracks (for example, a paw's support weight).
//! No actor, occupation, or particular rig is required by the format.

use glam::{Quat, Vec3};

mod clip;
mod display;
pub use display::PoseQueue;
mod contact;
pub mod ragdoll;
mod transfer;
pub use transfer::{Footprint,Transfer};
pub use clip::{Clip, Motion};
pub use contact::{FootLock, TwoBone, support_plane};

/// A decoded key, or the result of blending any number of keys.
/// Translations are in metres. Rotations are unit quaternions.
#[derive(Clone, Copy, Debug)]
pub struct Pose<const JOINTS: usize, const TRACKS: usize = 0> {
    pub root: Vec3,
    pub rotations: [Quat; JOINTS],
    pub tracks: [f32; TRACKS],
}

impl<const J: usize, const T: usize> Default for Pose<J, T> {
    fn default() -> Self {
        Self {
            root: Vec3::ZERO,
            rotations: [Quat::IDENTITY; J],
            tracks: [0.; T],
        }
    }
}

/// Rotate one unit direction onto another, keeping the existing roll.
/// In a long limb even a small angle discarded by the usual parallel
/// cutoff leaves a visible seam. Split the nearly opposite case into
/// two well-conditioned turns where the half-angle formula loses bits.
#[inline]
pub fn swing(from: Vec3, to: Vec3) -> Quat {
    let half = |a: Vec3, b: Vec3, dot: f32| {
        Quat::from_vec4(a.cross(b).extend(1. + dot)).normalize()
    };
    let dot = from.dot(to);
    if dot > -0.98 {
        half(from, to, dot)
    } else {
        let midway = from.cross(to).cross(from).try_normalize()
            .unwrap_or_else(|| from.any_orthonormal_vector());
        half(midway, to, midway.dot(to)) * half(from, midway, from.dot(midway))
    }
}

/// Shortest arc normalized interpolation. Quaternions on opposite
/// sheets can denote the same orientation (especially at a loop seam).
#[inline]
fn between(from: Quat, mut to: Quat, t: f32) -> Quat {
    if from.dot(to) < 0. {
        to = -to;
    }
    (from + (to - from) * t).normalize()
}

impl<const J: usize, const T: usize> Pose<J, T> {
    /// Crossfade between phase-matched samples.
    pub fn blend(&mut self, other: &Self, amount: f32) {
        if amount <= 0. {
            return;
        }
        if amount >= 1. {
            *self = *other;
            return;
        }
        self.root = self.root.lerp(other.root, amount);
        for (a, b) in self.rotations.iter_mut().zip(&other.rotations) {
            *a = between(*a, *b, amount);
        }
        for (a, b) in self.tracks.iter_mut().zip(&other.tracks) {
            *a += (*b - *a) * amount;
        }
    }

    /// Layer an action onto selected joints, preserving the base
    /// motion's translation, other limbs and contact information.
    pub fn layer(&mut self, other: &Self, joints: &[usize], amount: f32) {
        let t = amount.clamp(0., 1.);
        for &i in joints {
            self.rotations[i] = between(self.rotations[i], other.rotations[i], t);
        }
    }

    /// Blend a linked chain (in parent-to-child order). The first
    /// rotation is in model space. Subsequent rotations blend *relative*
    /// to their parent. A raised hand can be more than half a turn from
    /// a relaxed hand even while both wrists are nearly straight.
    pub fn chain(&mut self, other: &Self, joints: &[usize], amount: f32) {
        if amount <= 0. { return; }
        if amount >= 1. {
            for &i in joints {self.rotations[i] = other.rotations[i];}
            return;
        }
        let mut a = Quat::IDENTITY;
        let mut b = Quat::IDENTITY;
        let mut parent = Quat::IDENTITY;
        for &i in joints {
            let from = self.rotations[i];
            let to = other.rotations[i];
            let local = between(a.conjugate() * from, b.conjugate() * to, amount);
            parent *= local;
            self.rotations[i] = parent;
            a = from;
            b = to;
        }
    }

    /// Fade a chain from a captured exit into a moving destination.
    /// The rotational difference is measured just once in time, at
    /// entry, so an idle shoulder crossing 180 degrees relative to the
    /// old pose cannot reverse the path halfway through a transition.
    /// Input chains and keys are model space. Decay the offset in each
    /// joint's parent frame, carrying the new motion along with it.
    pub fn fade_chain(&mut self, exit:&Self, entry:&Self, chain:&[usize], weight:f32) {
        if weight<=0. { return; }
        let (mut a,mut b,mut c)=(Quat::IDENTITY, Quat::IDENTITY, Quat::IDENTITY);
        let mut parent=Quat::IDENTITY;
        for &i in chain {
            let from=exit.rotations[i];
            let start=entry.rotations[i];
            let target=self.rotations[i];
            let delta=(a.conjugate()*from)*(b.conjugate()*start).conjugate();
            let local=between(Quat::IDENTITY,delta,weight.min(1.))*(c.conjugate()*target);
            parent=(parent*local).normalize();
            self.rotations[i]=parent;
            a=from;
            b=start;
            c=target;
        }
    }

    /// Apply a rotation relative to a reference sample in model space.
    /// A glance can ride on a turning head without dragging that head
    /// back to the orientation of the actor in the source clip. Leave
    /// root travel, contact tracks and unselected joints untouched.
    pub fn additive(&mut self, reference: &Self, sample: &Self, joints: &[usize], amount: f32) {
        let t = amount.clamp(0., 1.);
        if t == 0. {
            return;
        }
        for &i in joints {
            let delta = sample.rotations[i] * reference.rotations[i].conjugate();
            self.rotations[i] = between(Quat::IDENTITY, delta, t) * self.rotations[i];
        }
    }

    /// Propagate pivots in parent-before-child order. Offsets are in
    /// the parent's rest frame, scaled for the destination anatomy.
    pub fn pivots(&self, bones: &[Bone; J]) -> [Vec3; J] {
        let mut positions = [Vec3::ZERO; J];
        for (i, bone) in bones.iter().enumerate() {
            positions[i] = match bone.parent {
                Some(p) => {
                    debug_assert!(p < i);
                    positions[p] + self.rotations[p] * bone.offset
                }
                None => self.root + bone.offset,
            };
        }
        positions
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Bone {
    pub parent: Option<usize>,
    pub offset: Vec3,
}

/// Phase measured in cycles. Small and cheap enough for the parts of
/// a crowd outside the full skeletal update range.
#[derive(Clone, Copy, Debug, Default)]
pub struct Phase(pub f32);

impl Phase {
    /// Reconcile a stride with actual signed travel. The per-second
    /// bound keeps a teleport or a collision correction from firing
    /// many strides in one update. Returns the phase change before wrap.
    pub fn travel(&mut self, metres: f32, span: f32, dt: f32, limit: f32) -> f32 {
        if span <= 0. || dt <= 0. {
            return 0.;
        }
        let max = dt * limit.max(0.);
        let step = (metres / span).clamp(-max, max);
        self.0 = (self.0 + step).rem_euclid(1.);
        step
    }

    /// Interpolate two fixed simulation samples including a wrap.
    pub fn interpolate(self, next: Self, fraction: f32) -> Self {
        let step = (next.0 - self.0 + 0.5).rem_euclid(1.) - 0.5;
        Self((self.0 + step * fraction).rem_euclid(1.))
    }
}

#[cfg(test)]
mod tests;
