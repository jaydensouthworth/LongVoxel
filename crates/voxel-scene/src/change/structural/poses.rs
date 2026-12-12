//! Apply a group of independent transforms and its inverse without cloning
//! or recomposing the rest of a populated authoring layer.
use super::motion::{Motion, Updated};
use super::*;

struct Local {
    row: usize,
    fields: Fields,
    transform: Transform,
}

fn target(edit: &Change) -> Option<&str> {
    match edit {
        Change::Set {
            target: Target::Entity(id),
            kind,
            value: Some(_),
            ..
        }
        | Change::SetPart {
            target: Target::Entity(id),
            kind,
            fields: Some(_),
        } if kind == Transform::NAME => Some(&id.0),
        _ => None,
    }
}

impl Scene {
    pub(super) fn apply_pose_group(
        &mut self,
        change: &Change,
        layer: usize,
    ) -> Result<Option<Change>> {
        let mut roots = HashSet::new();
        let mut rows = vec![];
        let mut before = vec![];
        match change {
            Change::Group(edits) => {
                for edit in edits {
                    let Some(name) = target(edit) else {
                        return Ok(None);
                    };
                    let Some(row) = self.stage.row(name) else {
                        return Ok(None);
                    };
                    if roots.insert(row) {
                        rows.push(row);
                        let [prior, _] = self.component_rows(layer, row, name);
                        before.push(prior);
                    }
                }
            }
            Change::Restore(saved) if saved.component.is_none() => {
                for (slot, was) in &saved.rows {
                    let (Slot::Entity(name) | Slot::Over(name)) = slot else {
                        return Ok(None);
                    };
                    let Some(row) = self.stage.row(name) else {
                        return Ok(None);
                    };
                    if !roots.insert(row) {
                        return Ok(None);
                    }
                    let [prior, _] = self.component_rows(layer, row, name);
                    // Ordinary restore also handles changes to unrelated
                    // components and out-of-order edits of the row list.
                    if prior.0 != *slot
                        || matches!((&prior.1,was),(Some((a,_)),Some((b,_))) if a!=b)
                        || !component::only_component(&prior.1, was, Transform::NAME, false)
                    {
                        return Ok(None);
                    }
                    rows.push(row);
                    before.push(prior);
                }
            }
            _ => return Ok(None),
        }
        if rows.is_empty()
            || self.stack.places().any(|(_, p)| !p.resident)
            || rows.iter().any(|&r| {
                self.stage.defining_row(r).0 > layer
                    || self.stage.entities[r].parts.get(Transform::NAME).is_none()
            })
        {
            return Ok(None);
        }
        self.stack.writable(layer)?;
        let dirty = self.stack.dirty().contains(&layer);
        let result = (|| {
            match change {
                Change::Restore(saved) => {
                    // Remove newly authored overrides first, then insert the
                    // originals in their previous order, even on redo.
                    let mut sorted: Vec<_> = saved.rows.iter().collect();
                    sorted.sort_by_key(|(_, v)| v.as_ref().map(|(i, _)| *i));
                    for item in sorted {
                        self.put_component_rows(layer, std::slice::from_ref(item))?;
                    }
                }
                _ => self.put(change, layer)?,
            }
            self.prepare_pose_group(&rows, &roots)
        })();
        let (locals, motion) = match result {
            Ok(Some(prepared)) => prepared,
            other => {
                before.sort_by_key(|(_, v)| v.as_ref().map(|(i, _)| *i));
                self.put_component_rows(layer, &before)?;
                self.stack.set_dirty(layer, dirty);
                return other.map(|_| None);
            }
        };
        // Compare the file rows in place. A drag often changes hundreds
        // of records, each with unrelated components and their own text.
        let file = &self.stack.layers()[layer];
        let saved = before
            .into_iter()
            .filter(|(slot, was)| match (slot, was) {
                (Slot::Entity(_), Some((i, Was::Record(old)))) => file.entities[*i] != *old,
                (Slot::Over(id), Some((i, Was::Over(old)))) => file
                    .over
                    .entities
                    .0
                    .get(*i)
                    .is_none_or(|(key, value)| key != id || value != old),
                (Slot::Over(id), None) => file.over.entities.get(id).is_some(),
                _ => unreachable!("pose row"),
            })
            .collect();
        for Local {
            row,
            fields,
            transform,
        } in locals
        {
            *self.stage.entities[row].parts.entry(Transform::NAME) = fields;
            let entity = self
                .entities
                .by_id(self.stage.id(row))
                .expect("existing entity");
            self.entities.insert(entity, transform);
        }
        self.publish_motion(motion, None);
        self.inspection_revision = self.inspection_revision.wrapping_add(1);
        Ok(Some(Change::Restore(Restore {
            edge: Default::default(),
            session: self.stack.session_id(),
            layer,
            rows: saved,
            component: None,
        })))
    }

    fn prepare_pose_group(
        &self,
        rows: &[usize],
        roots: &HashSet<usize>,
    ) -> Result<Option<(Vec<Local>, Motion)>> {
        let mut values = Vec::with_capacity(rows.len());
        let mut members = Vec::with_capacity(rows.len());
        for &row in rows {
            let Some(fields) = self
                .stack
                .resolve_component(&self.stage, row, Transform::NAME)
            else {
                return Ok(None);
            };
            let transform = fields
                .to::<Transform>()
                .with_context(|| format!("the transform of {}", self.stage.entities[row].id))?;
            let parent = self.stage.parents[row].map(|p| &self.stage.placed[p]);
            let pose = WorldTransform::of(parent, &transform);
            members.push(Updated {
                row,
                pose,
                active: self.stage.in_use(row),
            });
            values.push(Local {
                row,
                fields,
                transform,
            });
        }
        Ok(self
            .prepare_motion(members, true, Some(roots))?
            .map(|m| (values, m)))
    }
}
