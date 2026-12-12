//! Inspect and edit a shared animation without altering the actor clock.
//! Commands name a revision so a stale row in an editor cannot overwrite
//! a later edit to the same clip or another actor's definition.
use super::{
    events, rotation, ActorKind, Animated, Animations, Clip, CompiledClip, Id, Key, Marker, Part,
    Rig, Rot, Scene,
};
use crate::{
    file::raw_of,
    mesh::{Mesh, MeshActor, Meshes},
    Change, Fields, Target,
};
use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipPreview<'a> {
    pub entity: Id,
    pub kind: ActorKind,
    pub clip: &'a str,
    pub time_s: f64,
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub name: String,
    pub times: Vec<f64>,
}

#[derive(Debug)]
pub struct Timeline {
    pub entity: Id,
    pub kind: ActorKind,
    pub name: String,
    pub asset: String,
    pub assigned: String,
    pub clips: Vec<String>,
    pub seconds: f64,
    pub looping: bool,
    pub markers: Vec<Marker>,
    pub tracks: Vec<Channel>,
    revision: u64,
    keys: BTreeMap<String, Vec<Key>>,
}

fn definition<T: Part>(scene: &Scene, name: &str) -> Result<T> {
    scene
        .defs(T::NAME)
        .find(|(key, _)| *key == name)
        .with_context(|| format!("missing {} {:?}", T::NAME, name))?
        .1
        .to()
}

pub(crate) fn markers_only(before: &Fields, after: &Fields) -> bool {
    fn motion(fields: &Fields) -> Result<Rig> {
        let mut rig = fields.to::<Rig>()?;
        for clip in rig.clips.values_mut() {
            clip.markers.clear();
        }
        Ok(rig)
    }
    matches!((motion(before),motion(after)),(Ok(a),Ok(b)) if a == b)
}

impl Scene {
    /// Read the selected clip using the mesh tables already loaded for
    /// the view. A GLB in its rest pose initially displays its first clip.
    pub fn timeline(
        &self,
        entity: Id,
        kind: ActorKind,
        requested: Option<&str>,
        meshes: &Meshes,
    ) -> Result<Timeline> {
        let row = self.row_of(entity).context("missing animation target")?;
        ensure!(
            self.stage().in_use(row),
            "enable the actor before opening its timeline"
        );
        let revision = self.inspection_revision();
        match kind {
            ActorKind::Voxel => {
                let actor = self
                    .typed::<Animated>(entity)
                    .context("select an Animated actor")?;
                let mut rig: Rig = definition(self, &actor.rig)?;
                let name = requested.unwrap_or(&actor.clip);
                let clips = rig.clips.keys().cloned().collect();
                let clip = rig
                    .clips
                    .remove(name)
                    .with_context(|| format!("unknown clip {name:?}"))?;
                let tracks = rig
                    .parts
                    .into_iter()
                    .map(|bone| Channel {
                        times: clip
                            .tracks
                            .get(&bone.name)
                            .into_iter()
                            .flatten()
                            .map(|k| k.t)
                            .collect(),
                        name: bone.name,
                    })
                    .collect();
                Ok(Timeline {
                    entity,
                    kind,
                    revision,
                    asset: actor.rig.clone(),
                    assigned: actor.clip.clone(),
                    name: name.to_owned(),
                    clips,
                    seconds: clip.seconds,
                    looping: clip.looping,
                    markers: clip.markers,
                    tracks,
                    keys: clip.tracks,
                })
            }
            ActorKind::Mesh => {
                let actor = self
                    .typed::<MeshActor>(entity)
                    .context("select a MeshActor")?;
                let asset = meshes
                    .asset(&actor.mesh)
                    .context("actor mesh is not loaded")?;
                let mut source: Mesh = definition(self, &actor.mesh)?;
                let clips: Vec<_> = asset.clips().map(|(n, _)| n.to_owned()).collect();
                let first = clips.first().context("this GLB has no animation clips")?;
                let name = requested.unwrap_or(if actor.clip.is_empty() {
                    first
                } else {
                    &actor.clip
                });
                let seconds = asset
                    .clips()
                    .find(|(n, _)| *n == name)
                    .with_context(|| format!("unknown mesh clip {name:?}"))?
                    .1;
                Ok(Timeline {
                    entity,
                    kind,
                    revision,
                    asset: actor.mesh.clone(),
                    assigned: actor.clip.clone(),
                    name: name.to_owned(),
                    seconds,
                    looping: actor.looping,
                    markers: source.markers.remove(name).unwrap_or_default(),
                    tracks: asset.channels(name)?,
                    keys: BTreeMap::new(),
                    clips,
                })
            }
        }
    }
}

