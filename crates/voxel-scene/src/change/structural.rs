//! Validate an authored branch before splicing its rows, ECS components,
//! placements and lights into the live scene. Complex layer dependencies
//! continue through the full composer.
use super::*;
use crate::stack::structural::{Added, Rows};
use crate::{effects::Light, kinds::Placed, Home};
use std::collections::HashSet;
use voxel_ecs::ecs::{Entity, World};
use voxel_ecs::id::Parent;

mod reparent;

type Saved = Vec<(Slot, Option<(usize, Was)>)>;

/// Only for the exact built-ins admitted by indexed_record. Validation,
/// pose composition and placement share the values that enter the ECS.
struct IndexedParts {
    transform: Option<Transform>,
    view: Option<View>,
    light: Option<Light>,
    placed: Option<Placed>,
}

impl IndexedParts {
    fn read(stage: &crate::Stage, record: &Record) -> Result<Self> {
        Ok(Self {
            transform: stage.part(record)?,
            view: stage.part(record)?,
            light: stage.part(record)?,
            placed: stage.part(record)?,
        })
    }

    fn spawn(self, world: &mut World, row: &Added<'_>) -> Entity {
        let e = crate::world::spawn_base(world, row.record, row.id, row.pose, row.active);
        if let Some(value) = self.transform {
            world.insert(e, value);
        }
        if let Some(value) = self.view {
            world.insert(e, value);
        }
        if let Some(value) = self.light {
            world.insert(e, value);
        }
        if let Some(value) = self.placed {
            world.insert(e, value);
        }
        e
    }
}

