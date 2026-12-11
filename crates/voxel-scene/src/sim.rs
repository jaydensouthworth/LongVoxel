//! The simulation a scene asks for.
//!
//! A scene's `sim` table names the parts its simulation is made of, each
//! row by the name a part was registered under, with that part's numbers:
//!
//! ```text
//! "sim": {
//!     "physics": (tick_hz: 60.0, substeps: 4, gravity: (0.0, -9.81, 0.0)),
//!     "rubble":  (after_s: 1.0, most_a_step: 8),
//!     "liquids": (),
//!     "sheets":  (),
//! },
//! ```
//!
//! A part is switched on by being named. The order they are added in is
//! the engine's (`Registry::subsystem`), not the file's: the systems of a
//! step run in the order they were added, and what broke off the world
//! must have been stepped as a body before it is asked whether it lies
//! still.
//!
//! What the simulation is made *of* is the scene's too: what each
//! material is to a body (a material row's `matter`), the kinds of body
//! there are (`body` rows), and which material the liquid that lies in
//! sheets is (the role "sheet-liquid"). A scene whose physical side is
//! still a file of the simulation's own (voxel-sim, `data`) has it handed
//! over whole by its maker (`Prebuilt::physics`), and may say more in
//! rows beside it.
//!
//! [`crate::Scene::simulation`] makes all of it from the scene as it was
//! read when it was opened: no file is read for it, and whoever is handed
//! the simulation reads none either.

use crate::file::Fields;
use crate::kinds::{material_id, BodyDef, GasDef, MaterialDef, RoleDef, SoftDef};
use crate::registry::{Changed, Cost, RefTo, Registry, SimBuild, Subsystem};
use crate::Part as _;
use crate::stack::Stage;
use anyhow::{anyhow, ensure, Context as _, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use voxel_engine::effects::Wind;
use voxel_engine::material::MaterialRegistry;
use voxel_sim::app::{Sim, Time};
use voxel_sim::data::{BodyLibrary, LiquidDefs, PhysicsDefs};
use voxel_sim::physics::Matter;
use voxel_sim::voxels::WorldVoxels;

/// The table of a scene's definitions whose rows are the parts of its
/// simulation.
pub const TABLE: &str = "sim";

/// "physics": bodies, and the world they meet. Every other part is of a
/// simulation that has this one, and all of it is stepped at this one's
/// rate.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Physics {
    /// Steps a second, and the sub-steps each is solved in.
    pub tick_hz: f32,
    pub substeps: u32,
    pub gravity: [f32; 3],
}

impl Default for Physics {
    fn default() -> Self {
        let own = PhysicsDefs::default();
        Self { tick_hz: own.tick_hz, substeps: own.substeps, gravity: own.gravity }
    }
}

/// "soft": cloth and lumps, of the kinds the scene has.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Soft {}

/// "gases": smoke and dust, of the kinds the scene has.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Gases {
    /// How many times a second they are stepped.
    pub steps_hz: f32,
}

impl Default for Gases {
    fn default() -> Self {
        Self { steps_hz: PhysicsDefs::default().gas_steps_hz }
    }
}

/// "rubble": what breaks off the world is a body while it moves, and
/// world again once it lies still.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Rubble {
    /// Seconds a piece has lain still before it is ground again.
    pub after_s: f32,
    /// The most pieces made ground again in a step.
    pub most_a_step: usize,
}

impl Default for Rubble {
    fn default() -> Self {
        // (a piece is ground again a second after it comes to rest, and
        // eight of them a step: the sooner, the fewer are bodies to step
        // and to draw while a hillside is coming down)
        Self { after_s: 1.0, most_a_step: 8 }
    }
}

/// "liquids": voxels of the world that run - a lake into what is dug
/// beside it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Liquids {
    /// Steps a second: a voxel of liquid moves one voxel a step.
    pub steps_hz: f32,
    /// The most voxels changed in a step.
    pub most_a_step: usize,
    /// The most voxels of liquid the world's own bodies ever let out.
    pub most_made: usize,
}

impl Default for Liquids {
    fn default() -> Self {
        let own = LiquidDefs::default();
        Self { steps_hz: own.steps_hz, most_a_step: own.most_a_step, most_made: own.most_made }
    }
}

