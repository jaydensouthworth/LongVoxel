use super::super::{Action, Detail, Editor, Focus, Prompt, Request};
use super::{Control, Item, Scope};
use crate::viewer::documents::Action as Document;
use anyhow::{ensure, Context, Result};
use std::path::Path;
use voxel_scene::Scene;
use winit::keyboard::{KeyCode, ModifiersState as Mods};

impl Editor {
    pub(in crate::viewer::editor::studio) fn library_key(
        &mut self,
        key: KeyCode,
        mods: Mods,
        first: bool,
        count: Option<usize>,
        repeat: bool,
    ) -> Option<Action> {
        use Control::{
            Back, Copy, Folder, Forward, Local, Locate, Open, Parent, Pin, References, Refresh,
            Reveal, Search, Select, Side, Step,
        };
        use KeyCode::*;
        let state = &self.studio.state;
        if key == KeyP && mods == (Mods::CONTROL | Mods::SHIFT) {
            return Some(Action::Project(Search));
        }
        if key == KeyP && mods == Mods::SHIFT && !repeat {
            return Some(Action::Project(
                if state.library_open() && state.focus == Focus::Assets {
                    Local
                } else {
                    Open
                },
            ));
        }
        if state.focus != Focus::Assets || !state.library_open() {
            return None;
        }
        let panel = &state.library;
        if let Some(order) = panel.sort_menu {
            if let Some(action) = order.key(key, mods) {
                return Some(action);
            }
        }
        if let Some(chooser) = &panel.chooser {
            return chooser.key(key, mods, first, count, repeat);
        }
        let n = count.unwrap_or(1).max(1) as isize;
        let page = if panel.view.left {
            panel.side_page
        } else {
            panel.page
        } as isize;
        let plain = mods.is_empty();
        let op = match key {
            KeyJ | ArrowDown if plain => Step(n),
            KeyK | ArrowUp if plain => Step(-n),
            PageDown => Step(page.saturating_mul(n)),
            PageUp => Step(-page.saturating_mul(n)),
            KeyG if first || mods.shift_key() => {
                let end = !first;
                let dest = count.map_or(if end { usize::MAX } else { 0 }, |v| v.saturating_sub(1));
                if panel.view.left {
                    Step(
                        (dest.min(isize::MAX as usize) as isize)
                            .saturating_sub(panel.view.side_cursor as isize),
                    )
                } else {
                    Select(dest)
                }
            }
            Home => Step(isize::MIN),
            End => Step(isize::MAX),
            KeyH | ArrowLeft if plain => Side(true),
            KeyL | ArrowRight if plain => Side(false),
            KeyF if mods.control_key() => return Some(Action::Prompt(Prompt::Project)),
            Slash if plain => return Some(Action::Prompt(Prompt::Project)),
            KeyA if mods == (Mods::CONTROL | Mods::SHIFT) => Control::ClearMarks,
            KeyA if mods == Mods::CONTROL => Control::MarkAll,
            KeyV if plain && !panel.view.left => Control::Toggle(panel.view.selected),
            KeyV if mods == Mods::SHIFT && !panel.view.left => Control::Range(panel.view.selected),
            KeyB if plain => Control::Sets(super::SetOp::Show),
            KeyI if plain => Control::Review,
            Enter | NumpadEnter if mods == Mods::CONTROL => Control::Review,
            Escape if !panel.marks.is_empty() => Control::ClearMarks,
            Escape if !panel.query().is_empty() => return Some(Action::Clear(Prompt::Project)),
            Escape | KeyA if plain => Local,
            Backspace if plain => Parent,
            BracketLeft if plain => Back,
            BracketRight if plain => Forward,
            KeyY if plain => Copy,
            KeyC if mods.control_key() => Copy,
            KeyU if mods.shift_key() => References,
            KeyR if mods.shift_key() => Refresh,
            KeyO if plain => Locate,
            KeyS if mods == Mods::SHIFT => {
                if panel.sorting() {
                    Control::SortMenu(None)
                } else {
                    Control::SortMenu(Some(panel.view.order))
                }
            }
            KeyS if plain => Reveal,
            Space if plain => Pin,
            Enter | NumpadEnter if plain => {
                if panel.view.left {
                    Folder(panel.view.side_cursor)
                } else {
                    Control::Enter
                }
            }
            _ => return None,
        };
        if repeat && !matches!(op, Step(_) | Select(_) | Side(_)) {
            return Some(Action::Project(Step(0)));
        }
        Some(Action::Project(op))
    }

