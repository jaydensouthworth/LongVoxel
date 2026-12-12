//! The project library includes source files before their first import.
//! Keep all filesystem access and dependency walks off the UI thread.
use super::super::{
    asset_search::{Catalog, Key},
    gallery::Filter,
    icons::Icon,
    project,
};
use super::{order::SortIndex, Bookmarks, Id};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver},
    Arc,
};
use voxel_scene::{assets::FileRole, Scene};

pub(super) struct Worker {
    pub rx: Receiver<Result<Index>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Worker {
    pub fn start(scene: &Scene, previous: Arc<Entries>) -> Result<Self> {
        let scan = project::Scan::new(scene);
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = cancelled.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("lv-project-library".into())
            .spawn(move || {
                let load = || -> Result<Option<Index>> {
                    let Some(snapshot) = scan.read(&cancel)? else {
                        return Ok(None);
                    };
                    let mut next = Index::scan(snapshot, &cancel);
                    // Users can keep marking items while the scan runs. Resolve
                    // all *possible* marks here, then apply the latest bits on the UI.
                    next.remap.reserve_exact(previous.len());
                    for row in previous.iter() {
                        if cancel.load(Ordering::Relaxed) {
                            return Ok(None);
                        }
                        next.remap
                            .push(next.lookup(&row.name, row.identity()).unwrap_or(usize::MAX));
                    }
                    Ok(Some(next))
                };
                if let Some(result) = load().transpose() {
                    if !cancel.load(Ordering::Relaxed) {
                        let _ = tx.send(result);
                    }
                }
            })?;
        Ok(Self { rx, cancelled })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Definition {
        kind: String,
        owner: String,
        filter: Option<Filter>,
    },
    Scene(String),
    Source,
    Cooked,
    Layer,
    File,
}

pub(super) struct Entry {
    pub item: Item,
    pub name: String,
    pub path: String,
    pub file: PathBuf,
    pub kind: String,
    pub current: bool,
    pub missing: bool,
    pub linked: bool,
    pub uses: usize,
    pub size: Option<u64>,
    pub modified: Option<std::time::SystemTime>,
    pub folder: usize,
}

fn filter(kind: &str) -> Option<Filter> {
    Some(match kind {
        "model" => Filter::Models,
        "template" => Filter::Prefabs,
        "mesh" => Filter::Meshes,
        "sound" => Filter::Sounds,
        "rig" => Filter::Rigs,
        "material" => Filter::Materials,
        _ => return None,
    })
}

type Identity<'a> = (&'a str, Option<(&'a str, &'a str)>);

impl Entry {
    fn identity(&self) -> Identity<'_> {
        let asset = match &self.item {
            Item::Definition { kind, .. } => Some((kind.as_str(), self.name.as_str())),
            _ => None,
        };
        (&self.path, asset)
    }

    pub fn id(&self) -> Id {
        let asset = match &self.item {
            Item::Definition { kind, .. } => Some((kind.clone(), self.name.clone())),
            _ => None,
        };
        Id {
            path: self.path.clone(),
            asset,
        }
    }

    pub fn icon(&self) -> (Icon, super::super::draw::Color) {
        use super::super::draw::{ACCENT, BLUE, GOLD, MUTED, PURPLE};
        match &self.item {
            Item::Definition {
                filter: Some(kind), ..
            } => kind.icon(),
            Item::Scene(_) => (Icon::World, ACCENT),
            Item::Layer => (Icon::Layers, PURPLE),
            Item::Source => (Icon::Import, GOLD),
            Item::Cooked => (Icon::Cube, BLUE),
            _ => (Icon::Link, MUTED),
        }
    }

    fn aliases(&self) -> String {
        match &self.item {
            Item::Definition {
                filter: Some(k), ..
            } => k.aliases().into(),
            Item::Definition { kind, .. } => kind.to_lowercase(),
            Item::Scene(_) => "scene scenes".into(),
            Item::Layer => "layer layers".into(),
            _ => file_kind(&self.file)
                .map_or("file", |(_, _, aliases)| aliases)
                .into(),
        }
    }

