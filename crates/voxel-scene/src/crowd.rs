//! Large groups of individually addressable, moving voxel characters.
//! A Formation is an authored spawn description. A Crowd is the running
//! ECS world. Game orders and selection use stable IDs, never draw indices.
mod ground;
mod snapshot;
mod spacing;
pub use ground::WalkStats;
pub use snapshot::{Arrivals, Snapshot};
mod movement;
mod orders;
pub use orders::{Company, Destination, MarchPlan, MarchPlanner, OrderReport, Orders};
mod path;
mod walk;
pub use path::PathSearch;
pub use walk::{Surface, WalkMap};
mod queries;
use crate::{animation::Rig, Entities, Id, Part, RefTo, Registry, Scene, WorldTransform};
use anyhow::{ensure, Context, Result};
use glam::{DVec3, Vec2};
pub use movement::Unit;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub use voxel_ecs::id::IdMint;
use voxel_engine::{
    crowd::{Frame, Model},
    types::Camera,
};

/// Rank and file dimensions along local X and Z. Slots are centred on
/// the entity transform. The first rank faces +X before the root turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Formation {
    pub rig: String,
    pub clip: String,
    pub size: [u32; 2],
    #[serde(default = "default_spacing")]
    pub spacing_m: [f32; 2],
    #[serde(default)]
    pub team: u32,
    /// Swap a material, e.g. ("jacket","blue"). Sharing a rig among
    /// teams never duplicates the geometry or the animation table.
    #[serde(default)]
    pub uniform: Option<[String; 2]>,
    #[serde(default = "default_speed")]
    pub speed_mps: f32,
    /// Metres travelled in one complete animation cycle.
    #[serde(default = "default_stride")]
    pub stride_m: f32,
    /// Local offsets to visit repeatedly, returning to the spawn point
    /// after the last. An empty route waits for orders.
    #[serde(default)]
    pub patrol: Vec<[f64; 3]>,
    /// Project slots to the terrain and route individual walkers around
    /// voxel obstacles. Heights of patrol offsets then come from the map.
    #[serde(default)]
    pub grounded: bool,
    /// Additional horizontal range for live orders beyond the patrol
    /// footprint and its built-in 14 m route clearance. In metres per side.
    #[serde(default)]
    pub roam_m: f32,
    /// Ground patrols with a shared name match pace to the slowest
    /// planned circuit. Individual move orders use the full speed.
    #[serde(default)]
    pub march: Option<String>,
}

fn default_spacing() -> [f32; 2] {
    [1.8, 1.5]
}
fn default_speed() -> f32 {
    1.5
}
fn default_stride() -> f32 {
    1.5
}

impl Part for Formation {
    const NAME: &'static str = "Formation";
}

pub(crate) fn register(reg: &mut Registry) {
    let part = reg.part::<Formation>();
    part.cost = crate::Cost::Formation;
    part.refs = Some(|fields, say| {
        if let Ok(f) = fields.to::<Formation>() {
            say(RefTo::Def {
                kind: Rig::NAME,
                name: &f.rig,
            });
            if let Some(uniform) = &f.uniform {
                for name in uniform {
                    say(RefTo::Def {
                        kind: "material",
                        name,
                    });
                }
            }
        }
    });
}

#[derive(Clone)]
struct Group {
    id: Id,
    root: WorldTransform,
    source: Formation,
    model: usize,
    team: u32,
    uniform: [u8; 2],
    speed_mps: f32,
    cycles_per_m: f32,
    origin: DVec3,
    rank_step: DVec3,
    file_step: DVec3,
    files: u32,
    facing: Vec2,
    route: Vec<DVec3>,
    ground: Option<std::sync::Arc<ground::Ground>>,
}

impl Group {
    fn spawn_at(&self, slot: u32) -> DVec3 {
        if let Some(g) = &self.ground {
            g.slots[slot as usize].at
        } else {
            self.ideal(slot)
        }
    }
    fn patrol(&self, slot: u32) -> &[DVec3] {
        if let Some(g) = &self.ground {
            &g.slots[slot as usize].offsets
        } else {
            &self.route
        }
    }
    fn ideal(&self, slot: u32) -> DVec3 {
        self.origin
            + self.rank_step * (slot / self.files) as f64
            + self.file_step * (slot % self.files) as f64
    }
}

