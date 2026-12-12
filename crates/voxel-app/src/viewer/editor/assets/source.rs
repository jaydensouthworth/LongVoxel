//! Source selection in the Assets dock. A scan reads one directory and
//! never parses an asset. Keep a single pending destination when the
//! user navigates faster than the filesystem can respond.
use super::super::text::Line;
use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};
use voxel_scene::{import::MediaKind, Project, Scene};
use winit::keyboard::{KeyCode as K, ModifiersState as Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Any,
    Model,
    Media(MediaKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Back,
    Up,
    Root,
    Scenes,
    Layer,
    Home,
    Search,
    Hidden,
    Refresh,
    Select(usize),
}

pub enum Outcome {
    Stay,
    Close,
    File(String),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    search: String,
    pub kind: &'static str,
    pub directory: bool,
}

pub struct Picker {
    project: Option<PathBuf>,
    scenes: Option<PathBuf>,
    layer: PathBuf,
    home: Option<PathBuf>,
    dir: PathBuf,
    pub label: String,
    filter: Filter,
    scan: Option<Receiver<Result<List>>>,
    pending: Option<Job>,
    pub error: Option<String>,
    files: Vec<Entry>,
    visible: Vec<usize>,
    pub cursor: usize,
    pub offset: usize,
    pub page: usize,
    pub search: Line,
    pub typing: bool,
    pub hidden: bool,
}

struct Job {
    path: PathBuf,
    focus: Option<String>,
    filter: Filter,
}

struct List {
    dir: PathBuf,
    focus: Option<String>,
    entries: Vec<Entry>,
}

impl Filter {
    fn kind(self, path: &Path) -> Option<&'static str> {
        if let Some(media) = MediaKind::for_path(path) {
            return (self == Self::Any || self == Self::Media(media)).then_some(match media {
                MediaKind::Mesh => "GLB",
                MediaKind::Sound => "WAV",
            });
        }
        if matches!(self, Self::Media(_)) {
            return None;
        }
        if path.file_name()?.to_str()?.ends_with(".import.ron") {
            return Some("recipe");
        }
        let ext = path.extension()?;
        if ext.eq_ignore_ascii_case("vox") {
            Some("VOX")
        } else if ext.eq_ignore_ascii_case("obj") {
            Some("OBJ")
        } else {
            None
        }
    }
}

impl Job {
    fn read(self) -> Result<List> {
        let mut focus = self.focus;
        let mut path = self.path;
        // Tab on an existing or partly entered source goes straight to
        // its folder, with the closest matching filename highlighted.
        if !path.is_dir() && path.parent().is_some_and(Path::is_dir) {
            focus = path.file_name().and_then(|n| n.to_str()).map(str::to_owned);
            path.pop();
        }
        let dir = path
            .canonicalize()
            .with_context(|| format!("Cannot open {}", path.display()))?;
        let read = fs::read_dir(&dir).with_context(|| format!("Cannot list {}", dir.display()))?;
        let mut entries = Vec::new();
        for row in read {
            let row = row?;
            let Ok(name) = row.file_name().into_string() else {
                continue;
            };
            let ty = row.file_type()?;
            let path = row.path();
            let directory = ty.is_dir() || (ty.is_symlink() && path.is_dir());
            let kind = if directory {
                "dir"
            } else {
                if !ty.is_file() && !(ty.is_symlink() && path.is_file()) {
                    continue;
                }
                let Some(kind) = self.filter.kind(&path) else {
                    continue;
                };
                kind
            };
            entries.push(Entry {
                search: name.to_lowercase(),
                name,
                kind,
                directory,
            });
        }
        entries.sort_unstable_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| a.search.cmp(&b.search))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(List {
            dir,
            focus,
            entries,
        })
    }
}

