//! Read-only Play inspection. Keep transient folds, filters and cursor out
//! of the edit session, and never build an asset gallery just to play.
use super::{
    diagnostics, draw::*, icons::Icon, inspector::Inspector, timeline, tree::Tree, world, Action,
    Detail, Editor, Focus, Id, KeyCode, Live, Prompt, Request, Scene, State, INSPECTOR,
};
use anyhow::Result;
use std::time::{Duration, Instant};
use voxel_engine::types::Camera;
use winit::keyboard::ModifiersState as Mods;

#[derive(Default)]
struct Sample {
    elapsed: f64,
    simulating: bool,
    bodies: u32,
    awake: u32,
    contacts: u32,
    step_ms: f32,
    voxels: usize,
    meshes: usize,
    units: usize,
    entities: usize,
    voxel_cm: f64,
    nodes: usize,
    bytes: usize,
    pending: usize,
    queued: usize,
    detailed: usize,
    distant: usize,
    culled: usize,
    lag: u64,
    lights: usize,
    camera: [f64; 3],
    fov: f32,
}

pub(super) struct Session {
    pub selected: Option<Id>,
    pub position: Option<(&'static str, [f64; 3])>,
    sampled: Option<Instant>,
    data: Sample,
    tree: Tree,
    inspector: Inspector,
    focus: Focus,
    detail: Option<Detail>,
    timeline: Option<timeline::Panel>,
    world: Option<world::World>,
    solo: bool,
    wide: bool,
}

impl State {
    pub(super) fn enter_runtime(&mut self, selected: Option<Id>) {
        self.post_game = None;
        let detail = if self.monitor().is_none() {
            self.detail.take()
        } else {
            None
        };
        self.runtime = Some(Box::new(Session {
            selected,
            position: None,
            sampled: None,
            data: Sample::default(),
            tree: std::mem::take(&mut self.tree),
            inspector: std::mem::take(&mut self.inspector),
            focus: self.focus,
            world: self.world.take(),
            timeline: self.timeline.take(),
            detail,
            solo: self.sizes.solo,
            wide: std::mem::take(&mut self.sizes.wide),
        }));
        self.focus = if self.monitor().is_some() {
            Focus::Assets
        } else {
            Focus::Viewport
        };
    }

    pub(super) fn leave_runtime(&mut self) {
        if let Some(old) = self.runtime.take() {
            self.tree = old.tree;
            self.inspector = old.inspector;
            self.world = old.world;
            self.timeline = old.timeline;
            if old.detail.is_some() || self.timeline.is_some() {
                if let Some(Detail::Diagnostic(panel)) = self.detail.take() {
                    self.post_game = Some(panel);
                }
                self.detail = old.detail;
            }
            self.focus = if self.monitor().is_some() {
                Focus::Assets
            } else {
                old.focus
            };
            self.sizes.solo = old.solo;
            self.sizes.wide = old.wide;
        }
    }
}

impl Session {
    pub(super) fn invalidated(&mut self) {
        self.sampled = None;
        self.position = None;
    }

