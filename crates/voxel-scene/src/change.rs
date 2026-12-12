//! A scene changed: the one call an editor edits anything with, and the
//! one a game sets a thing's part with as it runs.
//!
//! [`Scene::apply`] takes a [`Change`] - all of it text: ids, the names
//! of kinds and fields, values as RON - writes it into the layer the
//! stack is writing to (its *target*), composes the layers again, and
//! hands back the change that undoes it. Indexed component and structural edits
//! update the affected composed rows directly. Nothing of the scene is changed
//! if the layers do not compose with it: the layer is put back as it was
//! and the reason is the error.
//!
//! Where a change lands in the target layer depends on who defines the
//! thing. A thing the target layer defines is changed where it is
//! written. A thing a weaker layer defines - one kept by hand, one that
//! code makes, one whose file is simply not the one being written - is
//! changed by an `over` of the target layer: of the one field that was
//! set, so that whatever else is changed in the weaker layer afterwards
//! still comes through. Such a thing cannot be erased from here, only
//! put out of use (`SetOff`).
//!
//! What undoes a change is a [`Restore`]: the rows of the layer that the
//! change left other than they were, each as it was and where it stood.
//! That is exact where the same change said backwards would not be - a
//! field taken away and set again would be written after the others, a
//! row taken out and added again would be the last - and applying it
//! hands back the `Restore` that does the change again. (It is found by
//! comparing the changed rows. The full composer copies and compares its
//! target layer, while indexed transactions capture just the affected rows.)
//!
//! [`Scene::set`] is the other way in: one part of one entity, as its own
//! type, with no undoing. It is for what changes many times over before
//! anything is to be kept - a thing dragged, a thing a game moves - and
//! says nothing to any file: it is kept in the one layer that is over
//! all the others and is no file's.

use crate::file::{Fields, IdText, Layer, OverRec, Record, Table};
use crate::kinds::{Air, Spawn, Sun, Transform, View};
use crate::registry::{Cost, Kind};
use crate::scene::Scene;
use crate::world::WorldTransform;
use crate::Part;
use anyhow::{anyhow, bail, ensure, Context as _, Result};
use ron::value::RawValue;
use std::collections::{BTreeSet, HashMap, HashSet};
mod camera;
mod component;
pub use component::{TransformHistory, TransformPreview};
mod entities;
mod overrides;
pub(crate) mod revision;
pub use entities::{OverrideKey, ReparentMode, SelectionTransform, TemplateChange, TemplateDiff};
mod structural;
use voxel_ecs::id::Id;

/// What a change is a change to.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// An entity, by its id as files write it.
    Entity(IdText),
    /// A definition: its kind and its name.
    Def(String, String),
}

/// A row change or a brush applied to a named authored voxel layer.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A new entity: the last of the target layer's.
    Add(Record),
    /// Add a linked instance with sparse overrides keyed by relative
    /// member ID. A plain Add also accepts an instance without overrides.
    AddInstance { record: Record, over: Table<OverRec> },
    /// An entity the target layer defines, taken out of it.
    Remove(IdText),
    /// A new definition: the last of its kind in the target layer.
    Define { kind: String, name: String, fields: Fields },
    /// A definition the target layer makes, taken out of it.
    Undefine { kind: String, name: String },
    /// One field given a value - of a part of an entity (`kind`: the
    /// part's), or of a definition (whose kind is the target's; `kind`
    /// is not read). No value: the target layer says nothing of the
    /// field any longer, and it is what lies under it, or the kind's
    /// default.
    Set { target: Target, kind: String, field: String, value: Option<Box<RawValue>> },
    /// A part of an entity given whole, in place of what it was or new;
    /// or, with no fields, taken from the entity. Of a definition: its
    /// row given whole.
    SetPart { target: Target, kind: String, fields: Option<Fields> },
    Rename { id: IdText, name: String },
    /// An entity stood on another, or on nothing.
    Reparent { id: IdText, parent: Option<IdText> },
    /// A thing put out of use, or back into it.
    SetOff { target: Target, off: bool },
    /// Fill a shape in absolute fine voxels. Material names include "air".
    Voxels { layer: String, brush: voxel_engine::edit::Shape, material: String },
    /// Paste an exact fine-grid selection as one stroke.
    Paste { layer: String, lo: [i64; 3], stamp: crate::VoxelStamp, include_air: bool },
    /// The sparse overrides and shape order displaced by a voxel change.
    RestoreVoxels(crate::brush::VoxelRestore),
    /// Several changes as one: all of them, or none.
    Group(Vec<Change>),
    /// Rows of a layer put back as they were: what undoes a change.
    Restore(Restore),
}

/// Which row of a layer.
#[derive(Clone, Debug, PartialEq)]
enum Slot {
    Entity(String),
    Over(String),
    Def(String, String),
    OverDef(String, String),
    /// The names of a kind that the layer hides: all of them, as one row.
    Hide(String),
    /// What the layer that is no file's says of an entity.
    Live(String),
}

