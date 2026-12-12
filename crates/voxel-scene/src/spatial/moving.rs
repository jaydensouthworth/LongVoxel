//! Frame updates for a changing population of game objects.
use super::{valid, Bounds, Id, SpatialIndex};
use crate::{animation::Piece, mesh::Poses};
use anyhow::{ensure, Result};
use std::collections::HashMap;

/// Index objects from the current frame independently of authored rows.
/// Omitted entities disappear. Multiple parts of one object contribute
/// a single bounding box. Reuse the same instance between frames.
#[derive(Default)]
pub struct MovingIndex {
    active: SpatialIndex,
    previous: Vec<Id>,
    next: HashMap<Id, Bounds>,
}

impl MovingIndex {
    pub fn spatial(&self) -> &SpatialIndex {
        &self.active
    }

    /// Update from posed voxel rigs and skinned triangle actors. Their
    /// transforms may have diverged from the original scene in play mode.
    pub fn update_actors(&mut self, pieces: &[Piece], meshes: &Poses) -> Result<&SpatialIndex> {
        self.update(
            pieces
                .iter()
                .map(|p| (p.entity, p.bounds))
                .chain(meshes.actor_bounds()),
        )
    }

    /// Submit all the boxes in this frame of a moving population. Validate
    /// the whole frame before changing the index. Invalid submissions leave
    /// the previous frame queryable.
    pub fn update(
        &mut self,
        objects: impl IntoIterator<Item = (Id, Bounds)>,
    ) -> Result<&SpatialIndex> {
        self.next.clear();
        for (id, bounds) in objects {
            ensure!(valid(bounds), "invalid moving bounds for {id:?}");
            self.next
                .entry(id)
                .and_modify(|old| *old = old.with(bounds))
                .or_insert(bounds);
        }
        for id in self.previous.drain(..) {
            if !self.next.contains_key(&id) {
                self.active.remove(id);
            }
        }
        self.previous.extend(self.next.keys().copied());
        if self.active.nodes.is_empty() {
            self.active = SpatialIndex::build(self.next.drain().collect())?;
        } else {
            for (id, bounds) in self.next.drain() {
                self.active.set(id, bounds)?;
            }
        }
        Ok(&self.active)
    }
}
