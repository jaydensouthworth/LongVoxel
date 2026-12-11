//! Mirror authored simulation parts by stable ID when a scene changes.
//! A batch is validated before it leaves the scene thread. Only data changed
//! since the last accepted batch is sent, so playing bodies keep their state.

mod adapter;
mod parts;
pub(crate) use adapter::Adapter;
pub use parts::*;

use crate::{Fields, Id, Part, Registry, Scene, Stage, WorldTransform};
use anyhow::{ensure, Context, Result};
use glam::{DVec3, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use voxel_ecs::ecs::{Bundle, Entity, World};
use voxel_sim::app::{Sim, StepSet, Time};
use voxel_sim::data::BodyLibrary;
use voxel_sim::gas::GasKinds;
use voxel_sim::joints::Joint as Constraint;
use voxel_sim::physics::{BodyBundle, Pose, PrevPose, RigidBody, Sleep, Velocity};
use voxel_sim::sheet::Sheeted;
use voxel_sim::soft::SoftBody;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    Body,
    Soft,
    Spring,
    Gas,
    Joint,
    Custom(&'static str),
}

#[derive(Clone, PartialEq)]
enum Spec {
    Body(u32, WorldTransform, Motion),
    Soft(Soft, WorldTransform),
    Spring([f64; 3], f32),
    Gas(Emission),
    Joint(Joint, Id, Option<Id>),
    Custom(&'static str, Fields, WorldTransform),
}

#[derive(Clone, Copy, PartialEq)]
struct Emission {
    kind: u32,
    at: [f64; 3],
    m3_s: f32,
    radius_m: f32,
    heat: f32,
}

type Rows = BTreeMap<(Slot, Id), Spec>;

/// Retained on the scene thread. Synchronize on scene changes.
pub struct Mirror {
    rows: Rows,
    library: BodyLibrary,
    gases: GasKinds,
    sheets: bool,
    soft: bool,
    adapters: BTreeMap<&'static str, Arc<Adapter>>,
}

impl Mirror {
    /// Install the initial authored state before a world is handed to a worker.
    pub fn install(scene: &Scene, sim: &mut Sim) -> Result<Self> {
        Self::install_stage(scene.stage(), scene.registry(), sim)
    }

    /// Prepare a simulation for a prospective composed stage, before the scene swaps it in.
    pub fn install_stage(stage: &Stage, reg: &Registry, sim: &mut Sim) -> Result<Self> {
        let world = &mut sim.world;
        let mut this = Self {
            rows: Rows::new(),
            library: world
                .has_resource::<BodyLibrary>()
                .then(|| world.resource::<BodyLibrary>().clone())
                .unwrap_or_default(),
            gases: world.has_resource::<GasKinds>().then(|| world.resource::<GasKinds>().clone()).unwrap_or_default(),
            sheets: world.has_resource::<Sheeted>(),
            soft: world.try_read::<SoftBody>().is_some(),
            adapters: reg.sim_parts.clone(),
        };
        let commands = this.sync_stage(stage)?;
        if !this.gases.names.is_empty() && !sim.world.has_resource::<Vec<Emission>>() {
            sim.world.register::<Emission>();
            sim.world.insert_resource(Vec::<Emission>::new());
            sim.on_step(StepSet::Control, emit);
        }
        for command in commands {
            command.apply(&mut sim.world);
        }
        Ok(this)
    }

    /// Validate a prospective scene edit against the running simulation.
    pub fn validate(&self, stage: &Stage) -> Result<()> {
        self.read(stage).map(drop)
    }

    pub fn sync(&mut self, scene: &Scene) -> Result<Vec<SimCmd>> {
        self.sync_stage(scene.stage())
    }

    pub fn sync_stage(&mut self, stage: &Stage) -> Result<Vec<SimCmd>> {
        let next = self.read(stage)?;
        let mut commands = Vec::new();
        let mut orphaned = BTreeSet::new();
        for &(slot, id) in self.rows.keys() {
            if !next.contains_key(&(slot, id)) {
                let unset = match slot {
                    Slot::Custom(name) => Op::RemoveCustom(self.adapters[name].remove),
                    _ => Op::Unset(slot),
                };
                commands.push(SimCmd(id, unset));
                orphaned.insert(id);
            }
        }
        for (&key, spec) in &next {
            let (_, id) = key;
            orphaned.remove(&id);
            if self.rows.get(&key) == Some(spec) {
                continue;
            }
            // Parts iterate in dependency order; joints resolve after both bodies.
            let op = match spec {
                Spec::Body(model, at, motion) => {
                    let (geometry_changed, moved, motion_changed) = match self.rows.get(&key) {
                        Some(Spec::Body(old_model, old_at, old_motion)) => {
                            (old_model != model, old_at != at, old_motion != motion)
                        }
                        _ => (true, true, true),
                    };
                    let mut body =
                        BodyBundle::new(self.library.models[*model as usize].clone(), *model, at.at.into(), at.rot)
                            .with_velocity(motion.vel.into(), motion.spin.into());
                    body.sleep.asleep = motion.asleep;
                    Op::Body { body: Box::new(body), geometry_changed, moved, motion_changed }
                }
                Spec::Soft(soft, at) => Op::Soft(Box::new(self.make_soft(soft, *at))),
                Spec::Spring(at, rate) => Op::Spring(*at, *rate),
                Spec::Gas(source) => Op::Gas(*source),
                Spec::Joint(part, a, b) => Op::Joint { part: part.clone(), a: *a, b: *b, wake: !self.rows.is_empty() },
                Spec::Custom(name, fields, at) => Op::Custom((self.adapters[name].prepare)(fields, *at)?),
            };
            commands.push(SimCmd(id, op));
        }
        commands.extend(orphaned.into_iter().map(|id| SimCmd(id, Op::Remove)));
        self.rows = next;
        Ok(commands)
    }

    fn read(&self, stage: &Stage) -> Result<Rows> {
        let mut rows = Rows::new();
        let mut joints = Vec::new();
        for (i, record) in stage.entities.iter().enumerate() {
            if !stage.in_use(i) {
                continue;
            }
            let (id, at) = (stage.id(i), stage.placed(i));
            let has_sim_part = record.parts.iter().any(|(kind, _)| {
                matches!(kind, Body::NAME | Soft::NAME | Joint::NAME | Spring::NAME | GasSource::NAME | Motion::NAME)
                    || self.adapters.contains_key(kind)
            });
            if !has_sim_part {
                continue;
            }
            ensure!(
                at.at.iter().all(|x| x.is_finite()) && at.rot.is_finite() && at.scale.is_finite(),
                "the entity {:?} has a non-finite world transform",
                record.id.0
            );
            let part = |what: &str| format!("the entity \"{}\", its {what}", record.id);
            for (kind, fields) in record.parts.iter() {
                if let Some((&name, adapter)) = self.adapters.get_key_value(kind) {
                    (adapter.check)(fields).with_context(|| part(name))?;
                    rows.insert((Slot::Custom(name), id), Spec::Custom(name, fields.clone(), at));
                }
            }
            if let Some(body) = stage.part::<Body>(record)? {
                let model = *self
                    .library
                    .by_name
                    .get(&body.kind)
                    .with_context(|| format!("{} names the unavailable body {:?}", part("Body"), body.kind))?;
                ensure!(at.scale == 1.0, "{}: rigid models have fixed voxel size", part("Body"));
                let motion = stage.part::<Motion>(record)?.unwrap_or_default();
                ensure!(finite(&motion.vel) && finite(&motion.spin), "{}: velocities must be finite", part("Motion"));
                rows.insert((Slot::Body, id), Spec::Body(model, at, motion));
            } else {
                ensure!(record.parts.get(Motion::NAME).is_none(), "{} requires a Body", part("Motion"));
            }
            if let Some(soft) = stage.part::<Soft>(record)? {
                ensure!(
                    self.soft && self.library.soft.contains_key(&soft.kind),
                    "{} names the unavailable soft kind {:?}",
                    part("Soft"),
                    soft.kind
                );
                ensure!(at.scale == 1.0, "{}: soft pieces have fixed voxel size", part("Soft"));
                check_soft(&soft).with_context(|| part("Soft"))?;
                rows.insert((Slot::Soft, id), Spec::Soft(soft, at));
            }
            if let Some(spring) = stage.part::<Spring>(record)? {
                ensure!(
                    self.sheets && spring.m3_s.is_finite() && spring.m3_s >= 0.0,
                    "{} requires sheets and a non-negative finite flow rate",
                    part("Spring")
                );
                rows.insert((Slot::Spring, id), Spec::Spring(at.at, spring.m3_s));
            }
            if let Some(gas) = stage.part::<GasSource>(record)? {
                let kind = self
                    .gases
                    .named(&gas.gas)
                    .with_context(|| format!("{} names the unavailable gas {:?}", part("GasSource"), gas.gas))?;
                ensure!(
                    finite(&[gas.m3_s, gas.radius_m])
                        && (0.0..=1.0).contains(&gas.heat)
                        && gas.m3_s >= 0.0
                        && gas.radius_m > 0.0,
                    "{}: invalid emission parameters",
                    part("GasSource")
                );
                rows.insert(
                    (Slot::Gas, id),
                    Spec::Gas(Emission { kind, at: at.at, m3_s: gas.m3_s, radius_m: gas.radius_m, heat: gas.heat }),
                );
            }
            if let Some(joint) = stage.part::<Joint>(record)? {
                check_joint(&joint).with_context(|| part("Joint"))?;
                joints.push((id, joint));
            }
        }
        for (id, joint) in joints {
            let a = joint.a.id()?;
            let b = joint.b.as_ref().map(|b| b.id()).transpose()?;
            ensure!(b != Some(a), "joint {}: endpoints must be different bodies", joint.a);
            // An authored endpoint may be off, or in a place that has been unloaded.
            // The constraint comes back when both of its bodies do.
            if rows.contains_key(&(Slot::Body, a)) && b.is_none_or(|b| rows.contains_key(&(Slot::Body, b))) {
                rows.insert((Slot::Joint, id), Spec::Joint(joint, a, b));
            }
        }
        Ok(rows)
    }

    fn make_soft(&self, part: &Soft, at: WorldTransform) -> SoftBody {
        let mut body = match &part.make {
            Make::Cloth { tiles: [x, z], held } => {
                let pins: BTreeSet<_> = held.iter().copied().collect();
                self.library
                    .cloth(&part.kind, DVec3::ZERO, Vec3::X, Vec3::Z, (*x, *z), |i, j| pins.contains(&[i, j]))
                    .unwrap()
            }
            Make::Lump { blocks } => self.library.lump(&part.kind, DVec3::ZERO, *blocks).unwrap(),
        };
        let origin = DVec3::from(at.at);
        body.place_points(|i, p| {
            part.points.get(i).map_or_else(|| origin + at.rot.as_dquat() * p, |&saved| saved.into())
        });
        body
    }
}

fn finite(xs: &[f32]) -> bool {
    xs.iter().all(|x| x.is_finite())
}

fn check_joint(j: &Joint) -> Result<()> {
    ensure!(
        finite(&j.on_a)
            && j.on_b.iter().all(|x| x.is_finite())
            && finite(&j.axis)
            && j.breaks_at.is_finite()
            && j.breaks_at >= 0.0,
        "invalid joint anchor, axis or breaking force"
    );
    ensure!(j.limits.is_none_or(|(lo, hi)| finite(&[lo, hi]) && lo <= hi), "invalid angular limits");
    ensure!(j.motor.is_none_or(|(speed, torque)| finite(&[speed, torque]) && torque >= 0.0), "invalid hinge motor");
    let valid = match j.kind {
        Link::Rope(n) | Link::Rod(n) => n.is_finite() && n >= 0.0,
        Link::Spring { length, stiffness, damping } => {
            [length, stiffness, damping].iter().all(|x| x.is_finite() && *x >= 0.0)
        }
        _ => true,
    };
    ensure!(valid, "invalid joint length, stiffness or damping");
    Ok(())
}

fn check_soft(soft: &Soft) -> Result<()> {
    let dims = match &soft.make {
        Make::Cloth { tiles, held } => {
            ensure!(held.iter().all(|[x, z]| *x <= tiles[0] && *z <= tiles[1]), "held cloth point is outside the grid");
            tiles.as_slice()
        }
        Make::Lump { blocks } => blocks.as_slice(),
    };
    // The soft extractor reserves eleven bits of the render slot for a piece.
    let pieces = dims.iter().try_fold(1usize, |n, &v| n.checked_mul(v));
    ensure!(pieces.is_some_and(|v| (1..=2048).contains(&v)), "a soft body must contain 1 through 2048 pieces");
    let vertices: usize = dims.iter().map(|n| n + 1).product();
    ensure!(soft.points.is_empty() || soft.points.len() == vertices, "expected {vertices} saved points");
    ensure!(soft.points.iter().flatten().all(|x| x.is_finite()), "a saved point is not finite");
    Ok(())
}

/// One validated operation for the simulation thread. Apply in batch order.
pub struct SimCmd(Id, Op);

enum Op {
    Body { body: Box<BodyBundle>, geometry_changed: bool, moved: bool, motion_changed: bool },
    Soft(Box<SoftBody>),
    Spring([f64; 3], f32),
    Gas(Emission),
    Joint { part: Joint, a: Id, b: Option<Id>, wake: bool },
    Unset(Slot),
    Custom(Box<dyn adapter::Update>),
    RemoveCustom(fn(&mut World, Id)),
    Remove,
}

fn wake_endpoints(world: &World, joint: &Constraint) {
    for e in std::iter::once(joint.a).chain(joint.b) {
        if let Some(mut state) = world.get_mut::<Sleep>(e) {
            *state = Sleep { wet: state.wet, ..Sleep::default() };
        }
    }
}

impl SimCmd {
    pub fn apply(self, world: &mut World) {
        let Self(id, op) = self;
        if let Op::Unset(slot) = op {
            if let Some(e) = world.by_id(id) {
                match slot {
                    Slot::Body => {
                        world.remove::<RigidBody>(e);
                        world.remove::<voxel_sim::physics::Soak>(e);
                        world.remove::<Pose>(e);
                        world.remove::<PrevPose>(e);
                        world.remove::<Velocity>(e);
                        world.remove::<Sleep>(e);
                    }
                    Slot::Soft => {
                        world.remove::<SoftBody>(e);
                    }
                    Slot::Gas => {
                        world.remove::<Emission>(e);
                    }
                    Slot::Joint => {
                        if let Some(old) = world.remove::<Constraint>(e) {
                            wake_endpoints(world, &old);
                        }
                    }
                    Slot::Spring => {}
                    Slot::Custom(_) => unreachable!("plugin removals carry their adapter"),
                }
            }
            if slot == Slot::Spring {
                world.resource_mut::<Sheeted>().scene_spring(id, None);
            }
            return;
        }
        if let Op::RemoveCustom(remove) = op {
            if world.by_id(id).is_some() {
                remove(world, id);
            }
            return;
        }
        if let Op::Remove = op {
            if let Some(e) = world.by_id(id) {
                world.despawn(e);
            }
            return;
        }
        let e = world.by_id(id).unwrap_or_else(|| world.spawn_id(id, (id,)));
        match op {
            Op::Body { body, geometry_changed, moved, motion_changed } => {
                if world.get::<RigidBody>(e).is_none() {
                    body.give(world, e);
                } else {
                    if geometry_changed {
                        world.insert(e, body.body);
                    }
                    if moved {
                        world.insert(e, body.pose);
                        world.insert(e, body.prev);
                    }
                    world.insert(e, body.sleep);
                    if motion_changed {
                        world.insert(e, body.velocity);
                    }
                }
            }
            Op::Soft(body) => world.insert(e, *body),
            Op::Spring(at, rate) => world.resource_mut::<Sheeted>().scene_spring(id, Some((at, rate))),
            Op::Gas(source) => world.insert(e, source),
            Op::Joint { part: j, a, b, wake } => {
                let endpoint = |id| -> Option<(Entity, Pose)> {
                    let e = world.by_id(id)?;
                    Some((e, *world.get::<Pose>(e)?))
                };
                let Some((a, pa)) = endpoint(a) else { return };
                let second = match b {
                    Some(b) => {
                        let Some(pose) = endpoint(b) else { return };
                        Some(pose)
                    }
                    None => None,
                };
                let on_a = pa.pos + (pa.rot * Vec3::from(j.on_a)).as_dvec3();
                let offset = DVec3::from(j.on_b);
                let on_b = second.map_or(offset, |(_, p)| p.pos + p.rot.as_dquat() * offset);
                let mut joint =
                    Constraint::new(j.kind, (a, &pa), on_a, second.as_ref().map(|(e, p)| (*e, p)), on_b, j.axis.into());
                joint.breaks_at = j.breaks_at;
                joint.collide = j.collide;
                joint.limits = j.limits;
                joint.motor = j.motor;
                if wake {
                    if let Some(old) = world.get::<Constraint>(e) { wake_endpoints(world, &old); }
                    wake_endpoints(world, &joint);
                }
                world.insert(e, joint);
            }
            Op::Custom(update) => update.apply(world, id),
            Op::Remove | Op::RemoveCustom(_) | Op::Unset(_) => unreachable!(),
        }
    }
}

fn emit(world: &mut World) {
    let emissions = world.read::<Emission>();
    if emissions.is_empty() {
        return;
    }
    // Reuse the small list of emitters while gas::emit mutates the world.
    let mut batch = std::mem::take(&mut *world.resource_mut::<Vec<Emission>>());
    batch.extend(emissions.iter().map(|(_, source)| *source));
    drop(emissions);
    let dt = world.resource::<Time>().dt;
    for source in batch.drain(..) {
        if source.m3_s > 0.0 {
            voxel_sim::gas::emit(world, source.kind, source.at.into(), source.m3_s * dt, source.radius_m, source.heat);
        }
    }
    *world.resource_mut::<Vec<Emission>>() = batch;
}

#[cfg(test)]
mod tests;