/// What a row was.
#[derive(Clone, Debug, PartialEq)]
enum Was {
    Record(Record),
    Over(OverRec),
    Fields(Fields),
    Names(Vec<String>),
}

/// Rows of one layer as they were before a change: each with where it
/// stood among the rows about it, or - none - that it was not there.
#[derive(Clone, Debug, PartialEq)]
pub struct Restore {
    edge: revision::Edge,
    session: Option<u64>,
    layer: usize,
    rows: Vec<(Slot, Option<(usize, Was)>)>,
    component: Option<(String, &'static str)>,
}

/// A row taken out of a table: where it stood, and what it was.
fn take<T>(table: &mut Table<T>, key: &str) -> Option<(usize, T)> {
    let at = table.position(key)?;
    Some((at, table.0.remove(at).1))
}

/// The rows of one table that are not in the other as they are in it:
/// each as `was` has it.
fn rows_between<T: PartialEq + Clone>(was: &Table<T>, is: &Table<T>, slot: impl Fn(&str) -> Slot, wrap: impl Fn(T) -> Was, out: &mut Vec<(Slot, Option<(usize, Was)>)>) {
    changed_rows(was.0.iter().map(|(k, v)| (k.as_str(), v)), is.0.iter().map(|(k, v)| (k.as_str(), v)), slot, wrap, out);
}

// A row's original position is part of its inverse. Compare matching rows
// directly for the common case of a field edit. Insertions and removals
// still produce inverses in original file order, using a temporary index.
fn changed_rows<'a, T: PartialEq + Clone + 'a>(
    was: impl Iterator<Item = (&'a str, &'a T)> + Clone,
    is: impl Iterator<Item = (&'a str, &'a T)> + Clone,
    slot: impl Fn(&str) -> Slot,
    wrap: impl Fn(T) -> Was,
    out: &mut Vec<(Slot, Option<(usize, Was)>)>,
) {
    if was.clone().map(|(k, _)| k).eq(is.clone().map(|(k, _)| k)) {
        for (at, ((k, left), (_, right))) in was.zip(is).enumerate() {
            if left != right { out.push((slot(k), Some((at, wrap(left.clone()))))); }
        }
        return;
    }
    let mut current: HashMap<&str, &T> = is.clone().collect();
    for (at, (k, value)) in was.enumerate() {
        if current.remove(k) != Some(value) {
            out.push((slot(k), Some((at, wrap(value.clone())))));
        }
    }
    for (k, _) in is.filter(|(k, _)| current.contains_key(k)) {
        out.push((slot(k), None));
    }
}

impl Restore {
    /// What makes a layer that is now `is` (and the layer that is no
    /// file's, `live_is`) what it `was`.
    fn between(session: Option<u64>, layer: usize, was: &Layer, live_was: &Layer, is: &Layer, live_is: &Layer) -> Restore {
        let mut rows = Vec::new();
        changed_rows(
            was.entities.iter().map(|r| (r.id.0.as_str(), r)),
            is.entities.iter().map(|r| (r.id.0.as_str(), r)),
            |id| Slot::Entity(id.to_owned()), Was::Record, &mut rows,
        );
        rows_between(&was.over.entities, &is.over.entities, |id| Slot::Over(id.to_string()), Was::Over, &mut rows);
        rows_between(&live_was.over.entities, &live_is.over.entities, |id| Slot::Live(id.to_string()), Was::Over, &mut rows);
        rows_between(&was.over.hide, &is.over.hide, |kind| Slot::Hide(kind.to_string()), Was::Names, &mut rows);
        let none = Table::default();
        for (over, was, is) in [(false, &was.defs, &is.defs), (true, &was.over.defs, &is.over.defs)] {
            // (a kind either has a table of; one that has none of it has no rows of it)
            let kinds: BTreeSet<&str> = was.iter().chain(is.iter()).map(|(kind, _)| kind).collect();
            for kind in kinds {
                let slot = |name: &str| if over { Slot::OverDef(kind.to_string(), name.to_string()) } else { Slot::Def(kind.to_string(), name.to_string()) };
                rows_between(was.get(kind).unwrap_or(&none), is.get(kind).unwrap_or(&none), slot, Was::Fields, &mut rows);
            }
        }
        Restore { session, layer, rows, component: None, edge: Default::default() }
    }
}

impl Scene {
    /// Put rows back as a `Restore` has them: each taken out as it is
    /// now, and then each that was there put in where it stood - those
    /// that stood first, first, so that each finds the rows before it
    /// already in their places.
    fn put_back(&mut self, restore: &Restore) -> Result<()> {
        // Removing one entry at a time shifts the rest of a large table
        // on each undo. Batch definitions share one stable retain pass.
        let defs_only = restore.rows.len() > 1 && restore.rows.iter().all(|(s, _)| matches!(s, Slot::Def(..)));
        if defs_only {
            let mut remove = HashMap::<&str, HashSet<&str>>::new();
            for (slot, _) in &restore.rows {
                if let Slot::Def(kind, name) = slot {
                    remove.entry(kind).or_default().insert(name);
                }
            }
            let target = self.stack.layer_mut(restore.layer)?;
            for (kind, rows) in &mut target.defs.0 {
                if let Some(keys) = remove.get(kind.as_str()) {
                    rows.0.retain(|(name, _)| !keys.contains(name.as_str()));
                }
            }
        }
        let mut back: Vec<&(Slot, Option<(usize, Was)>)> = restore.rows.iter().collect();
        back.sort_by_key(|(_, was)| was.as_ref().map(|(at, _)| *at));
        for put in [false, true] {
            for (slot, was) in &back {
                // (each row is taken out on the first pass and, if it
                // was there, put in on the second)
                if defs_only && !put { continue; }
                let was = was.as_ref().filter(|_| put);
                if put && was.is_none() {
                    continue;
                }
                if let Slot::Live(id) = slot {
                    let live = &mut self.stack.live.over.entities;
                    match was {
                        Some((at, Was::Over(change))) => live.insert(*at, id, change.clone()),
                        _ => drop(take(live, id)),
                    }
                    continue;
                }
                let l = self.stack.layer_mut(restore.layer)?;
                match (slot, was) {
                    (Slot::Entity(_), Some((at, Was::Record(record)))) => l.entities.insert((*at).min(l.entities.len()), record.clone()),
                    (Slot::Entity(id), _) => l.entities.retain(|r| r.id.0 != *id),
                    (Slot::Over(id), Some((at, Was::Over(change)))) => l.over.entities.insert(*at, id, change.clone()),
                    (Slot::Over(id), _) => drop(take(&mut l.over.entities, id)),
                    (Slot::Def(kind, name), was) | (Slot::OverDef(kind, name), was) => {
                        let rows = if matches!(slot, Slot::Def(..)) { l.defs.entry(kind) } else { l.over.defs.entry(kind) };
                        match was {
                            Some((at, Was::Fields(fields))) => rows.insert(*at, name, fields.clone()),
                            _ => drop(take(rows, name)),
                        }
                    }
                    (Slot::Hide(kind), Some((at, Was::Names(names)))) => l.over.hide.insert(*at, kind, names.clone()),
                    (Slot::Hide(kind), _) => drop(take(&mut l.over.hide, kind)),
                    (Slot::Live(_), _) => unreachable!(),
                }
            }
        }
        Ok(())
    }

