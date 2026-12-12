//! Browse both authored definitions and files yet to be imported. The panel
//! survives dock switches, so visiting a source never loses the search.
mod batch;
mod index;
mod input;
mod marks;
mod order;
mod sets;
mod storage;
#[cfg(test)]
mod tests;
mod view;
use super::{asset_search::Results, Detail, State};
use anyhow::{Context, Result};
pub(super) use batch::BatchOp;
use index::{Entry, Index, Item, Worker};
pub(super) use order::Order;
use serde::{Deserialize, Serialize};
pub(super) use sets::{NameOp, SetOp};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use voxel_scene::Scene;

#[derive(Clone, Debug, Serialize, Deserialize, PartialOrd, Ord, PartialEq, Eq)]
struct Id {
    path: String,
    asset: Option<(String, String)>,
}

#[derive(Default, Serialize, Deserialize)]
struct Bookmarks {
    pinned: BTreeSet<Id>,
    recent: Vec<Id>,
}

impl Bookmarks {
    fn read(path: &Path) -> Result<Self> {
        Ok(ron::from_str(&std::fs::read_to_string(path)?)?)
    }
}

fn save_cache(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("Missing cache directory")?;
    std::fs::create_dir_all(parent)?;
    let buf = ron::to_string(value)?;
    let tmp = path.with_extension(format!("ron.{}.tmp", std::process::id()));
    std::fs::write(&tmp, buf)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(tmp);
        return Err(err.into());
    }
    Ok(())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) enum Scope {
    #[default]
    All,
    Pinned,
    Recent,
    Marked,
    Collection(String),
    Imported,
    Folder(String),
}

#[derive(Clone, Default)]
struct Location {
    scope: Scope,
    order: Order,
    query: String,
    selected: usize,
    offset: usize,
    left: bool,
    side_cursor: usize,
    side_offset: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Open,
    Search,
    Step(isize),
    Side(bool),
    Local,
    Back,
    Forward,
    Parent,
    Folder(usize),
    Select(usize),
    Toggle(usize),
    Range(usize),
    MarkAll,
    ClearMarks,
    Review,
    Sets(SetOp),
    FinishName(bool),
    Batch(BatchOp),
    Choose(usize),
    Enter,
    Reveal,
    References,
    Pin,
    Refresh,
    SortMenu(Option<Order>),
    Sort(Order),
    Copy,
    Locate,
    Warnings,
}

#[derive(Default)]
pub(super) struct Library {
    index: Index,
    worker: Option<Worker>,
    refresh_pending: bool,
    revision: Option<(u64, u64)>,
    source: Option<PathBuf>,
    error: Option<String>,
    view: Location,
    before: Vec<Location>,
    after: Vec<Location>,
    result: Vec<usize>,
    ranks: Results,
    pub(super) sort_menu: Option<Order>,
    sort_mask: marks::Marks,
    pins: HashSet<usize>,
    marks: marks::Marks,
    anchor: Option<usize>,
    imported: Vec<voxel_scene::assets::Asset>,
    review: Option<batch::Review>,
    chooser: Option<sets::Chooser>,
    recent: Vec<usize>,
    page: usize,
    side_page: usize,
    side: Vec<Scope>,
    side_width: f32,
    details_width: f32,
    row_height: f32,
}

impl State {
    pub(super) fn library_open(&self) -> bool {
        self.playing.is_none() && matches!(self.detail, Some(Detail::Library))
    }
}

impl Library {
    pub(super) fn query(&self) -> &str {
        &self.view.query
    }

    pub(super) fn position(&self) -> (usize, usize) {
        (self.view.selected, self.view.offset)
    }

    pub(super) fn restore_position(&mut self, (row, offset): (usize, usize)) {
        self.view.selected = row.min(self.result.len().saturating_sub(1));
        self.view.offset = offset;
        self.scroll(false, 0);
    }

    fn start(&mut self, scene: &Scene, force: bool) -> Result<()> {
        let file = scene.root_file();
        let version = (scene.definitions_revision(), scene.inspection_revision());
        if self.source.as_deref() != Some(file) {
            *self = Self::default();
            self.source = Some(file.into());
        }
        if force || self.revision != Some(version) {
            if self.index.saving.is_some() {
                self.refresh_pending = true;
                return Ok(());
            }
            self.worker = Some(Worker::start(scene, self.index.rows.clone())?);
            self.revision = Some(version);
            self.error = None;
        }
        Ok(())
    }

