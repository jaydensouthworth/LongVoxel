//! Definitions read from data: what the scene's materials are to a body,
//! the bodies there are to spawn, how the simulation runs. A game changes
//! a file, not the engine.

use crate::physics::{BodyBundle, Matter, Matters, PhysicsConfig, PhysicsPlugin};
use crate::shape::VoxelShape;
use crate::voxels::{Phase, WorldVoxels};
use crate::app::Sim;
use glam::{DVec3, Quat, Vec3};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use voxel_engine::material::MaterialRegistry;
use voxel_engine::source::VoxelSource;

/// The file compiled in (the test scene's).
pub const BUILTIN: &str = include_str!("../../../assets/physics.ron");

#[derive(Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct PhysicsDefs {
    pub tick_hz: f32,
    pub substeps: u32,
    pub gravity: [f32; 3],
    pub materials: BTreeMap<String, MatterDef>,
    pub bodies: BTreeMap<String, BodyDef>,
    pub liquids: LiquidDefs,
    pub soft: BTreeMap<String, SoftDef>,
    /// The kinds of gas there are (see [`crate::gas`]), and how many
    /// times a second they are stepped.
    pub gases: BTreeMap<String, crate::gas::GasKind>,
    pub gas_steps_hz: f32,
}

/// A kind of soft thing (see [`crate::soft`]): the body its pieces are,
/// and how its points and links behave.
#[derive(Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct SoftDef {
    pub piece: String,
    pub mass: f32,
    pub stretch: f32,
    pub shear: f32,
    pub bend: f32,
    pub damping: f32,
    pub friction: f32,
}

impl Default for SoftDef {
    fn default() -> Self {
        let k = crate::soft::SoftKind::default();
        Self {
            piece: String::new(),
            mass: k.mass,
            stretch: k.stretch,
            shear: k.shear,
            bend: k.bend,
            damping: k.damping,
            friction: k.friction,
        }
    }
}

/// How liquids run (see [`crate::fluid`]).
#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct LiquidDefs {
    /// Steps a second: a voxel of liquid moves one voxel a step.
    pub steps_hz: f32,
    /// Most voxels changed in a step.
    pub most_a_step: usize,
    /// Most voxels of liquid the world's own bodies ever let out.
    pub most_made: usize,
}

impl Default for LiquidDefs {
    fn default() -> Self {
        Self { steps_hz: 30.0, most_a_step: 4096, most_made: 1 << 21 }
    }
}

impl LiquidDefs {
    /// The liquids of the world `edits` is the edit layer of, run so.
    pub fn flow(&self, edits: Arc<voxel_engine::edit::Edited>) -> crate::fluid::Flow {
        let mut flow = crate::fluid::Flow::new(edits);
        flow.hz = self.steps_hz.clamp(1.0, 240.0);
        flow.most = self.most_a_step.max(1);
        flow.most_made = self.most_made;
        flow
    }
}

