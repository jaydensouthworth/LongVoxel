//! Triangle actors for low-poly props and characters. One immutable GLB
//! asset supplies geometry and named animations to all its instances.
mod catalog;
pub(crate) use catalog::Catalog;
mod glb;
mod pick;
mod pose;
mod root_motion;
use crate::animation::{events, ActorKind, Marker};
use crate::{Cost, Id, Part, RefTo, Registry, Scene, Stage, WorldTransform};
use anyhow::{ensure, Context, Result};
use glam::{Affine3A, Vec3};
pub use pick::Hit;
pub use pose::Poses;
use pose::{Clip, Local};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};
use voxel_engine::mesh::Geometry;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mesh {
    pub file: PathBuf,
    /// Game-specific timing on named clips without modifying the GLB.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub markers: BTreeMap<String, Vec<Marker>>,
}
impl Part for Mesh {
    const NAME: &'static str = "mesh";
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshActor {
    pub mesh: String,
    /// An empty name means the asset's authored rest pose.
    #[serde(default)]
    pub clip: String,
    #[serde(default)]
    pub phase_s: f64,
    #[serde(default = "one")]
    pub speed: f64,
    #[serde(default = "yes")]
    pub looping: bool,
}
fn yes() -> bool {
    true
}
fn one() -> f64 {
    1.
}
impl Part for MeshActor {
    const NAME: &'static str = "MeshActor";
}

pub(crate) fn register(reg: &mut Registry) {
    let mesh = reg.def::<Mesh>();
    mesh.cost = Cost::Mesh;
    mesh.field_cost = &[("markers", Cost::Markers)];
    let part = reg.part::<MeshActor>();
    part.cost = Cost::Reupload;
    part.refs = Some(|fields, say| {
        if let Ok(actor) = fields.to::<MeshActor>() {
            say(RefTo::Def {
                kind: Mesh::NAME,
                name: &actor.mesh,
            });
        }
    });
}

pub(crate) fn source_path(stage: &Stage, name: &str) -> Result<PathBuf> {
    Ok(source(stage, name)?.0)
}

fn source(stage: &Stage, name: &str) -> Result<(PathBuf, Mesh)> {
    let mesh = stage
        .defs
        .get(Mesh::NAME)
        .and_then(|defs| defs.get(name))
        .with_context(|| format!("unknown mesh {name:?}"))?
        .to::<Mesh>()?;
    ensure!(
        !mesh.file.as_os_str().is_empty(),
        "mesh {name:?} needs a GLB file"
    );
    let layer = stage
        .def_field_written_in(Mesh::NAME, name, "file")
        .context("mesh has no source layer")?;
    let path = layer
        .parent()
        .context("mesh layer has no parent")?
        .join(&mesh.file);
    Ok((path, mesh))
}

const MAX_BYTES: usize = 128 << 20;

pub(crate) fn read_source(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file =
        std::fs::File::open(path).with_context(|| format!("opening mesh {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "expected a file at {}",
        path.display()
    );
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "mesh {} exceeds 128 MiB",
        path.display()
    );
    Ok(bytes)
}

struct Binding {
    node: usize,
    inverse_bind: Affine3A,
    /// Rest-space box around every vertex influenced by this joint.
    low: Vec3,
    high: Vec3,
}

pub struct Asset {
    geometry: Geometry,
    rest: Vec<Local>,
    node_names: Vec<Option<Box<str>>>,
    /// Parent before child even when the source file numbers children first.
    order: Vec<(usize, Option<usize>)>,
    bindings: Vec<Binding>,
    clips: BTreeMap<String, Clip>,
}
impl Asset {
    pub fn from_glb(bytes: &[u8]) -> Result<Self> {
        glb::parse(bytes)
    }
    /// Load the source with the same checks as a scene instance.
    pub fn read(path: &Path) -> Result<Self> {
        Self::from_glb(&read_source(path)?)
    }

    /// Joint matrices in asset space, including node transforms on
    /// unskinned props. Useful for previews and placement footprints.
    pub fn rest_joints(&self) -> Result<Vec<voxel_engine::mesh::Joint>> {
        let mut world = vec![Affine3A::IDENTITY; self.rest.len()];
        for &(node, parent) in &self.order {
            let base = parent.map_or(Affine3A::IDENTITY, |i| world[i]);
            world[node] = base * self.rest[node].affine();
        }
        self.bindings
            .iter()
            .map(|binding| {
                let m = world[binding.node] * binding.inverse_bind;
                ensure!(m.is_finite(), "nonfinite skin matrix");
                Ok(m.into())
            })
            .collect()
    }

