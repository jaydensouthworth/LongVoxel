//! Browse project dependencies in the lower dock. The scene stays live,
//! including while a project with many saved places is being indexed.
mod catalog;
mod view;
use super::*;
use crate::viewer::documents::Action as Document;
use anyhow::{bail, ensure, Context};
use catalog::{Page, Query, Target, Worker};
use voxel_scene::assets::Asset;
use winit::keyboard::ModifiersState as Mods;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Control {
    Local,
    Files,
    Problems,
    Browse,
    Back,
    Close,
    Refresh,
    All,
    Visit(usize, bool),
    Handled,
}

struct Location {
    query: Query,
    search: String,
    cursor: usize,
    offset: usize,
}
impl Location {
    fn new(query: Query) -> Self {
        Self {
            query,
            search: String::new(),
            cursor: 0,
            offset: 0,
        }
    }
}

pub(super) struct Panel {
    worker: Worker,
    revision: u64,
    here: Location,
    back: Vec<Location>,
    waiting: bool,
    error: Option<String>,
    page: Page,
    matched: Vec<usize>,
    lines: usize,
}

impl Panel {
    fn open(scene: &Scene, query: Query) -> Result<Self> {
        Ok(Self {
            worker: Worker::new(scene, query.clone())?,
            revision: scene.inspection_revision(),
            here: Location::new(query),
            back: Vec::new(),
            waiting: true,
            error: None,
            page: Page::default(),
            matched: Vec::new(),
            lines: 1,
        })
    }
    pub(super) fn poll(&mut self) -> bool {
        if !self.waiting {
            return false;
        }
        use std::sync::mpsc::TryRecvError::*;
        let result = match self.worker.recv.try_recv() {
            Err(Empty) => return false,
            Err(Disconnected) => Err(anyhow::anyhow!("Asset worker stopped")),
            Ok(r) => r,
        };
        self.waiting = false;
        match result {
            Ok(page) => {
                self.page = page;
                self.error = None;
            }
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                self.page = Page::default();
            }
        }
        self.refilter();
        true
    }
    fn stale(&self, scene: &Scene) -> bool {
        self.revision != scene.inspection_revision()
    }
    fn goto(&mut self, query: Query) -> Result<()> {
        ensure!(!self.waiting, "Wait for the current query");
        if self.here.query == query {
            return Ok(());
        }
        self.worker
            .send
            .send(query.clone())
            .context("Refresh the asset index")?;
        if self.back.len() == 64 {
            self.back.remove(0);
        }
        self.back
            .push(std::mem::replace(&mut self.here, Location::new(query)));
        self.waiting = true;
        Ok(())
    }
    fn previous(&mut self) -> Result<bool> {
        if self.waiting {
            return Ok(false);
        }
        let Some(loc) = self.back.pop() else {
            return Ok(false);
        };
        self.worker
            .send
            .send(loc.query.clone())
            .context("Refresh the asset index")?;
        self.here = loc;
        self.waiting = true;
        Ok(true)
    }
    fn refilter(&mut self) {
        let query = self.here.search.to_lowercase();
        let parts = query.split_whitespace().collect::<Vec<_>>();
        self.matched.clear();
        self.matched.extend(
            self.page
                .rows
                .iter()
                .enumerate()
                .filter_map(|(n, r)| r.matches(&parts).then_some(n)),
        );
        self.scroll(0);
    }
    pub(super) fn search(&self) -> &str {
        &self.here.search
    }
    pub(super) fn filter(&mut self, text: &str) {
        if self.here.search != text {
            self.here.search = text.to_owned();
            self.here.cursor = 0;
            self.here.offset = 0;
            if !self.waiting {
                self.refilter()
            }
        }
    }
    pub(super) fn scroll(&mut self, by: isize) {
        let n = self.matched.len();
        self.here.cursor = self
            .here
            .cursor
            .saturating_add_signed(by)
            .min(n.saturating_sub(1));
        self.here.offset = self
            .here
            .offset
            .min(self.here.cursor)
            .max((self.here.cursor + 1).saturating_sub(self.lines))
            .min(n.saturating_sub(self.lines));
    }
}

