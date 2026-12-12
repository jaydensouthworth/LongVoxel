//! Save As in the active project. A child scene can inherit layer
//! files outside its own folder, but its brush stores must be private.
//! Stream compression and reading non-resident places belong on a worker.
use super::*;
use crate::{
    assets::{AssetIndex, FileRole, Scan},
    file::raw_of,
    kinds::{LayerDef, LayerIs},
    package::Staging,
    Project,
};
use std::fs;

pub struct SceneCopy {
    registry: Registry,
    stack: Arc<Stack>,
    source: Arc<SessionVoxels>,
    revisions: Vec<(String, u64)>,
    materials: MaterialRegistry,
    name: String,
    output: PathBuf,
}

impl Scene {
    /// Copy the authored root and its local dependencies into a new
    /// sibling. Preserve the current scene and its pending edits. The
    /// caller can open the returned path when the copy is ready.
    pub fn plan_save_as(&self, name: &str) -> Result<SceneCopy> {
        ensure!(
            !self.playing() && !self.session_state.active(),
            "Stop play before saving a copy"
        );
        self.edit_storage_status()?;
        ensure!(
            self.detached_edits.is_empty(),
            "Save edits of removed layers before copying"
        );
        let project = Project::find(self.root_file())?;
        let output = project.destination(name)?;
        let source = self.near()?.voxels.clone();
        let revisions = source
            .authored_layers()
            .zip(&self.stores)
            .map(|(v, s)| (s.name.clone(), v.revision()))
            .collect();
        Ok(SceneCopy {
            stack: self.stack.0.clone(),
            registry: self.reg.clone(),
            source,
            revisions,
            materials: self.materials.clone(),
            name: name.into(),
            output,
        })
    }
}

impl SceneCopy {
    /// Publish only a fully readable copy. No changes are marked saved
    /// in the source. Stale edit pages abort the copy instead of mixing
    /// two brush revisions.
    pub fn run(self) -> Result<PathBuf> {
        let dest = self.output.parent().context("missing scene directory")?;
        let folder = Staging::new(dest)?;
        let mut stack = Arc::unwrap_or_clone(self.stack);
        let root_index = stack.file_layer_count() - 1;
        let mut root = stack.layers()[root_index].clone();
        let source_file = root.path.canonicalize()?;
        let from = source_file.parent().context("scene file has no parent")?;
        ensure!(
            from.parent()
                == dest
                    .parent()
                    .map(|p| p.canonicalize())
                    .transpose()?
                    .as_deref(),
            "Save As needs a project scene so that relative references stay valid"
        );

        // Collect the same dependencies the project packager sees. A
        // place outside the loaded window may still refer to local files.
        let cold = stack
            .places()
            .filter(|(_, p)| !p.resident)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        for i in cold {
            stack.set_resident(i, true, &self.registry)?;
        }
        let stage = stack.compose(&self.registry)?;
        let index = AssetIndex::collect(&stack, &stage, &self.registry, Scan::Inspect)?;
        for (file, uses) in index.files {
            if file == source_file || uses.iter().any(|u| u.role == FileRole::Edits) {
                continue;
            }
            let Ok(relative) = file.strip_prefix(from) else {
                continue;
            };
            let copy = folder.path.join(relative);
            if uses.iter().any(|u| u.role == FileRole::Places) {
                fs::create_dir_all(copy)?;
            } else {
                if !file.try_exists()? && uses.iter().all(|u| u.role.authoring_only()) {
                    continue;
                }
                ensure!(file.is_file(), "Expected a file at {}", file.display());
                fs::create_dir_all(copy.parent().unwrap())?;
                fs::copy(&file, &copy).with_context(|| format!("copying {}", file.display()))?;
            }
        }
        // Prefer in-memory edits to local layers over the saved files.
        for i in stack.dirty().into_iter().filter(|&i| i != root_index) {
            let layer = &stack.layers()[i];
            let file = layer.path.canonicalize()?;
            let local = file.strip_prefix(from).with_context(|| {
                format!(
                    "Save the modified shared layer {} before copying",
                    file.display()
                )
            })?;
            fs::write(folder.path.join(local), layer.text(Some(&self.registry)))?;
        }

        // Rehome even an inherited or absolute edit store. Otherwise
        // sculpting the copy would overwrite its parent's terrain.
        for (i, (name, def)) in stage.defs_of::<LayerDef>()?.into_iter().enumerate() {
            let LayerIs::Edits {
                ground, standing, ..
            } = def.is
            else {
                continue;
            };
            let assigned = root
                .defs
                .get("layer")
                .and_then(|defs| defs.get(name))
                .is_some();
            let overridden = root
                .over
                .defs
                .get("layer")
                .and_then(|defs| defs.get(name))
                .is_some();
            let table = if assigned && !overridden {
                &mut root.defs
            } else {
                &mut root.over.defs
            };
            table.entry("layer").entry(name).set(
                "is",
                raw_of(&LayerIs::Edits {
                    store: format!("terrain-{i}.edits").into(),
                    ground,
                    standing,
                })?,
            );
        }
        root.name = self.name;
        let file = folder.path.join(self.output.file_name().unwrap());
        ensure!(
            !file.try_exists()?,
            "A local dependency already has this filename"
        );
        fs::write(&file, root.text(Some(&self.registry)))?;
        let candidate = Scene::read(&file, &self.registry, &Overrides::default())?;
        ensure!(
            candidate.stores.len() == self.revisions.len(),
            "Scene copy changed edit layers"
        );
        let mut stores = candidate.stores.clone();
        let near = candidate.near()?;
        let stamp = near.stamp(&candidate.stage, &self.registry)?;
        for ((slot, (name, revision)), source) in stores
            .iter_mut()
            .zip(&self.revisions)
            .zip(self.source.authored_layers())
        {
            ensure!(
                slot.name == *name
                    && slot.store.path().parent() == Some(folder.path.as_path())
                    && !slot.store.exists(),
                "Edit layer {name} has no private destination"
            );
            let (shapes, regions) = source.read(|edits| {
                ensure!(
                    source.revision() == *revision,
                    "Layer {name} changed while copying the scene"
                );
                Ok::<_, anyhow::Error>((edits.stored_shapes(), edits.try_stored_regions()?))
            })?;
            slot.store
                .save(shapes, regions, stamp, &self.materials, false)?;
        }
        drop(candidate);
        Scene::read(&file, &self.registry, &Overrides::default())?.voxels()?;
        ensure!(
            self.source
                .authored_layers()
                .zip(&self.revisions)
                .all(|(source, (_, revision))| source.revision() == *revision),
            "Voxels changed while copying the scene"
        );
        folder.publish(dest)?;
        Ok(self.output)
    }
}
