//! Update one resolved Transform and its descendants without rebuilding the other scene rows.
use super::*;

type SavedRow = (Slot, Option<(usize, Was)>);

fn saved_over(id: &str, rows: &Table<OverRec>) -> Option<(usize, Was)> {
    rows.position(id)
        .map(|at| (at, Was::Over(rows.0[at].1.clone())))
}

fn put_over(id: &str, rows: &mut Table<OverRec>, value: &Option<(usize, Was)>) {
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
        _ => unreachable!("pose override"),
    }
}

// If another edit changed the rest of this row, the ordinary row restore also
// has to update those components, their costs and any structural dependencies.
fn only_pose(left: &Option<(usize, Was)>, right: &Option<(usize, Was)>) -> bool {
    fn without_pose(value: &Option<(usize, Was)>) -> Option<Was> {
        match value {
            Some((_, Was::Record(row))) => {
                let mut row = row.clone();
                row.parts.remove(Transform::NAME);
                Some(Was::Record(row))
            }
            Some((_, Was::Over(over))) => {
                let mut over = over.clone();
                over.parts.remove(Transform::NAME);
                over.without.retain(|k| k != Transform::NAME);
                (!over.is_empty()).then_some(Was::Over(over))
            }
            None => None,
            _ => unreachable!("pose record"),
        }
    }
    without_pose(left) == without_pose(right)
}

impl Scene {
    fn pose_rows(&self, layer: usize, row: usize, name: &str) -> [SavedRow; 2] {
        let (origin, at) = self.stage.defining_row(row);
        let target = &self.stack.layers()[layer];
        let authored = if origin == layer {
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

    fn put_pose_rows(&mut self, layer: usize, rows: &[SavedRow]) -> Result<()> {
        for (slot, was) in rows {
            match slot {
                Slot::Entity(_) => {
                    let Some((at, Was::Record(record))) = was else {
                        unreachable!("pose definition")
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

    pub(super) fn apply_transform(
        &mut self,
        change: &Change,
        layer: usize,
    ) -> Result<Option<Change>> {
        let name = match change {
            Change::Set {
                target: Target::Entity(id),
                kind,
                ..
            }
            | Change::SetPart {
                target: Target::Entity(id),
                kind,
                fields: Some(_),
            } if self.reg.called(kind) == Transform::NAME => &id.0,
            Change::Restore(restore) => match &restore.transform {
                Some(name) => name,
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        let Some(row) = self.stage.row(name) else {
            return Ok(None);
        };
        if self.stack.has_cli_field_overrides()
            || self.stage.entities[row]
                .parts
                .get(Transform::NAME)
                .is_none()
        {
            return Ok(None);
        }
        let (origin, _) = self.stage.defining_row(row);
        if layer < origin {
            return Ok(None);
        }
        self.stack.writable(layer)?;
        let before = self.pose_rows(layer, row, name);
        let dirty = self.stack.dirty().contains(&layer);
        if let Change::Restore(restore) = change {
            // A moved or removed defining row needs the regular ordered restore.
            for (slot, saved) in &restore.rows {
                let Some((_, now)) = before.iter().find(|(key, _)| key == slot) else {
                    return Ok(None);
                };
                if matches!(slot, Slot::Entity(_))
                    && now.as_ref().map(|(p, _)| p) != saved.as_ref().map(|(p, _)| p)
                    || !only_pose(now, saved)
                {
                    return Ok(None);
                }
            }
        }
        let edit = (|| -> Result<bool> {
            match change {
                Change::Restore(restore) => self.put_pose_rows(layer, &restore.rows)?,
                _ => self.put(change, layer)?,
            }
            let Some(fields) = self.stack.resolve_transform(&self.stage, row) else {
                return Ok(false);
            };
            if self.stage.entities[row].parts.get(Transform::NAME) == Some(&fields) {
                return Ok(true);
            }
            let pose: Transform = fields
                .to()
                .with_context(|| format!("the entity {name:?}, its Transform"))?;
            // The typed row supplies defaults for fields removed by undo; the
            // resolved row retains the author's exact field spelling and order.
            self.update_part(row, &pose, &Fields::of(&pose)?)?;
            *self.stage.entities[row].parts.entry(Transform::NAME) = fields;
            Ok(true)
        })();
        if !matches!(edit, Ok(true)) {
            // put() can fail before marking a read-only layer dirty.
            if self.pose_rows(layer, row, name) != before {
                self.put_pose_rows(layer, &before)?;
            }
            self.stack.set_dirty(layer, dirty);
            return edit.map(|_| None);
        }
        let after = self.pose_rows(layer, row, name);
        let rows = before
            .into_iter()
            .zip(after)
            .filter_map(|(old, new)| (old != new).then_some(old))
            .collect();
        Ok(Some(Change::Restore(Restore {
            session: self.stack.session_id(),
            layer,
            rows,
            transform: Some(name.clone()),
        })))
    }
}