/// "sheets": liquid that runs as a body - a spring's stream, a flood, a
/// lake let out.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sheets {}

/// The engine's own parts of a simulation, and the kinds of row its
/// simulation is made of.
pub(crate) fn register(reg: &mut Registry) {
    // (a kind of body, and which material plays a part, are the
    // simulation's to hear of when they change; each names a material)
    for kind in [reg.def::<BodyDef>().name, reg.def::<RoleDef>().name] {
        reg.def_kind_mut(kind).expect("just registered").cost = Cost::Sim;
    }
    reg.def_kind_mut(BodyDef::NAME).expect("just registered").refs = Some(|fields, say| {
        if let Ok(row) = fields.to::<BodyDef>() {
            say(RefTo::Def { kind: MaterialDef::NAME, name: &row.material });
        }
    });
    reg.def_kind_mut(RoleDef::NAME).expect("just registered").refs = Some(|fields, say| {
        if let Ok(row) = fields.to::<RoleDef>() {
            say(RefTo::Def { kind: MaterialDef::NAME, name: &row.material });
        }
    });
    // In the order the systems of a step are to run in. (Tens apart: a
    // game's own part goes between two of these by its number.)
    reg.subsystem::<Physics>("physics", 0, physics);
    reg.subsystem::<Soft>("soft", 10, soft);
    reg.subsystem::<Gases>("gases", 20, gases);
    reg.subsystem::<Rubble>("rubble", 30, rubble);
    reg.subsystem::<Liquids>("liquids", 40, liquids);
    reg.subsystem::<Sheets>("sheets", 50, sheets);
}

fn physics(row: &Physics, sim: &mut Sim, build: &SimBuild) -> Result<()> {
    // (the three numbers as the simulation's own data reads them: its
    // clamps, and whatever else it comes to make of them)
    let own = PhysicsDefs { tick_hz: row.tick_hz, substeps: row.substeps, gravity: row.gravity, ..PhysicsDefs::default() };
    sim.world.insert_resource(Time { dt: 1.0 / own.tick_hz.clamp(10.0, 480.0), step: 0 });
    sim.world.insert_resource(build.library.clone());
    let mut voxels = WorldVoxels::new(build.voxels.clone(), build.matters.phases());
    // (liquid put into the world is not liquid the world gives: what
    // looks for lakes under a sheet is told which layer to ask)
    voxels.edits = Some(build.voxels.clone());
    sim.add_plugin(voxel_sim::physics::PhysicsPlugin { config: own.config(), matters: build.matters.clone(), voxels });
    Ok(())
}

/// Every part but the first is of a world that bodies meet.
fn after_physics(sim: &Sim) -> Result<()> {
    ensure!(sim.world.has_resource::<WorldVoxels>(), "it is a part of a simulation that has \"physics\", and this one's table does not name it");
    Ok(())
}

fn soft(_: &Soft, sim: &mut Sim, _: &SimBuild) -> Result<()> {
    after_physics(sim)?;
    sim.add_plugin(voxel_sim::soft::SoftPlugin);
    Ok(())
}

fn gases(row: &Gases, sim: &mut Sim, build: &SimBuild) -> Result<()> {
    after_physics(sim)?;
    // (by name: a gas is known to the simulation by where it stands here)
    let kinds = build.gases.iter().map(|(name, kind)| (name.clone(), kind.clone())).collect();
    sim.add_plugin(voxel_sim::gas::GasPlugin { kinds, steps_hz: row.steps_hz });
    Ok(())
}

fn rubble(row: &Rubble, sim: &mut Sim, build: &SimBuild) -> Result<()> {
    after_physics(sim)?;
    sim.add_plugin(voxel_sim::rubble::RubblePlugin(voxel_sim::rubble::Settling {
        edits: build.voxels.clone(),
        after_s: row.after_s,
        most: row.most_a_step,
        changed: build.changed.clone(),
        writing: Default::default(),
        settled: Default::default(),
        stranded: Default::default(),
    }));
    Ok(())
}

