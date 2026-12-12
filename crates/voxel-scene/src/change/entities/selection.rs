//! Hierarchy-aware batch commands shared by tools and game code.
use super::*;
use glam::{DQuat, DVec3};
use std::collections::HashSet;

/// Apply uniform scale and rotation around a common world pivot, then
/// translate in world metres. Keep the rotation double precision until
/// each root position has been computed, even for a planet-sized group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionTransform {
    pub pivot: DVec3,
    pub translation: DVec3,
    pub rotation: DQuat,
    pub scale: f64,
}

impl Default for SelectionTransform {
    fn default() -> Self {
        Self {
            pivot: DVec3::ZERO,
            translation: DVec3::ZERO,
            rotation: DQuat::IDENTITY,
            scale: 1.,
        }
    }
}

impl SelectionTransform {
    fn checked(mut self) -> Result<Self> {
        ensure!(
            self.pivot.is_finite() && self.translation.is_finite(),
            "the pivot and translation must be finite"
        );
        ensure!(
            self.scale > 0. && self.scale.is_finite(),
            "expected a positive finite group scale"
        );
        ensure!(
            self.rotation.is_finite()
                && self.rotation.length_squared() > 0.
                && self.rotation.length_squared().is_finite(),
            "expected a nonzero finite group rotation"
        );
        self.rotation = self.rotation.normalize();
        if self.rotation == -DQuat::IDENTITY {
            self.rotation = DQuat::IDENTITY;
        }
        Ok(self)
    }
}

impl Scene {
    // Preserve selection order. Remember the answer along each parent
    // chain so even a deep hierarchy with many selected leaves is linear.
    fn root_rows(&self, ids: &[Id]) -> Result<Vec<usize>> {
        let mut selected = HashSet::with_capacity(ids.len());
        let mut rows = Vec::with_capacity(ids.len());
        for &id in ids {
            let row = self
                .row_of(id)
                .with_context(|| format!("selected entity {id:?} no longer exists"))?;
            if selected.insert(row) {
                rows.push(row);
            }
        }
        if rows.len() <= 1 {
            return Ok(rows);
        }
        let mut covered = HashMap::new();
        let mut path = vec![];
        rows.retain(|&row| {
            let mut parent = self.stage.parents[row];
            let mut nested = false;
            while let Some(i) = parent {
                if selected.contains(&i) {
                    nested = true;
                    break;
                }
                if let Some(&answer) = covered.get(&i) {
                    nested = answer;
                    break;
                }
                path.push(i);
                parent = self.stage.parents[i];
            }
            for i in path.drain(..) {
                covered.insert(i, nested);
            }
            !nested
        });
        Ok(rows)
    }

    /// Drop duplicates and descendants of selected ancestors, preserving
    /// the order of the remaining roots. Reject stale IDs as a group.
    pub fn selection_roots(&self, ids: &[Id]) -> Result<Vec<Id>> {
        Ok(self
            .root_rows(ids)?
            .into_iter()
            .map(|i| self.stage.id(i))
            .collect())
    }

    /// One undoable edit for a group. Only selected roots receive new
    /// local fields. Descendants follow through the usual transform chain.
    pub fn transform_selection(&self, ids: &[Id], delta: SelectionTransform) -> Result<Change> {
        let delta = delta.checked()?;
        let mut edits = vec![];
        for row in self.root_rows(ids)? {
            let previous = self.stage.placed(row);
            let frame = self.stage.parents[row]
                .map(|p| self.stage.placed(p))
                .unwrap_or_default();
            let original = self
                .typed::<Transform>(self.stage.id(row))
                .map(|p| p.clone())
                .unwrap_or_default();
            let mut next = original.clone();
            let old = DVec3::from(previous.at);
            let mut moved = old;
            if delta.rotation != DQuat::IDENTITY || delta.scale != 1. {
                moved = delta.pivot + delta.rotation * ((old - delta.pivot) * delta.scale);
            }
            moved += delta.translation;
            if moved != old {
                next.at = frame.local_position(moved.into())?;
            }
            if delta.rotation != DQuat::IDENTITY {
                let turned = (delta.rotation * previous.rot.as_dquat()).as_quat();
                next.rot = frame.local_rotation(turned)?;
            }
            if delta.scale != 1. {
                next.scale = (f64::from(original.scale) * delta.scale) as f32;
                ensure!(
                    next.scale.is_finite()
                        && (next.scale != 0. || original.scale == 0.)
                        && (frame.scale * next.scale).is_finite(),
                    "group scale is outside the transform range"
                );
            }
            if next != original {
                self.append_transform(&mut edits, row, &next)?;
            }
        }
        if edits.len() == 1 {
            Ok(edits.pop().unwrap())
        } else {
            Ok(Change::Group(edits))
        }
    }

    /// Copy whole branches, remapping references across all the selected
    /// branches in the same pass. Returns the new root IDs in selection order.
    pub fn duplicate_selection(&self, ids: &[Id]) -> Result<(Change, Vec<Id>)> {
        let roots = self.root_rows(ids)?;
        let mut rows = roots.clone();
        let mut next = 0;
        while next < rows.len() {
            rows.extend_from_slice(self.stage.child_rows(Some(rows[next])));
            next += 1;
        }
        self.duplicate_rows(rows, &roots)
    }

    /// Delete local branches or disable inherited ones in one transaction.
    pub fn delete_selection(&self, ids: &[Id]) -> Result<Change> {
        let mut edits = Vec::new();
        let mut hidden = Vec::new();
        for row in self.root_rows(ids)? {
            let edit = self.delete_branch(self.stage.id(row))?;
            match edit {
                Change::Group(items) => edits.extend(items),
                _ => hidden.push((row, edit)),
            }
        }
        if !hidden.is_empty() {
            // A member reparented outside its source instance still
            // disappears with that instance. Do not leave a stale override.
            let removed: HashSet<_> = edits
                .iter()
                .filter_map(|edit| match edit {
                    Change::Remove(id) => Some(id),
                    _ => None,
                })
                .collect();
            hidden.retain(|(row, _)| {
                self.stage
                    .template_member(*row)
                    .is_none_or(|m| !removed.contains(&m.instance))
            });
            edits.extend(hidden.into_iter().map(|(_, edit)| edit));
        }
        if edits.len() == 1 {
            Ok(edits.pop().unwrap())
        } else {
            Ok(Change::Group(edits))
        }
    }
}