    /// Check the event table and every actor, including disabled users,
    /// before switching a scene to an immutable replacement file.
    pub(crate) fn validate_replacement(&self, stage: &Stage, name: &str) -> Result<()> {
        let (_, definition) = source(stage, name)?;
        for (clip_name, markers) in definition.markers {
            let clip = self.clips.get(&clip_name).with_context(|| {
                format!("replacement lacks clip {clip_name:?} with scene events")
            })?;
            events::Track::compile(&clip_name, clip.seconds, markers)?;
        }
        for row in stage.entities() {
            let Some(actor) = stage.part::<MeshActor>(row)? else {
                continue;
            };
            if actor.mesh != name {
                continue;
            }
            ensure!(
                actor.clip.is_empty() || self.clips.contains_key(&actor.clip),
                "replacement lacks clip {:?} used by {}",
                actor.clip,
                row.id
            );
            if let Some(motion) = stage.part(row)? {
                self.bind_motion(motion)
                    .with_context(|| format!("root motion of {}", row.id))?;
            }
        }
        Ok(())
    }

    pub fn geometry(&self) -> &Geometry {
        &self.geometry
    }
    pub(crate) fn channels(&self, clip: &str) -> Result<Vec<crate::animation::Channel>> {
        let data = self.clips.get(clip).context("mesh clip not found")?;
        Ok(data
            .channels
            .iter()
            .map(|c| {
                let node = self.node_names[c.node]
                    .as_deref()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("node {}", c.node));
                crate::animation::Channel {
                    name: format!(
                        "{node}.{}",
                        match c.property {
                            gltf::animation::Property::Translation => "pos",
                            gltf::animation::Property::Rotation => "rot",
                            gltf::animation::Property::Scale => "scale",
                            gltf::animation::Property::MorphTargetWeights => "morph",
                        }
                    ),
                    times: c.times.iter().copied().map(f64::from).collect(),
                }
            })
            .collect())
    }
    pub fn clips(&self) -> impl Iterator<Item = (&str, f64)> {
        self.clips
            .iter()
            .map(|(name, clip)| (name.as_str(), clip.seconds))
    }
}

pub struct Actor {
    pub id: Id,
    pub root: WorldTransform,
    pub clip: String,
    pub phase_s: f64,
    pub speed: f64,
    pub looping: bool,
    pub enabled: bool,
    mesh: usize,
    motion: Option<Box<crate::animation::root_motion::Binding>>,
    started_s: Option<f64>,
    fade: Option<Box<crate::animation::playback::Fade<Local>>>,
}

#[derive(Default)]
pub struct Meshes {
    assets: Vec<Asset>,
    names: BTreeMap<String, usize>,
    actors: Vec<Actor>,
}

impl Scene {
    /// Load only assets with enabled users. Repeated instances share the
    /// same vertex and index ranges and draw together.
    pub fn meshes(&self) -> Result<Meshes> {
        let mut out = Meshes::default();
        for (id, actor) in instances(self)? {
            if !out.names.contains_key(&actor.mesh) {
                let (path, def) = source(self.stage(), &actor.mesh)?;
                let mut asset = Asset::read(&path).with_context(|| {
                    format!("loading mesh {:?} from {}", actor.mesh, path.display())
                })?;
                for (name, markers) in def.markers {
                    let clip = asset.clips.get_mut(&name).with_context(|| {
                        format!("markers on unknown clip {name:?} in mesh {:?}", actor.mesh)
                    })?;
                    clip.events = events::Track::compile(&name, clip.seconds, markers)?;
                }
                self.mesh_catalog.remember(&actor.mesh, path, &asset);
                out.names.insert(actor.mesh.clone(), out.assets.len());
                out.assets.push(asset);
            }
            let index = out.names[&actor.mesh];
            out.actors.push(out.actor(self, id, actor, index)?);
        }
        out.actors.sort_by_key(|a| a.mesh);
        Ok(out)
    }
}

fn instances(scene: &Scene) -> Result<Vec<(Id, MeshActor)>> {
    let world = scene.world();
    let Some(actors) = world.try_read::<MeshActor>() else {
        return Ok(Vec::new());
    };
    let ids = world.read::<Id>();
    let mut list = Vec::with_capacity(actors.len());
    for (entity, actor) in actors.iter() {
        let id = *ids.get(entity).context("mesh actor has no ID")?;
        let row = scene.row_of(id).context("mesh actor has no row")?;
        if scene.stage().in_use(row) {
            list.push((id, actor.clone()));
        }
    }
    Ok(list)
}

