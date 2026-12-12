//! Plan on the scene thread, convert and publish immutable files on a worker,
//! then commit the reference as one undoable layer change.
use super::{source_model, ImportSource};
use crate::kinds::{ModelDef, ModelRef};
use crate::{Change, Fields, Part, Scene, Target};
use anyhow::{bail, ensure, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use voxel_engine::{material::MaterialRegistry, source::PrefabGrid};

#[derive(Clone)]
enum ModelInput {
    File {
        path: PathBuf,
        fallback: String,
    },
    Stamp {
        filename: PathBuf,
        voxels: crate::VoxelStamp,
    },
}

#[derive(Clone)]
pub struct ModelImport {
    layer: PathBuf,
    previous: Option<(String, PathBuf)>,
    names: Arc<HashSet<String>>,
    source: ModelInput,
    palette: Arc<MaterialRegistry>,
    block: i64,
    voxel_m: f64,
}

/// Dropping a cancelled, stale or rejected job removes only its own unpublished revision.
#[must_use]
pub struct PreparedImport {
    plan: ModelImport,
    name: String,
    relative: Option<PathBuf>,
    grid: PrefabGrid,
}

impl PreparedImport {
    /// A staged world owns its new files up to the instant it takes over.
    pub(crate) fn publish(mut self) {
        self.relative = None;
    }

    /// For runtime consumers that need to check resource limits before committing.
    pub fn replacement(&self) -> Option<(&str, PrefabGrid)> {
        self.relative.as_ref()?;
        self.plan.previous.as_ref()?;
        Some((&self.name, self.grid))
    }
}

impl Drop for PreparedImport {
    fn drop(&mut self) {
        if let Some(relative) = &self.relative {
            let model = self.plan.layer.parent().unwrap().join(relative);
            let _ = fs::remove_file(model.with_extension("source.ron"));
            let _ = fs::remove_file(&model);
            let _ = fs::remove_dir(model.parent().unwrap());
        }
    }
}

pub struct ImportedModel {
    pub name: String,
    pub path: PathBuf,
    pub grid: PrefabGrid,
    /// An unchanged reimport reuses the revision and leaves history alone.
    pub undo: Option<Change>,
}

fn safe_name(stem: &str) -> String {
    let clean: String = stem
        .chars()
        .take(80)
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let clean = clean.trim_matches('-');
    if clean.is_empty() {
        "model".into()
    } else {
        // Keep the component below filesystem limits even with multibyte names.
        clean[..clean.floor_char_boundary(216.min(clean.len()))].to_owned()
    }
}

fn stem(path: &Path) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("model");
    safe_name(
        name.strip_suffix(".import.ron")
            .or_else(|| path.file_stem().and_then(|s| s.to_str()))
            .unwrap_or("model"),
    )
}

/// Own an exclusive directory. Neither the current revision nor one
/// referenced by another layer, another job or the undo stack is reused.
pub(super) fn reserve(
    layer: &Path,
    source: &Path,
    previous: Option<&(String, PathBuf)>,
    names: &HashSet<String>,
    filename: &str,
    next: &mut HashMap<String, u64>,
) -> Result<(String, PathBuf)> {
    let parent = layer.parent().context("authoring layer has no directory")?;
    let imports = parent.join("imports");
    match fs::create_dir(&imports) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                fs::symlink_metadata(&imports)?.is_dir(),
                "{} is not a local imports directory",
                imports.display()
            );
        }
        Err(e) => return Err(e).with_context(|| format!("creating {}", imports.display())),
    }
    let base = previous.map_or_else(|| stem(source), |(key, _)| safe_name(key));
    // Another input with the same stem in this batch can continue where
    // the previous one left off. create_dir is still the exclusive claim.
    let first = next.get(&base).copied().unwrap_or(1);
    for i in first.. {
        let (name, directory) = if let Some((key, _)) = previous {
            (key.clone(), format!("{base}-rev{i}"))
        } else {
            let name = if i == 1 {
                base.clone()
            } else {
                format!("{base}-{i}")
            };
            if names.contains(&name) {
                continue;
            }
            (name.clone(), name)
        };
        let folder = imports.join(&directory);
        match fs::create_dir(&folder) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            result => result.with_context(|| format!("creating {}", folder.display()))?,
        }
        next.insert(base, i + 1);
        return Ok((name, Path::new("imports").join(directory).join(filename)));
    }
    unreachable!()
}

