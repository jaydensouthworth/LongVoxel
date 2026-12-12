//! Click selection and the window-resolution inspector. GPU resources are lazy
//! and the ordinary game path records no UI commands.
mod assets;
mod brush;
mod commands;
mod controls;
mod framing;
mod handles;
mod graphics;
pub(super) use graphics::GraphicsAction;
mod hierarchy;
mod selection;
mod studio;
mod text;
pub(super) use studio::{PreviewStatus, Request};

use crate::live::Live;
use ab_glyph::{point, Font, FontRef, ScaleFont};
use anyhow::{Context, Result};
use ash::vk;
use glam::{DVec2, DVec3, EulerRot};
use std::sync::LazyLock;
use voxel_engine::{
    gpu::{Buffer, Gpu},
    types::Camera,
};
use voxel_scene::{Bounds, Id, Scene, WorldTransform};

const MAX_SCALE: f64 = 2.5;
const WIDTH: u32 = 374;
const HEIGHT: u32 = 273;
const MARK_PIXELS: usize = 1024;
const SELECT_M: f64 = 512.0;
const ACCENT: [u8; 3] = [255, 199, 107];
static FONT: LazyLock<FontRef> = LazyLock::new(|| {
    FontRef::try_from_slice(voxel_engine::overlay::DEFAULT_FONT)
    .expect("editor font")
});

#[derive(Clone, Copy, PartialEq)]
enum Geometry {
    Placed,
    Body(u32),
    Animated,
    Mesh,
    Formation,
}

impl Geometry {
    fn component(self) -> &'static str {
        match self { Self::Placed => "Placed", Self::Body(_) => "Body", Self::Animated => "Animated", Self::Mesh => "MeshActor", Self::Formation => "Formation" }
    }
}

#[derive(Clone, PartialEq)]
struct Selected {
    id: Id,
    name: String,
    text: String,
    transform: WorldTransform,
    bounds: Option<Bounds>,
    geometry: Option<Geometry>,
}

impl Selected {
    fn placed(&self) -> bool { self.geometry == Some(Geometry::Placed) }
}