    pub(super) fn draw(&self, ui: &mut Ui, state: &State) {
        let w = ui.w;
        let d = &self.data;
        let focused = state.focus == Focus::Assets;
        ui.bar(focused);
        ui.target(0., 0., w, ui.h, Action::Focus(Focus::Assets));
        ui.pane(focused, "^4", Icon::Play, "runtime", 144.);
        let clock = format!(
            "{:02}:{:02}.{:03}",
            d.elapsed as u64 / 60,
            d.elapsed as u64 % 60,
            (d.elapsed.fract() * 1000.) as u64
        );
        ui.label(
            149.,
            20.,
            110.,
            Mono,
            16.,
            &clock,
            if state.playing == Some(true) {
                GOLD
            } else {
                ACCENT
            },
        );
        if w > 536. {
            let mut x = w - 249.;
            for (mode, name) in [
                (diagnostics::Mode::Console, "console ^5"),
                (diagnostics::Mode::Profile, "profiler ^6"),
            ] {
                let hot = ui.target(
                    x,
                    5.,
                    120.,
                    30.,
                    Action::Diagnostic(diagnostics::Control::Open(mode)),
                );
                if hot {
                    ui.box_at(x, 5., 120., 30., HOVER);
                }
                ui.center(
                    x,
                    20.,
                    120.,
                    Mono,
                    15.,
                    name,
                    if hot { WHITE } else { BLUE },
                );
                x += 121.;
            }
        }
        let none = "--".to_owned();
        let columns = [
            (
                "scene",
                [
                    ("entities", d.entities.to_string()),
                    ("local lights", d.lights.to_string()),
                    ("voxel rigs", d.voxels.to_string()),
                    ("mesh actors", d.meshes.to_string()),
                    ("crowd units", d.units.to_string()),
                ],
            ),
            (
                "physics",
                [
                    (
                        "world",
                        if !d.simulating {
                            "off"
                        } else if state.playing == Some(true) {
                            "paused"
                        } else {
                            "active"
                        }
                        .into(),
                    ),
                    ("bodies", d.bodies.to_string()),
                    ("awake", d.awake.to_string()),
                    ("contacts", d.contacts.to_string()),
                    (
                        "step",
                        if d.simulating {
                            format!("{:.3} ms", d.step_ms)
                        } else {
                            none
                        },
                    ),
                ],
            ),
            (
                "game camera",
                [
                    ("x", format!("{:.3} m", d.camera[0])),
                    ("y", format!("{:.3} m", d.camera[1])),
                    ("z", format!("{:.3} m", d.camera[2])),
                    ("vfov", format!("{:.1} deg", d.fov)),
                    (
                        "input",
                        if state.play_captured {
                            "game"
                        } else {
                            "editor"
                        }
                        .into(),
                    ),
                ],
            ),
            (
                "streaming",
                [
                    ("nodes", d.nodes.to_string()),
                    (
                        "materials",
                        format!("{:.1} MiB", d.bytes as f64 / 1048576.0),
                    ),
                    ("pending", d.pending.to_string()),
                    ("queued", format!("{:.1} MiB", d.queued as f64 / 1048576.0)),
                    ("voxel", format!("{} cm", d.voxel_cm)),
                ],
            ),
            (
                "crowd",
                [
                    ("total", d.units.to_string()),
                    ("detailed", d.detailed.to_string()),
                    ("distant", d.distant.to_string()),
                    ("culled", d.culled.to_string()),
                    ("tick lag", d.lag.to_string()),
                ],
            ),
        ];
        let n = if w > 1244. && d.units != 0 {
            5
        } else if w > 951. {
            4
        } else if w > 619. {
            3
        } else if w > 368. {
            2
        } else {
            1
        };
        let width = (w / n as f32).floor();
        let line = ((ui.h - 50.) / 6.).min(29.);
        for (i, (title, rows)) in columns.iter().take(n).enumerate() {
            let left = i as f32 * width;
            if i > 0 {
                ui.box_at(left, 51., 1., ui.h - 62., EDGE);
            }
            let y = 47. + line * 0.5;
            ui.label(left + 16., y, width - 32., Bold, 15., title, BLUE);
            for (row, (label, value)) in rows.iter().enumerate() {
                let cy = y + (row + 1) as f32 * line;
                let amount = ui.width(Mono, 15., value);
                let right = left + width - 17.;
                ui.label(
                    left + 16.,
                    cy,
                    width - 38. - amount,
                    Mono,
                    14.,
                    label,
                    MUTED,
                );
                ui.label(right - amount, cy, amount + 1., Mono, 15., value, TEXT);
            }
        }
    }
}

impl Editor {
    pub(super) fn inspected_id(&self) -> Option<Id> {
        self.studio
            .state
            .runtime
            .as_ref()
            .map_or_else(|| self.selected_id(), |r| r.selected)
    }

