//! World-space editing of a formation's relative waypoints. The preview
//! changes no scene data. Apply writes just the patrol field, once.
mod paint;
use super::{
    super::{brush::visible_surface, ray},
    Action, Editor, Focus, Id, KeyCode, Live, Prompt, Request, Scene,
};
use anyhow::{ensure, Context, Result};
use glam::{DQuat, DVec3, Vec2};
use std::sync::Arc;
use voxel_engine::{overlay::OverlayView, types::Camera};
use voxel_scene::{crowd::Formation, file::raw_of, Change, Target, Terrain};
use winit::keyboard::ModifiersState as Mods;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Open,
    Pick(usize),
    Step(isize),
    Move(isize),
    Remove,
    Undo,
    Redo,
    Snap,
    Apply,
    Cancel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Add,
    Edit,
}

#[derive(Clone, Copy)]
struct Point {
    local: [f64; 3],
    world: DVec3,
}
#[derive(Clone, Copy)]
enum Edit {
    Insert(usize, Point),
    Remove(usize),
    Set(usize, Point),
    Swap(usize, usize),
}

struct Drag {
    start: [f64; 2],
    initial: Point,
    moved: bool,
}

pub(super) struct Route {
    owner: Id,
    revision: u64,
    layer: usize,
    origin: DVec3,
    rotation: DQuat,
    terrain: Option<Arc<dyn Terrain>>,
    speed: f32,
    points: Vec<Point>,
    current: usize,
    drag: Option<Drag>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    snap: bool,
    step: f64,
}

impl Route {
    fn new(scene: &Scene, id: Id) -> Result<Self> {
        let row = scene.row_of(id).context("Missing formation")?;
        let stage = scene.stage();
        let form = stage
            .part::<Formation>(&stage.entities()[row])?
            .context("Select a formation")?;
        let pose = stage.placed(row);
        let mut route = Self {
            owner: id,
            revision: scene.inspection_revision(),
            layer: scene.stack().target(),
            origin: pose.at.into(),
            rotation: pose.rot.as_dquat().normalize(),
            terrain: if form.grounded {
                Some(
                    scene
                        .terrain()?
                        .context("This world has no terrain height source")?,
                )
            } else {
                None
            },
            speed: form.speed_mps,
            points: Vec::new(),
            current: 0,
            drag: None,
            undo: Vec::new(),
            redo: Vec::new(),
            snap: true,
            step: scene.frame().voxel_m,
        };
        for p in form.patrol {
            let point = route.point(p.into())?;
            route.points.push(point);
        }
        Ok(route)
    }
    fn point(&self, local: DVec3) -> Result<Point> {
        let mut world = self.origin + self.rotation * local;
        ensure!(
            world.is_finite() && world.abs().max_element() < 1e14,
            "Waypoint outside the world"
        );
        if let Some(terrain) = &self.terrain {
            world.y = terrain.height_m(world.x, world.z, 0.5);
            ensure!(world.y.is_finite(), "Invalid terrain height");
        }
        Ok(Point {
            local: local.into(),
            world,
        })
    }
    fn local_hit(&self, world: DVec3) -> Result<Point> {
        let mut delta = world - self.origin;
        if self.terrain.is_some() {
            delta.y = 0.;
        }
        let mut local = self.rotation.conjugate() * delta;
        if self.terrain.is_some() {
            local.y = 0.;
        }
        if self.snap {
            local = (local / self.step).round() * self.step;
        }
        self.point(local)
    }
    fn pick(&self, view: &OverlayView, pointer: Vec2, scale: f32) -> Option<usize> {
        let mut closest = (14. * scale).powi(2);
        let mut result = None;
        for (i, point) in self.points.iter().enumerate() {
            if let Some(pixel) = view.project(point.world) {
                let d = pointer.distance_squared(pixel);
                if d <= closest {
                    closest = d;
                    result = Some(i);
                }
            }
        }
        result
    }
    pub(super) fn scroll(&mut self, n: isize) {
        if self.drag.is_none() {
            self.step(n)
        }
    }
    fn step(&mut self, n: isize) {
        self.current = self
            .current
            .saturating_add_signed(n)
            .min(self.points.len().saturating_sub(1));
    }
    fn change(&mut self, edit: Edit) -> Edit {
        match edit {
            Edit::Insert(i, p) => {
                self.points.insert(i, p);
                self.current = i;
                Edit::Remove(i)
            }
            Edit::Remove(i) => {
                let p = self.points.remove(i);
                self.current = i.min(self.points.len().saturating_sub(1));
                Edit::Insert(i, p)
            }
            Edit::Set(i, p) => {
                self.current = i;
                Edit::Set(i, std::mem::replace(&mut self.points[i], p))
            }
            Edit::Swap(i, j) => {
                self.points.swap(i, j);
                self.current = j;
                Edit::Swap(j, i)
            }
        }
    }
    fn edit(&mut self, op: Edit) {
        let inverse = self.change(op);
        self.undo.push(inverse);
        self.redo.clear();
    }
    fn text(&self, field: Field) -> Result<String> {
        if field == Field::Add {
            return Ok(String::new());
        }
        let p = self
            .points
            .get(self.current)
            .context("Select a waypoint first")?
            .local;
        Ok(if self.terrain.is_some() {
            format!("{} {}", p[0], p[2])
        } else {
            format!("{} {} {}", p[0], p[1], p[2])
        })
    }
    pub(super) fn enter(&mut self, field: Field, text: &str) -> Result<()> {
        let values = text
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<f64>().context("Use metres"))
            .collect::<Result<Vec<_>>>()?;
        let offset = match values.as_slice() {
            &[x, z] => [x, 0., z],
            &[x, y, z] if self.terrain.is_none() => [x, y, z],
            _ if self.terrain.is_some() => anyhow::bail!("Enter local X Z in metres"),
            _ => anyhow::bail!("Enter local X Y Z in metres"),
        };
        let p = self.point(offset.into())?;
        match field {
            Field::Add => self.edit(Edit::Insert(self.points.len(), p)),
            Field::Edit => {
                ensure!(self.current < self.points.len(), "Select a waypoint first");
                self.edit(Edit::Set(self.current, p))
            }
        }
        Ok(())
    }
    fn release(&mut self, keep: bool) {
        let Some(drag) = self.drag.take() else { return };
        if drag.moved {
            if keep && self.points[self.current].local != drag.initial.local {
                self.undo.push(Edit::Set(self.current, drag.initial));
                self.redo.clear();
            } else {
                self.points[self.current] = drag.initial;
            }
        }
    }
    pub(super) fn cancel_drag(&mut self) {
        self.release(false)
    }
    fn change_for(&self, scene: &Scene) -> Result<Option<Change>> {
        ensure!(
            self.revision == scene.inspection_revision() && self.layer == scene.stack().target(),
            "Formation changed. Esc to discard this route"
        );
        let id = scene
            .id_text(self.owner)
            .context("Formation removed")?
            .clone();
        let form = scene
            .typed::<Formation>(self.owner)
            .context("Formation removed")?;
        let points: Vec<_> = self.points.iter().map(|p| p.local).collect();
        Ok(if points == form.patrol {
            None
        } else {
            Some(Change::Set {
                target: Target::Entity(id),
                kind: "Formation".into(),
                field: "patrol".into(),
                value: Some(raw_of(&points)?),
            })
        })
    }
}