enum Batch<'a> {
    Insert(Vec<(usize, &'a Record)>),
    Remove(Vec<&'a str>),
}

fn batch(change: &Change, file_len: usize) -> Option<Batch<'_>> {
    match change {
        Change::Add(record) => Some(Batch::Insert(vec![(file_len, record)])),
        Change::Remove(id) => Some(Batch::Remove(vec![&id.0])),
        Change::Group(items) if !items.is_empty() => match items[0] {
            Change::Add(_) => items
                .iter()
                .enumerate()
                .map(|(i, item)| match item {
                    Change::Add(record) => Some((file_len + i, record)),
                    _ => None,
                })
                .collect::<Option<_>>()
                .map(Batch::Insert),
            Change::Remove(_) => items
                .iter()
                .map(|item| match item {
                    Change::Remove(id) => Some(id.0.as_str()),
                    _ => None,
                })
                .collect::<Option<_>>()
                .map(Batch::Remove),
            _ => None,
        },
        Change::Restore(history) if !history.rows.is_empty() => {
            if history.rows[0].1.is_none() {
                return history
                    .rows
                    .iter()
                    .map(|item| match item {
                        (Slot::Entity(id), None) => Some(id.as_str()),
                        _ => None,
                    })
                    .collect::<Option<_>>()
                    .map(Batch::Remove);
            }
            let mut add = Vec::with_capacity(history.rows.len());
            for item in &history.rows {
                let (Slot::Entity(id), Some((at, Was::Record(record)))) = item else {
                    return None;
                };
                if *id != record.id.0 {
                    return None;
                }
                add.push((*at, record));
            }
            add.sort_unstable_by_key(|&(at, _)| at);
            // Out-of-order history may no longer have the original positions.
            if add.windows(2).any(|p| p[0].0 == p[1].0)
                || add
                    .iter()
                    .enumerate()
                    .any(|(i, (at, _))| *at > file_len + i)
            {
                return None;
            }
            Some(Batch::Insert(add))
        }
        _ => None,
    }
}

impl Scene {
    fn unopposed(&self, layer: usize, name: &str) -> bool {
        self.stack.layers()[layer..]
            .iter()
            .all(|l| l.over.entities.get(name).is_none())
    }

    pub(super) fn apply_structure(
        &mut self,
        change: &Change,
        layer: usize,
    ) -> Result<Option<Change>> {
        let Some(file_len) = self
            .stack
            .layers()
            .get(layer)
            .map(|file| file.entities.len())
        else {
            return Ok(None);
        };
        if self.playing()
            || self.stack.has_cli_field_overrides()
            || !self.stage.notes.is_empty()
            || !self.stack.live.over.entities.0.is_empty()
        {
            return Ok(None);
        }
        if let Some(result) = self.inherited_off(change, layer)? {
            return Ok(Some(result));
        }
        if let Some(result) = self.apply_parent(change, layer)? {
            return Ok(Some(result));
        }
        let Some(batch) = batch(change, file_len) else {
            return Ok(None);
        };
        if self.stack.places().any(|(_, place)| !place.resident) {
            return Ok(None);
        }
        let rows = match batch {
            Batch::Insert(add) => self.insert_records(layer, add)?,
            Batch::Remove(remove) => self.remove_records(layer, remove)?,
        };
        let Some(rows) = rows else { return Ok(None) };
        self.inspection_revision = self.inspection_revision.wrapping_add(1);
        Ok(Some(Change::Restore(Restore {
            session: self.stack.session_id(),
            layer,
            rows,
            component: None,
        })))
    }

    fn insert_records(
        &mut self,
        layer: usize,
        add: Vec<(usize, &Record)>,
    ) -> Result<Option<Saved>> {
        let mut names = HashMap::with_capacity(add.len());
        let mut ids = HashSet::with_capacity(add.len());
        let mut entries = Vec::with_capacity(add.len());
        for (i, &(_, record)) in add.iter().enumerate() {
            let name = record.id.0.as_str();
            if record.from.is_some()
                || !self.indexed_record(record)
                || !self.unopposed(layer, name)
                || self.stage.row(name).is_some()
                || names.insert(name, i).is_some()
            {
                return Ok(None);
            }
            let id = record.id.id()?;
            if self.stage.number_rows.contains_key(&id) || !ids.insert(id) {
                return Ok(None);
            }
            entries.push(Added {
                record,
                id,
                parent: None,
                pose: WorldTransform::default(),
                active: false,
            });
        }
        self.stack.writable(layer)?;
        // Resolve in parent order, then publish in file order. Even a very deep
        // branch or a parent filed last needs only one pass through each edge.
        let mut ready = Vec::with_capacity(add.len());
        let mut children = vec![Vec::new(); add.len()];
        let mut parents = vec![None; add.len()];
        let mut parts = Vec::with_capacity(add.len());
        for (i, &(_, record)) in add.iter().enumerate() {
            self.check_added_parts(record)?;
            parts.push(IndexedParts::read(&self.stage, record)?);
            if let Some(parent) = &record.parent {
                if let Some(&p) = names.get(parent.0.as_str()) {
                    children[p].push(i);
                    continue;
                }
                let Some(row) = self.stage.row(&parent.0) else {
                    return Ok(None);
                };
                parents[i] = Some((
                    self.stage.id(row),
                    self.stage.placed(row),
                    self.stage.in_use[row],
                ));
            }
            ready.push(i);
        }
        let mut lights = Vec::new();
        let mut next = 0;
        while next < ready.len() {
            let i = ready[next];
            next += 1;
            let entry = &mut entries[i];
            let default_pose = Transform::default();
            let local = parts[i].transform.as_ref().unwrap_or(&default_pose);
            entry.parent = parents[i].map(|p| p.0);
            entry.pose = WorldTransform::of(parents[i].as_ref().map(|p| &p.1), local);
            entry.active = !entry.record.off && parents[i].is_none_or(|p| p.2);
            if let Some(light) = &parts[i].light {
                let value = entry
                    .active
                    .then(|| light.checked_at(entry.pose.at, &entry.record.id.0))
                    .transpose()?;
                lights.push((entry.id, value));
            }
            for &child in &children[i] {
                parents[child] = Some((entry.id, entry.pose, entry.active));
                ready.push(child);
            }
        }
        if next != entries.len() {
            return Ok(None);
        } // Let the composer diagnose a cycle.
        let placements = self.plan_list_delta(
            true,
            entries
                .iter()
                .zip(&parts)
                .filter_map(|(r, p)| Some((r.id, r.record, r.pose, p.placed.as_ref()?, r.active))),
        )?;

        let spawned: Vec<_> = entries
            .iter()
            .zip(parts)
            .map(|(row, parts)| parts.spawn(&mut self.entities, row))
            .collect();
        for (item, entity) in entries.iter().zip(spawned) {
            if let Some(id) = item.parent {
                let parent = self.entities.by_id(id).expect("resolved parent");
                self.entities.insert(entity, Parent(parent));
            }
        }
        let slots = Rows::new(add.iter().map(|&(at, _)| at));
        slots.insert(
            &mut self.stack.layer_mut(layer)?.entities,
            add.iter().map(|&(_, r)| r.clone()),
        );
        self.stage.insert_rows(layer, &slots, &entries);
        self.splice_lights(true, lights);
        self.publish_list_delta(placements);
        Ok(Some(
            add.into_iter()
                .map(|(_, r)| (Slot::Entity(r.id.0.clone()), None))
                .collect(),
        ))
    }

    fn remove_records(&mut self, layer: usize, names: Vec<&str>) -> Result<Option<Saved>> {
        let mut rows = Vec::with_capacity(names.len());
        for name in names {
            let Some(row) = self.stage.row(name) else {
                return Ok(None);
            };
            if self.stage.defining_row(row).0 != layer
                || self.stage.template_member(row).is_some()
                || self.stage.entities[row].from.is_some()
                || !self.unopposed(layer, name)
                || self.stage.referenced_entities.contains(&self.stage.id(row))
                || !self.indexed_record(&self.stage.entities[row])
            {
                return Ok(None);
            }
            rows.push(row);
        }
        rows.sort_unstable();
        if rows.windows(2).any(|p| p[0] == p[1])
            || rows.iter().any(|&row| {
                self.stage
                    .child_rows(Some(row))
                    .iter()
                    .any(|child| rows.binary_search(child).is_err())
            })
        {
            return Ok(None);
        }
        self.stack.writable(layer)?;
        let stage = &self.stage;
        let placements = self.existing_placements(false, &rows)?;
        let lights = rows
            .iter()
            .filter(|&&row| stage.entities[row].parts.get(Light::NAME).is_some())
            .map(|&row| (stage.id(row), None))
            .collect();
        let positions: Vec<_> = rows.iter().map(|&row| stage.defining_row(row).1).collect();
        let slots = Rows::new(positions.iter().copied());
        let old = slots.take(&mut self.stack.layer_mut(layer)?.entities);
        self.splice_lights(false, lights);
        self.publish_list_delta(placements);
        for &row in &rows {
            let e = self
                .entities
                .by_id(self.stage.id(row))
                .expect("existing scene entity");
            self.entities.despawn(e);
        }
        self.stage.remove_rows(layer, &Rows::new(rows.into_iter()));
        Ok(Some(
            positions
                .into_iter()
                .zip(old)
                .map(|(at, record)| {
                    (
                        Slot::Entity(record.id.0.clone()),
                        Some((at, Was::Record(record))),
                    )
                })
                .collect(),
        ))
    }
    /// These paths exclude live overrides. The ECS holds the exact authored
    /// value, including parts on disabled records and hidden layers.
    fn existing_placements(
        &self,
        enabling: bool,
        rows: &[usize],
    ) -> Result<Option<crate::hand::Delta>> {
        self.placements_at(
            enabling,
            rows.iter().map(|&row| {
                (
                    row,
                    self.stage.placed(row),
                    enabling || self.stage.in_use[row],
                )
            }),
        )
    }

    fn placements_at(
        &self,
        enabling: bool,
        rows: impl Iterator<Item = (usize, WorldTransform, bool)>,
    ) -> Result<Option<crate::hand::Delta>> {
        let stage = &self.stage;
        let parts: Vec<_> = rows
            .filter_map(|(row, pose, active)| {
                stage.entities[row].parts.get(Placed::NAME)?;
                let id = stage.id(row);
                let part = self.typed::<Placed>(id).expect("indexed placement");
                Some((id, row, pose, active, part))
            })
            .collect();
        self.plan_list_delta(
            enabling,
            parts.iter().map(|&(id, row, pose, active, ref part)| {
                (id, &stage.entities[row], pose, &**part, active)
            }),
        )
    }

    // A registered limit or custom dependency still needs full composition.
    fn indexed_record(&self, record: &Record) -> bool {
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

    /// Deleting an inherited branch writes only an off opinion. Its stage index, ECS entity
    /// and parent's child list survive, wherever that row stands in the authored order.
    fn inherited_off(&mut self, change: &Change, layer: usize) -> Result<Option<Change>> {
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
            || self.stage.referenced_entities.contains(&self.stage.id(row))
            || !self.indexed_record(record)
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
            .unwrap_or_else(|| self.stage.instance_base(row).unwrap_or_else(|| &layers[origin].entities[file_row]).off);
        let active = !resolved && self.stage.parents[row].is_none_or(|p| self.stage.in_use[p]);
        let mut changed = Vec::new();
        let mut lights = Vec::new();
        if self.stage.in_use[row] != active {
            changed.push(row);
            let mut next = 0;
            while next < changed.len() {
                let r = changed[next];
                next += 1;
                let record = &self.stage.entities[r];
                let id = self.stage.id(r);
                if !self.indexed_record(record) || self.stage.referenced_entities.contains(&id) {
                    return Ok(None);
                }
                if record.parts.get(Light::NAME).is_some() {
                    let value = active
                        .then(|| {
                            self.typed::<Light>(id)
                                .expect("indexed light")
                                .checked_at(self.stage.placed(r).at, &record.id.0)
                        })
                        .transpose()?;
                    lights.push((id, value));
                }
                // A separately disabled subtree stays disabled in either state.
                changed.extend(
                    self.stage
                        .child_rows(Some(r))
                        .iter()
                        .copied()
                        .filter(|&child| !self.stage.entities[child].off),
                );
            }
        }
        let placements = self.existing_placements(active, &changed)?;
        if let Some(was) = restore {
            component::put_over(name, &mut self.stack.layer_mut(layer)?.over.entities, was);
        } else {
            self.stack.layer_mut(layer)?.over.entities.entry(name).off = off;
        }
        self.splice_lights(active, lights);
        self.publish_list_delta(placements);
        self.stage.entities[row].off = resolved;
        for r in changed {
            self.stage.in_use[r] = active;
            let e = self
                .entities
                .by_id(self.stage.id(r))
                .expect("existing scene entity");
            if active {
                self.entities.remove::<crate::world::Off>(e);
            } else {
                self.entities.insert(e, crate::world::Off);
            }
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
