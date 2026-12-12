//! The window editor. Authored edits go through the same scene and undo
//! history as the viewport. Docks occupy window pixels outside the view.
mod arrange;
mod asset_search;
mod brush;
mod cameras;
mod chrome;
mod color;
mod command;
mod controls;
mod diagnostics;
mod draw;
mod files;
mod gallery;
mod icons;
mod input;
mod inspector;
mod layers;
mod layout;
mod library;
mod material;
mod media;
mod menu;
mod motions;
mod package;
mod patrol;
mod place;
mod prefab;
mod project;
mod references;
mod region;
mod runtime;
mod scroll;
mod source;
mod thumbnail;
mod timeline;
mod tree;
mod watch;
#[cfg(test)]
mod workflow;
mod world;

use super::{
    brush::{region::Op as RegionOp, Form, ToolAction},
    handles::Tool,
    text::Line as EditLine,
    Editor, Live, Rect,
};
use anyhow::Result;
use ash::vk;
use draw::{Dock, Fonts};
use gallery::Filter;
pub(in crate::viewer) use input::Request;
use layout::{Layout, Sizes, Split};
use voxel_engine::gpu::Gpu;
use voxel_scene::{graphics::TraceRate, Id, Scene};
use winit::keyboard::KeyCode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    Tree,
    #[default]
    Viewport,
    Inspector,
    Assets,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prompt {
    Tree,
    Fields,
    Assets,
    Project,
    Collection(library::NameOp),
    References,
    Output,
    Log,
    Command,
    Value(usize),
    Parameter(usize),
    Material(material::Field),
    Placement(place::Field),
    Patrol(patrol::Field),
    Timeline(timeline::Field),
}

#[derive(Clone, PartialEq, Eq)]
enum Action {
    Caret(usize),
    Menu(menu::Tab),
    MenuRow(usize),
    MenuInside,
    MenuDismiss,
    Files(files::Control),
    Grid,
    World,
    CloseWorld,
    PromptGenerate,
    WriteLayer(String),
    TargetLayer(Option<usize>),
    Revert,
    Focus(Focus),
    Prompt(Prompt),
    Clear(Prompt),
    Brush(ToolAction),
    Region(RegionOp),
    Material(material::Control),
    Placement(place::Control),
    Prefab(prefab::Control),
    References(references::Control),
    Package(package::Control),
    Sources(watch::Control),
    Diagnostic(diagnostics::Control),
    Patrol(patrol::Control),
    Timeline(timeline::Control),
    Property(controls::Control),
    SizePrompt,
    Complete(usize),
    Child,
    RemovePart(String),
    Entity(Id),
    Expand(Id),
    Collapse,
    Asset(usize),
    Listen(usize),
    Filter(Filter),
    AssetList,
    Project(library::Control),
    Scroll(scroll::Track),
    InspectAsset(usize),
    Toggle(usize),
    Read(usize),
    EditShared,
    Enabled,
    Camera(cameras::Command),
    AddPart,
    Create,
    Import,
    Reimport,
    ImportKey(KeyCode),
    Source(super::assets::source::Op),
    Key(KeyCode),
    Save,
    Undo,
    Redo,
    Settings,
    Quality,
    Solo,
    Wide,
    Play,
    Pause,
    Step,
    Frame,
    Duplicate,
    Delete,
}

struct Input {
    prompt: Prompt,
    line: EditLine,
    original: String,
    asset_position: Option<(usize, usize)>,
    target: Option<(Id, u64, usize)>,
    field_target: Option<inspector::EditTarget>,
    generation: Option<u64>,
}

const STATUS: u8 = 1 << 5;
const POPUP: u8 = 1 << 6;
const INSPECTOR: u8 = 1 << 3;

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
pub(in crate::viewer) enum PreviewStatus {
    #[default]
    Ready,
    Building,
    Failed,
}