    /// Change the scene: `change` is written into the target layer, the
    /// layers are composed again and everything made from them is made
    /// again, and the change that undoes it is handed back. If the
    /// layers do not hold with it, nothing is changed and the error says
    /// why. (Nothing is written to a file until [`Scene::save`].)
    pub fn apply(&mut self, change: Change) -> Result<Change> {
        match change {
            Change::Group(ref items) if items.is_empty() => return Ok(change),
            Change::Voxels { .. } | Change::Paste { .. } | Change::RestoreVoxels(_) => return self.apply_brush(change),
            Change::Group(items) if items.iter().any(Change::has_brush) => return self.apply_brush_group(items),
            _ => {}
        }
        // (what was put back goes back where it came from, whichever
        // layer is being written to now)
        let layer = match &change {
            Change::Restore(restore) => {
                ensure!(restore.session == self.stack.session_id(), "this undo belongs to a different session");
                restore.layer
            }
            _ => self.stack.target(),
        };
        let edge = match &change {
            Change::Restore(r) => r.edge,
            _ => Default::default(),
        };
        let mut inverse = self.apply_rows(change, layer)?;
        if let Change::Restore(r) = &mut inverse {
            let written = r.rows.iter().any(|(s, _)| !matches!(s, Slot::Live(_)));
            r.edge = self.stack.finish_edit(layer, edge, written);
        }
        Ok(inverse)
    }

    fn apply_rows(&mut self, change: Change, layer: usize) -> Result<Change> {
        if layer + 1 < self.stack.file_layer_count() {
            self.check_override_order(&change, layer)?;
        }
        if let Some(done) = self.apply_component(&change, layer)? { return Ok(done); }
        if let Some(done) = self.apply_structure(&change, layer)? { return Ok(done); }
        let was_dirty = self.stack.dirty().contains(&layer);
        let (was, live_was) = (self.stack.layers().get(layer).context("no such layer")?.clone(), self.stack.live.clone());
        let done = match &change {
            Change::Group(items) if items.len() > 1 && items.iter().all(|item| matches!(item, Change::Define { .. })) => {
                self.put_definitions(items, layer)
            }
            _ => self.put(&change, layer),
        }.and_then(|()| self.restage());
        if let Err(e) = done {
            // (as it was: the rows, and whether the layer wants writing)
            if self.stack.layers()[layer] != was {
                *self.stack.layer_mut(layer)? = was;
            }
            self.stack.live = live_was;
            self.stack.set_dirty(layer, was_dirty);
            return Err(e);
        }
        Ok(Change::Restore(Restore::between(self.stack.session_id(), layer, &was, &live_was, &self.stack.layers()[layer], &self.stack.live)))
    }

