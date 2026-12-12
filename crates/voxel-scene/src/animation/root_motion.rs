//! Optional root motion shared by voxel rigs and skinned GLBs.
//!
//! The game owns the actor transform. A binding removes the selected
//! motion from the displayed pose. Ask for the displacement between two
//! game times, resolve movement against the world, then update the root.
//! Sampling never advances a cursor, so render rate cannot affect travel.
use super::{playback, Animations, Compiled, Fade, Playback, Source};
use crate::{Id, WorldTransform};
use anyhow::{ensure, Context, Result};
use glam::{DQuat, DVec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MotionChannels {
    /// X and Z translation. Keep height and all turns in the skeleton.
    #[default]
    Horizontal,
    /// X and Z translation plus rotation about the actor's up axis.
    Planar,
    /// All translation. Keep the rotation in the skeleton.
    Translation,
    /// All translation and rotation. Scale always stays in the pose.
    Rigid,
}

/// A named voxel part or active GLB node. Its ancestors contribute to
/// the extracted motion, so a hip under an animated parent also works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootMotion {
    pub joint: String,
    #[serde(default)]
    pub channels: MotionChannels,
}

impl RootMotion {
    pub fn new(joint: impl Into<String>, channels: MotionChannels) -> Self {
        Self {
            joint: joint.into(),
            channels,
        }
    }
}

/// A rigid displacement in the actor's local frame at the start of the
/// interval. Translation is in metres before the actor's uniform scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RootDelta {
    pub translation: DVec3,
    pub rotation: DQuat,
}

impl Default for RootDelta {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl RootDelta {
    pub const IDENTITY: Self = Self {
        translation: DVec3::ZERO,
        rotation: DQuat::IDENTITY,
    };

    pub fn then(self, next: Self) -> Self {
        Self {
            translation: self.translation + self.rotation * next.translation,
            rotation: (self.rotation * next.rotation).normalize(),
        }
    }

    pub fn inverse(self) -> Self {
        let rotation = self.rotation.conjugate();
        Self {
            translation: rotation * -self.translation,
            rotation,
        }
    }

    /// Convert a desired move to world space. A controller can keep the
    /// returned facing and replace the proposed position after collision.
    pub fn apply(self, at: WorldTransform) -> Result<WorldTransform> {
        ensure!(
            at.rot.is_normalized() && at.scale.is_finite() && at.scale > 0.,
            "invalid actor transform"
        );
        self.checked()?;
        let rotation = at.rot.as_dquat().normalize();
        let pos = DVec3::from(at.at) + rotation * (self.translation * f64::from(at.scale));
        let turn = (rotation * self.rotation).normalize().as_quat();
        ensure!(
            pos.is_finite() && turn.is_normalized(),
            "invalid root motion"
        );
        Ok(WorldTransform {
            at: pos.to_array(),
            rot: turn,
            scale: at.scale,
        })
    }

    fn checked(self) -> Result<Self> {
        ensure!(
            self.translation.is_finite() && self.rotation.is_normalized(),
            "invalid root displacement"
        );
        Ok(self)
    }

    fn mix(self, other: Self, amount: f64) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, amount),
            rotation: self.rotation.slerp(other.rotation, amount).normalize(),
        }
    }

    // Repeating a turning stride moves along an arc. Exponentiation
    // keeps seeking independent of the number of crossed loops.
    fn repeated(self, count: i64) -> Self {
        let mut out = Self::IDENTITY;
        let mut step = if count < 0 { self.inverse() } else { self };
        let mut n = count.unsigned_abs();
        while n > 0 {
            if n & 1 == 1 {
                out = out.then(step);
            }
            n >>= 1;
            if n > 0 {
                step = step.then(step);
            }
        }
        out
    }
}

pub(crate) struct Binding {
    pub config: RootMotion,
    pub path: Box<[usize]>,
    reference: RootDelta,
}

impl Binding {
    pub fn new(config: RootMotion, path: Vec<usize>, reference: RootDelta) -> Result<Box<Self>> {
        ensure!(!config.joint.is_empty(), "empty root joint name");
        Ok(Box::new(Self {
            config,
            path: path.into_boxed_slice(),
            reference: reference.checked()?,
        }))
    }

