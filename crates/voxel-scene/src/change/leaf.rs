//! Append or pop a leaf whose authored position is also the last composed row.
//! Stable row positions let the rest of the scene and its ECS world stay in place.
use super::*;
use crate::Home;
use voxel_ecs::id::Parent;

enum Leaf<'a> {
    Append(&'a Record),
    Pop(&'a str),
}

fn single_leaf(change: &Change, file_len: usize) -> Option<Leaf<'_>> {
    let change = match change {
        Change::Group(one) => match one.as_slice() {
            [item @ (Change::Add(_) | Change::Remove(_))] => item,
            _ => return None,
        },
        other => other,
    };
    match change {
        Change::Add(record) => Some(Leaf::Append(record)),
        Change::Remove(id) => Some(Leaf::Pop(&id.0)),
        Change::Restore(restore) => match restore.rows.as_slice() {
            [(Slot::Entity(id), None)] => Some(Leaf::Pop(id)),
            [(Slot::Entity(id), Some((at, Was::Record(record))))]
                if *at == file_len && id == &record.id.0 =>
            {
                Some(Leaf::Append(record))
            }
            _ => None,
        },
        _ => None,
    }
}

impl Scene {
    // Only these components have no other scene-wide derived state. A pack may add
    // further validation or effects to the registered kind, which needs full composition.
    fn plain_leaf(&self, record: &Record) -> bool {
        record.parts.iter().all(|(name, _)| {
            matches!(name, Transform::NAME | View::NAME)
                && self.reg.part_kind(name).is_some_and(|k| {
                    k.cost == Cost::Nothing
                        && k.most.is_none()
                        && k.refs.is_none()
                        && k.home == Home::Main
                })
        })
    }

    pub(super) fn apply_leaf(&mut self, change: &Change, layer: usize) -> Result<Option<Change>> {
        let Some(len) = self.stack.layers().get(layer).map(|file| file.entities.len()) else {
            return Ok(None);
        };
        if let Some(result) = self.inherited_leaf_off(change, layer)? {
            return Ok(Some(result));
        }
        let Some(edit) = single_leaf(change, len) else {
            return Ok(None);
        };
        let stage = &self.stage;
        let last = stage.entities.len().checked_sub(1);
        let record = match edit {
            Leaf::Append(record) => record,
            Leaf::Pop(id) => {
                let Some(row) = last else { return Ok(None) };
                let record = &stage.entities[row];
                if record.id.0 != id
                    || stage.defining_row(row) != (layer, len.saturating_sub(1))
                    || !stage.child_rows(Some(row)).is_empty()
                    || stage.referenced_entities.contains(&stage.id(row))
                {
                    return Ok(None);
                }
                record
            }
        };
        // A full compose resolves cross-layer opinions, missing references and nonresident headers.
        // Live rows can also change a registered component's entity references between compositions.
        if self.playing()
            || self.stack.has_cli_field_overrides()
            || !stage.notes.is_empty()
            || !self.stack.live.over.entities.0.is_empty()
            || last.is_some_and(|row| stage.defining_row(row).0 > layer)
            || self.stack.places().any(|(_, place)| !place.resident)
            || self.stack.layers()[layer..]
                .iter()
                .any(|l| l.over.entities.get(&record.id.0).is_some())
        {
            return Ok(None);
        }
        if !self.plain_leaf(record) {
            return Ok(None);
        }
        self.stack.writable(layer)?;
        let slot = Slot::Entity(record.id.0.clone());
        let saved = match edit {
            Leaf::Append(record) => {
                let id = record.id.id()?;
                if stage.row(&record.id.0).is_some() || stage.number_rows.contains_key(&id) {
                    return Ok(None);
                }
                let parent = match &record.parent {
                    Some(parent) => match stage.row(&parent.0) {
                        Some(p) => Some(p),
                        None => return Ok(None),
                    },
                    None => None,
                };
                for (kind, fields) in record.parts.iter() {
                    let known = self.reg.part_kind(kind).unwrap();
                    Self::fields_known(
                        Some(known),
                        &format!("the entity {:?}, its {kind}", record.id.0),
                        fields,
                    )?;
                    (known.check)(fields)?;
                }
                let pose = stage.part::<Transform>(record)?.unwrap_or_default();
                let world = WorldTransform::of(parent.map(|p| &stage.placed[p]), &pose);
                let active = !record.off && parent.is_none_or(|p| stage.in_use[p]);
                let e = crate::world::spawn_record(
                    &mut self.entities,
                    &self.reg,
                    record,
                    id,
                    world,
                    active,
                )?;
                if let Some(p) = parent {
                    let linked = self
                        .entities
                        .by_id(stage.id(p))
                        .expect("existing scene parent");
                    self.entities.insert(e, Parent(linked));
                }
                self.stack.layer_mut(layer)?.entities.push(record.clone());
                self.stage
                    .append_leaf(layer, len, record.clone(), id, parent, world, active);
                None
            }
            Leaf::Pop(_) => {
                let id = stage.id(last.unwrap());
                let e = self.entities.by_id(id).expect("existing scene entity");
                self.entities.despawn(e);
                self.stage.pop_leaf();
                let old = self
                    .stack
                    .layer_mut(layer)?
                    .entities
                    .pop()
                    .expect("validated last file row");
                Some((len - 1, Was::Record(old)))
            }
        };
        self.inspection_revision = self.inspection_revision.wrapping_add(1);
        Ok(Some(Change::Restore(Restore {
            session: self.stack.session_id(),
            layer,
            rows: vec![(slot, saved)],
            component: None,
        })))
    }