    pub(in crate::viewer::editor::studio) fn library_control(
        &mut self,
        scene: &Scene,
        op: Control,
    ) -> Result<Request> {
        use Control::*;
        ensure!(!self.playing(), "Stop play to browse the project");
        if matches!(op, Open | Search) {
            self.guard_material()?;
            self.check_routes("Browse project")?;
            self.close_brush();
            self.cancel_assets();
            self.close_browser();
            let state = &mut self.studio.state;
            state.library.start(scene, false)?;
            state.timeline = None;
            state.detail = Some(Detail::Library);
            state.library.chooser = None;
            state.library.sort_menu = None;
            if op == Search {
                state.library.navigate(Scope::All, true);
                self.prompt(Prompt::Project, "")?;
                return Ok(Request::Handled);
            }
        }
        self.focus_dock(Focus::Assets);
        self.status(None);
        let state = &mut self.studio.state;
        let panel = &mut state.library;
        panel.sort_menu = None;
        match op {
            Open | Search => {}
            SortMenu(order) => panel.sort_menu = order,
            Sort(order) => panel.order_by(order),
            Local => {
                state.detail = None;
            }
            Refresh => panel.start(scene, true)?,
            Warnings => {
                let msg = panel
                    .error
                    .clone()
                    .or_else(|| panel.index.warnings.first().cloned());
                self.status(msg);
            }
            Back | Forward => panel.history(op == Back),
            Parent => {
                let scope = panel
                    .index
                    .folders
                    .get(panel.folder())
                    .and_then(|f| f.parent)
                    .map(|i| panel.scope(i))
                    .unwrap_or(Scope::All);
                panel.navigate(scope, true);
            }
            Folder(i) => {
                if let Some(folder) = panel.side.get(i).cloned() {
                    panel.navigate(folder, true);
                }
            }
            Side(left) => {
                if left && !panel.view.left {
                    panel.view.side_cursor = panel
                        .side
                        .iter()
                        .position(|scope| scope == &panel.view.scope)
                        .unwrap_or(3);
                }
                panel.view.left = left && panel.side_width > 0.;
                panel.bound();
            }
            Step(n) => {
                let at = if panel.view.left {
                    &mut panel.view.side_cursor
                } else {
                    &mut panel.view.selected
                };
                *at = at.saturating_add_signed(n);
                panel.bound();
            }
            Select(i) => {
                panel.view.left = false;
                panel.view.selected = i;
                panel.bound();
                panel.anchor = Some(panel.view.selected);
            }
            Toggle(_) | Range(_) | MarkAll | ClearMarks => panel.mark_selection(op),
            Sets(op) => panel.set_control(op)?,
            FinishName(_) => {}
            Review => panel.review_import(scene)?,
            Batch(op) => panel.batch_control(scene, op)?,
            Pin => panel.mark(true),
            Locate => {
                if let Some(entry) = panel.selected() {
                    let keep = entry.id();
                    panel.navigate(panel.scope(entry.folder), false);
                    panel.populate(Some(&keep));
                }
            }
            Copy => {
                let entry = panel.selected().context("Select a project item")?;
                let value = if Path::new(&entry.path).is_absolute() {
                    entry.path.clone()
                } else {
                    format!("project://{}", entry.path)
                };
                super::super::super::text::copy_text(value)?;
                self.status(Some("Copied file path".into()));
            }
            Choose(i) => {
                panel.view.selected = i;
                panel.view.left = false;
                panel.bound();
                return self.library_control(scene, Enter);
            }
            Enter | Reveal | References => {
                let Some(entry) = panel.selected() else {
                    self.status(Some("Select a project item first".into()));
                    return Ok(Request::Handled);
                };
                let name = entry.name.clone();
                let file = entry.file.clone();
                let item = entry.item.clone();
                let current = entry.current;
                let missing = entry.missing;
                let op = if missing { References } else { op };
                panel.mark(false);
                match item {
                    Item::Definition {
                        owner,
                        kind,
                        filter,
                    } => {
                        if op == References {
                            return self.definition_users(scene, owner, &kind, &name);
                        }
                        if !current {
                            return Ok(self.request_document(scene, Document::Open(owner), false));
                        }
                        if let Some(filter) = filter {
                            ensure!(
                                scene.stage().definition(&kind, &name).is_some(),
                                "Load this asset's region or refresh the project first"
                            );
                            let g = &mut state.gallery;
                            g.filter(filter);
                            g.search(String::new());
                            g.update(scene, 0., 0.);
                            ensure!(
                                g.find_exact(filter, &name),
                                "Asset is no longer in the scene"
                            );
                            state.detail = None;
                            if op == Enter {
                                self.open_dock_asset(scene)?;
                            }
                        } else {
                            return self.definition_users(scene, owner, &kind, &name);
                        }
                    }
                    Item::Scene(scene_name) if op != References => {
                        if current {
                            state.detail = None;
                            self.show_world(scene);
                        } else {
                            return Ok(self.request_document(
                                scene,
                                Document::Open(scene_name),
                                false,
                            ));
                        }
                    }
                    Item::Source if op == Enter => {
                        self.cancel_assets();
                        ensure!(
                            self.import_dropped(scene, &file)?,
                            "Finish the current tool to import"
                        );
                    }
                    _ => {
                        return self.find_references(
                            scene,
                            "inputs",
                            file.to_str().context("Non-Unicode asset path")?,
                        );
                    }
                }
            }
        }
        Ok(Request::Handled)
    }
}
