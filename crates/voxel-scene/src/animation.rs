//! Rigid voxel parts animated about authored attachment points.
pub(crate) mod events;
pub(crate) mod playback;
pub(crate) mod root_motion;
mod timeline;
mod preview;
pub use timeline::{Channel, ClipPreview, Timeline};
pub(crate) use timeline::markers_only;
pub use root_motion::{MotionChannels, RootDelta, RootMotion};
use crate::{kinds::Rot, Id, Part, Registry, Scene, WorldTransform};
use anyhow::{ensure, Context, Result};
pub use events::{ActorKind, Event, Events, Marker};
use glam::{DQuat, DVec3};
pub use playback::Playback;
use playback::{Fade, Source};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use voxel_engine::place::VoxelModel;

const UNIT: f64 = voxel_engine::VOXEL_SIZE_M as f64;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rig {
    pub parts: Vec<Bone>,
    pub clips: BTreeMap<String, Clip>,
}
impl Part for Rig {
    const NAME: &'static str = "rig";
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bone {
    pub name: String,
    pub model: String,
    #[serde(default)]
    pub parent: Option<String>,
    /// Metres from the parent joint, or from the entity origin for a root.
    #[serde(default)]
    pub at: [f64; 3],
    /// In model voxels. Omit to use the model asset's own pivot.
    #[serde(default)]
    pub pivot: Option<[f64; 3]>,
    #[serde(default)]
    pub rot: Rot,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub seconds: f64,
    #[serde(default)]
    pub looping: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    pub tracks: BTreeMap<String, Vec<Key>>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub t: f64,
    #[serde(default)]
    pub offset: [f64; 3],
    #[serde(default)]
    pub rot: Rot,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Animated {
    pub rig: String,
    pub clip: String,
    #[serde(default)]
    pub phase_s: f64,
    #[serde(default = "unit_speed")]
    pub speed: f64,
    /// Keep the lowest posed voxel face on the entity's foot plane.
    #[serde(default)]
    pub grounded: bool,
}
fn unit_speed() -> f64 {
    1.
}
impl Part for Animated {
    const NAME: &'static str = "Animated";
}
pub(crate) fn register(reg: &mut Registry) {
    reg.def::<Rig>().cost = crate::Cost::Rig;
    let part = reg.part::<Animated>();
    part.cost = crate::Cost::Reupload;
    part.refs = Some(|fields, say| {
        if let Ok(a) = fields.to::<Animated>() {
            say(crate::RefTo::Def {
                kind: Rig::NAME,
                name: &a.rig,
            });
        }
    });
    reg.part::<RootMotion>().cost = crate::Cost::Reupload;
}

/// Check the bindings without loading voxel grids or compiling meshes.
/// Each referenced rig is decoded once, even with many animated copies.
pub(crate) fn validate_edits(stage: &crate::Stage) -> Result<()> {
    let mut rigs = BTreeMap::new();
    for (row, record) in stage.entities().iter().enumerate() {
        if !stage.in_use(row) {
            continue;
        }
        let Some(a) = stage.part::<Animated>(record)? else {
            continue;
        };
        ensure!(
            a.speed.is_finite() && a.phase_s.is_finite(),
            "invalid playback on {}",
            record.id
        );
        if !rigs.contains_key(&a.rig) {
            let rig = stage
                .defs
                .get(Rig::NAME)
                .and_then(|defs| defs.get(&a.rig))
                .with_context(|| format!("unknown rig {:?}", a.rig))?
                .to::<Rig>()?;
            ensure!(!rig.parts.is_empty(), "rig {:?} has no parts", a.rig);
            rigs.insert(a.rig.clone(), rig);
        }
        let rig = &rigs[&a.rig];
        ensure!(
            rig.clips.contains_key(&a.clip),
            "unknown clip {:?} in {:?}",
            a.clip,
            a.rig
        );
        if let Some(motion) = stage.part::<RootMotion>(record)? {
            ensure!(
                rig.parts.iter().any(|b| b.name == motion.joint),
                "unknown root motion part {:?} on {}",
                motion.joint,
                record.id
            );
        }
    }
    Ok(())
}

struct BoneData {
    name: String,
    parent: Option<usize>,
    at: DVec3,
    rot: DQuat,
    pivot: DVec3,
    model: usize,
}
struct Compiled {
    bones: Vec<BoneData>,
    clips: BTreeMap<String, CompiledClip>,
}
struct CompiledClip {
    duration: f64,
    looping: bool,
    events: events::Track,
    tracks: Vec<Vec<(f64, DVec3, DQuat)>>,
}
pub struct Actor {
    pub id: Id,
    pub root: WorldTransform,
    pub clip: String,
    pub phase_s: f64,
    pub speed: f64,
    /// None follows the rig clip's loop setting.
    pub looping: Option<bool>,
    pub grounded: bool,
    pub enabled: bool,
    rig: usize,
    motion: Option<Box<root_motion::Binding>>,
    started_s: Option<f64>,
    fade: Option<Box<Fade<Local>>>,
}
struct Model {
    name: String,
    grid: VoxelModel,
    support: Vec<DVec3>,
    low: DVec3,
    high: DVec3,
}

#[derive(Default)]
pub struct Animations {
    models: Vec<Model>,
    rigs: Vec<Compiled>,
    rig_ids: BTreeMap<String, usize>,
    pub actors: Vec<Actor>,
}
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    pub entity: Id,
    pub part: usize,
    pub model: usize,
    pub joint: DVec3,
    pub rotation: DQuat,
    pub pivot_m: DVec3,
    pub bounds: crate::Bounds,
}
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub entity: Id,
    pub part: usize,
    pub material: u8,
    pub distance_m: f64,
}