impl Editor {
    pub(super) fn route_value(&self, field: Field) -> Result<String> {
        self.studio
            .state
            .route
            .as_ref()
            .context("Open a route")?
            .text(field)
    }
    pub(super) fn patrol_control(&mut self, scene: &mut Scene, op: Control) -> Result<Request> {
        use Control::*;
        self.status(None);
        self.studio.state.dirty = true;
        if op == Open {
            self.guard_material()?;
            let id = self.selected_id().context("Select a formation")?;
            let route = Route::new(scene, id)?;
            self.cancel_assets();
            self.cancel_drag();
            self.close_brush();
            self.close_world();
            self.close_browser();
            self.stop_piloting();
            self.focus_dock(Focus::Inspector);
            let state = &mut self.studio.state;
            state.timeline = None;
            state.detail = None;
            state.route = Some(route);
            return Ok(Request::Handled);
        }
        let selected = self.selected_id();
        let route = self.studio.state.route.as_mut().context("Open a route")?;
        if route.drag.is_some() {
            if op == Cancel {
                route.release(false);
            }
            return Ok(Request::Handled);
        }
        match op {
            Open => {}
            Pick(i) => {
                if i < route.points.len() {
                    route.current = i;
                }
            }
            Step(n) => route.step(n),
            Move(dir) => {
                let i = route.current;
                let j = i.saturating_add_signed(dir);
                if i != j && j < route.points.len() {
                    route.edit(Edit::Swap(i, j))
                }
            }
            Snap => route.snap = !route.snap,
            Remove if !route.points.is_empty() => route.edit(Edit::Remove(route.current)),
            Remove => {}
            Undo => {
                if let Some(edit) = route.undo.pop() {
                    let inverse = route.change(edit);
                    route.redo.push(inverse);
                }
            }
            Redo => {
                if let Some(edit) = route.redo.pop() {
                    let inverse = route.change(edit);
                    route.undo.push(inverse);
                }
            }
            Cancel => {
                self.studio.state.route = None;
                self.focus_dock(Focus::Inspector);
            }
            Apply => {
                ensure!(selected == Some(route.owner), "Selection changed");
                let change = route.change_for(scene)?;
                let changed = change.is_some();
                if let Some(change) = change {
                    self.apply_edit(scene, change)?;
                }
                self.studio.state.route = None;
                self.focus_dock(Focus::Inspector);
                return Ok(changed.into());
            }
        }
        Ok(Request::Handled)
    }
    pub(super) fn patrol_key(
        &mut self,
        scene: &mut Scene,
        key: KeyCode,
        mods: Mods,
        repeat: bool,
    ) -> Result<Request> {
        use Control::*;
        use KeyCode::*;
        let op = match key {
            Escape if !repeat => Cancel,
            Enter | NumpadEnter if !repeat => Apply,
            KeyR if mods.control_key() => Redo,
            KeyZ if mods.control_key() && mods.shift_key() => Redo,
            KeyU => Control::Undo,
            KeyZ if mods.control_key() => Control::Undo,
            KeyJ | ArrowDown if mods.shift_key() => Move(1),
            KeyK | ArrowUp if mods.shift_key() => Move(-1),
            KeyJ | ArrowDown => Step(1),
            KeyK | ArrowUp => Step(-1),
            Home | KeyG if !mods.shift_key() => Step(isize::MIN),
            End | KeyG => Step(isize::MAX),
            Delete | Backspace | KeyD if !repeat => Remove,
            KeyI | KeyA
                if !repeat
                    && !mods.control_key()
                    && self
                        .studio
                        .state
                        .route
                        .as_ref()
                        .is_some_and(|r| r.drag.is_none()) =>
            {
                self.prompt(
                    Prompt::Patrol(if key == KeyA { Field::Add } else { Field::Edit }),
                    "",
                )?;
                return Ok(Request::Handled);
            }
            KeyS if !mods.control_key() && !repeat => Snap,
            KeyS | F5 | Tab if !repeat => {
                anyhow::bail!("Finish the patrol first    Enter apply    Esc discard")
            }
            _ => return Ok(Request::Handled),
        };
        self.patrol_control(scene, op)
    }
    pub(super) fn patrol_press(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        p: [f64; 2],
        insert: bool,
    ) -> Result<()> {
        let state = &self.studio.state;
        let cam = state.camera.context("Viewport not ready")?;
        let area = state.layout.viewport;
        let view = OverlayView::new(&cam, [area.w, area.h]);
        let mouse = Vec2::new(p[0] as f32 - area.x as f32, p[1] as f32 - area.y as f32);
        let plane = self.work_plane();
        let state = &mut self.studio.state;
        let route = state.route.as_mut().context("No route")?;
        if let Some(i) = route.pick(&view, mouse, state.layout.scale as f32) {
            route.current = i;
            route.drag = Some(Drag {
                initial: route.points[i],
                start: p,
                moved: false,
            });
        } else {
            let direction = ray(&cam, area, p).context("Click in the scene")?;
            let hit = visible_surface(scene, live, cam.pos, direction, plane)?
                .context("Click visible ground or the grid")?;
            let point = route.local_hit(cam.pos + direction * hit.distance_m)?;
            let index = if insert {
                (route.current + 1).min(route.points.len())
            } else {
                route.points.len()
            };
            route.edit(Edit::Insert(index, point));
        }
        state.dirty = true;
        self.status(None);
        Ok(())
    }

