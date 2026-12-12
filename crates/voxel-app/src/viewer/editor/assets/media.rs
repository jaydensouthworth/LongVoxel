//! Unlike a voxel placement, these are ordinary ECS entities. They
//! need a transform, but no placement layer or voxel grid allocation.
use super::{Bounds, Editor, Palette, Scene};
use anyhow::{ensure, Result};
use std::path::PathBuf;
use voxel_scene::{
    audio::{AudioEmitter, Playback},
    file::Record,
    import::MediaKind,
    mesh::MeshActor,
};

pub(in crate::viewer::editor) struct Media {
    pub name: String,
    pub kind: MediaKind,
    pub file: PathBuf,
    pub description: String,
    pub bounds: Bounds,
    pub clips: Vec<String>,
    pub choice: usize,
}

impl Media {
    pub(super) fn apply(&self, record: Record) -> Result<Record> {
        match self.kind {
            MediaKind::Mesh => record.with(&MeshActor {
                mesh: self.name.clone(),
                clip: self
                    .choice
                    .checked_sub(1)
                    .and_then(|i| self.clips.get(i))
                    .cloned()
                    .unwrap_or_default(),
                speed: 1.,
                phase_s: 0.,
                looping: true,
            }),
            MediaKind::Sound => record.with(&AudioEmitter {
                sound: self.name.clone(),
                playback: match self.choice {
                    1 => Playback::Loop,
                    2 => Playback::Manual,
                    _ => Playback::Once,
                },
                ..Default::default()
            }),
        }
    }
    pub fn setting(&self) -> &str {
        match self.kind {
            MediaKind::Mesh => self
                .choice
                .checked_sub(1)
                .and_then(|i| self.clips.get(i))
                .map(String::as_str)
                .unwrap_or("rest pose"),
            MediaKind::Sound => match self.choice {
                1 => "loop",
                2 => "manual",
                _ => "once",
            },
        }
    }
    pub(super) fn cycle(&mut self, by: isize) {
        let count = match self.kind {
            MediaKind::Mesh => 1 + self.clips.len(),
            MediaKind::Sound => 3,
        };
        self.choice = (self.choice as isize + by).rem_euclid(count as isize) as usize;
    }
}

impl Editor {
    pub(in crate::viewer::editor) fn dock_media(
        &mut self,
        scene: &Scene,
        media: Media,
    ) -> Result<()> {
        let mut p = Palette::open(scene)?;
        p.media = Some(media);
        self.arm_palette(p);
        Ok(())
    }

    pub(in crate::viewer::editor) fn reimport_media(
        &mut self,
        scene: &Scene,
        kind: MediaKind,
        name: &str,
    ) -> Result<()> {
        ensure!(!self.importing(), "Finish the current import first");
        let mut p = Palette::open(scene)?;
        p.import = Some(super::Import::relink(scene, kind, name)?);
        self.arm_palette(p);
        Ok(())
    }
}