    pub(in crate::viewer) fn sample_runtime(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        camera: &Camera,
        elapsed: f64,
    ) {
        let s = &mut self.studio.state;
        let Some(run) = s.runtime.as_mut() else {
            return;
        };
        if run
            .sampled
            .is_some_and(|t| s.playing == Some(true) || t.elapsed() < Duration::from_millis(200))
        {
            return;
        }
        run.sampled = Some(Instant::now());
        let data = &mut run.data;
        data.elapsed = elapsed;
        data.camera = camera.pos.to_array();
        data.fov = camera.fov_y.to_degrees();
        data.entities = scene.stage().entities().len();
        data.voxel_cm = scene.frame().voxel_m as f64 * 100.;
        data.lights = scene.local_lights().1.len();
        if let Some(l) = live {
            data.simulating = l.simulated();
            data.bodies = l.stats.bodies;
            data.awake = l.stats.awake;
            data.contacts = l.stats.contacts;
            data.step_ms = l.stats.step_ms;
            data.voxels = l.animation.actors.actors.len();
            data.meshes = l.animation.meshes.actors().len();
            data.units = l.animation.formations.units.len();
            let c = l.animation.formations.frame.counts();
            data.detailed = c.geometry;
            data.distant = c.distant;
            data.culled = c.culled;
            data.lag = l.animation.formations.progress().1;
            use std::sync::atomic::Ordering::Relaxed;
            let st = l.streamer().stats();
            data.nodes = st.nodes_used.load(Relaxed);
            data.bytes = st.mats_used.load(Relaxed);
            data.pending = st.pending.load(Relaxed);
            data.queued = st.queued_bytes.load(Relaxed);
        }
        let position = run.selected.and_then(|id| {
            let row = scene.row_of(id)?;
            let record = &scene.stage().entities()[row];
            if let Some(at) = live.and_then(|l| l.runtime_body_center(id)) {
                Some(("body centre", at))
            } else if record.parts.get("Transform").is_some() {
                Some(("world", scene.stage().placed(row).at))
            } else {
                None
            }
        });
        if run.position != position {
            run.position = position;
            s.repaint |= INSPECTOR;
        }
        if s.monitor().is_none() {
            s.repaint |= 1 << 4;
        }
    }

    pub(super) fn inspect_play_entity(&mut self, id: Option<Id>) {
        let state = &mut self.studio.state;
        if let Some(run) = &mut state.runtime {
            run.selected = id;
            run.invalidated();
            state.dirty = true;
            self.status(None);
        }
    }
}

impl Editor {
    pub(super) fn play_nav(
        &mut self,
        scene: &Scene,
        key: KeyCode,
        mods: Mods,
        repeat: bool,
    ) -> Result<Option<Request>> {
        use KeyCode::*;
        let state = &self.studio.state;
        let focus = state.focus;
        if mods == Mods::CONTROL {
            match key {
                Digit1 => self.focus_dock(Focus::Tree),
                Digit2 => self.focus_dock(Focus::Viewport),
                Digit3 => self.focus_dock(Focus::Inspector),
                Digit4 => self.focus_dock(Focus::Assets),
                KeyC if focus == Focus::Inspector && !repeat => self.copy_read_value()?,
                _ => return Ok(None),
            }
            return Ok(Some(Request::Handled));
        }
        let plain = mods.is_empty();
        if !plain && !(mods == Mods::SHIFT && key == KeyG) {
            return Ok(None);
        }
        if focus == Focus::Inspector {
            match key {
                Slash => self.prompt(Prompt::Fields, "")?,
                Escape if !state.inspector.query.is_empty() => {
                    self.studio.state.inspector.search("")
                }
                KeyJ | ArrowDown => self.studio.state.inspector.step(1),
                KeyK | ArrowUp => self.studio.state.inspector.step(-1),
                PageDown => self.studio.state.inspector.step(8),
                PageUp => self.studio.state.inspector.step(-8),
                End | KeyG if !plain || key == End => self.studio.state.inspector.step(isize::MAX),
                Home | KeyG => self.studio.state.inspector.step(isize::MIN),
                KeyY if !repeat => self.copy_read_value()?,
                KeyH | ArrowLeft => self.focus_dock(Focus::Tree),
                _ => return Ok(None),
            }
            self.studio.state.dirty = true;
            return Ok(Some(Request::Handled));
        }
        if focus != Focus::Tree {
            return Ok(None);
        }
        let selected = self.inspected_id();
        let tree = &state.tree;
        let row = match key {
            Slash => {
                self.prompt(Prompt::Tree, "")?;
                None
            }
            Escape if !tree.query.is_empty() => {
                let tree = &mut self.studio.state.tree;
                tree.query.clear();
                tree.rebuild();
                None
            }
            KeyJ | ArrowDown => tree.relative(scene, 1),
            KeyK | ArrowUp => tree.relative(scene, -1),
            PageDown => tree.relative(scene, tree.page as isize),
            PageUp => tree.relative(scene, -(tree.page as isize)),
            Home | KeyG | End => tree.edge(key == End || !plain),
            KeyL | ArrowRight | KeyH | ArrowLeft if tree.query.is_empty() => {
                let right = matches!(key, KeyL | ArrowRight);
                if let Some((id, i)) = selected.and_then(|id| Some((id, scene.row_of(id)?))) {
                    let children = scene.stage().child_rows(Some(i));
                    if !children.is_empty() && tree.expanded(id) != right {
                        self.studio.state.tree.toggle(id);
                        None
                    } else if right {
                        children.first().copied()
                    } else {
                        scene.stage().entities()[i]
                            .parent
                            .as_ref()
                            .and_then(|p| scene.stage().row(&p.0))
                    }
                } else {
                    tree.edge(false)
                }
            }
            Enter | NumpadEnter => {
                self.focus_dock(Focus::Inspector);
                None
            }
            Space if !repeat => {
                if let Some(id) = selected {
                    self.studio.state.tree.toggle(id);
                }
                None
            }
            _ => return Ok(None),
        };
        if let Some(row) = row {
            self.inspect_play_entity(Some(scene.stage().id(row)));
        }
        self.studio.state.dirty = true;
        Ok(Some(Request::Handled))
    }

