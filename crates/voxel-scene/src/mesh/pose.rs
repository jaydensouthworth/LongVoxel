use super::{Actor, Asset, Meshes};
use crate::animation::playback::{self, Fade, Playback, Source};
use crate::{Bounds, Id};
use anyhow::{ensure, Context, Result};
use glam::{Affine3A, DVec3, Quat, Vec3, Vec4};
use gltf::animation::{Interpolation, Property};
use voxel_engine::mesh::{Batch, Frame, Joint};

#[derive(Clone, Copy)]
pub(super) enum Local {
    Matrix(Affine3A),
    Trs {
        translation: Vec3,
        rotation: Quat,
        scale: Vec3,
    },
}
impl Local {
    fn mix(self, to: Local, amount: f32) -> Local {
        if amount <= 0. {
            return self;
        }
        if amount >= 1. {
            return to;
        }
        match (self, to) {
            (
                Local::Trs {
                    translation,
                    rotation,
                    scale,
                },
                Local::Trs {
                    translation: t,
                    rotation: r,
                    scale: s,
                },
            ) => Local::Trs {
                translation: translation.lerp(t, amount),
                rotation: rotation.slerp(r, amount),
                scale: scale.lerp(s, amount),
            },
            // A matrix node cannot have animation channels and both
            // clips start from the very same rest matrix.
            _ => self,
        }
    }

    pub(super) fn affine(self) -> Affine3A {
        match self {
            Local::Matrix(a) => a,
            Local::Trs {
                translation,
                rotation,
                scale,
            } => Affine3A::from_scale_rotation_translation(scale, rotation, translation),
        }
    }
}

pub(super) struct Clip {
    pub seconds: f64,
    pub channels: Vec<Channel>,
    pub events: crate::animation::events::Track,
}
pub(super) struct Channel {
    pub node: usize,
    pub property: Property,
    pub interpolation: Interpolation,
    pub times: Vec<f32>,
    pub values: Vec<Vec4>,
}

fn quat(value: Vec4) -> Quat {
    Quat::from_array(value.to_array())
}

impl Channel {
    fn value(&self, key: usize) -> Vec4 {
        let i = if self.interpolation == Interpolation::CubicSpline {
            3 * key + 1
        } else {
            key
        };
        self.values[i]
    }

    fn sample(&self, time: f32) -> Vec4 {
        let next = self.times.partition_point(|&t| t <= time);
        if next == 0 {
            return self.value(0);
        }
        let left = next - 1;
        let a = self.value(left);
        if next == self.times.len() || self.interpolation == Interpolation::Step {
            return a;
        }
        let b = self.value(next);
        let span = self.times[next] - self.times[left];
        let t = (time - self.times[left]) / span;
        if self.interpolation == Interpolation::CubicSpline {
            // glTF 2.0, "Cubic Spline Interpolation". The two stored
            // tangents are derivatives per second, including on rotations.
            let v0 = self.values[3 * left + 2] * span;
            let v1 = self.values[3 * next] * span;
            let t2 = t * t;
            let t3 = t * t2;
            a * (2. * t3 - 3. * t2 + 1.)
                + v0 * (t3 - 2. * t2 + t)
                + b * (3. * t2 - 2. * t3)
                + v1 * (t3 - t2)
        } else if self.property == Property::Rotation {
            Vec4::from_array(quat(a).slerp(quat(b), t).to_array())
        } else {
            a.lerp(b, t)
        }
    }

    pub(super) fn apply(&self, time: f32, local: &mut Local) -> Result<()> {
        let v = self.sample(time);
        let Local::Trs {
            translation,
            rotation,
            scale,
        } = local
        else {
            anyhow::bail!("cannot animate a matrix node");
        };
        match self.property {
            Property::Translation => *translation = v.truncate(),
            Property::Scale => *scale = v.truncate(),
            Property::Rotation => {
                *rotation = quat(v.try_normalize().context("invalid sampled rotation")?)
            }
            Property::MorphTargetWeights => anyhow::bail!("morph targets are unsupported"),
        }
        Ok(())
    }
}

pub(super) struct Instance {
    pub id: Id,
    pub mesh: usize,
    pub first: usize,
    pub bounds: Bounds,
}

/// Reuse across frames. Bounds and ray picks use the very palette sent
/// to the renderer, including interpolated joints and nonuniform scales.
#[derive(Default)]
pub struct Poses {
    pub(super) eye: DVec3,
    pub(super) frame: Frame,
    pub(super) instances: Vec<Instance>,
    locals: Vec<Local>,
    outgoing: Vec<Local>,
    world: Vec<Affine3A>,
}