    fn states(&self) -> String {
        let mut result = String::new();
        let state = match self.item {
            Item::Definition { .. } => "definition asset",
            Item::Scene(_) => "scene file",
            Item::Source => "source file",
            Item::Cooked => "cooked file",
            Item::Layer => "layer file",
            Item::File => "file",
        };
        result.push_str(state);
        if matches!(
            &self.item,
            Item::Definition {
                filter: Some(_),
                ..
            }
        ) {
            result.push_str(if self.uses == 0 { " unused" } else { " used" });
        }
        if self.current {
            result.push_str(" current");
        }
        if self.missing {
            result.push_str(" missing");
        }
        if self.linked {
            result.push_str(" linked");
        }
        if self.item == Item::Source && !self.linked {
            result.push_str(" unlinked");
        }
        result
    }
}

#[derive(Default)]
pub(super) struct Folder {
    pub path: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub count: usize,
}

// Review lists and collection writes hold the same immutable rows even
// when the visible project has already refreshed.
#[derive(Default)]
pub(super) struct Entries(Vec<Entry>);
impl std::ops::Deref for Entries {
    type Target = [Entry];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for Entries {
    fn drop(&mut self) {
        if self.len() > 4096 {
            let rows = std::mem::take(&mut self.0);
            let _ = std::thread::Builder::new()
                .name("lv-retire-rows".into())
                .spawn(move || drop(rows));
        }
    }
}

#[derive(Default)]
pub(super) struct Index {
    pub rows: Arc<Entries>,
    pub remap: Vec<usize>,
    pub sort: SortIndex,
    pub importable: super::marks::Marks,
    pub duplicates: super::marks::Marks,
    pub catalog: Catalog,
    pub folders: Vec<Folder>,
    pub preferences: Option<PathBuf>,
    pub bookmarks: Bookmarks,
    pub saved: Arc<super::storage::Collections>,
    pub saving: Option<super::storage::Write>,
    pub write_error: Option<String>,
    pub saved_error: Option<String>,
    pub warnings: Vec<String>,
}

fn short(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

// Keep revisions for Undo on disk. A managed WAV or GLB is a cooked
// artifact even though it has the same extension as its original input.
fn managed_output(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|p| p.to_str()),
        Some("mesh.glb" | "sound.wav" | "model.lvm")
    ) && path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .is_some_and(|dir| dir == "imports")
        && path.with_extension("source.ron").is_file()
}

fn file_kind(path: &Path) -> Option<(Item, &'static str, &'static str)> {
    let file = path.file_name()?.to_str()?.to_ascii_lowercase();
    if file.ends_with(".import.ron") {
        return Some((Item::Source, "recipe", "source recipe import"));
    }
    if file.ends_with(".scene.ron") {
        return Some((Item::Layer, "scene", "scene scenes layer"));
    }
    if file.ends_with(".layer.ron") || file.ends_with(".defs.ron") {
        return Some((Item::Layer, "layer", "layer layers"));
    }
    Some(match file.rsplit_once('.')?.1 {
        "vox" => (Item::Source, "VOX", "source vox model voxel"),
        "obj" => (Item::Source, "OBJ", "source obj model voxel"),
        "glb" => (Item::Source, "GLB", "source glb mesh"),
        "wav" => (Item::Source, "WAV", "source wav sound audio"),
        "lvm" => (Item::Cooked, "LVM", "lvm model voxel"),
        "mtl" => (Item::File, "MTL", "mtl file"),
        _ => return None,
    })
}

#[derive(Default)]
struct File {
    scene: Option<String>,
    current: bool,
    uses: usize,
    layer: bool,
    linked: bool,
}

