//! Authored clips and enabled spatial emitters in composed world coordinates.
use crate::{registry::RefTo, Cost, Part, Registry, Stage};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use voxel_audio::Source;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub file: PathBuf,
}
impl Part for Sound {
    const NAME: &'static str = "sound";
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Playback {
    #[default]
    Once,
    Loop,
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

pub(crate) fn sources(stage: &Stage) -> Result<Vec<Source>> {
    let mut result = Vec::new();
    for (row, entity) in stage.entities().iter().enumerate() {
        if !stage.in_use(row) {
            continue;
        }
        let Some(emitter) = stage.part::<AudioEmitter>(entity)? else {
            continue;
        };
        let sound = stage
            .defs
            .get(Sound::NAME)
            .and_then(|defs| defs.get(&emitter.sound))
            .with_context(|| format!("entity {} has unknown sound {:?}", entity.id, emitter.sound))?
            .to::<Sound>()?;
        ensure!(
            !sound.file.as_os_str().is_empty(),
            "sound {:?} needs a WAVE file",
            emitter.sound
        );
        let layer = stage
            .def_field_written_in(Sound::NAME, &emitter.sound, "file")
            .context("sound has no source layer")?;
        let file = layer
            .parent()
            .context("sound layer has no parent")?
            .join(&sound.file);
        let source = Source {
            id: stage.id(row).0,
            file,
            at: stage.placed(row).at.into(),
            gain: emitter.gain,
            range_m: emitter.range_m,
            looping: emitter.playback == Playback::Loop,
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
