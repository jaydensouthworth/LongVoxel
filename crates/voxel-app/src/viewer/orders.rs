//! The opt-in formation example owns its controls and draws into the game
//! surface. A project using the same simulation can supply its own UI.
//! A click captures the poses actually on screen. Terrain traversal and
//! marquee queries run off the rendering thread and complete in input order.
use super::{App, Camera, Control, DVec3, KeyCode, Live, Result};
use crate::animation::{MarchCommand as Command, MarchStatus};
use anyhow::{ensure, Context};
use ash::vk;
use glam::{DVec2, Vec2};
use std::sync::{
    mpsc::{self, Receiver, SyncSender, TryRecvError},
    Arc,
};
use voxel_engine::{
    overlay::{Overlay, OverlayFont, OverlayView},
    source::VoxelSource,
};
use voxel_scene::{
    crowd::{Destination, Snapshot},
    spatial::{Selection, SelectionFrustum},
    Id,
};
use winit::event::MouseButton;

const REACH: f64 = 4096.;
type Voxels = Arc<dyn VoxelSource + Send + Sync>;

mod bar;

enum Input {
    Point {
        ray: Ray,
        frame: Arc<Snapshot>,
        alpha: f32,
        company: bool,
        add: bool,
    },
    Drag {
        volume: Box<SelectionFrustum>,
        frame: Arc<Snapshot>,
        alpha: f32,
        add: bool,
    },
    Move(Ray),
    Key(Command),
}
struct Ray {
    eye: DVec3,
    dir: DVec3,
    reach: f64,
    voxels: Voxels,
    voxel_m: f64,
}
impl Ray {
    fn hit(&self, reach: f64) -> Result<Option<f64>> {
        Ok(voxel_engine::ray::cast_surface(
            self.voxels.as_ref(),
            self.eye,
            self.dir,
            reach,
            self.voxel_m,
        )?
        .map(|h| h.distance_m))
    }
}

enum Resolved {
    Apply(Command),
    FormationOf(Id, bool),
}

impl Input {
    fn resolve(self) -> Result<Resolved> {
        let command = match self {
            Self::Key(c) => c,
            Self::Move(ray) => {
                let distance = ray
                    .hit(ray.reach)?
                    .context("Choose a point on terrain within 4 km")?;
                Command::Move(Destination::Rally(ray.eye + ray.dir * distance))
            }
            Self::Point {
                ray,
                frame,
                alpha,
                company,
                add,
            } => {
                if let Some(hit) = frame.pick(ray.eye, ray.dir, ray.reach, alpha)? {
                    if ray.hit(hit.distance_m)?.is_none() {
                        if company {
                            return Ok(Resolved::FormationOf(hit.id, add));
                        }
                        return Ok(Resolved::Apply(Command::Units(vec![hit.id], add)));
                    }
                }
                Command::Units(vec![], add)
            }
            Self::Drag {
                volume,
                frame,
                alpha,
                add,
            } => {
                let mut ids = Vec::new();
                frame.select(&volume, Selection::Intersects, alpha, &mut ids)?;
                Command::Units(ids, add)
            }
        };
        Ok(Resolved::Apply(command))
    }
}

