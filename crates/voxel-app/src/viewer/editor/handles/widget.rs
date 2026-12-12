//! Constant-screen-size handles for the docked scene view. The same
//! geometry drives picking and drawing. All projection subtracts the
//! camera in f64, including the ray / rotation-plane intersection.
use super::*;
use crate::viewer::editor::brush::Form;
use glam::{DQuat, Vec2};
use voxel_engine::overlay::{Overlay, OverlayFont, OverlayView};

const AXES: [[u8; 4]; 3] = [
    [255, 111, 105, 255],
    [114, 239, 151, 255],
    [104, 180, 255, 255],
];
const DARK: [u8; 4] = [4, 11, 18, 218];
const ACTIVE: [u8; 4] = [255, 223, 129, 255];
const WHITE: [u8; 4] = [249, 251, 255, 255];
const SIDES: usize = 64;

fn circle(axis: usize, theta: f64) -> DVec3 {
    let (s, c) = theta.sin_cos();
    DVec3::AXES[(axis + 1) % 3] * c + DVec3::AXES[(axis + 2) % 3] * s
}

fn tangent_hit(p: DVec2, a: DVec2, b: DVec2) -> (f64, f64) {
    let v = b - a;
    let t = if v.length_squared() < 1e-10 {
        0.
    } else {
        ((p - a).dot(v) / v.length_squared()).clamp(0., 1.)
    };
    (p.distance_squared(a + t * v), t)
}

struct Widget {
    view: View,
    pivot: DVec3,
    center: DVec2,
    size: f64,
    scale: f64,
    tool: Tool,
}

impl Widget {
    fn new(view: View, pivot: DVec3, scale: f64, tool: Tool) -> Option<Self> {
        let center = view.project(pivot)?;
        let depth = view.components(pivot - view.pos).z;
        let size = 2. * depth * f64::from(view.fov_y * 0.5).tan() * 78. * scale
            / view.rect.h.max(1) as f64;
        if !size.is_finite() || size <= 0. || !view.rect.holds(center.into()) {
            return None;
        }
        Some(Self {
            view,
            pivot,
            center,
            size,
            scale,
            tool,
        })
    }

    fn axis(&self, axis: usize) -> Option<Grip> {
        let direction = DVec3::AXES[axis];
        let at = self.pivot + self.size * direction;
        let pixel = self.view.project(at)?;
        let screen = pixel - self.center;
        if screen.length() < 18. * self.scale || self.view.along(at, direction, pixel).is_none() {
            return None;
        }
        Some(Grip {
            axis,
            at,
            direction,
            screen_direction: screen.normalize(),
            pixel,
            rect: Rect::default(),
            pixels_per_unit: 1.,
        })
    }
    fn scale_end(&self) -> DVec2 {
        self.center + DVec2::new(52., -52.) * self.scale
    }
    fn ring(&self, axis: usize, mut step: impl FnMut(usize, DVec2, DVec2)) {
        let mut prev = None;
        for i in 0..=SIDES {
            let p = self.pivot
                + circle(axis, i as f64 * std::f64::consts::TAU / SIDES as f64) * self.size;
            let next = self.view.project(p);
            if let (Some(a), Some(b)) = (prev, next) {
                step(i - 1, a, b);
            }
            prev = next;
        }
    }
    fn hit(&self, pixel: DVec2) -> Option<Grip> {
        if !self.view.rect.holds(pixel.into()) {
            return None;
        }
        let mut best = None;
        let mut limit = (9. * self.scale).powi(2);
        match self.tool {
            Tool::Move => {
                for i in 0..3 {
                    let Some(grip) = self.axis(i) else { continue };
                    let start = self.center + grip.screen_direction * 12. * self.scale;
                    let (d, _) = tangent_hit(pixel, start, grip.pixel);
                    if d < limit {
                        best = Some(grip);
                        limit = d;
                    }
                }
            }
            Tool::Scale => {
                let end = self.scale_end();
                let direction = (end - self.center).normalize();
                let (d, _) = tangent_hit(pixel, self.center + direction * 9. * self.scale, end);
                if d < limit {
                    best = Some(Grip {
                        axis: 0,
                        at: self.pivot,
                        direction: DVec3::X,
                        screen_direction: direction,
                        pixel: end,
                        rect: Rect::default(),
                        pixels_per_unit: 96. * self.scale,
                    });
                }
            }
            Tool::Rotate => {
                for axis in 0..3 {
                    self.ring(axis, |i, a, b| {
                        let (d, t) = tangent_hit(pixel, a, b);
                        if d >= limit || a.distance_squared(b) < 0.15 {
                            return;
                        }
                        let theta = (i as f64 + t) * std::f64::consts::TAU / SIDES as f64;
                        let at = self.pivot + circle(axis, theta) * self.size;
                        let direction = DVec3::AXES[axis];
                        let tangent = (b - a) * SIDES as f64 / std::f64::consts::TAU;
                        best = Some(Grip {
                            axis,
                            at,
                            direction,
                            screen_direction: tangent.normalize(),
                            pixel: a.lerp(b, t),
                            rect: Rect::default(),
                            pixels_per_unit: tangent.length().max(20. * self.scale),
                        });
                        limit = d;
                    });
                }
            }
        }
        best
    }