/// The units have their own runtime ECS, separate from authored rows.
/// Share the game's session mint to refer to them from other worlds.
pub struct Crowd {
    world: Entities,
    groups: Vec<Group>,
    models: std::sync::Arc<[Model]>,
    generation: std::sync::Arc<()>,
    walk_stats: WalkStats,
    walk_stamp: Option<walk::Stamp>,
    // Reject late order batches from other worlds, seeks or edited maps.
    order_epoch: std::sync::Arc<()>,
    spacing: Vec<spacing::Neighbors>,
    // Reused only for game-supplied collision resolution after separation.
    prior: Vec<movement::Prior>,
}

impl Default for Crowd {
    fn default() -> Self {
        let mut world = Entities::new();
        world.register::<Unit>();
        Self {
            world,
            groups: vec![],
            models: Default::default(),
            generation: Default::default(),
            walk_stats: WalkStats::default(),
            walk_stamp: None,
            order_epoch: Default::default(),
            spacing: vec![],
            prior: vec![],
        }
    }
}

struct SpawnPlan {
    groups: Vec<(Group, u32)>,
    sources: Vec<(Id, (String, String))>,
}

impl Scene {
    /// Use a private ID namespace for a standalone preview.
    pub fn crowd(&self) -> Result<Crowd> {
        self.crowd_with(&IdMint::new())
    }

    pub fn crowd_with(&self, mint: &IdMint) -> Result<Crowd> {
        self.plan_crowd(None)?.run_with(mint)
    }

    /// Capture the formation descriptions, shared rig inputs, and the
    /// streaming terrain readers. Pass a previous preview to reuse a loaded
    /// atlas when only placement or orders have changed. The caller owns
    /// synchronization with subsequent edits while a plan is in flight.
    pub fn plan_crowd(&self, previous: Option<&Crowd>) -> Result<CrowdPlan> {
        let SpawnPlan { groups, sources } = SpawnPlan::from_stage(self.stage(), self.materials())?;
        let input = if groups.iter().any(|(group, _)| group.source.grounded) {
            ground::validate(&groups)?;
            Some(walk::Input::capture(self, previous)?)
        } else {
            None
        };
        let generation = self.rig_generation.clone();
        let reusable = previous.filter(|p| {
            std::sync::Arc::ptr_eq(&p.generation, &generation)
                && p.models.len() == sources.len()
                && p.groups.iter().all(|group| {
                    let (_, (rig, clip)) = &sources[group.model];
                    &group.source.rig == rig && &group.source.clip == clip
                })
        });
        let models = if let Some(p) = reusable {
            Models::Shared(p.models.clone())
        } else {
            let mut load = Vec::with_capacity(sources.len());
            for (id, (rig, clip)) in sources {
                load.push(
                    self.crowd_source(id, &rig, &clip)
                        .with_context(|| format!("formation rig {rig:?} clip {clip:?}"))?,
                );
            }
            Models::Build(load)
        };
        Ok(CrowdPlan {
            generation,
            models,
            input,
            groups,
        })
    }
}

enum Models {
    Shared(std::sync::Arc<[Model]>),
    Build(Vec<crate::animation::CrowdSource>),
}

