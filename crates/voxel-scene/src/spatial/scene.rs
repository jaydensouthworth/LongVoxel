use super::{Bounds, SpatialIndex};
use crate::{
    animation::Animated,
    crowd::Formation,
    effects::Emitter,
    kinds::{Placed, Spawn, Transform, View},
    mesh::MeshActor,
    Home, Part, Scene,
};
use anyhow::Result;

impl Scene {
    /// Active, authored entities in absolute metres. Construction is lazy
    /// and may load placed models. Ordinary edits update just the affected
    /// leaves. Recomposition discards the cache, which is never serialized.
    ///
    /// A placed model uses its occupied voxel grid. Other components may
    /// contribute bounds through their registry entry. A transform, view,
    /// spawn, emitter, actor or simulation entity without bounds contributes
    /// its origin. Use a separate index for moving and posed runtime objects.
    pub fn spatial(&self) -> Result<&SpatialIndex> {
        if self.spatial.get().is_none() {
            let mut objects = Vec::new();
            for row in 0..self.stage.entities().len() {
                if let Some(bounds) = self.spatial_bounds(row)? {
                    objects.push((self.stage.id(row), bounds));
                }
            }
            let _ = self.spatial.set(SpatialIndex::build(objects)?);
        }
        Ok(self.spatial.get().expect("spatial index initialized"))
    }

    fn spatial_bounds(&self, row: usize) -> Result<Option<Bounds>> {
        if !self.stage.in_use(row) {
            return Ok(None);
        }
        let record = &self.stage.entities()[row];
        let parts = &record.parts;
        let mut bounds = self.component_bounds(row);
        if parts.get(Placed::NAME).is_some() {
            if let Some(b) = self.placed_bounds(self.stage.id(row))? {
                bounds = Some(bounds.map_or(b, |other| other.with(b)));
            }
        }
        if bounds.is_none()
            && parts.iter().any(|(name, _)| {
                matches!(
                    name,
                    Transform::NAME
                        | Spawn::NAME
                        | View::NAME
                        | Emitter::NAME
                        | Animated::NAME
                        | Formation::NAME
                        | MeshActor::NAME
                ) || self
                    .reg
                    .part_kind(name)
                    .is_some_and(|k| k.home == Home::Sim)
            })
        {
            let p = self.stage.placed(row).at;
            bounds = Some(Bounds { lo: p, hi: p });
        }
        Ok(bounds)
    }

    pub(crate) fn refresh_spatial(&mut self, rows: impl IntoIterator<Item = usize>) {
        let Some(mut index) = self.spatial.take() else {
            return;
        };
        for row in rows {
            let id = self.stage.id(row);
            // Keep a failed cache refresh out of the edit transaction.
            // The next query rebuilds, surfacing any asset or bounds error.
            match self.spatial_bounds(row) {
                Ok(Some(bounds)) => {
                    if index.set(id, bounds).is_err() {
                        return;
                    }
                }
                Ok(None) => {
                    index.remove(id);
                }
                Err(_) => return,
            }
        }
        let _ = self.spatial.set(index);
    }
}
