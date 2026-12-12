//! Only the nodes on the selected path affect root travel. The regular
//! pose uses the same channel interpolators and the same rest reference.
use super::{Actor, Asset, Local, Meshes};
use crate::animation::{
    root_motion::{self, Binding, Clock},
    RootDelta, RootMotion,
};
use crate::Id;
use anyhow::{ensure, Context, Result};
use glam::{Affine3A, DQuat, Mat3A, Quat};

impl Asset {
    /// Names in the active scene. Duplicate names are allowed for display
    /// but cannot unambiguously select a root joint.
    pub fn node_names(&self) -> impl Iterator<Item = &str> {
        self.order
            .iter()
            .filter_map(|&(i, _)| self.node_names[i].as_deref())
    }

    pub(super) fn bind_motion(&self, config: RootMotion) -> Result<Box<Binding>> {
        let mut named = self
            .order
            .iter()
            .filter(|(i, _)| self.node_names[*i].as_deref() == Some(config.joint.as_str()));
        let &(node, _) = named
            .next()
            .with_context(|| format!("unknown root motion node {:?}", config.joint))?;
        ensure!(
            named.next().is_none(),
            "ambiguous root motion node {:?}",
            config.joint
        );
        let mut path = Vec::new();
        let mut next = Some(node);
        for &(i, parent) in self.order.iter().rev() {
            if next == Some(i) {
                path.push(i);
                next = parent;
                if next.is_none() {
                    break;
                }
            }
        }
        path.reverse();
        let reference = self.joint_at(&path, |i| Ok(self.rest[i]))?;
        Binding::new(config, path, reference)
    }

    pub(super) fn joint_at(
        &self,
        path: &[usize],
        sample: impl Fn(usize) -> Result<Local>,
    ) -> Result<RootDelta> {
        let mut frame = Affine3A::IDENTITY;
        let mut orientation = DQuat::IDENTITY;
        for &node in path {
            let local = sample(node)?;
            let turn = match local {
                Local::Trs { rotation, .. } => rotation,
                Local::Matrix(m) => {
                    // A matrix ancestor is static. Preserve its signed
                    // scale in the position path, isolate its rotation.
                    let linear = m.matrix3;
                    let sign = linear.determinant().signum();
                    let basis = Mat3A::from_cols(
                        linear
                            .x_axis
                            .try_normalize()
                            .context("singular motion node")?
                            * sign,
                        linear
                            .y_axis
                            .try_normalize()
                            .context("singular motion node")?,
                        linear
                            .z_axis
                            .try_normalize()
                            .context("singular motion node")?,
                    );
                    ensure!(
                        (basis.determinant() - 1.).abs() < 1e-4,
                        "sheared root motion matrix"
                    );
                    Quat::from_mat3a(&basis).normalize()
                }
            };
            orientation *= turn.as_dquat();
            frame *= local.affine();
        }
        Ok(RootDelta {
            translation: frame.translation.as_dvec3(),
            rotation: orientation.normalize(),
        })
    }

    fn travel(&self, actor: &Actor, from: f64, to: f64) -> Result<RootDelta> {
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
            looping: Some(actor.looping),
        };
        root_motion::during(clock, actor.fade.as_deref(), from, to, |p, a, b| {
            if p.clip.is_empty() {
                return Ok(RootDelta::IDENTITY);
            }
            let clip = self
                .clips
                .get(p.clip)
                .context("unknown mesh animation clip")?;
            p.displacement(a, b, clip.seconds, true, |t| {
                let posed = self.joint_at(&binding.path, |i| {
                    let mut local = self.rest[i];
                    let first = clip.channels.partition_point(|c| c.node < i);
                    for ch in clip.channels[first..].iter().take_while(|c| c.node == i) {
                        ch.apply(t as f32, &mut local)?;
                    }
                    Ok(local)
                })?;
                binding.motion(posed)
            })
        })
    }
}

impl Actor {
    pub fn root_motion(&self) -> Option<&RootMotion> {
        self.motion.as_ref().map(|binding| &binding.config)
    }
}

impl Meshes {
    /// Bind a named node for extraction or restore the full authored
    /// pose with None. A failed bind keeps the previous setting.
    pub fn set_root_motion(&mut self, id: Id, config: Option<RootMotion>) -> Result<()> {
        let a = self
            .actors
            .iter_mut()
            .find(|a| a.id == id)
            .context("unknown mesh actor")?;
        let asset = self.assets.get(a.mesh).context("unknown mesh asset")?;
        a.motion = config.map(|c| asset.bind_motion(c)).transpose()?;
        Ok(())
    }

    /// Proposed local move between two game times, without changing
    /// the actor. Disabled and unbound actors contribute identity.
    pub fn root_delta(&self, id: Id, from_s: f64, to_s: f64) -> Result<RootDelta> {
        let a = self
            .actors
            .iter()
            .find(|a| a.id == id)
            .context("unknown mesh actor")?;
        self.assets
            .get(a.mesh)
            .context("unknown mesh asset")?
            .travel(a, from_s, to_s)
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
            let asset = self.assets.get(actor.mesh).context("unknown mesh asset")?;
            out.push((actor.id, asset.travel(actor, from_s, to_s)?));
        }
        Ok(())
    }
}