    fn copy_read_value(&mut self) -> Result<()> {
        let panel = &self.studio.state.inspector;
        if let Some(v) = panel.get(panel.cursor) {
            super::super::text::copy_text(v.text.clone())?;
            self.status(Some(format!("Copied {}", v.label)));
        }
        Ok(())
    }

    pub(super) fn play_pointer(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        p: [f64; 2],
    ) -> Result<Option<Request>> {
        let action = self.studio.action(p).cloned();
        match action {
            Some(Action::Play) => return Ok(Some(Request::Play)),
            Some(Action::Pause) => return Ok(Some(Request::Pause)),
            Some(Action::Step) => return Ok(Some(Request::Step)),
            Some(Action::Diagnostic(op)) => return self.diagnostic(op).map(Some),
            Some(Action::Entity(id)) => {
                self.focus_dock(Focus::Tree);
                self.inspect_play_entity(Some(id));
            }
            Some(Action::World) => {
                self.focus_dock(Focus::Tree);
                self.inspect_play_entity(None);
            }
            Some(Action::Scroll(track)) => self.studio.state.grab_scroll(track, p[1]),
            Some(Action::Focus(focus)) => self.focus_dock(focus),
            Some(
                action @ (Action::Toggle(_)
                | Action::Read(_)
                | Action::Prompt(Prompt::Tree | Prompt::Fields)
                | Action::Clear(Prompt::Tree | Prompt::Fields)
                | Action::Expand(_)
                | Action::Collapse),
            ) => {
                return self.perform(scene, live, action).map(Some);
            }
            _ if self.pointer_over_viewport() => {
                if self.studio.state.playing != Some(true) {
                    return Ok(None);
                }
                let s = &self.studio.state;
                if let Some(camera) = s.camera {
                    let view = super::super::area(s.layout.displayed());
                    let hit = self.picked(scene, live, &camera, view, p)?;
                    self.studio.state.tree.query.clear();
                    self.studio.state.tree.rebuild();
                    self.inspect_play_entity(hit.map(|s| s.id));
                    self.focus_dock(Focus::Tree);
                }
            }
            _ => {}
        }
        Ok(Some(Request::Handled))
    }
}
