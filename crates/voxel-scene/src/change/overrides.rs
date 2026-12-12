//! Revert only the selected layer's contributions to composed entities.
use super::{Change, Restore, Slot};
use crate::{Id, Scene};
use anyhow::{ensure, Context, Result};
use std::collections::HashSet;

impl Scene {
    /// Remove sparse overrides in the current file, including names,
    /// parents, disabled states, fields, and component additions/removals.
    /// Never delete definitions, authored children or adjacent template
    /// members. Apply before the next edit. A single inverse restores the
    /// exact records in their previous order.
    pub fn reset_entity_overrides(&self, ids: &[Id]) -> Result<Change> {
        let layer = self.stack.target();
        self.stack.writable(layer)?;
        let overrides = &self.stack.layers()[layer].over.entities;
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for &id in ids {
            if !seen.insert(id) {
                continue;
            }
            let row = self
                .row_of(id)
                .context("Selected entity no longer exists")?;
            let name = &self.stage.entities()[row].id.0;
            if overrides.get(name).is_some() {
                rows.push((Slot::Over(name.clone()), None));
            }
        }
        ensure!(
            !rows.is_empty(),
            "No overrides on the selected entities in this layer"
        );
        Ok(Change::Restore(Restore {
            edge: Default::default(),
            session: self.stack.session_id(),
            layer,
            rows,
            component: None,
        }))
    }
}

impl Scene {
    // Composition visits layers in order. Changing an entity introduced
    // later used to create a permanently dropped override. Check before
    // either indexed update or full composition, also for nested groups.
    // Rows created in the same transaction are checked by the composer.
    pub(super) fn check_override_order(&self, change: &Change, layer: usize) -> Result<()> {
        use super::Target;
        use crate::{IdText, Role};
        let entity = |id: &IdText| -> Result<()> {
            if let Some(i) = self.stage.row(&id.0) {
                let origin = self.stage.defining_layer(i);
                ensure!(
                    origin <= layer,
                    "Entity {id} is defined above the active file. Choose layer {} or higher",
                    origin + 1
                );
            }
            Ok(())
        };
        let parent = |id: &Option<IdText>| -> Result<()> {
            // Standalone scenes must open without their dependants.
            // A layer fragment may intentionally attach to its host.
            if let Some(id) = id {
                if self.stack.layers()[layer].role == Role::Scene {
                    entity(id)?;
                }
            }
            Ok(())
        };
        match change {
            Change::Group(items) => {
                for item in items {
                    self.check_override_order(item, layer)?;
                }
            }
            Change::Set { target, .. }
            | Change::SetPart { target, .. }
            | Change::SetOff { target, .. } => match target {
                Target::Entity(id) => entity(id)?,
                Target::Def(kind, name) => {
                    if let Some(origin) = self.stage.definition_layer(kind, name) {
                        ensure!(origin<=layer,
                            "Definition {kind} {name} is above the active file. Choose layer {} or higher",origin+1);
                    }
                }
            },
            Change::Add(record) | Change::AddInstance { record, .. } => parent(&record.parent)?,
            Change::Rename { id, .. } => entity(id)?,
            Change::Reparent { id, parent: next } => {
                entity(id)?;
                parent(next)?;
            }
            _ => {}
        }
        Ok(())
    }
}