#[derive(Default)]
struct State {
    // Subset of the six persistent docks invalidated by pointer motion.
    // Structure, selection and layout changes paint all of them.
    repaint: u8,
    hover_region: u8,
    layout: Layout,
    sizes: Sizes,
    focus: Focus,
    hover: Option<Action>,
    tree: tree::Tree,
    row_drag: Option<arrange::RowDrag>,
    asset_drag: Option<place::Drag>,
    inspector: inspector::Inspector,
    control: Option<controls::Panel>,
    scrub: Option<controls::Scrub>,
    world: Option<world::World>,
    material: Option<material::Draft>,
    gallery: gallery::Gallery,
    library: library::Library,
    watch: watch::Watch,
    history: diagnostics::History,
    post_game: Option<Box<diagnostics::Panel>>,
    audition: voxel_audio::Audition,
    listening: Option<String>,
    timeline: Option<timeline::Panel>,
    detail: Option<Detail>,
    package: Option<Box<package::Panel>>,
    route: Option<patrol::Route>,
    files: Option<files::Picker>,
    menu: Option<menu::Menu>,
    grid: bool,
    plane: voxel_engine::grid::Plane,
    input: Option<Input>,
    selecting_text: bool,
    line: command::Line,
    chord: Option<KeyCode>,
    count: Option<usize>,
    preview: Option<Id>,
    quality: Option<TraceRate>,
    // None in Edit, Some(paused) during an in-window playtest.
    playing: Option<bool>,
    play_captured: bool,
    runtime: Option<Box<runtime::Session>>,
    mesh: PreviewStatus,
    formation: PreviewStatus,
    resize: Option<Split>,
    scroll_drag: Option<scroll::Drag>,
    dirty: bool,
    modified: bool,
    placing: bool,
    first: bool,
    camera: Option<voxel_engine::types::Camera>,
}

/// The lower dock shares one slot for contextual lists. Opening a
/// different one drops any reference scan. Builds belong to the document
/// and can finish while the user is in another dock.
enum Detail {
    Prefab(Box<prefab::Panel>),
    References(Box<references::Panel>),
    Sources(watch::Panel),
    Diagnostic(Box<diagnostics::Panel>),
    Package,
    Library,
}
impl Detail {
    fn scroll(&mut self, lines: isize, package: Option<&mut package::Panel>) {
        match self {
            Self::Library => {} // Independent folder and result areas handle the wheel.
            Self::Prefab(p) => p.scroll(lines),
            Self::References(p) => p.scroll(lines),
            Self::Sources(p) => p.scroll(lines),
            Self::Diagnostic(p) => p.scroll(lines),
            Self::Package => {
                if let Some(p) = package {
                    p.scroll(lines);
                }
            }
        }
    }

    fn draw(&self, ui: &mut draw::Ui, state: &State, scene: &Scene) {
        match self {
            Self::Library => state.library.draw(ui, state),
            Self::Prefab(p) => p.draw(ui, state, scene),
            Self::References(p) => p.draw(ui, state, scene),
            Self::Sources(p) => p.draw(ui, state, scene),
            Self::Diagnostic(p) => p.draw(ui, state),
            Self::Package => {
                if let Some(p) = &state.package {
                    p.draw(ui, state, scene)
                }
            }
        }
    }
}

impl State {
    fn prefab(&self) -> Option<&prefab::Panel> {
        match &self.detail {
            Some(Detail::Prefab(p)) => Some(p),
            _ => None,
        }
    }

    fn prefab_mut(&mut self) -> Option<&mut prefab::Panel> {
        match &mut self.detail {
            Some(Detail::Prefab(p)) => Some(p),
            _ => None,
        }
    }