pub(super) struct Orders {
    tx: SyncSender<Input>,
    responses: Receiver<Result<Resolved>>,
    pending: usize,
    pub drag: Option<DVec2>,
    target: Option<DVec3>,
    restore: bool,
    message: Option<String>,
    page: usize,
}
impl Orders {
    fn new(restore: bool) -> Result<Self> {
        let (tx, requests) = mpsc::sync_channel::<Input>(8);
        let (result, responses) = mpsc::channel();
        std::thread::Builder::new()
            .name("unit-picking".into())
            .spawn(move || {
                voxel_engine::stream::background_priority();
                while let Ok(query) = requests.recv() {
                    if result.send(query.resolve()).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            tx,
            responses,
            pending: 0,
            drag: None,
            target: None,
            restore,
            message: None,
            page: 0,
        })
    }

    fn send(&mut self, input: Input) {
        self.message = None;
        if self.tx.try_send(input).is_ok() {
            self.pending += 1;
        } else {
            self.message = Some("Picking queue busy".into());
        }
    }

    pub fn poll(&mut self, live: &mut Live) {
        let f = &mut live.animation.formations;
        while self.pending > 0 {
            let r = match self.responses.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.message = Some("Picking stopped".into());
                    self.pending = 0;
                    break;
                }
            };
            self.pending -= 1;
            let result = r.and_then(|a| match a {
                Resolved::Apply(c) => Ok(c),
                Resolved::FormationOf(id, add) => Ok(Command::Company(
                    Some(f.units.formation(id).context("Unit left the map")?),
                    add,
                )),
            });
            match result {
                Ok(cmd) => {
                    match &cmd {
                        Command::Move(Destination::Rally(p)) => self.target = Some(*p),
                        _ => self.target = None,
                    }
                    self.message = None;
                    f.command(cmd);
                }
                Err(e) => self.message = Some(e.to_string()),
            }
        }
    }

    pub fn draw(
        &self,
        list: &mut Overlay,
        font: &mut OverlayFont,
        view: &Camera,
        area: vk::Rect2D,
        scale: f32,
        cursor: Option<[f64; 2]>,
        status: &MarchStatus,
        scene: &voxel_scene::Scene,
        paused: bool,
    ) {
        let size = [area.extent.width, area.extent.height];
        let mint = [112, 236, 190, 255];
        let amber = [255, 199, 123, 255];
        let white = [228, 238, 247, 255];
        let dim = [178, 192, 212, 255];
        let bg = [10, 13, 18, 231];
        let scale = scale.clamp(0.75, 3.);
        let width = (size[0] as f32 / scale - 24.).min(540.);
        if width < 100. {
            return;
        }
        if let Some(bar) = bar::Bar::new(size, scale, self.page, status) {
            bar.draw(
                list,
                font,
                scene,
                cursor.and_then(|p| local(p, area, false)),
                paused,
            );
        }
        let pos = |x: f32, y: f32| Vec2::new(x + 12., y + 12.) * scale;
        let count = status.selected;
        let compact = width < 458.;
        let h = if compact { 82. } else { 60. };
        list.rect(pos(0., 0.), Vec2::new(width, h) * scale, bg);
        list.rect(pos(0., 0.), Vec2::new(3., h) * scale, mint);
        let mut text = |x: f32, y: f32, px: f32, s: &str, color| {
            font.text(list, pos(x, y), (px * scale).round() as u16, s, color);
        };
        text(12., 6., 17., "F4   ORDERS", mint);
        text(116., 6., 17., &format!("{count} selected"), white);
        let line = if let Some(message) = &self.message {
            (message.as_str().to_owned(), amber)
        } else if status.busy {
            ("Route queue full".into(), amber)
        } else if self.pending > 0 {
            ("Picking...".into(), dim)
        } else if status.pending > 0 {
            (format!("Routing   {} left", status.pending), amber)
        } else if status.halted > 0 {
            (format!("Holding   {}", status.halted), mint)
        } else if status.last.unreachable > 0 {
            (
                format!(
                    "{} sent    {} blocked",
                    status.last.accepted, status.last.unreachable
                ),
                amber,
            )
        } else if status.arrivals.assigned > 0 {
            let slots = status.arrivals;
            (
                format!("At slots   {} / {}", slots.arrived, slots.assigned),
                if slots.arrived == slots.assigned {
                    mint
                } else {
                    white
                },
            )
        } else if status.total > 0 {
            (
                format!(
                    "{} sent    {} detours",
                    status.last.accepted, status.last.diverted
                ),
                mint,
            )
        } else {
            ("Ctrl+A   all units".into(), dim)
        };
        if compact {
            text(12., 31., 16., &line.0, line.1);
        } else {
            text(276., 6., 17., &line.0, line.1);
        }
        text(
            12.,
            h - 27.,
            16.,
            if compact {
                "Drag  select    RMB  move    H  hold    P  patrol"
            } else {
                "Drag  select    Ctrl+click  company    Right click  move    H  hold    P  patrol"
            },
            dim,
        );
        if let Some(at) = self
            .target
            .and_then(|p| OverlayView::new(view, size).project(p))
        {
            let r = Vec2::splat(11. * scale);
            let sx = Vec2::X * r.x;
            let sy = Vec2::Y * r.y;
            let color = if status.last.unreachable > 0 && status.last.accepted == 0 {
                amber
            } else {
                mint
            };
            let points = [at + sx, at + sy, at - sx, at - sy, at + sx];
            for pair in points.windows(2) {
                list.line(pair[0], pair[1], 4. * scale, bg);
                list.line(pair[0], pair[1], 2. * scale, color);
            }
            list.rect(at - Vec2::splat(2. * scale), Vec2::splat(4. * scale), color);
        }
        if let (Some(a), Some(b)) = (self.drag, cursor.and_then(|p| local(p, area, true))) {
            let (a, b) = (a.min(b).as_vec2(), a.max(b).as_vec2());
            list.rect(a, b - a, [95, 230, 184, 28]);
            let points = [a, Vec2::new(b.x, a.y), b, Vec2::new(a.x, b.y), a];
            for pair in points.windows(2) {
                list.line(pair[0], pair[1], scale, mint);
            }
        }
    }
}