impl Index {
    fn scan(snapshot: project::Snapshot, cancel: &AtomicBool) -> Self {
        let project::Snapshot {
            active,
            root,
            project,
            documents,
            sources,
        } = snapshot;
        let mut index = Self::default();
        for (id, issue) in sources.failed {
            index.warnings.push(format!("{id} / {issue}"));
        }
        let mut files = BTreeMap::<PathBuf, File>::new();
        for (id, path) in documents {
            let file = files.entry(path).or_default();
            file.current = id == active;
            file.scene = Some(id);
        }
        let mut definitions = HashMap::new();
        let mut rows = Vec::new();
        for (owner, mut scan) in sources.scenes {
            let current = owner == active;
            for (path, links) in std::mem::take(&mut scan.files) {
                if links
                    .iter()
                    .all(|u| u.role.directory() || u.role == FileRole::ImportMetadata)
                {
                    continue;
                }
                let file = files.entry(path).or_default();
                file.uses += links.len();
                file.linked = true;
                file.current |= current;
                file.layer |= links
                    .iter()
                    .any(|u| matches!(u.role, FileRole::SceneLayer | FileRole::Template));
            }
            for (asset, definition) in &scan.definitions {
                let Some(source) = &definition.defined_in else {
                    continue;
                };
                let key = (source.clone(), asset.kind.clone(), asset.name.clone());
                let uses = scan.direct_use_count(asset);
                if let Some(&row) = definitions.get(&key) {
                    let existing: &mut Entry = &mut rows[row];
                    if current {
                        if let Item::Definition { owner: first, .. } = &mut existing.item {
                            first.clone_from(&owner);
                        }
                        existing.current = true;
                    }
                    existing.uses += uses;
                    continue;
                }
                definitions.insert(key, rows.len());
                let path = short(&root, source);
                let filter = filter(&asset.kind);
                let kind = if asset.kind == "template" {
                    "prefab".into()
                } else {
                    asset.kind.clone()
                };
                rows.push(Entry {
                    name: asset.name.clone(),
                    path,
                    file: source.clone(),
                    item: Item::Definition {
                        kind: asset.kind.clone(),
                        owner: owner.clone(),
                        filter,
                    },
                    kind,
                    current,
                    missing: false,
                    linked: true,
                    uses,
                    size: None,
                    modified: None,
                    folder: 0,
                });
            }
            if cancel.load(Ordering::Relaxed) {
                return index;
            }
        }
        let mut roots = vec![];
        if let Some(p) = &project {
            roots.push(p.scenes_dir.clone());
            let assets = p.root.join("assets");
            if assets.is_dir() {
                roots.push(assets);
            }
            let prefs = p.cache_dir.join("editor/project-library.ron");
            if prefs.is_file() {
                match Bookmarks::read(&prefs) {
                    Ok(b) => index.bookmarks = b,
                    Err(e) => index.warnings.push(format!("Library bookmarks / {e:#}")),
                }
            }
            index.preferences = Some(prefs);
        } else {
            roots.push(root.clone());
        }
        let mut visited = HashSet::new();
        while let Some(folder) = roots.pop() {
            if cancel.load(Ordering::Relaxed) {
                return index;
            }
            if project.as_ref().is_some_and(|p| folder == p.cache_dir)
                || !visited.insert(folder.clone())
            {
                continue;
            }
            let entries = match std::fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(e) => {
                    index
                        .warnings
                        .push(format!("{} / {e}", short(&root, &folder)));
                    continue;
                }
            };
            for item in entries {
                if cancel.load(Ordering::Relaxed) {
                    return index;
                }
                let (path, ty) = match item.and_then(|e| Ok((e.path(), e.file_type()?))) {
                    Ok(v) => v,
                    Err(e) => {
                        index
                            .warnings
                            .push(format!("{} / {e}", short(&root, &folder)));
                        continue;
                    }
                };
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if name.starts_with('.') || ty.is_symlink() {
                    continue;
                }
                if ty.is_dir() {
                    if !name.ends_with(".edits")
                        && !matches!(name.as_ref(), "target" | "node_modules" | "screenshots")
                    {
                        roots.push(path);
                    }
                } else if ty.is_file() && file_kind(&path).is_some() && !managed_output(&path) {
                    files.entry(path).or_default();
                }
            }
        }
        for (file, info) in files {
            if cancel.load(Ordering::Relaxed) {
                return index;
            }
            let (item, kind, _) = if let Some(id) = info.scene {
                (Item::Scene(id), "scene", "scene scenes")
            } else if info.layer {
                (Item::Layer, "layer", "layer layers")
            } else {
                file_kind(&file).unwrap_or((Item::File, "file", "file"))
            };
            let item = if item == Item::Source && managed_output(&file) {
                Item::Cooked
            } else {
                item
            };
            let name = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let path = short(&root, &file);
            let meta = file.metadata().ok();
            let size = meta.as_ref().map(|m| m.len());
            let modified = meta.and_then(|m| m.modified().ok());
            rows.push(Entry {
                name,
                path,
                file,
                item,
                kind: kind.into(),
                current: info.current,
                missing: size.is_none(),
                linked: info.linked,
                uses: info.uses,
                size,
                modified,
                folder: 0,
            });
        }
        index.organize(rows);
        if let Err(err) = index.load_sets() {
            let warning = format!("Cannot read saved collections / {err:#}");
            index.saved_error = Some(warning.clone());
            index.warnings.push(warning);
        }
        index
    }
}