fn liquids(row: &Liquids, sim: &mut Sim, build: &SimBuild) -> Result<()> {
    after_physics(sim)?;
    let own = LiquidDefs { steps_hz: row.steps_hz, most_a_step: row.most_a_step, most_made: row.most_made };
    let mut flow = own.flow(build.voxels.clone());
    flow.changed = build.changed.clone();
    sim.world.insert_resource(own);
    sim.add_plugin(voxel_sim::fluid::FlowPlugin(flow));
    Ok(())
}

fn sheets(_: &Sheets, sim: &mut Sim, build: &SimBuild) -> Result<()> {
    after_physics(sim)?;
    sim.add_plugin(voxel_sim::sheet::SheetPlugin(voxel_sim::sheet::SheetConfig::default()));
    // (Left to itself the part takes the first liquid the materials have;
    // a scene with two says which.)
    if let Some(liquid) = build.sheet_liquid {
        sim.world.resource_mut::<voxel_sim::sheet::Sheeted>().material = liquid;
    }
    Ok(())
}

/// The wind the simulation's gases drift on, m/s (x, y, z): the scene's
/// wind, at a walk - or a light air from the west if it has none.
pub fn gas_wind(wind: Option<&Wind>) -> [f32; 3] {
    match wind {
        Some(w) => {
            let len = (w.direction[0] * w.direction[0] + w.direction[1] * w.direction[1]).sqrt().max(1e-6);
            let speed = (0.6 * w.strength).clamp(0.2, 3.0);
            [w.direction[0] / len * speed, 0.0, w.direction[1] / len * speed]
        }
        None => [0.4, 0.0, 0.1],
    }
}

/// A scene's simulation, made: not yet stepped, and nothing in it but
/// the world.
pub struct Simulation {
    /// Authored rows already installed in this simulation, retained for live edits.
    pub mirror: crate::mirror::Mirror,
    pub sim: Sim,
    /// The kinds of body there are to spawn, and the models they are
    /// drawn from (a copy of the simulation's own).
    pub library: BodyLibrary,
    /// The boxes of the world's voxels the simulation changes, as it
    /// changes them - rubble come to rest, liquid that has run: take them
    /// (`std::mem::take`) and tell whoever draws the world of each.
    pub settled: Changed,
}

/// What a scene says of its simulation, read once when the scene is
/// opened: the parts named, and what it is made of.
pub(crate) struct Asked {
    /// The parts, in the order they are added: name, the part, its row.
    parts: Vec<(String, Arc<Subsystem>, Fields)>,
    /// Its physical side as the simulation's own data has it: what was
    /// handed over whole, and the scene's `body` rows. (The rates in it
    /// are not read: those are the rows of `parts`.)
    defs: PhysicsDefs,
    /// What the scene's material rows say each is to a body, by its byte.
    said: Vec<(u8, Matter)>,
}

impl Asked {
    pub(crate) fn of(stage: &Stage, reg: &Registry, materials: &MaterialRegistry, handed_over: Option<PhysicsDefs>) -> Result<Asked> {
        let mut parts = Vec::new();
        if let Some(rows) = stage.defs.get(TABLE) {
            for (name, fields) in rows.iter() {
                // (it is there: the stage was checked against the registry)
                let part = reg.subsystems.get(name).with_context(|| format!("{TABLE} \"{name}\" is not registered"))?.clone();
                parts.push((name.to_string(), part, fields.clone()));
            }
        }
        parts.sort_by_key(|(_, part, _)| part.order);

        let mut defs = handed_over.unwrap_or_default();
        for (name, body) in stage.defs_of::<BodyDef>()? {
            // (the simulation's own reading leaves such a body out with a
            // warning: of a row, it is the file that is wrong)
            ensure!(
                material_id(materials, &body.material).is_some(),
                "body \"{name}\" is of the material \"{}\", which this scene has not",
                body.material
            );
            ensure!(
                defs.bodies.insert(name.to_string(), body.def()).is_none(),
                "body \"{name}\" is a row of the scene, and is in what its maker handed over whole as well"
            );
        }
        // The kinds of soft thing and of gas: rows beside what was handed
        // over, as the bodies are. (A soft thing whose piece is no kind of
        // body is left out by the simulation's own reading, with a
        // warning; the stage has noted the name that names nothing.)
        for (name, soft) in stage.defs_of::<SoftDef>()? {
            ensure!(
                defs.soft.insert(name.to_string(), soft.def()).is_none(),
                "soft \"{name}\" is a row of the scene, and is in what its maker handed over whole as well"
            );
        }
        for (name, gas) in stage.defs_of::<GasDef>()? {
            ensure!(
                defs.gases.insert(name.to_string(), gas.kind()).is_none(),
                "gas \"{name}\" is a row of the scene, and is in what its maker handed over whole as well"
            );
        }
        let mut said = Vec::new();
        for (_, material) in stage.defs_of::<MaterialDef>()? {
            if let Some(matter) = material.matter {
                said.push((material.id, matter.matter()));
            }
        }
        Ok(Asked { parts, defs, said })
    }