impl State {
    pub(super) fn references(&self) -> Option<&Panel> {
        match self.detail.as_ref() {
            Some(Detail::References(p)) => Some(p),
            _ => None,
        }
    }
    pub(super) fn references_mut(&mut self) -> Option<&mut Panel> {
        match self.detail.as_mut() {
            Some(Detail::References(p)) => Some(p),
            _ => None,
        }
    }
}

impl Editor {
    fn start_references(&mut self, scene: &Scene, q: Query) -> Result<Request> {
        ensure!(!self.playing(), "Stop play to inspect project dependencies");
        self.guard_material()?;
        self.check_routes("Inspect dependencies")?;
        if let Some(p) = self
            .studio
            .state
            .references_mut()
            .filter(|p| !p.stale(scene) && !p.waiting)
        {
            p.goto(q)?;
        } else {
            let panel = Panel::open(scene, q)?;
            self.close_brush();
            self.cancel_assets();
            self.close_browser();
            self.studio.state.timeline = None;
            self.studio.state.detail = Some(Detail::References(Box::new(panel)));
        }
        self.focus_dock(Focus::Assets);
        self.status(None);
        Ok(Request::Handled)
    }
    pub(super) fn definition_users(
        &mut self,
        scene: &Scene,
        owner: String,
        kind: &str,
        name: &str,
    ) -> Result<Request> {
        self.start_references(scene, Query::Users(owner, Asset::new(kind, name)))
    }

    pub(super) fn find_references(
        &mut self,
        scene: &Scene,
        head: &str,
        arg: &str,
    ) -> Result<Request> {
        let query = match head {
            "definitions" => Query::Definitions(arg.to_owned()),
            "inputs" if arg.is_empty() => Query::Files,
            "inputs" => Query::File(arg.into()),
            "audit" => Query::Problems,
            _ => {
                let key = if arg.is_empty() {
                    let (filter, key) = self
                        .studio
                        .state
                        .gallery
                        .get()
                        .context("Select an asset or use :uses kind name")?;
                    let kind = match filter {
                        Filter::Models => "model",
                        Filter::Prefabs => "template",
                        Filter::Rigs => "rig",
                        Filter::Meshes => "mesh",
                        Filter::Sounds => "sound",
                        Filter::Materials => "material",
                        Filter::All => bail!("Select an asset or use :uses kind name"),
                    };
                    Asset::new(kind, key)
                } else {
                    let (kind, key) = arg
                        .split_once(char::is_whitespace)
                        .context("Use :uses kind name")?;
                    Asset::new(if kind == "prefab" { "template" } else { kind }, key.trim())
                };
                Query::Users(String::new(), key)
            }
        };
        self.start_references(scene, query)
    }

