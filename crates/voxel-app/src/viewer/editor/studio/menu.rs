//! Application and context menus. Reuse the same actions and ex commands
//! as the keyboard path, including the document guard and undo history.
use super::{
    draw::*, files, icons::Icon, material, timeline, Action, Editor, Filter, Focus, KeyCode,
    Layout, Live, Prompt, Rect, Request, State,
};
use anyhow::Result;
use voxel_scene::Scene;
use winit::keyboard::ModifiersState as Mods;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    File,
    Edit,
    Create,
    View,
    Assets,
    Selection,
    Asset,
    Field,
}

const TABS: [Tab; 5] = [Tab::File, Tab::Edit, Tab::Create, Tab::View, Tab::Assets];
const WIDTH: f32 = 295.;
const TOP: f32 = 35.;
const ROW: f32 = 29.;
const START: f32 = 164.;

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Edit => "edit",
            Self::Create => "create",
            Self::View => "view",
            Self::Assets => "assets",
            Self::Selection => "selection",
            Self::Asset => "asset",
            Self::Field => "field",
        }
    }
    pub fn shortcut(key: KeyCode, mods: Mods) -> Option<Self> {
        use KeyCode::*;
        if key == F10 && mods.is_empty() {
            return Some(Self::File);
        }
        if mods != Mods::ALT {
            return None;
        }
        Some(match key {
            KeyF => Self::File,
            KeyE => Self::Edit,
            KeyC => Self::Create,
            KeyV => Self::View,
            KeyA => Self::Assets,
            _ => return None,
        })
    }
    fn width(self) -> f32 {
        self.name().len() as f32 * 9. + 22.
    }
    fn x(self, w: f32) -> f32 {
        if !expanded(w) {
            return 12.;
        }
        START
            + TABS
                .iter()
                .take_while(|t| **t != self)
                .map(|t| t.width())
                .sum::<f32>()
    }
    fn adjacent(self, step: isize) -> Self {
        let idx = TABS.iter().position(|t| *t == self).unwrap_or(0);
        TABS[(idx as isize + step).rem_euclid(TABS.len() as isize) as usize]
    }
}

fn expanded(w: f32) -> bool {
    w >= 1130.
}

pub(super) fn title(ui: &mut Ui, state: &State) {
    let w = ui.w;
    let y = ui.h * 0.5;
    if !expanded(w) {
        return;
    }
    for t in TABS {
        let x = t.x(w);
        let width = t.width();
        let hot = ui.target(x, 3., width, ui.h - 6., Action::Menu(t));
        let active = state.menu.as_ref().is_some_and(|m| m.tab == t);
        if active || hot {
            ui.box_at(x, y - 14., width, 28., if active { ACTIVE } else { HOVER });
        }
        ui.center(
            x,
            y,
            width,
            Mono,
            16.,
            t.name(),
            if active || hot { ACCENT } else { TEXT },
        );
    }
}

pub(super) fn path(ui: &mut Ui, state: &State, scene: &Scene) {
    let w = ui.w;
    let y = ui.h * 0.5;
    let (x, end) = if state.playing.is_some() {
        (166., w * 0.5 - 158.)
    } else if expanded(w) {
        let end = super::diagnostics::title_tabs(w, state).map_or(w - 317., |(x, _)| x - 12.);
        (w * 0.5 + 89., end)
    } else {
        (166., w * 0.5 - 78.)
    };
    if end - x < 68. {
        return;
    }
    // The shared target remains visible while focus moves between docks.
    let layers = scene.stack();
    let shared = state.playing.is_none() && layers.target() + 1 < layers.file_layer_count();
    let x = if state.playing.is_none() && layers.file_layer_count() > 1 {
        let width = if shared { end - x } else { 32. };
        let hot = ui.target(x, 3., width, ui.h - 6., Action::TargetLayer(None));
        let color = if hot {
            WHITE
        } else if shared {
            GOLD
        } else {
            MUTED
        };
        ui.icon(Icon::Layers, x + 13., y, 17., color);
        if shared {
            let name = super::layers::filename(scene, layers.target());
            let flag = if state.modified { "[+] " } else { "" };
            ui.label(
                x + 28.,
                y,
                width - 29.,
                Mono,
                15.,
                &format!("{flag}#{} > {name}  [shared]", layers.target() + 1),
                color,
            );
            return;
        }
        x + width
    } else {
        x
    };
    let file = scene
        .root_file()
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{}.scene.ron", scene.name()));
    let folder = scene
        .root_file()
        .parent()
        .and_then(|p| p.file_name())
        .map(|p| format!(".../{}/", p.to_string_lossy()))
        .unwrap_or_default();
    let hot = state.playing.is_none()
        && ui.target(
            x,
            3.,
            end - x,
            ui.h - 6.,
            Action::Files(files::Control::Open),
        );
    let room = end - x - if state.modified { 32. } else { 0. };
    let prefix = if ui.width(Mono, 15., &folder) + ui.width(Mono, 15., &file) < room {
        &folder
    } else {
        ""
    };
    let left = ui.width(Mono, 15., prefix);
    ui.label(x, y, left + 1., Mono, 15., prefix, DIM);
    let shown = if ui.width(Mono, 15., &file) > room {
        scene.name()
    } else {
        &file
    };
    ui.label(
        x + left,
        y,
        room - left,
        Mono,
        15.,
        shown,
        if hot { ACCENT } else { BLUE },
    );
    if state.modified {
        let used = (left + ui.width(Mono, 15., shown)).min(room);
        ui.label(x + used + 4., y, 28., Bold, 14., "[+]", GOLD);
    }
}

