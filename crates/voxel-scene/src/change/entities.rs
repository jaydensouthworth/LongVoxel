use crate::{Change, Id, IdText, RefTo, Scene, Target};
use anyhow::{ensure, Context, Result};
use std::collections::HashMap;

impl Scene {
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
        let rows = self.branch_rows(root)?;
        let entities = self.stage.entities();
        let ids: HashMap<_, _> = rows
            .iter()
            .map(|&row| (entities[row].id.clone(), IdText::mint()))
            .collect();
        let new_root = ids[&entities[rows[0]].id].id()?;
        let mut changes = Vec::with_capacity(rows.len());
        for row in rows {
            let mut copy = entities[row].clone();
            if copy.name.is_empty() {
                copy.name.clone_from(&copy.id.0);
            }
            if self.stage.id(row) == root {
                copy.name.push_str(" copy");
            }
            copy.id = ids[&copy.id].clone();
            if let Some(parent) = copy.parent.as_ref().and_then(|p| ids.get(p)) {
                copy.parent = Some(parent.clone());
            }
            for (name, fields) in &mut copy.parts.0 {
                let Some(kind) = self.registry().part_kind(name) else {
                    continue;
                };
                if let Some(remap) = kind.remap_entities {
                    remap(fields, &ids)?;
                } else if let Some(refs) = kind.refs {
                    let mut internal = false;
                    refs(fields, &mut |r| {
                        if let RefTo::Entity(id) = r {
                            internal |= ids.contains_key(&IdText(id.to_owned()));
                        }
                    });
                    ensure!(!internal, "{name} needs an entity reference remapping function to duplicate this branch");
                }
            }
            changes.push(Change::Add(copy));
        }
        Ok((Change::Group(changes), new_root))
    }

    /// Remove a locally authored branch. An inherited row needs its parent
    /// to remain addressable, so a mixed or inherited branch is switched
    /// off at the root; composition makes its descendants inactive as well.
    pub fn delete_branch(&self, root: Id) -> Result<Change> {
        let rows = self.branch_rows(root)?;
        let target = self.stack.target();
        let record = &self.stage.entities()[rows[0]];
        ensure!(
            self.stage.defining_row(rows[0]).0 <= target,
            "select a layer at least as strong as the one that defines {}",
            record.id
        );
        if rows
            .iter()
            .any(|&row| self.stage.defining_row(row).0 != target)
        {
            ensure!(!record.off, "{} is already inactive", record.id);
            ensure!(
                !self.stack.layers()[target + 1..].iter().any(|l|
                    l.over.entities.get(&record.id.0).is_some_and(|o| o.off == Some(false))),
                "a stronger layer explicitly enables {}; select that layer to delete the branch", record.id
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
