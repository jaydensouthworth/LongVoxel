//! Edit a leaf in authored order while retaining unrelated ECS entities and derived state.
use super::*;
use crate::{effects::Light, kinds::Placed, Home};
use voxel_ecs::id::Parent;

enum Leaf<'a> {
    Insert(usize, &'a Record),
    Remove(&'a str),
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
        Change::Add(record) => Some(Leaf::Insert(file_len, record)),
        Change::Remove(id) => Some(Leaf::Remove(&id.0)),
        Change::Restore(restore) => match restore.rows.as_slice() {
            [(Slot::Entity(id), None)] => Some(Leaf::Remove(id)),
            [(Slot::Entity(id), Some((at, Was::Record(record))))]
                if *at <= file_len && id == &record.id.0 =>
            {
                Some(Leaf::Insert(*at, record))
            }
            _ => None,
        },
        _ => None,
    }
}

impl Scene {
    // A registered limit or custom dependency still needs full composition.
    fn indexed_leaf(&self, record: &Record) -> bool {
        record.parts.iter().all(|(name, _)| {
            let (cost, ty) = match name {
                Transform::NAME => (Cost::Nothing, std::any::type_name::<Transform>()),
                View::NAME => (Cost::Nothing, std::any::type_name::<View>()),
                Light::NAME => (Cost::Effects, std::any::type_name::<Light>()),
                Placed::NAME => (Cost::Boxes, std::any::type_name::<Placed>()),
                _ => return false,
            };
            self.reg.part_kind(name).is_some_and(|k| {
                k.type_name == ty
                    && k.cost == cost
                    && k.most.is_none()
                    && k.refs.is_none()
                    && k.home == Home::Main
            })
        })
    }

    pub(super) fn apply_leaf(&mut self, change: &Change, layer: usize) -> Result<Option<Change>> {
        let Some(len) = self
            .stack
            .layers()
            .get(layer)
            .map(|file| file.entities.len())
        else {
            return Ok(None);
        };
        if let Some(result) = self.inherited_leaf_off(change, layer)? {
            return Ok(Some(result));
        }
        let Some(edit) = single_leaf(change, len) else {
            return Ok(None);
        };
        let stage = &self.stage;
        let (record, file_row, existing) = match edit {
            Leaf::Insert(at, record) => (record, at, None),
            Leaf::Remove(id) => {
                let Some(row) = stage.row(id) else {
                    return Ok(None);
                };
                let (origin, at) = stage.defining_row(row);
                if origin != layer
                    || !stage.child_rows(Some(row)).is_empty()
                    || stage.referenced_entities.contains(&stage.id(row))
                {
                    return Ok(None);
                }
                (&stage.entities[row], at, Some(row))
            }
        };
        // A full compose resolves cross-layer opinions, missing references and nonresident headers.
        // Live rows can also change a registered component's entity references between compositions.
        if self.playing()
            || self.stack.has_cli_field_overrides()
            || !stage.notes.is_empty()
            || !self.stack.live.over.entities.0.is_empty()
            || self.stack.places().any(|(_, place)| !place.resident)
            || self.stack.layers()[layer..]
                .iter()
                .any(|l| l.over.entities.get(&record.id.0).is_some())
        {
            return Ok(None);
        }
        if !self.indexed_leaf(record) {
            return Ok(None);
        }
        self.stack.writable(layer)?;
        let slot = Slot::Entity(record.id.0.clone());
        let saved = match edit {
            Leaf::Insert(_, record) => {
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
                self.check_added_parts(record)?;
                for (kind, fields) in record.parts.iter() {
                    let known = self.reg.part_kind(kind).unwrap();
                    (known.check)(fields)?;
                }
                let pose = stage.part::<Transform>(record)?.unwrap_or_default();
                let world = WorldTransform::of(parent.map(|p| &stage.placed[p]), &pose);
                let active = !record.off && parent.is_none_or(|p| stage.in_use[p]);
                let has_light = record.parts.get(Light::NAME).is_some();
                let light = active_light(record, world, active)?;
                let placements =
                    self.plan_list_delta(true, std::iter::once((id, record, world, active)))?;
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
                self.stack
                    .layer_mut(layer)?
                    .entities
                    .insert(file_row, record.clone());
                let row = self.stage.insert_leaf(
                    layer,
                    file_row,
                    record.clone(),
                    id,
                    parent,
                    world,
                    active,
                );
                if has_light {
                    self.splice_leaf_light(row, light);
                }
                self.publish_list_delta(placements);
                None
            }
            Leaf::Remove(_) => {
                let row = existing.expect("validated existing leaf");
                let id = stage.id(row);
                let e = self.entities.by_id(id).expect("existing scene entity");
                let placements = self.plan_list_delta(
                    false,
                    std::iter::once((id, record, stage.placed(row), stage.in_use[row])),
                )?;
                if record.parts.get(Light::NAME).is_some() {
                    self.splice_leaf_light(row, None);
                }
                self.publish_list_delta(placements);
                self.entities.despawn(e);
                self.stage.remove_leaf(row);
                let old = self.stack.layer_mut(layer)?.entities.remove(file_row);
                Some((file_row, Was::Record(old)))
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
            || !self.indexed_leaf(record)
        {
            return Ok(None);
        }
        let before = component::saved_over(name, &self.stack.layers()[layer].over.entities);
        let target_off = if let Some(was) = restore {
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
            was.as_ref().and_then(|(_, value)| match value {
                Was::Over(o) => o.off,
                _ => unreachable!("entity override"),
            })
        } else {
            off
        };
        self.stack.writable(layer)?;
        let layers = self.stack.layers();
        let resolved = (origin..layers.len())
            .rev()
            .find_map(|i| {
                if i == layer {
                    target_off
                } else {
                    layers[i].over.entities.get(name).and_then(|o| o.off)
                }
            })
            .unwrap_or(layers[origin].entities[file_row].off);
        let active = !resolved && self.stage.parents[row].is_none_or(|p| self.stage.in_use[p]);
        let light_changed =
            self.stage.in_use[row] != active && record.parts.get(Light::NAME).is_some();
        let light = if light_changed {
            active_light(record, self.stage.placed(row), active)?
        } else {
            None
        };
        let placements = if self.stage.in_use[row] != active {
            self.plan_list_delta(
                active,
                std::iter::once((self.stage.id(row), record, self.stage.placed(row), true)),
            )?
        } else {
            None
        };
        if let Some(was) = restore {
            component::put_over(name, &mut self.stack.layer_mut(layer)?.over.entities, was);
        } else {
            self.stack.layer_mut(layer)?.over.entities.entry(name).off = off;
        }
        if light_changed {
            self.splice_leaf_light(row, light);
        }
        self.publish_list_delta(placements);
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

/// Inactive records can keep values that must be validated upon activation.
fn active_light(
    record: &Record,
    pose: WorldTransform,
    active: bool,
) -> Result<Option<voxel_engine::local_light::PointLight>> {
    let Some(fields) = record.parts.get(Light::NAME).filter(|_| active) else {
        return Ok(None);
    };
    fields
        .to::<Light>()?
        .checked_at(pose.at, &record.id.0)
        .map(Some)
}