#[derive(Clone)]
enum Run {
    Action(Action),
    Ex(&'static str),
    Prompt(&'static str),
}

struct Entry {
    name: &'static str,
    hint: &'static str,
    run: Run,
    enabled: bool,
    split: bool,
}

pub(super) struct Menu {
    pub tab: Tab,
    rows: Vec<Entry>,
    selected: usize,
    first: usize,
    point: Option<[f64; 2]>,
}

impl Menu {
    fn new(tab: Tab, point: Option<[f64; 2]>) -> Self {
        Self {
            tab,
            rows: Vec::new(),
            selected: 0,
            first: 0,
            point,
        }
    }
    fn item(&mut self, name: &'static str, hint: &'static str, run: Run) -> &mut Entry {
        self.rows.push(Entry {
            name,
            hint,
            run,
            enabled: true,
            split: false,
        });
        self.rows.last_mut().unwrap()
    }
    fn action(&mut self, label: &'static str, hint: &'static str, a: Action) -> &mut Entry {
        self.item(label, hint, Run::Action(a))
    }
    fn command(&mut self, label: &'static str, hint: &'static str, c: &'static str) -> &mut Entry {
        self.item(label, hint, Run::Ex(c))
    }
    fn prompt(&mut self, label: &'static str, hint: &'static str, c: &'static str) -> &mut Entry {
        self.item(label, hint, Run::Prompt(c))
    }

    pub fn area(&self, layout: Layout) -> Rect {
        let [w, h] = layout.size;
        let s = layout.scale;
        let width = ((WIDTH as f64 * s).round() as u32).min(w);
        let height = (((TOP + self.rows.len() as f32 * ROW + 9.) as f64 * s).round() as u32)
            .min(h.saturating_sub(layout.title.h));
        let [x, y] = self.point.unwrap_or([
            self.tab.x((w as f64 / s) as f32) as f64 * s,
            layout.title.h as f64,
        ]);
        Rect {
            x: (x.round() as i32).clamp(0, (w - width) as i32),
            y: (y.round() as i32).clamp(0, (h - height) as i32),
            w: width,
            h: height,
        }
    }
    pub fn reveal(&mut self, layout: Layout) {
        let page = Self::page((self.area(layout).h as f64 / layout.scale) as f32);
        self.first = self
            .first
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(page))
            .min(self.rows.len().saturating_sub(page));
    }
    fn page(h: f32) -> usize {
        (((h - TOP - 5.) / ROW).floor() as usize).max(1)
    }

    pub fn step(&mut self, n: isize, layout: Layout) {
        if self.rows.is_empty() {
            return;
        }
        for _ in 0..self.rows.len() {
            self.selected =
                (self.selected as isize + n).rem_euclid(self.rows.len() as isize) as usize;
            if self.rows[self.selected].enabled {
                break;
            }
        }
        self.reveal(layout);
    }
    pub fn draw(&self, ui: &mut Ui) {
        let (w, h) = (ui.w, ui.h);
        ui.box_at(0., 0., w, h, RAIL);
        ui.target(0., 0., w, h, Action::MenuInside);
        ui.box_at(0., 0., w, 30., BAR);
        ui.label(
            14.,
            15.,
            w - 94.,
            Bold,
            15.,
            &format!(":{}", self.tab.name()),
            ACCENT,
        );
        if self.point.is_none() {
            for (x, step, label) in [(w - 122., -1, "< h"), (w - 78., 1, "l >")] {
                let hot = ui.target(x, 0., 40., 30., Action::Menu(self.tab.adjacent(step)));
                ui.center(
                    x,
                    15.,
                    40.,
                    Mono,
                    14.,
                    label,
                    if hot { ACCENT } else { TEXT },
                );
            }
        }
        ui.small_button(w - 18., 15., Icon::Close, Action::MenuDismiss);
        let page = Self::page(h);
        for (i, item) in self.rows.iter().enumerate().skip(self.first).take(page) {
            let y = TOP + (i - self.first) as f32 * ROW;
            if item.split {
                ui.box_at(12., y - 1., w - 24., 1., EDGE);
            }
            ui.target(5., y, w - 10., ROW, Action::MenuRow(i));
            let active = self.selected == i;
            if active {
                ui.box_at(6., y + 1., w - 12., ROW - 2., ACTIVE);
                ui.label(12., y + 14., 16., Mono, 14., ">", ACCENT);
            }
            let tint = if !item.enabled {
                DIM
            } else if active {
                WHITE
            } else {
                TEXT
            };
            ui.label(30., y + 14., w - 111., Mono, 15., item.name, tint);
            let used = ui.width(Mono, 14., item.hint);
            ui.label(
                w - 16. - used,
                y + 14.,
                used + 1.,
                Mono,
                14.,
                item.hint,
                if active { ACCENT } else { DIM },
            );
        }
        if page < self.rows.len() {
            ui.scroll(TOP, h - TOP - 4., self.first, self.rows.len(), page);
        }
        ui.border(0., 0., w, h, EDGE);
        ui.box_at(0., 0., w, 1., ACCENT);
    }
}

impl Editor {
    fn build_menu(&self, tab: Tab, point: Option<[f64; 2]>) -> Menu {
        use super::controls::Control as Property;
        use files::Control as File;
        use Action as A;
        let mut m = Menu::new(tab, point);
        let s = &self.studio.state;
        let selected = self.selected_id().is_some();
        match tab {
            Tab::File => {
                m.action("New scene...", "^N", A::Files(File::New));
                m.action("Open scene...", "^O", A::Files(File::Open));
                m.command("Reload from disk", ":reload", "reload");
                m.action("Save", "^S", A::Save).split = true;
                m.action("Save as...", "^Sh-S", A::Files(File::SaveAs));
                m.action("New scene variant...", ":variant", A::Files(File::Variant));
                m.action("Scene layers...", ":layers", A::TargetLayer(None))
                    .split = true;
                m.command("Save active file", ":wlayer", "wlayer");
                m.action("Import asset...", "i", A::Import).split = true;
                m.action(
                    "Build project...",
                    ":package",
                    A::Package(super::package::Control::Open),
                )
                .split = true;
                m.command("Save and quit", ":wq", "wq").split = true;
                m.command("Quit", ":q", "quit");
            }
            Tab::Edit => {
                let (undos, redos) = self.history_depth();
                m.action("Undo", "u", A::Undo).enabled = undos > 0;
                m.action("Redo", "^R", A::Redo).enabled = redos > 0;
                m.action("Find entity...", "/", A::Prompt(Prompt::Tree))
                    .split = true;
                m.prompt("Select by name...", "", "select ");
                m.action("Duplicate", "^D", A::Duplicate).enabled = selected;
                m.command("Group", "^G", "group").enabled = selected;
                m.command("Ungroup", "^Sh-G", "ungroup").enabled = selected;
                m.action("Delete", "Del", A::Delete).enabled = selected;
                m.action("Command line", ":", A::Prompt(Prompt::Command))
                    .split = true;
                m.action("Settings", "F2", A::Settings);
            }
            Tab::Create => {
                m.command("Empty object", "", "new empty");
                m.command("Camera", "", "new camera");
                m.command("Point light", "", "new light");
                m.command("Particle emitter", "", "new emitter");
                m.action("Child object...", "N", A::Child).enabled = selected;
                m.action("Add component...", "", A::AddPart).enabled = selected;
                m.prompt("Place model...", "", "place ").split = true;
                m.prompt("Place prefab...", "", "prefab ");
                m.action("Material...", "M", A::Material(material::Control::New));
                m.action("Voxel brush", "b", A::Key(KeyCode::KeyB));
                m.action(
                    "Select voxel region",
                    "B",
                    A::Region(super::RegionOp::Select),
                );
                m.action(
                    "Paste voxel region",
                    ":paste",
                    A::Region(super::RegionOp::Paste),
                )
                .enabled = self.voxel_clipboard.is_some();
            }
            Tab::View => {
                m.action("Hierarchy", "^1", A::Focus(Focus::Tree));
                m.action("Scene", "^2", A::Focus(Focus::Viewport));
                m.action("Inspector", "^3", A::Focus(Focus::Inspector));
                m.action("Assets", "^4", A::Focus(Focus::Assets));
                m.command("Console", "^5", "console");
                m.command("Frame profiler", "^6", "profiler");
                m.action("World parameters", "o", A::World);
                m.action(
                    if s.sizes.solo {
                        "Restore panels"
                    } else {
                        "Maximize scene"
                    },
                    "Sh-Space",
                    A::Solo,
                )
                .split = true;
                m.action(
                    if s.sizes.wide { "Restore bottom dock" } else { "Widen bottom dock" },
                    "^W o",
                    A::Wide,
                );
                m.command("Reset layout", ":layout", "layout");
                m.action("Frame selection", "f", A::Frame).enabled = selected;
                m.prompt("Look through camera...", ":pilot", "pilot ");
                m.action(
                    if s.timeline.is_some() {
                        "Close timeline"
                    } else {
                        "Animation timeline"
                    },
                    "F8",
                    A::Timeline(if s.timeline.is_some() {
                        timeline::Control::Close
                    } else {
                        timeline::Control::Open
                    }),
                )
                .enabled = selected || s.timeline.is_some();
                m.action(
                    if s.grid { "Hide grid" } else { "Show grid" },
                    "\\",
                    A::Grid,
                );
                m.prompt("Work plane...", ":grid", "grid ");
                m.action("Play", "F5", A::Play).split = true;
            }
            Tab::Assets => {
                m.action(
                    "Project library",
                    "P",
                    A::Project(super::library::Control::Open),
                );
                m.action(
                    "Find in project...",
                    "^Shift+P",
                    A::Project(super::library::Control::Search),
                );
                m.action("Search scene assets...", "/", A::Prompt(Prompt::Assets));
                m.action(
                    if s.gallery.list {
                        "Show thumbnails"
                    } else {
                        "Show asset list"
                    },
                    "L",
                    A::AssetList,
                );
                m.command("Find references", "U", "uses").enabled = s.gallery.get().is_some();
                m.command("Definitions", "", "definitions");
                m.command("Project inputs", "", "inputs");
                m.command("Check dependencies", "", "audit");
                m.command("Watch sources", "", "watch");
                m.action("All assets", "", A::Filter(Filter::All));
                m.action("Models", "", A::Filter(Filter::Models));
                m.action("Prefabs", "", A::Filter(Filter::Prefabs));
                m.action("Rigs", "", A::Filter(Filter::Rigs));
                m.action("Meshes", "", A::Filter(Filter::Meshes));
                m.action("Sounds", "", A::Filter(Filter::Sounds));
                m.action("Materials", "", A::Filter(Filter::Materials));
                m.action("New material...", "M", A::Material(material::Control::New))
                    .split = true;
                m.prompt("Edit material...", "m", "editmat ");
                m.action("Import asset...", "i", A::Import);
                m.prompt("Export prefab...", "", "export ").enabled = selected;
                m.command("Prefab overrides", "", "overrides").enabled = s.inspector.linked;
                m.prompt("Fork prefab...", "", "fork ").enabled = s.inspector.linked;
            }
            Tab::Selection => {
                m.action("Frame", "f", A::Frame);
                if s.inspector.linked {
                    m.command("Prefab overrides", "", "overrides");
                }
                if s.inspector.has_camera() {
                    m.command("Pilot camera", "v", "pilot");
                    m.command("Align to viewport", "^Sh-F", "align");
                    m.command("Use for Play", ":spawn", "spawn");
                    m.command("Align and use for Play", ":shot", "shot");
                }
                m.prompt("Rename...", "", "rename ");
                m.action("Duplicate", "^D", A::Duplicate);
                m.action("Toggle enabled", "", A::Enabled);
                m.action("Add component...", "", A::AddPart).split = true;
                m.action("Add child...", "N", A::Child);
                m.command("Group", "^G", "group");
                m.command("Ungroup", "^Sh-G", "ungroup");
                m.prompt("Parent to...", "", "parent ");
                m.command("Move to root", "", "parent /");
                m.action("Revert in this layer", ":revert", A::Revert)
                    .enabled = s.inspector.overrides || self.selection_ids().len() > 1;
                m.prompt("Export prefab...", "", "export ").split = true;
                m.action("Delete", "Del", A::Delete).split = true;
            }
            Tab::Asset => {
                let gallery = &s.gallery;
                match gallery.get() {
                    Some((Filter::Materials, _)) => {
                        m.action("Paint", "Enter", A::Asset(gallery.selected));
                        m.action(
                            "Edit material",
                            "m",
                            A::Material(material::Control::Edit(gallery.selected)),
                        );
                    }
                    Some((kind, _)) => {
                        m.action("Place in scene", "Enter", A::Asset(gallery.selected));
                        if *kind == Filter::Models || kind.media().is_some() {
                            m.action("Reimport asset", "R", A::Reimport);
                        }
                    }
                    None => {}
                }
                m.command("Find references", "U", "uses").enabled = gallery.get().is_some();
                m.action("New material...", "M", A::Material(material::Control::New))
                    .split = true;
                m.action("Import asset...", "i", A::Import);
            }
            Tab::Field => {
                let ins = &s.inspector;
                let i = ins.cursor;
                if let Some(v) = ins.get(i) {
                    m.action("Edit", "Enter", v.action(i, false));
                    m.action("Type value", "i", A::Prompt(Prompt::Value(i)));
                    m.action("Reset field", "Bksp", A::Property(Property::Reset(i)));
                }
                if self.group.multiple() {
                    m.action(
                        if ins.shared() {
                            "Edit active only"
                        } else {
                            "Edit shared fields"
                        },
                        "A",
                        A::EditShared,
                    );
                }
                if !ins.shared() {
                    m.action("Add component...", "", A::AddPart).enabled = selected;
                    m.prompt("Remove component...", "", "remove ").enabled = selected;
                }
            }
        }
        if !m.rows.first().is_some_and(|r| r.enabled) {
            m.step(1, s.layout);
        }
        m
    }

