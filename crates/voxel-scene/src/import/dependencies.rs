//! Authoring data lives next to a revision, never on the runtime read path.
use super::{obj, Source};
use crate::animation::{Animated, Rig};
use crate::crowd::Formation;
use crate::kinds::{LayerDef, LayerIs, ModelDef, ModelRef, Placed, PlacementBy};
use crate::{hand, key::KeyHasher, Id, Project, Scene};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportInput {
    pub path: PathBuf,
    pub hash: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSource {
    format: u32,
    /// A recipe or a raw model. Paths returned to tools are resolved.
    pub source: PathBuf,
    /// Only raw sources need a fallback material.
    pub fallback: String,
    /// Includes the recipe, the geometry file and every OBJ material library.
    pub inputs: Vec<ImportInput>,
}

pub(super) fn is_recipe(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|s| s.ends_with(".import.ron"))
}

pub(super) fn fingerprint(path: &Path) -> Result<u64> {
    let mut input = File::open(path)?;
    let mut buffer = [0; 64 * 1024];
    let mut hash = KeyHasher::new();
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            return Ok(hash.finish());
        }
        hash.bytes(&buffer[..n]);
    }
}

fn resolve(path: PathBuf) -> PathBuf {
    path.canonicalize().unwrap_or(path)
}

impl ImportSource {
    /// Metadata for a self-contained file. Hash the exact bytes that
    /// passed the decoder and will be published in the project.
    pub(super) fn from_bytes(source: PathBuf, bytes: &[u8]) -> Self {
        let mut key = KeyHasher::new();
        key.bytes(bytes);
        let inputs = vec![ImportInput {
            path: source.clone(),
            hash: key.finish(),
        }];
        Self {
            format: 1,
            source,
            fallback: String::new(),
            inputs,
        }
    }

    pub(crate) fn snapshot(path: &Path, fallback: &str) -> Result<Self> {
        let source = path
            .canonicalize()
            .with_context(|| format!("finding {}", path.display()))?;
        let recipe = is_recipe(&source);
        let mut paths = vec![source.clone()];
        let geometry = if recipe {
            let header: Source = ron::from_str(&fs::read_to_string(&source)?)?;
            ensure!(
                header.format == 1,
                "unsupported import recipe format {}",
                header.format
            );
            let file = source.parent().unwrap().join(header.source);
            paths.push(file.clone());
            file
        } else {
            source.clone()
        };
        if geometry
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("obj"))
        {
            obj::libraries(&geometry, &mut paths)
                .with_context(|| format!("reading {}", geometry.display()))?;
        }
        let mut inputs: Vec<ImportInput> = Vec::new();
        for file in paths {
            let path = resolve(file);
            if inputs.iter().any(|i| i.path == path) {
                continue;
            }
            let hash = fingerprint(&path).with_context(|| format!("reading {}", path.display()))?;
            inputs.push(ImportInput { path, hash });
        }
        Ok(Self {
            format: 1,
            source,
            fallback: if recipe {
                String::new()
            } else {
                fallback.into()
            },
            inputs,
        })
    }

    /// Check on demand, including same-size rewrites and missing dependencies.
    pub fn changed_inputs(&self) -> Vec<&Path> {
        self.inputs
            .iter()
            .filter(|i| fingerprint(&i.path).ok() != Some(i.hash))
            .map(|i| i.path.as_path())
            .collect()
    }

    pub fn needs_reimport(&self) -> bool {
        self.inputs.is_empty()
            || self
                .inputs
                .iter()
                .any(|i| fingerprint(&i.path).ok() != Some(i.hash))
    }

    fn map_paths(&mut self, map: impl Fn(&Path) -> PathBuf) {
        self.source = map(&self.source);
        for input in &mut self.inputs {
            input.path = map(&input.path);
        }
    }

    pub(super) fn write(mut self, layer: &Path, model: &Path) -> Result<()> {
        let folder = model.parent().unwrap().canonicalize()?;
        let root = match Project::find(layer) {
            Ok(project) => project.root,
            Err(_) => layer
                .parent()
                .context("layer has no directory")?
                .canonicalize()?,
        };
        // Keep projects relocatable. A dropped file outside the project
        // remains an absolute link until explicitly relinked.
        if let Ok(local) = folder.strip_prefix(&root) {
            let up: PathBuf = local.components().map(|_| "..").collect();
            self.map_paths(|path| match path.strip_prefix(&root) {
                Ok(rel) => up.join(rel),
                Err(_) => path.to_owned(),
            });
        }
        let text = ron::ser::to_string_pretty(&self, Default::default())?;
        crate::write::write_file(&model.with_extension("source.ron"), &text)
    }

    pub(crate) fn read(model: &Path) -> Result<Option<Self>> {
        let sidecar = model.with_extension("source.ron");
        let text = match fs::read_to_string(&sidecar) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Legacy CLI outputs share a stem with their recipe. No
                // fingerprints exist until the first managed revision.
                let recipe = model.with_extension("import.ron");
                return Ok((model
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("lvm"))
                    && recipe.is_file())
                .then(|| Self {
                    format: 1,
                    source: resolve(recipe),
                    fallback: String::new(),
                    inputs: Vec::new(),
                }));
            }
            Err(e) => return Err(e).with_context(|| format!("reading {}", sidecar.display())),
        };
        let mut result: Self =
            ron::from_str(&text).with_context(|| format!("reading {}", sidecar.display()))?;
        ensure!(
            result.format == 1,
            "unsupported source format {} in {}",
            result.format,
            sidecar.display()
        );
        let folder = model.parent().context("model has no directory")?;
        result.map_paths(|file| resolve(folder.join(file)));
        Ok(Some(result))
    }
}

