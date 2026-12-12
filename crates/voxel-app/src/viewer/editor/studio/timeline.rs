//! Clip-local transport for the lower dock. The preview is a borrowed
//! sample consumed by the viewport, never a write to the gameplay clock.
mod edit;
mod paint;

use super::{Action, Editor, Focus, Input, KeyCode, Layout, Live, Prompt, Request, State};
use anyhow::{ensure, Context, Result};
use std::time::{Duration, Instant};
use voxel_scene::{
    animation::{ActorKind, ClipPreview, Timeline},
    mesh::Meshes,
    Id, Scene,
};
use winit::keyboard::ModifiersState as Mods;

const DOCK: u8 = 1 << 4;
const STEP: f64 = 1. / 60.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Field {
    Cursor,
    Duration,
    Copy,
    Marker,
    Rename,
    Key,
    PointTime,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Control {
    Open,
    Close,
    Play,
    Edge(bool),
    Clip(isize),
    Track(isize),
    Row(usize),
    Step(isize),
    Jump(isize),
    Ruler,
    Lane(usize),
    Edit(Field),
    Remove,
    Cue,
    Loop,
    Assign,
}

#[derive(Clone, Copy)]
struct Drag {
    start_x: f64,
    start_t: f64,
    point: Option<usize>,
    moving: bool,
}

pub(super) struct Panel {
    clip: Timeline,
    time: f64,
    /// Row zero holds events. Remaining rows use the asset's track order.
    row: usize,
    point: Option<usize>,
    first: usize,
    page: usize,
    running: Option<Instant>,
    drag: Option<Drag>,
}

pub(super) fn kind(scene: &Scene, id: Id) -> Option<ActorKind> {
    let row = scene.row_of(id)?;
    let parts = &scene.stage().entities()[row].parts;
    if parts.get("Animated").is_some() {
        Some(ActorKind::Voxel)
    } else if parts.get("MeshActor").is_some() {
        Some(ActorKind::Mesh)
    } else {
        None
    }
}

fn inspect(
    scene: &Scene,
    meshes: Option<&Meshes>,
    id: Id,
    kind: ActorKind,
    name: Option<&str>,
) -> Result<Timeline> {
    let loaded;
    let meshes = if let Some(meshes) = meshes {
        meshes
    } else {
        // Used by offline editor clients without a rendering session.
        loaded = if kind == ActorKind::Mesh {
            scene.meshes()?
        } else {
            Meshes::default()
        };
        &loaded
    };
    let clip = scene.timeline(id, kind, name, meshes)?;
    ensure!(
        clip.seconds.is_finite() && clip.seconds > 0.,
        "Clip has no duration"
    );
    Ok(clip)
}

impl Panel {
    fn new(clip: Timeline) -> Self {
        let row = usize::from(clip.markers.is_empty() && !clip.tracks.is_empty());
        let mut panel = Self {
            clip,
            time: 0.,
            row,
            point: None,
            first: 0,
            page: 1,
            running: None,
            drag: None,
        };
        panel.seek(0.);
        panel
    }

    fn refresh(&mut self, scene: &Scene, meshes: Option<&Meshes>) -> Result<()> {
        if self.clip.current(scene) {
            return Ok(());
        }
        let clip = &self.clip;
        // Follow a new assignment (including undo of Duplicate) and keep
        // auditioning an unassigned clip through other scene edits.
        let mut next = inspect(scene, meshes, clip.entity, clip.kind, None)?;
        if next.asset == clip.asset
            && next.assigned == clip.assigned
            && next.name != clip.name
            && next.clips.contains(&clip.name)
        {
            next = inspect(scene, meshes, clip.entity, clip.kind, Some(&clip.name))?;
        }
        if next.name != clip.name || next.asset != clip.asset {
            *self = Self::new(next);
        } else {
            let t = if next.seconds == clip.seconds {
                self.time
            } else {
                self.time / clip.seconds * next.seconds
            };
            self.clip = next;
            self.drag = None;
            self.row = self.row.min(self.clip.tracks.len());
            self.seek(t);
            self.reveal();
        }
        Ok(())
    }

    pub(super) fn layout(&mut self, height: f32) {
        self.page = paint::page(height);
        self.reveal();
    }

    pub(super) fn pause(&mut self) {
        self.running = None;
    }

    fn advance(&mut self, now: Instant) -> bool {
        let Some(previous) = self.running else {
            return false;
        };
        let dt = now.saturating_duration_since(previous);
        if dt < Duration::from_secs_f64(STEP) {
            return false;
        }
        let mut t = self.time + dt.as_secs_f64();
        if t >= self.clip.seconds && self.clip.looping {
            t %= self.clip.seconds;
        }
        self.seek(t);
        if t < self.clip.seconds {
            self.running = Some(now);
        }
        true
    }

    fn count(&self) -> usize {
        match self.row.checked_sub(1) {
            None => self.clip.markers.len(),
            Some(i) => self.clip.tracks[i].times.len(),
        }
    }
    fn at(&self, point: usize) -> f64 {
        match self.row.checked_sub(1) {
            None => self.clip.markers[point].t,
            Some(i) => self.clip.tracks[i].times[point],
        }
    }
    fn lower_bound(&self, t: f64) -> usize {
        match self.row.checked_sub(1) {
            None => self.clip.markers.partition_point(|m| m.t < t),
            Some(i) => self.clip.tracks[i].times.partition_point(|&s| s < t),
        }
    }
    fn nearest(&self, t: f64) -> Option<usize> {
        let i = self.lower_bound(t);
        let prev = i.checked_sub(1);
        if i == self.count() {
            return prev;
        }
        if let Some(j) = prev {
            if t - self.at(j) < self.at(i) - t {
                return Some(j);
            }
        }
        Some(i)
    }
    fn seek(&mut self, t: f64) {
        self.pause();
        self.time = t.clamp(0., self.clip.seconds);
        self.point = self
            .nearest(self.time)
            .filter(|&i| (self.at(i) - self.time).abs() <= 1e-9);
        if let Some(i) = self.point {
            self.time = self.at(i);
        }
    }
    pub(super) fn jump_track(&mut self, last: bool, count: Option<usize>) {
        let end = self.clip.tracks.len();
        self.row = count.unwrap_or(if last { end } else { 0 }).min(end);
        self.reveal();
        self.seek(self.time);
    }

    fn reveal(&mut self) {
        self.first = self
            .first
            .min(self.clip.tracks.len().saturating_sub(self.page));
        if let Some(index) = self.row.checked_sub(1) {
            self.first = self
                .first
                .clamp((index + 1).saturating_sub(self.page), index);
        }
    }

    pub(super) fn scroll(&mut self, by: isize) {
        self.row = self
            .row
            .saturating_add_signed(by)
            .min(self.clip.tracks.len());
        self.reveal();
        self.seek(self.time);
    }
    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }
    pub(super) fn cancel(&mut self) -> bool {
        if let Some(d) = self.drag.take() {
            self.seek(d.start_t);
            return true;
        }
        false
    }
    fn jump(&mut self, by: isize) -> Result<()> {
        let n = self.count();
        ensure!(n > 0, "No points on this row");
        let i = match self.point {
            Some(i) => i.saturating_add_signed(by),
            None => self
                .lower_bound(self.time)
                .saturating_add_signed(if by > 0 { by - 1 } else { by }),
        }
        .min(n - 1);
        self.seek(self.at(i));
        self.point = Some(i);
        Ok(())
    }

    fn begin(&mut self, layout: Layout, x: f64, row: Option<usize>) -> Result<()> {
        if let Some(r) = row {
            ensure!(r <= self.clip.tracks.len(), "Track changed");
            self.row = r;
            self.reveal();
        }
        let axis = paint::Axis::of(layout);
        let t = axis.time(layout, x, self.clip.seconds);
        let picked = row
            .and_then(|_| self.nearest(t))
            .filter(|&i| (self.at(i) - t).abs() * axis.span() / self.clip.seconds <= 7.);
        self.seek(picked.map_or(t, |i| self.at(i)));
        let movable = self.row == 0 || self.clip.kind == ActorKind::Voxel;
        self.drag = Some(Drag {
            start_x: x,
            start_t: self.time,
            point: picked.filter(|_| movable),
            moving: false,
        });
        Ok(())
    }

    pub(super) fn motion(&mut self, layout: Layout, x: f64) -> bool {
        let Some(mut drag) = self.drag else {
            return false;
        };
        let dx = (x - drag.start_x) / layout.scale;
        drag.moving |= dx.abs() > 3.;
        self.drag = Some(drag);
        if drag.moving {
            let axis = paint::Axis::of(layout);
            if drag.point.is_some() {
                self.time = (drag.start_t + dx / axis.span() * self.clip.seconds)
                    .clamp(0., self.clip.seconds);
            } else {
                self.seek(axis.time(layout, x, self.clip.seconds));
            }
        }
        true
    }
}

