//! Named collections and saved searches. Keep static members by authoring
//! identity and live searches by folder and query. No source files are moved.
use super::super::{Action, Prompt};
use super::{save_cache, Control, Id, Index, Library, Location, Scope};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use winit::keyboard::{KeyCode, ModifiersState as Mods};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::viewer::editor::studio) enum NameOp {
    Filter,
    New,
    Save,
    Rename,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::viewer::editor::studio) enum SetOp {
    Show,
    Close,
    Step(isize),
    Select(usize),
    Choose(usize),
    Open,
    Add,
    Subtract,
    Delete,
    CancelDelete,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Saved {
    Items {
        ids: BTreeSet<Id>,
        #[serde(skip)]
        resolved: Vec<usize>,
    },
    Search {
        folder: Option<String>,
        query: String,
    },
}

impl Saved {
    fn resolve(&mut self, index: &Index) {
        if let Self::Items { ids, resolved } = self {
            resolved.clear();
            resolved.extend(ids.iter().filter_map(|id| index.find(id)));
            resolved.sort_unstable();
        }
    }
    pub(super) fn rows(&self) -> &[usize] {
        match self {
            Self::Items { resolved, .. } => resolved,
            Self::Search { .. } => &[],
        }
    }
}

impl Index {
    fn set_path(&self) -> Result<PathBuf> {
        Ok(self
            .preferences
            .as_ref()
            .context("Open a project to save collections")?
            .with_file_name("project-collections.ron"))
    }
    pub(super) fn load_sets(&mut self) -> Result<()> {
        if self.preferences.is_none() {
            return Ok(());
        }
        let path = self.set_path()?;
        let raw = match std::fs::read_to_string(&path) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let mut items: BTreeMap<String, Saved> = ron::from_str(&raw)?;
        for saved in items.values_mut() {
            saved.resolve(self);
        }
        self.saved = items;
        Ok(())
    }

    /// Commit exactly one set edit. The preceding value remains intact on
    /// a serialization or filesystem error.
    fn replace_set(&mut self, old: Option<&str>, new: Option<(String, Saved)>) -> Result<()> {
        if let Some(err) = &self.saved_error {
            bail!("{err}");
        }
        let path = self.set_path()?;
        if let Some((name, _)) = &new {
            ensure!(
                !name.is_empty() && name.chars().count() <= 96 && !name.contains(char::is_control),
                "Use a name of 1 to 96 characters"
            );
            let lower = name.to_lowercase();
            ensure!(
                !self
                    .saved
                    .keys()
                    .any(|n| Some(n.as_str()) != old && n.to_lowercase() == lower),
                "That name is already used"
            );
        }
        let prior = old.and_then(|name| self.saved.remove_entry(name));
        let key = new.map(|(name, mut data)| {
            data.resolve(self);
            self.saved.insert(name.clone(), data);
            name
        });
        if let Err(err) = save_cache(&path, &self.saved) {
            if let Some(name) = key {
                self.saved.remove(&name);
            }
            if let Some((name, data)) = prior {
                self.saved.insert(name, data);
            }
            return Err(err);
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Chooser {
    pub rows: Vec<String>,
    pub selected: usize,
    pub page: usize,
    pub offset: usize,
    pub query: String,
    pub deleting: bool,
}

impl Chooser {
    pub fn current(&self) -> Option<&str> {
        self.rows.get(self.selected).map(String::as_str)
    }
    pub fn step(&mut self, n: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(n)
            .min(self.rows.len().saturating_sub(1));
        self.offset = self
            .offset
            .clamp(
                (self.selected + 1).saturating_sub(self.page.max(1)),
                self.selected,
            )
            .min(self.rows.len().saturating_sub(self.page));
        if n != 0 {
            self.deleting = false;
        }
    }

    pub fn key(
        &self,
        key: KeyCode,
        mods: Mods,
        first: bool,
        count: Option<usize>,
        repeat: bool,
    ) -> Option<Action> {
        use KeyCode::*;
        use SetOp::*;
        let edit = |op| Some(Action::Prompt(Prompt::Collection(op)));
        let n = count.unwrap_or(1).max(1) as isize;
        if key == KeyF && mods == Mods::CONTROL {
            return edit(NameOp::Filter);
        }
        if key == KeyG && (first || mods == Mods::SHIFT) {
            let dest = count.map_or(if first { 0 } else { self.rows.len() }, |n| {
                n.saturating_sub(1)
            });
            return Some(Action::Project(Control::Sets(Step(
                dest.min(self.rows.len()) as isize - self.selected as isize,
            ))));
        }
        // Don't let a shortcut operate on the obscured asset list.
        let handled = Some(Action::Project(Control::Sets(Step(0))));
        if !mods.is_empty() {
            return match key {
                KeyA | KeyV | KeyU | Enter | NumpadEnter => handled,
                _ => None,
            };
        }
        let op = match key {
            Escape if self.deleting => CancelDelete,
            Escape if !self.query.is_empty() => {
                return Some(Action::Clear(Prompt::Collection(NameOp::Filter)))
            }
            KeyB | Escape => Close,
            KeyJ | ArrowDown => Step(n),
            KeyK | ArrowUp => Step(-n),
            PageDown => Step((self.page as isize).saturating_mul(n)),
            PageUp => Step((-(self.page as isize)).saturating_mul(n)),
            Home => Step(isize::MIN),
            End => Step(isize::MAX),
            Enter | NumpadEnter if self.deleting => SetOp::Delete,
            Enter | NumpadEnter => SetOp::Open,
            Slash => return edit(NameOp::Filter),
            KeyN => return edit(NameOp::New),
            KeyS => return edit(NameOp::Save),
            KeyR => return edit(NameOp::Rename),
            KeyA => Add,
            KeyX => Subtract,
            KeyCode::Delete => SetOp::Delete,
            KeyI | KeyV | Space | Backspace | KeyO | KeyL | KeyH | ArrowLeft | ArrowRight => {
                return handled
            }
            _ => return None,
        };
        Some(Action::Project(Control::Sets(
            if repeat && !matches!(op, Step(_)) {
                Step(0)
            } else {
                op
            },
        )))
    }
}

impl Library {
    pub(in crate::viewer::editor::studio) fn choosing(&self) -> bool {
        self.chooser.is_some()
    }

    pub(super) fn rebuild_chooser(&mut self, preselect: Option<&str>) {
        let Some(page) = &mut self.chooser else {
            return;
        };
        let query = page.query.to_lowercase();
        let old = preselect.or_else(|| page.current()).map(str::to_owned);
        page.rows = self
            .index
            .saved
            .keys()
            .filter(|k| k.to_lowercase().contains(&query))
            .cloned()
            .collect();
        page.deleting = false;
        if let Some(i) = old.and_then(|key| page.rows.iter().position(|k| k == &key)) {
            page.selected = i;
        }
        page.step(0);
    }
    pub(in crate::viewer::editor::studio) fn filter_sets(&mut self, text: &str) {
        if let Some(page) = &mut self.chooser {
            page.query = text.into();
            page.selected = 0;
            page.offset = 0;
            page.rows.clear();
            self.rebuild_chooser(None);
        }
    }

    pub(in crate::viewer::editor::studio) fn initial_name(&mut self, op: NameOp) -> Result<String> {
        let page = self
            .chooser
            .as_mut()
            .context("Open saved collections first")?;
        page.deleting = false;
        match op {
            NameOp::Filter => Ok(page.query.clone()),
            NameOp::Rename => Ok(page
                .current()
                .context("Choose a collection or search")?
                .into()),
            NameOp::New => {
                ensure!(
                    !self.marks.is_empty() || self.selected().is_some(),
                    "Mark items in Project first"
                );
                Ok(String::new())
            }
            NameOp::Save => {
                self.search_scope()?;
                Ok(String::new())
            }
        }
    }

    fn search_scope(&self) -> Result<Option<String>> {
        match &self.view.scope {
            Scope::All if !self.query().trim().is_empty() => Ok(None),
            Scope::Folder(path) => Ok(Some(path.clone())),
            _ => bail!("Start in a folder or search all items to save a live search"),
        }
    }

    fn writable(&self) -> Result<()> {
        ensure!(self.worker.is_none(), "Wait for indexing to finish first");
        Ok(())
    }

    fn set_members(&self) -> BTreeSet<Id> {
        if self.marks.is_empty() {
            self.selected().map(|e| e.id()).into_iter().collect()
        } else {
            self.marks
                .iter()
                .map(|&i| self.index.rows[i].id())
                .collect()
        }
    }

    pub(in crate::viewer::editor::studio) fn save_name(
        &mut self,
        op: NameOp,
        value: &str,
    ) -> Result<()> {
        if op == NameOp::Filter {
            return Ok(());
        }
        self.writable()?;
        let name = value.trim();
        let rename = if op == NameOp::Rename {
            Some(
                self.chooser
                    .as_ref()
                    .and_then(Chooser::current)
                    .context("Select a collection")?
                    .to_owned(),
            )
        } else {
            None
        };
        let saved = match op {
            NameOp::New => {
                let ids = self.set_members();
                ensure!(!ids.is_empty(), "Select items to collect");
                Saved::Items {
                    ids,
                    resolved: Vec::new(),
                }
            }
            NameOp::Save => Saved::Search {
                folder: self.search_scope()?,
                query: self.query().into(),
            },
            NameOp::Rename => self
                .index
                .saved
                .get(rename.as_ref().unwrap())
                .context("Missing collection")?
                .clone(),
            NameOp::Filter => unreachable!(),
        };
        self.index
            .replace_set(rename.as_deref(), Some((name.to_owned(), saved)))?;
        if let Some(prev) = rename {
            self.update_saved_locations(&prev, &Scope::Collection(name.to_owned()));
        }
        if let Some(page) = self.chooser.as_mut() {
            page.query.clear();
        }
        self.rebuild_chooser(Some(name));
        Ok(())
    }

    fn update_saved_locations(&mut self, name: &str, replacement: &Scope) {
        for loc in self
            .before
            .iter_mut()
            .chain(&mut self.after)
            .chain(std::iter::once(&mut self.view))
        {
            if matches!(&loc.scope,Scope::Collection(s) if s==name) {
                loc.scope = replacement.clone();
            }
        }
        self.populate(None);
    }

    pub(super) fn set_control(&mut self, op: SetOp) -> Result<()> {
        use SetOp::*;
        if op == Show {
            self.chooser = Some(Chooser::default());
            let preselect = match &self.view.scope {
                Scope::Collection(name) => Some(name.clone()),
                _ => None,
            };
            self.rebuild_chooser(preselect.as_deref());
            return Ok(());
        }
        let page = self.chooser.as_mut().context("Open collections first")?;
        match op {
            Show => {}
            Close => self.chooser = None,
            Step(n) => page.step(n),
            Choose(i) => {
                ensure!(i < page.rows.len(), "Collection changed during refresh");
                page.selected = i;
                return self.set_control(Open);
            }
            Select(i) => {
                page.deleting = false;
                page.selected = i;
                page.step(0);
            }
            CancelDelete => page.deleting = false,
            Delete if !page.deleting => {
                ensure!(page.current().is_some(), "Select a collection first");
                page.deleting = true;
            }
            Delete | Open | Add | Subtract => {
                let name = page
                    .current()
                    .context("Choose a collection or search")?
                    .to_owned();
                page.deleting = false;
                let saved = &self.index.saved[&name];
                if op == Open {
                    let location = match saved {
                        Saved::Search { folder, query } => Location {
                            scope: folder.clone().map_or(Scope::All, Scope::Folder),
                            query: query.clone(),
                            ..Location::default()
                        },
                        Saved::Items { .. } => Location {
                            scope: Scope::Collection(name),
                            ..Location::default()
                        },
                    };
                    self.chooser = None;
                    self.go(location);
                } else {
                    self.writable()?;
                    if op == Delete {
                        self.index.replace_set(Some(&name), None)?;
                        self.update_saved_locations(&name, &Scope::All);
                    } else {
                        ensure!(
                            !self.marks.is_empty(),
                            "Mark items with v or Ctrl+A before opening collections"
                        );
                        let Saved::Items { ids, .. } = saved else {
                            bail!("Searches follow their query automatically");
                        };
                        let mut ids = ids.clone();
                        if op == Add {
                            ids.extend(self.set_members());
                        } else {
                            ids.retain(|id| {
                                !self.index.find(id).is_some_and(|i| self.marks.contains(&i))
                            });
                        }
                        self.index.replace_set(
                            Some(&name),
                            Some((
                                name.clone(),
                                Saved::Items {
                                    ids,
                                    resolved: Vec::new(),
                                },
                            )),
                        )?;
                        self.populate(None);
                    }
                    self.rebuild_chooser(None);
                }
            }
        }
        Ok(())
    }
}

use super::super::{draw::*, icons::Icon, Focus, State};
use super::view::button;

fn prompt_button(ui: &mut Ui, x: f32, cy: f32, width: f32, label: &str, op: NameOp) {
    let hot = ui.target(
        x,
        cy - 13.,
        width,
        26.,
        Action::Prompt(Prompt::Collection(op)),
    );
    if hot {
        ui.box_at(x, cy - 13., width, 26., HOVER);
    }
    ui.center(
        x,
        cy,
        width,
        Mono,
        15.,
        label,
        if hot { WHITE } else { ACCENT },
    );
}

impl Library {
    pub(super) fn draw_sets(&self, ui: &mut Ui, state: &State, page: &Chooser) {
        let focused = state.focus == Focus::Assets;
        let w = ui.w;
        ui.target(0., 0., w, ui.h, Action::Focus(Focus::Assets));
        ui.bar(focused);
        let writing = state.input.as_ref().and_then(|i| match i.prompt {
            Prompt::Collection(NameOp::New) => Some("name set"),
            Prompt::Collection(NameOp::Rename) => Some("rename"),
            Prompt::Collection(NameOp::Save) => Some("name search"),
            _ => None,
        });
        if let Some(label) = writing {
            ui.label(14., 20., 116., Mono, 15., label, ACCENT);
            ui.box_at(131., 6., w - 329., 28., BASE);
            ui.box_at(131., 33., w - 329., 1., ACCENT);
            ui.editor_text(138., 20., w - 340., state, 15.);
            button(
                ui,
                w - 187.,
                20.,
                108.,
                "save Enter",
                Control::FinishName(true),
                ACCENT,
                true,
            );
            button(
                ui,
                w - 67.,
                20.,
                54.,
                "Esc",
                Control::FinishName(false),
                MUTED,
                false,
            );
        } else {
            ui.pane(focused, "^4", Icon::Frame, "saved", 119.);
            let mut end = w - 10.;
            end -= 91.;
            button(
                ui,
                end,
                20.,
                91.,
                "back b",
                Control::Sets(SetOp::Close),
                MUTED,
                false,
            );
            if w > 518. {
                end -= 123.;
                prompt_button(ui, end, 20., 119., "+ search s", NameOp::Save);
                end -= 102.;
                prompt_button(ui, end, 20., 97., "+ set n", NameOp::New);
            }
            if end > 171. {
                ui.search(
                    127.,
                    7.,
                    (end - 137.).min(410.),
                    "collections and searches",
                    &page.query,
                    Prompt::Collection(NameOp::Filter),
                    state,
                );
            }
        }
        let bottom = ui.h - 39.;
        let rh = ((bottom - 46.) / page.page as f32).min(33.);
        let split = w * 0.4;
        if page.rows.is_empty() {
            let mid = (bottom + 46.) / 2.;
            let title = if self.worker.is_some() {
                "Reading saved collections..."
            } else if !page.query.is_empty() {
                "No matching names"
            } else {
                "No saved collections yet"
            };
            ui.center(10., mid - 15., w - 20., Mono, 16., title, TEXT);
            ui.center(
                10.,
                mid + 13.,
                w - 20.,
                Mono,
                14.,
                "Save marked items as a set, or save a search that updates.",
                MUTED,
            );
        }
        for (i, name) in page
            .rows
            .iter()
            .enumerate()
            .skip(page.offset)
            .take(page.page)
        {
            let y = 46. + (i - page.offset) as f32 * rh;
            let cy = y + rh * 0.5;
            let on = i == page.selected;
            let hot = ui.target(
                5.,
                y,
                w - 90.,
                rh,
                Action::Project(Control::Sets(SetOp::Select(i))),
            );
            let shade = if on {
                ACTIVE
            } else if hot {
                HOVER
            } else if i % 2 == 1 {
                BASE
            } else {
                RAIL
            };
            ui.box_at(5., y, w - 10., rh - 1., shade);
            if on {
                ui.box_at(5., y, 2., rh - 1., ACCENT);
            }
            let saved = &self.index.saved[name];
            let (tag, tint, text) = match saved {
                Saved::Items { ids, resolved } => {
                    let lost = ids.len() - resolved.len();
                    let text = if lost == 0 {
                        let mut t = format!("{} items", ids.len());
                        if let Some(&idx) = resolved.first() {
                            t.push_str("   ");
                            t.push_str(&self.index.rows[idx].name);
                            if ids.len() > 1 {
                                t.push_str(" ...");
                            }
                        }
                        t
                    } else {
                        format!("{} items / {lost} missing", ids.len())
                    };
                    ("set", if lost > 0 { GOLD } else { BLUE }, text)
                }
                Saved::Search { folder, query } => (
                    "search",
                    PURPLE,
                    format!("{}  {query}", folder.as_deref().unwrap_or("./")),
                ),
            };
            ui.label(17., cy, 62., Mono, 14., tag, tint);
            let title = ui.compact(name, split - 93., 15., false);
            ui.label(
                84.,
                cy,
                split - 90.,
                Mono,
                15.,
                &title,
                if on { WHITE } else { TEXT },
            );
            let note = ui.compact(&text, w - split - 97., 14., true);
            ui.label(split, cy, w - split - 90., Mono, 14., &note, MUTED);
            button(
                ui,
                w - 77.,
                cy,
                67.,
                "open",
                Control::Sets(SetOp::Choose(i)),
                ACCENT,
                false,
            );
        }
        ui.box_at(0., bottom, w, 1., EDGE);
        let y = bottom + 19.;
        if let Some(label) = writing {
            let text = if label == "name search" {
                format!(
                    "{}   {}",
                    match &self.view.scope {
                        Scope::Folder(path) => path.as_str(),
                        _ => "./",
                    },
                    self.query()
                )
            } else if label == "name set" {
                format!(
                    "Collect {} items   /   references only",
                    self.marks.len().max(1)
                )
            } else {
                format!("Rename {}", page.current().unwrap_or_default())
            };
            ui.label(15., y, w - 30., Mono, 14., &text, BLUE);
        } else if page.deleting {
            ui.label(
                15.,
                y,
                w - 234.,
                Mono,
                14.,
                "Remove saved entry? All files stay in place.",
                GOLD,
            );
            button(
                ui,
                w - 210.,
                y,
                128.,
                "remove Enter",
                Control::Sets(SetOp::Delete),
                RED,
                false,
            );
            button(
                ui,
                w - 78.,
                y,
                67.,
                "Esc",
                Control::Sets(SetOp::CancelDelete),
                TEXT,
                false,
            );
        } else {
            let msg = format!("{} marked", self.marks.len());
            ui.label(15., y, 145., Mono, 14., &msg, BLUE);
            if let Some(name) = page.current() {
                if w > 641.
                    && !self.marks.is_empty()
                    && matches!(self.index.saved[name], Saved::Items { .. })
                {
                    button(
                        ui,
                        159.,
                        y,
                        130.,
                        "+ marked a",
                        Control::Sets(SetOp::Add),
                        ACCENT,
                        false,
                    );
                    button(
                        ui,
                        295.,
                        y,
                        130.,
                        "- marked x",
                        Control::Sets(SetOp::Subtract),
                        GOLD,
                        false,
                    );
                }
                if w > 384. {
                    prompt_button(ui, w - 234., y, 102., "rename r", NameOp::Rename);
                    button(
                        ui,
                        w - 127.,
                        y,
                        118.,
                        "remove Del",
                        Control::Sets(SetOp::Delete),
                        MUTED,
                        false,
                    );
                }
            } else if w > 520. && !self.query().is_empty() {
                ui.label(
                    157.,
                    y,
                    w - 174.,
                    Mono,
                    14.,
                    &format!("current search   {}", self.query()),
                    TEXT,
                );
            }
        }
    }
}