/// Send this to a worker to sample navigable ground, solve all paths and
/// construct the instance ECS without borrowing the editor or renderer.
pub struct CrowdPlan {
    groups: Vec<(Group, u32)>,
    models: Models,
    input: Option<walk::Input>,
    generation: std::sync::Arc<()>,
}
impl CrowdPlan {
    pub fn run(self) -> Result<Crowd> {
        self.run_with(&IdMint::new())
    }
    pub fn run_with(self, mint: &IdMint) -> Result<Crowd> {
        let Self {
            mut groups,
            models,
            input,
            generation,
        } = self;
        let (walk_stats, walk_stamp) = match input {
            Some(input) => (ground::prepare(&input, &mut groups)?, input.stamp),
            None => (WalkStats::default(), None),
        };
        let models = match models {
            Models::Shared(models) => models,
            Models::Build(source) => source
                .into_iter()
                .map(|s| s.bake())
                .collect::<Result<Vec<_>>>()?
                .into(),
        };
        let mut out = Crowd {
            models,
            generation,
            walk_stats,
            walk_stamp,
            ..Default::default()
        };
        for (group, count) in groups {
            let index = out.groups.len() as u32;
            for slot in 0..count {
                let id = mint.mint();
                out.world
                    .spawn_id(id, (Unit::new(id, index, &group, slot),));
            }
            out.groups.push(group);
        }
        out.enable_spacing(true);
        Ok(out)
    }
}

impl SpawnPlan {
    fn from_stage(
        stage: &crate::Stage,
        materials: &voxel_engine::material::MaterialRegistry,
    ) -> Result<Self> {
        // Validate the complete spawn request before baking or allocating
        // entities. A mistyped dimension must not exhaust the session.
        const MAX_UNITS: usize = 1_048_576;
        const MAX_ASSETS: usize = 32;
        let mut count = 0usize;
        let mut groups = Vec::new();
        let mut recipes = BTreeMap::new();
        let mut sources = Vec::new();
        for (row, record) in stage.entities().iter().enumerate() {
            if !stage.in_use(row) {
                continue;
            }
            let Some(f) = stage.part::<Formation>(record)? else {
                continue;
            };
            let id = stage.id(row);
            let [ranks, files] = f.size;
            let n = ranks
                .checked_mul(files)
                .context("formation size overflow")? as usize;
            ensure!(
                n > 0 && n <= MAX_UNITS - count,
                "invalid formation size or more than {MAX_UNITS} units"
            );
            count += n;
            let key = (f.rig.clone(), f.clip.clone());
            let model = *recipes.entry(key.clone()).or_insert_with(|| {
                sources.push((id, key));
                sources.len() - 1
            });
            ensure!(
                sources.len() <= MAX_ASSETS,
                "more than {MAX_ASSETS} different crowd clips"
            );
            let group = formation_group(materials, id, stage.placed(row), &f, model)
                .with_context(|| format!("formation {id:?}"))?;
            groups.push((group, n as u32));
        }
        Ok(Self { groups, sources })
    }
}

/// Reuse the spawn planner before an edit is published. No map sampling,
/// entity allocations or animation atlas baking occurs at this point.
pub(crate) fn validate_edits(
    stage: &crate::Stage,
    materials: &voxel_engine::material::MaterialRegistry,
) -> Result<()> {
    let plan = SpawnPlan::from_stage(stage, materials)?;
    ground::validate(&plan.groups)?;
    let mut rigs = BTreeMap::new();
    for (_, (name, clip)) in plan.sources {
        if !rigs.contains_key(&name) {
            let rig = stage
                .defs
                .get(Rig::NAME)
                .and_then(|defs| defs.get(&name))
                .with_context(|| format!("unknown formation rig {name:?}"))?
                .to::<Rig>()?;
            ensure!(
                !rig.parts.is_empty() && rig.parts.len() <= voxel_engine::crowd::MAX_PARTS,
                "invalid number of parts in formation rig {name:?}"
            );
            rigs.insert(name.clone(), rig);
        }
        ensure!(
            rigs[&name].clips.contains_key(&clip),
            "unknown formation clip {clip:?} in {name:?}"
        );
    }
    Ok(())
}

pub(crate) fn validate_pose(root: WorldTransform) -> Result<()> {
    let turn = root.rot.as_dquat().normalize();
    ensure!(
        (root.scale - 1.).abs() < 1e-6 && (turn * DVec3::Y - DVec3::Y).length_squared() < 1e-10,
        "formations require unit scale and an upright transform"
    );
    Ok(())
}