    pub(super) fn show_menu(&mut self, tab: Tab, point: Option<[f64; 2]>) {
        self.studio.state.menu = Some(self.build_menu(tab, point));
        self.studio.state.hover = None;
        self.studio.state.cancel_motion();
        self.studio.state.dirty = true;
        self.status(None);
    }
    pub(in crate::viewer) fn dismiss_menu(&mut self) {
        if self.studio.state.menu.is_none() {
            return;
        }
        self.studio.state.menu = None;
        self.studio.state.dirty = true;
        self.studio.state.hover = None;
    }
    pub(super) fn choose_menu(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        index: usize,
    ) -> Result<Request> {
        let Some(r) = self
            .studio
            .state
            .menu
            .as_ref()
            .and_then(|m| m.rows.get(index))
            .filter(|r| r.enabled)
        else {
            return Ok(Request::Handled);
        };
        let run = r.run.clone();
        self.dismiss_menu();
        match run {
            Run::Action(a) => self.perform(scene, live, a),
            Run::Ex(cmd) => self.ex(scene, live, cmd),
            Run::Prompt(cmd) => {
                self.prompt(Prompt::Command, cmd)?;
                Ok(Request::Handled)
            }
        }
    }

    pub(super) fn menu_key(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        key: KeyCode,
        mods: Mods,
        repeat: bool,
    ) -> Result<Request> {
        use KeyCode::*;
        let state = &mut self.studio.state;
        let menu = state.menu.as_mut().unwrap();
        let tab = menu.tab;
        state.repaint |= super::POPUP;
        match key {
            Escape | F10 => self.dismiss_menu(),
            Enter | NumpadEnter | Space if !repeat => {
                let i = menu.selected;
                return self.choose_menu(scene, live, i);
            }
            KeyJ | ArrowDown => menu.step(1, state.layout),
            KeyK | ArrowUp => menu.step(-1, state.layout),
            Home | KeyG if !mods.shift_key() => {
                menu.selected = menu.rows.len() - 1;
                menu.step(1, state.layout);
            }
            End | KeyG => {
                menu.selected = 0;
                menu.step(-1, state.layout);
            }
            KeyH | ArrowLeft | KeyL | ArrowRight | Tab if menu.point.is_none() => {
                let prev = matches!(key, KeyH | ArrowLeft) || mods.shift_key();
                self.show_menu(tab.adjacent(if prev { -1 } else { 1 }), None);
            }
            _ => {
                if let Some(t) = self::Tab::shortcut(key, mods) {
                    self.show_menu(t, None);
                }
            }
        }
        Ok(Request::Handled)
    }
}

impl Editor {
    pub(super) fn menu_motion(&mut self, region: u8, action: Option<&Action>) {
        let state = &mut self.studio.state;
        let Some(menu) = state.menu.as_mut() else {
            return;
        };
        match action {
            Some(Action::Menu(t))
                if region != super::POPUP && menu.point.is_none() && menu.tab != *t =>
            {
                self.show_menu(*t, None);
            }
            Some(Action::MenuRow(i))
                if menu.selected != *i && menu.rows.get(*i).is_some_and(|r| r.enabled) =>
            {
                menu.selected = *i;
                state.repaint |= super::POPUP;
            }
            _ => {}
        }
        if region == super::POPUP && self.studio.state.hover.as_ref() != action {
            self.studio.state.hover = action.cloned();
            self.studio.state.repaint |= super::POPUP;
        }
    }
    pub(super) fn menu_at_focus(&mut self) {
        let state = &self.studio.state;
        let (tab, rect) = match state.focus {
            Focus::Tree => (
                if self.selected_id().is_some() {
                    Tab::Selection
                } else {
                    Tab::Create
                },
                state.layout.tree,
            ),
            Focus::Inspector if state.world.is_none() && self.brush.is_none() => {
                (Tab::Field, state.layout.inspector)
            }
            Focus::Assets => (
                if state.prefab().is_some() {
                    Tab::Selection
                } else if state.detail.is_none() && state.gallery.get().is_some() {
                    Tab::Asset
                } else {
                    Tab::Assets
                },
                state.layout.assets,
            ),
            _ => (Tab::View, state.layout.viewport),
        };
        self.show_menu(tab, Some([rect.x as f64 + 8., rect.y as f64 + 30.]));
    }
    pub(in crate::viewer) fn dock_context(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
    ) -> Result<Option<Request>> {
        use super::controls::Control as Field;
        if self.studio.state.library.reviewing() {
            return Ok(Some(Request::Handled));
        }
        let Some(p) = self.cursor else {
            return Ok(None);
        };
        if !self.docked()
            || self.playing()
            || self.graphics_open()
            || self.importing()
            || self.rebuilding()
        {
            return Ok(None);
        }
        if self.studio.state.menu.is_some() {
            self.dismiss_menu();
            return Ok(Some(Request::Handled));
        }
        if self.dock_text_input()
            || self.studio.state.route.is_some()
            || self.pointer_over_viewport()
            || self.drag.is_some()
            || self.marquee.is_some()
            || self.drawing_slab()
            || self.studio.state.row_drag.is_some()
            || self.studio.state.asset_drag.is_some()
            || self.studio.state.resize.is_some()
        {
            return Ok(None);
        }
        self.guard_material()?;
        let layout = self.studio.state.layout;
        let tab = match self.studio.action(p).cloned() {
            Some(Action::Entity(id) | Action::Expand(id)) => {
                self.focus_dock(Focus::Tree);
                if let Some(row) = scene.row_of(id) {
                    if !self.group.contains(id) {
                        self.select_dock_row(scene, live, row)?;
                    }
                } else {
                    return Ok(Some(Request::Handled));
                }
                Tab::Selection
            }
            Some(
                Action::Asset(i)
                | Action::InspectAsset(i)
                | Action::Material(material::Control::Edit(i)),
            ) => {
                self.focus_dock(Focus::Assets);
                self.studio.state.gallery.choose(i);
                Tab::Asset
            }
            Some(
                Action::Prompt(Prompt::Value(i))
                | Action::Property(
                    Field::Open(i) | Field::Drag(i) | Field::Adjust(i, _) | Field::Reset(i),
                ),
            ) => {
                self.focus_dock(Focus::Inspector);
                let ins = &mut self.studio.state.inspector;
                ins.cursor = i;
                ins.step(0);
                Tab::Field
            }
            _ if layout.tree.holds(p) => Tab::Create,
            _ if layout.assets.holds(p) => Tab::Assets,
            _ if layout.inspector.holds(p)
                && self.studio.state.world.is_none()
                && self.brush.is_none() =>
            {
                Tab::Field
            }
            _ => Tab::View,
        };
        self.show_menu(tab, Some(p));
        Ok(Some(Request::Handled))
    }
}