    fn rate(&self) -> TraceRate {
        self.quality.unwrap_or(TraceRate::Quarter)
    }
    fn editing(&self, p: Prompt) -> bool {
        self.input.as_ref().is_some_and(|i| i.prompt == p)
    }
    fn update(&mut self, scene: &Scene, selected: Option<Id>, selection: &[Id]) {
        self.inspector.check_scope(if self.playing.is_some() {
            &[]
        } else {
            selection
        });
        if self.preview.is_some_and(|id| {
            Some(id) != selected
                || !scene.row_of(id).is_some_and(|i| {
                    scene.stage().in_use(i)
                        && scene.stage().entities()[i].parts.get("View").is_some()
                })
        }) {
            self.preview = None;
        }
        let l = self.layout;
        let s = l.scale as f32;
        self.tree.update(scene, selected, l.tree.h as f32 / s);
        if self.playing.is_none() {
            match &mut self.detail {
                Some(Detail::Prefab(panel)) => {
                    if !panel.update(scene, selected, l.assets.h as f32 / s) {
                        self.detail = None;
                    }
                }
                Some(Detail::References(panel)) => panel.layout(l.assets.h as f32 / s),
                Some(Detail::Sources(panel)) => panel.layout(l.assets.h as f32 / s),
                Some(Detail::Diagnostic(_)) => {}
                Some(Detail::Library) => self
                    .library
                    .layout(l.assets.w as f32 / s, l.assets.h as f32 / s),
                Some(Detail::Package) => {
                    if let Some(panel) = &mut self.package {
                        panel.layout(l.assets.h as f32 / s);
                    }
                }
                None => {}
            }
        }
        if let Some(input) = self.input.as_ref().filter(|p| p.prompt == Prompt::Command) {
            self.line
                .update(scene, selected, input, l.assets.h as f32 / s);
        } else if let Some(panel) = self.timeline.as_mut().filter(|_| self.playing.is_none()) {
            panel.layout(l.assets.h as f32 / s);
        } else if self.detail.is_none() && self.playing.is_none() {
            self.gallery
                .update(scene, l.assets.w as f32 / s, l.assets.h as f32 / s);
        }
        if let Some(world) = &mut self.world {
            world.update(scene, l.inspector.h as f32 / s);
        } else {
            self.inspector
                .update(scene, selected, l.inspector.h as f32 / s);
            if let Some(panel) = self.control.as_mut() {
                panel.layout(&self.inspector, l.inspector.h as f32 / s);
            }
        }
        if let Some(menu) = &mut self.menu {
            menu.reveal(l);
        }
        self.modified = scene.has_unsaved_changes();
    }
}

#[derive(Default)]
pub(super) struct Studio {
    pub mounted: bool,
    state: State,
    docks: [Dock; 6],
    popup: Dock,
    stamp: Option<(u64, u64, Option<Id>)>,
    fonts: Option<Fonts>,
}

impl Studio {
    fn action(&self, p: [f64; 2]) -> Option<&Action> {
        self.hit(p).1
    }

    fn hit(&self, p: [f64; 2]) -> (u8, Option<&Action>) {
        if self.state.menu.is_some() {
            if let Some(action) = self.popup.action(p) {
                return (POPUP, Some(action));
            }
        }
        self.docks
            .iter()
            .enumerate()
            .find_map(|(index, d)| d.action(p).map(|action| (1 << index, Some(action))))
            .unwrap_or((0, None))
    }

    pub fn destroy(&mut self, gpu: &mut Gpu) {
        self.popup.destroy(gpu);
        for dock in &mut self.docks {
            dock.destroy(gpu);
        }
    }
}

impl Editor {
    pub fn for_document(&self, scene: &Scene, live: &Live, locate: Option<&str>) -> Result<Self> {
        let mut next = Self::default();
        next.toggle(true);
        next.was_locked = self.was_locked;
        next.cursor = self.cursor;
        next.voxel_clipboard = self.voxel_clipboard.clone();
        next.studio.state.sizes = self.studio.state.sizes;
        next.studio.state.quality = self.studio.state.quality;
        next.mount(scene, Some(live))?;
        if let Some(id) = locate {
            let row = scene
                .stage()
                .row(id)
                .ok_or_else(|| anyhow::anyhow!("No such entity {id}"))?;
            next.select_dock_row(scene, Some(live), row)?;
            next.focus_dock(Focus::Tree);
        }
        Ok(next)
    }

