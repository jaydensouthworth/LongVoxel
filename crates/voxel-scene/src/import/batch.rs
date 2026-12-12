//! One additive transaction for many files, using the same importers and
//! immutable revision directories as a single authoring operation.
use super::{MediaImport, MediaKind, ModelImport, PreparedImport, PreparedMedia};
use crate::{assets::Asset, Change, Scene};
use anyhow::{ensure, Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Created on the scene thread. The existing names and palette are shared
/// across all inputs rather than copied for each file.
pub struct BatchImport {
    paths: Vec<PathBuf>,
    model: Option<ModelImport>,
    media: HashMap<MediaKind, MediaImport>,
}

enum Prepared {
    Model(PreparedImport),
    Media(PreparedMedia),
}

/// Holds the newly written revisions until the whole batch can commit.
/// Dropping this value rolls them back.
#[must_use]
pub struct PreparedBatch(Vec<Prepared>);

pub struct ImportedBatch {
    pub assets: Vec<Asset>,
    pub undo: Change,
}

impl Scene {
    /// Add raw VOX, OBJ, import recipes, GLB and WAV sources to one layer.
    /// Relative paths are resolved beside the current authoring layer.
    pub fn plan_import_batch(&self, paths: Vec<PathBuf>, fallback: &str) -> Result<BatchImport> {
        ensure!(!paths.is_empty(), "Select one or more import sources");
        let base = self
            .import_layer()?
            .parent()
            .context("authoring layer has no directory")?;
        // Each specialized importer can also resolve layer-relative paths.
        // Anchor the source just once, even for a relative authoring layer.
        let base = std::path::absolute(base)?;
        let mut batch = BatchImport {
            paths: Vec::with_capacity(paths.len()),
            model: None,
            media: HashMap::new(),
        };
        for source in paths {
            let path = base.join(source);
            if let Some(kind) = MediaKind::for_path(&path) {
                if let std::collections::hash_map::Entry::Vacant(entry) = batch.media.entry(kind) {
                    entry.insert(self.plan_media_import(kind, &path, None)?);
                }
            } else if batch.model.is_none() {
                batch.model = Some(self.plan_model_import(&path, fallback, None)?);
            }
            batch.paths.push(path);
        }
        Ok(batch)
    }

    /// Resolve all preconditions before the first authored change. A stale
    /// target, missing file or name collision rejects the entire group.
    pub fn commit_import_batch(&mut self, batch: PreparedBatch) -> Result<ImportedBatch> {
        let mut changes = Vec::with_capacity(batch.0.len());
        let mut assets = Vec::with_capacity(batch.0.len());
        for prepared in &batch.0 {
            let (asset, change) = match prepared {
                Prepared::Model(job) => {
                    let (item, change) = self.import_change(job)?;
                    (Asset::new("model", &item.name), change)
                }
                Prepared::Media(job) => {
                    let (item, change) = self.media_change(job)?;
                    (Asset::new(item.kind.definition(), &item.name), change)
                }
            };
            changes.push(change.context("Expected a new asset")?);
            assets.push(asset);
        }
        let undo = self.apply(Change::Group(changes))?;
        for item in batch.0 {
            match item {
                Prepared::Model(job) => job.publish(),
                Prepared::Media(job) => job.publish(),
            }
        }
        Ok(ImportedBatch { assets, undo })
    }
}

impl BatchImport {
    pub fn run(self) -> Result<PreparedBatch> {
        self.run_while(|_, _| true)
    }

    /// Run on a worker. Called before each input with the completed count
    /// and the next path. Return false to roll back and stop.
    pub fn run_while(self, mut proceed: impl FnMut(usize, &Path) -> bool) -> Result<PreparedBatch> {
        let mut ready = Vec::with_capacity(self.paths.len());
        let mut unique = HashSet::with_capacity(self.paths.len());
        let mut next = HashMap::new();
        for path in &self.paths {
            ensure!(proceed(ready.len(), path), "Batch import cancelled");
            let canonical = path
                .canonicalize()
                .with_context(|| format!("finding {}", path.display()))?;
            ensure!(
                unique.insert(canonical),
                "Repeated source {}",
                path.display()
            );
            let result = match MediaKind::for_path(path) {
                Some(kind) => self.media[&kind]
                    .next_file(path)?
                    .run_in_batch(&mut next)
                    .map(Prepared::Media),
                None => self
                    .model
                    .as_ref()
                    .context("Missing model plan")?
                    .next_file(path)?
                    .run_next(&mut next)
                    .map(Prepared::Model),
            };
            ready.push(result.with_context(|| format!("importing {}", path.display()))?);
        }
        Ok(PreparedBatch(ready))
    }
}