    fn draw(&self, list: &mut Overlay, hot: Option<usize>) {
        let offset = DVec2::new(self.view.rect.x as f64, self.view.rect.y as f64);
        let screen = |p: DVec2| (p - offset).as_vec2();
        let center = screen(self.center);
        let s = self.scale as f32;
        let tint = |i: usize| if hot == Some(i) { ACTIVE } else { AXES[i] };
        match self.tool {
            Tool::Move => {
                for i in 0..3 {
                    let Some(g) = self.axis(i) else { continue };
                    let tip = screen(g.pixel);
                    let dir = g.screen_direction.as_vec2();
                    let width = if hot == Some(i) { 3.5 } else { 2.5 };
                    for (pad, ink) in [(2., DARK), (0., tint(i))] {
                        list.line(center, tip - dir * 3. * s, (width + pad) * s, ink);
                        for sign in [-1., 1.] {
                            list.line(
                                tip - dir * s,
                                tip - (dir * 12. + dir.perp() * (5. * sign)) * s,
                                (width + pad) * s,
                                ink,
                            );
                        }
                    }
                    list.line(tip - dir * 8. * s, tip - dir * 4. * s, 5. * s, tint(i));
                }
            }
            Tool::Scale => {
                let end = screen(self.scale_end());
                for (pad, ink) in [(2., DARK), (0., if hot.is_some() { ACTIVE } else { WHITE })] {
                    list.line(center, end, (3. + pad) * s, ink);
                    let size = Vec2::splat((12. + pad) * s);
                    list.rect(end - size * 0.5, size, ink);
                }
            }
            Tool::Rotate => {
                // The highlighted arc wins at crossings.
                for i in (0..3).filter(|i| Some(*i) != hot).chain(hot) {
                    let width = if hot == Some(i) { 3.5 } else { 2. };
                    self.ring(i, |_, a, b| {
                        list.line(screen(a), screen(b), (width + 1.5) * s, DARK);
                        list.line(screen(a), screen(b), width * s, tint(i));
                    });
                }
            }
        }
        for (width, ink) in [(10., DARK), (7., WHITE), (3., DARK)] {
            let size = Vec2::splat(width * s);
            list.rect(center - size * 0.5, size, ink);
        }
    }
}

impl Drag {
    pub(super) fn ring_angle(self, at: [f64; 2], tangent: f64) -> f64 {
        let center = DVec3::from(self.initial.at);
        let axis = self.grip.direction;
        let normal = |pixel| {
            let r = ray(&self.view.camera(), self.view.rect, pixel)?;
            let denom = r.dot(axis);
            if denom.abs() < 0.06 {
                return None;
            }
            let t = (center - self.view.pos).dot(axis) / denom;
            if t < 0.01 {
                return None;
            }
            let v = (self.view.pos - center) + r * t;
            if v.length() < 0.08 * (self.grip.at - center).length() {
                return None;
            }
            v.try_normalize()
        };
        // Select a mapping at mouse down and keep it for the gesture.
        // An almost edge-on ring cannot identify an angle unambiguously.
        // When using its tangent, crossing the plane must not flip modes.
        if (center - self.view.pos).normalize_or_zero().dot(axis).abs() < 0.18 {
            return tangent;
        }
        let Some(from) = normal(self.pressed.into()) else {
            return tangent;
        };
        let Some(to) = normal(at) else {
            return self.amount;
        };
        let angle = axis.dot(from.cross(to)).atan2(from.dot(to));
        angle + std::f64::consts::TAU * ((self.amount - angle) / std::f64::consts::TAU).round()
    }
}

