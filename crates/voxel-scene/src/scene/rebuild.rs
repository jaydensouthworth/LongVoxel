//! Change the procedural world without invalidating the current preview.
//! A tool can build and upload the candidate's trees before publishing
//! it. Dropping a rejected candidate discards its uncommitted import.
use super::*;
use crate::{
    change::Change,
    import::{ImportedModel, PreparedImport},
};

struct Origin {
    source: Arc<SessionVoxels>,
    revision: u64,
    target: usize,
    dirty: Vec<usize>,
    edits: Vec<(u64, Option<u64>, Option<u64>)>,
}

impl Origin {
    fn revisions(scene: &Scene, source: &SessionVoxels) -> Vec<(u64, Option<u64>, Option<u64>)> {
        source
            .authored_layers()
            .zip(&scene.stores)
            .map(|(layer, s)| (layer.revision(), s.saved_revision, s.store.index_hash()))
            .collect()
    }
    fn check(&self, current: &Scene) -> Result<()> {
        ensure!(
            !current.playing()
                && !current.session_state.active()
                && current.inspection_revision == self.revision
                && current.stack.target() == self.target
                && current.stack.dirty() == self.dirty
                && current
                    .near
                    .get()
                    .is_some_and(|near| Arc::ptr_eq(&near.voxels, &self.source))
                && self.edits == Self::revisions(current, &self.source),
            "the active scene changed during the world rebuild"
        );
        Ok(())
    }
}

/// A snapshot of the authored rows and references to the current
/// edit sources. Send to a worker and call [RebuildPlan::run] there.
pub struct RebuildPlan {
    origin: Origin,
    change: Change,
    import: Option<(PreparedImport, ImportedModel)>,
    stack: Arc<Stack>,
    registry: Registry,
    over: Overrides,
    stores: Vec<StoredLayer>,
    budget: usize,
    versions: [u64; 4],
}

/// A candidate has its own ECS, placement lists and terrain edits. Users
/// of the live world's sources continue seeing the original until install.
pub struct StagedScene {
    origin: Origin,
    scene: Scene,
    inverse: Change,
    import: Option<(PreparedImport, ImportedModel)>,
}

impl Scene {
    /// Stage a generator or model revision that keeps the authored stores.
    /// Use this for the inverse change on Undo and Redo as well.
    pub fn plan_world_change(&self, change: Change) -> Result<RebuildPlan> {
        fn affects_voxels(change: &Change) -> bool {
            match change {
                Change::Group(list) => list.iter().any(affects_voxels),
                Change::Voxels { .. } | Change::Paste { .. } | Change::RestoreVoxels(_) => true,
                _ => false,
            }
        }
        ensure!(
            !affects_voxels(&change),
            "apply brush strokes separately from a world rebuild"
        );
        ensure!(
            !self.playing() && !self.session_state.active(),
            "stop the scene session before replacing the world"
        );
        self.edit_storage_status()?;
        let source = self.near()?.voxels.clone();
        let origin = Origin {
            edits: Origin::revisions(self, &source),
            source,
            revision: self.inspection_revision,
            target: self.stack.target(),
            dirty: self.stack.dirty(),
        };
        Ok(RebuildPlan {
            origin,
            change,
            import: None,
            stack: self.stack.0.clone(),
            registry: self.reg.clone(),
            over: Overrides {
                anchor: self.anchor,
                no_far: self.no_far,
                ..Default::default()
            },
            stores: self.stores.clone(),
            budget: self.clean_edit_budget,
            versions: [
                self.materials_version,
                self.lamp_version,
                self.effects_version,
                self.env_version,
            ],
        })
    }

    /// Stage a changed imported model used by a procedural placement
    /// layer. Ordinary placements can use [Scene::commit_model_import].
    pub fn plan_world_import(&self, job: PreparedImport) -> Result<RebuildPlan> {
        let (model, change) = self.import_change(&job)?;
        let mut plan =
            self.plan_world_change(change.context("the imported model is unchanged")?)?;
        plan.import = Some((job, model));
        Ok(plan)
    }
}