impl Poses {
    pub fn frame(&self) -> &Frame {
        &self.frame
    }
    pub fn bounds(&self, id: Id) -> Option<Bounds> {
        self.instances.iter().find(|i| i.id == id).map(|i| i.bounds)
    }
    /// Iterate the whole pose in one pass, in absolute metres.
    pub fn actor_bounds(&self) -> impl ExactSizeIterator<Item = (Id, Bounds)> + '_ {
        self.instances.iter().map(|i| (i.id, i.bounds))
    }
    pub fn clear(&mut self) {
        self.frame.shadow = None;
        self.frame.joints.clear();
        self.frame.batches.clear();
        self.instances.clear();
    }
}

impl Asset {
    fn sample(&self, name: &str, t: f64, looping: bool, locals: &mut Vec<Local>) -> Result<()> {
        locals.clone_from(&self.rest);
        if !name.is_empty() {
            let clip = self
                .clips
                .get(name)
                .with_context(|| format!("unknown mesh clip {name:?}"))?;
            let t = if looping && clip.seconds > 0. {
                t.rem_euclid(clip.seconds)
            } else {
                t.clamp(0., clip.seconds)
            };
            for channel in &clip.channels {
                channel.apply(t as f32, &mut locals[channel.node])?;
            }
        }
        Ok(())
    }

    fn locals(
        &self,
        actor: &Actor,
        seconds: f64,
        locals: &mut Vec<Local>,
        outgoing: &mut Vec<Local>,
    ) -> Result<()> {
        let t = playback::time(actor.phase_s, actor.speed, seconds)?;
        self.sample(&actor.clip, t, actor.looping, locals)?;
        if let Some((from, weight)) = actor.fade.as_ref().and_then(|f| f.active(seconds)) {
            let source = match from {
                Source::Clip(p) => {
                    let time = playback::time(p.phase_s, p.speed, seconds)?;
                    self.sample(&p.clip, time, p.looping.unwrap_or(true), outgoing)?;
                    outgoing.as_slice()
                }
                Source::Frozen(pose) => pose.as_ref(),
            };
            for (target, prev) in locals.iter_mut().zip(source) {
                *target = prev.mix(*target, weight as f32);
            }
        }
        Ok(())
    }

    fn pose(
        &self,
        actor: &Actor,
        seconds: f64,
        poses: &mut Poses,
        preview: Option<crate::animation::ClipPreview<'_>>,
    ) -> Result<Bounds> {
        let transform = actor.root;
        let delta = (DVec3::from(transform.at) - poses.eye).as_vec3();
        ensure!(
            delta.is_finite() && transform.scale.is_finite() && transform.rot.is_normalized(),
            "invalid mesh actor transform"
        );
        let mut root = Affine3A::from_scale_rotation_translation(
            Vec3::splat(transform.scale),
            transform.rot,
            delta,
        );
        if let Some(p) = preview {
            ensure!(p.time_s.is_finite(), "invalid preview time");
            self.sample(p.clip, p.time_s, false, &mut poses.locals)?;
        } else {
            self.locals(actor, seconds, &mut poses.locals, &mut poses.outgoing)?;
        }
        if let Some(binding) = &actor.motion {
            let posed = self.joint_at(&binding.path, |i| Ok(poses.locals[i]))?;
            let remove = binding.motion(posed)?.inverse();
            root *= Affine3A::from_rotation_translation(
                remove.rotation.as_quat(),
                remove.translation.as_vec3(),
            );
        }
        poses.world.resize(self.rest.len(), Affine3A::IDENTITY);
        for &(node, parent) in &self.order {
            let base = parent.map_or(root, |i| poses.world[i]);
            poses.world[node] = base * poses.locals[node].affine();
        }
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for binding in &self.bindings {
            let m = poses.world[binding.node] * binding.inverse_bind;
            ensure!(m.is_finite(), "nonfinite skin matrix");
            poses.frame.joints.push(Joint::from(m));
            if binding.low.x > binding.high.x {
                continue;
            }
            // A vertex is a convex combination of up to four transformed
            // points. The union of the transformed joint boxes encloses
            // the blend even when its triangle crosses a joint.
            let c = m.transform_point3((binding.low + binding.high) * 0.5);
            let r = m.matrix3.abs() * ((binding.high - binding.low) * 0.5);
            lo = lo.min(c - r);
            hi = hi.max(c + r);
        }
        ensure!(lo.is_finite() && hi.is_finite(), "invalid skin bounds");
        let pad = (lo.abs().max(hi.abs()) + Vec3::ONE) * (8. * f32::EPSILON);
        Ok(Bounds {
            lo: (poses.eye + (lo - pad).as_dvec3()).to_array(),
            hi: (poses.eye + (hi + pad).as_dvec3()).to_array(),
        })
    }
}