    /// A grouped structural change may already have moved the original row.
    fn entity_in_layer(&self, layer: usize, id: &IdText) -> Option<usize> {
        let records = &self.stack.layers()[layer].entities;
        if let Some(row) = self.stage.row(&id.0) {
            let (origin, at) = self.stage.defining_row(row);
            if origin != layer || self.stage.template_member(row).is_some() { return None; }
            if records.get(at).is_some_and(|r| r.id == *id) { return Some(at); }
        }
        records.iter().position(|r| r.id == *id)
    }

    /// Is this entity one the layers have, as they now stand? (The
    /// stage's, or one a change of the same group has just added.)
    fn has_entity(&self, layer: usize, id: &str) -> bool {
        self.stage.row(id).is_some() || self.stack.layers()[layer].entities.iter().any(|r| r.id.0 == id)
    }

    /// The fields a change gives are fields the kind has. (A file's are
    /// looked at as the file is opened, where the line can be named.)
    fn fields_known(kind: Option<&Kind>, what: impl std::fmt::Display, fields: &Fields) -> Result<()> {
        let Some((kind, has)) = kind.and_then(|kind| Some((kind, kind.fields?))) else { return Ok(()) };
        for (field, _) in &fields.0 {
            ensure!(has.contains(&field.as_str()), "{what}: a {} has no field \"{field}\" (it has: {})", kind.name, has.join(", "));
        }
        Ok(())
    }

    /// Records also arrive from tools and game code without passing through
    /// the scene file reader. A saved record must pass its uniqueness check.
    fn check_added_parts(&self, record: &Record) -> Result<()> {
        for (i, (name, fields)) in record.parts.iter().enumerate() {
            let kind = self.reg.called(name);
            ensure!(
                !record.parts.iter().take(i).any(|(old, _)| self.reg.called(old) == kind),
                "the entity \"{}\" is given a {kind} twice", record.id
            );
            Self::fields_known(self.reg.part_kind(kind), format_args!("the entity \"{}\", its {kind}", record.id), fields)?;
        }
        Ok(())
    }

    /// Put a change into a layer.
    fn put_definitions(&mut self, additions: &[Change], layer: usize) -> Result<()> {
        let target = self.stack.layer_mut(layer)?;
        let mut seen = HashSet::with_capacity(additions.len());
        for item in additions {
            let Change::Define { kind, name, fields } = item else { unreachable!() };
            let kind = self.reg.called(kind);
            Self::fields_known(self.reg.def_kind(kind), format_args!("{kind} \"{name}\""), fields)?;
            ensure!(self.stage.definition_layer(kind, name).is_none() && seen.insert((kind, name)),
                "there is a {kind} \"{name}\" already");
            target.defs.entry(kind).0.push((name.clone(), fields.clone()));
        }
        Ok(())
    }

