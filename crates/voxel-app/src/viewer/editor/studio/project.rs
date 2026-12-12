//! Background project scan shared by the library and Find References.
//! Read the active document from its live layers, including unsaved changes.
//! Use the actual document paths to distinguish duplicate scene names.
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use voxel_scene::assets::{AssetIndex, AssetScan, ProjectAssets};
use voxel_scene::{Project, Registry, Scene};

pub(super) struct Scan {
    file: PathBuf,
    name: String,
    plan: AssetScan,
    registry: Registry,
}

pub(super) struct Snapshot {
    pub active: String,
    pub root: PathBuf,
    pub project: Option<Project>,
    pub documents: BTreeMap<String, PathBuf>,
    pub sources: ProjectAssets,
}

impl Scan {
    pub fn new(scene: &Scene) -> Self {
        Self {
            file: scene.root_file().to_path_buf(),
            name: scene.name().into(),
            plan: scene.plan_asset_index(),
            registry: scene.registry().clone(),
        }
    }

    pub fn read(self, cancel: &AtomicBool) -> Result<Option<Snapshot>> {
        let mut sources = ProjectAssets::default();
        let mut documents = BTreeMap::new();
        let project = match Project::find(&self.file) {
            Ok(p) => {
                match p.scene_files() {
                    Ok(files) => documents = files,
                    Err(e) => {
                        sources.failed.insert("project".into(), format!("{e:#}"));
                    }
                }
                Some(p)
            }
            Err(e) => {
                sources.failed.insert("project".into(), format!("{e:#}"));
                None
            }
        };
        let root = project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_else(|| self.file.parent().unwrap_or(Path::new(".")).to_owned());
        let canonical = self
            .file
            .canonicalize()
            .unwrap_or_else(|_| self.file.clone());
        let active = documents
            .iter()
            .find_map(|(id, path)| {
                (path == &canonical || path.canonicalize().ok().as_ref() == Some(&canonical))
                    .then(|| id.clone())
            })
            .unwrap_or_else(|| {
                let mut id = self.name;
                while documents.contains_key(&id) {
                    id.insert(0, '*');
                }
                id
            });
        documents.insert(active.clone(), canonical);
        let mut read = |id: &str, result: Result<AssetIndex>| match result {
            Ok(index) => {
                sources.scenes.insert(id.to_owned(), index);
            }
            Err(e) => {
                sources.failed.insert(id.to_owned(), format!("{e:#}"));
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        read(&active, self.plan.run());
        for (id, path) in &documents {
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if id != &active {
                read(id, AssetIndex::read(path, &self.registry));
            }
        }
        Ok(Some(Snapshot {
            active,
            root,
            project,
            documents,
            sources,
        }))
    }
}