fn rotation(rot: Rot) -> Result<DQuat> {
    let q = match rot {
        Rot::Quat(x, y, z, w) => glam::Quat::from_xyzw(x, y, z, w),
        _ => rot.quat(),
    };
    ensure!(
        q.is_finite() && q.length_squared() > 1e-12,
        "invalid animation quaternion"
    );
    Ok(q.as_dquat().normalize())
}

/// Detect edits to the source of an existing bone, including overrides
/// which keep the relative spelling but anchor it in another layer.
pub(crate) fn models_changed(old: &crate::Stage, new: &crate::Stage) -> bool {
    use crate::kinds::ModelDef;
    if new.defs.get(Rig::NAME).is_none() {
        return false;
    }
    let before = old.defs.get(ModelDef::NAME);
    let after = new.defs.get(ModelDef::NAME);
    let changed = |part: &Bone| {
        let key = |stage: &crate::Stage| crate::hand::model_key(stage, &part.model).ok();
        if key(old) != key(new) { return true; }
        let Some((name, _)) = key(new) else { return false; };
        before.and_then(|t| t.get(name)) != after.and_then(|t| t.get(name))
            || old.def_field_written_in(ModelDef::NAME, name, "from")
                != new.def_field_written_in(ModelDef::NAME, name, "from")
    };
    new.defs_of::<Rig>().is_ok_and(|rigs| rigs.iter().any(|(_, rig)| rig.parts.iter().any(changed)))
}

impl Scene {
    /// Bake referenced models once. Pose evaluation only updates joint transforms.
    pub fn animations(&self) -> Result<Animations> {
        self.compile_animations(false)
    }

    /// Editing permits temporarily scaled actors. Like a pose edit, a
    /// model refresh keeps them hidden until their scale is valid again.
    pub fn preview_animations(&self) -> Result<Animations> {
        self.compile_animations(true)
    }

    fn compile_animations(&self, preview: bool) -> Result<Animations> {
        let stage = self.stage();
        let mut actors = Vec::new();
        for (row, entity) in stage.entities().iter().enumerate() {
            if stage.in_use(row) {
                if let Some(a) = stage.part::<Animated>(entity)? {
                    actors.push((stage.id(row), stage.placed(row), a, stage.part(entity)?));
                }
            }
        }
        self.compile_actors(preview, actors)
    }