impl ModelImport {
    pub fn run(self) -> Result<PreparedImport> {
        self.run_next(&mut HashMap::new())
    }

    pub(super) fn next_file(&self, path: &Path) -> Result<Self> {
        let mut plan = self.clone();
        let ModelInput::File { path: source, .. } = &mut plan.source else {
            bail!("expected a file import")
        };
        *source = self
            .layer
            .parent()
            .context("authoring layer has no directory")?
            .join(path);
        Ok(plan)
    }

    pub(super) fn run_next(self, next: &mut HashMap<String, u64>) -> Result<PreparedImport> {
        let (path, source, model) = match &self.source {
            ModelInput::File { path, fallback } => {
                let source = ImportSource::snapshot(path, fallback)?;
                let model = source_model(
                    &source.source,
                    &self.palette,
                    self.block,
                    self.voxel_m,
                    fallback,
                )
                .with_context(|| format!("importing {}", path.display()))?;
                ensure!(
                    source == ImportSource::snapshot(path, fallback)?,
                    "source changed during import, retry"
                );
                (path, Some(source), std::sync::Arc::new(model))
            }
            ModelInput::Stamp { filename, voxels } => {
                (filename, None, voxels.remap(&self.palette, self.block)?)
            }
        };
        let grid = model.grid();
        let mut bytes = Vec::new();
        model.write_lvm(&self.palette, &mut bytes)?;
        drop(model);
        if let (Some((name, old)), Some(source)) = (&self.previous, &source) {
            if ImportSource::read(old).ok().flatten().as_ref() == Some(source)
                && fs::metadata(old).is_ok_and(|m| m.len() == bytes.len() as u64)
                && fs::read(old).is_ok_and(|old| old == bytes)
            {
                return Ok(PreparedImport {
                    name: name.clone(),
                    plan: self,
                    relative: None,
                    grid,
                });
            }
        }
        let (name, relative) = reserve(
            &self.layer,
            path,
            self.previous.as_ref(),
            &self.names,
            "model.lvm",
            next,
        )?;
        let path = self.layer.parent().unwrap().join(&relative);
        let prepared = PreparedImport {
            plan: self,
            name,
            relative: Some(relative),
            grid,
        };
        crate::write::write_bytes(&path, &bytes)?;
        if let Some(source) = source {
            source.write(&prepared.plan.layer, &path)?;
        }
        Ok(prepared)
    }
}

impl Scene {
    pub(super) fn import_layer(&self) -> Result<&Path> {
        let stack = self.stack();
        ensure!(
            !stack.playing(),
            "stop Play before importing an authored asset"
        );
        stack.writable(stack.target())?;
        Ok(&stack.layers()[stack.target()].path)
    }

    fn replaceable_model(&self, name: &str) -> Result<PathBuf> {
        let ModelRef::File(file) = self.stage().model_ref(name)? else {
            bail!("model {name:?} is generated, choose a file model");
        };
        let stack = self.stack();
        let layer = &stack.layers()[stack.target()];
        let writer = self
            .stage()
            .def_field_written_in(ModelDef::NAME, name, "from")
            .context("missing model definition")?;
        ensure!(
            stack.layers()[..=stack.target()]
                .iter()
                .any(|l| l.path == writer),
            "a stronger layer sets the source of {name:?}"
        );
        if layer
            .defs
            .get(ModelDef::NAME)
            .is_some_and(|t| t.get(name).is_some())
        {
            ensure!(
                layer
                    .over
                    .defs
                    .get(ModelDef::NAME)
                    .and_then(|t| t.get(name))
                    .and_then(|f| f.get("from"))
                    .is_none(),
                "layer overrides its own model source"
            );
        }
        Ok(file)
    }

    /// Relative source paths start beside the target layer. Use a replacement
    /// name to relink a missing source or change raw material settings.
    pub fn plan_model_import(
        &self,
        source: &Path,
        fallback: &str,
        replace: Option<&str>,
    ) -> Result<ModelImport> {
        let path = self
            .import_layer()?
            .parent()
            .context("layer has no directory")?
            .join(source);
        self.model_plan(
            ModelInput::File {
                path,
                fallback: fallback.to_owned(),
            },
            replace,
        )
    }