    fn put(&mut self, change: &Change, layer: usize) -> Result<()> {
        match change {
            Change::Group(changes) => {
                for change in changes {
                    ensure!(!matches!(change, Change::Restore(_)), "rows put back are a change by themselves, not one of a group");
                    self.put(change, layer)?;
                }
            }
            Change::Restore(restore) => self.put_back(restore)?,
            Change::Voxels { .. } | Change::Paste { .. } | Change::RestoreVoxels(_) => unreachable!("brushes use the authored voxel layer"),
            Change::Add(record) => {
                record.id.id()?;
                ensure!(!self.has_entity(layer, &record.id.0), "there is an entity \"{}\" already", record.id);
                self.check_added_parts(record)?;
                self.stack.layer_mut(layer)?.entities.push(record.clone());
            }
            Change::AddInstance { record, over } => {
                let name = record.from.as_deref().context("instance needs a template")?;
                let local: BTreeSet<_> = self.template_entities(name)?.into_iter().map(|r| r.id.0).collect();
                self.put(&Change::Add(record.clone()), layer)?;
                for (id, values) in over.iter() {
                    ensure!(local.contains(id), "template {name:?} has no member {id:?}");
                    let full = format!("{}/{id}", record.id);
                    for (kind, fields) in values.parts.iter() {
                        Self::fields_known(self.reg.part_kind(kind), &format!("the entity {full:?}, its {kind}"), fields)?;
                    }
                    let target = &mut self.stack.layer_mut(layer)?.over.entities;
                    ensure!(target.get(&full).is_none(), "already an override for {full:?}");
                    target.0.push((full, values.clone()));
                }
            }
            Change::Remove(id) => {
                ensure!(self.has_entity(layer, &id.0), "there is no entity \"{id}\"");
                let file = self.stack.layers()[layer].path.display().to_string();
                ensure!(
                    self.stack.layers()[layer].entities.iter().any(|r| r.id == *id),
                    "the entity \"{id}\" is defined in {}, which is not the layer being written ({file}): it can be put out of use from here (SetOff), not taken away",
                    self.stage.row(&id.0).map(|row| self.stage.defined_in(row).0.display().to_string()).unwrap_or_default()
                );
                // (with it goes whatever the same layer, and the running
                // scene, laid over it)
                // Inherited members have no physical rows to remove. Clean
                // up only their overrides in this layer and live edits.
                if let Some(root) = self.stage.row(&id.0).filter(|&i| self.stage.entities()[i].from.is_some()) {
                    let members: BTreeSet<_> = self.stage.owned_rows(root).map(|i| self.stage.entities()[i].id.0.clone()).collect();
                    self.stack.live.over.entities.0.retain(|(key,_)| !members.contains(key));
                    self.stack.layer_mut(layer)?.over.entities.0.retain(|(key,_)| !members.contains(key));
                }
                take(&mut self.stack.live.over.entities, &id.0);
                let l = self.stack.layer_mut(layer)?;
                l.entities.retain(|r| r.id != *id);
                take(&mut l.over.entities, &id.0);
            }
            Change::Define { kind, name, fields } => {
                let kind = self.reg.called(kind).to_string();
                Self::fields_known(self.reg.def_kind(&kind), &format!("{kind} \"{name}\""), fields)?;
                ensure!(
                    self.stage.defs.get(&kind).is_none_or(|rows| rows.get(name).is_none()) && self.stack.layers()[layer].defs.get(&kind).is_none_or(|rows| rows.get(name).is_none()),
                    "there is a {kind} \"{name}\" already"
                );
                self.stack.layer_mut(layer)?.defs.entry(&kind).0.push((name.clone(), fields.clone()));
            }
            Change::Undefine { kind, name } => {
                let kind = self.reg.called(kind).to_string();
                let file = self.stack.layers()[layer].path.display().to_string();
                ensure!(
                    self.stack.layers()[layer].defs.get(&kind).is_some_and(|rows| rows.get(name).is_some()),
                    "{kind} \"{name}\" is not a row of the layer being written ({file}){}",
                    match self.stage.def_defined_in(&kind, name) {
                        Some(other) => format!(": it is defined in {}, and can be put out of use from here (SetOff), not taken away", other.display()),
                        None => ": there is none".to_string(),
                    }
                );
                let l = self.stack.layer_mut(layer)?;
                take(l.defs.entry(&kind), name);
                if let Some(rows) = l.over.defs.get_mut(&kind) {
                    take(rows, name);
                }
            }
            Change::Set { target: Target::Entity(id), kind, field, value } => {
                let kind = self.reg.called(kind).to_string();
                ensure!(self.has_entity(layer, &id.0), "there is no entity \"{id}\"");
                if let Some(value) = value {
                    Self::fields_known(self.reg.part_kind(&kind), &format!("the entity \"{id}\", its {kind}"), &Fields(vec![(field.clone(), value.clone())]))?;
                }
                self.no_longer_live(&id.0, &kind);
                let local = self.entity_in_layer(layer, id);
                let l = self.stack.layer_mut(layer)?;
                if let Some(at) = local {
                    let record = &mut l.entities[at];
                    match value {
                        Some(value) => record.parts.entry(&kind).set(field, value.clone()),
                        None => drop(record.parts.get_mut(&kind).and_then(|part| part.remove(field))),
                    }
                } else {
                    let over = l.over.entities.entry(&id.0);
                    match value {
                        Some(value) => over.parts.entry(&kind).set(field, value.clone()),
                        None => {
                            // (a part the layer says nothing more of is
                            // not laid over anything; nor an entity)
                            over.parts.get_mut(&kind).and_then(|part| part.remove(field));
                            if over.parts.get(&kind).is_some_and(|part| part.0.is_empty()) {
                                over.parts.remove(&kind);
                            }
                            if over.is_empty() {
                                l.over.entities.remove(&id.0);
                            }
                        }
                    }
                }
            }
            Change::Set { target: Target::Def(kind, name), field, value, .. } => {
                let kind = self.reg.called(kind).to_string();
                if let Some(value) = value {
                    Self::fields_known(self.reg.def_kind(&kind), &format!("{kind} \"{name}\""), &Fields(vec![(field.clone(), value.clone())]))?;
                }
                let defines = self.stack.layers()[layer].defs.get(&kind).is_some_and(|rows| rows.get(name).is_some());
                ensure!(defines || self.stage.defs.get(&kind).is_some_and(|rows| rows.get(name).is_some()), "there is no {kind} \"{name}\"");
                let l = self.stack.layer_mut(layer)?;
                let rows = if defines { l.defs.entry(&kind) } else { l.over.defs.entry(&kind) };
                match value {
                    Some(value) => rows.entry(name).set(field, value.clone()),
                    None => {
                        rows.get_mut(name).and_then(|row| row.remove(field));
                        if !defines && rows.get(name).is_some_and(|row| row.0.is_empty()) {
                            rows.remove(name);
                        }
                    }
                }
            }
            Change::SetPart { target: Target::Entity(id), kind, fields } => {
                let kind = self.reg.called(kind).to_string();
                ensure!(self.has_entity(layer, &id.0), "there is no entity \"{id}\"");
                let known = self.reg.part_kind(&kind).copied();
                if let Some(fields) = fields {
                    Self::fields_known(known.as_ref(), &format!("the entity \"{id}\", its {kind}"), fields)?;
                }
                self.no_longer_live(&id.0, &kind);
                // (what the entity has of the kind now: for a part given
                // whole from another layer than its own)
                let under = self.stage.entity(&id.0).and_then(|record| record.parts.get(&kind)).cloned();
                let local = self.entity_in_layer(layer, id);
                let l = self.stack.layer_mut(layer)?;
                if let Some(at) = local {
                    let record = &mut l.entities[at];
                    match fields {
                        Some(fields) => *record.parts.entry(&kind) = fields.clone(),
                        None => ensure!(record.parts.remove(&kind).is_some(), "the entity \"{id}\" has no {kind} to take away"),
                    }
                } else {
                    let over = l.over.entities.entry(&id.0);
                    match fields {
                        Some(fields) => {
                            // What is laid over a part lies over it field
                            // by field: for the part to be exactly what
                            // is given, every field of the kind is said.
                            // Of a kind this build does not read, the
                            // fields cannot be known: it can be given
                            // whole only if it leaves none out.
                            let whole = match &known {
                                Some(known) => (known.full)(fields).with_context(|| format!("the entity \"{id}\", its {kind}"))?,
                                None => {
                                    let left_out = under.iter().flat_map(|part| &part.0).find(|(name, _)| fields.get(name).is_none());
                                    if let Some((name, _)) = left_out {
                                        bail!("the entity \"{id}\", its {kind}: a kind this build does not read, given whole from another layer than its own, has to say every field it has (it leaves out \"{name}\")");
                                    }
                                    fields.clone()
                                }
                            };
                            over.without.retain(|gone| *gone != kind);
                            *over.parts.entry(&kind) = whole;
                        }
                        None => {
                            ensure!(under.is_some(), "the entity \"{id}\" has no {kind} to take away");
                            over.parts.remove(&kind);
                            over.without.push(kind.clone());
                        }
                    }
                }
            }
            Change::SetPart { target: Target::Def(kind, name), fields, .. } => {
                let kind = self.reg.called(kind).to_string();
                let fields = fields.as_ref().with_context(|| format!("{kind} \"{name}\": a definition is taken away by Undefine"))?;
                let known = self.reg.def_kind(&kind).copied();
                Self::fields_known(known.as_ref(), &format!("{kind} \"{name}\""), fields)?;
                let defines = self.stack.layers()[layer].defs.get(&kind).is_some_and(|rows| rows.get(name).is_some());
                ensure!(defines || self.stage.defs.get(&kind).is_some_and(|rows| rows.get(name).is_some()), "there is no {kind} \"{name}\"");
                let whole = match (&known, defines) {
                    (Some(known), false) => (known.full)(fields).with_context(|| format!("{kind} \"{name}\""))?,
                    (None, false) => bail!("{kind} \"{name}\": a kind this build does not read is given whole only in the layer that defines it"),
                    (_, true) => fields.clone(),
                };
                let l = self.stack.layer_mut(layer)?;
                *(if defines { l.defs.entry(&kind) } else { l.over.defs.entry(&kind) }).entry(name) = whole;
            }
            Change::Rename { id, name } => self.entity_said(layer, id, |record| record.name = name.clone(), |over| over.name = Some(name.clone()))?,
            Change::Reparent { id, parent } => {
                if let Some(parent) = parent {
                    parent.id()?;
                }
                self.entity_said(layer, id, |record| record.parent = parent.clone(), |over| over.parent = Some(parent.clone()))?
            }
            Change::SetOff { target: Target::Entity(id), off } => self.entity_said(layer, id, |record| record.off = *off, |over| over.off = Some(*off))?,
            Change::SetOff { target: Target::Def(kind, name), off } => {
                let kind = self.reg.called(kind).to_string();
                let hidden_here = self.stack.layers()[layer].over.hide.get(&kind).is_some_and(|names| names.contains(name));
                if *off {
                    ensure!(self.stage.defs.get(&kind).is_some_and(|rows| rows.get(name).is_some()), "there is no {kind} \"{name}\" in use to put out of it");
                    self.stack.layer_mut(layer)?.over.hide.entry(&kind).push(name.clone());
                } else {
                    ensure!(
                        hidden_here,
                        "{kind} \"{name}\" is not put out of use by the layer being written ({}): what another layer hides is brought back in that layer",
                        self.stack.layers()[layer].path.display()
                    );
                    let hide = &mut self.stack.layer_mut(layer)?.over.hide;
                    hide.entry(&kind).retain(|hidden| hidden != name);
                    if hide.get(&kind).is_some_and(|names| names.is_empty()) {
                        hide.remove(&kind);
                    }
                }
            }
        }
        Ok(())
    }