    fn compile_actors(
        &self,
        preview: bool,
        actors: impl IntoIterator<Item = (Id, WorldTransform, Animated, Option<RootMotion>)>,
    ) -> Result<Animations> {
        let stage = self.stage();
        let mut out = Animations::default();
        let mut models = BTreeMap::new();
        for (id, root, a, motion) in actors {
            let rig = if let Some(&idx) = out.rig_ids.get(&a.rig) {
                idx
            } else {
                let def = stage
                    .defs
                    .get(Rig::NAME)
                    .and_then(|table| table.get(&a.rig))
                    .with_context(|| format!("unknown rig {:?}", a.rig))?
                    .to::<Rig>()?;
                ensure!(!def.parts.is_empty(), "rig {:?} has no parts", a.rig);
                let mut names = BTreeMap::new();
                let mut bones = Vec::new();
                for b in def.parts {
                    let parent =
                        b.parent
                            .as_ref()
                            .map(|n| {
                                names.get(n).copied().with_context(|| {
                                    format!("parent {n:?} must precede {:?}", b.name)
                                })
                            })
                            .transpose()?;
                    ensure!(
                        !b.name.is_empty() && names.insert(b.name.clone(), bones.len()).is_none(),
                        "duplicate or empty rig part {:?}",
                        b.name
                    );
                    let model = if let Some(&m) = models.get(&b.model) {
                        m
                    } else {
                        let (source, member) = crate::hand::model_member(stage, &b.model)?;
                        let grid = source.dense_member(&b.model, member, self.registry(), &self.build())?;
                        let [sx, sy, _] = grid.grid().size.map(|v| v as usize);
                        let mut lo = DVec3::splat(f64::INFINITY);
                        let mut hi = DVec3::splat(f64::NEG_INFINITY);
                        for (i, _) in grid
                            .voxels()
                            .iter()
                            .enumerate()
                            .filter(|(_, mat)| **mat != 0)
                        {
                            let cell = DVec3::new(
                                (i % sx) as f64,
                                (i / sx % sy) as f64,
                                (i / sx / sy) as f64,
                            );
                            lo = lo.min(cell);
                            hi = hi.max(cell + DVec3::ONE);
                        }
                        ensure!(lo.is_finite(), "empty animated model {:?}", b.model);
                        let mut support = Vec::new();
                        let low = lo.as_usizevec3();
                        let high = hi.as_usizevec3() - glam::USizeVec3::ONE;
                        let occupied = |x, y, z| grid.voxels()[x + sx * (y + sy * z)] != 0u8;
                        // If any extremal corner is empty the box's lowest corner may actually be air.
                        // The top and bottom cell of each occupied column suffice for the true support.
                        if [low.x, high.x].iter().any(|&x| {
                            [low.y, high.y]
                                .iter()
                                .any(|&y| [low.z, high.z].iter().any(|&z| !occupied(x, y, z)))
                        }) {
                            for z in low.z..=high.z {
                                for x in low.x..=high.x {
                                    let mut ys = (low.y..=high.y).filter(|&y| occupied(x, y, z));
                                    if let Some(first) = ys.next() {
                                        let centre = |y| {
                                            (DVec3::new(x as f64, y as f64, z as f64)
                                                + DVec3::splat(0.5))
                                                * UNIT
                                        };
                                        support.push(centre(first));
                                        if let Some(last) = ys.next_back() {
                                            support.push(centre(last));
                                        }
                                    }
                                }
                            }
                        }
                        let index = out.models.len();
                        models.insert(b.model.clone(), index);
                        out.models.push(Model {
                            name: b.model,
                            grid,
                            support,
                            low: lo * UNIT,
                            high: hi * UNIT,
                        });
                        index
                    };
                    let pivot =
                        DVec3::from(b.pivot.unwrap_or(out.models[model].grid.grid().pivot)) * UNIT;
                    ensure!(
                        DVec3::from(b.at).is_finite() && pivot.is_finite(),
                        "invalid joint {:?}",
                        b.name
                    );
                    bones.push(BoneData {
                        name: b.name,
                        parent,
                        at: b.at.into(),
                        rot: rotation(b.rot)?,
                        pivot,
                        model,
                    });
                }
                let mut clips = BTreeMap::new();
                for (name, c) in def.clips {
                    ensure!(
                        c.seconds.is_finite() && c.seconds > 0.,
                        "invalid duration of {name:?}"
                    );
                    let mut tracks = vec![Vec::new(); bones.len()];
                    for (bone, keys) in c.tracks {
                        let idx = *names
                            .get(&bone)
                            .with_context(|| format!("unknown track part {bone:?}"))?;
                        for k in keys {
                            ensure!(
                                k.t.is_finite()
                                    && k.t >= 0.
                                    && k.t <= c.seconds
                                    && DVec3::from(k.offset).is_finite(),
                                "invalid key in {name:?}/{bone:?}"
                            );
                            ensure!(
                                tracks[idx].last().is_none_or(|(t, _, _)| *t < k.t),
                                "keys out of order in {name:?}/{bone:?}"
                            );
                            tracks[idx].push((k.t, k.offset.into(), rotation(k.rot)?));
                        }
                    }
                    let events = events::Track::compile(&name, c.seconds, c.markers)?;
                    clips.insert(
                        name,
                        CompiledClip {
                            duration: c.seconds,
                            looping: c.looping,
                            events,
                            tracks,
                        },
                    );
                }
                let idx = out.rigs.len();
                out.rigs.push(Compiled { bones, clips });
                out.rig_ids.insert(a.rig.clone(), idx);
                idx
            };
            let actor = out.actor(id, root, a, rig, motion)?;
            ensure!(preview || actor.enabled, "animated voxel characters require unit scale");
            out.actors.push(actor);
        }
        Ok(out)
    }

