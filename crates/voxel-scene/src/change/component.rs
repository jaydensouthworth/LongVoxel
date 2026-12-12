//! Recompose a single authored component and construct its layer-aware inverse.
//! Other edit shapes use their own transaction path or the full composer.
use super::*;
use crate::effects::Light;

type SavedRow = (Slot, Option<(usize, Was)>);

pub(super) fn saved_over(id: &str, rows: &Table<OverRec>) -> Option<(usize, Was)> {
    rows.position(id)
        .map(|at| (at, Was::Over(rows.0[at].1.clone())))
}

pub(super) fn put_over(id: &str, rows: &mut Table<OverRec>, value: &Option<(usize, Was)>) {
    match value {
        Some((at, Was::Over(over))) => {
            if rows.0.get(*at).is_some_and(|(name, _)| name == id) {
                rows.0[*at].1 = over.clone();
            } else {
                rows.remove(id);
                rows.insert(*at, id, over.clone());
            }
        }
        None => drop(rows.remove(id)),
        _ => unreachable!("component override"),
    }
}

// If another edit changed the rest of this row, the ordinary row restore also
// has to update those components, their costs and any structural dependencies.
pub(super) fn only_component(
    left: &Option<(usize, Was)>,
    right: &Option<(usize, Was)>,
    kind: &str,
    include_parent: bool,
) -> bool {
    let without = |value: &Option<(usize, Was)>| -> Option<Was> {
        match value {
            Some((_, Was::Record(row))) => {
                let mut row = row.clone();
                row.parts.remove(kind);
                if include_parent {
                    row.parent = None;
                }
                Some(Was::Record(row))
            }
            Some((_, Was::Over(over))) => {
                let mut over = over.clone();
                over.parts.remove(kind);
                over.without.retain(|k| k != kind);
                if include_parent {
                    over.parent = None;
                }
                (!over.is_empty()).then_some(Was::Over(over))
            }
            None => None,
            _ => unreachable!("component row"),
        }
    };
    without(left) == without(right)
}

/// Restores the live Transform opinion that preceded a viewport gesture.
pub struct TransformPreview {
    id: Id,
    before: Option<Fields>,
    had_transform: bool,
    models: crate::hand::PoseModels,
}

/// Reuses the most recent viewport pose's dense grids during undo or redo.
pub struct TransformHistory {
    id: Id,
    models: crate::hand::PoseModels,
}

impl TransformHistory {
    fn bounded(id: Id, mut models: crate::hand::PoseModels) -> Self {
        // Dense history is optional. The authored change always remains available.
        if models.raster_bytes() > 32 * 1024 * 1024 { models = Default::default(); }
        Self { id, models }
    }

    pub fn apply(&self, scene: &mut Scene, change: Change) -> Result<(Change, Self)> {
        let current = Self::bounded(self.id, scene.capture_pose_models(self.id));
        let inverse = scene.with_pose_models(self.models.clone(), |scene| scene.apply(change))?;
        Ok((inverse, current))
    }
}

impl TransformPreview {
    pub fn into_history(self) -> TransformHistory {
        TransformHistory::bounded(self.id, self.models)
    }

    /// Return this entity to the current authored layers and its prior live opinion.
    pub fn restore(&self, scene: &mut Scene) -> Result<()> {
        scene.with_pose_models(self.models.clone(), |scene| self.restore_fields(scene))
    }

    fn restore_fields(&self, scene: &mut Scene) -> Result<()> {
        let Some(row) = scene.row_of(self.id) else { return Ok(()) };
        let name = scene.stage.entities[row].id.0.clone();
        let live = &mut scene.stack.live.over.entities;
        let current = live.get(&name).and_then(|r| r.parts.get(Transform::NAME)).cloned();
        if current == self.before { return Ok(()); }
        Self::replace_live(scene, &name, self.before.as_ref());
        let resolved = scene.stack.resolve_component(&scene.stage, row, Transform::NAME);
        let result = match resolved {
            Some(fields) if !scene.stack.has_cli_field_overrides() => scene.refresh_transform(row, fields),
            _ => scene.restage(),
        };
        if result.is_err() { Self::replace_live(scene, &name, current.as_ref()); }
        result
    }