    /// Project around the rest joint, keeping any authored hip height
    /// and pivot. For Planar, extract the twist about +Y from the turn
    /// relative to rest. A pure upside-down swing contributes no twist.
    pub fn motion(&self, posed: RootDelta) -> Result<RootDelta> {
        use MotionChannels::*;
        let turn = posed.rotation * self.reference.rotation.conjugate();
        let rotation = match self.config.channels {
            Horizontal | Translation => DQuat::IDENTITY,
            Planar if turn.y * turn.y + turn.w * turn.w > 1e-20 => {
                DQuat::from_xyzw(0., turn.y, 0., turn.w).normalize()
            }
            Planar => DQuat::IDENTITY,
            Rigid => turn.normalize(),
        };
        let mut translation = posed.translation - rotation * self.reference.translation;
        if matches!(self.config.channels, Horizontal | Planar) {
            translation.y = 0.;
        }
        RootDelta {
            translation,
            rotation,
        }
        .checked()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Clock<'a> {
    pub clip: &'a str,
    pub phase_s: f64,
    pub speed: f64,
    pub looping: Option<bool>,
}

impl<'a> From<&'a Playback> for Clock<'a> {
    fn from(p: &'a Playback) -> Self {
        Self {
            clip: &p.clip,
            phase_s: p.phase_s,
            speed: p.speed,
            looping: p.looping,
        }
    }
}

impl Clock<'_> {
    /// Closed-interval sampling includes the end key of a looping clip.
    /// Only the difference of the two cycle numbers matters. This avoids
    /// subtracting huge absolute positions to recover a small tick.
    pub fn displacement(
        self,
        from: f64,
        to: f64,
        duration: f64,
        default_looping: bool,
        sample: impl Fn(f64) -> Result<RootDelta>,
    ) -> Result<RootDelta> {
        let a = playback::time(self.phase_s, self.speed, from)?;
        let b = playback::time(self.phase_s, self.speed, to)?;
        if a == b || duration == 0. {
            return Ok(RootDelta::IDENTITY);
        }
        let (a, b, cycles) = if self.looping.unwrap_or(default_looping) {
            let first = a.div_euclid(duration);
            let last = b.div_euclid(duration);
            let count = last - first;
            ensure!(
                [first, last, count]
                    .iter()
                    .all(|v| v.abs() <= (1u64 << 52) as f64),
                "root interval spans too many loops"
            );
            (a.rem_euclid(duration), b.rem_euclid(duration), count as i64)
        } else {
            (a.clamp(0., duration), b.clamp(0., duration), 0)
        };
        if a == b && cycles == 0 {
            return Ok(RootDelta::IDENTITY);
        }
        let advance = if cycles == 0 {
            RootDelta::IDENTITY
        } else {
            let cycle = sample(duration)?.then(sample(0.)?.inverse());
            cycle.repeated(cycles)
        };
        sample(a)?
            .inverse()
            .then(advance)
            .then(sample(b)?)
            .checked()
    }
}