    /// Sample a formation's shared rig through the regular animator. This
    /// keeps pivots, grounding, key interpolation and imported grids identical.
    pub(crate) fn crowd_source(&self, id: Id, rig: &str, clip: &str) -> Result<CrowdSource> {
        use voxel_engine::crowd::MAX_PARTS;
        let actor = Animated {
            rig: rig.into(),
            clip: clip.into(),
            phase_s: 0.,
            speed: 1.,
            grounded: true,
        };
        let mut source = self.compile_actors(false, [(id, WorldTransform::default(), actor, None)])?;
        let data = &source.rigs[0];
        ensure!(data.bones.len() <= MAX_PARTS, "too many parts in formation rig {rig:?}");
        let duration = data.clips[clip].duration;
        source.actors[0].looping = Some(true);
        Ok(CrowdSource { source, duration })
    }
}

/// The expensive pose atlas can be built after releasing the scene borrow.
pub(crate) struct CrowdSource {
    source: Animations,
    duration: f64,
}
impl CrowdSource {
    pub(crate) fn bake(self) -> Result<voxel_engine::crowd::Model> {
        use voxel_engine::crowd::{Model, Pose, SAMPLES};
        let CrowdSource { source, duration } = self;
        let mut poses = Vec::with_capacity(SAMPLES * source.rigs[0].bones.len());
        let mut pieces = Vec::new();
        for sample in 0..SAMPLES {
            source.pose(duration * sample as f64 / SAMPLES as f64, &mut pieces)?;
            poses.extend(pieces.iter().map(|p| Pose {
                rotation: p.rotation.as_quat(),
                translation: (p.joint - p.rotation * p.pivot_m).as_vec3(),
            }));
        }
        let models: Vec<_> = source.models().collect();
        let parts: Vec<_> = pieces.iter().map(|p| models[p.model]).collect();
        Model::bake(&parts, &poses)
    }
}

impl CompiledClip {
    fn sample(&self, part: usize, t: f64, looping: bool) -> Local {
        Self::sample_keys(&self.tracks[part], t, self.duration, looping)
    }

    fn sample_keys(keys: &[(f64, DVec3, DQuat)], t: f64, duration: f64, looping: bool) -> Local {
        if keys.is_empty() {
            return (DVec3::ZERO, DQuat::IDENTITY);
        }
        if keys.len() == 1 {
            return (keys[0].1, keys[0].2);
        }
        let i = keys.partition_point(|(s, _, _)| *s <= t);
        // Gameplay wraps before the duration. Scrubbing can land on the
        // exact last authored key, even for a nonmatching loop seam.
        if i == keys.len() && t == keys[i - 1].0 {
            return (keys[i - 1].1, keys[i - 1].2);
        }
        let (a, b, time) = if i == 0 || i == keys.len() {
            if !looping {
                let k = if i == 0 {
                    keys[0]
                } else {
                    keys[keys.len() - 1]
                };
                return (k.1, k.2);
            }
            let mut last = keys[keys.len() - 1];
            last.0 -= duration;
            (last, keys[0], if i == 0 { t } else { t - duration })
        } else {
            (keys[i - 1], keys[i], t)
        };
        if b.0 <= a.0 {
            return (b.1, b.2);
        }
        let k = (time - a.0) / (b.0 - a.0);
        (a.1.lerp(b.1, k), a.2.slerp(b.2, k))
    }
}

type Local = (DVec3, DQuat);