    /// Deleting an inherited leaf writes only an off opinion. Its stage index, ECS entity
    /// and parent's child list survive, wherever that row stands in the authored order.
    fn inherited_leaf_off(&mut self, change: &Change, layer: usize) -> Result<Option<Change>> {
        let (name, off, restore) = match change {
            Change::SetOff {
                target: Target::Entity(id),
                off,
            } => (id.0.as_str(), Some(*off), None),
            Change::Restore(history) => match history.rows.as_slice() {
                [(Slot::Over(name), was)] => (name.as_str(), None, Some(was)),
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        let Some(row) = self.stage.row(name) else {
            return Ok(None);
        };
        let (origin, file_row) = self.stage.defining_row(row);
        let record = &self.stage.entities[row];
        if origin >= layer
            || self.playing()
            || self.stack.has_cli_field_overrides()
            || !self.stack.live.over.entities.0.is_empty()
            || !self.stage.notes.is_empty()
            || !self.stage.child_rows(Some(row)).is_empty()
            || self.stage.referenced_entities.contains(&self.stage.id(row))
            || !self.plain_leaf(record)
        {
            return Ok(None);
        }
        let before = component::saved_over(name, &self.stack.layers()[layer].over.entities);
        if let Some(was) = restore {
            // Out-of-order history can also put back a name, component or parent. The
            // full composer handles that transaction with all of its dependencies.
            let rest = |value: &Option<(usize, Was)>| {
                let mut rec = match value {
                    Some((_, Was::Over(o))) => o.clone(),
                    None => OverRec::default(),
                    _ => unreachable!("entity override"),
                };
                rec.off = None;
                rec
            };
            if rest(was) != rest(&before) {
                return Ok(None);
            }
            component::put_over(name, &mut self.stack.layer_mut(layer)?.over.entities, was);
        } else {
            self.stack.layer_mut(layer)?.over.entities.entry(name).off = off;
        }
        let layers = self.stack.layers();
        let resolved = layers[origin..]
            .iter()
            .rev()
            .find_map(|l| l.over.entities.get(name).and_then(|o| o.off))
            .unwrap_or(layers[origin].entities[file_row].off);
        let active = !resolved && self.stage.parents[row].is_none_or(|p| self.stage.in_use[p]);
        self.stage.entities[row].off = resolved;
        self.stage.in_use[row] = active;
        let e = self
            .entities
            .by_id(self.stage.id(row))
            .expect("existing scene entity");
        if active {
            self.entities.remove::<crate::world::Off>(e);
        } else {
            self.entities.insert(e, crate::world::Off);
        }
        let after = component::saved_over(name, &self.stack.layers()[layer].over.entities);
        let rows = if before == after {
            vec![]
        } else {
            vec![(Slot::Over(name.into()), before)]
        };
        self.inspection_revision = self.inspection_revision.wrapping_add(1);
        Ok(Some(Change::Restore(Restore {
            session: self.stack.session_id(),
            layer,
            rows,
            component: None,
        })))
    }
}