impl Timeline {
    pub fn preview(&self, time_s: f64) -> ClipPreview<'_> {
        ClipPreview {
            entity: self.entity,
            kind: self.kind,
            clip: &self.name,
            time_s,
        }
    }

    /// Tag pending field edits with the scene version that supplied their values.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn current(&self, scene: &Scene) -> bool {
        self.revision == scene.inspection_revision() && scene.row_of(self.entity).is_some()
    }

    fn check(&self, scene: &Scene) -> Result<()> {
        ensure!(
            self.current(scene),
            "animation changed, reopen the timeline"
        );
        Ok(())
    }

    fn actor_change(&self, scene: &Scene, name: &str) -> Result<Change> {
        self.check(scene)?;
        let kind = match self.kind {
            ActorKind::Voxel => Animated::NAME,
            ActorKind::Mesh => MeshActor::NAME,
        };
        let id = scene.stage().entities()[scene.row_of(self.entity).context("missing actor")?]
            .id
            .clone();
        Ok(Change::Set {
            target: Target::Entity(id),
            kind: kind.into(),
            field: "clip".into(),
            value: Some(raw_of(&name)?),
        })
    }

    /// Make this the initial clip on the selected instance.
    pub fn assign(&self, scene: &Scene) -> Result<Change> {
        ensure!(self.assigned != self.name, "clip already assigned");
        ensure!(self.clips.contains(&self.name), "unknown clip");
        self.actor_change(scene, &self.name)
    }

    fn edit_voxel(
        &self,
        scene: &Scene,
        edit: impl FnOnce(&mut Clip) -> Result<()>,
    ) -> Result<Change> {
        self.check(scene)?;
        ensure!(
            self.kind == ActorKind::Voxel,
            "GLB keys belong to the source file"
        );
        let mut rig: Rig = definition(scene, &self.asset)?;
        let clip = rig
            .clips
            .get_mut(&self.name)
            .context("clip no longer exists")?;
        let before = clip.clone();
        edit(clip)?;
        ensure!(*clip != before, "clip unchanged");
        self.clips_change(&rig)
    }

    fn clips_change(&self, rig: &Rig) -> Result<Change> {
        Ok(Change::Set {
            target: Target::Def(Rig::NAME.into(), self.asset.clone()),
            kind: Rig::NAME.into(),
            field: "clips".into(),
            value: Some(raw_of(&rig.clips)?),
        })
    }

    /// Duplicate an editable voxel clip and switch this actor to the
    /// new clip in one history entry. Other actors retain their bindings.
    pub fn duplicate(&self, scene: &Scene, name: &str) -> Result<Change> {
        self.check(scene)?;
        ensure!(
            self.kind == ActorKind::Voxel,
            "GLB clips belong to the source file"
        );
        ensure!(
            !name.is_empty() && name.trim() == name && !name.chars().any(char::is_control),
            "invalid clip name"
        );
        let mut rig: Rig = definition(scene, &self.asset)?;
        let clip = rig.clips.get(&self.name).context("missing clip")?.clone();
        ensure!(
            rig.clips.insert(name.to_owned(), clip).is_none(),
            "clip {name:?} already exists"
        );
        Ok(Change::Group(vec![
            self.clips_change(&rig)?,
            self.actor_change(scene, name)?,
        ]))
    }

    /// Replace all markers in clip order. The name can repeat, including
    /// on two different events at the same time.
    pub fn set_markers(&self, scene: &Scene, markers: Vec<Marker>) -> Result<Change> {
        self.check(scene)?;
        ensure!(markers != self.markers, "markers unchanged");
        events::Track::compile(&self.name, self.seconds, markers.clone())?;
        if self.kind == ActorKind::Mesh {
            let mut mesh: Mesh = definition(scene, &self.asset)?;
            if markers.is_empty() {
                mesh.markers.remove(&self.name);
            } else {
                mesh.markers.insert(self.name.clone(), markers);
            }
            return Ok(Change::Set {
                target: Target::Def(Mesh::NAME.into(), self.asset.clone()),
                kind: Mesh::NAME.into(),
                field: "markers".into(),
                value: Some(raw_of(&mesh.markers)?),
            });
        }
        self.edit_voxel(scene, |clip| {
            clip.markers = markers;
            Ok(())
        })
    }

    /// Get a voxel track's exact key or interpolate an insertion with
    /// the same offset and rotation as the renderer.
    pub fn key_at(&self, track: usize, time_s: f64) -> Result<Key> {
        ensure!(
            self.kind == ActorKind::Voxel,
            "GLB keys belong to the source file"
        );
        ensure!(
            time_s.is_finite() && (0.0..=self.seconds).contains(&time_s),
            "time outside clip"
        );
        let channel = self.tracks.get(track).context("unknown track")?;
        let keys = self.keys.get(&channel.name).map_or(&[][..], Vec::as_slice);
        if let Some(key) = keys.iter().find(|k| k.t == time_s) {
            return Ok(*key);
        }
        let data = keys
            .iter()
            .map(|k| Ok((k.t, k.offset.into(), rotation(k.rot)?)))
            .collect::<Result<Vec<_>>>()?;
        let (offset, q) = CompiledClip::sample_keys(&data, time_s, self.seconds, self.looping);
        let q = q.as_quat();
        Ok(Key {
            t: time_s,
            offset: offset.to_array(),
            rot: Rot::Quat(q.x, q.y, q.z, q.w),
        })
    }

    /// Insert, update, move, or delete one voxel bone key. Reject a
    /// collision with a different key instead of silently overwriting it.
    pub fn set_key(
        &self,
        scene: &Scene,
        track: usize,
        old: Option<usize>,
        value: Option<Key>,
    ) -> Result<Change> {
        let channel = self.tracks.get(track).context("unknown track")?;
        self.edit_voxel(scene, |clip| {
            let keys = clip.tracks.entry(channel.name.clone()).or_default();
            if let Some(index) = old {
                ensure!(index < keys.len(), "key no longer exists");
                keys.remove(index);
            }
            if let Some(key) = value {
                ensure!(
                    (0.0..=clip.seconds).contains(&key.t)
                        && key.offset.iter().all(|v| v.is_finite()),
                    "invalid key"
                );
                rotation(key.rot)?;
                let index = keys.partition_point(|k| k.t < key.t);
                ensure!(
                    !keys.get(index).is_some_and(|k| k.t == key.t),
                    "a key already exists at that time"
                );
                keys.insert(index, key);
            }
            if keys.is_empty() {
                clip.tracks.remove(&channel.name);
            }
            Ok(())
        })
    }

    /// Change duration by stretching all keys and marker times together.
    pub fn retime(&self, scene: &Scene, seconds: f64, looping: bool) -> Result<Change> {
        ensure!(
            seconds.is_finite() && seconds > 0.,
            "duration must be positive"
        );
        self.edit_voxel(scene, |clip| {
            let scale = |t: f64| (t / clip.seconds) * seconds;
            if clip.seconds != seconds {
                for keys in clip.tracks.values_mut() {
                    for k in &mut *keys {
                        k.t = scale(k.t);
                    }
                    ensure!(
                        keys.windows(2).all(|p| p[0].t < p[1].t),
                        "duration collapses adjacent keys"
                    );
                }
                for m in &mut clip.markers {
                    m.t = scale(m.t);
                }
            }
            clip.seconds = seconds;
            clip.looping = looping;
            Ok(())
        })
    }
}

impl Animations {
    /// Replace event tracks while preserving actor state, fades and models.
    pub fn sync_markers(&mut self, scene: &Scene) -> Result<()> {
        let mut updates = Vec::new();
        for (name, &index) in &self.rig_ids {
            let rig: Rig = definition(scene, name)?;
            for (clip, data) in rig.clips {
                ensure!(
                    self.rigs[index].clips.contains_key(&clip),
                    "unknown clip {clip:?}"
                );
                updates.push((
                    index,
                    clip.clone(),
                    events::Track::compile(&clip, data.seconds, data.markers)?,
                ));
            }
        }
        for (index, name, track) in updates {
            self.rigs[index].clips.get_mut(&name).unwrap().events = track;
        }
        Ok(())
    }
}