fn formation_group(
    materials: &voxel_engine::material::MaterialRegistry,
    id: Id,
    root: WorldTransform,
    f: &Formation,
    model: usize,
) -> Result<Group> {
    ensure!(
        f.spacing_m.iter().all(|d| d.is_finite() && *d > 0.),
        "spacing must be positive"
    );
    ensure!(
        f.speed_mps.is_finite()
            && f.speed_mps >= 0.
            && f.stride_m.is_finite()
            && f.stride_m > 0.
            && f.stride_m.recip().is_finite(),
        "invalid speed or stride"
    );
    ensure!(
        f.roam_m.is_finite() && f.roam_m >= 0.,
        "invalid roaming margin"
    );
    let origin = DVec3::from(root.at);
    let turn = root.rot.as_dquat().normalize();
    validate_pose(root)?;
    let uniform = match &f.uniform {
        None => [0, 0],
        Some([from, to]) => {
            let material = |name: &str| {
                crate::kinds::material_id(materials, name)
                    .filter(|&id| id != 0)
                    .with_context(|| format!("unknown formation material {name:?}"))
            };
            [material(from)?, material(to)?]
        }
    };
    let facing = turn * DVec3::X;
    let rank_step = facing * f.spacing_m[0] as f64;
    let file_step = turn * DVec3::Z * f.spacing_m[1] as f64;
    let rank = rank_step * (f.size[0] - 1) as f64;
    let file = file_step * (f.size[1] - 1) as f64;
    let start = origin - (rank + file) * 0.5;
    ensure!(start.is_finite(), "invalid formation origin");
    let mut route = Vec::new();
    for &offset in &f.patrol {
        let mut delta = turn * DVec3::from(offset);
        if f.grounded && delta.y.is_finite() {
            delta.y = 0.;
        }
        ensure!(
            delta.length_squared().is_finite() && (start + delta).is_finite(),
            "invalid formation waypoint"
        );
        if Some(&delta) != route.last() && (!route.is_empty() || delta != DVec3::ZERO) {
            route.push(delta);
        }
    }
    if let Some(name) = &f.march {
        ensure!(
            !name.trim().is_empty() && f.grounded && f.speed_mps > 0. && !route.is_empty(),
            "a march needs a name and a moving grounded patrol"
        );
    }
    if !route.is_empty() && route.last() != Some(&DVec3::ZERO) {
        route.push(DVec3::ZERO);
    }
    Ok(Group {
        id,
        root,
        source: f.clone(),
        model,
        team: f.team,
        uniform,
        speed_mps: f.speed_mps,
        cycles_per_m: f.stride_m.recip(),
        origin: start,
        rank_step,
        file_step,
        files: f.size[1],
        facing: Vec2::new(facing.x as f32, facing.z as f32),
        route,
        ground: None,
    })
}

impl Crowd {
    pub fn world(&self) -> &Entities {
        &self.world
    }

    /// Add game components or run game systems. Only units with the
    /// engine's Unit component take part in movement and rendering.
    pub fn world_mut(&mut self) -> &mut Entities {
        &mut self.world
    }
    /// True when a renderer can keep its existing immutable model buffers.
    pub fn shares_models(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.models, &other.models)
    }

    pub fn follows_terrain(&self) -> bool {
        self.walk_stats.maps > 0
    }

    pub fn models(&self) -> &[Model] {
        &self.models
    }
    pub fn len(&self) -> usize {
        self.world.read::<Unit>().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Prepare a reusable, camera-relative batch for the interpolated
    /// frame. Alpha goes from the preceding tick (0) to the current (1).
    pub fn frame(
        &self,
        camera: Camera,
        viewport: [u32; 2],
        alpha: f32,
        out: &mut Frame,
    ) -> Result<()> {
        ensure!(
            (0.0..=1.).contains(&alpha),
            "invalid interpolation fraction"
        );
        let mut view = out.begin(&self.models, camera, viewport)?;
        for (_, unit) in self.world.read::<Unit>().iter() {
            let group = &self.groups[unit.group as usize];
            view.push_on_slope(group.model, unit.instance(group, alpha), unit.gradient);
        }
        Ok(())
    }
}