    /// Something said of an entity itself - its name, what it stands on,
    /// whether it is off: in its own row where the layer defines it,
    /// else laid over it from there.
    fn entity_said(&mut self, layer: usize, id: &IdText, own: impl FnOnce(&mut Record), over: impl FnOnce(&mut OverRec)) -> Result<()> {
        ensure!(self.has_entity(layer, &id.0), "there is no entity \"{id}\"");
        let local = self.entity_in_layer(layer, id);
        let l = self.stack.layer_mut(layer)?;
        match local {
            Some(at) => own(&mut l.entities[at]),
            None => over(l.over.entities.entry(&id.0)),
        }
        Ok(())
    }

    /// What the running scene said of a part gives way to what is now
    /// written of it: the layer that is no file's is over every other,
    /// and would go on hiding the change.
    fn no_longer_live(&mut self, id: &str, kind: &str) {
        let live = &mut self.stack.live.over.entities;
        if let Some(over) = live.get_mut(id) {
            over.parts.remove(kind);
            if over.is_empty() {
                live.remove(id);
            }
        }
    }

    /// One part of one entity said anew, as its own type: for what
    /// changes from moment to moment as a scene runs or a thing is
    /// dragged. Nothing is handed back to undo it, and no file hears of
    /// it: it is kept over every layer, in the one that is no file's,
    /// until a change is applied to the same part - which then is what
    /// the part is.
    ///
    /// What is made from the entity is made again and nothing else: its
    /// component in the scene's world, where it and whatever stands on
    /// it are, and the effects or the environment if its kinds are what
    /// those are made of ([`Scene::effects_version`],
    /// [`Scene::env_version`]). The layers are not composed again -
    /// unless the entity had no such part: then it is a part given, and
    /// the stage is checked as for any change.
    ///
    /// (The part is written out as a row as it is set, which is the cost
    /// of the stage staying the truth at every moment. What a running
    /// session holds without writing it out comes with sessions.)
    pub fn set<T: Part>(&mut self, id: Id, part: &T) -> Result<()> {
        let row = self.row_of(id).ok_or_else(|| anyhow!("the scene has no entity of the number {}", id.0))?;
        let fields = Fields::of(part)?;
        if T::NAME == crate::effects::Light::NAME {
            fields.to::<crate::effects::Light>()?.at([0.; 3]).validate()?;
        }
        // Playback time changes continuously. Only a new rig, clip or
        // root-motion binding needs to check the rest of the scene.
        let dynamic = part as &dyn std::any::Any;
        let binding = if let Some(a) = dynamic.downcast_ref::<crate::animation::Animated>() {
            ensure!(a.speed.is_finite() && a.phase_s.is_finite(), "invalid animation time");
            self.typed::<crate::animation::Animated>(id).is_none_or(|old| a.rig != old.rig || a.clip != old.clip)
        } else if let Some(a) = dynamic.downcast_ref::<crate::mesh::MeshActor>() {
            ensure!(a.speed.is_finite() && a.phase_s.is_finite(), "invalid mesh actor time");
            self.typed::<crate::mesh::MeshActor>(id).is_none_or(|old| a.mesh != old.mesh || a.clip != old.clip)
        } else {
            T::NAME == crate::animation::RootMotion::NAME || T::NAME == crate::crowd::Formation::NAME
        };
        let name = self.stage.entities[row].id.0.clone();
        let had = self.stage.entities[row].parts.get(T::NAME).is_some();
        let live_was = self.stack.live.over.entities.get(&name).cloned();
        *self.stack.live.over.entities.entry(&name).parts.entry(T::NAME) = fields.clone();
        let home = self.reg.part_kind(T::NAME).map(|k| k.home);
        if !had || binding || home == Some(crate::Home::Sim) || T::NAME == crate::kinds::Placed::NAME || T::NAME == crate::audio::AudioEmitter::NAME {
            return self.restage().inspect_err(|_| {
                let live = &mut self.stack.live.over.entities;
                match live_was {
                    Some(was) => *live.entry(&name) = was,
                    None => drop(live.remove(&name)),
                }
            });
        }

        self.update_part(row, part, &fields).inspect_err(|_| {
            let live = &mut self.stack.live.over.entities;
            match live_was {
                Some(was) => *live.entry(&name) = was,
                None => drop(live.remove(&name)),
            }
        })
    }