#[derive(Default)]
pub(super) struct Editor {
    pub active: bool,
    studio: studio::Studio,
    pub cursor: Option<[f64; 2]>,
    pub was_locked: bool,
    selected: Option<Selected>,
    group: selection::Group,
    marquee: Option<selection::Marquee>,
    branch: framing::Branch,
    body_row: Option<usize>,
    tool: handles::Tool,
    handles: handles::Handles,
    drag: Option<handles::Drag>,
    drag_preview: Option<handles::PosePreview>,
    pose_job: Option<handles::PendingPose>,
    drag_serial: u64,
    pub(super) releasing_drag: bool,
    history: commands::History,
    opening: bool,
    graphics: Option<graphics::GraphicsMenu>,
    palette: Option<assets::Palette>,
    brush: Option<brush::Brush>,
    voxel_clipboard: Option<voxel_scene::VoxelStamp>,
    brush_worker: Option<brush::worker::Worker>,
    browser: Option<hierarchy::Browser>,
    notice: Option<String>,
    picture: Option<Panel>,
    revision: u64,
    slots: Vec<(Buffer, Option<(u64, vk::Format)>)>,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Rect {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

impl Rect {
    fn end(self) -> (i32, i32) {
        (self.x + self.w as i32, self.y + self.h as i32)
    }
    fn holds(self, p: [f64; 2]) -> bool {
        let (r, b) = self.end();
        p[0] >= self.x as f64 && p[1] >= self.y as f64 && p[0] < r as f64 && p[1] < b as f64
    }
    fn overlaps(self, r: Rect) -> bool {
        let (ax, ay) = self.end();
        let (bx, by) = r.end();
        self.x < bx && r.x < ax && self.y < by && r.y < ay
    }
}

fn area(v: vk::Rect2D) -> Rect {
    Rect {
        x: v.offset.x,
        y: v.offset.y,
        w: v.extent.width,
        h: v.extent.height,
    }
}

fn ray(camera: &Camera, view: Rect, pixel: [f64; 2]) -> Option<DVec3> {
    if !view.holds(pixel) {
        return None;
    }
    camera.viewport_ray(
        [view.w, view.h],
        [pixel[0] - f64::from(view.x), pixel[1] - f64::from(view.y)],
    )
}

fn screen_bounds(camera: &Camera, view: Rect, bounds: Bounds) -> Option<Rect> {
    let basis = camera.basis();
    let points: [DVec3; 8] = std::array::from_fn(|i| {
        let p = DVec3::from_array(std::array::from_fn(|a| {
            if i & (1 << a) == 0 {
                bounds.lo[a]
            } else {
                bounds.hi[a]
            }
        })) - camera.pos;
        DVec3::new(
            p.dot(basis.x_axis.as_dvec3()),
            p.dot(basis.y_axis.as_dvec3()),
            p.dot(basis.z_axis.as_dvec3()),
        )
    });
    let scale = f64::from(view.h) / (2. * (f64::from(camera.fov_y) / 2.).tan());
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut project = |p: DVec3| {
        let xy = [
            f64::from(view.x) + f64::from(view.w) / 2. + p.x / p.z * scale,
            f64::from(view.y) + f64::from(view.h) / 2. - p.y / p.z * scale,
        ];
        for a in 0..2 {
            lo[a] = lo[a].min(xy[a]);
            hi[a] = hi[a].max(xy[a]);
        }
    };
    const NEAR: f64 = 0.01;
    for (i, p) in points.into_iter().enumerate() {
        if p.z >= NEAR {
            project(p);
        }
        for a in 0..3 {
            if i & (1 << a) != 0 {
                continue;
            }
            let q = points[i | (1 << a)];
            if (p.z >= NEAR) != (q.z >= NEAR) {
                project(p.lerp(q, (NEAR - p.z) / (q.z - p.z)));
            }
        }
    }
    let (right, bottom) = view.end();
    let x = (lo[0].floor() - 2.).max(view.x as f64);
    let y = (lo[1].floor() - 2.).max(view.y as f64);
    let r = (hi[0].ceil() + 2.).min(right as f64);
    let b = (hi[1].ceil() + 2.).min(bottom as f64);
    (r > x && b > y).then(|| Rect {
        x: x as i32,
        y: y as i32,
        w: (r - x) as u32,
        h: (b - y) as u32,
    })
}

struct Panel {
    rgba: Vec<u8>,
    size: [u32; 2],
    scale: f64,
}

impl Panel {
    fn entity_actions(&mut self, y: f32) {
        self.text(15., y, 15., "Duplicate  Ctrl+D", assets::PREVIEW_COLOR);
        self.text(185., y, 15., "Delete  Del", assets::PREVIEW_COLOR);
        self.text(270., y, 15., "New child  N", assets::PREVIEW_COLOR);
    }

    fn draw(
        selected: Option<&Selected>,
        notice: Option<&str>,
        scale: f64,
        drag: Option<handles::Drag>,
        tool: handles::Tool,
    ) -> Self {
        let height = if let Some(model) = selected {
            let selected_height = if !model.placed() {
                HEIGHT - 23
            } else {
                HEIGHT
            };
            if notice.is_some() {
                selected_height
            } else {
                selected_height - 23
            }
        } else if notice.is_some() {
            98
        } else {
            73
        };
        let size = [WIDTH, height].map(|x| (f64::from(x) * scale).ceil() as u32);
        let mut img = Self {
            rgba: [25, 31, 37, 255u8].repeat((size[0] * size[1]) as usize),
            size,
            scale,
        };
        img.text(13., 9., 14., "Edit", ACCENT);
        img.text(44., 9., 13., "Brush B", assets::PREVIEW_COLOR);
        img.text(96., 9., 14., "Assets  A", assets::PREVIEW_COLOR);
        img.text(175., 9., 14., "Entities  H", assets::PREVIEW_COLOR);
        img.text(295., 9., 14., "Tab  Play", [171, 186, 193]);
        if let Some(s) = selected {
            img.text(15., 32., 23., &s.name, [245, 246, 242]);
            img.column(15., 254., 61., 14., &s.text, [169, 182, 189]);
            img.text(263., 61., 14., "Components  C", assets::PREVIEW_COLOR);
            let t = drag.map_or(s.transform, |d| d.pose());
            let ang = t.rot.to_euler(EulerRot::XYZ);
            let r = [ang.0, ang.1, ang.2].map(f32::to_degrees);
            for (i, (label, value)) in [
                (
                    "Position (m)",
                    format!("{:.3}   {:.3}   {:.3}", t.at[0], t.at[1], t.at[2]),
                ),
                (
                    "Rotation (°)",
                    format!("{:.1}   {:.1}   {:.1}", r[0], r[1], r[2]),
                ),
                ("Scale", format!("{:.3}", t.scale)),
            ]
            .iter()
            .enumerate()
            {
                let y = 88. + 22. * i as f32;
                img.text(15., y, 15., label, [169, 182, 189]);
                let editable = i == 0 || s.placed();
                img.text(112., y, 15., value, if editable { assets::PREVIEW_COLOR } else { [245, 246, 242] });
            }
            if s.placed() {
                for (x, label, mode) in [
                    (15., "W  Move", handles::Tool::Move),
                    (115., "E  Rotate", handles::Tool::Rotate),
                    (221., "R  Scale", handles::Tool::Scale),
                ] {
                    img.text(
                        x,
                        154.,
                        15.,
                        label,
                        if mode == tool {
                            ACCENT
                        } else {
                            [175, 192, 200]
                        },
                    );
                }
            }
            let help = match tool {
                handles::Tool::Move => "Drag X/Y/Z   Arrows X/Z   PgUp/Dn Y   Shift 1 m",
                handles::Tool::Rotate => "Drag an axis in the direction shown on its grip.",
                handles::Tool::Scale => "Drag S out or in to resize around the pivot.",
            };
            img.entity_actions(if s.placed() { 221. } else { 201. });
            let help_y = if !s.placed() { 159. } else { 179. };
            img.text(15., help_y, 14., if s.bounds.is_none() {
                "Arrows X/Z   PgUp/Dn Y   Shift 1 m"
            } else { help }, [200, 210, 215]);
            img.text(
                15.,
                help_y + 19.,
                14.,
                "Ctrl+S save   Ctrl+Z undo   Ctrl+Y / Ctrl+Shift+Z redo",
                [200, 210, 215],
            );
        } else {
            img.text(
                15.,
                34.,
                19.,
                "Click an object to inspect it.",
                [245, 246, 242],
            );
        }
        if let Some(text) = notice {
            img.text(15., height as f32 - 23., 14., text, ACCENT);
        }
        img
    }

    /// A double-ended stroke beside the axis letter shows the projected drag direction.
    fn direction(&mut self, direction: DVec2) {
        let side = f64::from(self.size[0]);
        let center = DVec2::new(side * 0.63, side * 0.67);
        let tangent = direction.perp();
        for y in 0..self.size[1] {
            for x in 0..self.size[0] {
                let from = DVec2::new(f64::from(x) + 0.5, f64::from(y) + 0.5) - center;
                let along = from.dot(direction).abs() / self.scale;
                let across = from.dot(tangent).abs() / self.scale;
                if along <= 4.5
                    && (across <= 0.65 || (along >= 2. && (across - (4.5 - along)).abs() <= 0.75))
                {
                    let i = (y * self.size[0] + x) as usize * 4;
                    self.rgba[i..i + 3].copy_from_slice(&[18, 26, 32]);
                }
            }
        }
    }

    fn text(&mut self, x: f32, y: f32, px: f32, txt: &str, color: [u8; 3]) {
        self.column(x, self.size[0] as f32 / self.scale as f32, y, px, txt, color);
    }

    fn column(&mut self, x: f32, right: f32, y: f32, px: f32, txt: &str, color: [u8; 3]) {
        let scale = self.scale as f32;
        let font = FONT.as_scaled(px * scale);
        let mut pen = point(x * scale, y * scale + font.ascent());
        let mut prev = None;
        let [w, h] = self.size;
        for ch in txt.chars() {
            if ch.is_control() {
                continue;
            }
            let id = font.glyph_id(ch);
            if let Some(p) = prev {
                pen.x += font.kern(p, id);
            }
            if pen.x + font.h_advance(id) > right * scale {
                break;
            }
            let mut glyph = font.scaled_glyph(ch);
            glyph.position = pen;
            if let Some(outline) = font.outline_glyph(glyph) {
                let min = outline.px_bounds().min;
                outline.draw(|dx, dy, coverage| {
                    let (x, y) = (min.x as i32 + dx as i32, min.y as i32 + dy as i32);
                    if !(0..w as i32).contains(&x) || !(0..h as i32).contains(&y) {
                        return;
                    }
                    let at = (x as usize + w as usize * y as usize) * 4;
                    for (i, c) in color.iter().enumerate() {
                        self.rgba[at + i] = (self.rgba[at + i] as f32 * (1. - coverage)
                            + *c as f32 * coverage)
                            .round() as u8;
                    }
                });
            }
            pen.x += font.h_advance(id);
            prev = Some(id);
        }
    }

    fn rect(&self, view: Rect) -> Rect {
        let pad = ((12. * self.scale).round() as u32)
            .min(view.w / 8)
            .min(view.h / 8);
        Rect {
            x: view.x + pad as i32,
            y: view.y + pad as i32,
            w: self.size[0].min(view.w - 2 * pad),
            h: self.size[1].min(view.h - 2 * pad),
        }
    }
}

pub(super) fn supports_format(format: vk::Format) -> bool {
    matches!(
        format,
        vk::Format::R8G8B8A8_UNORM
            | vk::Format::B8G8R8A8_UNORM
            | vk::Format::R8G8B8A8_SRGB
            | vk::Format::B8G8R8A8_SRGB
            | vk::Format::A2R10G10B10_UNORM_PACK32
            | vk::Format::A2B10G10R10_UNORM_PACK32
    )
}

fn encode(format: vk::Format, [r, g, b, a]: [u8; 4]) -> [u8; 4] {
    match format {
        vk::Format::R8G8B8A8_UNORM | vk::Format::R8G8B8A8_SRGB => [r, g, b, a],
        vk::Format::B8G8R8A8_UNORM | vk::Format::B8G8R8A8_SRGB => [b, g, r, a],
        _ => {
            let (lo, hi) = if format == vk::Format::A2R10G10B10_UNORM_PACK32 {
                (b, r)
            } else {
                (r, b)
            };
            let ten = |c: u8| (u32::from(c) * 1023 + 127) / 255;
            let alpha = (u32::from(a) * 3 + 127) / 255;
            (ten(lo) | ten(g) << 10 | ten(hi) << 20 | alpha << 30).to_ne_bytes()
        }
    }
}

impl Editor {
    fn selected_id(&self) -> Option<Id> {
        self.selected.as_ref().map(|selected| selected.id)
    }

    pub fn status(&mut self, text: Option<String>) {
        self.notice = text;
        self.picture = None;
    }

    pub fn toggle(&mut self, active: bool) {
        self.cancel_drag();
        self.palette = None;
        self.close_brush();
        self.browser = None;
        self.handles = handles::Handles::default();
        self.notice = None;
        self.active = active;
        self.selected = None;
        self.group = Default::default();
        self.picture = None;
    }

    pub fn allocate(&mut self, gpu: &mut Gpu, count: usize) -> Result<()> {
        let max = (f64::from(WIDTH) * MAX_SCALE).ceil() as u64
            * (f64::from(HEIGHT) * MAX_SCALE).ceil() as u64;
        let grip_pixels = u64::from(handles::tile_size(MAX_SCALE)).pow(2);
        while self.slots.len() < count {
            let buf = gpu.create_buffer(
                "editor inspector",
                4 * (max + MARK_PIXELS as u64 + 3 * grip_pixels),
                vk::BufferUsageFlags::TRANSFER_SRC,
                gpu_allocator::MemoryLocation::CpuToGpu,
            )?;
            self.slots.push((buf, None));
        }
        Ok(())
    }

    pub fn destroy(&mut self, gpu: &mut Gpu) {
        self.studio.destroy(gpu);
        for (b, _) in self.slots.drain(..) {
            gpu.destroy_buffer(b);
        }
    }

    pub fn refresh(&mut self, scene: &Scene, live: Option<&Live>) -> Result<()> {
        self.refresh_browser(scene);
        self.refresh_brush(scene);
        self.update_group(scene, live)?;
        let Some(id) = self.selected_id() else {
            return Ok(());
        };
        let stage = scene.stage();
        let row = scene.id_text(id).and_then(|id| stage.row(&id.0)).filter(|&r| {
            // A picked object that disappears releases its viewport selection.
            // An inactive row explicitly opened in the hierarchy has no selected geometry.
            let selected = self.selected.as_ref().unwrap();
            selected.geometry.is_none_or(|g| stage.in_use(r)
                && stage.entities()[r].parts.get(g.component()).is_some())
        });
        let Some(row) = row else {
            self.selected = None;
            self.group = Default::default();
            self.cancel_drag();
            self.invalidate_handles();
            self.picture = None;
            return Ok(());
        };
        let selected = self.selected.as_mut().unwrap();
        let record = &stage.entities()[row];
        let name = if record.name.is_empty() { &record.id.0 } else { &record.name };
        if &selected.name != name {
            selected.name.clone_from(name);
            self.picture = None;
        }
        if selected.geometry.is_none() && stage.in_use(row) && record.parts.get("Body").is_some() {
            if let Some((body, _, _)) = live.and_then(|l| l.editor_authored_body(id)) {
                selected.geometry = Some(Geometry::Body(body));
            }
        }
        if let Some(Geometry::Body(body)) = selected.geometry {
            if let Some((bounds, transform)) = live.and_then(|live| live.editor_body_at(body, &mut self.body_row)) {
                if selected.bounds != Some(bounds) || selected.transform != transform {
                    selected.bounds = Some(bounds);
                    selected.transform = transform;
                    self.picture = None;
                }
            }
        } else {
            if selected.geometry.is_none() && stage.in_use(row) {
                if record.parts.get("Placed").is_some() { selected.geometry = Some(Geometry::Placed); }
                else if record.parts.get("Animated").is_some() { selected.geometry = Some(Geometry::Animated); }
                else if record.parts.get("Formation").is_some() { selected.geometry = Some(Geometry::Formation); }
                else if record.parts.get("MeshActor").is_some() { selected.geometry = Some(Geometry::Mesh); }
            }
            let bounds = match selected.geometry {
                Some(Geometry::Animated | Geometry::Mesh) => live.map_or(selected.bounds, |live| live.animation.bounds(id)),
                Some(Geometry::Formation) => live.map_or(selected.bounds, |live| live.animation.formations.bounds(id)),
                Some(Geometry::Placed) => scene.placed_bounds(id)?,
                None if self.studio.mounted && stage.in_use(row) && record.parts.get("Transform").is_some() => {
                    self.branch.bounds(scene, live, row)?
                }
                _ => None,
            };
            let transform = stage.placed(row);
            if transform != selected.transform || bounds != selected.bounds {
                selected.transform = transform;
                selected.bounds = bounds;
                self.picture = None;
            }
        }
        Ok(())
    }

    pub fn update_scale(&mut self, scale: f64) {
        let scale = scale.clamp(0.5, MAX_SCALE);
        if self.picture.as_ref().is_none_or(|p| p.scale != scale) {
            self.picture = Some(if let Some(menu) = &self.graphics {
                menu.panel(scale)
            } else if self.docked() && self.brush.is_some() {
                Panel { rgba: Vec::new(), size: [0,0], scale }
            } else if let Some(brush) = &self.brush {
                brush.panel(scale, self.notice.as_deref())
            } else if let Some(browser) = &self.browser {
                browser.panel(scale, self.notice.as_deref())
            } else if self.docked() && (self.palette.is_none() || self.dock_placing()) {
                Panel { rgba: Vec::new(), size: [0; 2], scale }
            } else if let Some(palette) = &self.palette {
                palette.panel(scale, self.notice.as_deref(), self.rebuilding())
            } else {
                Panel::draw(
                    self.selected.as_ref(),
                    self.notice.as_deref(),
                    scale,
                    self.drag,
                    self.tool(),
                )
            });
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn click(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        camera: &Camera,
        shown: vk::Rect2D,
    ) -> Result<()> {
        if !self.active {
            return Ok(());
        }
        let Some(pos) = self.cursor else {
            return Ok(());
        };
        let view = area(shown);
        if self
            .picture
            .as_ref()
            .is_some_and(|p| p.rect(view).holds(pos))
        {
            return Ok(());
        }
        if !view.holds(pos) || self.start_drag(scene, live, camera, shown, pos)? {
            return Ok(());
        }
        let selected = self.picked(scene, live, camera, view, pos)?;
        self.close_world();
        self.group = Default::default();
        if self.selected != selected {
            log::debug!("viewport selection: {:?}", selected.as_ref().map(|s| s.text.as_str()));
            self.selected = selected;
            self.picture = None;
        }
        Ok(())
    }

    fn picked(&self, scene: &Scene, live: Option<&Live>, camera: &Camera, view: Rect, pos: [f64; 2]) -> Result<Option<Selected>> {
        let Some(dir) = ray(camera, view, pos) else {
            return Ok(None);
        };
        let body = live.and_then(|l| l.pick_editor_body(camera.pos, dir, SELECT_M));
        let body_distance = body.as_ref().map_or(SELECT_M, |(h, _, _)| h.distance);
        let actor = match live {
            Some(l) => l.animation.pick(camera.pos, dir, body_distance)?,
            None => None,
        };
        let reach = actor.map_or(body_distance, |hit| hit.distance_m);
        let unit = if let Some(l) = live.filter(|l| l.animation.formations.any()) {
            let f = &l.animation.formations;
            f.units.pick(camera.pos, dir, reach, f.alpha)?
                .and_then(|hit| Some((hit.distance_m, f.units.formation(hit.id)?)))
        } else { None };
        let reach = unit.map_or(reach, |(distance, _)| distance);
        // The composed voxel world also contains opaque terrain without an entity.
        let world = scene.pick_world(camera.pos.to_array(), dir.to_array(), reach)?;
        let found = match world {
            Some((_, Some(p))) => scene.placed_bounds(p.id)?.map(|b| (p.id, b, Geometry::Placed, None)),
            Some((_, None)) => None,
            None if unit.is_some() => unit.and_then(|(_, id)| live?.animation.formations.bounds(id)
                .map(|bounds| (id, bounds, Geometry::Formation, None))),
            None => match actor {
                Some(hit) => live.and_then(|l| l.animation.bounds(hit.entity))
                    .map(|b| (hit.entity, b, if hit.voxel_part.is_some() { Geometry::Animated } else { Geometry::Mesh }, None)),
                None => body.and_then(|(h, b, t)| h.scene.map(|id| (id, b, Geometry::Body(h.body), Some(t)))),
            },
        };
        let selected = found.and_then(|(id, bounds, geometry, pose)| {
            let text = scene.id_text(id)?;
            let stage = scene.stage();
            let row = stage.row(&text.0)?;
            if !stage.in_use(row) {
                return None;
            }
            let record = stage.entity(&text.0)?;
            Some(Selected {
                id,
                name: record.name.clone(),
                text: text.0.clone(),
                bounds: Some(bounds),
                geometry: Some(geometry),
                transform: pose.unwrap_or_else(|| stage.placed(row)),
            })
        });
        Ok(selected)
    }

    /// Record all marks as disjoint transfer rectangles. The text image stays
    /// in the frame slot's mapped buffer until its selection or DPI changes.
    pub fn record(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        img: vk::Image,
        slot: usize,
        format: vk::Format,
        camera: &Camera,
        shown: vk::Rect2D,
    ) -> Result<()> {
        self.record_docks(d, cb, img, slot);
        if self.guides_enabled() || (self.playing() && !self.graphics_open()) { return Ok(()); }
        let panel = self.picture.as_ref().context("missing inspector layout")?;
        let view = area(shown);
        let panel_rect = panel.rect(view);
        let grips = if self.graphics.is_some() || self.palette.is_some() || self.brush.is_some() || self.browser.is_some() {
            [None; 3]
        } else {
            self.drawn_grips(view, panel_rect, panel.scale)
        };
        let grip_side = handles::tile_size(panel.scale);
        let grip_bytes = (grip_side * grip_side * 4) as usize;
        let grip_offset = panel.rgba.len() + MARK_PIXELS * 4;
        let tool = self.tool();
        let (buf, version) = &mut self.slots[slot];
        let mark_offset = panel.rgba.len();
        anyhow::ensure!(
            supports_format(format),
            "unsupported editor surface format {format:?}"
        );
        let key = Some((self.revision, format));
        if *version != key {
            let dest = buf
                .mapped_slice_mut()
                .context("unmapped inspector buffer")?;
            for (to, from) in dest[..mark_offset]
                .chunks_exact_mut(4)
                .zip(panel.rgba.chunks_exact(4))
            {
                to.copy_from_slice(&encode(format, from.try_into().unwrap()));
            }
            let [r, g, b] = if let Some(brush) = &self.brush {
                brush.color()
            } else if self.palette.is_some() {
                assets::PREVIEW_COLOR
            } else {
                ACCENT
            };
            let mark = encode(format, [r, g, b, 255]);
            for pixel in dest[mark_offset..mark_offset + MARK_PIXELS * 4].chunks_exact_mut(4) {
                pixel.copy_from_slice(&mark);
            }
            for (axis, name) in ["X", "Y", "Z"].iter().enumerate() {
                let [r, g, b] = if tool == handles::Tool::Scale {
                    [212, 174, 247]
                } else {
                    handles::COLORS[axis]
                };
                let mut label = Panel {
                    rgba: [r, g, b, 255].repeat(grip_bytes / 4),
                    size: [grip_side; 2],
                    scale: panel.scale,
                };
                if tool == handles::Tool::Move {
                    label.text(3., 0., 16., name, [18, 26, 32]);
                } else {
                    label.text(
                        1.,
                        -1.,
                        13.,
                        if tool == handles::Tool::Scale {
                            "S"
                        } else {
                            name
                        },
                        [18, 26, 32],
                    );
                    if let Some(grip) = grips[axis] {
                        label.direction(grip.screen_direction);
                    }
                }
                let start = grip_offset + axis * grip_bytes;
                for (to, from) in dest[start..start + grip_bytes]
                    .chunks_exact_mut(4)
                    .zip(label.rgba.chunks_exact(4))
                {
                    to.copy_from_slice(&encode(format, from.try_into().unwrap()));
                }
            }
            *version = key;
        }
        let copy = |r: Rect, source: usize, stride: u32| {
            vk::BufferImageCopy::default()
                .buffer_offset(source as u64)
                .buffer_row_length(stride)
                .image_subresource(vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                })
                .image_offset(vk::Offset3D {
                    x: r.x,
                    y: r.y,
                    z: 0,
                })
                .image_extent(vk::Extent3D {
                    width: r.w,
                    height: r.h,
                    depth: 1,
                })
        };
        let mut copies = [vk::BufferImageCopy::default(); 12];
        let mut count = 0;
        if panel_rect.w > 0 && panel_rect.h > 0 {
            copies[0] = copy(panel_rect, 0, panel.size[0]);
            count = 1;
        }
        let bounds = if self.graphics.is_some() {
            None
        } else if let Some(brush) = &self.brush {
            brush.bounds()
        } else if let Some(palette) = &self.palette {
            palette.bounds()
        } else {
            self.selected
                .as_ref()
                .and_then(|s| s.bounds)
                .and_then(|bounds| self.drag.map_or(Some(bounds), |d| d.bounds(d.initial_bounds)))
        };
        if let Some(mut rect) = bounds.and_then(|b| screen_bounds(camera, view, b)) {
            if self.brush.is_some() {
                rect = brush::minimum_mark(rect, view, panel.scale);
            }
            let line = ((2. * panel.scale).round() as u32).max(1);
            let len = ((18. * panel.scale).round() as u32)
                .min(rect.w / 2)
                .min(rect.h / 2);
            if len > line {
                let (r, b) = rect.end();
                for (x, right) in [(rect.x, false), (r, true)] {
                    for (y, bottom) in [(rect.y, false), (b, true)] {
                        let horizontal = Rect {
                            x: if right { x - len as i32 } else { x },
                            y: if bottom { y - line as i32 } else { y },
                            w: len,
                            h: line,
                        };
                        let vertical = Rect {
                            x: if right { x - line as i32 } else { x },
                            y: if bottom {
                                y - len as i32
                            } else {
                                y + line as i32
                            },
                            w: line,
                            h: len - line,
                        };
                        for mark in [horizontal, vertical] {
                            if !mark.overlaps(panel_rect)
                                && !grips.iter().flatten().any(|g| mark.overlaps(g.rect))
                            {
                                copies[count] = copy(mark, mark_offset, 0);
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
        for grip in grips.into_iter().flatten() {
            copies[count] = copy(grip.rect, grip_offset + grip.axis * grip_bytes, grip_side);
            count += 1;
        }
        if count > 0 {
            unsafe {
                d.cmd_copy_buffer_to_image(
                    cb,
                    buf.raw,
                    img,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &copies[..count],
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_scene::{Change, IdText, Overrides, Project, Registry, Target};

    #[test]
    fn unit_hit_selects_its_formation_and_follows_a_moved_copy() -> Result<()> {
        use winit::keyboard::{KeyCode, ModifiersState};
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/muster/muster.scene.ron");
        let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
        let id = scene.id("lake.1").unwrap();
        let mut live = crate::live::tests::for_scene(&scene, true);
        live.animation.formations = crate::animation::Formations::new(scene.crowd()?);
        let foot = live.animation.formations.units.world().read::<voxel_scene::crowd::Unit>()
            .iter().next().unwrap().1.position();
        let camera = Camera {
            pos: foot + DVec3::new(0.0, 6., 0.),
            yaw: 0., pitch: -1.565, fov_y: 50f32.to_radians(),
        };
        let shown = super::super::shown_area(960, 540, vk::Extent2D { width: 960, height: 540 });
        live.edit_mode(true);
        let mut editor = Editor::default();
        editor.toggle(true);
        editor.cursor = Some([480., 270.]);
        editor.click(&scene, Some(&live), &camera, shown)?;
        editor.refresh(&scene, Some(&live))?;
        assert_eq!(editor.selected_id(), Some(id));
        let original = live.animation.formations.bounds(id).unwrap();
        assert_eq!(editor.selected.as_ref().unwrap().bounds, Some(original));
        let ctrl = ModifiersState::CONTROL;
        let mut step = |key, mods, respawn, editor: &mut Editor, live: &mut Live| -> Result<()> {
            assert!(editor.key(&mut scene, key, mods)?, "ignored {key:?}");
            let synced = live.animation.formations.units.try_sync_instances(&scene)?;
            assert_ne!(synced, respawn);
            if !synced {
                live.animation.formations = crate::animation::Formations::new(scene.crowd()?);
            }
            editor.refresh(&scene, Some(live))?;
            assert_eq!(live.animation.formations.bounds(id), Some(original));
            Ok(())
        };
        step(KeyCode::KeyD, ctrl, true, &mut editor, &mut live)?;
        let copy = editor.selected_id().unwrap();
        assert_ne!(id, copy);
        assert_eq!(live.animation.formations.units.len(), 32768 + 2048);
        step(KeyCode::ArrowRight, ModifiersState::empty(), false, &mut editor, &mut live)?;
        assert_ne!(live.animation.formations.bounds(copy), Some(original));
        step(KeyCode::KeyZ, ctrl, false, &mut editor, &mut live)?;
        assert_eq!(live.animation.formations.bounds(copy), Some(original));
        step(KeyCode::KeyZ, ctrl, true, &mut editor, &mut live)?;
        assert_eq!(editor.selected_id(), Some(id));
        assert_eq!(live.animation.formations.bounds(copy), None);
        Ok(())
    }

    #[test]
    fn mesh_picking_follows_the_paused_pose_through_copy_move_and_undo() -> Result<()> {
        use winit::keyboard::{KeyCode, ModifiersState};
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/scenes/courier/courier.scene.ron");
        let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
        let id = scene.id("courier").unwrap();
        let camera = Camera {
            pos: DVec3::new(35.75, 9., 32.),
            yaw: std::f32::consts::PI, pitch: 0., fov_y: 38f32.to_radians(),
        };
        let shown = super::super::shown_area(960, 540, vk::Extent2D { width: 960, height: 540 });
        let mut live = crate::live::tests::for_scene(&scene, true);
        live.animation.meshes = scene.meshes()?;
        live.render_bodies(camera.pos, 0.3)?;
        live.edit_mode(true);
        let mut editor = Editor::default();
        editor.toggle(true);
        editor.cursor = Some([480., 270.]);
        editor.click(&scene, Some(&live), &camera, shown)?;
        editor.refresh(&scene, Some(&live))?;
        let selected = editor.selected.as_ref().unwrap();
        assert_eq!(selected.id, id);
        assert!(matches!(selected.geometry, Some(Geometry::Mesh)));
        let bounds = live.animation.bounds(id).unwrap();
        assert_eq!(selected.bounds, Some(bounds));
        let before = live.animation.poses.frame().joints.clone();
        let ctrl = ModifiersState::CONTROL;
        let mut step = |key, mods, editor: &mut Editor, live: &mut Live| -> Result<()> {
            assert!(editor.key(&mut scene, key, mods)?, "ignored {key:?}");
            assert!(live.animation.meshes.try_sync_with_capacity(&scene, 64)?);
            live.sync_scene(&scene)?;
            live.render_bodies(camera.pos, 15.)?;
            editor.refresh(&scene, Some(live))?;
            assert_eq!(live.animation.bounds(id), Some(bounds));
            Ok(())
        };
        step(KeyCode::KeyD, ctrl, &mut editor, &mut live)?;
        let copy = editor.selected_id().unwrap();
        assert_ne!(id, copy);
        assert_eq!(live.animation.poses.frame().batches[0].count, 2);
        let original = live.animation.bounds(copy).unwrap();
        step(KeyCode::ArrowRight, ModifiersState::empty(), &mut editor, &mut live)?;
        assert_ne!(live.animation.bounds(copy), Some(original));
        step(KeyCode::KeyZ, ctrl, &mut editor, &mut live)?;
        assert_eq!(live.animation.bounds(copy), Some(original));
        step(KeyCode::KeyZ, ctrl, &mut editor, &mut live)?;
        assert_eq!(editor.selected_id(), Some(id));
        assert_eq!(live.animation.bounds(copy), None);
        assert_eq!(before, live.animation.poses.frame().joints);
        live.edit_mode(false);
        live.render_bodies(camera.pos, 32.)?;
        assert_eq!(before, live.animation.poses.frame().joints);
        live.render_bodies(camera.pos, 32.3)?;
        assert_ne!(before, live.animation.poses.frame().joints);
        Ok(())
    }

    #[test]
    fn visible_rig_limbs_select_the_actor_between_the_world_and_physics() -> Result<()> {
        use crate::live::{tests::{for_scene, Told}, Pace, Run};
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rig-pick.scene.ron");
        let mut scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
        let id = scene.id("worker").unwrap();
        let camera = Camera {
            pos: DVec3::new(204795.125, 9., -204800.25),
            yaw: 0., pitch: 0., fov_y: 60f32.to_radians(),
        };
        let shown = super::super::shown_area(960, 540, vk::Extent2D { width: 960, height: 540 });
        let mut live = for_scene(&scene, true);
        live.animation.actors = scene.animations()?;
        live.simulate(crate::scene_sim::simulation(&scene)?, Run::Here, glam::Vec3::Y, glam::Vec3::ZERO);
        live.frame(&camera, Pace::Here { step: true, on: 1. }, &mut Told::default(), &mut |_, _| Ok(()))?;
        live.edit_mode(true);
        live.frame(&camera, Pace::Here { step: false, on: 0. }, &mut Told::default(), &mut |_, _| Ok(()))?;
        live.render_bodies(camera.pos, 2.)?;
        let bounds = live.animation.bounds(id).unwrap();
        let pose = scene.stage().placed(scene.stage().row("worker").unwrap());
        assert_eq!(pose.at, [204800.125, 8., -204800.25]);
        assert_eq!(pose.scale, 1.);
        assert_ne!(pose.rot, glam::Quat::IDENTITY);
        let click = |scene: &Scene, live: &Live, camera: &Camera, pos| -> Result<Editor> {
            let mut editor = Editor::default();
            editor.toggle(true);
            editor.cursor = Some(pos);
            editor.click(scene, Some(live), camera, shown)?;
            editor.refresh(scene, Some(live))?;
            Ok(editor)
        };
        // The post and the physics cube both overlap the rig in this view. The
        // shin lies in front of the rear wall; the last ray passes beside it.
        let samples = [
            ("foreground", [437., 260.]),
            ("box", [505., 268.]),
            ("worker", [472., 333.]),
            ("backdrop", [390., 280.]),
        ];
        for (name, pos) in samples {
            let dir = ray(&camera, area(shown), pos).unwrap();
            let limb = live.animation.pick(camera.pos, dir, 12.)?;
            let world = scene.pick_world(camera.pos.into(), dir.into(), 12.)?;
            let body = live.pick_editor_body(camera.pos, dir, 12.);
            let editor = click(&scene, &live, &camera, pos)?;
            let selected = editor.selected.as_ref().unwrap();
            assert_eq!(Some(selected.id), scene.id(name), "clicked {pos:?}");
            match name {
                "foreground" => assert!(world.unwrap().0 < limb.unwrap().distance_m),
                "box" => assert!(body.unwrap().0.distance < limb.unwrap().distance_m),
                "worker" => {
                    let hit = limb.unwrap();
                    assert!(hit.distance_m < world.unwrap().0);
                    assert_eq!(live.animation.actors.part_name(id, hit.voxel_part.unwrap()), Some("shin-right"));
                    assert!(matches!(selected.geometry, Some(Geometry::Animated)));
                    assert_eq!(selected.bounds, Some(bounds));
                    assert_eq!(selected.transform, pose);
                    assert!(!selected.placed());
                }
                _ => assert!(limb.is_none()),
            }
        }
        let under = Camera { pos: DVec3::new(pose.at[0], 6., pose.at[2]), pitch: std::f32::consts::FRAC_PI_2, ..camera };
        assert!(live.animation.pick(under.pos, DVec3::Y, 5.)?.is_some());
        assert!(click(&scene, &live, &under, [480., 270.])?.selected.is_none());
        live.render_bodies(camera.pos, 20.)?;
        assert_eq!(live.animation.bounds(id), Some(bounds));
        live.edit_mode(false);
        live.render_bodies(camera.pos, 80.)?;
        assert_eq!(live.animation.bounds(id), Some(bounds));
        live.render_bodies(camera.pos, 80.4)?;
        assert_ne!(live.animation.bounds(id), Some(bounds));
        live.edit_mode(true);
        let mut editor = Editor::default();
        editor.toggle(true);
        editor.select_row(&scene, Some(&live), scene.stage().row("worker").unwrap())?;
        assert_eq!(editor.selected.as_ref().unwrap().bounds, live.animation.bounds(id));
        scene.apply(Change::SetOff { target: Target::Entity(IdText("mount".into())), off: true })?;
        live.sync_scene(&scene)?;
        live.render_bodies(camera.pos, 81.)?;
        editor.refresh(&scene, Some(&live))?;
        assert!(editor.selected.is_none() && live.animation.bounds(id).is_none());
        Ok(())
    }

    #[test]
    fn physical_clicks_in_a_letterboxed_yard_pick_the_visible_entity_and_follow_undo() -> Result<()>
    {
        let proj = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let mut scene = Scene::read(
            &proj.scene("yard"),
            &Registry::core(),
            &Overrides::default(),
        )?;
        let shown = super::super::shown_area(
            1600,
            900,
            vk::Extent2D {
                width: 1600,
                height: 1200,
            },
        );
        assert_eq!(shown.offset.y, 150);
        let cam = Camera {
            pos: DVec3::new(510., 34., 505.),
            yaw: 0.,
            pitch: 0.,
            fov_y: 60f32.to_radians(),
        };
        let target = DVec3::new(515., 34., 507.);
        let mid = DVec3::new(800., 600., 0.);
        let px = 900. / (2. * (f64::from(cam.fov_y) * 0.5).tan());
        let mouse = [
            mid.x + px * (target.z - cam.pos.z) / (target.x - cam.pos.x),
            mid.y,
        ];
        let mut editor = Editor::default();
        editor.cursor = Some(mouse);
        editor.click(&scene, None, &cam, shown)?;
        assert!(editor.selected.is_none(), "game input must not select");
        editor.toggle(true);
        editor.update_scale(1.5);
        editor.cursor = Some(mouse);
        editor.click(&scene, None, &cam, shown)?;
        assert_eq!(
            editor.selected.as_ref().unwrap().id,
            scene.id("post").unwrap()
        );
        assert_eq!(editor.selected.as_ref().unwrap().name, "lantern post");
        let boxed =
            screen_bounds(&cam, area(shown), editor.selected.as_ref().unwrap().bounds.unwrap()).unwrap();
        assert!(boxed.holds(mouse));
        editor.update_scale(1.5);
        let panel = editor.picture.as_ref().unwrap();
        assert!(panel
            .rgba
            .chunks_exact(4)
            .any(|p| p[0] > 230 && p[1] > 230 && p[2] > 230));
        for p in [[50., 20.], [50., 190.]] {
            editor.cursor = Some(p);
            editor.click(&scene, None, &cam, shown)?;
            assert_eq!(
                editor.selected.as_ref().unwrap().id,
                scene.id("post").unwrap()
            );
        }
        let restore = scene.apply(Change::Rename {
            id: IdText("post".into()),
            name: "marker".into(),
        })?;
        editor.refresh(&scene, None)?;
        assert_eq!(editor.selected.as_ref().unwrap().name, "marker");
        scene.apply(restore)?;
        editor.refresh(&scene, None)?;
        assert_eq!(editor.selected.as_ref().unwrap().name, "lantern post");
        let restored = scene.apply(Change::SetOff {
            target: Target::Entity(IdText("post".into())),
            off: true,
        })?;
        editor.refresh(&scene, None)?;
        assert!(editor.selected.is_none());
        scene.apply(restored)?;
        editor.cursor = Some(mouse);
        editor.click(&scene, None, &cam, shown)?;
        assert!(editor.selected.is_some());
        editor.cursor = Some([800., 200.]);
        editor.click(&scene, None, &cam, shown)?;
        assert!(editor.selected.is_none(), "clicking sky clears selection");
        Ok(())
    }
}

#[cfg(test)]
mod structural_profile;
