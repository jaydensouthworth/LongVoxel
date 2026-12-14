//! An opened scene: its files read and composed, and from that the things
//! the engine takes - a material table, an environment, the effects, a
//! place to start, the source of its voxels and the trees built of them,
//! its simulation - and a world of entities, one for each of its rows.
//!
//! Everything here is on the CPU. [`Scene::read`] touches no voxel;
//! [`Scene::build_voxels`] loads the world from the cache or builds it;
//! [`Scene::simulation`] makes a simulation of the scene's voxels (of
//! their source: it needs no tree).
//!
//! An opened scene is listed ([`Scene::list`], [`Scene::defs`],
//! [`Scene::get`]), changed ([`Scene::apply`], [`Scene::set`]:
//! `change.rs`) and written back ([`Scene::save`]). Whatever changes, the
//! scene is at once what its rows then say: everything made from the
//! stage is made again (`Scene::restage`). What whoever *runs* the scene
//! holds of it - effects set on a renderer, a simulation, trees - is
//! theirs to take again, and they are told what: by two counts
//! ([`Scene::effects_version`], [`Scene::env_version`]) and by what each
//! change costs ([`Scene::drain`]).

use crate::change::Target;
use crate::edit_store::{GroundStamp, StoredLayer};
use crate::file::{Fields, IdText, Record};
use crate::key::KeyHasher;
use crate::kinds::{environment, material_id, Air, Spawn, Sun, Tour, TourStop, Transform, View, WorldDef};
use crate::place::Place;
use crate::registry::{content_of, Build, Cost, Generator, Ground, Registry, Terrain, Tree};
use crate::sim::{Asked, Simulation};
use crate::stack::{Note, Overrides, Stack, Stage};
use crate::world::Bounds;
use crate::Part;
use anyhow::{anyhow, ensure, Context as _, Result};
use ron::value::RawValue;
use std::any::Any;
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use voxel_ecs::id::Id;
use voxel_engine::atmosphere::Environment;
use voxel_engine::cache::{Deferred, Slot};
use voxel_engine::edit::{EditLayer, Edited, SessionVoxels};
use voxel_engine::effects::Effects;
use voxel_engine::material::MaterialRegistry;
use voxel_engine::renderer::WorldInfo;
use voxel_engine::source::VoxelSource;
use voxel_engine::stream::{follow_by, TreeDesc};
use voxel_engine::window::Windowed;
use voxel_engine::world::{BuildParams, World};

mod copy;
pub use copy::SceneCopy;
mod rebuild;
pub use rebuild::{RebuildPlan, StagedScene};

/// How the voxels are to be built.
pub struct OpenOptions {
    /// The project's folder for built worlds.
    pub cache_dir: PathBuf,
    /// The generation cut: the angle, radians, a cell of the world is
    /// built down to as seen from the anchor.
    pub gen_angle: f64,
    /// With no world at full detail in the cache: begin from one built
    /// this many times coarser, and say what is still to be built
    /// ([`Built::deferred`]). None: build at full detail, and wait.
    pub quick: Option<f64>,
}

/// Where a session starts, as the scene's start view has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Start {
    /// Metres, the world's own.
    pub at: [f64; 3],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub fov_deg: f32,
}

/// The world built: what a renderer and a streamer are handed.
pub struct Built {
    /// The detailed tree, and after it in the same arrays the far one.
    pub world: World,
    /// The detailed tree first.
    pub trees: Vec<TreeDesc>,
    /// Actual angle sampled for each root, including partial cache hits.
    pub sampled_angles: Vec<f64>,
    pub far_root: Option<u32>,
    pub info: WorldInfo,
    /// Nodes and material bytes the trees will come to once whatever was
    /// begun coarser has been made up.
    pub room: [f64; 2],
    /// The worlds a quick start has still to build at full detail.
    pub deferred: Vec<Deferred>,
}

/// The detailed tree's source: the generator's, and over it the voxels
/// changed since.
struct Near {
    stamp: OnceCell<GroundStamp>,
    hand: crate::hand::Hand,
    ground: Ground,
    voxels: Arc<SessionVoxels>,
}

impl Near {
    fn make(generator: &Generator, with: &RawValue, world: &WorldDef, build: &Build, stage: &Stage, reg: &Registry, playing: bool, layers: Vec<(EditLayer, bool, bool)>) -> Result<Self> {
        let tree = Tree { voxel_m: world.voxel_m, origin_m: [0.0; 3], far: false };
        let ground = (generator.make)(with, &tree, build)?;
        let terrain = ground.source.clone();
        let (ground, rules) = stage.place_ground(ground, reg, build, world.place_seed)?;
        let (mut hand, live) = crate::hand::Hand::new(stage, terrain, ground.source.clone(), rules.as_deref(), build.block, world.place_seed)?;
        let props = hand.prepare(stage, reg, build, world.voxel_m)?;
        hand.publish(props);
        let voxels = Arc::new(SessionVoxels::from_layers(live, layers));
        if playing {
            voxels.begin();
        }
        Ok(Self { ground, voxels, hand, stamp: OnceCell::new() })
    }

    fn has_placements(&self) -> bool { self.hand.populated() }

    fn stamp(&self, stage: &Stage, reg: &Registry) -> Result<&GroundStamp> {
        if self.stamp.get().is_none() {
            let _ = self.stamp.set(GroundStamp::of(stage, reg, self.ground.source.as_ref())?);
        }
        Ok(self.stamp.get().unwrap())
    }

}

struct DetachedEdits {
    store: crate::edit_store::EditStore,
    edits: EditLayer,
    materials: MaterialRegistry,
    stamp: GroundStamp,
}

/// A rebuild worker may hold a snapshot of the authored rows. Editing
/// before the worker has copied them detaches this copy on the first
/// write. With no pending rebuild, all edits still mutate in place.
pub(crate) struct SceneStack(Arc<Stack>);

impl std::ops::Deref for SceneStack {
    type Target = Stack;
    fn deref(&self) -> &Stack { &self.0 }
}

impl std::ops::DerefMut for SceneStack {
    fn deref_mut(&mut self) -> &mut Stack { Arc::make_mut(&mut self.0) }
}

fn next_definitions_revision() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub struct Scene {
    pub(crate) stores: Vec<StoredLayer>,
    clean_edit_budget: usize,
    /// Unsaved edits belonging to a layer removed from the stack. An undo
    /// can reattach them, and an explicit Save can write them to that layer.
    detached_edits: std::collections::BTreeMap<PathBuf, DetachedEdits>,
    pub(crate) session_state: crate::session::Session,
    pub(crate) hand_targets: crate::hand::Targets,
    /// What its files may name: kept, to compose its layers again when
    /// one of them is changed.
    pub(crate) reg: Registry,
    /// Its layers: what is changed, and what is written.
    pub(crate) stack: SceneStack,
    /// What they come to: the truth everything below is made from, and
    /// made again from when a layer changes.
    pub(crate) stage: Stage,
    pub(crate) spatial: OnceCell<crate::spatial::SpatialIndex>,
    pub(crate) mesh_catalog: crate::mesh::Catalog,
    pub(crate) rig_generation: Arc<()>,
    pub(crate) placement_generation: Arc<()>,
    pub(crate) inspection_revision: u64,
    definitions_revision: u64,
    /// The stage's rows as a world of entities (`world.rs`).
    pub(crate) entities: voxel_ecs::ecs::World,
    world: WorldDef,
    /// What it says of its simulation.
    sim: Asked,
    /// The byte of the material each of its `role` rows names.
    roles: Vec<(String, u8)>,
    materials: MaterialRegistry,
    pub(crate) effects: Effects,
    pub(crate) audio: Arc<[voxel_audio::Source]>,
    lamps: crate::effects::Lamps,
    materials_version: u64,
    lamp_version: u64,
    /// Whose each of the effects' emitters is (`effects::Made`).
    pub(crate) emitters: Vec<Option<IdText>>,
    /// Counts of how many times the effects and the environment have
    /// been made otherwise than they were: what whoever draws the scene
    /// compares with the count it last took them at.
    pub(crate) effects_version: u64,
    pub(crate) env_version: u64,
    /// What has been changed since [`Scene::drain`] was last asked, by
    /// what each change costs.
    pub(crate) touched: BTreeSet<Cost>,
    /// The stage's notes, and after them what making the engine's values
    /// of it had to say.
    notes: Vec<Note>,
    pub(crate) env: Environment,
    start: Start,
    anchor: Option<[f64; 3]>,
    no_far: bool,
    generator: Arc<Generator>,
    generator_with: Box<RawValue>,
    near: OnceCell<Near>,
    pub(crate) placement_boxes: Vec<voxel_engine::place::VoxelBox>,
}

/// Everything of a scene that is made from its stage, made: what an
/// opened scene is given, and given again when its stage is another.
pub(crate) struct Derived {
    hand_targets: crate::hand::Targets,
    entities: voxel_ecs::ecs::World,
    world: WorldDef,
    sim: Asked,
    roles: Vec<(String, u8)>,
    materials: MaterialRegistry,
    effects: Effects,
    audio: Vec<voxel_audio::Source>,
    lamps: crate::effects::Lamps,
    emitters: Vec<Option<IdText>>,
    notes: Vec<Note>,
    env: Environment,
    start: Start,
    generator: Arc<Generator>,
    generator_with: Box<RawValue>,
}

/// One entity of a scene, as a list of them shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row<'a> {
    pub id: &'a IdText,
    /// The number the id is: what the scene's world finds its entity by.
    pub number: Id,
    pub name: &'a str,
    pub parent: Option<&'a IdText>,
    pub tags: &'a [String],
    /// The kinds of its parts, as its row names them - those this build
    /// does not read among them.
    pub kinds: Vec<&'a str>,
    /// The file of the layer that defines it, and whether registered
    /// code made that layer (its rows are then changed from another
    /// layer, and never written).
    pub layer: &'a Path,
    pub generated: bool,
    /// Is it off - or, `in_use` false, is something it stands on?
    pub off: bool,
    pub in_use: bool,
}

/// A world from the disk cache, if it is there.
fn load_cached(slot: &Slot, what: &str) -> Option<World> {
    if std::env::var_os("LV_WORLD_HASH").is_some() {
        return None; // (diagnostic: build afresh, and say what was built)
    }
    let t = std::time::Instant::now();
    let w = voxel_engine::cache::load(&slot.file, slot.key).ok()?;
    log::info!(
        "loaded cached {what} world ({} nodes) in {:.1} s",
        w.nodes.len(),
        t.elapsed().as_secs_f32()
    );
    Some(w)
}

fn report_world_hash(what: &str, w: &World) {
    if std::env::var_os("LV_WORLD_HASH").is_some() {
        // (diagnostic: a number that is the same for the same
        // world, whatever built it - for a change to a generator
        // that is meant to change nothing)
        let fnv = |bytes: &[u8]| {
            bytes.chunks(8).fold(0xcbf29ce484222325u64, |h, c| {
                let mut b = [0u8; 8];
                b[..c.len()].copy_from_slice(c);
                (h ^ u64::from_le_bytes(b)).wrapping_mul(0x100000001b3)
            })
        };
        log::info!(
            "{what} world: nodes {:016x}, materials {:016x}, normals {:016x}",
            fnv(bytemuck::cast_slice(&w.nodes)),
            fnv(bytemuck::cast_slice(&w.materials_packed)),
            fnv(bytemuck::cast_slice(&w.normals_packed))
        );
    }
}

/// Build and cache a missing procedural world.
fn build_missing(
    slot: &Slot,
    what: &str,
    source: &dyn VoxelSource,
    params: &BuildParams,
    registry: &MaterialRegistry,
) -> Result<World> {
    let t = std::time::Instant::now();
    log::info!("generating {what} world...");
    let w = voxel_engine::world::try_build_world(source, params, registry)
        .map_err(|e| anyhow!("{what} world not built: {e}"))?;
    let built = t.elapsed().as_secs_f32();
    report_world_hash(what, &w);
    match voxel_engine::cache::save(&w, &slot.file, slot.key) {
        Ok(bytes) => log::info!(
            "{what} world built in {built:.1} s; cached as {} ({:.0} MB, written in {:.1} s)",
            slot.file.display(), bytes as f64 / 1e6, t.elapsed().as_secs_f32() - built
        ),
        Err(e) => log::warn!("{what} world cache save failed: {e}"),
    }
    Ok(w)
}

/// Where the detailed tree's corner stands in the far one, in the far
/// tree's voxels (x and z): the detailed tree is in its middle. None: the
/// world has no far tree.
fn far_offset(world: &WorldDef) -> Option<f64> {
    let far = world.far.as_ref()?;
    let world_m = 4f64.powi(world.depth as i32) * world.voxel_m;
    Some((far.voxel_m * 4f64.powi(far.depth as i32) - world_m) / 2.0 / far.voxel_m)
}