impl Meshes {
    /// Blend the actor's node transforms before composing parent
    /// transforms and producing the shared skinning and picking palette.
    /// A zero duration switches immediately. An empty clip means rest.
    pub fn crossfade(
        &mut self,
        id: Id,
        next: Playback,
        start_s: f64,
        duration_s: f64,
    ) -> Result<()> {
        let next = next.aligned(start_s, duration_s)?;
        let a = self
            .actors
            .iter_mut()
            .find(|a| a.id == id)
            .context("unknown mesh actor")?;
        let asset = &self.assets[a.mesh];
        ensure!(
            next.clip.is_empty() || asset.clips.contains_key(&next.clip),
            "unknown mesh clip {:?}",
            next.clip
        );
        let fade = if duration_s > 0. {
            let source = if a.fade.as_ref().is_some_and(|f| f.active(start_s).is_some()) {
                let mut frozen = Vec::new();
                asset.locals(a, start_s, &mut frozen, &mut Vec::new())?;
                Source::Frozen(frozen.into_boxed_slice())
            } else {
                ensure!(
                    a.clip.is_empty() || asset.clips.contains_key(&a.clip),
                    "unknown mesh clip {:?}",
                    a.clip
                );
                playback::time(a.phase_s, a.speed, start_s)?;
                playback::time(a.phase_s, a.speed, start_s + duration_s)?;
                Source::Clip(Playback {
                    clip: a.clip.clone(),
                    phase_s: a.phase_s,
                    speed: a.speed,
                    looping: Some(a.looping),
                })
            };
            Some(Box::new(Fade {
                start_s,
                duration_s,
                source,
            }))
        } else {
            None
        };
        a.clip = next.clip;
        a.phase_s = next.phase_s;
        a.speed = next.speed;
        a.looping = next.looping.unwrap_or(true);
        a.started_s = Some(start_s);
        a.fade = fade;
        Ok(())
    }

    /// Evaluate all enabled actors. The eye must be the same world-space
    /// position as the camera used to render this frame.
    pub fn pose(&self, seconds: f64, eye: DVec3, poses: &mut Poses) -> Result<()> {
        self.pose_with_preview(seconds, eye, poses, None)
    }

    /// Sample exactly one actor at a clip-local time. The last key is
    /// reachable even if the actor normally loops.
    pub fn pose_with_preview(
        &self,
        seconds: f64,
        eye: DVec3,
        poses: &mut Poses,
        preview: Option<crate::animation::ClipPreview<'_>>,
    ) -> Result<()> {
        poses.clear();
        ensure!(
            seconds.is_finite() && eye.is_finite(),
            "invalid mesh camera or time"
        );
        poses.eye = eye;
        let mut near: Option<Bounds> = None;
        for a in &self.actors {
            if !a.enabled {
                continue;
            }
            let first = poses.frame.joints.len();
            let override_clip =
                preview.filter(|p| p.kind == crate::animation::ActorKind::Mesh && p.entity == a.id);
            let bounds = self.assets[a.mesh].pose(a, seconds, poses, override_clip)?;
            // Distant actors cannot expand a near character's shadow map
            // to the size of an entire planet. Clip very large props too.
            let lo = DVec3::from(bounds.lo).max(eye - DVec3::splat(48.));
            let hi = DVec3::from(bounds.hi).min(eye + DVec3::splat(48.));
            if lo.cmple(hi).all() {
                let b = Bounds {
                    lo: lo.into(),
                    hi: hi.into(),
                };
                near = Some(near.map_or(b, |old| old.with(b)));
            }
            poses.instances.push(Instance {
                id: a.id,
                mesh: a.mesh,
                first,
                bounds,
            });
            let batches = &mut poses.frame.batches;
            if let Some(batch) = batches.last_mut().filter(|b| b.mesh == a.mesh) {
                batch.count += 1;
            } else {
                batches.push(Batch {
                    mesh: a.mesh,
                    first_joint: u32::try_from(first)?,
                    count: 1,
                });
            }
        }
        if let Some(b) = near {
            let (lo, hi) = (DVec3::from(b.lo), DVec3::from(b.hi));
            // Snap projection changes in world space. Camera motion alone
            // leaves sampling at a stationary caster unchanged.
            let radius = 2f64.powf(((hi - lo).length() * 0.625).max(1.).log2().ceil());
            let step = radius / 8.;
            let center = ((lo + hi) * (0.5 / step)).round() * step;
            poses.frame.shadow = Some(voxel_engine::mesh::ShadowVolume {
                center: (center - eye).as_vec3().to_array(),
                radius: radius as f32,
            });
        }
        Ok(())
    }
}