    pub(super) fn poll(&mut self, scene: &Scene, visible: bool) -> bool {
        let saved = self.index.save_ready();
        if saved {
            if let Err(e) = self.index.finish_save() {
                let message = format!("Could not save collections / {e:#}");
                self.index.write_error = Some(message.clone());
                self.error = Some(message);
                self.check_collection();
                self.populate(None);
            }
        }
        if self.index.saving.is_some() {
            return saved && visible;
        }
        let refresh = std::mem::take(&mut self.refresh_pending);
        if refresh
            || visible
                && self
                    .revision
                    .is_some_and(|r| r.0 != scene.definitions_revision())
        {
            if let Err(e) = self.start(scene, refresh) {
                self.error = Some(e.to_string());
                self.revision = None;
            }
            return true;
        }
        let Some(worker) = &self.worker else {
            return saved && visible;
        };
        let result = match worker.rx.try_recv() {
            Ok(index) => index,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Project worker stopped")),
            Err(TryRecvError::Empty) => return false,
        };
        self.worker = None;
        match result {
            Ok(mut index) => {
                let keep = self.selected().map(Entry::id);
                // A star can change while a refresh is in progress. Retain
                // the freshest in-memory preferences for this document.
                if self.index.preferences.is_some() && self.index.preferences == index.preferences {
                    index.bookmarks = std::mem::take(&mut self.index.bookmarks);
                }
                self.marks.remap(&index.remap);
                index.remap = Vec::new();
                self.index = index;
                self.check_collection();
                self.sync_marks();
                if matches!(&self.view.scope, Scope::Folder(path) if self.index.folder(path) == 0) {
                    self.view.scope = Scope::All;
                }
                self.populate(keep.as_ref());
            }
            Err(err) => self.error = Some(format!("{err:#}")),
        }
        visible
    }

    fn check_collection(&mut self) {
        if matches!(&self.view.scope, Scope::Collection(name) if !self.index.saved.contains_key(name))
        {
            self.view.scope = Scope::All;
        }
        self.rebuild_chooser(None);
    }

    fn sync_marks(&mut self) {
        let index = &self.index;
        self.pins = index
            .bookmarks
            .pinned
            .iter()
            .filter_map(|id| index.find(id))
            .collect();
        self.recent = index
            .bookmarks
            .recent
            .iter()
            .filter_map(|id| index.find(id))
            .collect();
    }

    fn persist(&mut self) {
        self.sync_marks();
        if let Some(path) = self.index.preferences.as_ref() {
            if let Err(e) = save_cache(path, &self.index.bookmarks) {
                self.error = Some(format!("Cannot save project bookmarks / {e}"));
            }
        }
    }

    fn mark(&mut self, pin: bool) {
        let Some(id) = self.selected().map(Entry::id) else {
            return;
        };
        let b = &mut self.index.bookmarks;
        if pin {
            if !b.pinned.remove(&id) {
                b.pinned.insert(id.clone());
            }
        } else {
            b.recent.retain(|v| *v != id);
            b.recent.insert(0, id.clone());
            b.recent.truncate(40);
        }
        self.persist();
        if matches!(self.view.scope, Scope::Pinned | Scope::Recent) {
            self.populate(Some(&id));
        }
    }

    fn selected(&self) -> Option<&Entry> {
        self.result
            .get(self.view.selected)
            .map(|&i| &self.index.rows[i])
    }

    fn folder(&self) -> usize {
        if let Scope::Folder(path) = &self.view.scope {
            self.index.folder(path)
        } else {
            0
        }
    }

    fn scope(&self, folder: usize) -> Scope {
        if folder == 0 {
            Scope::All
        } else {
            Scope::Folder(self.index.folders[folder].path.clone())
        }
    }

    fn sidebar(&mut self) {
        self.side.clear();
        self.side.extend([Scope::All, Scope::Pinned, Scope::Recent]);
        if !self.marks.is_empty() || self.view.scope == Scope::Marked {
            self.side.push(Scope::Marked);
        }
        if !self.imported.is_empty() {
            self.side.push(Scope::Imported);
        }
        if matches!(self.view.scope, Scope::Collection(_)) {
            self.side.push(self.view.scope.clone());
        }
        if let Some(folder) = self.index.folders.get(self.folder()) {
            if let Some(parent) = folder.parent {
                self.side.push(self.scope(parent));
            }
            for &sub in &folder.children {
                self.side.push(self.scope(sub));
            }
        }
    }

    fn populate(&mut self, keep: Option<&Id>) {
        self.sidebar();
        self.filter();
        if let Some(at) = keep
            .and_then(|id| self.index.find(id))
            .and_then(|k| self.result.iter().position(|&i| i == k))
        {
            self.view.selected = at;
        }
        self.bound();
    }

