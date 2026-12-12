//! Authoring queries over the same composed records used in play. The index is
//! an explicit snapshot. Nothing consults it on the rendering or tick path.
use crate::{IdText, Overrides, Project, Registry, Scene, Stack, Stage};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod bake;
mod build;
pub use bake::{ModelBaker, ModelSource};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scan {
    Inspect,
    Runtime,
    Authoring,
}

/// Scene-local identity. Equal names in different definition tables are distinct.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Asset {
    pub kind: String,
    pub name: String,
}

impl Asset {
    pub fn new(kind: &str, name: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            name: name.to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum FileRole {
    SceneLayer,
    Template,
    Model,
    Mesh,
    Sound,
    /// Files declared by game-defined asset kinds.
    GameData,
    /// The entire directory belongs to an authored edit layer. A new,
    /// empty layer may have no directory until the first save.
    Edits,
    Places,
    /// Inputs to an import, optional when distributing a cooked project.
    ImportSource,
    ImportMetadata,
}

impl FileRole {
    pub fn authoring_only(self) -> bool {
        matches!(self, Self::ImportSource | Self::ImportMetadata)
    }
    pub fn directory(self) -> bool {
        matches!(self, Self::Places | Self::Edits)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct FileUse {
    pub role: FileRole,
    pub asset: Option<Asset>,
}

#[derive(Clone, Debug, Default)]
pub struct Definition {
    /// A definition may be absent, e.g. a disabled entity in a partial layer.
    pub defined_in: Option<PathBuf>,
    /// Direct uses, before following nested templates and other definitions.
    pub uses: BTreeSet<Asset>,
    /// Members and inactive entities are addressable by their persistent IDs.
    pub entities: Vec<IdText>,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Impact {
    /// Changing a layer or place directory can add or remove arbitrary rows.
    pub whole_scene: bool,
    /// Includes the original assets as well as their dependants.
    pub definitions: BTreeSet<Asset>,
    pub entities: BTreeSet<IdText>,
}

#[derive(Debug, Default)]
pub struct AssetIndex {
    pub definitions: BTreeMap<Asset, Definition>,
    pub files: BTreeMap<PathBuf, BTreeSet<FileUse>>,
    /// An open scene intentionally omits these places. A project scan reads them.
    pub deferred_places: BTreeSet<PathBuf>,
    /// Broken authoring inputs never prevent locating their other users.
    pub warnings: BTreeSet<String>,
    dependants: BTreeMap<Asset, BTreeSet<Asset>>,
}

fn resolve(path: &Path) -> PathBuf {
    // A missing file must have the same key when a user puts it back.
    // Resolve the existing prefix, including symlinks and parent segments.
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    for prefix in path.ancestors() {
        if let Ok(base) = prefix.canonicalize() {
            let tail = path.strip_prefix(prefix).expect("ancestor of the input");
            return if tail.as_os_str().is_empty() {
                base
            } else {
                base.join(tail)
            };
        }
    }
    path
}

impl AssetIndex {
    /// Read a scene on disk, including every authored place, in a private
    /// stack. This does not build a voxel world or disturb the active camera.
    pub fn read(path: &Path, reg: &Registry) -> Result<Self> {
        Self::read_for(path, reg, Scan::Inspect)
    }

    pub(crate) fn read_for(path: &Path, reg: &Registry, scan: Scan) -> Result<Self> {
        let mut stack = Stack::open(path, reg, &Overrides::default())?;
        let places = stack.places().map(|(i, _)| i).collect::<Vec<_>>();
        for i in places {
            stack.set_resident(i, true, reg)?;
        }
        let stage = stack.compose(reg)?;
        Self::collect(&stack, &stage, reg, scan)
    }

    /// Count direct references from entities and other definitions, without
    /// traversing the graph. The same rig that uses a model on two bones
    /// contributes one reference. This is not a reachability or deletion test.
    pub fn direct_use_count(&self, asset: &Asset) -> usize {
        self.definitions.get(asset).map_or(0, |d| d.entities.len())
            + self.dependants.get(asset).map_or(0, BTreeSet::len)
    }

    /// All uses of a particular input. This includes the containing directory
    /// for a place or edited region file.
    pub fn uses_file(&self, path: &Path) -> BTreeSet<&FileUse> {
        let path = resolve(path);
        let mut uses = BTreeSet::new();
        for p in path.ancestors() {
            if let Some(items) = self.files.get(p) {
                uses.extend(items.iter().filter(|u| p == path || u.role.directory()));
            }
        }
        uses
    }

    pub fn affected_by_file(&self, path: &Path) -> Impact {
        let files = self.uses_file(path);
        let mut impact = self.impact(files.iter().filter_map(|u| u.asset.clone()));
        impact.whole_scene = files.iter().any(|u| {
            matches!(u.role, FileRole::SceneLayer | FileRole::Places)
                || u.role == FileRole::GameData && u.asset.is_none()
        });
        impact
    }

    /// The transitive closure includes disabled actors, overridden instances
    /// and their individual member uses. This is a conservative answer for a
    /// template whose particular instance overrides one of the dependencies.
    pub fn affected_by(&self, kind: &str, name: &str) -> Impact {
        let asset = Asset::new(kind, name);
        if !self.definitions.contains_key(&asset) && !self.dependants.contains_key(&asset) {
            return Impact::default();
        }
        self.impact([asset])
    }

    fn impact(&self, start: impl IntoIterator<Item = Asset>) -> Impact {
        let mut pending: Vec<_> = start.into_iter().collect();
        let mut result = Impact::default();
        while let Some(key) = pending.pop() {
            if result.definitions.contains(&key) {
                continue;
            }
            if let Some(d) = self.definitions.get(&key) {
                result.entities.extend(d.entities.iter().cloned());
            }
            if let Some(users) = self.dependants.get(&key) {
                pending.extend(users.iter().cloned());
            }
            result.definitions.insert(key);
        }
        result
    }

    /// Optional authoring inputs are reported separately from lost runtime files.
    pub fn missing(&self) -> impl Iterator<Item = (&Path, &FileUse)> {
        self.files.iter().flat_map(|(path, uses)| {
            uses.iter()
                .filter(move |u| match u.role {
                    FileRole::Edits => path.exists() && !path.is_dir(),
                    FileRole::Places => !path.is_dir(),
                    _ => !path.is_file(),
                })
                .map(|u| (path.as_path(), u))
        })
    }
}

/// A point-in-time copy of the active layers. The renderer and the live
/// ECS stay on their own thread. Unloaded place files and import metadata
/// are read from disk when the scan runs.
pub struct AssetScan {
    pub(crate) stack: std::sync::Arc<Stack>,
    pub(crate) anchor: Option<[f64; 3]>,
    pub(crate) registry: Registry,
}

impl AssetScan {
    /// Build a complete dependency snapshot without loading places into
    /// the live scene. Any loading error aborts the snapshot.
    pub fn run(mut self) -> Result<AssetIndex> {
        let deferred = self
            .stack
            .places()
            .filter_map(|(i, place)| (!place.resident).then_some(i))
            .collect::<Vec<_>>();
        for i in deferred {
            std::sync::Arc::make_mut(&mut self.stack).set_resident(i, true, &self.registry)?;
        }
        let stage = self.stack.compose(&self.registry)?;
        AssetIndex::collect(&self.stack, &stage, &self.registry, Scan::Inspect)
    }
}

impl Scene {
    /// Index the current scene, including unsaved changes and the resident
    /// places. Rebuild this snapshot after structural or asset edits.
    pub fn asset_index(&self) -> Result<AssetIndex> {
        AssetIndex::collect(self.stack(), self.stage(), self.registry(), Scan::Inspect)
    }
}

#[derive(Debug, Default)]
pub struct ProjectAssets {
    pub scenes: BTreeMap<String, AssetIndex>,
    /// Keep usable scenes available while the user fixes another.
    pub failed: BTreeMap<String, String>,
}

impl ProjectAssets {
    pub fn users(&self, path: &Path) -> BTreeMap<&str, Impact> {
        self.scenes
            .iter()
            .filter_map(|(name, scene)| {
                (!scene.uses_file(path).is_empty())
                    .then(|| (name.as_str(), scene.affected_by_file(path)))
            })
            .collect()
    }
}

impl Project {
    /// Enumerate scenes using the same <folder>/<folder>.scene.ron convention as
    /// Project::scene. Ignore asset directories and incomplete imports.
    pub fn scene_files(&self) -> Result<BTreeMap<String, PathBuf>> {
        let mut files = BTreeMap::new();
        for item in std::fs::read_dir(&self.scenes_dir)
            .with_context(|| self.scenes_dir.display().to_string())?
        {
            let path = item?.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let file = self.scene(name);
            if file.is_file() {
                files.insert(name.to_owned(), file);
            }
        }
        Ok(files)
    }

    pub fn asset_index(&self, reg: &Registry) -> Result<ProjectAssets> {
        let mut result = ProjectAssets::default();
        for (name, path) in self.scene_files()? {
            match AssetIndex::read(&path, reg) {
                Ok(index) => {
                    result.scenes.insert(name, index);
                }
                Err(error) => {
                    result
                        .failed
                        .insert(name, format!("{}: {error:#}", path.display()));
                }
            }
        }
        Ok(result)
    }
}