    pub fn adopt_document(&mut self, gpu: &mut Gpu, mut next: Self) {
        next.slots = std::mem::take(&mut self.slots);
        for (_, version) in &mut next.slots {
            *version = None;
        }
        next.studio.fonts = self.studio.fonts.take();
        self.destroy(gpu);
        *self = next;
    }

    pub(super) fn work_plane(&self) -> Option<voxel_engine::grid::Plane> {
        let state = &self.studio.state;
        (self.active && self.docked() && !self.playing() && state.grid).then_some(state.plane)
    }

    pub fn grid_projection(&self, eye: glam::DVec3) -> Option<voxel_engine::grid::Projection> {
        self.work_plane()?.project(eye, super::SELECT_M)
    }

    pub fn mount(&mut self, scene: &Scene, live: Option<&Live>) -> Result<()> {
        crate::journal::attach();
        let state = &mut self.studio.state;
        state.dirty = true;
        if !self.studio.mounted {
            state.first = true;
            self.studio.mounted = true;
            state.grid = scene.stage().generator()?.1 == "core:empty";
        }
        if self.selected.is_none() && state.first {
            let stage = scene.stage();
            let row = stage
                .entities()
                .iter()
                .position(|r| r.from.is_some())
                .or_else(|| {
                    stage.entities().iter().position(|r| {
                        ["Placed", "MeshActor", "Animated", "Formation", "View"]
                            .iter()
                            .any(|kind| r.parts.get(kind).is_some())
                    })
                });
            state.first = false;
            if let Some(row) = row {
                self.select_row(scene, live, row)?;
                self.browser = None;
            }
        }
        Ok(())
    }

    pub(in crate::viewer::editor) fn reveal_dock_model(&mut self, name: &str) {
        let state = &mut self.studio.state;
        state.focus = Focus::Assets;
        state.timeline = None;
        state.detail = None;
        state.gallery.reveal(name);
        state.dirty = true;
    }

    pub fn docked(&self) -> bool {
        self.studio.mounted && (self.active || self.playing())
    }

    pub fn playing(&self) -> bool {
        self.studio.state.playing.is_some()
    }

    pub fn set_play_capture(&mut self, captured: bool) {
        if self.playing() && self.studio.state.play_captured != captured {
            self.studio.state.play_captured = captured;
            self.studio.state.repaint |= STATUS | (1 << 1) | (1 << 4);
        }
    }

    pub fn set_playing(&mut self, playing: Option<bool>) {
        self.studio.state.play_captured = false;
        self.active = playing.is_none();
        if let Some(panel) = &mut self.studio.state.timeline {
            panel.pause();
            panel.cancel();
        }
        self.studio.state.audition.stop();
        self.studio.state.listening = None;
        if playing.is_none() && self.playing() {
            self.studio.state.snapshot_game();
            self.studio.state.leave_runtime();
        } else if !self.playing() && playing.is_some() {
            self.studio.state.enter_runtime(self.selected_id());
        }
        if let Some(runtime) = &mut self.studio.state.runtime {
            runtime.invalidated();
        }
        self.studio.state.input = None;
        self.studio.state.playing = playing;
        self.studio.state.menu = None;
        self.studio.state.dirty = true;
        self.studio.state.hover = None;
        self.studio.state.resize = None;
        self.studio.state.scroll_drag = None;
        self.studio.state.cancel_motion();
        self.invalidate_handles();
        self.status(None);
    }

