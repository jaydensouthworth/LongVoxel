//! Managed, immutable copies of standalone GLB and PCM WAVE assets.
//! Geometry is kept as a mesh (including skinning and named clips).
//! The runtime only reads the selected revision. The origin and input
//! fingerprint sit beside it for authoring tools.
use super::{managed::reserve, ImportSource};
use crate::{
    audio::Sound,
    file::raw_of,
    mesh::{Asset, Mesh},
    Change, Fields, Part, Scene, Target,
};
use anyhow::{ensure, Context, Result};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Mesh,
    Sound,
}

impl MediaKind {
    pub fn for_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?;
        if ext.eq_ignore_ascii_case("glb") {
            Some(Self::Mesh)
        } else if ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("wave") {
            Some(Self::Sound)
        } else {
            None
        }
    }

    pub fn definition(self) -> &'static str {
        match self {
            Self::Mesh => Mesh::NAME,
            Self::Sound => Sound::NAME,
        }
    }

    fn filename(self) -> &'static str {
        match self {
            Self::Mesh => "mesh.glb",
            Self::Sound => "sound.wav",
        }
    }
}

#[derive(Clone)]
pub struct MediaImport {
    layer: PathBuf,
    source: PathBuf,
    previous: Option<(String, PathBuf)>,
    names: Arc<HashSet<String>>,
    kind: MediaKind,
}

#[must_use]
pub struct PreparedMedia {
    plan: MediaImport,
    name: String,
    relative: Option<PathBuf>,
    mesh: Option<Asset>,
}

pub struct ImportedMedia {
    pub kind: MediaKind,
    pub name: String,
    pub path: PathBuf,
    /// Unchanged source and contents leave the current revision in place.
    pub undo: Option<Change>,
}

impl Drop for PreparedMedia {
    fn drop(&mut self) {
        if let Some(file) = &self.relative {
            let path = self.plan.layer.parent().unwrap().join(file);
            let _ = fs::remove_file(path.with_extension("source.ron"));
            let _ = fs::remove_file(&path);
            let _ = fs::remove_dir(path.parent().unwrap());
        }
    }
}

impl PreparedMedia {
    pub(super) fn publish(mut self) {
        self.relative = None;
    }
}

impl MediaImport {
    pub(super) fn next_file(&self, source: &Path) -> Result<Self> {
        let mut plan = self.clone();
        plan.source = self
            .layer
            .parent()
            .context("layer has no directory")?
            .join(source);
        Ok(plan)
    }

    pub(super) fn run_in_batch(self, next: &mut HashMap<String, u64>) -> Result<PreparedMedia> {
        let mut result = self.run_next(next)?;
        // Batches add new definitions. The runtime will load a model when
        // it is first used. Only a live replacement needs the parsed mesh.
        result.mesh = None;
        Ok(result)
    }

    /// Run off the scene thread. Cancelling is safe even after the output
    /// directory was created. A rejected import only owns that directory.
    pub fn run(self) -> Result<PreparedMedia> {
        self.run_next(&mut HashMap::new())
    }

    fn run_next(self, next: &mut HashMap<String, u64>) -> Result<PreparedMedia> {
        let path = self
            .source
            .canonicalize()
            .with_context(|| format!("finding {}", self.source.display()))?;
        ensure!(path.is_file(), "expected a file at {}", path.display());
        let (bytes, mesh) = match self.kind {
            MediaKind::Mesh => {
                let bytes = crate::mesh::read_source(&path)?;
                let mesh = Asset::from_glb(&bytes)?;
                mesh.rest_joints()?;
                (bytes, Some(mesh))
            }
            MediaKind::Sound => {
                let bytes = fs::read(&path)?;
                voxel_audio::Clip::from_wave(&bytes)?;
                (bytes, None)
            }
        };
        let source = ImportSource::from_bytes(path, &bytes);
        ensure!(
            !source.needs_reimport(),
            "source changed during import, retry"
        );
        if let Some((name, old)) = &self.previous {
            if ImportSource::read(old).ok().flatten().as_ref() == Some(&source)
                && fs::metadata(old).is_ok_and(|m| m.len() == bytes.len() as u64)
                && fs::read(old).is_ok_and(|old| old == bytes)
            {
                return Ok(PreparedMedia {
                    name: name.clone(),
                    plan: self,
                    relative: None,
                    mesh,
                });
            }
        }
        let (name, relative) = reserve(
            &self.layer,
            &self.source,
            self.previous.as_ref(),
            &self.names,
            self.kind.filename(),
            next,
        )?;
        let output = self.layer.parent().unwrap().join(&relative);
        let job = PreparedMedia {
            plan: self,
            name,
            relative: Some(relative),
            mesh,
        };
        crate::write::write_bytes(&output, &bytes)?;
        source.write(&job.plan.layer, &output)?;
        Ok(job)
    }
}