/// The names of the fields two rows do not say the same of.
fn fields_between<'a>(was: &'a Fields, is: &'a Fields) -> Vec<&'a str> {
    let differs = |name: &str| was.get(name).map(|v| v.get_ron()) != is.get(name).map(|v| v.get_ron());
    let mut names: Vec<&str> = was.0.iter().chain(&is.0).map(|(name, _)| name.as_str()).filter(|name| differs(name)).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// What it costs whoever runs a scene that its stage is `new` where it
/// was `old`: of every row that is not what it was, what its kind says a
/// change to it costs (`registry::Cost`) - of the field that changed,
/// where only a field did. An entity that is somewhere else, or in use
/// where it was not, costs what each of its parts does; so does a row
/// that has come, gone, or changed its place among the others (the
/// order of rows is the order of the engine's tables).
#[cfg(test)]
pub(crate) fn costs_between(old: &Stage, new: &Stage, reg: &Registry) -> BTreeSet<Cost> {
    changes_between(old, new, reg).0
}

fn definition_costs(old: &Stage, new: &Stage, reg: &Registry, costs: &mut BTreeSet<Cost>) {
    if crate::animation::models_changed(old, new) { costs.insert(Cost::Rig); }
    let kinds: BTreeSet<&str> = old.defs.iter().chain(new.defs.iter()).map(|(kind, _)| kind).collect();
    for kind in kinds {
        let (was, is) = (old.defs.get(kind), new.defs.get(kind));
        if was == is { continue; }
        let known = reg.defs.get(kind);
        // (a part of a simulation switched on, off or run otherwise)
        let whole = if kind == crate::sim::TABLE { Cost::Sim } else { known.map_or(Cost::Nothing, |known| known.cost) };
        let aligned = was.into_iter().flat_map(|t| t.iter()).map(|(key, _)| key)
            .eq(is.into_iter().flat_map(|t| t.iter()).map(|(key, _)| key));
        if !aligned {
            let cost = if kind == crate::kinds::LayerDef::NAME && crate::hand::toggles_first_list(old, new) {
                Cost::Boxes
            } else { whole };
            costs.insert(cost);
        }
        let (Some(was), Some(is)) = (was, is) else { continue };
        for (i, (name, fields)) in is.iter().enumerate() {
            // Even when rows moved, each lookup goes through the definition
            // index. A linear search here made large libraries quadratic.
            let before = if aligned { Some(i) } else { old.definition_row(kind, name) };
            match before.map(|row| &was.0[row].1) {
                Some(before) if kind == crate::animation::Rig::NAME && before != fields
                    && crate::animation::markers_only(before, fields) => { costs.insert(Cost::Markers); }
                Some(before) if before != fields => match known {
                    Some(known) => costs.extend(fields_between(before, fields).into_iter().map(|field| known.cost_of(field))),
                    None => drop(costs.insert(whole)),
                },
                _ => {}
            }
        }
    }
}

fn changes_between(old: &Stage, new: &Stage, reg: &Registry) -> (BTreeSet<Cost>, bool) {
    let mut costs = BTreeSet::new();
    if old.procedural_hash != new.procedural_hash { costs.insert(Cost::World); }
    let definitions_changed = !old.same_definitions(new);
    if definitions_changed { definition_costs(old, new, reg, &mut costs); }
    let all_of = |record: &Record, costs: &mut BTreeSet<Cost>| {
        costs.extend(record.parts.iter().filter_map(|(kind, _)| reg.parts.get(kind)).map(|known| known.cost));
    };
    for (row, record) in new.entities.iter().enumerate() {
        let Some(before) = old.row(&record.id.0) else {
            all_of(record, &mut costs);
            continue;
        };
        let was = &old.entities[before];
        if old.placed[before] != new.placed[row] || old.in_use[before] != new.in_use[row] {
            all_of(was, &mut costs);
            all_of(record, &mut costs);
        }
        for (kind, fields) in record.parts.iter() {
            let Some(known) = reg.parts.get(kind) else { continue };
            match was.parts.get(kind) {
                Some(before) if before != fields => costs.extend(fields_between(before, fields).into_iter().map(|field| known.cost_of(field))),
                None => drop(costs.insert(known.cost)),
                _ => {}
            }
        }
        for (kind, _) in was.parts.iter().filter(|(kind, _)| record.parts.get(kind).is_none()) {
            costs.extend(reg.parts.get(kind).map(|known| known.cost));
        }
    }
    for record in old.entities.iter().filter(|record| new.row(&record.id.0).is_none()) {
        all_of(record, &mut costs);
    }
    // (the rows both have, in another order)
    let was = old.entities.iter().filter(|r| new.row(&r.id.0).is_some()).map(|r| &r.id);
    let now = new.entities.iter().filter(|r| old.row(&r.id.0).is_some()).map(|r| &r.id);
    if !was.eq(now) {
        for record in &new.entities {
            all_of(record, &mut costs);
        }
    }
    (costs, definitions_changed)
}

impl Scene {
    /// Read the scene whose own file is `root`: every layer under it,
    /// composed and checked. No voxels, no GPU.
    pub fn read(root: &Path, reg: &Registry, over: &Overrides) -> Result<Scene> {
        Self::of(Stack::open(root, reg, over)?, reg, over).with_context(|| format!("the scene {}", root.display()))
    }

    /// As [`Scene::read`], of layers that are already open.
    pub fn of(stack: Stack, reg: &Registry, over: &Overrides) -> Result<Scene> {
        let stage = stack.compose(reg)?;
        let made = Self::derive(&stage, &stack, reg)?;
        let stores = StoredLayer::open(&stack, &stage)?;
        Ok(Scene {
            stores,
            clean_edit_budget: 32 << 20,
            detached_edits: Default::default(),
            session_state: Default::default(),
            hand_targets: made.hand_targets,
            reg: reg.clone(),
            inspection_revision: 1,
            definitions_revision: next_definitions_revision(),
            spatial: OnceCell::new(),
            mesh_catalog: Default::default(),
            rig_generation: Arc::new(()),
            placement_generation: Arc::new(()),
            entities: made.entities,
            world: made.world,
            sim: made.sim,
            roles: made.roles,
            materials: made.materials,
            effects: made.effects,
            audio: made.audio.into(),
            lamps: made.lamps,
            emitters: made.emitters,
            effects_version: 1,
            materials_version: 1,
            lamp_version: 1,
            env_version: 1,
            touched: BTreeSet::new(),
            notes: made.notes,
            env: made.env,
            start: made.start,
            anchor: over.anchor,
            no_far: over.no_far,
            generator: made.generator,
            generator_with: made.generator_with,
            near: OnceCell::new(),
            placement_boxes: Vec::new(),
            stack: SceneStack(Arc::new(stack)),
            stage,
        })
    }

    /// Everything that is made from a stage: the engine's values, the
    /// world of entities, what the scene says of its simulation. All of
    /// it is made whenever the stage is another - a layer changed, a
    /// place come or gone - which is what "the stage is the truth" costs
    /// in its plainest form: some tens of rows read again. (What is redone
    /// for one changed row alone is `Scene::set`'s.)
    pub(crate) fn derive(stage: &Stage, stack: &Stack, reg: &Registry) -> Result<Derived> {
        let world = stage.world()?;
        ensure!(
            world.voxel_m == voxel_engine::VOXEL_SIZE_M as f64,
            "the world's voxels are {} m; this engine's are {} m",
            world.voxel_m,
            voxel_engine::VOXEL_SIZE_M
        );
        ensure!((1..=12).contains(&world.depth), "a detailed tree {} levels deep", world.depth);
        if let Some(far) = &world.far {
            ensure!(far.voxel_m.is_finite() && far.voxel_m > world.voxel_m && (1..=12).contains(&far.depth), "a far tree of {} m voxels, {} levels deep", far.voxel_m, far.depth);
        }
        let materials = stage.materials(stack.built.materials.as_ref())?;
        let (_, kind, generator_with) = stage.generator()?;
        if let Some(check) = reg.generator_checks.get(kind.as_str()) {
            check(&generator_with, &world)?;
        }
        // (both are there: the stage was hashed with them)
        let generator = reg.generators.get(kind.as_str()).context("an unregistered generator")?.clone();

        let (env, start) = Self::lights(stage)?;
        // what it says of its simulation, and the parts its materials play
        let sim = Asked::of(stage, reg, &materials, stack.built.physics.clone())?;
        let roles = crate::sim::roles(stage, &materials)?;
        // its rows as entities, and of those what it has besides voxels
        let entities = crate::world::build(stage, reg)?;
        let made = crate::effects::build(stage, &entities, &stack.built)?;
        let mut notes = stage.notes.clone();
        notes.extend(made.notes);

        Ok(Derived {
            hand_targets: crate::hand::validate(stage, reg)?,
            entities,
            world,
            sim,
            roles,
            materials,
            effects: made.effects,
            audio: crate::audio::sources(stage)?,
            lamps: made.lamps,
            emitters: made.emitters,
            notes,
            env,
            start,
            generator,
            generator_with,
        })
    }

    /// The scene's light and where it starts: its sun and its air, with
    /// the exposure of the view it starts on; and that view.
    fn lights(stage: &Stage) -> Result<(Environment, Start)> {
        // (a scene that says nothing of its sun or its air has the engine's)
        let sun = stage.carrying::<Sun>()?.into_iter().next().map(|(_, sun)| sun).unwrap_or_default();
        let air = stage.carrying::<Air>()?.into_iter().next().map(|(_, air)| air).unwrap_or_default();
        let spawns = stage.carrying::<Spawn>()?;
        ensure!(spawns.len() == 1, "a scene starts at the one entity that carries Spawn; {} do", spawns.len());
        let spawn: &Record = spawns[0].0;
        let view: View = stage.part(spawn)?.unwrap_or_default();
        let start = Self::view_of(stage, stage.row(&spawn.id.0).context("the start's own row")?)?;
        Ok((environment(&sun, &air, &view), start))
    }

    /// The view an entity is: where it stands in the world, with what it
    /// stands on reckoned in, and how it looks.
    fn view_of(stage: &Stage, row: usize) -> Result<Start> {
        let view: View = stage.part(&stage.entities[row])?.unwrap_or_default();
        let (yaw_deg, pitch_deg) = stage.looks(row)?;
        Ok(Start { at: stage.placed(row).at, yaw_deg, pitch_deg, fov_deg: view.fov_deg })
    }

    pub(crate) fn plan_moved(&self, rows: &[usize]) -> Result<Option<crate::hand::Plan>> {
        let Some(near) = self.near.get() else {
            for &row in rows {
                let r = &self.stage.entities[row];
                if self.hand_targets.contains(&self.stage.id(row)) && r.parts.get(crate::kinds::Placed::NAME).is_some() {
                    crate::hand::check_pose(self.stage.placed(row), &r.id.0)?;
                }
            }
            return Ok(None);
        };
        let build = self.build();
        near.hand.prepare_rows(&self.stage, &self.reg, &build, self.world.voxel_m, Some(rows)).map(Some)
    }

    /// The input includes inactive placements to preserve the same cost
    /// notifications as a full composition. Only visible ones own geometry.
    pub(crate) fn plan_list_delta<'a>(
        &self,
        adding: bool,
        rows: impl Iterator<Item = (Id, &'a Record, crate::WorldTransform, &'a crate::kinds::Placed, bool)>,
    ) -> Result<Option<crate::hand::Delta>> {
        let mut rows = rows.peekable();
        if rows.peek().is_none() { return Ok(None); }
        let active = rows.filter_map(|(id, entity, pose, part, active)| active.then_some(Ok(crate::hand::Candidate {
            id, entity, pose, part: std::borrow::Cow::Borrowed(part),
        })));
        let mut visible = Vec::new();
        crate::hand::visible(&self.stage, &self.reg, adding, active, |item| visible.push(item))?;
        let ids: Vec<_> = visible.iter().map(|item| item.id).collect();
        let plan = match self.near.get().filter(|_| !ids.is_empty()) {
            Some(near) if adding => Some(near.hand.prepare_instances(
                &self.stage, &self.reg, &self.build(), self.world.voxel_m, None, visible.into_iter().map(Ok),
            )?),
            Some(near) => Some(near.hand.prepare_remove(&ids)),
            None => None,
        };
        Ok(Some(crate::hand::Delta { adding, ids, plan }))
    }

    pub(crate) fn publish_list_delta(&mut self, delta: Option<crate::hand::Delta>) {
        let Some(delta) = delta else { return };
        for id in delta.ids {
            let row = self.stage.number_rows[&id];
            if delta.adding {
                self.hand_targets.add(&self.stage, row);
            } else {
                self.hand_targets.remove(&self.stage, row);
            }
        }
        if let Some(plan) = delta.plan { self.publish_placements(plan); }
        self.touched.insert(Cost::Boxes);
    }

    pub(crate) fn publish_placements(&mut self, plan: crate::hand::Plan) {
        let boxes = self.near.get_mut().expect("a prepared placement source").hand.publish(plan);
        if !boxes.is_empty() {
            // Keep a stable identity across unchanged placements. Readers
            // from the same composed voxel source can outlive an edit.
            Arc::make_mut(&mut self.placement_generation);
        }
        for b in &boxes { self.voxels_changed(b.lo, b.hi); }
        self.placement_boxes.extend(boxes);
    }

    /// The stage is another: everything made from it is made again, and
    /// what that costs whoever runs the scene is kept for them
    /// ([`Scene::drain`]). Nothing of the scene is changed if anything of
    /// the new stage does not hold.
    pub(crate) fn restage(&mut self) -> Result<()> {
        let stage = self.stack.compose(&self.reg)?;
        let made = Self::derive(&stage, &self.stack, &self.reg)?;
        let (costs, definitions_changed) = changes_between(&self.stage, &stage, &self.reg);
        // A renderer or game may hold a live copy of each actor. Validate
        // bindings while we can still roll the layer back as one edit.
        let actors = costs.contains(&Cost::Reupload);
        let rigs = costs.contains(&Cost::Rig);
        if rigs || actors || costs.contains(&Cost::Markers) || costs.contains(&Cost::Formation) {
            if made.entities.try_read::<crate::crowd::Formation>().is_some() {
                crate::crowd::validate_edits(&stage, &made.materials)?;
            }
            if made.entities.try_read::<crate::animation::Animated>().is_some() {
                crate::animation::validate_edits(&stage)?;
            }
        }
        if (actors || costs.contains(&Cost::Mesh) || costs.contains(&Cost::Markers))
            && made.entities.try_read::<crate::mesh::MeshActor>().is_some() {
            self.mesh_catalog.validate_edits(&stage)?;
        }
        let reopen = costs.contains(&Cost::World);
        let hand_update = if !reopen && costs.contains(&Cost::Boxes) {
            let build = Build { materials: &made.materials, block: made.world.block, anchor: self.anchor, content: &self.stack.built.content };
            self.near.get().map(|near| near.hand.prepare(&stage, &self.reg, &build, made.world.voxel_m)).transpose()?
        } else { None };
        ensure!(!(self.playing() && reopen), "stop play to reopen the voxel world with these settings");
        let resimulate = reopen || (costs.contains(&Cost::Sim) && stage.defs != self.stage.defs);
        // An edit preview can be rebuilt before we commit anything. A
        // running game can have additional attached systems and live bodies.
        let mut replacement_near = None;
        let mut replacement_stores = if reopen { Some(StoredLayer::open(&self.stack, &stage)?) } else { None };
        let mut detached = Vec::new();
        if let (Some(stores), Some(old)) = (&mut replacement_stores, self.near.get()) {
            for (slot, source) in self.stores.iter().zip(old.voxels.authored_layers()) {
                if stores.iter().any(|s| s.store.same_file(&slot.store)) || slot.saved_revision == Some(source.revision()) { continue; }
                let edits = source.read(|layer| crate::edit_store::remap(layer, &self.materials, &self.materials))?;
                detached.push((slot.store.path().to_owned(), DetachedEdits {
                    store: slot.store.clone(), edits, materials: self.materials.clone(),
                    stamp: old.stamp(&self.stage, &self.reg)?.clone(),
                }));
            }
            // Unsaved edits survive a generator rebuild. Match authored
            // sources by backing store and remap material IDs by name.
            let mut layers = Vec::with_capacity(stores.len());
            for slot in stores {
                let existing = self.stores.iter().position(|s| s.store.same_file(&slot.store));
                let layer = match existing {
                    Some(i) => {
                        slot.store = self.stores[i].store.clone();
                        let source = old.voxels.authored_layers().nth(i).unwrap();
                        source.read(|layer| {
                            slot.inherit(&self.stores[i], source.revision());
                            crate::edit_store::remap(layer, &self.materials, &made.materials)
                        })?
                    }
                    None => if let Some(saved) = self.detached_edits.get(slot.store.path()) {
                        slot.store = saved.store.clone();
                        slot.needs_write();
                        crate::edit_store::remap(&saved.edits, &saved.materials, &made.materials)?
                    } else { slot.store.load(&made.materials, self.clean_edit_budget)? },
                };
                layers.push((layer, slot.ground, slot.standing));
            }
            let build = Build { materials: &made.materials, block: made.world.block, anchor: self.anchor, content: &self.stack.built.content };
            replacement_near = Some(Near::make(&made.generator, &made.generator_with, &made.world, &build, &stage, &self.reg, false, layers)?);
        }
        if resimulate && (self.session_state.active() || (!self.playing() && self.session_state.preview)) {
            ensure!(!self.playing(), "stop play to rebuild the simulation with these definitions");
            let preview = if made.sim.any() {
                let voxels = if reopen {
                    let build = Build { materials: &made.materials, block: made.world.block, anchor: self.anchor, content: &self.stack.built.content };
                    if replacement_near.is_none() {
                        let layers = self.load_edits(replacement_stores.as_ref().unwrap(), &made.materials)?;
                        replacement_near = Some(Near::make(&made.generator, &made.generator_with, &made.world, &build, &stage, &self.reg, false, layers)?);
                    }
                    replacement_near.as_ref().unwrap().voxels.edits()
                } else {
                    self.voxels()?
                };
                let liquid = made.roles.iter().find(|(name, _)| name == crate::kinds::SHEET_LIQUID).map(|(_, id)| *id);
                Some(made.sim.build(&stage, &self.reg, &made.materials, &voxels, liquid)?)
            } else { None };
            self.session_state.replace_preview(preview);
        } else if costs.contains(&Cost::Sim) {
            self.session_state.sync(&stage)?;
        }
        if let Some(plan) = hand_update {
            self.publish_placements(plan);
        }
        self.hand_targets = made.hand_targets;
        self.stage = stage;
        if definitions_changed { self.definitions_revision = next_definitions_revision(); }
        self.spatial.take();
        self.inspection_revision = self.inspection_revision.wrapping_add(1);
        self.entities = made.entities;
        self.world = made.world;
        self.sim = made.sim;
        self.roles = made.roles;
        if rigs || reopen { self.rig_generation = Arc::new(()); }
        if self.materials.gpu_bytes() != made.materials.gpu_bytes() {
            self.materials_version = self.materials_version.wrapping_add(1);
        }
        self.materials = made.materials;
        self.notes = made.notes;
        self.start = made.start;
        self.generator = made.generator;
        self.generator_with = made.generator_with;
        if costs.contains(&Cost::Effects) || costs.contains(&Cost::CloudBake) {
            self.effects_version += 1;
        }
        self.replace_lamps(made.lamps);
        self.set_audio(made.audio);
        self.effects = made.effects;
        self.emitters = made.emitters;
        self.new_env(made.env);
        if costs.contains(&Cost::World) {
            // (the source of its voxels is made of rows that are no
            // longer what they were: the next to ask is given one made
            // of the rows as they are. Whoever holds the old one, or
            // trees built of it, is told by `drain`.)
            self.near = replacement_near.map(OnceCell::from).unwrap_or_default();
            self.stores = replacement_stores.unwrap();
            for s in &self.stores { self.detached_edits.remove(s.store.path()); }
            self.detached_edits.extend(detached);
        }
        self.touched.extend(costs);
        Ok(())
    }

    /// The environment as it now comes out: counted as another if it is.
    pub(crate) fn new_env(&mut self, env: Environment) {
        let bits = |e: &Environment| [e.sun_dir.x, e.sun_dir.y, e.sun_dir.z, e.sun_radius, e.sun_intensity, e.haze, e.haze_height, e.exposure].map(f32::to_bits);
        if bits(&env) != bits(&self.env) || env.backdrop != self.env.backdrop
            || env.ground_albedo != self.env.ground_albedo || env.mist != self.env.mist
            || env.ambient_gain != self.env.ambient_gain || env.sky_tint != self.env.sky_tint
            || env.cirrus != self.env.cirrus || env.cirrus_offset_m != self.env.cirrus_offset_m
        {
            self.env_version += 1;
        }
        self.env = env;
    }

    /// The effects made again from the stage and the world as they stand
    /// (after a part was set in place), and counted as another.
    pub(crate) fn remake_effects(&mut self) -> Result<()> {
        let made = crate::effects::build(&self.stage, &self.entities, &self.stack.built)?;
        self.replace_lamps(made.lamps);
        self.effects = made.effects;
        self.emitters = made.emitters;
        self.effects_version += 1;
        Ok(())
    }

    fn replace_lamps(&mut self, mut lamps: crate::effects::Lamps) {
        // Keep the generated tail across a recompose. Authored splices
        // likewise operate only on positions before this tail.
        lamps.values.extend_from_slice(&self.lamps.values[self.lamps.ids.len()..]);
        if self.lamps.values != lamps.values {
            self.lamp_version = self.lamp_version.wrapping_add(1);
        }
        self.lamps = lamps;
    }

    /// All changed light IDs still resolve here. Publish one revision for the
    /// whole command even when several active lights move into or out of view.
    pub(crate) fn splice_lights(
        &mut self,
        adding: bool,
        mut changes: Vec<(Id, Option<voxel_engine::local_light::PointLight>)>,
    ) {
        use crate::stack::structural::Rows;
        if changes.is_empty() { return; }
        self.effects_version += 1;
        self.touched.insert(Cost::Effects);
        let row = |id: &Id| self.stage.number_rows[id];
        changes.sort_unstable_by_key(|(id, _)| row(id));
        if adding {
            changes.retain(|(_, light)| light.is_some());
            if changes.is_empty() { return; }
            let slots = Rows::new(changes.iter().enumerate().map(|(i, (id, _))| {
                self.lamps.ids.binary_search_by_key(&row(id), row).expect_err("new active light") + i
            }));
            slots.insert(&mut self.lamps.ids, changes.iter().map(|&(id, _)| id));
            slots.insert(&mut self.lamps.values, changes.into_iter().map(|(_, light)| light.unwrap()));
        } else {
            let slots = Rows::new(changes.iter().filter_map(|(id, _)|
                self.lamps.ids.binary_search_by_key(&row(id), row).ok()));
            if slots.take(&mut self.lamps.ids).is_empty() { return; }
            slots.take(&mut self.lamps.values);
        }
        self.lamp_version = self.lamp_version.wrapping_add(1);
    }

    /// Active light membership and file order have stayed the same.
    pub(crate) fn move_lights(&mut self, values: Vec<(Id, Option<voxel_engine::local_light::PointLight>)>) {
        if values.is_empty() { return; }
        let row = |id: &Id| self.stage.number_rows[id];
        let mut changed = false;
        for (id, light) in values {
            let Some(light) = light else { continue };
            let i = self.lamps.ids.binary_search_by_key(&row(&id), row).expect("existing active light");
            changed |= self.lamps.values[i] != light;
            self.lamps.values[i] = light;
        }
        if changed { self.lamp_version = self.lamp_version.wrapping_add(1); }
        self.effects_version += 1;
        self.touched.insert(Cost::Effects);
    }

    /// The light and the start made again from the stage as it stands.
    pub(crate) fn remake_lights(&mut self) -> Result<()> {
        let (env, start) = Self::lights(&self.stage)?;
        self.start = start;
        self.new_env(env);
        Ok(())
    }

    /// A lens edit on the active spawn changes two derived values. The camera
    /// pose, sun and air do not depend on either lens field.
    pub(crate) fn update_spawn_lens(&mut self, row: usize) -> Result<()> {
        let record = &self.stage.entities[row];
        if self.stage.in_use(row) && record.parts.get(Spawn::NAME).is_some() {
            let lens: View = self.stage.part(record)?.unwrap_or_default();
            self.start.fov_deg = lens.fov_deg;
            self.new_env(Environment { exposure: lens.exposure, ..self.env });
        }
        Ok(())
    }

    pub fn name(&self) -> &str {
        &self.stage.name
    }

    /// What the scene's layers came to.
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// Freeze the authored layers for a background dependency scan.
    /// Current edits are included even when the scene has never been saved
    /// since loading. The expensive composition, file reads and walking
    /// of inactive places happen in [`crate::assets::AssetScan::run`].
    pub fn plan_asset_index(&self) -> crate::assets::AssetScan {
        crate::assets::AssetScan {
            anchor: self.anchor,
            stack: self.stack.0.clone(),
            registry: self.reg.clone(),
        }
    }

    /// Its layers.
    pub fn stack(&self) -> &Stack {
        &self.stack
    }

    /// What its files may name: the registry it was read with.
    pub fn registry(&self) -> &Registry {
        &self.reg
    }

    /// What its files said that came to nothing or could not be read.
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    /// The scene's own world of entities: one for each of its rows,
    /// found by the row's id, with its parts of the kinds this build
    /// knows as components (`world.rs`). On the thread that opened the
    /// scene.
    pub fn world(&self) -> &voxel_ecs::ecs::World {
        &self.entities
    }

    /// The number the entity of this id is found by, if there is one.
    pub fn id(&self, id: &str) -> Option<Id> {
        self.stage.row(id).map(|row| self.stage.id(row))
    }

    /// The id, as files write it, of the entity this number is.
    pub fn id_text(&self, id: Id) -> Option<&IdText> {
        self.row_of(id).map(|row| &self.stage.entities[row].id)
    }

    /// Which row of the stage the entity of this number is.
    pub fn row_of(&self, id: Id) -> Option<usize> {
        self.stage.number_rows.get(&id).copied()
    }

    /// One entity's part of a kind, as its own type: read from the
    /// scene's world.
    pub fn typed<T: Part>(&self, id: Id) -> Option<std::cell::Ref<'_, T>> {
        self.entities.get::<T>(self.entities.by_id(id)?)
    }

    /// Every entity of the scene, in the order of its rows.
    pub fn list(&self) -> impl Iterator<Item = Row<'_>> {
        self.stage.entities.iter().enumerate().map(|(row, record)| {
            let (layer, generated) = self.stage.defined_in(row);
            Row {
                id: &record.id,
                number: self.stage.id(row),
                name: &record.name,
                parent: record.parent.as_ref(),
                tags: &record.tags,
                kinds: record.parts.iter().map(|(kind, _)| kind).collect(),
                layer,
                generated,
                off: record.off,
                in_use: self.stage.in_use(row),
            }
        })
    }

    /// Advances when composed entity rows or their component fields change.
    pub fn inspection_revision(&self) -> u64 { self.inspection_revision }

    /// Identity of the current definition tables and their source layers.
    /// Editing an entity leaves this alone. Reopening a scene always gives
    /// a fresh identity, even if its inspection counter starts over.
    pub fn definitions_revision(&self) -> u64 { self.definitions_revision }

    /// The definitions of a kind that are in use, in their order.
    pub fn defs(&self, kind: &str) -> impl Iterator<Item = (&str, &Fields)> {
        self.stage.defs.get(self.reg.called(kind)).into_iter().flat_map(|rows| rows.iter())
    }

    /// A row with every field of its kind written out, those it leaves
    /// to the kind's defaults among them: what an inspector shows. (Of a
    /// kind this build does not read: the fields as they are written.)
    pub fn get(&self, target: &Target, kind: &str) -> Option<Fields> {
        let kind = self.reg.called(kind);
        let (fields, known) = match target {
            Target::Entity(id) => (self.stage.entity(&id.0)?.parts.get(kind)?, self.reg.part_kind(kind)),
            Target::Def(def, name) => {
                let def = self.reg.called(def);
                (self.stage.defs.get(def)?.get(name)?, self.reg.def_kind(def))
            }
        };
        Some(known.and_then(|known| (known.full)(fields).ok()).unwrap_or_else(|| fields.clone()))
    }

    /// The view an entity is, if it carries one: where a camera on it
    /// stands and how it looks.
    pub fn view(&self, id: &str) -> Result<Option<Start>> {
        let Some(row) = self.stage.row(id) else { return Ok(None) };
        if self.stage.entities[row].parts.get(View::NAME).is_none() {
            return Ok(None);
        }
        Self::view_of(&self.stage, row).map(Some)
    }

    /// The scene's guided tour: its entities in use that carry `Tour`,
    /// in the order they say.
    pub fn tour(&self) -> Result<Vec<TourStop>> {
        let mut stops = Vec::new();
        for (record, tour) in self.stage.carrying::<Tour>()? {
            let view = Self::view_of(&self.stage, self.stage.row(&record.id.0).context("the stop's own row")?)?;
            stops.push((
                tour.order,
                TourStop {
                    caption: tour.caption,
                    pos: view.at,
                    yaw_deg: view.yaw_deg,
                    pitch_deg: view.pitch_deg,
                    stay_s: tour.stay_s,
                    walk_m_s: tour.walk_m_s,
                    turn_deg_s: tour.turn_deg_s,
                    on_foot: tour.on_foot,
                },
            ));
        }
        // (two that say one place among the stops keep the order of
        // their rows)
        stops.sort_by_key(|(order, _)| *order);
        Ok(stops.into_iter().map(|(_, stop)| stop).collect())
    }

    /// Original voxel grid of an authored placement, before its world rotation and scale.
    pub fn placed_model_grid(&self, id: Id) -> Result<Option<voxel_engine::source::PrefabGrid>> {
        Ok(self.near()?.hand.source_grid(id))
    }

    /// Capture raster inputs for an expensive proposed transform without publishing it.
    pub fn prepare_model_pose(&self, id: Id, local: &Transform) -> Result<Option<crate::ModelPoseJob>> {
        let row = self.row_of(id).context("pose target is missing")?;
        let Some(near) = self.near.get() else { return Ok(None) };
        near.hand.pose_job(&self.stage, row, local, self.world.voxel_m, &self.hand_targets, self.inspection_revision)
    }

    pub(crate) fn capture_pose_models(&self, id: Id) -> crate::hand::PoseModels {
        self.near.get().and_then(|near| self.row_of(id).map(|r| {
            near.hand.current_models(&self.stage, r, &self.hand_targets)
        })).unwrap_or_default()
    }

    pub(crate) fn with_pose_models<T>(&mut self, mut models: crate::hand::PoseModels,
                                      apply: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if let Some(near) = self.near.get_mut() { near.hand.swap_pose_models(&mut models); }
        let result = apply(self);
        if let Some(near) = self.near.get_mut() { near.hand.swap_pose_models(&mut models); }
        result
    }

    /// Publish a completed worker result through the ordinary transactional scene update.
    /// A stale result leaves the scene untouched.
    pub fn apply_model_pose(&mut self, pose: crate::PreparedModelPose) -> Result<bool> {
        if self.inspection_revision != pose.revision
            || !self.near.get().is_some_and(|near| near.hand.matches_pose_sources(&pose.models)) {
            return Ok(false);
        }
        self.with_pose_models(pose.models, |scene| scene.set(pose.id, &pose.local))?;
        Ok(true)
    }

    /// Occupied placement grid bounds in absolute metres, including the rotated model's pivot.
    pub fn placed_bounds(&self, id: Id) -> Result<Option<Bounds>> {
        let voxel = self.world.voxel_m;
        Ok(self.near()?.hand.selected_bounds(id).map(|b| Bounds {
            lo: b.lo.map(|p| p as f64 * voxel),
            hi: b.hi.map(|p| (p as f64 + 1.) * voxel),
        }))
    }

    /// The box an entity takes up in the world: every box its parts'
    /// kinds give it, as one. None: it has no part that has a size.
    pub fn bounds(&self, id: &str) -> Option<Bounds> {
        let row = self.stage.row(id)?;
        self.component_bounds(row)
    }

    pub(crate) fn component_bounds(&self, row: usize) -> Option<Bounds> {
        let at = self.stage.placed(row);
        self.stage.entities[row]
            .parts
            .iter()
            .filter_map(|(kind, fields)| Some((self.reg.part_kind(kind)?.bounds?)(fields, &at)))
            .reduce(Bounds::with)
    }

    /// What has been changed since this was last asked, by what each
    /// change costs whoever runs the scene (`registry::Cost`): the
    /// costliest last. The scene itself is already as its rows say -
    /// its effects, its environment, its materials, its simulation the
    /// next time one is asked for, the source of its voxels the next
    /// time that is. What is told here is what the caller holds of it:
    /// a cloud volume to work out again, a table on the graphics card,
    /// a simulation running, trees built.
    pub fn drain(&mut self) -> Vec<Cost> {
        std::mem::take(&mut self.touched).into_iter().filter(|cost| *cost != Cost::Nothing).collect()
    }

    /// Includes voxel-only edits and retained writes from unloaded layers.
    /// Reading this never constructs the streaming world or opens any pages.
    pub fn has_unsaved_changes(&self) -> bool {
        self.stack.has_unsaved_changes() || !self.detached_edits.is_empty()
            || self.near.get().is_some_and(|n| n.voxels.authored_layers().zip(&self.stores)
                .any(|(source, slot)| slot.saved_revision != Some(source.revision())))
    }

    /// Write every layer that has been changed to its file, in the
    /// writer's one spelling (`write.rs`); the files written. A layer
    /// nothing has changed is not touched.
    pub fn save(&mut self) -> Result<Vec<PathBuf>> {
        self.edit_storage_status()?;
        let mut written = Vec::new();
        if let Some(near) = self.near.get() {
            for (source, slot) in near.voxels.authored_layers().zip(&mut self.stores) {
                if slot.saved_revision == Some(source.revision()) { continue; }
                let stamp = near.stamp(&self.stage, &self.reg)?;
                let base = slot.store.generation(stamp);
                let (revision, shapes, regions, changed_only) = source.read(|edits| {
                    let changes = base.map(|g| edits.try_stored_changes(g)).transpose()?.flatten();
                    let changed_only = changes.is_some();
                    let regions = match changes { Some(regions) => regions, None => edits.try_stored_regions()? };
                    Ok::<_, anyhow::Error>((source.revision(), edits.stored_shapes(), regions, changed_only))
                })?;
                // Compression and I/O run after releasing the streaming source.
                written.extend(slot.store.save(shapes, regions, stamp, &self.materials, changed_only)?);
                if let Some(g) = slot.store.generation(stamp) { source.mark_archive_saved(revision, g); }
                slot.wrote(revision);
            }
        }
        while let Some(mut entry) = self.detached_edits.first_entry() {
            let held = entry.get_mut();
            written.extend(held.store.save(held.edits.stored_shapes(), held.edits.try_stored_regions()?, &held.stamp, &held.materials, false)?);
            entry.remove();
        }
        written.extend(self.stack.save(&self.reg)?);
        Ok(written)
    }

    /// Write one layer of the stack to its file whether or not it has
    /// been changed: the file is then the layer in the writer's
    /// spelling. (Not a layer kept by hand, nor one that code makes.)
    pub fn write(&mut self, layer: usize) -> Result<()> {
        self.stack.write(layer, &self.reg)
    }

    /// Changes are written to this layer of the stack from now on
    /// (`Stack::layers`; at first: the scene's own file).
    pub fn set_target(&mut self, layer: usize) -> Result<()> {
        self.stack.set_target(layer)
    }

    /// The scene's places, and whether each is resident.
    pub fn places(&self) -> Vec<&Place> {
        self.stack.places().map(|(_, place)| place).collect()
    }

    /// Resolve a saved id through place headers without loading their
    /// layers. Members of a linked instance share its place. The caller
    /// should verify the actual member after loading that layer.
    pub fn place_for_entity(&self, id: &str) -> Option<&Place> {
        let mut instance = None;
        for (_, place) in self.stack.places() {
            if place.head.entities.iter().any(|row| row.0 == id) {
                return Some(place);
            }
            if place.head.instances.iter().any(|root| {
                id.strip_prefix(&root.0).is_some_and(|tail| tail.starts_with('/'))
            }) {
                instance = Some(place);
            }
        }
        instance
    }

    /// Make the place of this name resident - its file read, its rows in
    /// the stage, and whatever waited for it laid over them - or let it
    /// go.
    pub fn set_resident(&mut self, name: &str, resident: bool) -> Result<()> {
        let (layer, was) = self.stack.places().find(|(_, place)| place.head.name == name).map(|(i, place)| (i, place.resident)).with_context(|| format!("the scene has no place \"{name}\""))?;
        if was == resident {
            return Ok(());
        }
        self.stack.set_resident(layer, resident, &self.reg)?;
        self.restage().or_else(|e| {
            // (it does not hold with the place as it now is: as it was)
            self.stack.set_resident(layer, was, &self.reg)?;
            Err(e.context(format!("the place \"{name}\"")))
        })
    }

    /// The places within reach of where the scene is looked at from are
    /// made resident, and those well out of it let go: a place comes
    /// when the eye is within `reach_m` of its box (its own `reach`,
    /// where its header says one), and goes when the eye is half as far
    /// again from it - so that one stood at the edge of does not come
    /// and go with every step. What came (true) and went, by name.
    pub fn keep_resident_about(&mut self, eye: [f64; 3], reach_m: f64) -> Result<Vec<(String, bool)>> {
        let mut changed = Vec::new();
        let places: Vec<(String, f64, f64, bool)> =
            self.stack.places().map(|(_, place)| (place.head.name.clone(), place.head.distance(eye), place.head.reach.unwrap_or(reach_m), place.resident)).collect();
        for (name, away, reach, resident) in places {
            let wanted = if resident { away <= 1.5 * reach } else { away <= reach };
            if wanted != resident {
                self.set_resident(&name, wanted)?;
                changed.push((name, wanted));
            }
        }
        Ok(changed)
    }

    /// The world's frame: its `world` row.
    pub fn frame(&self) -> &WorldDef {
        &self.world
    }

    /// Changes whenever the renderer needs a new material table.
    pub fn materials_version(&self) -> u64 {
        self.materials_version
    }

    pub fn materials(&self) -> &MaterialRegistry {
        &self.materials
    }

    /// The byte of the material of this name.
    pub fn material(&self, name: &str) -> Option<u8> {
        material_id(&self.materials, name)
    }

    /// The byte of the material that plays this part in the scene, if the
    /// scene gives the part to one (its `role` rows): "sheet-liquid" is
    /// what the liquid that lies in sheets is.
    pub fn role(&self, name: &str) -> Option<u8> {
        self.roles.iter().find(|(role, _)| role == name).map(|(_, id)| *id)
    }

    /// Does the scene name a simulation at all (has it `sim` rows)?
    pub fn simulates(&self) -> bool {
        self.sim.any()
    }

    /// Whether the initial simulation has authored entities to show.
    pub fn has_sim_entities(&self) -> bool {
        self.stage.entities.iter().enumerate().any(|(i, row)| {
            self.stage.in_use(i) && row.parts.iter().any(|(name, _)| {
                self.reg.part_kind(name).is_some_and(|kind| kind.home == crate::Home::Sim)
            })
        })
    }

    /// The parts of its simulation, in the order they are added.
    pub fn sim_parts(&self) -> Vec<&str> {
        self.sim.parts()
    }

    /// The scene's simulation: the parts its `sim` table names, of the
    /// scene's own voxels ([`Scene::voxels`]) and materials, with the
    /// kinds of body it has to spawn and the place the boxes of world it
    /// changes are left. Not yet stepped, and nothing in it but the
    /// world. All of it from the scene as it was read when it was opened;
    /// each call makes another, of the same world.
    pub fn simulation(&self) -> Result<Simulation> {
        self.sim
            .build(&self.stage, &self.reg, &self.materials, &self.voxels()?, self.role(crate::kinds::SHEET_LIQUID))
            .with_context(|| format!("the simulation of the scene \"{}\"", self.name()))
    }

    /// Sun and air, with the start view's exposure: as the scene's rows
    /// say now.
    pub fn env(&self) -> Environment {
        self.env
    }

    /// A count that moves when [`Scene::env`] comes to be another: what
    /// whoever draws the scene keeps beside the one it was handed, to
    /// know without comparing when to take it again.
    pub fn env_version(&self) -> u64 {
        self.env_version
    }

    /// What the scene has besides voxels, as its rows say now: what its
    /// maker handed over whole, if anything was, and after it what its
    /// rows make (`effects.rs`).
    pub fn effects(&self) -> &Effects {
        &self.effects
    }

    /// Active spatial sources. The same allocation is retained until the authored
    /// audio changes, so silent frames need no audio scan or asset loading.
    pub fn audio(&self) -> &Arc<[voxel_audio::Source]> { &self.audio }

    pub(crate) fn set_audio(&mut self, sources: Vec<voxel_audio::Source>) {
        if self.audio.as_ref() != sources { self.audio = sources.into(); }
    }

    /// Replace this scene's extra runtime lights, e.g. a window of
    /// procedural buildings, without authoring entities or dirtying files.
    /// These follow authored lights in [`Self::local_lights`]. An empty
    /// slice removes the whole batch. Invalid input preserves both the
    /// existing batch and its revision. Loading a new scene starts empty.
    pub fn set_generated_lights(&mut self, lights: &[voxel_engine::local_light::PointLight]) -> Result<()> {
        let start = self.lamps.ids.len();
        if &self.lamps.values[start..] == lights { return Ok(()); }
        for light in lights { light.validate()?; }
        self.lamps.values.truncate(start);
        self.lamps.values.extend_from_slice(lights);
        self.lamp_version = self.lamp_version.wrapping_add(1);
        Ok(())
    }

    /// Enabled local lights in absolute world metres, and a revision that
    /// changes when their radiance, radius or resolved world transform does.
    pub fn local_lights(&self) -> (u64, &[voxel_engine::local_light::PointLight]) {
        (self.lamp_version, &self.lamps.values)
    }

    /// A count that moves when [`Scene::effects`] has been made again
    /// from rows that changed. (It is beside the effects and not handed
    /// back with them, so that whoever only reads them goes on reading
    /// them as before.)
    pub fn effects_version(&self) -> u64 {
        self.effects_version
    }

    /// Whose each emitter of [`Scene::effects`] is, in their order: the
    /// id of the entity that carries it, or none for one handed over
    /// whole. Kept beside the effects by whoever draws them; when the
    /// effects have been made again, the two lists say where each
    /// emitter has gone ([`crate::effects::emitters_moved`]), which is
    /// what the particles are to be told.
    pub fn emitters(&self) -> &[Option<IdText>] {
        &self.emitters
    }

    pub fn start(&self) -> &Start {
        &self.start
    }

    /// Where the world is built around, metres: where whoever opened the
    /// scene said, or where it starts.
    pub fn anchor(&self) -> [f64; 3] {
        self.anchor.unwrap_or(self.start.at)
    }

    /// What a maker of the scene handed over whole, by its type: the
    /// door for a pack's own code to what only it knows the type of.
    pub fn content<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        content_of(&self.stack.built.content)
    }

    pub(crate) fn build(&self) -> Build<'_> {
        Build { materials: &self.materials, block: self.world.block, anchor: self.anchor, content: &self.stack.built.content }
    }

    /// Placeable names in a model definition, including individual members of
    /// generated model sets. Read through the same source and pivot as placement.
    pub fn placement_models(&self, name: &str) -> Result<Vec<(String, voxel_engine::source::PrefabGrid)>> {
        self.stage.model_ref(name)?.placement_grids(name, &self.reg, &self.build())
    }

    /// Bake a model for off-screen inspection or a game-specific CPU
    /// query. Use a member name returned by `placement_models` for sets.
    pub fn bake_model(&self, name: &str) -> Result<voxel_engine::place::VoxelModel> {
        let (source, member) = crate::hand::model_member(&self.stage, name)?;
        source.dense_member(name, member, &self.reg, &self.build())
    }

    /// Report an I/O or integrity failure recorded by the streaming voxel source.
    /// Does not open or read pages that have not been requested.
    pub fn edit_storage_status(&self) -> Result<()> {
        if let Some(near) = self.near.get() {
            for source in near.voxels.authored_layers() { source.read(EditLayer::archive_status)?; }
            if self.playing() { near.voxels.edits().read(EditLayer::archive_status).context(crate::SessionVoxelRead)?; }
        }
        Ok(())
    }

    pub(crate) fn session_edit_page_budget(&self) -> usize { self.clean_edit_budget }

    /// Limit retained decoded clean authored pages per edit layer (default 32 MiB). Applies immediately
    /// to resident layers and to layers subsequently opened by this scene.
    pub fn set_edit_page_budget(&mut self, bytes_per_layer: usize) {
        self.clean_edit_budget = bytes_per_layer;
        if let Some(near) = self.near.get() {
            for source in near.voxels.authored_layers() { source.set_clean_budget(bytes_per_layer); }
            if self.playing() { near.voxels.edits().set_clean_budget(bytes_per_layer); }
        }
    }

    fn load_edits(&self, stores: &[StoredLayer], materials: &MaterialRegistry) -> Result<Vec<(EditLayer, bool, bool)>> {
        stores.iter().map(|s| Ok((s.store.load(materials, self.clean_edit_budget)?, s.ground, s.standing))).collect()
    }

    /// Old walking writers included every installed pack, even for worlds
    /// made entirely by the core registry. Only substitute a historical
    /// dormant-pack stamp when we can identify all code this scene uses.
    fn walking_uses_only_core(&self) -> Result<bool> {
        use crate::file::LayerRef;
        use crate::kinds::{LayerDef, LayerIs, ModelDef, ModelRef, PlacementBy};
        use crate::registry::pack_of;

        // An unloaded place's header doesn't list all its dependencies.
        if self.stack.places().any(|(_, place)| !place.resident)
            || self.stage.needs.iter().any(|pack| pack != "core")
            || self.stack.layers().iter().flat_map(|layer| &layer.layers)
                .any(|layer| matches!(layer, LayerRef::Made { by, .. } if pack_of(by) != "core")) {
            return Ok(false);
        }
        static CORE: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();
        let core = CORE.get_or_init(Registry::core);
        let same_kind = |a: Option<&crate::Kind>, b: Option<&crate::Kind>|
            matches!((a, b), (Some(a), Some(b)) if a.type_name == b.type_name);
        // "sim" is a table of named subsystems, not a registered definition type.
        if self.stage.defs.iter().any(|(kind, _)| kind != crate::sim::TABLE && !same_kind(self.reg.def_kind(kind), core.def_kind(kind)))
            || self.stage.entities().iter().flat_map(|row| row.parts.iter())
                .any(|(kind, _)| !same_kind(self.reg.part_kind(kind), core.part_kind(kind)))
            || self.sim.parts().iter().any(|name| !core.subsystems.contains_key(name)) {
            return Ok(false);
        }
        for (_, layer) in self.stage.defs_of::<LayerDef>()? {
            match layer.is {
                LayerIs::Generator { kind, .. } | LayerIs::Placed { by: PlacementBy::Rule { kind, .. }, .. }
                    if pack_of(&kind) != "core" => return Ok(false),
                _ => {}
            }
        }
        Ok(self.stage.defs_of::<ModelDef>()?.iter().all(|(_, model)|
            !matches!(&model.from, ModelRef::Made { by, .. } if pack_of(by) != "core")))
    }

    /// Canonical walking-game compatibility key for the freshly opened scene.
    pub fn game_save_basis(&self) -> Result<u64> {
        self.check_game_save_basis(None)
    }

    /// Validate a saved key before Play and return the key for future saves.
    /// All candidate hashes consume the same external model and edit inputs.
    pub fn check_game_save_basis(&self, saved: Option<u64>) -> Result<u64> {
        // Stable walking-world epoch. Changing collision, world sampling or
        // solver semantics incompatibly requires a new epoch and a migration
        // or removal of old aliases. A lossless render layout change does not.
        // The first prefix preserves eeba886's byte-exact v1 checkpoints. The
        // second is the one prior writer, d40e3de, with equivalent geometry.
        const WALKING_WORLD: [u64; 2] = [0x4c56_5758_0008, 0xd51e_1519_e0e5_4b92];
        const LEGACY_SPARSE_WORLD: [u64; 2] = [0x4c56_5758_0009, 0x8dd4_507b_9de2_9584];
        ensure!(!self.playing(), "compute the save basis before starting Play");
        // v1 installed Alpine in every CLI registry. Keep its original wire
        // value on core-only scenes, plus the one later value we shipped.
        const ORIGINAL_ALPINE: u64 = 0x16d5_a03a_4b29_8d21;
        const FOREST_MEMO_ALPINE: u64 = 0x07ee_ef5c_56e5_faf6;
        let dormant_alpine = self.reg.packs.contains_key("alpine") && self.walking_uses_only_core()?;
        let mut keys = Vec::new();
        for prefix in [WALKING_WORLD].into_iter().chain(saved.map(|_| LEGACY_SPARSE_WORLD)) {
            let mut key = KeyHasher::new();
            key.str(self.name());
            key.u64(self.stage.what_decides_voxels(&self.reg, self.stack.built.materials.as_ref(), prefix)?);
            self.sim.hash_walking_physics(&self.materials, &mut key)?;
            let mut add_pack_rows = |alpine_stamp: Option<u64>| {
                let mut candidate = key.clone();
                for (&name, pack) in &self.reg.packs {
                    // The generator itself is already hashed by what_decides_voxels.
                    // A project can also depend on a library explicitly.
                    if self.reg.generator_packs.contains(name) && !self.stage.needs.iter().any(|needed| needed == name) {
                        continue;
                    }
                    candidate.str(name);
                    candidate.u64(if name == "alpine" { alpine_stamp.unwrap_or(pack.fingerprint) } else { pack.fingerprint });
                }
                keys.push(candidate);
            };
            add_pack_rows(dormant_alpine.then_some(ORIGINAL_ALPINE));
            if dormant_alpine && saved.is_some() && prefix == WALKING_WORLD {
                add_pack_rows(Some(FOREST_MEMO_ALPINE));
            }
        }
        for (kind, defs) in self.stage.defs.iter() {
            for key in &mut keys { key.str(kind); key.u64(defs.len() as u64); }
            for (name, fields) in defs.iter() {
                let fields = fields.text();
                for key in &mut keys { key.str(name); key.str(&fields); }
                if kind == "model" {
                    if let crate::kinds::ModelRef::File(path) = self.stage.model_ref(name)? {
                        let bytes = std::fs::read(&path)
                            .with_context(|| format!("reading model {} for the game save", path.display()))?;
                        let content = crate::place::hash_of(&bytes);
                        for key in &mut keys { key.u64(content); }
                    }
                } else if kind == "mesh" {
                    let path = crate::mesh::source_path(&self.stage, name)?;
                    let bytes = crate::mesh::read_source(&path)?;
                    let content = crate::place::hash_of(&bytes);
                    for key in &mut keys { key.u64(content); }
                }
            }
        }
        for (i, row) in self.stage.entities().iter().enumerate() {
            let record = crate::write::record_text(row, None);
            for key in &mut keys { key.str(&record); key.value(&self.stage.in_use(i)); }
        }
        for (_, place) in self.stack.places() {
            for key in &mut keys { key.str(&place.head.hash); key.value(&place.resident); }
        }
        for store in &self.stores {
            let index = store.store.index_hash();
            for key in &mut keys { key.str(&store.name); key.value(&index); }
        }
        if let Some(saved) = saved {
            ensure!(keys.iter().any(|key| key.finish() == saved),
                "save and authored scene differ, including layers, models or overrides");
        }
        Ok(keys[0].finish())
    }

    /// The detailed tree's source, made when first asked for.
    fn near(&self) -> Result<&Near> {
        if self.near.get().is_none() {
            let near = Near::make(&self.generator, &self.generator_with, &self.world, &self.build(), &self.stage, &self.reg, self.stack.playing(), self.load_edits(&self.stores, &self.materials)?)?;
            for slot in self.stores.iter().filter(|s| s.store.exists()) {
                if let Some(note) = slot.store.ground_note(near.stamp(&self.stage, &self.reg)?) { log::warn!("{note}"); }
            }
            let _ = self.near.set(near);
        }
        Ok(self.near.get().expect("just set"))
    }

    /// What the generator can say of its ground, if anything.
    pub fn terrain(&self) -> Result<Option<Arc<dyn Terrain>>> {
        Ok(self.near()?.ground.terrain.clone())
    }

    /// The writable top layer. A simulation and its workers retain this
    /// handle for the life of their session.
    pub fn voxels(&self) -> Result<Arc<Edited>> {
        Ok(self.near()?.voxels.edits())
    }

    /// Whether a brush store lies outside the scene's own directory.
    /// A lexical test for the Inspector. Never touches the filesystem.
    pub fn shared_edit_store(&self, name: &str) -> bool {
        self.root_file().parent().zip(self.edit_store_path(name))
            .and_then(|(folder, file)| file.strip_prefix(folder).ok())
            .is_none_or(|relative| relative.components().any(|part| part == std::path::Component::ParentDir))
    }

    pub(crate) fn edit_store_path(&self, name: &str) -> Option<&Path> {
        self.stores.iter().find(|slot| slot.name == name).map(|slot| slot.store.path())
    }

    /// Revision of every authored voxel source. A weaker layer can change
    /// under a clean strongest store, so cached queries must check all of them.
    pub fn edit_revisions(&self) -> Result<impl Iterator<Item = u64> + '_> {
        Ok(self.near()?.voxels.authored_layers().map(|source| source.revision()))
    }

    /// Authored voxel stores, weakest to strongest, including the implicit
    /// edits store when the scene has no explicit voxel edit layers.
    pub fn edit_layer_names(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.stores.iter().map(|store| store.name.as_str())
    }

    /// Change a named authored edit layer in edit mode. During play,
    /// gameplay and tools write to the session through `voxels()`.
    pub fn edit_layer(&self, name: &str) -> Result<Arc<Edited>> {
        ensure!(!self.playing(), "authored edit layers can be changed in edit mode");
        let i = self.stores.iter().position(|s| s.name == name).with_context(|| format!("no edit layer {name:?}"))?;
        Ok(self.near()?.voxels.authored_layers().nth(i).unwrap().clone())
    }

    /// A read handle that follows Play and Stop. Custom streamers can
    /// retain this source just as the tree from `build_voxels` does.
    pub fn streaming_voxels(&self) -> Result<Arc<dyn VoxelSource + Send + Sync>> {
        Ok(self.near()?.voxels.clone())
    }

    /// A gameplay collision cache over this scene's live authored and play
    /// layers, using the same solid, liquid and foliage phases as physics.
    /// Pass voxel-change bounds to `WorldVoxels::forget` while retaining it.
    pub fn character_world(&self) -> Result<(voxel_sim::voxels::WorldVoxels, f64)> {
        let phases = self.sim.matters(&self.materials).phases();
        Ok((voxel_sim::voxels::WorldVoxels::new(self.streaming_voxels()?, phases), self.sim.vertical_gravity()?))
    }

    /// Switch an already built stream to a fresh play layer. If the
    /// source has yet to be asked for, `near` opens it in this mode.
    pub(crate) fn begin_voxel_session(&mut self) {
        if let Some(near) = self.near.get() {
            near.voxels.begin();
        }
    }

    /// Restore the authored stream and return inclusive changed boxes.
    pub(crate) fn end_voxel_session(&mut self) -> Vec<([i64; 3], [i64; 3])> {
        self.near.get().map_or_else(Vec::new, |near| near.voxels.end())
    }

    /// Identify the authored object at a true voxel returned by a world ray cast.
    pub fn pick_placed_at(&self, voxel: [i64; 3]) -> Result<Option<crate::PlacedHit>> {
        let near = self.near()?;
        if near.voxels.written_at(voxel) { return Ok(None); }
        Ok(near.hand.pick(voxel))
    }

    /// Inclusive boxes a streamer must regenerate after moving a placement or painting voxels.
    pub fn take_placement_boxes(&mut self) -> Vec<voxel_engine::place::VoxelBox> {
        std::mem::take(&mut self.placement_boxes)
    }

    /// Where the detailed tree's corner stands in the far one, in the
    /// far tree's voxels, with both trees' corners at the world's origin.
    fn far_offset(&self) -> Option<f64> {
        far_offset(&self.world)
    }

    /// Do the trees' windows follow the camera? A world with no `bounds`
    /// has no edge: its trees are windows on it, moved as the camera
    /// goes (`Streamer::follow`). One that says where it ends is all
    /// inside the window it was built in, and that never moves.
    pub fn follows(&self) -> bool {
        self.world.bounds.is_none()
    }

    /// Where the trees are built: each one's corner, in its own voxels -
    /// the detailed tree's, the far one's (zero if there is none). The
    /// corner a window that had followed the camera from the world's
    /// origin to [`Scene::anchor`] would stand at
    /// (`voxel_engine::stream::follow_by`), so that a scene which starts
    /// a thousand kilometres out starts with its windows about it, and
    /// none is moved as it begins. An anchor within reach of the first
    /// window keeps that window's original corner.
    pub fn corners(&self) -> [[i64; 3]; 2] {
        self.corners_at(self.anchor())
    }

    fn corners_at(&self, pos: [f64; 3]) -> [[i64; 3]; 2] {
        if !self.follows() {
            return [[0; 3]; 2];
        }
        let at = |units_per_m: f64, offset: f64, depth: u32| {
            let size = 4i64.pow(depth);
            let by = follow_by([pos[0] * units_per_m + offset, pos[1] * units_per_m, pos[2] * units_per_m + offset], size, units_per_m);
            by.map(|cells| cells as i64 * (size / 16))
        };
        let near = at(1.0 / self.world.voxel_m, 0.0, self.world.depth);
        let far = match (&self.world.far, self.far_offset()) {
            (Some(far), Some(offset)) => at(1.0 / far.voxel_m, offset, far.depth),
            _ => [0; 3],
        };
        [near, far]
    }

    /// Where the tree `what` ("near", "far") built to `angle` is kept.
    fn slot(&self, opt: &OpenOptions, what: &str, angle: f64) -> Slot {
        let key = self.cache_key(what, angle);
        Slot { file: voxel_engine::cache::slot_path(&opt.cache_dir, self.name(), what, key), key }
    }

    /// Where the tree `what` ("near", "far") of this scene built to
    /// `gen_angle` is kept, and the number its file must carry.
    pub fn cache_file(&self, opt: &OpenOptions, what: &str, gen_angle: f64) -> (PathBuf, u64) {
        let slot = self.slot(opt, what, gen_angle);
        (slot.file, slot.key)
    }

    /// Combined sizes of the available procedural tree headers at this
    /// generation cut. Missing or damaged caches are rebuilt by the usual
    /// path. The flag says every configured tree contributed its exact counts.
    pub fn cached_geometry(&self, opt: &OpenOptions) -> ([u64; 2], bool) {
        let far = !self.no_far && self.far_offset().is_some();
        let mut sum = [0; 2];
        let mut complete = true;
        for kind in ["near", "far"].into_iter().take(if far { 2 } else { 1 }) {
            let slot = self.slot(opt, kind, opt.gen_angle);
            if let Ok([nodes, materials]) = voxel_engine::cache::geometry_shape(&slot.file, slot.key) {
                sum[0] += nodes;
                sum[1] += materials;
            } else {
                complete = false;
            }
        }
        (sum, complete)
    }

    /// What a built tree of this scene is keyed by: what decides its
    /// voxels ([`Stage::procedural_hash`]) and what the build is asked -
    /// which tree, around where, how finely, and with its corner where
    /// ([`Scene::corners`]).
    pub fn cache_key(&self, what: &str, gen_angle: f64) -> u64 {
        let mut h = KeyHasher::new();
        h.u64(self.stage.procedural_hash);
        h.str(what);
        h.value(&self.anchor());
        h.value(&gen_angle);
        h.value(&self.corners()[(what == "far") as usize]);
        h.finish()
    }

    fn procedural_tree(
        &self,
        opt: &OpenOptions,
        what: &'static str,
        source: Arc<dyn VoxelSource + Send + Sync>,
        params: BuildParams,
        deferred: &mut Vec<Deferred>,
    ) -> Result<(World, bool)> {
        let full = self.slot(opt, what, params.gen_angle);
        if let Some(w) = load_cached(&full, what) {
            return Ok((w, false));
        }
        let Some(coarse_angle) = opt.quick.map(|bias| params.gen_angle * bias)
            .filter(|angle| angle.is_finite() && *angle > params.gen_angle) else {
            return Ok((build_missing(&full, what, source.as_ref(), &params, &self.materials)?, false));
        };
        let coarse = self.slot(opt, what, coarse_angle);
        let coarse_params = BuildParams { gen_angle: coarse_angle, prefabs: params.prefabs.clone(), ..params };
        let world = match load_cached(&coarse, what) {
            Some(w) => w,
            None => build_missing(&coarse, what, source.as_ref(), &coarse_params, &self.materials)?,
        };
        deferred.push(Deferred { kind: what, slot: full, source, params });
        Ok((world, true))
    }

    /// The scene's trees, loaded from the cache or built: the detailed
    /// one around [`Scene::anchor`], and the far one if the world has one.
    pub fn build_voxels(&self, opt: &OpenOptions) -> Result<Built> {
        self.build_voxel_roots(opt, true, None)
    }

    /// A private, complete preview around the current camera. Include all
    /// authored data and bypass both reading and publishing world caches.
    /// This leaves the scene's saved starting point and its keys alone.
    pub fn build_voxels_at(&self, pos: [f64; 3], gen_angle: f64) -> Result<Built> {
        ensure!(pos.iter().all(|n| n.is_finite()), "invalid world preview position");
        let opt = OpenOptions { cache_dir: PathBuf::new(), gen_angle, quick: None };
        self.build_voxel_roots(&opt, true, Some(pos))
    }

    /// Open procedural cache roots for a live streamer. Its tree descriptors
    /// retain the full authored sources. Queue the returned boxes before
    /// displaying the scene, nearest the current camera first.
    pub fn build_streamed_voxels(&self, opt: &OpenOptions) -> Result<(Built, Vec<voxel_engine::place::VoxelBox>)> {
        let built = self.build_voxel_roots(opt, false, None)?;
        let near = self.near()?;
        let boxes = near.hand.boxes().chain(
            near.voxels.regions().into_iter().map(|(lo, hi)| voxel_engine::place::VoxelBox { lo, hi })
        ).collect();
        Ok((built, boxes))
    }

    fn build_voxel_roots(&self, opt: &OpenOptions, include_authored: bool, preview: Option<[f64; 3]>) -> Result<Built> {
        ensure!(opt.gen_angle.is_finite() && opt.gen_angle >= 0.0, "generation angle must be finite and nonnegative");
        let near = self.near()?;
        let (world_def, registry) = (&self.world, &self.materials);
        let pos = preview.unwrap_or_else(|| self.anchor());
        let gen_angle = opt.gen_angle;
        // (what a quick start has yet to build, and how much room each tree
        // will want once it is all there)
        let mut deferred: Vec<Deferred> = Vec::new();
        // The same scene four times coarser has 1/12.5 of the nodes and
        // materials, twice coarser 1/3.5 (2026-12-08): about the square of
        // it, as for anything that is mostly a surface. A little over, here:
        // too little room and the streamer goes without detail (it says so).
        let quick_growth = opt.quick.map_or(1.0, |bias| bias.powf(1.85) * 1.05);
        // Where each tree is built: a window on the world with its
        // corner here ([`Scene::corners`]). The builder works in the
        // tree's own coordinates and asks its content through the
        // window; at the world's origin the window is the content.
        let corners = self.corners_at(pos);
        let private = preview.is_some() || (include_authored && (near.voxels.has_edits() || near.has_placements()));
        let windowed = |content: &Arc<dyn VoxelSource + Send + Sync>, corner: [i64; 3]| -> Arc<dyn VoxelSource + Send + Sync> {
            if corner == [0; 3] { content.clone() } else { Arc::new(Windowed::new(content.clone(), corner)) }
        };
        let near_params = |angle: f64| BuildParams {
            depth: world_def.depth,
            anchor_vox: [
                pos[0] / world_def.voxel_m - corners[0][0] as f64,
                pos[1] / world_def.voxel_m - corners[0][1] as f64,
                pos[2] / world_def.voxel_m - corners[0][2] as f64,
            ],
            gen_angle: angle,
            prefabs: None,
        };
        // The tree, the simulation and everything else that reads the
        // world read it through the voxels that have been changed since.
        let world_src: Arc<dyn VoxelSource + Send + Sync> = near.voxels.clone();
        // Cache keys describe only the procedural world. A previously
        // edited scene needs a private build. Even a deferred build
        // started in a clean scene keeps only the immutable generator.
        let procedural = windowed(&near.ground.source, corners[0]);
        let (mut world, near_quick) = if private {
            let world = voxel_engine::world::try_build_world(windowed(&world_src, corners[0]).as_ref(), &near_params(gen_angle), registry)
                .map_err(|e| anyhow!("edited near world not built: {e}"))?;
            report_world_hash("near", &world);
            (world, false)
        } else {
            self.procedural_tree(opt, "near", procedural, near_params(gen_angle), &mut deferred)?
        };
        // (nodes and material bytes each tree will come to)
        let grown = |quick: bool| if quick { quick_growth } else { 1.0 };
        let mut room = [
            world.nodes.len() as f64 * grown(near_quick),
            world.material_count as f64 * grown(near_quick),
        ];
        if let Some(terrain) = &near.ground.terrain {
            for (n, hint) in room.iter_mut().zip(terrain.streaming_estimate(gen_angle)) {
                *n = n.max(f64::from(hint));
            }
        }
        let cut = |quick: bool| if quick { gen_angle * opt.quick.unwrap_or(1.) } else { gen_angle };
        let mut sampled_angles = vec![cut(near_quick)];
        let mut trees = vec![TreeDesc {
            root: 0,
            depth: world_def.depth,
            source: world_src.clone(),
            corner: corners[0],
            units_per_m: 1.0 / world_def.voxel_m,
            offset: corners[0].map(|c| -(c as f64)),
            prefabs: world.prefabs.clone(),
        }];

        // Content never rises above these: coarser cells stand taller than the
        // fine ones they summarise, so leave room for the streamer coarsening.
        let near_top_vox = world.top_vox() as f32 + 2048.0;
        let mut far_top = 0.0;
        let (mut far_size, mut far_origin) = (0.0, [0.0; 3]);
        let mut far_root = None;
        // Far field: the same generator at the far tree's voxels, the
        // detailed tree centred inside it; rays continue there once the
        // detailed tree has nothing finer to offer.
        let far = match (&world_def.far, self.far_offset()) {
            (Some(far_def), Some(far_offset)) if !self.no_far => {
                let far_m = far_def.voxel_m;
                let tree = Tree { voxel_m: far_m, origin_m: [-far_offset * far_m, 0.0, -far_offset * far_m], far: true };
                let far_terrain = (self.generator.make)(&self.generator_with, &tree, &self.build())?.source;
                let grid = voxel_engine::edit::EditGrid { fine_per_cell: far_m / world_def.voxel_m, offset: [far_offset, 0.0, far_offset] };
                let project = |layers: Vec<voxel_engine::place::FarLayer>| -> Arc<dyn VoxelSource + Send + Sync> {
                    if layers.is_empty() { far_terrain.clone() }
                    else { Arc::new(voxel_engine::place::FarListLayer::with_layers(far_terrain.clone(), layers, grid)) }
                };
                // The streamed source follows the authored order. Cache
                // roots contain only immutable rules, including repeated
                // models outside the detailed window.
                let displayed = project(near.hand.far_order.clone());
                let far_src: Arc<dyn VoxelSource + Send + Sync> = Arc::new(voxel_engine::edit::FarEdits {
                    terrain: displayed, edits: near.voxels.clone(), grid,
                });
                let procedural_far = project(near.hand.far_order.iter().filter(|layer| layer.procedural()).cloned().collect());
                let far_terrain = windowed(&procedural_far, corners[1]);
                let far_params = |angle: f64| BuildParams {
                    depth: far_def.depth,
                    anchor_vox: [
                        pos[0] / far_m + far_offset - corners[1][0] as f64,
                        pos[1] / far_m - corners[1][1] as f64,
                        pos[2] / far_m + far_offset - corners[1][2] as f64,
                    ],
                    gen_angle: angle,
                    prefabs: None,
                };
                let (far_world, far_quick) = if private {
                    let world = voxel_engine::world::try_build_world(windowed(&far_src, corners[1]).as_ref(), &far_params(gen_angle), registry)
                        .map_err(|e| anyhow!("edited far world not built: {e}"))?;
                    report_world_hash("far", &world);
                    (world, false)
                } else {
                    self.procedural_tree(opt, "far", far_terrain, far_params(gen_angle), &mut deferred)?
                };
                sampled_angles.push(cut(far_quick));
                room[0] += far_world.nodes.len() as f64 * grown(far_quick);
                room[1] += far_world.material_count as f64 * grown(far_quick);
                far_top = far_world.top_vox() as f32 + 64.0;
                let idx = voxel_engine::world::append_world(&mut world, &far_world);
                far_root = Some(idx);
                trees.push(TreeDesc {
                    root: idx,
                    depth: far_def.depth,
                    source: far_src,
                    corner: corners[1],
                    units_per_m: 1.0 / far_m,
                    offset: [far_offset - corners[1][0] as f64, -(corners[1][1] as f64), far_offset - corners[1][2] as f64],
                    prefabs: None,
                });
                far_size = 4f32.powi(far_def.depth as i32);
                far_origin = [far_offset, 0.0, far_offset];
                [f32::from_bits(idx), 0.0, (far_m / world_def.voxel_m) as f32, 1.0]
            }
            _ => [0.0; 4],
        };
        for (tree, name) in trees.iter().zip(["near", "far"]) {
            let width_km = 4f64.powi(tree.depth as i32) / tree.units_per_m / 1000.0;
            log::info!("{name} window: {width_km:.3} km wide, {:.4} m voxels", 1.0 / tree.units_per_m);
        }
        let info = WorldInfo {
            root_size_vox: world.root_size_vox as f32,
            far,
            far_size,
            far_origin,
            near_top_vox,
            far_top,
            // (the room left over each tree's content, above)
            top_room: [2048.0, 64.0],
            corners,
        };
        self.edit_storage_status()?;
        Ok(Built { world, trees, sampled_angles, far_root, info, room, deferred })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{raw, Layer, LayerRef, Role};
    use crate::kinds::WorldDef;
    use crate::registry::{MadeLayer, Prebuilt};
    use crate::Project;
    use voxel_engine::material::Material;

    fn data(file: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(file)
    }

    fn yard_file() -> PathBuf {
        Project::find(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap().scene("yard")
    }

    /// The yard with `change` made to its file's text.
    fn yard_with(change: impl Fn(&str) -> String, over: &Overrides) -> Result<Scene> {
        let file = yard_file();
        let text = std::fs::read_to_string(&file).unwrap();
        let changed = change(&text);
        let reg = Registry::core();
        Scene::of(Stack::open_layer(Layer::parse(&file, &changed)?, &reg, over)?, &reg, over)
    }

    #[test]
    fn authored_ground_stamp_ignores_render_layout_and_detects_changed_terrain() {
        let sample = |scene: Scene| {
            let near = scene.near().unwrap();
            (scene.stage.procedural_hash, near.stamp(&scene.stage, &scene.reg).unwrap().clone())
        };
        let over = Overrides::default();
        let (key, ground) = sample(yard_with(as_it_is, &over).unwrap());
        let (resized_key, resized) = sample(yard_with(|s| s.replace("depth: 7", "depth: 6"), &over).unwrap());
        assert_ne!(key, resized_key);
        assert_eq!(ground, resized);
        let (_, raised) = sample(yard_with(|s| s.replace("top_m: 32.0", "top_m: 48.0"), &over).unwrap());
        assert_ne!(ground, raised);
    }

    fn as_it_is(text: &str) -> String {
        text.to_string()
    }

    /// (a change that changes nothing is a test that tests nothing)
    fn swap<'a>(from: &'a str, to: &'a str) -> impl Fn(&str) -> String + 'a {
        move |text| {
            assert!(text.contains(from), "the yard's file has no \"{from}\"");
            text.replacen(from, to, 1)
        }
    }

    fn said(scene: Result<Scene>) -> String {
        format!("{:#}", scene.err().expect("an error"))
    }

    fn bits(e: &Environment) -> [u32; 8] {
        [e.sun_dir.x, e.sun_dir.y, e.sun_dir.z, e.sun_radius, e.sun_intensity, e.haze, e.haze_height, e.exposure].map(f32::to_bits)
    }

    /// The second scene: nothing in it but the engine's own, and all of
    /// it from its file.
    #[test]
    fn the_yard_opens() {
        let reg = Registry::core();
        let scene = Scene::read(&yard_file(), &reg, &Overrides::default()).unwrap();
        assert_eq!(scene.name(), "yard");
        // (its lantern's light is a kind no build reads yet: said, once)
        assert!(scene.notes().is_empty(), "{:?}", scene.notes());
        assert!(scene.stage().needs.is_empty());
        let frame = scene.frame();
        assert_eq!((frame.depth, frame.block, frame.place_seed, &frame.far), (7, 16, 1, &None));
        assert_eq!(frame.bounds, Some(([0.0; 3], [1024.0; 3])));

        let mut direct = MaterialRegistry::new();
        direct.set(1, "turf", Material::foliage([0.11, 0.18, 0.05], 0.30, 0.30));
        direct.set(2, "stone", Material::hard([0.30, 0.29, 0.27], 0.20, 0.20));
        direct.set(3, "oak", Material::hard([0.20, 0.13, 0.07], 0.30, 0.10));
        direct.set(4, "water", Material::clear([0.03, 0.12, 0.13], [1.0, 0.2, 0.15], 0.02));
        assert_eq!(scene.materials().gpu_bytes(), direct.gpu_bytes());
        assert_eq!((scene.material("water"), scene.material("snow")), (Some(4), None));

        // its own sun in the engine's air
        assert_eq!(bits(&scene.env()), bits(&Environment::with_sun_angles(220.0, 28.0)));
        assert_eq!(*scene.start(), Start { at: [505.0, 33.7, 503.0], yaw_deg: 30.0, pitch_deg: -4.0, fov_deg: 60.0 });
        assert_eq!(scene.anchor(), [505.0, 33.7, 503.0]);
        // (what it has besides voxels is its lantern's embers: `the_yards_effects_are_its_rows`)
        assert!(scene.effects().wind.is_none() && scene.effects().clouds.is_empty());

        // the ground: level at 32 m; a shell of turf drawn, and under it
        // what is there - half a metre of turf in all, on stone
        assert_eq!(scene.terrain().unwrap().unwrap().height_m(505.0, 503.0, 1.0), 32.0);
        let voxels = scene.voxels().unwrap();
        let drawn = |y: i64| voxels.voxel([8080, y, 8048]);
        assert_eq!([drawn(512), drawn(511), drawn(508), drawn(507)], [0, 1, 1, 0]);
        let there = |y: i64| {
            let mut mats = [0u8; 64];
            let mask = voxels.inner().buried([8080, y, 8048], 1, &mut mats);
            if mask & 1 != 0 { mats[0] } else { 0 }
        };
        assert_eq!([there(512), there(511), there(504), there(503), there(0)], [0, 1, 1, 2, 2]);
    }

    #[test]
    fn a_play_build_sees_its_edits_and_keeps_the_procedural_cache_clean() {
        let over = Overrides::default();
        let file = yard_file();
        let text = std::fs::read_to_string(&file).unwrap().replace("depth: 7", "depth: 3").replace("top_m: 32.0", "top_m: 1.0");
        let mut layer = Layer::parse(&file, &text).unwrap();
        // This fixture isolates caching of the procedural world and temporary writes.
        for entity in &mut layer.entities { entity.parts.remove("Placed"); }
        layer.defs.get_mut("layer").unwrap().remove("built");
        let reg = Registry::core();
        let mut scene = Scene::of(Stack::open_layer(layer, &reg, &over).unwrap(), &reg, &over).unwrap();
        let opt = OpenOptions {
            cache_dir: std::env::temp_dir().join(format!("voxel-scene-play-cache-{}", std::process::id())),
            gen_angle: 0.0,
            quick: None,
        };
        let (cache, _) = scene.cache_file(&opt, "near", 0.0);
        let _ = std::fs::remove_file(&cache);
        // Begin before anything has asked for the source.
        scene.stack.begin_play().unwrap();
        scene.begin_voxel_session();
        let paint = || voxel_engine::edit::Shape::Box { lo: [8, 40, 8], hi: [11, 43, 11] };
        scene.voxels().unwrap().edit(|layer| layer.fill(paint(), 2));
        let edited = scene.build_voxels(&opt).unwrap();
        assert!(!cache.exists());
        assert!(edited.deferred.is_empty());
        let stream = &edited.trees[0].source;
        let mask = || stream.sample_block([8, 40, 8], 1, &mut [0; 64], &mut [0.; 3]);
        assert_eq!(mask(), u64::MAX);
        assert_eq!(scene.end_voxel_session(), [paint().bounds()]);
        scene.stack.end_play().unwrap();
        assert_eq!(mask(), 0);

        let clean = scene.build_voxels(&opt).unwrap();
        assert_ne!(
            bytemuck::cast_slice::<_, u8>(&edited.world.nodes),
            bytemuck::cast_slice::<_, u8>(&clean.world.nodes),
        );
        let bytes = std::fs::read(&cache).unwrap();
        scene.stack.begin_play().unwrap();
        scene.begin_voxel_session();
        scene.voxels().unwrap().edit(|layer| layer.fill(paint(), 2));
        let warm = scene.build_voxels(&opt).unwrap();
        assert_eq!(mask(), u64::MAX);
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&warm.world.nodes),
            bytemuck::cast_slice::<_, u8>(&edited.world.nodes),
        );
        assert_eq!(warm.world.materials_packed, edited.world.materials_packed);
        assert_eq!(warm.world.normals_packed, edited.world.normals_packed);
        assert_eq!(std::fs::read(&cache).unwrap(), bytes);
        std::fs::remove_dir_all(&opt.cache_dir).unwrap();
    }

    /// The key audit: everything that decides the yard's voxels, or how
    /// a tree of them is built, moves the key; nothing else does.
    #[test]
    fn the_yards_key_moves_with_what_decides_its_voxels_and_nothing_else() {
        let angle = 0.0008;
        // (built around a place that is said, so that where the scene
        // starts is not what is being measured)
        let fixed = Overrides { anchor: Some([500.0, 40.0, 500.0]), ..Default::default() };
        let key = |scene: &Scene| scene.cache_key("near", angle);
        let base = yard_with(as_it_is, &fixed).unwrap();
        assert_eq!(key(&base), key(&yard_with(as_it_is, &fixed).unwrap()));

        let moves = [
            // each of core:flat's parameters
            ("top_m: 32.0", "top_m: 33.0"),
            ("surface: \"turf\"", "surface: \"stone\""),
            ("depth_m: 0.5", "depth_m: 0.25"),
            ("under: \"stone\"", "under: \"oak\""),
            // the world's row
            ("depth: 7", "depth: 6"),
            ("block: 16", "block: 64"),
            ("place_seed: 1", "place_seed: 2"),
            ("(1024.0, 1024.0, 1024.0)", "(512.0, 1024.0, 512.0)"),
            // what of a material is in a tree: its byte, its albedo, what kind of thing it is
            ("\"oak\": (id: 3", "\"oak\": (id: 7"),
            ("albedo: (0.11, 0.18, 0.05)", "albedo: (0.11, 0.19, 0.05)"),
            ("\"stone\": (id: 2, look: Hard(", "\"stone\": (id: 2, look: Solid("),
            ("f0: 0.02))", "f0: 0.02), sways: true)"),
        ];
        let mut keys = vec![key(&base)];
        for (from, to) in moves {
            let moved = yard_with(swap(from, to), &fixed).unwrap();
            assert_ne!(key(&moved), key(&base), "{from} -> {to}");
            assert_ne!(moved.stage().procedural_hash, base.stage().procedural_hash, "{from} -> {to}");
            keys.push(key(&moved));
        }
        // ... and what the build is asked: which tree, around where, how finely
        keys.push(base.cache_key("far", angle));
        keys.push(base.cache_key("near", angle * 4.0));
        keys.push(key(&yard_with(as_it_is, &Overrides { anchor: Some([500.0, 40.0, 501.0]), ..Default::default() }).unwrap()));
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n, "two of them made the same key");

        // The key is of values as read, with what the file left out filled
        // in: a default written out is the same world ...
        let reg = Registry::core();
        let flat = &reg.generators["core:flat"];
        let defaults = crate::builtin::FlatAsk::default();
        assert_eq!((flat.key)(&raw("()").unwrap()).unwrap(), crate::key::of(&defaults));
        assert_eq!((defaults.top_m, defaults.depth_m), (32.0, 0.5));
        for (from, to) in [("top_m: 32.0, ", ""), ("depth_m: 0.5, ", ""), ("depth_m: 0.5", "depth_m: 0.50"), ("voxel_m: 0.0625, ", ""), ("block: 16, ", "")] {
            assert_eq!(key(&yard_with(swap(from, to), &fixed).unwrap()), key(&base), "{from} -> {to}");
        }
        // ... and a default that changes is another: each field of the
        // parameters, said or not, is in the key
        for changed in [
            crate::builtin::FlatAsk { top_m: 31.0, ..defaults.clone() },
            crate::builtin::FlatAsk { depth_m: 0.75, ..defaults.clone() },
            crate::builtin::FlatAsk { surface: "turf".into(), ..defaults.clone() },
            crate::builtin::FlatAsk { under: "stone".into(), ..defaults.clone() },
        ] {
            assert_ne!(crate::key::of(&changed), crate::key::of(&defaults), "{changed:?}");
        }
        assert_ne!(crate::key::of(&WorldDef { depth: 9, ..WorldDef::default() }), crate::key::of(&WorldDef::default()));

        // What is no voxel: a name, an entity, how a material is shaded
        // from voxel to voxel.
        let still = [
            ("name: \"yard\"", "name: \"garden\""),
            ("name: \"sun\"", "name: \"the sun\""),
            ("azimuth_deg: 220.0", "azimuth_deg: 10.0"),
            ("rot: YawPitch(30.0, -4.0)", "rot: Yaw(75.0)"),
            ("at: (505.0, 33.7, 503.0)", "at: (300.0, 33.7, 310.0)"),
            ("vary: 0.30, drift: 0.30", "vary: 0.10, drift: 0.0"),
            ("    entities: [", "    entities: [\n        (id: \"air\", name: \"air\", parts: { \"Air\": (haze: 0.0001) }),"),
            ("build: \"stone\", pour: \"water\"", "build: \"oak\", pour: \"water\""),
            // ... nor anything of the simulation: what a material is to a
            // body, a kind of body, how a part runs, which part a material plays
            ("matter: Solid(density: 700.0, friction: 0.55, restitution: 0.10)", "matter: Solid(density: 900.0)"),
            ("shape: Box(12, 12, 12)", "shape: Ball(6.0)"),
            ("\"rubble\": ()", "\"rubble\": (after_s: 3.0)"),
            ("\"sheet-liquid\": (material: \"water\")", "\"sheet-liquid\": (material: \"oak\")"),
            // ... nor what it has besides voxels: an effect, the thing
            // that emits it and where that stands, a part of a kind this
            // build does not read, a second place to look from
            ("rate: 24.0", "rate: 48.0"),
            ("\"Emitter\": (effect: \"embers\")", "\"Emitter\": (effect: \"embers\", scale: 3.0)"),
            ("at: (515.0, 32.0, 507.0)", "at: (520.0, 32.0, 500.0)"),
            ("at: (0.0, 3.1, 0.0)", "at: (0.0, 4.0, 0.0)"),
            ("intensity: 60.0", "intensity: 5.0"),
            ("at: (498.0, 33.7, 512.0)", "at: (400.0, 33.7, 512.0)"),
        ];
        for (from, to) in still {
            let same = yard_with(swap(from, to), &fixed).unwrap();
            assert_eq!(key(&same), key(&base), "{from} -> {to}");
            assert_eq!(same.stage().procedural_hash, base.stage().procedural_hash, "{from} -> {to}");
        }
        // (with no place said, the world is built around where the scene
        // starts: moving that is another tree of the same world)
        let none = Overrides::default();
        let (here, there) = (yard_with(as_it_is, &none).unwrap(), yard_with(swap("at: (505.0, 33.7, 503.0)", "at: (300.0, 33.7, 310.0)"), &none).unwrap());
        assert_ne!(key(&here), key(&there));
        assert_eq!(here.stage().procedural_hash, there.stage().procedural_hash);
    }

    /// Layers in files: what the weaker define, what the stronger change,
    /// and what is said of a change that found nothing.
    #[test]
    fn layers_compose() {
        let reg = Registry::core();
        let stack = Stack::open(&data("layered.scene.ron"), &reg, &Overrides::default()).unwrap();
        let names: Vec<&str> = stack.layers().iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["data/base", "data/evening", "layered"]);
        let scene = Scene::of(stack, &reg, &Overrides::default()).unwrap();
        // a field laid over leaves the row's others as they were
        assert_eq!((scene.frame().depth, scene.frame().place_seed), (6, 9));
        let (env, direct) = (scene.env(), Environment::with_sun_angles(90.0, 8.0));
        assert_eq!(env.sun_dir.to_array().map(f32::to_bits), direct.sun_dir.to_array().map(f32::to_bits));
        assert_eq!((env.haze, env.exposure), (0.00004, 1.5));
        let stage = scene.stage();
        let by_id = |id: &str| stage.entities.iter().find(|r| r.id.0 == id).unwrap();
        assert_eq!(by_id("sun").name, "evening sun");
        assert_eq!((by_id("lamp").off, &by_id("lamp").parent), (true, &None));
        // tables in the order of the weakest layer that mentions a key
        let kinds: Vec<&str> = stage.defs.iter().map(|(k, _)| k).collect();
        assert_eq!(kinds, ["world", "material", "layer", "recipe"]);
        let ids: Vec<&str> = stage.entities.iter().map(|r| r.id.0.as_str()).collect();
        assert_eq!(ids, ["sun", "start", "lamp", "air"]);
        // said, not hidden; and not an error
        let notes: Vec<&str> = scene.notes().iter().map(|n| n.0.as_str()).collect();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].ends_with("layered.scene.ron: changes material \"sand\", which nothing under it defines: dropped"), "{notes:?}");
        assert!(notes[1].ends_with("layered.scene.ron: changes the entity \"ghost\", which nothing under it defines: dropped"), "{notes:?}");
        assert_eq!(
            &notes[2..],
            ["definitions of kind \"recipe\": not read by this build; kept as written"]
        );
        // ... and kept: the row nobody reads is still there, as written
        assert_eq!(stage.defs.get("recipe").unwrap().get("bread").unwrap().text(), "(flour: 3)");

        // a key defined twice is an error that names both files
        let clash = said(Scene::read(&data("clash.scene.ron"), &reg, &Overrides::default()));
        assert!(clash.contains("material \"stone\" is defined twice"), "{clash}");
        assert!(clash.contains("base.defs.ron and in") && clash.ends_with("clash.scene.ron"), "{clash}");
    }

    /// What whoever opens a scene may say over its files.
    #[test]
    fn overrides_lie_over_every_layer() {
        let set = |target: &str, kind: &str, field: &str, value: &str| (target.to_string(), kind.to_string(), field.to_string(), value.to_string());
        let over = Overrides {
            set: vec![
                set("?Sun", "Sun", "azimuth_deg", "100.0"),
                set("?Spawn", "View", "exposure", "2.5"),
                set("start", "Transform", "rot", "Yaw(90.0)"),
                // (the yard says nothing of its air: there is nothing to set this on)
                set("?Air", "Air", "haze", "1e-5"),
                set("moon", "Sun", "azimuth_deg", "1.0"),
            ],
            // (a material, and with it the kind of body that is made of it)
            hide: vec![("material".into(), "oak".into()), ("body".into(), "yard:crate".into()), ("layer".into(), "forest".into())],
            ..Default::default()
        };
        let scene = yard_with(as_it_is, &over).unwrap();
        let direct = Environment::with_sun_angles(100.0, 28.0);
        assert_eq!(scene.env().sun_dir.to_array().map(f32::to_bits), direct.sun_dir.to_array().map(f32::to_bits));
        assert_eq!((scene.env().exposure, scene.env().haze), (2.5, Environment::default().haze));
        assert_eq!((scene.start().yaw_deg, scene.start().pitch_deg), (90.0, 0.0));
        assert_eq!((scene.material("oak"), scene.material("water")), (None, Some(4)));
        let notes: Vec<&str> = scene.notes().iter().map(|n| n.0.as_str()).collect();
        assert_eq!(
            notes,
            [
                "the command line: hides layer \"forest\", which nothing defines: dropped",
                "Air.haze = 1e-5: no entity of this scene carries Air; nothing is changed",
                "Sun.azimuth_deg = 1.0: this scene has no entity \"moon\"; nothing is changed",
                &format!("{}: the entity \"crate\", its Body, names the body \"yard:crate\", and there is none", yard_file().display()),
            ]
        );
        // a float as a command line writes it, whatever its size, is the float
        for v in [1.1e-5f32, 0.00004, 125.0, -6.0, 3.0e9, f32::MIN_POSITIVE] {
            let over = Overrides { set: vec![set("?Sun", "Sun", "intensity", &format!("{v:?}"))], ..Default::default() };
            assert_eq!(yard_with(as_it_is, &over).unwrap().env().sun_intensity.to_bits(), v.to_bits(), "{v:?}");
        }
        // a value that is not one is an error, and so is a field the kind has not
        let bad = |field: &str, value: &str| Overrides { set: vec![set("?Sun", "Sun", field, value)], ..Default::default() };
        assert!(said(yard_with(as_it_is, &bad("azimuth_deg", "(1.0"))).contains("Sun.azimuth_deg"));
        assert!(said(yard_with(as_it_is, &bad("azimuth", "1.0"))).contains("the entity \"sun\", its Sun"));
        // the ground hidden: a scene with no voxels is none
        let bare = Overrides { hide: ["ground", "props", "built"].map(|name| ("layer".into(), name.into())).to_vec(), ..Default::default() };
        assert!(said(yard_with(as_it_is, &bare)).contains("this scene has 0"));
        // a material hidden that a kind of body is made of: the body is of nothing
        let no_oak = Overrides { hide: vec![("material".into(), "oak".into())], ..Default::default() };
        assert!(said(yard_with(as_it_is, &no_oak)).contains("body \"yard:crate\" is of the material \"oak\", which this scene has not"));
        // where the world is built around, when it is said
        let moved = Overrides { anchor: Some([10.0, 40.0, 20.0]), ..Default::default() };
        assert_eq!(yard_with(as_it_is, &moved).unwrap().anchor(), [10.0, 40.0, 20.0]);
    }

    /// What a scene's file may say that is refused, and how it is said.
    #[test]
    fn what_a_scene_may_not_say() {
        let none = Overrides::default();
        let refused = |from: &str, to: &str| said(yard_with(swap(from, to), &none));
        assert!(refused("role: Scene,", "role: Scene, needs: [\"harrow\"],").contains("needs the pack \"harrow\""));
        assert!(refused("kind: \"core:flat\"", "kind: \"core:hills\"").contains("the generator \"core:hills\", which is not registered"));
        assert!(refused("kind: \"core:flat\"", "kind: \"harrow:moor\"").contains("\"harrow:moor\", which is not registered"));
        assert!(refused("voxel_m: 0.0625", "voxel_m: 0.25").contains("this engine's are 0.0625 m"));
        assert!(refused("\"Spawn\": (),", "").contains("carries Spawn; 0 do"));
        assert!(refused("elevation_deg: 28.0", "elevation: 28.0").contains("the entity \"sun\", its Sun"));
        assert!(refused("(id: \"start\"", "(id: \"sun\"").contains("the entity \"sun\" is defined twice"));
        assert!(refused("\"View\": (fov_deg: 60.0)", "\"Sun\": ()").contains("2 entities carry a Sun (sun, start): a scene has 1 at most"));
        assert!(refused("\"material\": {", "\"nothing\": {").contains("no materials"));
        assert!(refused("top_m: 32.0", "top: 32.0").contains("layer \"ground\""));
        // (a material the ground names and the scene has not is found
        // when the ground is first asked for, not before)
        let sand = yard_with(swap("surface: \"turf\"", "surface: \"sand\""), &none).unwrap();
        assert!(format!("{:#}", sand.voxels().err().unwrap()).contains("no material \"sand\""));
    }

    /// The detailed tree stands in the middle of the far one: where,
    /// reckoned as main() reckoned it, to the bit.
    #[test]
    fn the_far_trees_offset_is_as_it_was_reckoned() {
        use crate::kinds::FarDef;
        for depth in 6..=11u32 {
            let world = WorldDef { depth, far: Some(FarDef { voxel_m: 16.0, depth: 9 }), ..WorldDef::default() };
            let world_m = 4i64.pow(depth) as f32 * voxel_engine::VOXEL_SIZE_M;
            let was: f64 = (4_194_304.0 - world_m as f64) / 2.0 / 16.0;
            assert_eq!(far_offset(&world).unwrap().to_bits(), was.to_bits(), "depth {depth}");
        }
        assert_eq!(far_offset(&WorldDef::default()), None);
    }

    #[derive(serde::Deserialize)]
    struct MadeAsk {
        depth: u32,
    }

    /// A layer made by code: a world row of the depth asked, and what it
    /// was handed, handed back.
    fn made(with: &RawValue, build: &Build) -> Result<MadeLayer> {
        let ask: MadeAsk = with.into_rust().map_err(|e| anyhow!("{e}"))?;
        let mut layer = Layer::new("made/world", Role::Layer);
        layer.define("world", "main", &WorldDef { depth: ask.depth, ..WorldDef::default() })?;
        let mut table = MaterialRegistry::new();
        table.set(5, "chalk", Material::solid([0.9, 0.9, 0.85], 0.1, 0.1));
        // (its physical side as a file of the simulation's own data has one)
        let physics = voxel_sim::data::PhysicsDefs::parse(
            r#"(tick_hz: 240.0, materials: { "chalk": (density: 2400.0, friction: 0.9) }, bodies: { "brick": (shape: Box(4, 2, 2), material: "chalk") })"#,
        )?;
        Ok(MadeLayer {
            layer,
            built: Prebuilt { materials: Some(table), effects: None, physics: Some(physics), content: vec![Arc::new(ask.depth), Arc::new(build.anchor)] },
        })
    }

    /// A layer made by registered code when the scene is opened, what it
    /// hands over whole, and another put in its place by whoever opens.
    #[test]
    fn a_layer_made_by_code() {
        let mut reg = Registry::core();
        reg.maker("test:world", made);
        let root = |extra: &str| {
            Layer::parse(
                &data("made.scene.ron"),
                &format!(
                    r#"(format: 1, name: "made", role: Scene, layers: [Made(by: "test:world", with: (depth: 5))],
                        defs: {{ "layer": {{ "ground": (is: Generator(kind: "core:flat", with: (surface: "chalk"))) }} {extra} }},
                        entities: [(id: "start", parts: {{ "Spawn": () }})])"#
                ),
            )
            .unwrap()
        };
        let open = |extra: &str, over: &Overrides| Scene::of(Stack::open_layer(root(extra), &reg, over)?, &reg, over);
        let scene = open("", &Overrides::default()).unwrap();
        assert_eq!(scene.frame().depth, 5);
        assert_eq!((scene.material("chalk"), scene.materials().len()), (Some(5), 6));
        assert_eq!(scene.content::<u32>().as_deref(), Some(&5));
        assert_eq!(scene.content::<Option<[f64; 3]>>().as_deref(), Some(&None));
        assert!(scene.content::<String>().is_none());
        // where a scene starts whose start says nothing more: the origin, looking along x
        assert_eq!(*scene.start(), Start { at: [0.0; 3], yaw_deg: 0.0, pitch_deg: 0.0, fov_deg: 60.0 });

        // the same maker asked for another world, and told where the caller will build
        let over = Overrides {
            replace: vec![
                ("test:world".into(), LayerRef::Made { by: "test:world".into(), with: raw("(depth: 4)").unwrap() }),
                ("data/base".into(), LayerRef::File("lib/base.defs.ron".into())),
            ],
            anchor: Some([1.0, 2.0, 3.0]),
            ..Default::default()
        };
        let scene = open("", &over).unwrap();
        assert_eq!(scene.frame().depth, 4);
        assert_eq!(scene.content::<Option<[f64; 3]>>().as_deref(), Some(&Some([1.0, 2.0, 3.0])));
        assert_eq!(scene.notes(), &[Note("no layer \"data/base\" to put another in the place of".into())]);

        // a table handed over whole, and rows of materials beside it: one or the other
        let both = open(r#", "material": { "turf": (id: 1, look: Solid(albedo: (0.1, 0.2, 0.1))) }"#, &Overrides::default());
        assert!(said(both).contains("one or the other"));

        // Its physical side handed over whole, and rows beside it: the
        // kinds of body are both's, what a material is to a body is as
        // handed over by its name - and how the simulation runs is its
        // `sim` rows' alone, whatever rate was handed over.
        let scene = open(r#", "sim": { "physics": () }, "body": { "ball": (shape: Ball(3.0), material: "chalk") }"#, &Overrides::default()).unwrap();
        let Simulation { sim, library, .. } = scene.simulation().unwrap();
        let mut names: Vec<&str> = library.by_name.keys().map(String::as_str).collect();
        names.sort();
        assert_eq!(names, ["ball", "brick"]);
        let chalk = sim.world.resource::<voxel_sim::physics::Matters>().0[5];
        assert_eq!((chalk.density, chalk.friction), (2400.0, 0.9));
        assert_eq!(sim.world.resource::<voxel_sim::app::Time>().dt.to_bits(), (1.0f32 / 60.0).to_bits());
        // (a kind of body said twice is said by a row and by the maker)
        let twice = open(r#", "sim": { "physics": () }, "body": { "brick": (shape: Ball(3.0), material: "chalk") }"#, &Overrides::default());
        assert!(said(twice).contains("body \"brick\" is a row of the scene, and is in what its maker handed over whole as well"));
        let unknown = Layer::parse(&data("made.scene.ron"), r#"(format: 1, name: "made", role: Scene, layers: [Made(by: "test:moon", with: ())])"#).unwrap();
        let e = Stack::open_layer(unknown, &reg, &Overrides::default()).err().unwrap();
        assert!(e.to_string().contains("made by \"test:moon\", which is not registered"), "{e}");
    }

    fn failed(sim: Result<Simulation>) -> String {
        format!("{:#}", sim.err().expect("an error"))
    }

    /// The yard's simulation, all of it from its file: the parts its
    /// table names and no others, its own kind of body of its own
    /// materials - and a crate of it let fall comes to rest on the turf.
    #[test]
    fn the_yards_simulation_is_its_files() {
        use voxel_sim::app::Time;
        use voxel_sim::data::BodyLibrary;
        use voxel_sim::physics::{Matters, PhysicsConfig, Pose, Sleep};
        use voxel_sim::voxels::{Phase, WorldVoxels};
        let reg = Registry::core();
        let scene = Scene::read(&yard_file(), &reg, &Overrides::default()).unwrap();
        assert!(scene.simulates());
        assert_eq!(scene.sim_parts(), ["physics", "rubble", "liquids", "sheets"]);
        assert_eq!((scene.role("sheet-liquid"), scene.role("lava")), (Some(4), None));

        let Simulation { mut sim, library, settled, .. } = scene.simulation().unwrap();
        let world = &sim.world;
        // the parts named are there, with the engine's own numbers ...
        assert_eq!(world.resource::<Time>().dt.to_bits(), (1.0f32 / 60.0).to_bits());
        let config = *world.resource::<PhysicsConfig>();
        assert_eq!((config.gravity.to_array(), config.substeps), ([0.0, -9.81, 0.0], 4));
        let rubble = world.resource::<voxel_sim::rubble::Settling>();
        assert_eq!((rubble.after_s, rubble.most), (1.0, 8));
        assert!(Arc::ptr_eq(&rubble.changed, &settled) && Arc::ptr_eq(&rubble.edits, &scene.voxels().unwrap()));
        let flow = world.resource::<voxel_sim::fluid::Flow>();
        assert_eq!((flow.hz, flow.most, flow.most_made), (30.0, 4096, 1 << 21));
        assert!(Arc::ptr_eq(&flow.changed, &settled));
        // (the sheets are of the material the scene gives that part to)
        assert_eq!(world.resource::<voxel_sim::sheet::Sheeted>().material, 4);
        // ... and the ones not named are not
        assert!(!world.has_resource::<voxel_sim::gas::GasKinds>());
        drop((rubble, flow));

        // what each material is to a body: as its row says, and where a
        // row says nothing, as its look has it
        let matters = world.resource::<Matters>().clone();
        let is = |id: usize| (matters.0[id].phase, matters.0[id].density, matters.0[id].friction, matters.0[id].restitution);
        assert_eq!(is(1), (Phase::Solid, 1400.0, 0.65, 0.02));
        assert_eq!(is(2), (Phase::Solid, 2600.0, 0.80, 0.08));
        assert_eq!(is(3), (Phase::Solid, 700.0, 0.55, 0.10));
        assert_eq!((matters.0[4].phase, matters.0[4].density), (Phase::Liquid, 1000.0));
        assert_eq!(world.resource::<WorldVoxels>().phases()[..5], [Phase::Solid, Phase::Solid, Phase::Solid, Phase::Solid, Phase::Liquid]);
        assert!(world.resource::<WorldVoxels>().edits.is_some());

        // its one kind of body: a crate of oak, three quarters of a metre
        // each way, of oak's weight
        let names: Vec<&String> = library.by_name.keys().collect();
        assert_eq!(names, ["yard:crate"]);
        let shape = &library.models[library.by_name["yard:crate"] as usize];
        assert_eq!((shape.dims, shape.mats.iter().all(|&m| m == 3)), ([12, 12, 12], true));
        assert!((shape.mass - 700.0 * 0.75f32.powi(3)).abs() < 0.5, "{}", shape.mass);
        assert_eq!(world.resource::<BodyLibrary>().models.len(), 1);

        // Let fall from a metre over the turf, it lies on it: its middle
        // half its height over the ground's top at 32 m, and asleep.
        let body = library.body("yard:crate", glam::DVec3::new(505.0, 33.4, 510.0), glam::Quat::IDENTITY).unwrap();
        let fallen = sim.world.spawn(body);
        for _ in 0..360 {
            sim.step();
        }
        let (at, asleep) = (sim.world.read::<Pose>().get(fallen).unwrap().pos, sim.world.read::<Sleep>().get(fallen).unwrap().asleep);
        assert!((at.y - 32.375).abs() < 0.02 && (at.x - 505.0).abs() < 0.05 && (at.z - 510.0).abs() < 0.05, "{at:?}");
        assert!(asleep, "it has not come to rest");
        // (nothing of the world was changed by that)
        assert!(settled.lock().unwrap().is_empty());
    }

    #[derive(serde::Deserialize, Default)]
    #[serde(default, deny_unknown_fields)]
    struct Tides {
        every_s: f32,
    }

    /// A game's own part of a simulation: it leaves its mark and how
    /// many of the engine's were there before it.
    fn tides(row: &Tides, sim: &mut voxel_sim::app::Sim, build: &crate::SimBuild) -> Result<()> {
        let before = [
            sim.world.has_resource::<voxel_sim::physics::Matters>(),
            sim.world.has_resource::<voxel_sim::rubble::Settling>(),
            sim.world.has_resource::<voxel_sim::fluid::Flow>(),
            sim.world.has_resource::<voxel_sim::sheet::Sheeted>(),
        ];
        sim.world.insert_resource((row.every_s, before, build.sheet_liquid, build.library.models.len()));
        Ok(())
    }

    /// The parts of a simulation are added in the engine's order however
    /// a file names them, a game's own among them by its number; and what
    /// a `sim` table may not say.
    #[test]
    fn a_simulations_parts_are_added_in_the_engines_order() {
        let mut reg = Registry::core();
        reg.subsystem::<Tides>("test:tides", 35, tides);
        let open = |change: &dyn Fn(&str) -> String, over: &Overrides| {
            let file = yard_file();
            let changed = change(&std::fs::read_to_string(&file).unwrap());
            let mut layer = Layer::parse(&file, &changed)?;
            // This fixture switches sheets off to test subsystem order.
            layer.entities.retain(|r| r.id.0 != "pond.spring");
            Scene::of(Stack::open_layer(layer, &reg, over)?, &reg, over)
        };
        let none = Overrides::default();
        let table = "\"sim\": {\n            \"physics\": (),\n            \"rubble\": (),\n            \"liquids\": (),\n            \"sheets\": (),\n        }";
        let with = |rows: &'static str| move |text: &str| swap(table, rows)(text);

        // written backwards, with a game's part first: the engine's order
        let scene = open(
            &with("\"sim\": { \"test:tides\": (every_s: 44700.0), \"sheets\": (), \"liquids\": (most_a_step: 64), \"rubble\": (), \"physics\": (tick_hz: 120.0, gravity: (0.0, -1.62, 0.0)) }"),
            &none,
        )
        .unwrap();
        assert_eq!(scene.sim_parts(), ["physics", "rubble", "test:tides", "liquids", "sheets"]);
        let sim = scene.simulation().unwrap().sim;
        // (after the rubble, before the liquids; and handed what the scene has)
        type Mark = (f32, [bool; 4], Option<u8>, usize);
        assert_eq!(*sim.world.resource::<Mark>(), (44700.0, [true, true, false, false], Some(4), 1));
        // a row's numbers are the part's; the ones it leaves out, the engine's
        assert_eq!(sim.world.resource::<voxel_sim::app::Time>().dt.to_bits(), (1.0f32 / 120.0).to_bits());
        let config = *sim.world.resource::<voxel_sim::physics::PhysicsConfig>();
        assert_eq!((config.gravity.to_array(), config.substeps), ([0.0, -1.62, 0.0], 4));
        let flow = sim.world.resource::<voxel_sim::fluid::Flow>();
        assert_eq!((flow.hz, flow.most, flow.most_made), (30.0, 64, 1 << 21));
        drop(flow);

        // a part put out of use by whoever opens the scene is not added
        let still = Overrides { hide: vec![("sim".into(), "liquids".into())], ..Default::default() };
        let scene = open(&as_it_is, &still).unwrap();
        assert_eq!(scene.sim_parts(), ["physics", "rubble", "sheets"]);
        assert!(!scene.simulation().unwrap().sim.world.has_resource::<voxel_sim::fluid::Flow>());

        // gases and soft things, of no kinds: the parts are there with nothing to step
        let scene = open(&with("\"sim\": { \"physics\": (), \"soft\": (), \"gases\": (steps_hz: 20.0) }"), &none).unwrap();
        assert_eq!(scene.sim_parts(), ["physics", "soft", "gases"]);
        assert!(scene.simulation().unwrap().sim.world.resource::<voxel_sim::gas::GasKinds>().names.is_empty());

        // no table: a scene that is only looked at
        let scene = open(&with("\"nothing\": {}"), &none).unwrap();
        assert!(!scene.simulates());
        assert!(failed(scene.simulation()).contains("it names no part of a simulation"));
        // a part nobody registered, a number the part has not: found when the scene is opened
        assert!(said(open(&with("\"sim\": { \"physics\": (), \"weather\": () }"), &none)).contains("sim \"weather\": no such part of a simulation is registered (there are: gases, liquids, physics, rubble, sheets, soft, test:tides)"));
        assert!(said(open(&with("\"sim\": { \"physics\": (tick: 60.0) }"), &none)).contains("sim \"physics\""));
        // every part but the first is of a world that bodies meet
        let scene = open(&with("\"sim\": { \"sheets\": () }"), &none).unwrap();
        assert!(failed(scene.simulation()).contains("sim \"sheets\": it is a part of a simulation that has \"physics\""));
        // a part a material plays, given to one the scene has not; a body of one
        assert!(said(open(&swap("\"sheet-liquid\": (material: \"water\")", "\"sheet-liquid\": (material: \"brine\")"), &none)).contains("role \"sheet-liquid\" is given to the material \"brine\""));
        assert!(said(open(&swap("shape: Box(12, 12, 12), material: \"oak\"", "shape: Box(12, 12, 12), material: \"pine\""), &none)).contains("body \"yard:crate\" is of the material \"pine\""));
        // with no role said, the sheets are of the first liquid the materials have
        let scene = open(&swap("\"role\": {\n            \"sheet-liquid\": (material: \"water\"),\n        },", ""), &none).unwrap();
        assert_eq!(scene.role("sheet-liquid"), None);
        assert_eq!(scene.simulation().unwrap().sim.world.resource::<voxel_sim::sheet::Sheeted>().material, 4);
    }

    /// The wind the gases drift on, against main()'s lines as they were.
    #[test]
    fn the_gases_wind_is_as_it_was_reckoned() {
        use voxel_engine::effects::Wind;
        let was = |wind: Option<&Wind>| match wind {
            Some(w) => {
                let len = (w.direction[0] * w.direction[0] + w.direction[1] * w.direction[1]).sqrt().max(1e-6);
                let speed = (0.6 * w.strength).clamp(0.2, 3.0);
                [w.direction[0] / len * speed, 0.0, w.direction[1] / len * speed]
            }
            None => [0.4, 0.0, 0.1],
        };
        let blowing = |direction: [f32; 2], strength: f32| Wind { direction, strength, gust_m: 9.0, speed_m_s: 3.2, reach_m: 14.0 };
        for wind in [blowing([0.8, 0.6], 1.25), blowing([-3.0, 0.5], 0.1), blowing([0.0, 0.0], 2.0), blowing([0.3, -0.9], 40.0)] {
            assert_eq!(crate::sim::gas_wind(Some(&wind)).map(f32::to_bits), was(Some(&wind)).map(f32::to_bits), "{wind:?}");
        }
        assert_eq!(crate::sim::gas_wind(None), [0.4, 0.0, 0.1]);
        // the test scene's breeze up its valley, at a walk
        let breeze = crate::sim::gas_wind(Some(&blowing([0.8, 0.6], 1.25)));
        assert!((breeze[0] - 0.6).abs() < 1e-6 && breeze[1] == 0.0 && (breeze[2] - 0.45).abs() < 1e-6, "{breeze:?}");
    }
}
