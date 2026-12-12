use crate::stack::templates::remap_parts;
use crate::{kinds::Transform, Change, Fields, Id, IdText, Part, Scene, Target, WorldTransform};
use anyhow::{ensure, Context, Result};

mod linked;
mod selection;
pub use selection::SelectionTransform;
mod templates;
pub use templates::{OverrideKey, TemplateChange, TemplateDiff};
use std::collections::HashMap;

/// Which coordinate frame to preserve when moving a branch in the hierarchy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReparentMode {
    /// Keep the same offset, orientation and scale relative to the new parent.
    KeepLocal,
    /// Recalculate local coordinates so the branch remains in place.
    KeepWorld,
}

impl Scene {
    /// Prepare one undoable hierarchy edit for the current scene. Passing
    /// `None` as the parent detaches the branch to the root. As for other
    /// prepared edits, apply it before changing the scene again.
    pub fn reparent_branch(
        &self,
        id: Id,
        parent: Option<Id>,
        mode: ReparentMode,
    ) -> Result<Change> {
        let row = self
            .row_of(id)
            .context("selected entity no longer exists")?;
        let record = &self.stage.entities[row];
        let parent = parent
            .map(|id| self.row_of(id).context("parent no longer exists"))
            .transpose()?;
        self.stage.check_parent(row, parent)?;
        ensure!(
            self.stage.parents[row] != parent,
            "{} already has that parent",
            record.id
        );
        let frame = parent.map(|p| self.stage.placed(p)).unwrap_or_default();
        let target = parent.map(|r| self.stage.entities[r].id.clone());
        self.reparent_in_frame(row, target, frame, mode)
    }

    // The target can be a group created in the same transaction. The caller
    // checks cycles before entering here or supplies a fresh parent ID.
    fn reparent_in_frame(
        &self,
        row: usize,
        parent: Option<IdText>,
        frame: WorldTransform,
        mode: ReparentMode,
    ) -> Result<Change> {
        let record = &self.stage.entities[row];
        let layer = self.stack.target();
        let origin = self.stage.defining_row(row).0;
        ensure!(
            layer >= origin,
            "select the defining layer or a stronger one to reparent {}",
            record.id
        );
        let first = if layer == origin && self.stage.template_member(row).is_none() {
            layer
        } else {
            layer + 1
        };
        let above = || {
            self.stack.layers()[first..]
                .iter()
                .filter_map(|l| l.over.entities.get(&record.id.0))
        };
        ensure!(
            !above().any(|o| o.parent.is_some()),
            "another layer overrides the parent of {}",
            record.id
        );
        let change = Change::Reparent {
            id: record.id.clone(),
            parent,
        };
        if mode == ReparentMode::KeepLocal {
            return Ok(change);
        }

        let world = self.stage.placed(row);
        let local = self.stage.part::<Transform>(record)?;
        let original = local.clone().unwrap_or_default();
        let unadjusted = WorldTransform::of(Some(&frame), &original);
        if unadjusted == world {
            return Ok(change);
        }
        let mut next = frame.to_local(world)?;
        // Preserve original angles, units and any future edits in a weaker
        // layer for fields that do not need compensation.
        if unadjusted.at == world.at {
            next.at = original.at;
        }
        if unadjusted.rot == world.rot || unadjusted.rot == -world.rot {
            next.rot = original.rot;
        }
        if unadjusted.scale == world.scale {
            next.scale = original.scale;
        }
        let mut changes = vec![change];
        self.append_transform(&mut changes, row, &next)?;
        Ok(Change::Group(changes))
    }

    fn append_transform(
        &self,
        changes: &mut Vec<Change>,
        row: usize,
        next: &Transform,
    ) -> Result<()> {
        let layer = self.stack.target();
        let origin = self.stage.defining_row(row).0;
        let record = &self.stage.entities[row];
        ensure!(layer >= origin, "a stronger layer defines {}", record.id);
        let first = if layer == origin && self.stage.template_member(row).is_none() {
            layer
        } else {
            layer + 1
        };
        let mut above = self.stack.layers()[first..]
            .iter()
            .filter_map(|l| l.over.entities.get(&record.id.0));
        let kind = Transform::NAME;
        let target = Target::Entity(record.id.clone());
        let local = self.typed::<Transform>(self.stage.id(row));
        let live = self
            .stack
            .live
            .over
            .entities
            .get(&record.id.0)
            .and_then(|o| o.parts.get(kind));
        // Serialize just the changed fields. A typical translation does
        // not need a RON round trip for the rotation or scale.
        let whole = local.is_none() || live.is_some();
        let fields = if let Some(original) = local.as_deref().filter(|_| !whole) {
            use crate::file::authored_field;
            let mut fields = Fields::default();
            if next.at != original.at {
                fields.set("at", authored_field(&next.at)?);
            }
            if next.rot != original.rot {
                fields.set("rot", authored_field(&next.rot)?);
            }
            if next.scale != original.scale {
                fields.set("scale", authored_field(&next.scale)?);
            }
            fields
        } else {
            Fields::of(next)?
        };
        ensure!(
            !self.stack.overrides_pose(&self.stage, row, &fields)
                && !above.any(|o| o.without.iter().any(|k| k == kind)
                    || o.parts
                        .get(kind)
                        .is_some_and(|p| p.0.iter().any(|(f, _)| fields.get(f).is_some()))),
            "a stronger override controls the local transform of {}",
            record.id
        );
        if whole {
            changes.push(Change::SetPart {
                target,
                kind: kind.into(),
                fields: Some(fields),
            });
        } else {
            for (field, value) in fields.0 {
                changes.push(Change::Set {
                    target: target.clone(),
                    kind: kind.into(),
                    field,
                    value: Some(value),
                });
            }
        }
        Ok(())
    }

