//! Authored clips and enabled spatial emitters in composed world coordinates.
use crate::{registry::RefTo, Cost, Part, Registry, Stage};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use voxel_audio::{Cue, Source};
mod markers;
pub use markers::MarkerSounds;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub file: PathBuf,
}
impl Part for Sound {
    const NAME: &'static str = "sound";
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Playback {
    #[default]
    Once,
    Loop,
    /// Load the file without starting it, for game code to trigger.
    Manual,
    /// Listen to the nearest animated ancestor, including this row.
    OnMarker(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AudioEmitter {
    pub sound: String,
    pub playback: Playback,
    pub gain: f32,
    pub range_m: f64,
}
impl Default for AudioEmitter {
    fn default() -> Self {
        Self {
            sound: String::new(),
            playback: Playback::Once,
            gain: 1.,
            range_m: 32.,
        }
    }
}
impl Part for AudioEmitter {
    const NAME: &'static str = "AudioEmitter";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

pub(crate) fn register(reg: &mut Registry) {
    reg.def::<Sound>().cost = Cost::Audio;
    let part = reg.part::<AudioEmitter>();
    part.cost = Cost::Audio;
    part.refs = Some(|fields, say| {
        if let Ok(emitter) = fields.to::<AudioEmitter>() {
            say(RefTo::Def {
                kind: Sound::NAME,
                name: &emitter.sound,
            });
        }
    });
    part.bounds = Some(|_, t| crate::Bounds::about(t.at, 0.15, 0.15, 0.15));
}

pub(crate) fn actor_above(stage: &Stage, mut row: usize) -> Result<usize> {
    loop {
        let record = &stage.entities()[row];
        if record.parts.get(crate::animation::Animated::NAME).is_some()
            || record.parts.get(crate::mesh::MeshActor::NAME).is_some()
        {
            return Ok(row);
        }
        row = record
            .parent
            .as_ref()
            .and_then(|p| stage.row(&p.0))
            .context("OnMarker needs an Animated or MeshActor on the emitter or an ancestor")?;
    }
}

pub(crate) fn source_path(stage: &Stage, name: &str) -> Result<PathBuf> {
    let sound = stage
        .defs
        .get(Sound::NAME)
        .and_then(|defs| defs.get(name))
        .with_context(|| format!("unknown sound {name:?}"))?
        .to::<Sound>()?;
    ensure!(
        !sound.file.as_os_str().is_empty(),
        "sound {name:?} needs a WAVE file"
    );
    let layer = stage
        .def_field_written_in(Sound::NAME, name, "file")
        .context("sound has no source layer")?;
    Ok(layer
        .parent()
        .context("sound layer has no parent")?
        .join(&sound.file))
}

pub(crate) fn sources(stage: &Stage) -> Result<Vec<Source>> {
    let mut result = Vec::new();
    for (row, entity) in stage.entities().iter().enumerate() {
        if !stage.in_use(row) {
            continue;
        }
        let Some(emitter) = stage.part::<AudioEmitter>(entity)? else {
            continue;
        };
        let file =
            source_path(stage, &emitter.sound).with_context(|| format!("entity {}", entity.id))?;
        let source = Source {
            id: stage.id(row).0,
            file,
            at: stage.placed(row).at.into(),
            gain: emitter.gain,
            range_m: emitter.range_m,
            looping: emitter.playback == Playback::Loop,
            cue: match emitter.playback {
                Playback::Manual => Some(Cue::Manual),
                Playback::OnMarker(name) => {
                    let actor = actor_above(stage, row)
                        .with_context(|| format!("audio emitter {}", entity.id))?;
                    Some(Cue::Named {
                        owner: stage.id(actor).0,
                        offset: stage
                            .placed(actor)
                            .local_position(stage.placed(row).at)?
                            .into(),
                        name: name.into(),
                    })
                }
                _ => None,
            },
        };
        source.validate()?;
        result.push(source);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{kinds::Transform, Change, IdText, Overrides, Project, Scene, Target};
    use std::{path::Path, sync::Arc};

    #[test]
    fn layered_audio_follows_parent_moves_and_disabling_and_restores_the_source() -> Result<()> {
        let root = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let mut scene = Scene::read(
            &root.scene("audio"),
            &Registry::core(),
            &Overrides::default(),
        )?;
        let rig = scene.id("sound.rig").unwrap();
        let original = scene.audio().clone();
        assert_eq!(original.len(), 2);
        assert!(original.iter().all(|s| s.file.is_file()));
        let mut t = (*scene.typed::<Transform>(rig).unwrap()).clone();
        t.at[0] += 500_000.;
        scene.set(rig, &t)?;
        for (old, new) in original.iter().zip(scene.audio().iter()) {
            assert_eq!(old.id, new.id);
            assert!((new.at.x - old.at.x - 500_000.).abs() < 1e-8);
        }
        let live = scene.audio().clone();
        scene.set(rig, &t)?;
        assert!(Arc::ptr_eq(&live, scene.audio()));
        let undo = scene.apply(Change::SetOff {
            target: Target::Entity(IdText("sound.rig".into())),
            off: true,
        })?;
        assert!(scene.audio().is_empty());
        scene.apply(undo)?;
        assert_eq!(scene.audio().as_ref(), live.as_ref());
        let id = scene.id("sound.chime").unwrap();
        let mut bad = (*scene.typed::<AudioEmitter>(id).unwrap()).clone();
        bad.range_m = 0.;
        assert!(scene.set(id, &bad).is_err());
        assert_eq!(scene.audio().as_ref(), live.as_ref());
        t.at[0] = f64::NAN;
        assert!(scene.set(rig, &t).is_err());
        assert_eq!(scene.audio().as_ref(), live.as_ref());
        Ok(())
    }
}