    pub(super) fn dock_text_input(&self) -> bool {
        self.studio.state.library.reviewing()
            || self.studio.state.input.is_some()
            || self.studio.state.files.is_some()
            || self.studio.state.menu.is_some()
            || self.studio.state.control.is_some()
            || self.studio.state.scrub.is_some()
            || self
                .studio
                .state
                .timeline
                .as_ref()
                .is_some_and(timeline::Panel::dragging)
    }

    pub fn mesh_status(&self) -> PreviewStatus {
        self.studio.state.mesh
    }

    pub fn set_mesh_status(&mut self, status: PreviewStatus) {
        self.studio.state.mesh = status;
        self.studio.state.repaint |= STATUS;
    }

    pub fn formation_status(&self) -> PreviewStatus {
        self.studio.state.formation
    }

    pub fn set_formation_status(&mut self, status: PreviewStatus) {
        self.studio.state.formation = status;
        self.studio.state.repaint |= STATUS;
    }

    pub fn check_routes(&self, action: &str) -> Result<()> {
        match self.formation_status() {
            PreviewStatus::Ready => Ok(()),
            PreviewStatus::Building => {
                anyhow::bail!("Planning routes. Try {action} again when ready")
            }
            PreviewStatus::Failed => {
                anyhow::bail!("Fix the formation or undo the change before {action}")
            }
        }
    }

    pub fn can_start_play(&self) -> Result<()> {
        self.check_routes("Play")?;
        match self.mesh_status() {
            PreviewStatus::Ready => {}
            PreviewStatus::Building => anyhow::bail!("Preparing the mesh preview for Play"),
            PreviewStatus::Failed => anyhow::bail!("Check the mesh preview before Play"),
        }
        anyhow::ensure!(
            self.active
                && self.docked()
                && !self.rebuilding()
                && !self.graphics_open()
                && !self.importing()
                && !self.dock_text_input()
                && self.studio.state.material.is_none()
                && self.studio.state.route.is_none()
                && self.drag.is_none()
                && self.marquee.is_none()
                && !self.drawing_slab()
                && !self.releasing_drag,
            "Finish the current edit before Play"
        );
        Ok(())
    }

    pub fn viewport_navigation(&self) -> bool {
        self.active
            && self.docked()
            && !self.graphics_open()
            && !self.dock_text_input()
            && self.drag.is_none()
            && self.marquee.is_none()
            && !self.releasing_drag
            && !self.rebuilding()
            && !self.drawing_slab()
            && self.studio.state.resize.is_none()
            && self.studio.state.scroll_drag.is_none()
            && self.studio.state.row_drag.is_none()
            && self.studio.state.asset_drag.is_none()
            && !self.importing()
            && self.browser.is_none()
            && self.pointer_over_viewport()
    }

    pub fn focus_viewport(&mut self) {
        self.studio.state.focus = Focus::Viewport;
        self.studio.state.dirty = true;
        self.studio.state.cancel_motion();
        self.end_camera_preview();
        self.status(None);
    }

    pub fn pointer_over_viewport(&self) -> bool {
        self.cursor
            .is_some_and(|p| self.studio.state.layout.viewport.holds(p))
    }

    pub fn layout_docks(&mut self, window: vk::Extent2D, dpi: f64) {
        if !self.docked() {
            return;
        }
        let state = &mut self.studio.state;
        let next = Layout::new([window.width, window.height], dpi, state.sizes, state.focus);
        if state.layout != next {
            state.layout = next;
            state.dirty = true;
            state.hover = None;
            self.invalidate_handles();
        }
    }

    pub fn viewport(&self, w: u32, h: u32, extent: vk::Extent2D) -> vk::Rect2D {
        if self.docked() && self.studio.state.layout.size == [extent.width, extent.height] {
            self.studio.state.layout.displayed()
        } else {
            super::super::shown_area(w, h, extent)
        }
    }

    pub fn preview_rate(&self) -> Option<TraceRate> {
        (self.docked() && self.active).then(|| self.studio.state.rate())
    }