fn wire_sphere(
    list: &mut Overlay,
    view: &OverlayView,
    center: DVec3,
    radius: f64,
    width: f32,
    ink: [u8; 4],
) {
    for axis in 0..3 {
        let mut prev = center + circle(axis, 0.) * radius;
        for i in 1..=SIDES {
            let p = center + circle(axis, i as f64 * std::f64::consts::TAU / SIDES as f64) * radius;
            list.world_line(view, prev, p, width, ink);
            prev = p;
        }
    }
}

fn wire_box(list: &mut Overlay, view: &OverlayView, b: Bounds, s: f32, ink: [u8; 4], solid: bool) {
    let low = DVec3::from(b.lo);
    let high = DVec3::from(b.hi);
    let mut dark = DARK;
    dark[3] = if solid { 160 } else { 96 };
    list.world_box(view, low, high, 2.5 * s, dark);
    if solid {
        list.world_box(view, low, high, 1.45 * s, ink);
    } else {
        let mut fade = ink;
        fade[3] = 105;
        list.world_box(view, low, high, s, fade);
        for corner in 0..8 {
            let p = DVec3::from_array([0, 1, 2].map(|a| {
                if corner & (1 << a) == 0 {
                    low[a]
                } else {
                    high[a]
                }
            }));
            for a in 0..3 {
                let delta = if corner & (1 << a) == 0 {
                    high[a] - p[a]
                } else {
                    low[a] - p[a]
                };
                list.world_line(view, p, p + 0.09 * delta * DVec3::AXES[a], 1.8 * s, ink);
            }
        }
    }
}

fn group_box(
    list: &mut Overlay,
    view: &OverlayView,
    b: Bounds,
    t: voxel_scene::SelectionTransform,
    width: f32,
    ink: [u8; 4],
) {
    let points: [DVec3; 8] = std::array::from_fn(|i| {
        let p =
            DVec3::from_array([0, 1, 2].map(|j| if i & (1 << j) == 0 { b.lo[j] } else { b.hi[j] }));
        t.pivot + t.rotation * ((p - t.pivot) * t.scale) + t.translation
    });
    for (i, &p) in points.iter().enumerate() {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                list.world_line(view, p, points[i | bit], width, ink);
            }
        }
    }
}

fn frustum(
    list: &mut Overlay,
    view: &OverlayView,
    pose: WorldTransform,
    fov: f32,
    aspect: f64,
    scale: f32,
) {
    // A camera in the scene looks down its local +X axis.
    let origin = DVec3::from(pose.at);
    let q: DQuat = pose.rot.as_dquat().normalize();
    let distance = 1.5;
    let height = distance * f64::from(fov * 0.5).to_radians().tan();
    let ink = [139, 210, 255, 220];
    let corners = [(-1., -1.), (-1., 1.), (1., 1.), (1., -1.)]
        .map(|(x, y)| origin + q * DVec3::new(distance, y * height, x * aspect * height));
    for i in 0..4 {
        list.world_line(view, origin, corners[i], scale, ink);
        list.world_line(view, corners[i], corners[(i + 1) % 4], 1.5 * scale, ink);
    }
}

impl Editor {
    // Only the docked viewport uses the new projection. The compact runtime
    // inspector retains its occlusion-tested handles.
    pub(in crate::viewer) fn guides_enabled(&self) -> bool {
        self.docked()
            && self.active
            && self.graphics.is_none()
            && self.browser.is_none()
            && (self.palette.is_none() || self.dock_placing())
    }