    // Parent before child, independent of source-file row order or scene depth.
    fn branch_rows(&self, root: Id) -> Result<Vec<usize>> {
        let text = self
            .id_text(root)
            .context("selected entity no longer exists")?;
        let root = self
            .stage
            .row(&text.0)
            .context("selected entity has no stage row")?;
        let mut rows = vec![root];
        let mut next = 0;
        while next < rows.len() {
            rows.extend_from_slice(self.stage.child_rows(Some(rows[next])));
            next += 1;
        }
        Ok(rows)
    }

    /// A sibling copy of the composed branch in the active authoring layer.
    /// The returned ID selects the new root once the transaction succeeds.
    pub fn duplicate_branch(&self, root: Id) -> Result<(Change, Id)> {
        let (change, copies) = self.duplicate_selection(&[root])?;
        Ok((change, copies[0]))
    }

    fn duplicate_rows(&self, rows: Vec<usize>, roots: &[usize]) -> Result<(Change, Vec<Id>)> {
        let entities = self.stage.entities();
        if rows.iter().any(|&row| entities[row].from.is_some()) {
            return self.duplicate_instances(rows, roots);
        }
        let ids: HashMap<_, _> = rows
            .iter()
            .map(|&row| (entities[row].id.clone(), IdText::mint()))
            .collect();
        let copies = roots
            .iter()
            .map(|&row| ids[&entities[row].id].id())
            .collect::<Result<Vec<_>>>()?;
        let mut changes = Vec::with_capacity(rows.len());
        for (at, row) in rows.into_iter().enumerate() {
            let mut copy = entities[row].clone();
            if copy.name.is_empty() {
                copy.name.clone_from(&copy.id.0);
            }
            if at < roots.len() {
                copy.name.push_str(" copy");
            }
            copy.id = ids[&copy.id].clone();
            if let Some(parent) = copy.parent.as_ref().and_then(|p| ids.get(p)) {
                copy.parent = Some(parent.clone());
            }
            remap_parts(&mut copy, self.registry(), &ids)?;
            changes.push(Change::Add(copy));
        }
        Ok((Change::Group(changes), copies))
    }

    /// Remove a locally authored branch. An inherited row needs its parent
    /// to remain addressable, so a mixed or inherited branch is switched
    /// off at the root; composition makes its descendants inactive as well.
    pub fn delete_branch(&self, root: Id) -> Result<Change> {
        let mut rows = self.branch_rows(root)?;
        // A locally owned instance releases its generated members when
        // its root is removed. A member on its own is inherited and can
        // be hidden without changing the template.
        let selected_member = self.stage.template_member(rows[0]).is_some();
        if !selected_member
            && rows
                .iter()
                .any(|&r| self.stage.entities()[r].from.is_some())
        {
            let owned: std::collections::HashSet<_> = rows
                .iter()
                .filter_map(|&r| {
                    let record = &self.stage.entities()[r];
                    (record.from.is_some() && self.stage.template_member(r).is_none())
                        .then_some(&record.id)
                })
                .collect();
            rows.retain(|&r| {
                self.stage
                    .template_member(r)
                    .is_none_or(|m| !owned.contains(&m.instance))
            });
        }
        let target = self.stack.target();
        let record = &self.stage.entities()[rows[0]];
        ensure!(
            self.stage.defining_row(rows[0]).0 <= target,
            "select a layer at least as strong as the one that defines {}",
            record.id
        );
        if selected_member
            || rows.iter().any(|&row| {
                self.stage.defining_row(row).0 != target
                    || self.stage.template_member(row).is_some()
            })
        {
            ensure!(!record.off, "{} is already inactive", record.id);
            ensure!(
                !self.stack.layers()[target + 1..].iter().any(|l| l
                    .over
                    .entities
                    .get(&record.id.0)
                    .is_some_and(|o| o.off == Some(false))),
                "a stronger layer explicitly enables {}; select that layer to delete the branch",
                record.id
            );
            return Ok(Change::SetOff {
                target: Target::Entity(record.id.clone()),
                off: true,
            });
        }
        Ok(Change::Group(
            rows.into_iter()
                .rev()
                .map(|row| Change::Remove(self.stage.entities()[row].id.clone()))
                .collect(),
        ))
    }
}