fn local(cursor: [f64; 2], area: vk::Rect2D, clip: bool) -> Option<DVec2> {
    let p = DVec2::from(cursor) - DVec2::new(area.offset.x as f64, area.offset.y as f64);
    let end = DVec2::new(f64::from(area.extent.width), f64::from(area.extent.height));
    if !clip && (p.min_element() < 0. || p.cmpge(end).any()) {
        return None;
    }
    Some(p.clamp(DVec2::ZERO, end))
}

impl App {
    fn begin_orders(&mut self) -> Result<bool> {
        if self.editor.active
            || self.playtest.as_ref().is_some_and(|p| p.paused())
            || !self.live.as_ref().is_some_and(|l| {
                l.animation.formations.any() && l.animation.time_override.is_none()
            })
        {
            return Ok(false);
        }
        let mut orders = Orders::new(self.locked)?;
        orders.send(Input::Key(Command::Units(Vec::new(), false)));
        self.orders = Some(orders);
        self.set_locked(false);
        self.input.state.clear();
        self.tour_on = false;
        log::info!("orders: pointer controls on");
        Ok(true)
    }

    fn end_orders(&mut self, recapture: bool) {
        let Some(orders) = self.orders.take() else {
            return;
        };
        let restore =
            orders.restore && recapture && !self.playtest.as_ref().is_some_and(|p| p.paused());
        if let Some(live) = self.live.as_mut() {
            live.animation
                .formations
                .command(Command::Units(vec![], false));
        }
        self.set_locked(restore);
        self.input.state.clear();
    }

    pub(super) fn orders_key(&mut self, key: KeyCode, repeat: bool) -> Result<bool> {
        if !self.cfg.formation_demo
            || self.editor.active
            || self.modifiers.alt_key()
            || self.modifiers.super_key()
        {
            return Ok(false);
        }
        if key == KeyCode::F4 {
            if self
                .input
                .bindings()
                .iter()
                .flatten()
                .any(|c| *c == Control::Key(key))
            {
                return Ok(false);
            }
            if !repeat {
                if self.orders.is_none() {
                    return self.begin_orders();
                }
                self.end_orders(true);
            }
            return Ok(true);
        }
        let Some(orders) = &mut self.orders else {
            return Ok(false);
        };
        if key == KeyCode::Escape {
            if !repeat {
                self.end_orders(false);
            }
            return Ok(true);
        }
        if self.playtest.as_ref().is_some_and(|p| p.paused()) {
            return Ok(false);
        }
        let cmd = match key {
            KeyCode::KeyA if self.modifiers.control_key() => Command::Company(None, false),
            KeyCode::KeyH => Command::Halt,
            KeyCode::KeyP => Command::Move(Destination::Rejoin),
            _ => return Ok(false),
        };
        if !repeat {
            orders.send(Input::Key(cmd));
        }
        Ok(true)
    }