/// Blend distances travelled since the transition began, so a difference
/// between the two clips' starting offsets cannot teleport an actor.
/// The mean weight of a linear ramp up to w is w/2. This is exact for
/// constant linear velocities and interpolates cumulative motion for
/// curved tracks. Taking the difference of two such samples also makes
/// the result independent of how the caller partitions the interval.
pub(crate) fn during<T>(
    target: Clock<'_>,
    fade: Option<&Fade<T>>,
    from: f64,
    to: f64,
    delta: impl Fn(Clock<'_>, f64, f64) -> Result<RootDelta>,
) -> Result<RootDelta> {
    let Some(fade) = fade.filter(|f| from.min(to) < f.start_s + f.duration_s) else {
        return delta(target, from, to);
    };
    let start = fade.start_s;
    let end = start + fade.duration_s;
    let at = |seconds: f64| -> Result<RootDelta> {
        let t = seconds.min(end);
        let old = match &fade.source {
            Source::Frozen(_) => RootDelta::IDENTITY,
            Source::Clip(play) => delta(play.into(), start, t)?,
        };
        if t <= start {
            return Ok(old);
        }
        let target_move = delta(target, start, t)?;
        let blended = old.mix(target_move, 0.5 * ((t - start) / fade.duration_s).min(1.));
        if seconds <= end {
            return Ok(blended);
        }
        Ok(blended.then(delta(target, end, seconds)?))
    };
    at(from)?.inverse().then(at(to)?).checked()
}

impl crate::Part for RootMotion {
    const NAME: &'static str = "RootMotion";
}

impl Compiled {
    // Only sample joints on the path to the chosen part. This stays
    // independent of model size, mesh palette, and grounding work.
    pub(super) fn joint_at(
        &self,
        path: &[usize],
        sample: impl Fn(usize) -> super::Local,
    ) -> RootDelta {
        path.iter().fold(RootDelta::IDENTITY, |parent, &i| {
            let b = &self.bones[i];
            let (offset, rot) = sample(i);
            parent.then(RootDelta {
                translation: b.at + offset,
                rotation: b.rot * rot,
            })
        })
    }

    pub(super) fn bind_motion(&self, config: RootMotion) -> Result<Box<Binding>> {
        let mut path = Vec::new();
        let mut next = Some(
            self.bones
                .iter()
                .position(|b| b.name == config.joint)
                .with_context(|| format!("unknown root motion part {:?}", config.joint))?,
        );
        while let Some(i) = next {
            path.push(i);
            next = self.bones[i].parent;
        }
        path.reverse();
        let reference = self.joint_at(&path, |_| (DVec3::ZERO, DQuat::IDENTITY));
        Binding::new(config, path, reference)
    }

    fn travel(&self, actor: &super::Actor, from: f64, to: f64) -> Result<RootDelta> {
        ensure!(
            from.is_finite() && to.is_finite(),
            "invalid root motion interval"
        );
        let Some(binding) = actor.motion.as_ref().filter(|_| actor.enabled) else {
            return Ok(RootDelta::IDENTITY);
        };
        let clock = Clock {
            clip: &actor.clip,
            speed: actor.speed,
            phase_s: actor.phase_s,
            looping: actor.looping,
        };
        during(clock, actor.fade.as_deref(), from, to, |p, a, b| {
            let clip = self
                .clips
                .get(p.clip)
                .context("unknown voxel animation clip")?;
            p.displacement(a, b, clip.duration, clip.looping, |t| {
                binding.motion(self.joint_at(&binding.path, |i| clip.sample(i, t, false)))
            })
        })
    }
}

impl super::Actor {
    pub fn root_motion(&self) -> Option<&RootMotion> {
        self.motion.as_ref().map(|binding| &binding.config)
    }
}

impl Animations {
    /// Change extraction in game code. None restores the full animated
    /// pose. An invalid binding leaves the previous setting intact.
    pub fn set_root_motion(&mut self, id: Id, config: Option<RootMotion>) -> Result<()> {
        let actor = self
            .actors
            .iter_mut()
            .find(|a| a.id == id)
            .context("unknown voxel actor")?;
        let rig = self.rigs.get(actor.rig).context("unknown voxel rig")?;
        actor.motion = config.map(|c| rig.bind_motion(c)).transpose()?;
        Ok(())
    }

    /// A proposed rigid move for this actor. Disabled and unbound actors
    /// contribute identity. Use game time, including both tick endpoints.
    pub fn root_delta(&self, id: Id, from_s: f64, to_s: f64) -> Result<RootDelta> {
        let actor = self
            .actors
            .iter()
            .find(|a| a.id == id)
            .context("unknown voxel actor")?;
        self.rigs
            .get(actor.rig)
            .context("unknown voxel rig")?
            .travel(actor, from_s, to_s)
    }

    /// One pass over the active, bound actors, reusing the caller's storage.
    pub fn root_deltas(
        &self,
        from_s: f64,
        to_s: f64,
        out: &mut Vec<(Id, RootDelta)>,
    ) -> Result<()> {
        ensure!(
            from_s.is_finite() && to_s.is_finite(),
            "invalid root motion interval"
        );
        out.clear();
        for actor in self
            .actors
            .iter()
            .filter(|a| a.enabled && a.motion.is_some())
        {
            let rig = self.rigs.get(actor.rig).context("unknown voxel rig")?;
            out.push((actor.id, rig.travel(actor, from_s, to_s)?));
        }
        Ok(())
    }
}