    pub fn prepare_docks(
        &mut self,
        gpu: &mut Gpu,
        slot: usize,
        format: vk::Format,
        scene: &Scene,
        camera: &voxel_engine::types::Camera,
    ) -> Result<()> {
        if !self.docked() {
            return Ok(());
        }
        self.paint_docks(scene, camera);
        for dock in &mut self.studio.docks {
            dock.upload(gpu, slot, format)?;
        }
        if self.studio.state.menu.is_some() {
            self.studio.popup.upload(gpu, slot, format)?;
        }
        Ok(())
    }

    pub(in crate::viewer::editor) fn repaint_region(&mut self) {
        self.studio.state.repaint |= INSPECTOR;
    }

    pub(in crate::viewer::editor) fn repaint_import(&mut self) {
        self.studio.state.repaint |= (1 << 4) | STATUS;
    }

    fn paint_docks(&mut self, scene: &Scene, camera: &voxel_engine::types::Camera) {
        let layout = self.studio.state.layout;
        if let Some(picker) = self
            .palette
            .as_mut()
            .and_then(|p| p.import.as_mut())
            .and_then(|ui| ui.picker.as_mut())
        {
            let changed = picker.poll();
            picker.layout(source::page(layout.assets.h as f32 / layout.scale as f32));
            if changed {
                self.repaint_import();
            }
        }
        let selected = self.inspected_id();
        if self.studio.state.package.as_mut().is_some_and(|p| p.poll()) {
            self.studio.state.repaint |= STATUS | (1 << 4);
        }
        let state = &mut self.studio.state;
        let visible = state.library_open();
        if state.library.poll(scene, visible) {
            state.dirty = true;
        }
        if let Some(Detail::References(panel)) = &mut self.studio.state.detail {
            if panel.poll() {
                self.studio.state.dirty = true;
            }
        }
        let tool = self.tool();
        let brush = self.brush.is_some();
        let importing = self.palette.as_ref().and_then(|p| p.import.as_ref());
        let rebuilding = self.rebuilding();
        let stamp = (self.revision, scene.inspection_revision(), selected);
        let state = &mut self.studio.state;
        let layout = state.layout;
        let fonts = self.studio.fonts.get_or_insert_with(Fonts::default);
        let docks = &mut self.studio.docks;
        state.camera = Some(*camera);
        state.placing =
            self.palette.as_ref().is_some_and(|p| p.placing()) && state.playing.is_none();
        let mut regions = std::mem::take(&mut state.repaint);
        if state.update_monitor() {
            regions |= 1 << 4;
        }
        if state.listening.is_some() {
            if let Some(result) = state.audition.poll() {
                state.listening = None;
                regions |= 1 << 4;
                if let Err(error) = result {
                    self.notice = Some(format!("Preview failed   {error:#}"));
                    regions |= STATUS;
                }
            }
        }
        let updated=state.gallery.media.changed() | state.gallery.tiles.changed();
        if updated && state.detail.is_none() && state.playing.is_none() && state.timeline.is_none() {
            regions |= 1 << 4;
        }
        if state.dirty || self.studio.stamp != Some(stamp) {
            state.update(scene, selected, self.group.ids());
            regions = u8::MAX;
        }
        if regions != 0 {
            let hover = state.hover.as_ref();
            let s = layout.scale;
            if regions & (1 << 0) != 0 {
                docks[0].paint(layout.title, s, fonts, hover, |ui| {
                    chrome::title(ui, state, scene)
                });
            }
            if regions & (1 << 1) != 0 {
                docks[1].paint(layout.tools, s, fonts, hover, |ui| {
                    chrome::tools(ui, state, tool, brush)
                });
            }
            if regions & (1 << 2) != 0 {
                docks[2].paint(layout.tree, s, fonts, hover, |ui| {
                    tree::draw(ui, state, scene, selected, &self.group)
                });
            }
            if regions & INSPECTOR != 0 {
                docks[3].paint(layout.inspector, s, fonts, hover, |ui| {
                    if let Some(runtime) = &state.runtime {
                        inspector::draw_runtime(ui, state, scene, runtime);
                    } else if let Some(route) = &state.route {
                        route.draw(ui, state);
                    } else if let Some(draft) = &state.material {
                        material::draw(ui, state, draft);
                    } else if let Some(b) = self.brush.as_ref().filter(|_| state.playing.is_none())
                    {
                        if let Some(r) = &b.region {
                            region::draw(ui, state, scene, b, r, self.voxel_clipboard.as_ref());
                        } else {
                            brush::draw(ui, state, scene, b);
                        }
                    } else if let Some(p) = self
                        .palette
                        .as_ref()
                        .filter(|p| p.placing() && state.playing.is_none())
                    {
                        place::draw(ui, state, p, scene);
                    } else if let Some(panel) = &state.world {
                        world::draw(ui, state, scene, panel)
                    } else {
                        inspector::draw(ui, state, scene, selected, self.group.len());
                        if let Some(panel) = &state.control {
                            panel.draw(ui);
                        }
                    }
                });
            }
            if regions & (1 << 4) != 0 {
                docks[4].paint(layout.assets, s, fonts, hover, |ui| {
                    if let Some(files) = &state.files {
                        files.draw(ui, scene, self.notice.as_deref());
                    } else if state.playing.is_some() && state.monitor().is_some() {
                        state.monitor().unwrap().draw(ui, state);
                    } else if let Some(runtime) = &state.runtime {
                        runtime.draw(ui, state);
                    } else if let Some(import) = importing {
                        gallery::import(ui, import, rebuilding);
                    } else if state.editing(Prompt::Command) {
                        state.line.draw(ui, self.notice.as_deref())
                    } else if let Some(panel) =
                        state.timeline.as_ref().filter(|_| state.playing.is_none())
                    {
                        panel.draw(ui, state);
                    } else if let Some(panel) =
                        state.detail.as_ref().filter(|_| state.playing.is_none())
                    {
                        panel.draw(ui, state, scene);
                    } else {
                        gallery::draw(ui, state, scene, selected)
                    }
                });
            }
            if regions & STATUS != 0 {
                docks[5].paint(layout.status, s, fonts, hover, |ui| {
                    chrome::status(
                        ui,
                        state,
                        scene,
                        self.notice.as_deref(),
                        &self.group,
                        importing,
                    )
                });
            }
            if regions & POPUP != 0 {
                if let Some(menu) = state.menu.as_ref() {
                    self.studio
                        .popup
                        .paint(menu.area(layout), s, fonts, hover, |ui| menu.draw(ui));
                }
            }
            self.studio.stamp = Some(stamp);
            state.dirty = false;
        }
    }

    pub(super) fn record_docks(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        img: vk::Image,
        slot: usize,
    ) {
        if self.docked() {
            for dock in &self.studio.docks {
                dock.record(d, cb, img, slot);
            }
            if self.studio.state.menu.is_some() {
                // Unlike the six non-overlapping docks a popup may overwrite
                // any of them, and the already composited scene.
                let write = vk::AccessFlags::TRANSFER_WRITE;
                unsafe {
                    d.cmd_pipeline_barrier(
                        cb,
                        vk::PipelineStageFlags::TRANSFER,
                        vk::PipelineStageFlags::TRANSFER,
                        vk::DependencyFlags::empty(),
                        &[vk::MemoryBarrier::default()
                            .src_access_mask(write)
                            .dst_access_mask(write)],
                        &[],
                        &[],
                    );
                }
                self.studio.popup.record(d, cb, img, slot);
            }
        }
    }

    pub(super) fn studio_preview(&self) -> Option<Id> {
        self.docked().then_some(self.studio.state.preview).flatten()
    }
}