/// Built-in references in the composed scene, including disabled entities.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ModelUsers {
    pub placements: Vec<Id>,
    /// Procedural layers which bake this model into the generated world.
    pub layers: Vec<String>,
    pub rigs: Vec<String>,
    pub actors: Vec<Id>,
}

impl Scene {
    /// Path of the active file revision, relative to the strongest writer
    /// of the source field. A generated set has no file.
    pub fn model_file(&self, name: &str) -> Result<Option<PathBuf>> {
        Ok(match self.stage().model_ref(name)? {
            ModelRef::File(path) => Some(path),
            ModelRef::Made { .. } => None,
        })
    }

    /// An unmanaged LVM or a generated model has no source link.
    pub fn model_source(&self, name: &str) -> Result<Option<ImportSource>> {
        match self.model_file(name)? {
            Some(path) => ImportSource::read(&path),
            None => Ok(None),
        }
    }

    /// An authoring query. Reading a scene never requires the source files.
    pub fn models_using_source(&self, path: &Path) -> Result<Vec<String>> {
        let path = resolve(path.to_owned());
        let mut names = Vec::new();
        for (name, _) in self.stage().defs_of::<ModelDef>()? {
            if self
                .model_source(name)?
                .is_some_and(|s| s.source == path || s.inputs.iter().any(|i| i.path == path))
            {
                names.push(name.to_owned());
            }
        }
        Ok(names)
    }

    /// Check the need for a world rebuild without walking individual entities.
    pub fn model_rule_layers(&self, name: &str) -> Result<Vec<String>> {
        let mut layers = Vec::new();
        for (layer, def) in self.stage().defs_of::<LayerDef>()? {
            if let LayerIs::Placed {
                models,
                by: PlacementBy::Rule { .. },
            } = def.is
            {
                if models.iter().any(|s| s == name) {
                    layers.push(layer.into());
                }
            }
        }
        Ok(layers)
    }

    pub fn model_users(&self, name: &str) -> Result<ModelUsers> {
        let stage = self.stage();
        stage.model_ref(name)?;
        let uses = |s: &str| hand::model_key(stage, s).is_ok_and(|(key, _)| key == name);
        let mut users = ModelUsers {
            layers: self.model_rule_layers(name)?,
            ..Default::default()
        };
        for (rig, def) in stage.defs_of::<Rig>()? {
            if def.parts.iter().any(|part| uses(&part.model)) {
                users.rigs.push(rig.into());
            }
        }
        for (row, record) in stage.entities().iter().enumerate() {
            if stage
                .part::<Placed>(record)?
                .is_some_and(|p| uses(&p.model))
            {
                users.placements.push(stage.id(row));
            }
            if !users.rigs.is_empty()
                && (stage
                    .part::<Animated>(record)?
                    .is_some_and(|a| users.rigs.contains(&a.rig))
                    || stage
                        .part::<Formation>(record)?
                        .is_some_and(|a| users.rigs.contains(&a.rig)))
            {
                users.actors.push(stage.id(row));
            }
        }
        Ok(users)
    }
}