enum Sample<'a> {
    Clip(&'a CompiledClip, f64, bool),
    Frozen(&'a [Local]),
}

impl Sample<'_> {
    fn part(&self, idx: usize) -> Local {
        match self {
            Sample::Clip(clip, t, looping) => clip.sample(idx, *t, *looping),
            Sample::Frozen(parts) => parts[idx],
        }
    }
}

struct Locals<'a> {
    target: Sample<'a>,
    from: Option<(Sample<'a>, f64)>,
}

impl Locals<'_> {
    fn part(&self, idx: usize) -> Local {
        let Some((source, weight)) = &self.from else {
            return self.target.part(idx);
        };
        let (offset, rotation) = source.part(idx);
        if *weight == 0. {
            return (offset, rotation);
        }
        let (to, turn) = self.target.part(idx);
        (offset.lerp(to, *weight), rotation.slerp(turn, *weight))
    }
}

impl Compiled {
    fn locals<'a>(&'a self, actor: &'a Actor, seconds: f64) -> Result<Locals<'a>> {
        let sample = |name: &str, phase, speed, looping: Option<bool>| -> Result<Sample<'a>> {
            let clip = self
                .clips
                .get(name)
                .context("unknown active animation clip")?;
            let looping = looping.unwrap_or(clip.looping);
            let time = playback::time(phase, speed, seconds)?;
            let t = if looping {
                time.rem_euclid(clip.duration)
            } else {
                time.clamp(0., clip.duration)
            };
            Ok(Sample::Clip(clip, t, looping))
        };
        let target = sample(&actor.clip, actor.phase_s, actor.speed, actor.looping)?;
        let from = match actor.fade.as_ref().and_then(|f| f.active(seconds)) {
            Some((source, weight)) => {
                let prev = match source {
                    Source::Clip(p) => sample(&p.clip, p.phase_s, p.speed, p.looping)?,
                    Source::Frozen(parts) => {
                        ensure!(
                            parts.len() == self.bones.len(),
                            "pose belongs to another rig"
                        );
                        Sample::Frozen(parts)
                    }
                };
                Some((prev, weight))
            }
            None => None,
        };
        Ok(Locals { target, from })
    }
}

impl Animations {
    fn actor(
        &self,
        id: Id,
        root: WorldTransform,
        a: Animated,
        rig: usize,
        motion: Option<RootMotion>,
    ) -> Result<Actor> {
        ensure!(
            a.speed.is_finite() && a.phase_s.is_finite(),
            "invalid animation playback for {id:?}"
        );
        ensure!(
            self.rigs[rig].clips.contains_key(&a.clip),
            "unknown clip {:?} in {:?}",
            a.clip,
            a.rig
        );
        Ok(Actor {
            id,
            root,
            clip: a.clip,
            phase_s: a.phase_s,
            speed: a.speed,
            grounded: a.grounded,
            enabled: (root.scale - 1.).abs() < 1e-6,
            rig,
            motion: motion.map(|m| self.rigs[rig].bind_motion(m)).transpose()?,
            looping: None,
            started_s: None,
            fade: None,
        })
    }