    fn update_part<T: Part>(&mut self, row: usize, part: &T, fields: &Fields) -> Result<()> {
        use crate::effects::Light;
        let id = self.stage.id(row);
        let moves_hand = T::NAME == Transform::NAME && self.hand_targets.contains(&id);
        let check_pose = T::NAME == Transform::NAME && (self.session_state.active() || moves_hand
            || !self.audio.is_empty() || !self.local_lights().1.is_empty()
            || self.entities.try_read::<crate::crowd::Formation>().is_some());
        let light = (part as &dyn std::any::Any).downcast_ref::<Light>();
        let previous = (check_pose || light.is_some()).then(|| self.stage.entities[row].parts.get(T::NAME).unwrap().clone());
        let moved = self.stage.set_part(row, T::NAME, &fields)?;
        let mut costs: BTreeSet<Cost> = self.reg.part_kind(T::NAME).map(|kind| kind.cost).into_iter().collect();
        let mut starts = false;
        let mut lights_only = light.is_some() || T::NAME == Transform::NAME;
        if T::NAME == Transform::NAME {
            for &at in &moved {
                let parts = &self.stage.entities[at].parts;
                for (name, _) in parts.iter() {
                    let Some(kind) = self.reg.part_kind(name) else { continue };
                    costs.insert(kind.cost);
                    if name != Light::NAME && matches!(kind.cost, Cost::Effects | Cost::CloudBake) {
                        lights_only = false;
                    }
                }
                starts |= parts.get(Spawn::NAME).is_some();
            }
        }
        let effects = costs.contains(&Cost::Effects) || costs.contains(&Cost::CloudBake);
        let changes = (|| -> Result<_> {
            if check_pose && costs.contains(&Cost::Formation) {
                for &at in &moved {
                    let record = &self.stage.entities[at];
                    if self.stage.in_use[at] && record.parts.get(crate::crowd::Formation::NAME).is_some() {
                        crate::crowd::validate_pose(self.stage.placed[at])
                            .with_context(|| format!("formation {}", record.id))?;
                    }
                }
            }
            // Check every affected lamp before publishing geometry or a
            // simulation update. A finite local offset can overflow after
            // parent composition, even on a branch with no visible models.
            let mut lamps = Vec::new();
            if effects && (light.is_some() || T::NAME == Transform::NAME) {
                for &at in &moved {
                    let r = &self.stage.entities[at];
                    if r.parts.get(Light::NAME).is_none() { continue; }
                    let id = self.stage.id(at);
                    let current = light.is_none().then(|| self.typed::<Light>(id)).flatten();
                    let Some(lamp) = light.or(current.as_deref()) else { continue };
                    let value = self.stage.in_use[at].then(|| lamp.checked_at(self.stage.placed[at].at, &r.id.0)).transpose()?;
                    lamps.push((id, value));
                }
            }
            let audio = costs.contains(&Cost::Audio).then(|| crate::audio::sources(&self.stage)).transpose()?;
            let plan = if moves_hand { self.plan_moved(&moved)? } else { None };
            if check_pose && self.session_state.active() && costs.contains(&Cost::Sim) {
                self.session_state.sync(&self.stage)?;
            }
            Ok((plan, audio, lamps))
        })();
        let lamps = match changes {
            Ok((plan, audio, lamps)) => {
                if let Some(plan) = plan { self.publish_placements(plan); }
                if let Some(sources) = audio { self.set_audio(sources); }
                lamps
            }
            Err(error) => {
                *self.stage.entities[row].parts.entry(T::NAME) = previous.expect("checked component");
                self.stage.set_part(row, T::NAME, &Fields::default())?;
                return Err(error);
            }
        };
        for &at in &moved {
            let Some(e) = self.entities.by_id(self.stage.ids[at]) else { continue };
            if at == row { self.entities.insert(e, part.clone()); }
            if T::NAME == Transform::NAME {
                let placed: WorldTransform = self.stage.placed[at];
                self.entities.insert(e, placed);
            }
        }
        if effects {
            if lights_only && !lamps.is_empty() { self.move_lights(lamps); }
            else { self.remake_effects()?; }
        }
        if T::NAME == View::NAME {
            self.update_spawn_lens(row)?;
        } else if [Sun::NAME, Air::NAME].contains(&T::NAME) || starts {
            self.remake_lights()?;
        }
        self.touched.extend(costs);
        self.refresh_spatial(moved);
        self.inspection_revision = self.inspection_revision.wrapping_add(1);
        Ok(())
    }
}