impl Default for PhysicsDefs {
    fn default() -> Self {
        Self {
            tick_hz: 60.0,
            substeps: 4,
            gravity: [0.0, -9.81, 0.0],
            materials: BTreeMap::new(),
            bodies: BTreeMap::new(),
            liquids: LiquidDefs::default(),
            soft: BTreeMap::new(),
            gases: BTreeMap::new(),
            gas_steps_hz: 30.0,
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct MatterDef {
    pub phase: Phase,
    pub density: f32,
    pub friction: f32,
    pub restitution: f32,
}

impl Default for MatterDef {
    fn default() -> Self {
        let m = Matter::default();
        Self { phase: m.phase, density: m.density, friction: m.friction, restitution: m.restitution }
    }
}

#[derive(Deserialize, Clone, Copy, Debug)]
pub enum ShapeDef {
    /// A full box, voxels.
    Box(u32, u32, u32),
    /// A ball, radius in voxels.
    Ball(f32),
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct BodyDef {
    pub shape: ShapeDef,
    pub material: String,
}

/// The bodies there are, by name; `models` is what the renderer draws
/// them from (a body carries its index).
#[derive(Default, Clone)]
pub struct BodyLibrary {
    pub by_name: HashMap<String, u32>,
    pub models: Vec<Arc<VoxelShape>>,
    /// The kinds of soft thing there are: how each behaves, and the
    /// model its pieces are.
    pub soft: HashMap<String, (crate::soft::SoftKind, u32)>,
}

impl BodyLibrary {
    /// A body of this name, at rest at `pos` (its centre of mass, metres).
    pub fn body(&self, name: &str, pos: DVec3, rot: Quat) -> Option<BodyBundle> {
        let model = *self.by_name.get(name)?;
        Some(BodyBundle::new(self.models[model as usize].clone(), model, pos, rot))
    }
}

impl PhysicsDefs {
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        Ok(ron::from_str(text)?)
    }

    /// The file at `path`, or the one compiled in if there is none there
    /// (one that is there and wrong is an error, not a fallback).
    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display())),
            Err(_) => Self::parse(BUILTIN),
        }
    }

    pub fn config(&self) -> PhysicsConfig {
        PhysicsConfig {
            gravity: Vec3::from(self.gravity),
            substeps: self.substeps.clamp(1, 16),
            ..Default::default()
        }
    }

    /// The physical side of every material the scene has registered.
    pub fn matters(&self, reg: &MaterialRegistry) -> Matters {
        let mut table = Box::new([Matter::default(); 256]);
        for id in 1..reg.len().min(256) {
            let id = id as u8;
            let m = &mut table[id as usize];
            if reg.is_transparent(id) {
                *m = Matter { phase: Phase::Liquid, density: 1000.0, ..*m };
            } else if reg.sways(id) {
                m.phase = Phase::Nothing;
            }
            if let Some(d) = self.materials.get(reg.name(id)) {
                // a liquid or a nothing named without a weight keeps the
                // one it had
                let named = Matter { phase: d.phase, density: d.density, friction: d.friction, restitution: d.restitution };
                *m = if d.phase == Phase::Solid || d.density != MatterDef::default().density {
                    named
                } else {
                    Matter { density: m.density, ..named }
                };
            }
        }
        for name in self.materials.keys() {
            if !(1..reg.len().min(256)).any(|id| reg.name(id as u8) == name) {
                log::warn!("physics data names a material the scene does not have: {name:?}");
            }
        }
        Matters(table)
    }

    pub fn library(&self, reg: &MaterialRegistry, matters: &Matters) -> BodyLibrary {
        let mut lib = BodyLibrary::default();
        for (name, def) in &self.bodies {
            let Some(mat) = (1..reg.len().min(256)).find(|&id| reg.name(id as u8) == def.material) else {
                log::warn!("body {name:?} is of a material the scene does not have: {:?}", def.material);
                continue;
            };
            let density = matters.0[mat].density;
            let shape = match def.shape {
                ShapeDef::Box(x, y, z) => VoxelShape::cuboid([x.min(64), y.min(64), z.min(64)], mat as u8, density),
                ShapeDef::Ball(r) => VoxelShape::ball(r.clamp(0.5, 32.0), mat as u8, density),
            };
            lib.by_name.insert(name.clone(), lib.models.len() as u32);
            lib.models.push(Arc::new(shape));
        }
        for (name, def) in &self.soft {
            let Some(&model) = lib.by_name.get(&def.piece) else {
                log::warn!("soft thing {name:?} is made of a body there is none of: {:?}", def.piece);
                continue;
            };
            let kind = crate::soft::SoftKind {
                spacing: lib.models[model as usize].dims[0],
                mass: def.mass,
                stretch: def.stretch,
                shear: def.shear,
                bend: def.bend,
                damping: def.damping,
                friction: def.friction,
            };
            lib.soft.insert(name.clone(), (kind, model));
        }
        lib
    }

    /// A simulation of the scene `source` gives, with these definitions.
    pub fn into_sim(self, reg: &MaterialRegistry, source: Arc<dyn VoxelSource + Send + Sync>) -> Sim {
        let matters = self.matters(reg);
        let mut phase = [Phase::Solid; 256];
        for (p, m) in phase.iter_mut().zip(matters.0.iter()) {
            *p = m.phase;
        }
        let mut sim = Sim::new(self.tick_hz.clamp(10.0, 480.0));
        sim.world.insert_resource(self.library(reg, &matters));
        sim.world.insert_resource(self.liquids);
        sim.add_plugin(PhysicsPlugin {
            config: self.config(),
            matters,
            voxels: WorldVoxels::new(source, phase),
        });
        sim.add_plugin(crate::soft::SoftPlugin);
        sim.add_plugin(crate::gas::GasPlugin { kinds: self.gases.into_iter().collect(), steps_hz: self.gas_steps_hz });
        sim
    }
}
