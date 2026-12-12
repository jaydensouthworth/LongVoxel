//! Editing a display name cannot change an entity's ID, its pose or the
//! definitions it uses. Keep unrelated layer tables and ECS handles in place.
use super::*;
use voxel_ecs::id::Name;

fn without_name(row: &Option<(usize, Was)>) -> Option<(usize, Was)> {
    let (at, mut row) = row.clone()?;
    match &mut row {
        Was::Record(record) => record.name.clear(),
        Was::Over(over) => {
            over.name = None;
            if over.is_empty() {
                return None;
            }
        }
        _ => unreachable!("entity row"),
    }
    Some((at, row))
}

impl Scene {
    pub(super) fn apply_name(&mut self, change: &Change, layer: usize) -> Result<Option<Change>> {
        let id = match change {
            Change::Rename { id, .. } => &id.0,
            Change::Restore(saved) if saved.component.is_none() => match saved.rows.as_slice() {
                [(Slot::Entity(id), Some((_, Was::Record(_))))] | [(Slot::Over(id), _)] => id,
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        let Some(row) = self.stage.row(id) else {
            return Ok(None);
        };
        if self.stage.defining_row(row).0 > layer {
            return Ok(None);
        }
        let [before, _] = self.component_rows(layer, row, id);
        if let Change::Restore(saved) = change {
            // A Restore may come out of order. Never overwrite a later pose,
            // component or structural edit using the name-only path.
            let (slot, old) = &saved.rows[0];
            if *slot != before.0 || without_name(&before.1) != without_name(old) {
                return Ok(None);
            }
        }
        self.stack.writable(layer)?;
        match (&before.0, change) {
            // Avoid removing, scanning and reinserting the entire row on undo.
            (Slot::Entity(_), Change::Restore(saved)) => {
                let Some((at, Was::Record(old))) = &saved.rows[0].1 else {
                    unreachable!()
                };
                self.stack.layer_mut(layer)?.entities[*at]
                    .name
                    .clone_from(&old.name);
            }
            _ => self.put(change, layer)?,
        }
        let edited = self.stack.resolve_record(&self.stage, row);
        if self.stage.entities[row].name != edited.name {
            if let Some(e) = self.entities.by_id(self.stage.id(row)) {
                self.entities.insert(e, Name(edited.name.clone()));
            }
            self.stage.entities[row].name = edited.name;
        }
        let changed = before != self.component_rows(layer, row, id)[0];
        self.inspection_revision = self.inspection_revision.wrapping_add(1);
        Ok(Some(Change::Restore(Restore {
            edge: Default::default(),
            session: self.stack.session_id(),
            layer,
            rows: if changed { vec![before] } else { Vec::new() },
            component: None,
        })))
    }
}
