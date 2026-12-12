//! Preparing CPU-readable voxel models for editors and gameplay workers.
//! One baker shares the immutable material table and model makers for a
//! definition revision. Selecting a model only copies its source record.
use super::AssetScan;
use crate::{kinds::ModelRef, Build, Overrides, Registry, Scene};
use anyhow::{ensure, Context, Result};
use std::{any::Any, sync::Arc};
use voxel_engine::{material::MaterialRegistry, place::VoxelModel};

pub struct ModelBaker {
    revision: (u64, u64),
    registry: Registry,
    materials: MaterialRegistry,
    content: Vec<Arc<dyn Any + Send + Sync>>,
    block: i64,
    anchor: Option<[f64; 3]>,
}

pub struct ModelSource {
    revision: (u64, u64),
    source: ModelRef,
    member: Option<String>,
}

impl Scene {
    /// Capture a shared environment for many model jobs without cloning
    /// entity data, the voxel world or the full definition tables.
    pub fn model_baker(&self) -> ModelBaker {
        let build = self.build();
        ModelBaker {
            revision: (self.definitions_revision(), self.materials_version()),
            registry: self.registry().clone(),
            materials: build.materials.clone(),
            content: build.content.to_vec(),
            block: build.block,
            anchor: build.anchor,
        }
    }

    /// Resolve an exact authored name or generated set member. File paths
    /// follow the layer that actually wrote the source field.
    pub fn plan_model_preview(&self, name: &str) -> Result<ModelSource> {
        let (source, member) = crate::hand::model_member(self.stage(), name)?;
        Ok(ModelSource {
            revision: (self.definitions_revision(), self.materials_version()),
            source,
            member: member.map(str::to_owned),
        })
    }
}

impl ModelBaker {
    pub fn materials(&self) -> &MaterialRegistry {
        &self.materials
    }
    pub fn block(&self) -> i64 {
        self.block
    }

    /// For a set, preview the first member unless one was explicitly named.
    /// Limit the dense voxel count before decoding or allocating the bake.
    /// Use Scene::bake_model when a set without a member must be rejected.
    pub fn preview(&self, model: ModelSource, max_voxels: usize) -> Result<VoxelModel> {
        ensure!(
            self.revision == model.revision,
            "Model source and palette belong to different scene revisions"
        );
        let build = Build {
            materials: &self.materials,
            block: self.block,
            anchor: self.anchor,
            content: &self.content,
        };
        if let ModelRef::File(path) = model.source {
            ensure!(
                model.member.is_none(),
                "File-based models do not have members"
            );
            let file = std::fs::File::open(&path)
                .with_context(|| format!("opening model {}", path.display()))?;
            return VoxelModel::read_lvm(file, &self.materials, max_voxels)?.with_block(self.block);
        }
        let mut models = model.source.resolve(&self.registry, &build)?;
        let index = match &model.member {
            Some(key) => models
                .iter()
                .position(|(name, _)| name == key)
                .with_context(|| format!("Unknown model member {key:?}"))?,
            None => {
                ensure!(!models.is_empty(), "Empty model set");
                0
            }
        };
        let prefab = models.swap_remove(index).1;
        let grid = VoxelModel::prefab_grid(prefab.as_ref(), self.block)?;
        let volume = grid
            .size
            .into_iter()
            .try_fold(1usize, |n, d| n.checked_mul(d as usize));
        ensure!(
            volume.is_some_and(|v| v <= max_voxels),
            "Model exceeds the preview budget"
        );
        VoxelModel::bake(prefab.as_ref(), self.block)
    }
}

impl AssetScan {
    /// Open the snapshot as a private CPU scene for tools that need the
    /// complete composed document (for example rig or prefab previews).
    /// Unsaved authored fields are included. No voxel trees or GPU objects
    /// are built. Brushes and runtime simulation stay in the live document.
    pub fn preview_scene(self) -> Result<Scene> {
        let over = Overrides {
            anchor: self.anchor,
            ..Default::default()
        };
        Scene::of(Arc::unwrap_or_clone(self.stack), &self.registry, &over)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    fn scene(name: &str) -> Result<Scene> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../assets/scenes/{name}/{name}.scene.ron"));
        Scene::read(&path, &Registry::core(), &Overrides::default())
    }

    #[test]
    fn preview_bakes_match_placement_and_reject_another_revision_or_oversize_volume() -> Result<()>
    {
        let s = scene("waystation")?;
        let other = scene("waystation")?;
        let baker = s.model_baker();
        let mut compared = 0;
        for (name, _) in s.defs("model") {
            let original = s.bake_model(name)?;
            let n = original.voxels().len();
            let preview = baker.preview(s.plan_model_preview(name)?, n)?;
            assert_eq!(preview.grid(), original.grid());
            assert_eq!(preview.voxels(), original.voxels());
            assert!(baker.preview(s.plan_model_preview(name)?, n - 1).is_err());
            assert!(baker.preview(other.plan_model_preview(name)?, n).is_err());
            compared += 1;
        }
        assert!(compared > 0);
        let snapshot = s.plan_asset_index().preview_scene()?;
        assert_eq!(
            snapshot.bake_template("gate", 8 << 20)?.unwrap().voxels(),
            s.bake_template("gate", 8 << 20)?.unwrap().voxels()
        );
        Ok(())
    }
}