    fn widget(&self, scene: &Scene, view: View) -> Option<Widget> {
        let s = self.selected.as_ref()?;
        if self.group.multiple() {
            let at = self
                .drag
                .map(|d| DVec3::from(d.pose().at))
                .or_else(|| self.focus_point())?;
            return Widget::new(view, at, self.picture.as_ref()?.scale, self.tool());
        }
        let stage = scene.stage();
        let row = scene.row_of(s.id)?;
        if !stage.in_use(row) || self.studio_preview() == Some(s.id) {
            return None;
        }
        let rec = &stage.entities()[row];
        if rec.parts.get("Transform").is_none()
            && rec.parts.get("Placed").is_none()
            && rec.parts.get("Light").is_none()
            && rec.parts.get("View").is_none()
            && rec.parts.get("Emitter").is_none()
            && rec.from.is_none()
        {
            return None;
        }
        let pose = self.drag.map(|d| d.pose()).unwrap_or(s.transform);
        Widget::new(
            view,
            pose.at.into(),
            self.picture.as_ref()?.scale,
            self.tool(),
        )
    }

    pub(super) fn widget_grip(
        &self,
        scene: &Scene,
        camera: &Camera,
        rect: Rect,
        pos: [f64; 2],
    ) -> Option<Grip> {
        self.widget(scene, View::new(camera, rect))?.hit(pos.into())
    }