impl Picker {
    pub fn new(scene: &Scene, text: &str, filter: Filter) -> Result<Self> {
        let layer_file = &scene.stack().layers()[scene.stack().target()].path;
        let layer = layer_file
            .parent()
            .context("Layer has no directory")?
            .to_owned();
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let project = Project::find(scene.root_file()).ok();
        let scenes = project.as_ref().map(|p| p.scenes_dir.clone());
        let project = project.map(|p| p.root);
        let text = text.trim();
        let initial = if text.is_empty() {
            scenes.as_ref().unwrap_or(&layer).clone()
        } else if let Some(rel) = text.strip_prefix("project://") {
            project
                .as_ref()
                .context("Open a project for project:// paths")?
                .join(rel)
        } else if let Some(rel) = text.strip_prefix("~/") {
            home.as_ref()
                .context("No home directory available")?
                .join(rel)
        } else {
            let path = layer.join(text);
            if Path::new(text).starts_with("assets") && !path.exists() {
                project.as_ref().map(|p| p.join(text)).unwrap_or(path)
            } else {
                path
            }
        };
        let mut picker = Self {
            project,
            scenes,
            layer,
            home,
            dir: initial.clone(),
            label: String::new(),
            filter,
            scan: None,
            pending: None,
            error: None,
            files: Vec::new(),
            visible: Vec::new(),
            cursor: 0,
            offset: 0,
            page: 5,
            search: Line::default(),
            typing: false,
            hidden: false,
        };
        picker.enter(initial, None)?;
        Ok(picker)
    }
    fn display(&self, path: &Path) -> String {
        if let Some(local) = self
            .project
            .as_ref()
            .and_then(|root| path.strip_prefix(root).ok())
        {
            format!("project://{}", local.display())
        } else {
            path.display().to_string()
        }
    }
    fn enter(&mut self, path: PathBuf, focus: Option<String>) -> Result<()> {
        self.cursor = 0;
        self.offset = 0;
        self.search = Line::default();
        self.typing = false;
        self.pending = Some(Job {
            path: path.clone(),
            focus,
            filter: self.filter,
        });
        self.dir = path;
        self.label = self.display(&self.dir);
        self.files.clear();
        self.visible.clear();
        self.error = None;
        self.start()
    }
    fn start(&mut self) -> Result<()> {
        if self.scan.is_some() {
            return Ok(());
        }
        let Some(job) = self.pending.take() else {
            return Ok(());
        };
        let (send, recv) = mpsc::channel();
        std::thread::Builder::new()
            .name("asset-directory".into())
            .spawn(move || {
                let _ = send.send(job.read());
            })?;
        self.scan = Some(recv);
        Ok(())
    }
    pub fn pending(&self) -> bool {
        self.scan.is_some()
    }
    pub fn poll(&mut self) -> bool {
        let Some(scan) = &self.scan else { return false };
        let result = match scan.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Directory reader stopped")),
        };
        self.scan = None;
        if self.pending.is_some() {
            if let Err(e) = self.start() {
                self.error = Some(e.to_string());
            }
            return true;
        }
        match result {
            Err(e) => self.error = Some(format!("{e:#}")),
            Ok(list) => {
                self.dir = list.dir;
                self.label = self.display(&self.dir);
                self.files = list.entries;
                if list.focus.as_ref().is_some_and(|f| f.starts_with('.')) {
                    self.hidden = true;
                }
                self.filter(list.focus.as_deref());
            }
        }
        true
    }
    fn filter(&mut self, focus: Option<&str>) {
        self.visible.clear();
        let query = self.search.text.to_lowercase();
        let words = query.split_whitespace().collect::<Vec<_>>();
        self.visible
            .extend(self.files.iter().enumerate().filter_map(|(i, row)| {
                ((self.hidden || !row.name.starts_with('.'))
                    && words.iter().all(|word| row.search.contains(word)))
                .then_some(i)
            }));
        self.cursor = focus
            .and_then(|f| {
                self.visible
                    .iter()
                    .position(|&i| self.files[i].name == f)
                    .or_else(|| {
                        let prefix = f.to_lowercase();
                        self.visible
                            .iter()
                            .position(|&i| self.files[i].search.starts_with(&prefix))
                    })
            })
            .unwrap_or(0);
        self.layout(self.page);
    }
    pub fn layout(&mut self, page: usize) {
        self.page = page.max(1);
        self.cursor = self.cursor.min(self.visible.len().saturating_sub(1));
        self.offset = self
            .offset
            .clamp((self.cursor + 1).saturating_sub(self.page), self.cursor)
            .min(self.visible.len().saturating_sub(self.page));
    }
    pub fn step(&mut self, by: isize) {
        self.cursor = self.cursor.saturating_add_signed(by);
        self.layout(self.page);
    }
    pub fn len(&self) -> usize {
        self.visible.len()
    }
    pub fn entry(&self, index: usize) -> Option<&Entry> {
        self.visible.get(index).map(|&i| &self.files[i])
    }
    fn destination(&self, op: Op) -> Option<&Path> {
        match op {
            Op::Root => self.project.as_deref(),
            Op::Scenes => self.scenes.as_deref(),
            Op::Layer => Some(&self.layer),
            Op::Home => self.home.as_deref(),
            Op::Up => self.dir.parent(),
            Op::Refresh => Some(&self.dir),
            _ => None,
        }
    }
    pub fn available(&self, op: Op) -> bool {
        self.destination(op).is_some()
    }
    pub fn current(&self, op: Op) -> bool {
        matches!(op, Op::Root | Op::Layer | Op::Scenes | Op::Home)
            && self.destination(op) == Some(&self.dir)
    }
    pub fn act(&mut self, op: Op) -> Result<Outcome> {
        match op {
            Op::Back => return Ok(Outcome::Close),
            Op::Search => {
                self.typing = true;
                self.search.select_all();
            }
            Op::Hidden => {
                self.hidden = !self.hidden;
                self.filter(None);
            }
            Op::Select(i) => {
                let Some(row) = self.entry(i) else {
                    return Ok(Outcome::Stay);
                };
                let path = self.dir.join(&row.name);
                if row.directory {
                    self.enter(path, None)?
                } else {
                    return Ok(Outcome::File(self.display(&path)));
                }
            }
            _ => {
                if let Some(dir) = self.destination(op) {
                    let focus = match op {
                        Op::Up => self
                            .dir
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(str::to_owned),
                        Op::Refresh => self.entry(self.cursor).map(|r| r.name.clone()),
                        _ => None,
                    };
                    self.enter(dir.to_owned(), focus)?
                }
            }
        }
        Ok(Outcome::Stay)
    }
    pub fn key(&mut self, key: K, text: Option<&str>, mods: Mods) -> Result<Outcome> {
        use K::*;
        let ctrl = mods.control_key();
        let op = match key {
            ArrowUp => {
                self.step(-1);
                None
            }
            ArrowDown => {
                self.step(1);
                None
            }
            KeyP | KeyN if ctrl => {
                self.step(if key == KeyP { -1 } else { 1 });
                None
            }
            PageDown | PageUp => {
                self.step(if key == PageDown {
                    self.page as isize
                } else {
                    -(self.page as isize)
                });
                None
            }
            Enter | NumpadEnter => Some(Op::Select(self.cursor)),
            Escape if self.typing || !self.search.text.is_empty() => {
                self.typing = false;
                self.search = Line::default();
                self.filter(None);
                None
            }
            Escape => Some(Op::Back),
            Tab if self.typing => {
                self.typing = false;
                None
            }
            Tab => Some(Op::Back),
            KeyF if ctrl => Some(Op::Search),
            _ if self.typing => {
                let old = self.search.text.clone();
                self.search.edit(key, text, mods)?;
                if old != self.search.text {
                    self.filter(None);
                }
                None
            }
            Slash => Some(Op::Search),
            KeyJ => {
                self.step(1);
                None
            }
            KeyK => {
                self.step(-1);
                None
            }
            End | KeyG if key == End || mods.shift_key() => {
                self.step(isize::MAX);
                None
            }
            Home | KeyG => {
                self.step(isize::MIN);
                None
            }
            KeyH if mods.shift_key() => Some(Op::Home),
            ArrowLeft | KeyH | Backspace => Some(Op::Up),
            ArrowRight | KeyL => Some(Op::Select(self.cursor)),
            KeyP => Some(Op::Root),
            KeyS => Some(Op::Scenes),
            KeyA => Some(Op::Layer),
            Period => Some(Op::Hidden),
            KeyR => Some(Op::Refresh),
            _ => None,
        };
        if let Some(op) = op {
            self.act(op)
        } else {
            Ok(Outcome::Stay)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacements_cannot_change_file_family() {
        let model = Filter::Model;
        let sound = Filter::Media(MediaKind::Sound);
        let mesh = Filter::Media(MediaKind::Mesh);
        for (file, allowed) in [
            ("thing.OBJ", model),
            ("part.vox", model),
            ("mesh.import.ron", model),
            ("walk.wav", sound),
            ("walk.WAVE", sound),
            ("courier.GLB", mesh),
        ] {
            for filter in [Filter::Any, model, sound, mesh] {
                assert_eq!(
                    filter.kind(Path::new(file)).is_some(),
                    filter == allowed || filter == Filter::Any,
                    "{file}: {filter:?}"
                );
            }
        }
        for wrong in [
            "README.md",
            "compiled.lvm",
            "preview.png",
            "old.wav.source.ron",
        ] {
            assert!(Filter::Any.kind(Path::new(wrong)).is_none());
        }
    }
}