    fn replace_live(scene: &mut Scene, name: &str, fields: Option<&Fields>) {
        if let Some(fields) = fields {
            *scene.stack.live.over.entities.entry(name).parts.entry(Transform::NAME) = fields.clone();
        } else {
            scene.no_longer_live(name, Transform::NAME);
        }
    }

    /// Author the displayed field and return its undo. Keep the displayed
    /// geometry in place while the transaction captures the pre-gesture row.
    pub fn commit_field(&self, scene: &mut Scene, field: &str) -> Result<Change> {
        let name = scene.id_text(self.id).context("preview entity is missing")?.clone();
        let current = scene.stack.live.over.entities.get(&name.0)
            .and_then(|r| r.parts.get(Transform::NAME)).context("no live transform to commit")?.clone();
        let value = current.get(field)
            .with_context(|| format!("no displayed Transform field {field:?}"))?.to_owned();
        let target = Target::Entity(name.clone());
        let kind = Transform::NAME.to_owned();
        let change = if self.had_transform {
            Change::Set { target, kind, field: field.to_owned(), value: Some(value) }
        } else {
            Change::SetPart { target, kind, fields: Some(current.clone()) }
        };
        Self::replace_live(scene, &name.0, self.before.as_ref());
        let result = scene.apply(change);
        if result.is_err() { Self::replace_live(scene, &name.0, Some(&current)); }
        result
    }

}

impl Scene {
    /// Capture the live opinion before applying temporary poses with `Scene::set`.
    pub fn begin_transform_preview(&self, id: Id) -> Result<TransformPreview> {
        let name = self.id_text(id).context("preview entity is missing")?;
        let before = self.stack.live.over.entities.get(&name.0)
            .and_then(|r| r.parts.get(Transform::NAME)).cloned();
        Ok(TransformPreview { id, before, had_transform: self.typed::<Transform>(id).is_some(), models: self.capture_pose_models(id) })
    }

    fn refresh_transform(&mut self, row: usize, fields: Fields) -> Result<()> {
        if self.stage.entities[row].parts.get(Transform::NAME) != Some(&fields) {
            let pose: Transform = fields.to().with_context(|| {
                format!("the entity {:?}, its Transform", self.stage.entities[row].id.0)
            })?;
            if self.typed::<Transform>(self.stage.id(row)).as_deref() != Some(&pose) {
                self.update_part(row, &pose, &Fields::of(&pose)?)?;
            } else {
                self.inspection_revision = self.inspection_revision.wrapping_add(1);
            }
            *self.stage.entities[row].parts.entry(Transform::NAME) = fields;
        }
        Ok(())
    }

    pub(super) fn component_rows(&self, layer: usize, row: usize, name: &str) -> [SavedRow; 2] {
        let (origin, at) = self.stage.defining_row(row);
        let target = &self.stack.layers()[layer];
        let authored = if origin == layer && self.stage.template_member(row).is_none() {
            (
                Slot::Entity(name.into()),
                Some((at, Was::Record(target.entities[at].clone()))),
            )
        } else {
            (
                Slot::Over(name.into()),
                saved_over(name, &target.over.entities),
            )
        };
        [
            authored,
            (
                Slot::Live(name.into()),
                saved_over(name, &self.stack.live.over.entities),
            ),
        ]
    }

    pub(super) fn put_component_rows(&mut self, layer: usize, rows: &[SavedRow]) -> Result<()> {
        for (slot, was) in rows {
            match slot {
                Slot::Entity(_) => {
                    let Some((at, Was::Record(record))) = was else {
                        unreachable!("component definition")
                    };
                    self.stack.layer_mut(layer)?.entities[*at] = record.clone();
                }
                Slot::Over(name) => {
                    put_over(name, &mut self.stack.layer_mut(layer)?.over.entities, was)
                }
                Slot::Live(name) => put_over(name, &mut self.stack.live.over.entities, was),
                _ => unreachable!("pose row"),
            }
        }
        Ok(())
    }