impl Editor {
    pub(super) fn open_timeline(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        arg: &str,
    ) -> Result<Request> {
        let id = self.selected_id().context("Select a voxel or mesh actor")?;
        let (actor, name) = if let Some(name) = arg.strip_prefix("mesh ") {
            (ActorKind::Mesh, name.trim())
        } else if let Some(name) = arg.strip_prefix("voxel ") {
            (ActorKind::Voxel, name.trim())
        } else {
            (
                kind(scene, id).context("Select an Animated or MeshActor entity")?,
                arg,
            )
        };
        let clip = inspect(
            scene,
            live.map(|l| &l.animation.meshes),
            id,
            actor,
            (!name.is_empty()).then_some(name),
        )?;
        self.close_brush();
        self.cancel_assets();
        self.close_browser();
        self.stop_piloting();
        self.studio.state.prefab = None;
        self.studio.state.timeline = Some(Panel::new(clip));
        self.focus_dock(Focus::Assets);
        self.status(None);
        Ok(Request::Handled)
    }

    pub(in crate::viewer) fn tick_timeline(
        &mut self,
        scene: &Scene,
        meshes: &Meshes,
    ) -> Option<ClipPreview<'_>> {
        if !self.active || !self.docked() || self.studio.state.timeline.is_none() {
            return None;
        }
        let selected = self.selected_id();
        let state = &mut self.studio.state;
        if state.timeline.as_mut().is_some_and(|panel| {
            selected != Some(panel.clip.entity) || panel.refresh(scene, Some(meshes)).is_err()
        }) {
            state.timeline = None;
            state.dirty = true;
            if matches!(
                state.input.as_ref().map(|i| i.prompt),
                Some(Prompt::Timeline(_))
            ) {
                state.input = None;
            }
            return None;
        }
        let panel = state.timeline.as_mut()?;
        if panel.advance(Instant::now()) {
            state.repaint |= DOCK;
        }
        Some(panel.clip.preview(panel.time))
    }

    pub(super) fn timeline_key(
        &self,
        key: KeyCode,
        mods: Mods,
        by: isize,
        repeat: bool,
    ) -> Option<Action> {
        use Control::*;
        use KeyCode::*;
        let state = &self.studio.state;
        let action = |c| Some(Action::Timeline(c));
        if key == F8 && mods.is_empty() {
            return if repeat {
                Some(Action::MenuInside)
            } else {
                action(if state.timeline.is_some() {
                    Close
                } else {
                    Control::Open
                })
            };
        }
        if state.focus != Focus::Assets || state.timeline.is_none() {
            return None;
        }
        let shift = mods == Mods::SHIFT;
        if mods == Mods::CONTROL && key == KeyD {
            return action(Edit(Field::Copy));
        }
        if !shift && !mods.is_empty() {
            return None;
        }
        let op = match key {
            Space if !shift => Play,
            Escape | KeyA => Close,
            KeyH | ArrowLeft if shift => Jump(-by),
            KeyL | ArrowRight if shift => Jump(by),
            KeyH | ArrowLeft => Step(-by),
            KeyL | ArrowRight => Step(by),
            KeyJ | ArrowDown => Track(by),
            KeyK | ArrowUp => Track(-by),
            PageUp => Track(-(state.timeline.as_ref()?.page as isize)),
            PageDown => Track(state.timeline.as_ref()?.page as isize),
            Home => Edge(false),
            End => Edge(true),
            BracketLeft => Clip(-1),
            BracketRight => Clip(1),
            Enter | NumpadEnter => {
                let p = state.timeline.as_ref()?;
                if p.clip.assigned != p.clip.name {
                    Assign
                } else if p.row == 0 {
                    Edit(if p.point.is_some() {
                        Field::Rename
                    } else {
                        Field::Marker
                    })
                } else if p.clip.kind == ActorKind::Voxel {
                    Edit(Field::Key)
                } else {
                    Play
                }
            }
            KeyM => Edit(Field::Marker),
            KeyC if !repeat && !shift => Cue,
            KeyI => Edit(if state.timeline.as_ref()?.row == 0 {
                if state.timeline.as_ref()?.point.is_none() {
                    Field::Marker
                } else {
                    Field::Rename
                }
            } else {
                Field::Key
            }),
            KeyT => Edit(if shift {
                Field::PointTime
            } else {
                Field::Cursor
            }),
            KeyD => Edit(Field::Duration),
            KeyO => Loop,
            Delete | Backspace => Remove,
            _ => return None,
        };
        if repeat && !matches!(op, Jump(_) | Track(_) | Step(_)) {
            return Some(Action::MenuInside);
        }
        action(op)
    }

    pub(super) fn timeline_control(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        op: Control,
    ) -> Result<Request> {
        use Control::*;
        if op == Open {
            return self.open_timeline(scene, live, "");
        }
        self.focus_dock(Focus::Assets);
        self.status(None);
        if op == Close {
            self.studio.state.timeline = None;
            return Ok(Request::Handled);
        }
        let selected = self.selected_id();
        let state = &mut self.studio.state;
        let panel = state.timeline.as_mut().context("Open a clip first")?;
        ensure!(
            selected == Some(panel.clip.entity),
            "Animation target changed"
        );
        let meshes = live.map(|l| &l.animation.meshes);
        panel.refresh(scene, meshes)?;
        match op {
            Open | Close => unreachable!(),
            Cue => {
                panel.event()?;
                panel.pause();
                self.prompt(Prompt::Command, "cue ")?;
                return Ok(Request::Handled);
            }
            Play => {
                if panel.running.is_some() {
                    panel.pause();
                } else {
                    if panel.time == panel.clip.seconds {
                        panel.seek(0.);
                    }
                    panel.running = Some(Instant::now());
                }
                return Ok(Request::Handled);
            }
            Edge(end) => panel.seek(if end { panel.clip.seconds } else { 0. }),
            Track(by) => panel.scroll(by),
            Step(by) => panel.seek(panel.time + by as f64 * STEP),
            Jump(by) => panel.jump(by)?,
            Row(i) => {
                ensure!(i <= panel.clip.tracks.len(), "Track changed");
                panel.row = i;
                panel.seek(panel.time);
                panel.reveal();
            }
            Clip(by) => {
                let clip = &panel.clip;
                let index = clip
                    .clips
                    .iter()
                    .position(|c| c == &clip.name)
                    .context("Missing clip")?;
                let next = (index as isize + by).rem_euclid(clip.clips.len() as isize) as usize;
                *panel = Panel::new(inspect(
                    scene,
                    meshes,
                    clip.entity,
                    clip.kind,
                    Some(&clip.clips[next]),
                )?);
            }
            Ruler | Lane(_) => {
                let row = if let Lane(i) = op { Some(i) } else { None };
                panel.begin(
                    state.layout,
                    self.cursor.context("Missing pointer")?[0],
                    row,
                )?;
            }
            Edit(field) => self.prompt(Prompt::Timeline(field), "")?,
            Assign | Remove | Loop => {
                panel.pause();
                let clip = &panel.clip;
                let change = match op {
                    Assign => clip.assign(scene)?,
                    Remove => panel.remove(scene)?,
                    _ => clip.retime(scene, clip.seconds, !clip.looping)?,
                };
                self.apply_edit(scene, change)?;
                return Ok(Request::Changed);
            }
        };
        Ok(Request::Handled)
    }
}