    /// Does the scene name any part of a simulation?
    pub(crate) fn any(&self) -> bool {
        !self.parts.is_empty()
    }

    /// The names of the parts, in the order they are added.
    pub(crate) fn parts(&self) -> Vec<&str> {
        self.parts.iter().map(|(name, _, _)| name.as_str()).collect()
    }

    pub(crate) fn matters(&self, materials: &MaterialRegistry) -> voxel_sim::physics::Matters {
        // What each material is to a body: as its look has it (clear is a
        // liquid, what sways is nothing) and as what was handed over says
        // by name - the simulation's own rule - and then, exactly, what a
        // row of the scene says.
        let mut matters = self.defs.matters(materials);
        for (id, matter) in &self.said {
            matters.0[*id as usize] = *matter;
        }
        matters
    }

    // A content pack may supply body kinds and material properties outside
    // the layer files. Include their effective values in walking checkpoints.
    pub(crate) fn hash_walking_physics(&self, materials: &MaterialRegistry, key: &mut crate::key::KeyHasher) -> Result<()> {
        key.value(&self.vertical_gravity()?);
        key.value(&self.defs.bodies);
        for matter in self.matters(materials).0.iter() {
            key.u64(matter.phase as u64);
            key.value(&(matter.density, matter.friction, matter.restitution));
        }
        Ok(())
    }

    pub(crate) fn vertical_gravity(&self) -> Result<f64> {
        let row = self.parts.iter().find(|(name, _, _)| name == "physics");
        let gravity = match row {
            Some((_, _, fields)) => fields.to::<Physics>()?.gravity,
            None => self.defs.gravity,
        };
        Ok(f64::from(gravity[1]))
    }

    pub(crate) fn build(&self, stage: &Stage, reg: &Registry, materials: &MaterialRegistry, voxels: &Arc<voxel_engine::edit::Edited>, sheet_liquid: Option<u8>) -> Result<Simulation> {
        ensure!(self.any(), "it names no part of a simulation (it has no \"{TABLE}\" rows)");
        let matters = self.matters(materials);
        let library = self.defs.library(materials, &matters);
        let changed = Changed::default();
        // (sixty steps a second, until its physics says its own rate)
        let mut sim = Sim::new(PhysicsDefs::default().tick_hz);
        let build = SimBuild { materials, voxels, matters: &matters, library: &library, gases: &self.defs.gases, changed: &changed, sheet_liquid };
        for (name, part, row) in &self.parts {
            (part.add)(row, &mut sim, &build).map_err(|e| anyhow!("{TABLE} \"{name}\": {e}"))?;
        }
        let mirror = crate::mirror::Mirror::install_stage(stage, reg, &mut sim)?;
        Ok(Simulation { sim, mirror, library, settled: changed })
    }
}

/// The byte of each role a scene's `role` rows give a material.
pub(crate) fn roles(stage: &Stage, materials: &MaterialRegistry) -> Result<Vec<(String, u8)>> {
    stage
        .defs_of::<RoleDef>()?
        .into_iter()
        .map(|(name, role)| {
            let id = material_id(materials, &role.material)
                .ok_or_else(|| anyhow!("role \"{name}\" is given to the material \"{}\", which this scene has not", role.material))?;
            Ok((name.to_string(), id))
        })
        .collect()
}