    pub(in crate::viewer) fn patrol_motion(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        camera: &Camera,
    ) -> Result<()> {
        let Some(p) = self.cursor else { return Ok(()) };
        let Some(route) = self.studio.state.route.as_ref() else {
            return Ok(());
        };
        let Some(drag) = route.drag.as_ref() else {
            return Ok(());
        };
        let layout = self.studio.state.layout;
        if !drag.moved && (p[0] - drag.start[0]).hypot(p[1] - drag.start[1]) < 3. * layout.scale {
            return Ok(());
        }
        let Some(dir) = ray(camera, layout.viewport, p) else {
            return Ok(());
        };
        let Some(hit) = visible_surface(scene, live, camera.pos, dir, self.work_plane())? else {
            return Ok(());
        };
        let point = route.local_hit(camera.pos + dir * hit.distance_m)?;
        let state = &mut self.studio.state;
        let route = state.route.as_mut().unwrap();
        let i = route.current;
        if route.points[i].local != point.local {
            route.points[i] = point;
            route.drag.as_mut().unwrap().moved = true;
            state.repaint |= super::INSPECTOR;
        }
        Ok(())
    }
    pub(super) fn patrol_release(&mut self, scene: &Scene, live: Option<&Live>) -> Result<bool> {
        let state = &self.studio.state;
        if state.route.as_ref().is_none_or(|r| r.drag.is_none()) {
            return Ok(false);
        }
        let keep = self.pointer_over_viewport();
        let result = if let Some(camera) = state.camera {
            self.patrol_motion(scene, live, &camera)
        } else {
            Ok(())
        };
        self.studio
            .state
            .route
            .as_mut()
            .unwrap()
            .release(keep && result.is_ok());
        self.studio.state.dirty = true;
        result?;
        Ok(true)
    }
}