impl Scene {
    /// Resolve relative to the file field's actual authoring layer.
    pub fn media_file(&self, kind: MediaKind, name: &str) -> Result<PathBuf> {
        match kind {
            MediaKind::Mesh => crate::mesh::source_path(self.stage(), name),
            MediaKind::Sound => crate::audio::source_path(self.stage(), name),
        }
    }

    pub fn media_source(&self, kind: MediaKind, name: &str) -> Result<Option<ImportSource>> {
        ImportSource::read(&self.media_file(kind, name)?)
    }

    fn replaceable_media(&self, kind: MediaKind, name: &str) -> Result<PathBuf> {
        let file = self.media_file(kind, name)?;
        let k = kind.definition();
        let writer = self
            .stage()
            .def_field_written_in(k, name, "file")
            .context("missing media definition")?;
        let stack = self.stack();
        ensure!(
            stack.layers()[..=stack.target()]
                .iter()
                .any(|l| l.path == writer),
            "a stronger layer sets the file of {name:?}"
        );
        let layer = &stack.layers()[stack.target()];
        if layer.defs.get(k).is_some_and(|t| t.get(name).is_some()) {
            ensure!(
                layer
                    .over
                    .defs
                    .get(k)
                    .and_then(|t| t.get(name))
                    .and_then(|f| f.get("file"))
                    .is_none(),
                "layer overrides its own file"
            );
        }
        Ok(file)
    }

    /// Use a replacement name to relink a missing input. Replacing just
    /// the file preserves scene-side event edits on a mesh definition.
    pub fn plan_media_import(
        &self,
        kind: MediaKind,
        source: &Path,
        replace: Option<&str>,
    ) -> Result<MediaImport> {
        let layer = self.import_layer()?;
        ensure!(
            MediaKind::for_path(source) == Some(kind),
            "expected a {} file",
            kind.filename()
        );
        let previous = replace
            .map(|name| {
                self.replaceable_media(kind, name)
                    .map(|path| (name.to_owned(), path))
            })
            .transpose()?;
        let mut names = HashSet::new();
        if previous.is_none() {
            names.extend(
                self.defs(kind.definition())
                    .map(|(name, _)| name.to_owned()),
            );
        }
        Ok(MediaImport {
            kind,
            layer: layer.to_owned(),
            source: layer
                .parent()
                .context("layer has no directory")?
                .join(source),
            previous,
            names: Arc::new(names),
        })
    }

    pub fn plan_media_reimport(&self, kind: MediaKind, name: &str) -> Result<MediaImport> {
        let source = self
            .media_source(kind, name)?
            .context("no linked source, choose a source file")?;
        self.plan_media_import(kind, &source.source, Some(name))
    }

    pub fn commit_media_import(&mut self, job: PreparedMedia) -> Result<ImportedMedia> {
        let (mut media, change) = self.media_change(&job)?;
        if let Some(change) = change {
            if let Some(asset) = job.mesh.as_ref() {
                self.mesh_catalog
                    .remember(&media.name, media.path.clone(), asset);
            }
            media.undo = Some(self.apply(change)?);
            job.publish();
        }
        Ok(media)
    }

    pub(super) fn media_change(
        &self,
        job: &PreparedMedia,
    ) -> Result<(ImportedMedia, Option<Change>)> {
        let plan = &job.plan;
        let kind = plan.kind;
        let name = job.name.clone();
        let k = kind.definition();
        ensure!(
            self.import_layer()? == plan.layer,
            "authoring target changed during import"
        );
        if let Some((_, old)) = &plan.previous {
            ensure!(
                self.replaceable_media(kind, &name)? == *old,
                "{} changed during import",
                k
            );
            if job.relative.is_none() {
                return Ok((
                    ImportedMedia {
                        kind,
                        name,
                        path: old.clone(),
                        undo: None,
                    },
                    None,
                ));
            }
            if let Some(asset) = job.mesh.as_ref() {
                asset.validate_replacement(self.stage(), &name)?;
            }
        } else {
            ensure!(
                self.stage().definition_row(k, &name).is_none(),
                "asset name was taken during import"
            );
        }
        let file = job
            .relative
            .as_ref()
            .context("missing prepared media")?
            .clone();
        let path = plan.layer.parent().unwrap().join(&file);
        ensure!(
            path.is_file() && path.with_extension("source.ron").is_file(),
            "prepared files disappeared"
        );
        let change = if plan.previous.is_some() {
            Change::Set {
                target: Target::Def(k.into(), name.clone()),
                kind: k.into(),
                field: "file".into(),
                value: Some(raw_of(&file)?),
            }
        } else {
            let fields = match kind {
                MediaKind::Mesh => Fields::of(&Mesh {
                    file,
                    markers: Default::default(),
                })?,
                MediaKind::Sound => Fields::of(&Sound { file })?,
            };
            Change::Define {
                kind: k.into(),
                name: name.clone(),
                fields,
            }
        };
        Ok((
            ImportedMedia {
                kind,
                name,
                path,
                undo: None,
            },
            Some(change),
        ))
    }
}