impl Index {
    fn organize(&mut self, mut rows: Vec<Entry>) {
        let mut by_path = BTreeSet::new();
        for row in &rows {
            let mut path = row.path.as_str();
            while let Some((parent, _)) = path.rsplit_once('/') {
                if parent.is_empty() || !by_path.insert(parent) {
                    break;
                }
                path = parent;
            }
        }
        self.folders.push(Folder::default());
        let mut lookup = HashMap::from([("", 0)]);
        for path in by_path {
            let at = self.folders.len();
            let parent = path.rsplit_once('/').map_or(0, |(p, _)| lookup[p]);
            self.folders[parent].children.push(at);
            self.folders.push(Folder {
                path: path.to_owned(),
                parent: Some(parent),
                ..Folder::default()
            });
            lookup.insert(path, at);
        }
        let locations = rows
            .iter()
            .map(|row| {
                row.path
                    .rsplit_once('/')
                    .map_or(0, |(path, _)| lookup[path])
            })
            .collect::<Vec<_>>();
        drop(lookup);
        for (row, folder) in rows.iter_mut().zip(locations) {
            row.folder = folder;
            self.folders[folder].count += 1;
        }
        for at in (1..self.folders.len()).rev() {
            let parent = self.folders[at].parent.unwrap();
            self.folders[parent].count += self.folders[at].count;
        }
        // Common names like "idle.wav" may occur in thousands of folders.
        // Use identity as the tie-breaker for equal folded names.
        rows.sort_unstable_by(|a, b| a.identity().cmp(&b.identity()));
        rows.sort_by_cached_key(|row| row.name.to_lowercase());
        let mut items = rows
            .iter()
            .enumerate()
            .map(|(i, r)| (i, r, Key::new(&r.name, &r.path)))
            .peekable();
        let mut same = false;
        while let Some((i, row, key)) = items.next() {
            let next = items.peek().is_some_and(|(_, _, next)| key.same_name(next));
            let mut states = row.states();
            if same || next {
                self.duplicates.insert(i);
                states.push_str(" duplicate");
            }
            if row.item == Item::Source && !row.linked && !row.missing {
                self.importable.insert(i);
            }
            self.catalog.push(key, row.aliases(), states);
            same = next;
        }
        self.sort = SortIndex::new(&rows);
        self.rows = Arc::new(Entries(rows));
    }

    pub fn folder(&self, path: &str) -> usize {
        self.folders
            .binary_search_by(|f| f.path.as_str().cmp(path))
            .unwrap_or(0)
    }

    pub fn find(&self, id: &Id) -> Option<usize> {
        let asset = id
            .asset
            .as_ref()
            .map(|(kind, name)| (kind.as_str(), name.as_str()));
        let name = asset.map_or_else(
            || id.path.rsplit('/').next().unwrap_or_default(),
            |(_, name)| name,
        );
        self.lookup(name, (&id.path, asset))
    }

    fn lookup(&self, name: &str, key: Identity<'_>) -> Option<usize> {
        let range = self.catalog.equal_names(&name.to_lowercase());
        let start = range.start;
        self.rows[range]
            .binary_search_by(|row| row.identity().cmp(&key))
            .ok()
            .map(|at| start + at)
    }
}

// Replacing or cancelling an index can otherwise free hundreds of thousands
// of small strings on the render thread. A failed spawn simply drops inline.
impl Drop for Index {
    fn drop(&mut self) {
        while self.saving.is_some() {
            if let Err(e) = self.finish_save() {
                eprintln!("Cannot save project collections / {e:#}");
            }
        }
        if self.rows.len() > 4096 {
            let buffers = (
                std::mem::take(&mut self.catalog),
                std::mem::take(&mut self.folders),
                std::mem::take(&mut self.saved),
            );
            let _ = std::thread::Builder::new()
                .name("lv-retire-library".into())
                .spawn(move || drop(buffers));
        }
    }
}