    /// Publish a hand-sculpted selection as a native model. Its immutable
    /// LVM is the source of truth. There is no external reimport link.
    pub fn plan_stamp_model(&self, name: &str, voxels: &crate::VoxelStamp) -> Result<ModelImport> {
        ensure!(!name.trim().is_empty(), "Enter a model name");
        ensure!(
            voxels.occupied() > 0,
            "A model needs at least one solid voxel"
        );
        let filename = PathBuf::from(format!("{}.lvm", safe_name(name)));
        self.model_plan(
            ModelInput::Stamp {
                filename,
                voxels: voxels.clone(),
            },
            None,
        )
    }

    fn model_plan(&self, source: ModelInput, replace: Option<&str>) -> Result<ModelImport> {
        let layer = self.import_layer()?;
        let previous = match replace {
            Some(name) => Some((name.to_owned(), self.replaceable_model(name)?)),
            None => None,
        };
        let mut names = HashSet::new();
        if previous.is_none() {
            if let Some(table) = self.stage().defs.get(ModelDef::NAME) {
                names.extend(table.iter().map(|(name, _)| name.to_owned()));
            }
        }
        Ok(ModelImport {
            source,
            layer: layer.to_owned(),
            previous,
            names: Arc::new(names),
            palette: Arc::new(self.materials().clone()),
            block: self.frame().block,
            voxel_m: self.frame().voxel_m,
        })
    }

    pub fn plan_model_reimport(&self, name: &str) -> Result<ModelImport> {
        let source = self
            .model_source(name)?
            .context("no linked source, choose a new source file")?;
        self.plan_model_import(&source.source, &source.fallback, Some(name))
    }

    pub fn commit_model_import(&mut self, job: PreparedImport) -> Result<ImportedModel> {
        let (mut model, change) = self.import_change(&job)?;
        if let Some(change) = change {
            model.undo = Some(self.apply(change)?);
            job.publish();
        }
        Ok(model)
    }

    pub(crate) fn import_change(
        &self,
        job: &PreparedImport,
    ) -> Result<(ImportedModel, Option<Change>)> {
        let plan = &job.plan;
        ensure!(
            self.import_layer()? == plan.layer,
            "authoring target changed during import"
        );
        ensure!(
            self.frame().block == plan.block
                && self.frame().voxel_m == plan.voxel_m
                && (1..=u8::MAX).all(|i| plan.palette.name(i) == self.materials().name(i)),
            "scene scale or palette changed during import"
        );
        let name = job.name.clone();
        if let Some((_, old)) = &plan.previous {
            ensure!(
                self.replaceable_model(&name)? == *old,
                "model changed during import"
            );
            if job.relative.is_none() {
                return Ok((
                    ImportedModel {
                        name,
                        path: old.clone(),
                        grid: job.grid,
                        undo: None,
                    },
                    None,
                ));
            }
        } else {
            ensure!(
                self.stage().definition_row(ModelDef::NAME, &name).is_none(),
                "model name was taken during import"
            );
        }
        let relative = job.relative.as_ref().unwrap();
        let path = plan.layer.parent().unwrap().join(relative);
        ensure!(
            path.is_file()
                && (matches!(&plan.source, ModelInput::Stamp { .. })
                    || path.with_extension("source.ron").is_file()),
            "prepared model files disappeared"
        );
        let from = ModelRef::File(relative.clone());
        let change = if plan.previous.is_some() {
            Change::Set {
                target: Target::Def(ModelDef::NAME.into(), name.clone()),
                kind: ModelDef::NAME.into(),
                field: "from".into(),
                value: Some(crate::file::raw_of(&from)?),
            }
        } else {
            Change::Define {
                kind: ModelDef::NAME.into(),
                name: name.clone(),
                fields: Fields::of(&ModelDef { from })?,
            }
        };
        Ok((
            ImportedModel {
                name,
                path,
                grid: job.grid,
                undo: None,
            },
            Some(change),
        ))
    }
}
