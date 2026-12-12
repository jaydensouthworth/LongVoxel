//! File I/O and transitive queries live on the dock's worker. Only the
//! visible result list and the filter stay on the window thread.
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use voxel_scene::assets::{Asset, AssetIndex, FileRole, Impact, ProjectAssets};
use voxel_scene::{IdText, Project, Scene};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Query {
    Definitions(String),
    Users(String, Asset),
    Files,
    File(PathBuf),
    Problems,
}
#[derive(Clone, Debug)]
pub(super) enum Target {
    Page(Query),
    Entity(IdText),
    Scene,
    Note,
}
#[derive(Clone)]
pub(super) struct Row {
    pub owner: String,
    pub kind: String,
    pub label: String,
    pub detail: String,
    pub target: Target,
    search: String,
}
impl Row {
    fn new(owner: &str, kind: &str, label: &str, detail: &str, target: Target) -> Self {
        Self {
            owner: owner.into(),
            kind: kind.into(),
            label: label.into(),
            detail: detail.into(),
            target,
            search: format!("{owner} {kind} {label} {detail}").to_lowercase(),
        }
    }

    pub fn matches(&self, tokens: &[&str]) -> bool {
        tokens.iter().all(|word| self.search.contains(word))
    }
}

#[derive(Default)]
pub(super) struct Page {
    pub title: String,
    pub rows: Vec<Row>,
    pub scenes: usize,
    pub issues: usize,
    pub active: String,
}

struct Catalog {
    active: String,
    root: PathBuf,
    sources: ProjectAssets,
    files: BTreeMap<PathBuf, (BTreeSet<String>, BTreeSet<FileRole>)>,
    issues: Vec<Row>,
}
fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
impl Catalog {
    fn new(active: String, root: PathBuf, sources: ProjectAssets) -> Self {
        let mut catalog = Self {
            active,
            root,
            sources,
            files: BTreeMap::new(),
            issues: Vec::new(),
        };
        for (scene, message) in &catalog.sources.failed {
            catalog.issues.push(Row::new(
                scene,
                "error",
                message,
                "scan failed",
                Target::Note,
            ));
        }
        for (scene, index) in &catalog.sources.scenes {
            for (path, uses) in &index.files {
                let (owners, roles) = catalog.files.entry(path.clone()).or_default();
                owners.insert(scene.clone());
                roles.extend(uses.iter().map(|u| u.role));
            }
            for warning in &index.warnings {
                catalog
                    .issues
                    .push(Row::new(scene, "warning", warning, "review", Target::Scene));
            }
            for (path, file) in index.missing() {
                let kind = if file.role.authoring_only() {
                    "source"
                } else {
                    "missing"
                };
                let label = path
                    .strip_prefix(&catalog.root)
                    .unwrap_or(path)
                    .to_string_lossy();
                let detail = file
                    .asset
                    .as_ref()
                    .map(|a| format!("{} {}", a.kind, a.name))
                    .unwrap_or_else(|| format!("{:?}", file.role));
                catalog.issues.push(Row::new(
                    scene,
                    kind,
                    &label,
                    &detail,
                    Target::Page(Query::File(path.to_path_buf())),
                ));
            }
        }
        catalog
    }

    fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    fn impact(
        &self,
        rows: &mut Vec<Row>,
        owner: &str,
        index: &AssetIndex,
        impact: Impact,
        from: Option<&Asset>,
    ) {
        if impact.whole_scene {
            rows.push(Row::new(
                owner,
                "scene",
                owner,
                "entire layer",
                Target::Scene,
            ));
        }
        let direct = from
            .and_then(|a| index.definitions.get(a))
            .map(|d| d.entities.iter().collect::<BTreeSet<_>>())
            .unwrap_or_default();
        let start = rows.len();
        for id in impact.entities {
            let rel = if direct.contains(&id) {
                "direct"
            } else {
                "via dependency"
            };
            rows.push(Row::new(
                owner,
                "entity",
                &id.0,
                rel,
                Target::Entity(id.clone()),
            ));
        }
        if !direct.is_empty() && rows.len() - start > direct.len() {
            rows[start..].sort_by_key(|r| r.detail != "direct");
        }
        for key in impact.definitions {
            if from == Some(&key) {
                continue;
            }
            rows.push(Row::new(
                owner,
                &key.kind,
                &key.name,
                if from.is_some() {
                    "depends on this"
                } else {
                    "uses file"
                },
                Target::Page(Query::Users(owner.to_owned(), key.clone())),
            ));
        }
        if let Some(key) = from {
            for (path, uses) in &index.files {
                if let Some(file) = uses.iter().find(|u| u.asset.as_ref() == Some(key)) {
                    rows.push(Row::new(
                        owner,
                        "file",
                        &self.relative(path),
                        &format!("{:?}", file.role),
                        Target::Page(Query::File(path.clone())),
                    ));
                }
            }
            if let Some(d) = index.definitions.get(key) {
                for used in &d.uses {
                    rows.push(Row::new(
                        owner,
                        &used.kind,
                        &used.name,
                        "requires",
                        Target::Page(Query::Users(owner.to_owned(), used.clone())),
                    ));
                }
                if let Some(path) = d
                    .defined_in
                    .as_ref()
                    .filter(|path| index.files.contains_key(*path))
                {
                    rows.push(Row::new(
                        owner,
                        "layer",
                        &self.relative(path),
                        "defined in",
                        Target::Page(Query::File(path.clone())),
                    ));
                }
            }
        }
    }