    pub(super) fn orders_mouse(&mut self, button: MouseButton, pressed: bool) -> Result<bool> {
        let Some(orders) = self.orders.as_mut() else {
            return Ok(false);
        };
        let Some(swap) = &self.swap else {
            return Ok(false);
        };
        let Some(renderer) = &self.renderer else {
            return Ok(false);
        };
        let area = self
            .editor
            .viewport(renderer.width, renderer.height, swap.surface.extent);
        let size = [area.extent.width, area.extent.height];
        let drag = if !pressed && button == MouseButton::Left {
            orders.drag.take()
        } else {
            None
        };
        let Some(p) = self
            .editor
            .cursor
            .and_then(|p| local(p, area, drag.is_some()))
        else {
            return Ok(false);
        };
        if self.playtest.as_ref().is_some_and(|p| p.paused()) {
            return Ok(true);
        }
        let Some(live) = &self.live else {
            return Ok(true);
        };
        // UI consumes the entire press, including empty space and disabled
        // controls. Releasing over the bar may still finish a marquee.
        if pressed {
            let scale = self.window.as_ref().map_or(1., |w| w.scale_factor()) as f32;
            if let Some(tool) =
                bar::Bar::new(size, scale, orders.page, &live.animation.formations.status)
                    .and_then(|b| b.hit(p))
            {
                if button == MouseButton::Left {
                    match tool {
                        bar::Action::Page(n) => orders.page = n,
                        action => {
                            if let Some(cmd) = action.command(self.modifiers.shift_key()) {
                                orders.send(Input::Key(cmd));
                            }
                        }
                    }
                }
                return Ok(true);
            }
        }
        if pressed && button == MouseButton::Left {
            orders.drag = Some(p);
            return Ok(true);
        }
        let moving = pressed && button == MouseButton::Right;
        if !moving && drag.is_none() {
            return Ok(true);
        }
        let cam = self.cam;
        let add = self.modifiers.shift_key();
        let f = &live.animation.formations;
        let span = drag.unwrap_or(p) - p;
        if span.length_squared() >= 16. && span.abs().min_element() >= 1. {
            let volume =
                SelectionFrustum::new(&cam, size, drag.unwrap().into(), p.into(), 0., REACH)?;
            let (frame, alpha) = f.displayed();
            orders.send(Input::Drag {
                volume: Box::new(volume),
                frame,
                alpha,
                add,
            });
        } else {
            let dir = cam.viewport_ray(size, p.into()).context("invalid cursor")?;
            let mut reach = REACH;
            if !moving {
                if let Some((h, _, _)) = live.pick_editor_body(cam.pos, dir, reach) {
                    reach = h.distance;
                }
                if let Some(hit) = live.animation.pick(cam.pos, dir, reach)? {
                    reach = hit.distance_m;
                }
            }
            ensure!(reach.is_finite(), "invalid world depth");
            let ray = Ray {
                eye: cam.pos,
                dir,
                reach,
                voxels: self.scene.streaming_voxels()?,
                voxel_m: self.scene.frame().voxel_m,
            };
            if moving {
                orders.drag = None;
                orders.send(Input::Move(ray));
            } else {
                let (frame, alpha) = f.displayed();
                orders.send(Input::Point {
                    ray,
                    frame,
                    alpha,
                    company: self.modifiers.control_key(),
                    add,
                });
            }
        }
        Ok(true)
    }
}