impl Meshes {
    /// Refresh event points without decoding or uploading the GLB again.
    pub fn sync_markers(&mut self, scene: &Scene) -> Result<()> {
        let mut updates = Vec::new();
        for (name, &index) in &self.names {
            let (_, mut source) = source(scene.stage(), name)?;
            for (clip, data) in &self.assets[index].clips {
                let markers = source.markers.remove(clip).unwrap_or_default();
                updates.push((
                    index,
                    clip.clone(),
                    events::Track::compile(clip, data.seconds, markers)?,
                ));
            }
            ensure!(source.markers.is_empty(), "unknown clip in mesh {name:?}");
        }
        for (index, name, track) in updates {
            self.assets[index].clips.get_mut(&name).unwrap().events = track;
        }
        Ok(())
    }

    pub fn assets(&self) -> impl ExactSizeIterator<Item = &Asset> {
        self.assets.iter()
    }
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.names.get(name).map(|&i| &self.assets[i])
    }
    pub fn actors(&self) -> &[Actor] {
        &self.actors
    }
    pub fn actors_mut(&mut self) -> impl Iterator<Item = &mut Actor> {
        self.actors.iter_mut()
    }
    pub fn joint_count(&self) -> usize {
        self.actors
            .iter()
            .map(|actor| self.assets[actor.mesh].bindings.len())
            .sum()
    }

    fn actor(&self, scene: &Scene, id: Id, a: MeshActor, mesh: usize) -> Result<Actor> {
        ensure!(
            a.speed.is_finite() && a.phase_s.is_finite(),
            "invalid mesh actor time"
        );
        ensure!(
            a.clip.is_empty() || self.assets[mesh].clips.contains_key(&a.clip),
            "unknown clip {:?} in mesh {:?}",
            a.clip,
            a.mesh
        );
        let row = scene.row_of(id).context("mesh actor has no row")?;
        let motion = scene.stage().part(&scene.stage().entities()[row])?;
        Ok(Actor {
            id,
            root: scene.stage().placed(row),
            mesh,
            motion: motion
                .map(|m| self.assets[mesh].bind_motion(m))
                .transpose()?,
            clip: a.clip,
            speed: a.speed,
            phase_s: a.phase_s,
            looping: a.looping,
            enabled: true,
            started_s: None,
            fade: None,
        })
    }

    pub(crate) fn gather_events(&self, interval: &mut events::Interval<'_>) -> Result<()> {
        for a in self
            .actors
            .iter()
            .filter(|a| a.enabled && !a.clip.is_empty())
        {
            let clip = self.assets[a.mesh]
                .clips
                .get(&a.clip)
                .with_context(|| format!("unknown mesh clip {:?}", a.clip))?;
            clip.events.gather(
                interval,
                events::Player {
                    id: a.id,
                    kind: ActorKind::Mesh,
                    root: a.root,
                    phase_s: a.phase_s,
                    speed: a.speed,
                    looping: a.looping,
                    started_s: a.started_s,
                },
            )?;
        }
        Ok(())
    }

    /// Update instances without opening unchanged GLB files. Return false
    /// when a new asset must be loaded. Failures leave the old list intact.
    pub fn try_sync_instances(&mut self, scene: &Scene) -> Result<bool> {
        self.try_sync_with_capacity(scene, usize::MAX)
    }

    /// A host with a fixed GPU palette can decline the new instance list
    /// before replacing anything and install a larger table separately.
    pub fn try_sync_with_capacity(&mut self, scene: &Scene, capacity: usize) -> Result<bool> {
        if self.actors.is_empty() && scene.world().try_read::<MeshActor>().is_none() {
            return Ok(true);
        }
        let mut actors = Vec::with_capacity(self.actors.len());
        for (id, a) in instances(scene)? {
            let Some(&mesh) = self.names.get(&a.mesh) else {
                return Ok(false);
            };
            actors.push(self.actor(scene, id, a, mesh)?);
        }
        if actors
            .iter()
            .map(|a| self.assets[a.mesh].bindings.len())
            .sum::<usize>()
            > capacity
        {
            return Ok(false);
        }
        actors.sort_by_key(|a| a.mesh);
        self.actors = actors;
        Ok(true)
    }
}