    fn page(&self, q: Query) -> Result<Page> {
        let count = self.sources.scenes.len();
        let mut rows = Vec::new();
        let owner = |s: String| if s.is_empty() { self.active.clone() } else { s };
        let get = |name: &str| {
            self.sources
                .scenes
                .get(name)
                .with_context(|| format!("No index for {name}. See problems"))
        };
        let title = match q {
            Query::Definitions(s) => {
                let s = owner(s);
                for (key, def) in &get(&s)?.definitions {
                    let file = def
                        .defined_in
                        .as_deref()
                        .map(name)
                        .unwrap_or_else(|| "unresolved".into());
                    rows.push(Row::new(
                        &s,
                        &key.kind,
                        &key.name,
                        &file,
                        Target::Page(Query::Users(s.clone(), key.clone())),
                    ));
                }
                format!("{s} / definitions")
            }
            Query::Users(s, key) => {
                let s = owner(s);
                let index = get(&s)?;
                let impact = index.affected_by(&key.kind, &key.name);
                if impact.definitions.is_empty() {
                    rows.push(Row::new(
                        &s,
                        "missing",
                        &key.name,
                        "unknown definition",
                        Target::Note,
                    ));
                }
                self.impact(&mut rows, &s, index, impact, Some(&key));
                format!("{s} / {} / {}", key.kind, key.name)
            }
            Query::Files => {
                for (path, (owners, roles)) in &self.files {
                    let scene = if owners.len() == 1 {
                        owners.first().unwrap().clone()
                    } else {
                        format!("{} scenes", owners.len())
                    };
                    let detail = roles
                        .iter()
                        .map(|r| format!("{r:?}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let mut r = Row::new(
                        &scene,
                        "file",
                        &self.relative(path),
                        &detail,
                        Target::Page(Query::File(path.clone())),
                    );
                    if owners.len() > 1 {
                        for id in owners {
                            r.search.push(' ');
                            r.search.push_str(&id.to_lowercase())
                        }
                    }
                    rows.push(r);
                }
                "project / inputs".into()
            }
            Query::File(path) => {
                let path = self.root.join(path);
                for (owner, impact) in self.sources.users(&path) {
                    let index = get(owner)?;
                    let at = rows.len();
                    self.impact(&mut rows, owner, index, impact, None);
                    if rows.len() == at {
                        rows.push(Row::new(owner, "scene", owner, "world data", Target::Scene));
                    }
                }
                format!("users / {}", self.relative(&path))
            }
            Query::Problems => {
                rows = self.issues.clone();
                "project / problems".into()
            }
        };
        Ok(Page {
            title,
            rows,
            active: self.active.clone(),
            issues: self.issues.len(),
            scenes: count,
        })
    }
}

pub(super) struct Worker {
    pub send: Sender<Query>,
    pub recv: Receiver<Result<Page>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Worker {
    pub fn new(scene: &Scene, query: Query) -> Result<Self> {
        let active_file = scene.root_file().to_path_buf();
        let active_name = scene.stage().name.clone();
        let plan = scene.plan_asset_index();
        let registry = scene.registry().clone();
        let (send, requests) = mpsc::channel::<Query>();
        let (results, recv) = mpsc::channel::<Result<Page>>();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel = stop.clone();
        std::thread::Builder::new()
            .name("lv-asset-index".into())
            .spawn(move || {
                let scan = || -> Result<Option<Catalog>> {
                    let mut sources = ProjectAssets::default();
                    let mut active = active_name;
                    let p = Project::find(&active_file);
                    let mut entries = BTreeMap::new();
                    let root = match p {
                        Ok(p) => {
                            match p.scene_files() {
                                Ok(files) => entries = files,
                                Err(e) => {
                                    sources.failed.insert("project".into(), format!("{e:#}"));
                                }
                            }
                            let path = active_file.canonicalize()?;
                            if let Some((name, _)) = entries
                                .iter()
                                .find(|(_, f)| f.canonicalize().as_ref().ok() == Some(&path))
                            {
                                active = name.to_owned();
                                entries.remove(&active);
                            } else if entries.contains_key(&active) {
                                active.insert(0, '*');
                            }
                            p.root
                        }
                        Err(e) => {
                            sources.failed.insert("project".into(), format!("{e:#}"));
                            active_file.parent().unwrap_or(Path::new(".")).to_owned()
                        }
                    };
                    let read =
                        |sources: &mut ProjectAssets, id: String, result: Result<AssetIndex>| {
                            match result {
                                Ok(index) => {
                                    sources.scenes.insert(id, index);
                                }
                                Err(e) => {
                                    sources.failed.insert(id, format!("{e:#}"));
                                }
                            }
                        };
                    read(&mut sources, active.clone(), plan.run());
                    for (name, path) in entries {
                        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                            return Ok(None);
                        }
                        read(&mut sources, name, AssetIndex::read(&path, &registry));
                    }
                    Ok(Some(Catalog::new(active, root, sources)))
                };
                match scan() {
                    Ok(Some(catalog)) => {
                        for q in requests {
                            if results.send(catalog.page(q)).is_err() {
                                break;
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let _ = results.send(Err(e));
                    }
                }
            })?;
        send.send(query).context("Asset worker stopped")?;
        Ok(Self { send, recv, stop })
    }
}