    pub(super) fn references_control(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        op: Control,
    ) -> Result<Request> {
        match op {
            Control::Local => return self.find_references(scene, "definitions", ""),
            Control::Files => return self.find_references(scene, "inputs", ""),
            Control::Browse => return self.find_references(scene, "uses", ""),
            Control::Problems => return self.find_references(scene, "audit", ""),
            Control::Handled => return Ok(Request::Handled),
            _ => {}
        }
        self.focus_dock(Focus::Assets);
        self.status(None);
        let Some(p) = self.studio.state.references_mut() else {
            return Ok(Request::Handled);
        };
        match op {
            Control::Back | Control::Close => {
                if op == Control::Close || !p.previous()? {
                    self.studio.state.detail = None;
                }
            }
            Control::Refresh => {
                ensure!(!p.waiting, "Scan in progress");
                p.worker = Worker::new(scene, p.here.query.clone())?;
                p.waiting = true;
                p.revision = scene.inspection_revision();
            }
            Control::Visit(row, frame) => {
                ensure!(!p.waiting, "Scan in progress");
                let i = *p.matched.get(row).context("No matching results")?;
                let r = &p.page.rows[i];
                p.here.cursor = row;
                match r.target.clone() {
                    Target::Page(q) => p.goto(q)?,
                    Target::Note => {
                        let notice = r.label.clone();
                        self.status(Some(notice));
                    }
                    target if r.owner != p.page.active => {
                        let name = r.owner.clone();
                        let doc = match target {
                            Target::Entity(id) => Document::Locate {
                                scene: name,
                                entity: id.0,
                            },
                            _ => Document::Open(name),
                        };
                        return Ok(self.request_document(scene, doc, false));
                    }
                    Target::Scene => {
                        self.show_world(scene);
                    }
                    Target::Entity(id) => {
                        ensure!(
                            !p.stale(scene),
                            "Scene changed. Refresh with R before selecting"
                        );
                        let row = scene
                            .stage()
                            .row(&id.0)
                            .context("This entity is in an unloaded place")?;
                        self.select_dock_row(scene, live, row)?;
                        self.close_world();
                        self.focus_dock(Focus::Assets);
                        if frame {
                            return Ok(Request::Frame);
                        }
                    }
                }
            }
            Control::All => {
                ensure!(!p.waiting, "Scan in progress");
                ensure!(
                    !p.stale(scene),
                    "Scene changed. Refresh with R before selecting"
                );
                let mut unloaded = 0;
                let ids = p
                    .matched
                    .iter()
                    .filter_map(|&i| {
                        let r = &p.page.rows[i];
                        if let Target::Entity(id) = &r.target {
                            if r.owner == p.page.active {
                                let v = scene.id(&id.0);
                                if v.is_none() {
                                    unloaded += 1
                                }
                                return v;
                            }
                        }
                        None
                    })
                    .collect::<Vec<_>>();
                ensure!(!ids.is_empty(), "No resident entity results in this scene");
                self.cancel_drag();
                self.stop_piloting();
                self.close_world();
                self.select_ids(scene, live, ids)?;
                self.focus_dock(Focus::Assets);
                self.status(Some(format!(
                    "{} selected    {unloaded} unloaded",
                    self.group.len().max(1)
                )));
                return Ok(Request::Frame);
            }
            _ => unreachable!(),
        }
        Ok(Request::Handled)
    }

    pub(super) fn references_key(
        &mut self,
        key: KeyCode,
        mods: Mods,
        first: bool,
        count: Option<usize>,
        repeat: bool,
    ) -> Option<Action> {
        use KeyCode::*;
        let state = &mut self.studio.state;
        if state.focus != Focus::Assets {
            return None;
        }
        let p = state.references_mut()?;
        let n = count.unwrap_or(1) as isize;
        let movement = match key {
            KeyJ | ArrowDown if mods.is_empty() => Some(n),
            KeyK | ArrowUp if mods.is_empty() => Some(-n),
            PageUp => Some(-(p.lines as isize)),
            PageDown => Some(p.lines as isize),
            Home => Some(-(p.here.cursor as isize)),
            End => Some(isize::MAX),
            KeyG if first || mods.shift_key() => Some(if first || count.is_some() {
                n - 1 - p.here.cursor as isize
            } else {
                isize::MAX
            }),
            _ => None,
        };
        if let Some(by) = movement {
            if !p.waiting {
                p.scroll(by)
            }
            state.repaint |= (1 << 4) | STATUS;
            self.status(None);
            return Some(Action::References(Control::Handled));
        }
        let op = match key {
            KeyF if mods == Mods::CONTROL => return Some(Action::Prompt(Prompt::References)),
            KeyA if mods == Mods::CONTROL => Control::All,
            KeyR if mods == Mods::SHIFT => Control::Refresh,
            _ if !mods.is_empty() => return None,
            Escape if !p.here.search.is_empty() => return Some(Action::Clear(Prompt::References)),
            Escape => Control::Close,
            Slash => return Some(Action::Prompt(Prompt::References)),
            KeyH | ArrowLeft | Backspace => Control::Back,
            KeyL | ArrowRight | Enter | NumpadEnter => Control::Visit(p.here.cursor, false),
            KeyF => Control::Visit(p.here.cursor, true),
            KeyR => Control::Refresh,
            KeyD => Control::Local,
            KeyI => Control::Files,
            KeyP => Control::Problems,
            Space | Delete => Control::Handled,
            _ => return None,
        };
        Some(Action::References(if repeat {
            Control::Handled
        } else {
            op
        }))
    }
}