/// Replay the same picking, input, routing and presentation paths as F4
/// while the camera streams the ordinary benchmark flight. All time stamps
/// below are seconds from the end of warmup. No poses are sought.
impl App {
    pub(super) fn exercise_orders(&mut self, t: f32, size: [u32; 2]) -> Result<()> {
        if self.orders.is_none() {
            self.orders_key(KeyCode::F4, false)?;
            ensure!(
                self.orders.is_some(),
                "--bench-orders needs an active formation and unbound F4"
            );
        }
        let schedule = [0.6, 1.1, 3., 10., 17., 18., 23., 29., 42.];
        let Some(&when) = schedule.get(self.bench_order) else {
            return Ok(());
        };
        if t < when {
            return Ok(());
        }
        let orders = self.orders.as_mut().unwrap();
        let live = self.live.as_ref().unwrap();
        let f = &live.animation.formations;
        match self.bench_order {
            0 => {
                let (frame, alpha) = f.displayed();
                let [w, h] = size.map(f64::from);
                let volume = SelectionFrustum::new(
                    &self.cam,
                    size,
                    [w * 0.33, h * 0.43],
                    [w * 0.54, h * 0.72],
                    0.,
                    REACH,
                )?;
                orders.send(Input::Drag {
                    volume: Box::new(volume),
                    frame,
                    alpha,
                    add: false,
                });
            }
            1 => {
                let dir = self
                    .cam
                    .viewport_ray(size, size.map(|n| n as f64 * 0.5))
                    .context("no view ray")?;
                orders.send(Input::Move(Ray {
                    eye: self.cam.pos,
                    dir,
                    reach: REACH,
                    voxels: self.scene.streaming_voxels()?,
                    voxel_m: self.scene.frame().voxel_m,
                }));
            }
            2 => {
                orders.send(Input::Key(Command::Company(None, false)));
                orders.send(Input::Key(Command::Move(Destination::Translate(
                    DVec3::new(8., 0., 5.),
                ))));
            }
            3 => {
                let first = f.status.companies.first().context("empty company list")?.id;
                let b = f
                    .units
                    .formation_bounds(first, 1.)
                    .context("missing company bounds")?;
                let center = (DVec3::from(b.lo) + DVec3::from(b.hi)) * 0.5;
                orders.send(Input::Key(Command::Company(Some(first), false)));
                orders.send(Input::Key(Command::Move(Destination::Rally(
                    center + DVec3::new(75., 0., 33.),
                ))));
            }
            4 => orders.send(Input::Key(Command::Halt)),
            5 => orders.send(Input::Key(Command::Move(Destination::Rejoin))),
            6 => {
                orders.send(Input::Key(Command::Company(None, false)));
                orders.send(Input::Key(Command::Move(Destination::Rejoin)));
            }
            7 => orders.send(Input::Key(Command::Units(Vec::new(), false))),
            // Keep short flights comparable. In longer runs send every
            // company across the woods and leave the order in effect.
            _ => {
                let center = f
                    .units
                    .world()
                    .read::<voxel_scene::crowd::Unit>()
                    .iter()
                    .map(|(_, u)| u.position())
                    .sum::<DVec3>()
                    / f.units.len().max(1) as f64;
                orders.send(Input::Key(Command::Company(None, false)));
                orders.send(Input::Key(Command::Move(Destination::Rally(
                    center + DVec3::new(26.5, 0., 50.5),
                ))));
            }
        }
        self.bench_order += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_engine::source::RegionClass;
    use voxel_scene::{crowd::Unit, Overrides, Registry, Scene};

    struct Plane(i64);
    impl VoxelSource for Plane {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            RegionClass::Mixed
        }
        fn sample_block(&self, p: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            if p[1] < self.0 {
                u64::MAX
            } else {
                0
            }
        }
    }

    #[test]
    fn point_selects_the_visible_pose_and_rally_uses_the_occluding_terrain() -> Result<()> {
        let scene = Scene::read(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/scenes/muster/muster.scene.ron"),
            &Registry::core(),
            &Overrides::default(),
        )?;
        let mut crowd = scene.crowd()?;
        crowd.step(1. / 60.)?;
        let (unit, at) = {
            let units = crowd.world().read::<Unit>();
            let u = units.iter().next().unwrap().1;
            (u.id(), u.interpolated(0.5))
        };
        let mut frame = Snapshot::default();
        frame.capture(&crowd);
        let frame = Arc::new(frame);
        let ray = |y: f64| Ray {
            eye: at + DVec3::Y * 16.,
            dir: DVec3::NEG_Y,
            reach: 24.,
            voxels: Arc::new(Plane((y * 16.) as i64)),
            voxel_m: 1. / 16.,
        };
        let point = |y, company| {
            Input::Point {
                ray: ray(y),
                frame: frame.clone(),
                alpha: 0.5,
                company,
                add: true,
            }
            .resolve()
        };
        let floor = at.y.floor();
        assert!(
            matches!(point(floor,false)?, Resolved::Apply(Command::Units(ids,true)) if ids==[unit])
        );
        assert!(matches!(point(floor,true)?, Resolved::FormationOf(id,true) if id==unit));
        let roof = floor + 8.;
        assert!(
            matches!(point(roof,false)?, Resolved::Apply(Command::Units(ids,true)) if ids.is_empty())
        );
        assert!(
            matches!(Input::Move(ray(roof)).resolve()?, Resolved::Apply(Command::Move(Destination::Rally(p))) if (p.y-roof).abs()<1e-6)
        );
        assert!(Input::Move(ray(floor - 40.)).resolve().is_err());
        Ok(())
    }
}