    pub(super) fn apply_component(
        &mut self,
        change: &Change,
        layer: usize,
    ) -> Result<Option<Change>> {
        let (name, kind) = match change {
            Change::Set {
                target: Target::Entity(id),
                kind,
                ..
            }
            | Change::SetPart {
                target: Target::Entity(id),
                kind,
                fields: Some(_),
            } => {
                let kind = match self.reg.called(kind) {
                    Transform::NAME => Transform::NAME,
                    Light::NAME => Light::NAME,
                    View::NAME => View::NAME,
                    _ => return Ok(None),
                };
                (&id.0, kind)
            }
            Change::Restore(restore) => match &restore.component {
                Some((name, kind)) => (name, *kind),
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        let Some(row) = self.stage.row(name) else {
            return Ok(None);
        };
        if self.stack.has_cli_field_overrides()
            || self.stage.entities[row].parts.get(kind).is_none()
        {
            return Ok(None);
        }
        let (origin, _) = self.stage.defining_row(row);
        if layer < origin {
            return Ok(None);
        }
        self.stack.writable(layer)?;
        let before = self.component_rows(layer, row, name);
        let dirty = self.stack.dirty().contains(&layer);
        if let Change::Restore(restore) = change {
            // A moved or removed defining row needs the regular ordered restore.
            for (slot, saved) in &restore.rows {
                let Some((_, now)) = before.iter().find(|(key, _)| key == slot) else {
                    return Ok(None);
                };
                if matches!(slot, Slot::Entity(_))
                    && now.as_ref().map(|(p, _)| p) != saved.as_ref().map(|(p, _)| p)
                    || !only_component(now, saved, kind, false)
                {
                    return Ok(None);
                }
            }
        }
        let edit = (|| -> Result<bool> {
            match change {
                Change::Restore(restore) => self.put_component_rows(layer, &restore.rows)?,
                _ => self.put(change, layer)?,
            }
            let Some(fields) = self.stack.resolve_component(&self.stage, row, kind) else {
                return Ok(false);
            };
            if self.stage.entities[row].parts.get(kind) == Some(&fields) {
                return Ok(true);
            }
            // Defaults clear fields absent after undo. Keep the resolved row's original
            // spelling and order for subsequent layer operations and inspection.
            if kind == Light::NAME {
                let light: Light = fields
                    .to()
                    .with_context(|| format!("the entity {name:?}, its Light"))?;
                light.at(self.stage.placed(row).at).validate()?;
                self.update_part(row, &light, &Fields::of(&light)?)?;
            } else if kind == View::NAME {
                let view: View = fields
                    .to()
                    .with_context(|| format!("the entity {name:?}, its View"))?;
                self.update_part(row, &view, &Fields::of(&view)?)?;
            } else {
                self.refresh_transform(row, fields)?;
                return Ok(true);
            }
            *self.stage.entities[row].parts.entry(kind) = fields;
            Ok(true)
        })();
        if !matches!(edit, Ok(true)) {
            // put() can fail before marking a read-only layer dirty.
            if self.component_rows(layer, row, name) != before {
                self.put_component_rows(layer, &before)?;
            }
            self.stack.set_dirty(layer, dirty);
            return edit.map(|_| None);
        }
        let after = self.component_rows(layer, row, name);
        let rows = before
            .into_iter()
            .zip(after)
            .filter_map(|(old, new)| (old != new).then_some(old))
            .collect();
        Ok(Some(Change::Restore(Restore {
            edge: Default::default(),
            session: self.stack.session_id(),
            layer,
            rows,
            component: Some((name.clone(), kind)),
        })))
    }
}