    /// Fade in the requested clip over game-clock seconds. A zero
    /// duration switches immediately. A new fade can interrupt an old
    /// one without popping. The root transform and grounding stay live.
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
            .context("unknown voxel actor")?;
        let rig = self
            .rigs
            .get(a.rig)
            .context("actor belongs to another rig table")?;
        ensure!(
            rig.clips.contains_key(&next.clip),
            "unknown animation clip {:?}",
            next.clip
        );
        let fade = if duration_s > 0. {
            let current = rig.locals(a, start_s)?;
            let source = if current.from.is_some() {
                Source::Frozen((0..rig.bones.len()).map(|i| current.part(i)).collect())
            } else {
                playback::time(a.phase_s, a.speed, start_s + duration_s)?;
                Source::Clip(Playback {
                    clip: a.clip.clone(),
                    phase_s: a.phase_s,
                    speed: a.speed,
                    looping: a.looping,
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
        a.looping = next.looping;
        a.started_s = Some(start_s);
        a.fade = fade;
        Ok(())
    }

    fn gather_events(&self, interval: &mut events::Interval<'_>) -> Result<()> {
        for a in self.actors.iter().filter(|a| a.enabled) {
            let clip = self
                .rigs
                .get(a.rig)
                .and_then(|rig| rig.clips.get(&a.clip))
                .with_context(|| format!("unknown voxel clip {:?}", a.clip))?;
            clip.events.gather(
                interval,
                events::Player {
                    id: a.id,
                    kind: ActorKind::Voxel,
                    root: a.root,
                    phase_s: a.phase_s,
                    speed: a.speed,
                    looping: a.looping.unwrap_or(clip.looping),
                    started_s: a.started_s,
                },
            )?;
        }
        Ok(())
    }

    /// Update instances of the loaded rigs after an authored row change.
    /// Geometry and model slots stay valid even while a rig has no instances.
    pub fn sync_instances(&mut self, scene: &Scene) -> Result<()> {
        ensure!(self.try_sync_instances(scene)?, "new animation rig, rebuild the model table");
        Ok(())
    }

    /// Return false without changing the old list when an actor needs a rig
    /// that was absent from the current model table.
    pub fn try_sync_instances(&mut self, scene: &Scene) -> Result<bool> {
        let world = scene.world();
        let Some(animated) = world.try_read::<Animated>() else {
            self.actors.clear();
            return Ok(true);
        };
        let mut actors = Vec::with_capacity(animated.len());
        let ids = world.read::<Id>();
        let motions = world.try_read::<RootMotion>();
        for (entity, a) in animated.iter() {
            let id = *ids.get(entity).context("animated entity has no ID")?;
            let row = scene.row_of(id).context("animated entity has no scene row")?;
            if scene.stage().in_use(row) {
                let Some(&rig) = self.rig_ids.get(&a.rig) else { return Ok(false); };
                let motion = motions.as_ref().and_then(|all| all.get(entity)).cloned();
                actors.push(self.actor(id, scene.stage().placed(row), a.clone(), rig, motion)?);
            }
        }
        self.actors = actors;
        Ok(true)
    }

    /// The names and dimensions of the dense grids in renderer order.
    pub fn model_sizes(&self) -> impl Iterator<Item = (&str, [u32; 3])> {
        self.models.iter().map(|m| (m.name.as_str(), m.grid.grid().size))
    }

    pub fn models(&self) -> impl Iterator<Item = ([u32; 3], &[u8])> {
        self.models
            .iter()
            .map(|m| (m.grid.grid().size, m.grid.voxels()))
    }
    pub fn pose(&self, seconds: f64, pieces: &mut Vec<Piece>) -> Result<()> {
        self.pose_with_preview(seconds, pieces, None)
    }

    /// Sample a clip on one actor without restarting the other actors,
    /// changing the game clock or entering a gameplay crossfade.
    pub fn pose_with_preview(
        &self,
        seconds: f64,
        pieces: &mut Vec<Piece>,
        preview: Option<ClipPreview<'_>>,
    ) -> Result<()> {
        ensure!(seconds.is_finite(), "nonfinite animation clock");
        pieces.clear();
        for a in self.actors.iter().filter(|a| a.enabled) {
            let rig = self
                .rigs
                .get(a.rig)
                .context("actor belongs to another rig table")?;
            let locals = if let Some(p) =
                preview.filter(|p| p.kind == ActorKind::Voxel && p.entity == a.id)
            {
                let clip = rig
                    .clips
                    .get(p.clip)
                    .context("unknown voxel preview clip")?;
                ensure!(p.time_s.is_finite(), "invalid preview time");
                Locals {
                    target: Sample::Clip(clip, p.time_s.clamp(0., clip.duration), clip.looping),
                    from: None,
                }
            } else {
                rig.locals(a, seconds)?
            };
            ensure!(
                a.root.rot.is_finite()
                    && a.root.rot.length_squared() > 1e-12
                    && DVec3::from(a.root.at).is_finite()
                    && (a.root.scale - 1.).abs() < 1e-6,
                "invalid actor transform or clock"
            );
            let base = pieces.len();
            let root = DVec3::from(a.root.at);
            let mut origin = RootDelta {
                translation: root,
                rotation: a.root.rot.as_dquat().normalize(),
            };
            if let Some(binding) = &a.motion {
                let joint = rig.joint_at(&binding.path, |i| locals.part(i));
                origin = origin.then(binding.motion(joint)?.inverse());
            }
            let mut floor = f64::INFINITY;
            for (idx, b) in rig.bones.iter().enumerate() {
                let (joint, turn) =
                    b.parent
                        .map_or((origin.translation, origin.rotation), |p| {
                            let p = &pieces[base + p];
                            (p.joint, p.rotation)
                        });
                let (offset, rot) = locals.part(idx);
                let joint = joint + turn * (b.at + offset);
                let rotation = (turn * b.rot * rot).normalize();
                let model = &self.models[b.model];
                let centre = joint + rotation * ((model.low + model.high) * 0.5 - b.pivot);
                let half = (model.high - model.low) * 0.5;
                let axes = glam::DMat3::from_quat(rotation);
                let extent = axes.x_axis.abs() * half.x
                    + axes.y_axis.abs() * half.y
                    + axes.z_axis.abs() * half.z;
                let mut bounds = crate::Bounds {
                    lo: (centre - extent).into(),
                    hi: (centre + extent).into(),
                };
                if !model.support.is_empty() {
                    let up = rotation.conjugate() * DVec3::Y;
                    let radius = up.abs().element_sum() * UNIT * 0.5;
                    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
                    for &centre in &model.support {
                        let y = up.dot(centre - b.pivot);
                        min = min.min(y);
                        max = max.max(y);
                    }
                    bounds.lo[1] = joint.y + min - radius;
                    bounds.hi[1] = joint.y + max + radius;
                }
                floor = floor.min(bounds.lo[1]);
                pieces.push(Piece {
                    entity: a.id,
                    part: idx,
                    model: b.model,
                    joint,
                    rotation,
                    pivot_m: b.pivot,
                    bounds,
                });
            }
            if a.grounded {
                let y = root.y - floor;
                for p in &mut pieces[base..] {
                    p.joint.y += y;
                    p.bounds.lo[1] += y;
                    p.bounds.hi[1] += y;
                }
            }
        }
        Ok(())
    }

    pub fn part_name(&self, entity: Id, part: usize) -> Option<&str> {
        let actor = self.actors.iter().find(|a| a.id == entity)?;
        self.rigs[actor.rig]
            .bones
            .get(part)
            .map(|b| b.name.as_str())
    }

    pub fn bounds(pieces: &[Piece], entity: Id) -> Option<crate::Bounds> {
        pieces
            .iter()
            .filter(|p| p.entity == entity)
            .map(|p| p.bounds)
            .reduce(crate::Bounds::with)
    }

    /// Pick actual occupied cells in the currently posed parts. Clip the
    /// world ray to each part's bounds before traversing its local grid.
    pub fn pick(
        &self,
        pieces: &[Piece],
        origin: DVec3,
        direction: DVec3,
        reach: f64,
    ) -> Result<Option<Hit>> {
        let d = direction
            .try_normalize()
            .context("invalid animation pick direction")?;
        ensure!(
            origin.is_finite() && reach >= 0. && reach.is_finite(),
            "invalid animation pick ray"
        );
        let mut best = None;
        let mut limit = reach;
        for p in pieces {
            let model = self.models.get(p.model).context("part belongs to another model table")?;
            let inverse = p.rotation.conjugate();
            let from = inverse * (origin - p.joint) + p.pivot_m;
            let dir = inverse * d;
            let mut begin = 0.0f64;
            let mut end = limit;
            for k in 0..3 {
                let lo = model.low[k] - from[k];
                let hi = model.high[k] - from[k];
                if dir[k] == 0. {
                    if lo > 0. || hi < 0. {
                        end = -1.;
                        break;
                    }
                } else {
                    let a = lo / dir[k];
                    let b = hi / dir[k];
                    begin = begin.max(a.min(b));
                    end = end.min(a.max(b));
                }
            }
            if begin > end {
                continue;
            }
            let model = &model.grid;
            let dims = model.grid().size.map(i64::from);
            let start = from + dir * begin;
            if let Some(h) = voxel_engine::ray::cast(start, dir, end - begin, UNIT, |v| {
                if (0..3).any(|i| v[i] < 0 || v[i] >= dims[i]) {
                    return None;
                }
                let m = model.voxels()[(v[0] + dims[0] * (v[1] + dims[1] * v[2])) as usize];
                (m != 0).then_some(m)
            })? {
                let distance = begin + h.distance_m;
                if best.is_none() || distance < limit {
                    limit = distance;
                    best = Some(Hit {
                        entity: p.entity,
                        part: p.part,
                        material: h.value,
                        distance_m: distance,
                    });
                }
            }
        }
        Ok(best)
    }
}