impl RebuildPlan {
    /// Apply to an isolated stack. Remap the active edits by material
    /// name after validation so no previous model needs to be rebuilt.
    pub fn run(self) -> Result<StagedScene> {
        let stack = Arc::unwrap_or_clone(self.stack);
        let mut scene = Scene::of(stack, &self.registry, &self.over)?;
        scene.inspection_revision = self.origin.revision;
        [
            scene.materials_version,
            scene.lamp_version,
            scene.effects_version,
            scene.env_version,
        ] = self.versions;
        scene.clean_edit_budget = self.budget;
        let old = scene.materials.clone();
        let models = scene.stage.defs.get("model").cloned();
        let inverse = scene.apply(self.change)?;
        // A new source revision may compile to identical voxels. Its
        // identity and the inverse still have to move together.
        ensure!(
            scene.touched.contains(&Cost::World)
                || models.as_ref() != scene.stage.defs.get("model"),
            "this edit does not require a world rebuild"
        );
        scene.touched.insert(Cost::World);
        ensure!(
            scene.stores.len() == self.stores.len()
                && scene
                    .stores
                    .iter()
                    .zip(&self.stores)
                    .all(|(s, old)| s.store.same_file(&old.store)),
            "a staged rebuild must retain its authored terrain stores"
        );
        let mut layers = Vec::with_capacity(scene.stores.len());
        for (i, ((slot, original), source)) in scene
            .stores
            .iter_mut()
            .zip(self.stores)
            .zip(self.origin.source.authored_layers())
            .enumerate()
        {
            let (revision, _, _) = self.origin.edits[i];
            ensure!(
                source.revision() == revision,
                "terrain changed before the rebuild"
            );
            let edits =
                source.read(|layer| crate::edit_store::remap(layer, &old, &scene.materials))?;
            ensure!(
                source.revision() == revision,
                "terrain changed during the rebuild"
            );
            slot.inherit(&original, revision);
            slot.store = original.store;
            // Stored material references are names. Remapping the in-memory
            // bytes or changing the palette leaves that content unchanged,
            // including its saved identity and brush undo history.
            layers.push((edits, slot.ground, slot.standing));
        }
        let near = Near::make(
            &scene.generator,
            &scene.generator_with,
            &scene.world,
            &scene.build(),
            &scene.stage,
            &scene.reg,
            false,
            layers,
        )?;
        scene.near = OnceCell::from(near);
        scene.edit_storage_status()?;
        Ok(StagedScene {
            origin: self.origin,
            scene,
            inverse,
            import: self.import,
        })
    }
}
impl StagedScene {
    /// Use this scene to prepare replacement render and simulation data.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn check(&self, current: &Scene) -> Result<()> {
        self.origin.check(current)?;
        if let Some((job, _)) = &self.import {
            current.import_change(job)?;
        }
        self.scene.edit_storage_status()
    }

    /// Install only over the original revision. On success, replace all
    /// external readers with ones built from [StagedScene::scene]. The
    /// inverse belongs in the caller's undo history.
    pub fn install(self, current: &mut Scene) -> Result<(Change, Option<ImportedModel>)> {
        let (inverse, model, _) = self.install_with(current, || Ok(()))?;
        Ok((inverse, model))
    }

    /// Perform a final fallible operation after checking the original,
    /// before an infallible swap. The retired scene can be dropped with
    /// its old external readers on a background thread.
    pub fn install_with(
        mut self,
        current: &mut Scene,
        ready: impl FnOnce() -> Result<()>,
    ) -> Result<(Change, Option<ImportedModel>, Scene)> {
        self.check(current)?;
        ready()?;
        self.scene.detached_edits = std::mem::take(&mut current.detached_edits);
        self.scene.touched.append(&mut current.touched);
        let previous = std::mem::replace(current, self.scene);
        let model = self.import.map(|(job, mut model)| {
            job.publish();
            model.undo = Some(self.inverse.clone());
            model
        });
        Ok((self.inverse, model, previous))
    }
}
