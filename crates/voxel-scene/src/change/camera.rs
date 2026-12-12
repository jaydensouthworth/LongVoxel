//! Author the composed view without baking unrelated local or lens fields.
use super::{Change, Target};
use crate::{
    file::raw_of,
    kinds::{Rot, Spawn, Transform, View},
    Fields, Id, Part, Scene, Start,
};
use anyhow::{ensure, Context, Result};

impl Scene {
    /// The entity that supplies the active spawn pose. A scene may
    /// provide only a Spawn and rely on the default lens.
    pub fn start_view_id(&self) -> Result<Id> {
        let stage = self.stage();
        let (row, _) = stage
            .entities()
            .iter()
            .enumerate()
            .find(|(i, e)| stage.in_use(*i) && e.parts.get(Spawn::NAME).is_some())
            .context("No enabled Play camera")?;
        Ok(stage.id(row))
    }

    /// Place a camera at a world-space pose. Convert through the parent
    /// using the same f64 inverse as KeepWorld reparenting. Preserve
    /// exposure, local scale, and the original parent. Apply the returned
    /// change on the desired layer, with a single inverse for undo.
    pub fn align_view_change(&self, id: Id, shot: Start) -> Result<Change> {
        let stage = self.stage();
        let row = self.row_of(id).context("Camera no longer exists")?;
        let rec = &stage.entities()[row];
        let lens: View = stage.part(rec)?.context("Select an entity with a View")?;
        ensure!(
            shot.at.iter().all(|v| v.is_finite())
                && shot.yaw_deg.is_finite()
                && (-90.0..=90.0).contains(&shot.pitch_deg),
            "Camera needs a finite pose and pitch within 90 degrees"
        );
        ensure!(
            shot.fov_deg > 0. && shot.fov_deg < 180.,
            "Camera FOV must be between 0 and 180 degrees"
        );
        let parent = rec
            .parent
            .as_ref()
            .map(|name| {
                stage
                    .row(&name.0)
                    .map(|i| stage.placed(i))
                    .context("Camera parent removed")
            })
            .transpose()?;
        let mut rotation = Rot::YawPitch(shot.yaw_deg, shot.pitch_deg);
        let mut at = shot.at;
        if let Some(parent) = parent {
            at = parent.local_position(shot.at)?;
            if parent.rot != glam::Quat::IDENTITY {
                rotation = parent.local_rotation(rotation.quat())?;
            }
        }
        let current: Transform = stage.part(rec)?.unwrap_or_default();
        let mut changes = Vec::with_capacity(3);
        let mut set = |kind: &str, field: &str, value| {
            changes.push(Change::Set {
                target: Target::Entity(rec.id.clone()),
                kind: kind.into(),
                field: field.into(),
                value: Some(value),
            });
        };
        if current.at != at {
            set(Transform::NAME, "at", raw_of(&at)?);
        }
        if current.rot != rotation {
            set(Transform::NAME, "rot", raw_of(&rotation)?);
        }
        if lens.fov_deg != shot.fov_deg {
            set(View::NAME, "fov_deg", raw_of(&shot.fov_deg)?);
        }
        Ok(Change::Group(changes))
    }

    /// Make an enabled View the scene's Play camera. Grouping both edits
    /// keeps the single-Spawn constraint true across apply, undo and redo.
    pub fn start_view_change(&self, id: Id) -> Result<Change> {
        let row = self.row_of(id).context("Camera no longer exists")?;
        let stage = self.stage();
        let rec = &stage.entities()[row];
        ensure!(
            rec.parts.get(View::NAME).is_some(),
            "Select an entity with a View"
        );
        ensure!(
            stage.in_use(row),
            "Enable this camera and its parents before making it the Play camera"
        );
        let old = self.start_view_id()?;
        if old == id {
            return Ok(Change::Group(Vec::new()));
        }
        let old = self.id_text(old).context("Previous Play camera removed")?;
        Ok(Change::Group(vec![
            Change::SetPart {
                target: Target::Entity(old.clone()),
                kind: Spawn::NAME.into(),
                fields: None,
            },
            Change::SetPart {
                target: Target::Entity(rec.id.clone()),
                kind: Spawn::NAME.into(),
                fields: Some(Fields::of(&Spawn {})?),
            },
        ]))
    }
}
