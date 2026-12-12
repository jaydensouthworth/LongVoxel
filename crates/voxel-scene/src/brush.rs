//! Authored brush strokes and their inverses, using the live streaming source.
use crate::{Change, Cost, Scene};
use anyhow::{ensure, Context, Result};
use std::path::PathBuf;
use voxel_engine::edit::{EditPatch, Edited};
use voxel_engine::place::VoxelBox;

/// Exact contents of a brush before a stroke. Names survive palette changes,
/// and the store identity prevents applying the inverse to a different layer.
#[derive(Clone, Debug, PartialEq)]
pub struct VoxelRestore {
    edge: crate::change::revision::Edge,
    layer: String,
    store: PathBuf,
    patch: EditPatch,
    materials: Vec<(u8, String)>,
}

impl Change {
    pub(crate) fn has_brush(&self) -> bool {
        match self {
            Self::Voxels { .. } | Self::Paste { .. } | Self::RestoreVoxels(_) => true,
            Self::Group(children) => children.iter().any(Self::has_brush),
            _ => false,
        }
    }
}

impl Scene {
    pub(crate) fn apply_brush(&mut self, change: Change) -> Result<Change> {
        let (name, shape) = match &change {
            Change::Voxels { layer, brush, .. } => (layer.clone(), *brush),
            Change::Paste { layer, lo, stamp, .. } => (layer.clone(), stamp.bounds(*lo)),
            Change::RestoreVoxels(saved) => (saved.layer.clone(), saved.patch.brush()),
            _ => unreachable!(),
        };
        shape.validate()?;
        let source = self.edit_layer(&name)?;
        let path = self
            .edit_store_path(&name)
            .expect("layer was resolved")
            .to_owned();
        let edge = match &change {
            Change::RestoreVoxels(saved) => saved.edge,
            _ => Default::default(),
        };
        // Read the starting revision under the source write lock, before
        // Edited::edit publishes the next one. Never swallow a racing edit.
        let (mut patch, previous) = match change {
            Change::Voxels { material, .. } => {
                let mat = self
                    .materials()
                    .id(&material)
                    .with_context(|| format!("unknown brush material {material:?}"))?;
                source.edit(|l| {
                    let was = l.capture(shape)?;
                    l.fill(shape, mat);
                    Ok::<_, anyhow::Error>((was, source.revision()))
                })?
            }
            Change::Paste { lo, stamp, include_air, .. } => {
                ensure!(include_air || stamp.occupied() != 0, "No solid voxels in this stamp");
                let model = stamp.model(self)?;
                source.edit(|l| {
                    let was = l.paste(lo, stamp.size(), model.voxels(), include_air)?;
                    Ok::<_, anyhow::Error>((was, source.revision()))
                })?
            }
            Change::RestoreVoxels(mut saved) => {
                ensure!(
                    saved.store == path,
                    "voxel undo belongs to a different edit store"
                );
                let mut mapping = [0u8; 256];
                for (old, name) in saved.materials {
                    mapping[usize::from(old)] = self.materials().id(&name).with_context(|| {
                        format!("material {name:?} used in voxel undo is missing")
                    })?;
                }
                for mat in saved.patch.materials_mut() {
                    *mat = mapping[usize::from(*mat)];
                }
                source.edit(|l| l.try_restore(&saved.patch).map(|p| (p, source.revision())))?
            }
            _ => unreachable!(),
        };
        let edge = self.stores.iter_mut().find(|slot| slot.name == name)
            .expect("layer was resolved").brushed(previous, edge);
        let mut used = [false; 256];
        for mat in patch.materials_mut() {
            used[usize::from(*mat)] = true;
        }
        let materials = used
            .into_iter()
            .enumerate()
            .filter(|(_, used)| *used)
            .map(|(id, _)| (id as u8, self.materials().name(id as u8).to_owned()))
            .collect();
        let (lo, hi) = shape.bounds();
        let (lo, hi) = Edited::reach(lo, hi);
        self.voxels_changed(lo, hi);
        self.placement_boxes.push(VoxelBox { lo, hi });
        self.touched.insert(Cost::Boxes);
        Ok(Change::RestoreVoxels(VoxelRestore {
            edge,
            layer: name,
            store: path,
            patch,
            materials,
        }))
    }

    /// Compose adjacent entity and definition rows together, as for a row-only
    /// group. A voxel operation sees the rows composed up to that point. The
    /// inverse runs in reverse so even a newly defined edit layer still exists
    /// when its strokes are undone.
    pub(crate) fn apply_brush_group(&mut self, items: Vec<Change>) -> Result<Change> {
        ensure!(!self.playing(), "authored brushes require edit mode");
        let mut steps = Vec::new();
        let mut rows = Vec::new();
        for item in items {
            if item.has_brush() || matches!(item, Change::Restore(_)) {
                if !rows.is_empty() {
                    steps.push(Change::Group(std::mem::take(&mut rows)));
                }
                steps.push(item);
            } else {
                rows.push(item);
            }
        }
        if !rows.is_empty() {
            steps.push(Change::Group(rows));
        }
        let dirty = self.stack.dirty();
        let touched = self.touched.clone();
        let queued = self.placement_boxes.len();
        let mut inverses = Vec::with_capacity(steps.len());
        for step in steps {
            match self.apply(step) {
                Ok(inverse) => inverses.push(inverse),
                Err(error) => {
                    for inverse in inverses.into_iter().rev() {
                        self.apply(inverse)
                            .with_context(|| format!("rolling back brush group after {error:#}"))?;
                    }
                    for i in 0..self.stack.layers().len() {
                        self.stack.set_dirty(i, dirty.contains(&i));
                    }
                    self.touched = touched;
                    self.placement_boxes.truncate(queued);
                    return Err(error);
                }
            }
        }
        inverses.reverse();
        Ok(Change::Group(inverses))
    }
}