    pub(in crate::viewer) fn draw_guides(
        &self,
        scene: &Scene,
        camera: &Camera,
        shown: vk::Rect2D,
        list: &mut Overlay,
        font: &mut OverlayFont,
    ) {
        let rect = area(shown);
        if rect.w == 0 || rect.h == 0 {
            return;
        }
        let scale = self.picture.as_ref().map_or(1., |p| p.scale) as f32;
        let view = View::new(camera, rect);
        let overlay = OverlayView::new(camera, [rect.w, rect.h]);
        if self.draw_patrol(&overlay,list,font,scale){ return; }
        let label = |list: &mut Overlay, font: &mut OverlayFont, text: &str| {
            let Some(p) = self.cursor.filter(|p| rect.holds(*p)) else {
                return;
            };
            let px = (17. * scale).round().max(1.) as u16;
            let size = Vec2::new(font.width(px, text), px as f32) + Vec2::new(16., 8.) * scale;
            let mouse = Vec2::new(p[0] as f32 - rect.x as f32, p[1] as f32 - rect.y as f32);
            let edge = Vec2::new(rect.w as f32, rect.h as f32) - size - Vec2::splat(5. * scale);
            let start = (mouse + Vec2::new(19., 22.) * scale)
                .min(edge)
                .max(Vec2::ZERO)
                .round();
            list.rect(start, size, DARK);
            font.text(list, start + Vec2::new(8., 4.) * scale, px, text, WHITE);
        };
        if let Some(b) = &self.brush {
            if let Some(bounds) = b.bounds() {
                let [r, g, l] = b.color();
                let ink = [r, g, l, 255];
                let units = DVec3::from(bounds.hi) - DVec3::from(bounds.lo);
                let center = DVec3::from(bounds.lo) + 0.5 * units;
                let (form, _, _, sample) = b.settings();
                if form == Form::Ball && !sample {
                    wire_sphere(list, &overlay, center, units.x * 0.5, 3. * scale, DARK);
                    wire_sphere(list, &overlay, center, units.x * 0.5, 1.5 * scale, ink);
                } else {
                    wire_box(list, &overlay, bounds, scale, ink, true);
                }
                // Retain a visible aiming mark even for a single subpixel voxel.
                if let Some(p) = view.project(center) {
                    let p = Vec2::new(p.x as f32 - rect.x as f32, p.y as f32 - rect.y as f32);
                    for n in [Vec2::X, Vec2::Y] {
                        list.line(p - n * 4. * scale, p + n * 4. * scale, scale, ink);
                    }
                }
                if self.drawing_slab() {
                    let [x, y, z] = (units / scene.frame().voxel_m)
                        .round()
                        .as_i64vec3()
                        .to_array();
                    label(list, font, &format!("{x} × {y} × {z} vox"));
                }
            }
            return;
        }
        if let Some(palette) = &self.palette {
            if let Some((b, t)) = palette.oriented_box(scene.frame().voxel_m) {
                group_box(list, &overlay, b, t, scale * 2.5, [10,25,29,150]);
                group_box(list, &overlay, b, t, scale * 1.25, [103,245,209,242]);
            }
            return;
        }
        if let (Some(g), Some(end)) = (&self.marquee, self.cursor) {
            if let Some((a, b, mode)) = g.region(end) {
                let a = DVec2::from(a).as_vec2();
                let b = DVec2::from(b).as_vec2();
                let (ink, caption) = match mode {
                    voxel_scene::spatial::Selection::Contained => ([110, 195, 255, 255], "inside"),
                    voxel_scene::spatial::Selection::Intersects => {
                        ([116, 249, 199, 255], "crossing")
                    }
                };
                let min = a.min(b);
                let size = a.max(b) - min;
                list.rect(min, size, [ink[0], ink[1], ink[2], 34]);
                for p in [min, min + size] {
                    list.line(p, min + Vec2::X * size.x, scale * 1.5, ink);
                    list.line(p, min + Vec2::Y * size.y, scale * 1.5, ink);
                }
                label(list, font, caption);
                return;
            }
        }
        let Some(selected) = &self.selected else {
            return;
        };
        let pose = self.drag.map(|d| d.pose()).unwrap_or(selected.transform);
        let pivot = DVec3::from(pose.at);
        if let Some(b) = self.group.bounds {
            let t = self.drag.map(|d| d.group_transform()).unwrap_or_default();
            for &(id, item) in &self.group.outlines {
                let ink = if selected.id == id {
                    ACTIVE
                } else {
                    [120, 255, 208, 198]
                };
                group_box(list, &overlay, item, t, 1.15 * scale, ink);
            }
            group_box(list, &overlay, b, t, 1.7 * scale, ACTIVE);
        } else {
            let bounds = self
                .drag
                .and_then(|d| d.bounds(d.initial_bounds))
                .or(selected.bounds);
            if let Some(bounds) = bounds.filter(|b| b.hi != b.lo) {
                wire_box(list, &overlay, bounds, scale, ACTIVE, false);
            }
            if let Some(light) = scene.typed::<voxel_scene::effects::Light>(selected.id) {
                wire_sphere(
                    list,
                    &overlay,
                    pivot,
                    light.radius_m as f64,
                    scale,
                    [255, 210, 114, 160],
                );
            }
            if self.studio_preview() != Some(selected.id) {
                if let Some(cam) = scene.typed::<voxel_scene::kinds::View>(selected.id) {
                    frustum(
                        list,
                        &overlay,
                        pose,
                        cam.fov_deg,
                        rect.w as f64 / rect.h as f64,
                        scale,
                    );
                }
            }
        }
        if let Some(widget) = self.widget(scene, view) {
            let active = self
                .drag
                .map(|d| d.grip.axis)
                .or_else(|| widget.hit(self.cursor?.into()).map(|g| g.axis));
            widget.draw(list, active);
        }
        if let Some(drag) = self.drag {
            let a = drag.grip.axis;
            let axis = ["X", "Y", "Z"][a];
            let text = match drag.tool {
                Tool::Move => format!("{axis}  {:+.4} m", drag.delta[a]),
                Tool::Rotate => format!("{axis}  {:+.1}°", drag.amount.to_degrees()),
                Tool::Scale => format!("scale  {:.3}", pose.scale),
            };
            label(list, font, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::Path,
        time::{Duration, Instant},
    };
    use voxel_scene::{Overrides, Project, Registry};
    use winit::keyboard::{KeyCode, ModifiersState};

    fn camera(pivot: DVec3, distance: f64) -> Camera {
        let mut camera = Camera {
            pos: pivot,
            yaw: 0.61,
            pitch: -0.49,
            fov_y: 1.1,
        };
        camera.pos -= camera.basis().z_axis.as_dvec3() * distance;
        camera
    }

    #[test]
    fn constant_screen_size_and_oblique_handle_hits_two_thousand_km_out() {
        for sign in [-1., 1.] {
            for (height, dpi) in [(559, 0.75), (1252, 1.25), (2100, 2.)] {
                let pivot = DVec3::new(sign * 2_000_000.125, 25.375, -sign * 1_997_000.25);
                let rect = Rect {
                    x: 257,
                    y: 87,
                    w: height * 3 / 2,
                    h: height,
                };
                let mut reference = None;
                for distance in [0.625, 16., 16384.] {
                    let view = View::new(&camera(pivot, distance), rect);
                    let mut widget = Widget::new(view, pivot, dpi, Tool::Move).unwrap();
                    let point = widget.axis(0).unwrap().pixel;
                    if let Some(first) = reference {
                        assert!(point.abs_diff_eq(first, 0.001));
                    }
                    reference = Some(point);
                    assert!(widget.hit(widget.center).is_none());
                    assert!(widget.hit(DVec2::new(230., 88.)).is_none());
                    for axis in 0..3 {
                        let g = widget.axis(axis).unwrap();
                        let selected = widget.hit(widget.center.lerp(g.pixel, 0.67)).unwrap();
                        assert_eq!(selected.axis, axis);
                        let delta = distance / 64.;
                        let target = view.project(g.at + g.direction * delta).unwrap();
                        let actual = view.along(g.at, g.direction, target).unwrap();
                        assert!((actual - delta).abs() < distance * 1e-6);
                    }
                    widget.tool = Tool::Scale;
                    assert!(widget.hit(widget.scale_end()).is_some());
                    widget.tool = Tool::Rotate;
                    for axis in 0..3 {
                        let mut count = 0;
                        widget.ring(axis, |_, a, b| {
                            if widget.hit(a.lerp(b, 0.5)).is_some_and(|g| g.axis == axis) {
                                count += 1;
                            }
                        });
                        assert!(count >= SIDES - 2);
                    }
                }
            }
        }
    }

    fn sync(e: &mut Editor, s: &mut Scene) -> Result<()> {
        let start = Instant::now();
        loop {
            e.sync_drag_preview(s)?;
            if !e.needs_pose_poll() {
                return Ok(());
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
    }

    #[test]
    fn preview_moves_only_the_wires_then_edits_disjoint_branches_once() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let mut scene = Scene::read(
            &project.scene("waystation"),
            &Registry::core(),
            &Overrides::default(),
        )?;
        let mut e = Editor::default();
        e.toggle(true);
        e.mount(&scene, None)?;
        let shown = vk::Rect2D {
            offset: vk::Offset2D { x: 220, y: 50 },
            extent: vk::Extent2D {
                width: 1280,
                height: 780,
            },
        };
        let ids: Vec<_> = ["first", "first/lamp/light", "second"]
            .map(|name| scene.id(name).unwrap())
            .into();
        e.select_ids(&scene, None, ids.clone())?;
        let positions = |s: &Scene| {
            ids.iter()
                .map(|&id| DVec3::from(s.stage().placed(s.row_of(id).unwrap()).at))
                .collect::<Vec<_>>()
        };
        let original = positions(&scene);
        let pivot = e.focus_point().unwrap();
        let cam = camera(pivot, 17.);
        let view = View::new(&cam, area(shown));
        for tool in [Tool::Move, Tool::Rotate, Tool::Scale] {
            e.set_tool(tool);
            e.update_scale(1.);
            let widget = e.widget(&scene, view).unwrap();
            let ring = |a| view.project(pivot + circle(1, a) * widget.size).unwrap();
            let (down, to) = match tool {
                Tool::Move => {
                    let g = widget.axis(1).unwrap();
                    (g.pixel, view.project(g.at + g.direction * 1.5).unwrap())
                }
                Tool::Rotate => (ring(0.55), ring(1.03)),
                Tool::Scale => (
                    widget.scale_end(),
                    widget.center + (widget.scale_end() - widget.center) * 2.,
                ),
            };
            for cancel in [true, false] {
                let dirty = scene.has_unsaved_changes();
                e.update_scale(1.);
                e.move_pointer(down.into());
                assert!(e.start_drag(&scene, None, &cam, shown, down.into())?);
                e.pointer_with_snap(to.into(), true);
                let delta = e.drag.unwrap().group_transform();
                assert!(!e.sync_drag_preview(&mut scene)?);
                assert_eq!(positions(&scene), original);
                if cancel {
                    assert!(e.cancel_drag());
                    assert!(!e.release_drag(&mut scene)?);
                    assert_eq!(scene.has_unsaved_changes(), dirty);
                } else {
                    assert!(e.release_drag(&mut scene)?);
                    let moved = positions(&scene);
                    assert_ne!(moved, original);
                    for (&after, &before) in moved.iter().zip(&original) {
                        let expected = pivot
                            + delta.rotation * ((before - pivot) * delta.scale)
                            + delta.translation;
                        assert!(
                            after.abs_diff_eq(expected, 1e-5),
                            "{expected:?} vs {after:?}"
                        );
                    }
                    e.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
                    assert_eq!(e.selection_ids(), ids);
                    assert_eq!(positions(&scene), original);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn snapped_3d_drags_of_linked_branches_and_lights_cancel_or_commit_one_undo() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let mut scene = Scene::read(
            &project.scene("waystation"),
            &Registry::core(),
            &Overrides::default(),
        )?;
        let mut e = Editor::default();
        e.toggle(true);
        e.mount(&scene, None)?;
        let shown = vk::Rect2D {
            offset: vk::Offset2D { x: 220, y: 50 },
            extent: vk::Extent2D {
                width: 1280,
                height: 780,
            },
        };
        let placed =
            |scene: &Scene, name: &str| scene.stage().placed(scene.stage().row(name).unwrap());
        let entrance = placed(&scene, "first/lamp/light");
        for (name, tool) in [
            ("first/lamp/light", Tool::Move),
            ("first", Tool::Rotate),
            ("first", Tool::Scale),
        ] {
            let old = placed(&scene, name);
            let pivot = DVec3::from(old.at);
            let cam = camera(pivot, 7.);
            let view = View::new(&cam, area(shown));
            let row = scene.stage().row(name).unwrap();
            e.select_row(&scene, None, row)?;
            e.set_tool(tool);
            for cancel in [true, false] {
                e.update_scale(1.25);
                let widget = e.widget(&scene, view).unwrap();
                let ring = |angle| {
                    view.project(pivot + circle(1, angle) * widget.size)
                        .unwrap()
                };
                let (down, to) = match tool {
                    Tool::Move => {
                        let g = widget.axis(1).unwrap();
                        let target = view.project(g.at + g.direction * 0.28).unwrap();
                        (g.pixel, target)
                    }
                    Tool::Rotate => (ring(0.55), ring(1.03)),
                    Tool::Scale => {
                        let end = widget.scale_end();
                        (
                            end,
                            end + (end - widget.center).normalize()
                                * (96. * widget.scale * 1.47f64.log2()),
                        )
                    }
                };
                e.move_pointer(down.into());
                assert!(e.start_drag(&scene, None, &cam, shown, down.into())?);
                e.pointer_with_snap(to.into(), true);
                let drag = e.drag.unwrap();
                match tool {
                    Tool::Move => assert_eq!(drag.delta, DVec3::Y * 0.25),
                    Tool::Rotate => {
                        assert_eq!(drag.grip.axis, 1);
                        assert!((drag.amount.to_degrees() - 30.).abs() < 1e-6);
                        // Travel past the -pi/pi boundary without reversing.
                        for n in 1..=8 {
                            e.move_pointer(ring(0.55 + 0.5 * f64::from(n)).into());
                            assert!((e.drag.unwrap().amount - 0.5 * f64::from(n)).abs() < 1e-5);
                        }
                        for n in (1..8).rev() {
                            e.move_pointer(ring(0.55 + 0.5 * f64::from(n)).into());
                        }
                        e.pointer_with_snap(to.into(), true);
                    }
                    Tool::Scale => assert!((drag.pose().scale - 1.5).abs() < 1e-5),
                }
                sync(&mut e, &mut scene)?;
                let moved = placed(&scene, name);
                assert_ne!(old, moved);
                assert_ne!(entrance, placed(&scene, "first/lamp/light"));
                if cancel {
                    assert!(e.cancel_drag());
                    sync(&mut e, &mut scene)?;
                } else {
                    assert!(e.release_drag(&mut scene)?);
                    assert_eq!(placed(&scene, name), moved);
                    e.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?;
                }
                assert_eq!(old, placed(&scene, name));
                assert_eq!(entrance, placed(&scene, "first/lamp/light"));
            }
        }
        Ok(())
    }
}