    fn filter(&mut self) {
        self.anchor = None;
        let (query, bounds) = order::Bound::query(&self.view.query);
        let now = std::time::SystemTime::now();
        let folders = if let Scope::Folder(path) = &self.view.scope {
            self.index
                .folders
                .iter()
                .map(|f| {
                    &f.path == path
                        || f.path
                            .strip_prefix(path)
                            .is_some_and(|p| p.starts_with('/'))
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let rank = self.index.catalog.prepare(&query);
        let match_one = |i: usize| {
            match &self.view.scope {
                Scope::Pinned if !self.pins.contains(&i) => return None,
                Scope::Imported if !Self::was_imported(&self.imported, &self.index.rows[i]) => {
                    return None
                }
                Scope::Folder(_) if !folders[self.index.sort.folder(i)] => return None,
                _ => {}
            }
            let score = rank(i)?;
            if !bounds.iter().all(|b| b.matches(&self.index.rows[i], now)) {
                return None;
            }
            Some((i, score))
        };
        if let Scope::Collection(name) = &self.view.scope {
            let rows = self
                .index
                .saved
                .get(name)
                .map_or(&[][..], storage::Saved::rows);
            self.ranks
                .collect(&mut self.result, rows.iter().copied().filter_map(match_one));
        } else if self.view.scope == Scope::Recent {
            self.ranks.collect(
                &mut self.result,
                self.recent.iter().copied().filter_map(match_one),
            );
        } else if self.view.scope == Scope::Marked {
            self.ranks
                .collect(&mut self.result, self.marks.iter().filter_map(match_one));
        } else {
            self.ranks.collect(
                &mut self.result,
                (0..self.index.rows.len()).filter_map(match_one),
            );
        }
        self.index
            .sort
            .apply(self.view.order, &mut self.result, &mut self.sort_mask);
    }

    pub(super) fn search(&mut self, value: &str) {
        if self.view.query == value {
            return;
        }
        self.view.query = value.into();
        self.view.left = false;
        self.view.selected = 0;
        self.view.offset = 0;
        self.filter();
    }

    pub(super) fn search_project(&mut self, text: &str) {
        self.chooser = None;
        self.navigate(Scope::All, false);
        self.search(text);
    }

    fn navigate(&mut self, scope: Scope, keep_query: bool) {
        let mut next = Location {
            order: if scope == Scope::Recent {
                Order::Match
            } else {
                self.view.order
            },
            scope,
            ..Location::default()
        };
        if keep_query {
            next.query.clone_from(&self.view.query);
        }
        self.go(next);
    }
    fn go(&mut self, next: Location) {
        if self.view.scope != next.scope
            || self.view.query != next.query
            || self.view.order != next.order
        {
            if self.before.len() >= 80 {
                self.before.remove(0);
            }
            self.before.push(std::mem::replace(&mut self.view, next));
            self.after.clear();
            self.populate(None);
        }
        self.view.left = false;
    }

    fn history(&mut self, back: bool) {
        let (from, to) = if back {
            (&mut self.before, &mut self.after)
        } else {
            (&mut self.after, &mut self.before)
        };
        if let Some(mut view) = from.pop() {
            if matches!(&view.scope,Scope::Collection(name) if !self.index.saved.contains_key(name))
            {
                view.scope = Scope::All;
            }
            to.push(std::mem::replace(&mut self.view, view));
            self.populate(None);
        }
    }

    pub(super) fn scroll(&mut self, side: bool, n: isize) {
        let v = &mut self.view;
        if side {
            v.side_offset = v
                .side_offset
                .saturating_add_signed(n)
                .min(self.side.len().saturating_sub(self.side_page));
        } else {
            v.offset = v
                .offset
                .saturating_add_signed(n)
                .min(self.result.len().saturating_sub(self.page));
        }
    }

    fn bound(&mut self) {
        let v = &mut self.view;
        v.selected = v.selected.min(self.result.len().saturating_sub(1));
        v.side_cursor = v.side_cursor.min(self.side.len().saturating_sub(1));
        v.offset = v.offset.clamp(
            (v.selected + 1).saturating_sub(self.page.max(1)),
            v.selected,
        );
        v.side_offset = v.side_offset.clamp(
            (v.side_cursor + 1).saturating_sub(self.side_page.max(1)),
            v.side_cursor,
        );
        self.scroll(false, 0);
        self.scroll(true, 0);
    }

    pub(super) fn wheel(&mut self, x: f32, n: isize) {
        if let Some(chooser) = &mut self.chooser {
            chooser.step(n);
        } else if let Some(review) = &mut self.review {
            review.step(n);
        } else {
            self.scroll(x < self.side_width, n)
        }
    }
}
