//! Picking, preview and release for the viewport transform controls.
mod widget;
use super::{area, ray, Camera, Editor, Live, Rect, Scene};
use anyhow::{anyhow, Result};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use ash::vk;
use glam::{DVec2, DVec3, Quat, Vec3};
use voxel_engine::source::PrefabGrid;
use voxel_scene::{Bounds, Id, WorldTransform};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tool {
    #[default]
    Move,
    Rotate,
    Scale,
}

pub(super) const COLORS: [[u8; 3]; 3] = [[255, 146, 126], [138, 219, 152], [129, 189, 255]];
pub(super) fn tile_size(scale: f64) -> u32 {
    (18. * scale).round().max(1.) as u32
}

#[derive(Clone, Copy, PartialEq)]
struct View {
    pos: DVec3,
    yaw: f32,
    pitch: f32,
    fov_y: f32,
    rect: Rect,
}

impl View {
    fn new(cam: &Camera, rect: Rect) -> Self {
        Self {
            pos: cam.pos,
            yaw: cam.yaw,
            pitch: cam.pitch,
            fov_y: cam.fov_y,
            rect,
        }
    }
    fn camera(self) -> Camera {
        Camera {
            pos: self.pos,
            yaw: self.yaw,
            pitch: self.pitch,
            fov_y: self.fov_y,
        }
    }
    fn components(self, v: DVec3) -> DVec3 {
        let basis = self.camera().basis();
        DVec3::new(
            v.dot(basis.x_axis.as_dvec3()),
            v.dot(basis.y_axis.as_dvec3()),
            v.dot(basis.z_axis.as_dvec3()),
        )
    }
    fn project(self, world: DVec3) -> Option<DVec2> {
        let p = self.components(world - self.pos);
        if p.z < 0.01 {
            return None;
        }
        let r = self.rect;
        let center = DVec2::new(r.x as f64 + r.w as f64 * 0.5, r.y as f64 + r.h as f64 * 0.5);
        let focal = r.h as f64 / (2. * (f64::from(self.fov_y) * 0.5).tan());
        Some(center + DVec2::new(p.x, -p.y) * (focal / p.z))
    }
    /// Parameter on the world line at a pixel on its projected line. The
    /// denominator approaches zero for an axis pointing directly at the eye.
    fn along(self, origin: DVec3, axis: DVec3, pixel: DVec2) -> Option<f64> {
        let sight = ray(&self.camera(), self.rect, pixel.to_array())?;
        let cos = axis.dot(sight);
        let denom = 1. - cos * cos;
        let from_eye = origin - self.pos;
        if denom < 0.01 {
            return None;
        }
        let t = (cos * sight.dot(from_eye) - axis.dot(from_eye)) / denom;
        ((from_eye + axis * t).dot(sight) > 0.01 && t.is_finite()).then_some(t)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Grip {
    pub axis: usize,
    at: DVec3,
    direction: DVec3,
    pub(super) screen_direction: DVec2,
    pixel: DVec2,
    pub rect: Rect,
    pixels_per_unit: f64,
}

fn tile(pixel: DVec2, size: u32, view: Rect, panel: Rect) -> Option<Rect> {
    let r = Rect {
        x: (pixel.x - size as f64 * 0.5).round() as i32,
        y: (pixel.y - size as f64 * 0.5).round() as i32,
        w: size,
        h: size,
    };
    let (x, y) = r.end();
    let (right, bottom) = view.end();
    (r.x >= view.x && r.y >= view.y && x <= right && y <= bottom && !r.overlaps(panel)).then_some(r)
}

impl Grip {
    fn for_axis(axis: usize, bounds: Bounds, view: View, panel: Rect, scale: f64) -> Option<Self> {
        let center = (DVec3::from(bounds.lo) + DVec3::from(bounds.hi)) * 0.5;
        // Use the face facing the camera, so the selected solid does not cover its own grip.
        let sign = if view.pos[axis] < center[axis] {
            -1.
        } else {
            1.
        };
        let direction = DVec3::AXES[axis] * sign;
        let face = center + direction * ((bounds.hi[axis] - bounds.lo[axis]) * 0.5);
        let p = view.components(face - view.pos);
        let d = view.components(direction);
        let face_pixel = view.project(face)?;
        let tangent = DVec2::new(d.x - p.x / p.z * d.z, -d.y + p.y / p.z * d.z);
        if tangent.length_squared() < 0.04 {
            return None;
        }
        let screen_direction = tangent.normalize();
        let pixel = face_pixel + screen_direction * (27. * scale);
        let t = view.along(face, direction, pixel)?;
        if t <= 0. {
            return None;
        }
        let at = face + direction * t;
        let rect = tile(pixel, tile_size(scale), view.rect, panel)?;
        Some(Self {
            pixels_per_unit: 1.,
            axis,
            at,
            direction,
            screen_direction,
            pixel,
            rect,
        })
    }

    // Put the rotation grip on a world-space circle about the authored pivot.
    // Prefer a position whose positive rotation projects to a long, unambiguous tangent.
    fn rotation(
        axis: usize,
        pivot: DVec3,
        bounds: Bounds,
        view: View,
        panel: Rect,
        scale: f64,
        taken: &[Option<Grip>; 3],
        scene: &Scene,
        live: Option<&Live>,
    ) -> Result<Option<Self>> {
        let direction = DVec3::AXES[axis];
        let u = DVec3::AXES[(axis + 1) % 3];
        let v = direction.cross(u);
        let depth = view.components(pivot - view.pos).z;
        if depth <= 0.01 {
            return Ok(None);
        }
        let world_per_pixel =
            2. * depth * f64::from(view.fov_y * 0.5).tan() / f64::from(view.rect.h);
        let half = (DVec3::from(bounds.lo) - pivot)
            .abs()
            .max((DVec3::from(bounds.hi) - pivot).abs());
        let radius = half.dot(u).hypot(half.dot(v)) + world_per_pixel * 25. * scale;
        let mut candidates = Vec::with_capacity(12);
        for i in 0..12 {
            let theta = (i as f64) * std::f64::consts::TAU / 12.;
            let radial = radius * (u * theta.cos() + v * theta.sin());
            let at = pivot + radial;
            let Some(pixel) = view.project(at) else {
                continue;
            };
            let Some(rect) = tile(pixel, tile_size(scale), view.rect, panel) else {
                continue;
            };
            if taken.iter().flatten().any(|g| g.rect.overlaps(rect)) {
                continue;
            }
            let tangent = direction.cross(radial);
            let Some(a) = view.project(at - 0.001 * tangent) else {
                continue;
            };
            let Some(b) = view.project(at + 0.001 * tangent) else {
                continue;
            };
            let derivative = (b - a) * 500.;
            let pixels_per_unit = derivative.length();
            if pixels_per_unit < 8. * scale {
                continue;
            }
            candidates.push(Self {
                axis,
                at,
                direction,
                pixel,
                screen_direction: derivative / pixels_per_unit,
                rect,
                pixels_per_unit,
            });
        }
        candidates.sort_by(|a, b| b.pixels_per_unit.total_cmp(&a.pixels_per_unit));
        for grip in candidates {
            if grip.visible(scene, live, view.pos)? {
                return Ok(Some(grip));
            }
        }
        Ok(None)
    }

    fn scale(bounds: Bounds, view: View, panel: Rect, scale: f64) -> Option<Self> {
        let rect = super::screen_bounds(&view.camera(), view.rect, bounds)?;
        let pixel = DVec2::new(
            f64::from(rect.x) + f64::from(rect.w) + 17. * scale,
            f64::from(rect.y) - 17. * scale,
        );
        let rect = tile(pixel, tile_size(scale), view.rect, panel)?;
        let direction = ray(&view.camera(), view.rect, pixel.into())?;
        let center = (DVec3::from(bounds.lo) + DVec3::from(bounds.hi)) * 0.5;
        let forward = view.camera().basis().z_axis.as_dvec3();
        let at = view.pos + direction * ((center - view.pos).dot(forward) / direction.dot(forward));
        Some(Self {
            axis: 0,
            at,
            direction,
            pixel,
            screen_direction: DVec2::new(1., -1.).normalize(),
            rect,
            pixels_per_unit: 96. * scale,
        })
    }

    fn visible(self, scene: &Scene, live: Option<&Live>, eye: DVec3) -> Result<bool> {
        let offset = self.at - eye;
        let reach = offset.length();
        if !(reach > 0. && reach <= super::SELECT_M) {
            return Ok(false);
        }
        let dir = offset / reach;
        // A grip exactly on a supporting floor is visible up to that point.
        let reach = (reach - 1e-6).max(0.);
        if let Some(live) = live {
            if live.pick_editor_body(eye, dir, reach).is_some()
                || live.animation.pick(eye, dir, reach)?.is_some() {
                return Ok(false);
            }
        }
        Ok(scene
            .pick_world(eye.to_array(), dir.to_array(), reach)?
            .is_none())
    }
}

#[derive(Clone, Copy, PartialEq)]
struct LayoutKey {
    id: Id,
    bounds: Bounds,
    view: View,
    panel: Rect,
    scale: f64,
    voxels: u64,
    snapshot: usize,
    tool: Tool,
    pivot: DVec3,
}

#[derive(Default)]
pub(super) struct Handles {
    key: Option<LayoutKey>,
    pub grips: [Option<Grip>; 3],
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    view: View,
    grip: Grip,
    pressed: DVec2,
    id: Id,
    pub delta: DVec3,
    tool: Tool,
    amount: f64,
    initial: WorldTransform,
    pub(super) initial_bounds: Bounds,
    source: Option<PrefabGrid>,
    voxel_m: f64,
}

pub(super) struct PosePreview {
    pub(super) before: voxel_scene::change::TransformPreview,
    pose: WorldTransform,
}

pub(super) struct PendingPose {
    serial: u64,
    pose: WorldTransform,
    result: Receiver<Result<voxel_scene::PreparedModelPose>>,
}

impl Drag {
    fn group_transform(self) -> voxel_scene::SelectionTransform {
        let mut transform = voxel_scene::SelectionTransform {
            pivot: self.initial.at.into(), ..Default::default()
        };
        match self.tool {
            Tool::Move => transform.translation = self.delta,
            Tool::Rotate => transform.rotation = glam::DQuat::from_axis_angle(DVec3::AXES[self.grip.axis], self.amount),
            Tool::Scale => transform.scale = self.amount.exp2(),
        }
        transform
    }

    pub(super) fn pose(self) -> WorldTransform {
        let mut pose = self.initial;
        match self.tool {
            Tool::Move => pose.at = (DVec3::from(pose.at) + self.delta).into(),
            Tool::Rotate => {
                pose.rot = (Quat::from_axis_angle(Vec3::AXES[self.grip.axis], self.amount as f32)
                    * pose.rot)
                    .normalize()
            }
            Tool::Scale => pose.scale *= self.amount.exp2() as f32,
        }
        pose
    }
    pub(super) fn bounds(self, old: Bounds) -> Option<Bounds> {
        if self.tool == Tool::Move {
            return Some(Bounds {
                lo: (DVec3::from(old.lo) + self.delta).into(),
                hi: (DVec3::from(old.hi) + self.delta).into(),
            });
        }
        let pose = self.pose();
        let anchor = DVec3::from(pose.at) / self.voxel_m;
        let phase = anchor.to_array().map(|a| a.rem_euclid(1.) % 1.);
        let grid = self.source?.transformed(pose.rot, pose.scale, phase).ok()?;
        let lo = (anchor - DVec3::from(grid.pivot) + DVec3::splat(0.5)).floor();
        Some(Bounds {
            lo: (lo * self.voxel_m).into(),
            hi: ((lo + DVec3::from(grid.size.map(f64::from))) * self.voxel_m).into(),
        })
    }
}

impl Editor {
    pub(super) fn set_tool(&mut self, tool: Tool) {
        if self.drag.is_none() && (self.docked() || self.selected.as_ref().is_some_and(|s| s.placed())) {
            self.tool = tool;
            self.invalidate_handles();
            self.status(None);
        }
    }
    pub(super) fn tool(&self) -> Tool {
        if self.docked() || self.selected.as_ref().is_some_and(|s| s.placed()) {
            self.tool
        } else {
            Tool::Move
        }
    }

    pub fn invalidate_handles(&mut self) {
        self.handles.key = None;
        if let Some(brush) = &mut self.brush { brush.invalidate(); }
        if let Some(palette) = &mut self.palette {
            palette.clear_query();
        }
    }

    pub fn update_handles(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        cam: &Camera,
        shown: vk::Rect2D,
    ) -> Result<()> {
        if self.docked() || self.drag.is_some() || self.palette.is_some() || self.browser.is_some() || self.brush.is_some() {
            return Ok(());
        }
        let (Some(selected), Some(panel)) = (&self.selected, &self.picture) else {
            self.handles = Handles::default();
            return Ok(());
        };
        let Some(bounds) = selected.bounds else {
            self.handles = Handles::default();
            return Ok(());
        };
        let view = View::new(cam, area(shown));
        let key = LayoutKey {
            id: selected.id,
            bounds,
            view,
            scale: panel.scale,
            panel: panel.rect(view.rect),
            voxels: scene.voxels()?.revision(),
            snapshot: live.map_or(0, Live::editor_snapshot_id),
            tool: self.tool(),
            pivot: selected.transform.at.into(),
        };
        if self.handles.key == Some(key) {
            return Ok(());
        }
        let mut grips: [Option<Grip>; 3] = [None; 3];
        for axis in 0..3 {
            let candidate = match key.tool {
                Tool::Move => Grip::for_axis(axis, key.bounds, view, key.panel, key.scale),
                Tool::Rotate => {
                    grips[axis] = Grip::rotation(
                        axis, key.pivot, key.bounds, view, key.panel, key.scale, &grips, scene,
                        live,
                    )?;
                    continue;
                }
                Tool::Scale if axis == 0 => Grip::scale(key.bounds, view, key.panel, key.scale),
                Tool::Scale => None,
            };
            if let Some(grip) = candidate {
                if !grips.iter().flatten().any(|g| g.rect.overlaps(grip.rect))
                    && grip.visible(scene, live, view.pos)?
                {
                    grips[axis] = Some(grip);
                }
            }
        }
        if key.tool != Tool::Move {
            // The tile contains the gesture direction, which depends on the camera and pivot.
            self.revision = self.revision.wrapping_add(1);
        }
        self.handles = Handles {
            key: Some(key),
            grips,
        };
        Ok(())
    }

    pub(super) fn start_drag(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        cam: &Camera,
        shown: vk::Rect2D,
        pos: [f64; 2],
    ) -> Result<bool> {
        self.update_handles(scene, live, cam, shown)?;
        let docked = self.docked();
        let grip = if docked {
            self.widget_grip(scene, cam, area(shown), pos)
        } else {
            self.handles.grips.iter().flatten().find(|g| g.rect.holds(pos)).copied()
        };
        let Some(grip) = grip else { return Ok(false) };
        // Recheck the world at press time even if the display/layout was cached.
        if !docked && !grip.visible(scene, live, cam.pos)? {
            self.invalidate_handles();
            return Ok(false);
        }
        let Some(id) = self.selected_id() else {
            return Ok(false);
        };
        let selection = self.selected.as_ref().unwrap();
        let initial_bounds = self.group.bounds.or(selection.bounds).unwrap_or(Bounds { lo: selection.transform.at, hi: selection.transform.at });
        let initial = if self.group.multiple() {
            WorldTransform { at: self.focus_point().unwrap().into(), ..Default::default() }
        } else {
            selection.transform
        };
        self.drag_serial = self.drag_serial.wrapping_add(1);
        self.drag = Some(Drag {
            view: View::new(cam, area(shown)),
            grip,
            pressed: DVec2::from(pos),
            id,
            delta: DVec3::ZERO,
            tool: self.tool(),
            initial,
            initial_bounds,
            source: if self.group.multiple() || self.tool() == Tool::Move {
                None
            } else {
                scene.placed_model_grid(id)?
            },
            voxel_m: scene.frame().voxel_m,
            amount: 0.,
        });
        self.status(None);
        Ok(true)
    }

    pub fn move_pointer(&mut self, pos: [f64; 2]) {
        self.pointer_with_snap(pos, false);
    }
    pub fn pointer_with_snap(&mut self, pos: [f64; 2], snap: bool) {
        if self.releasing_drag { return; }
        let docked = self.docked();
        self.cursor = Some(pos);
        if let Some(b) = &mut self.brush { b.move_slab(pos); }
        let Some(drag) = &mut self.drag else {
            return;
        };
        if !drag.view.rect.holds(pos) {
            self.cancel_drag();
            return;
        }
        let grip = drag.grip;
        // Orthogonal screen motion has no effect. Invert perspective at the
        // resulting pixel rather than extrapolating metres from a pixel scale.
        let along = (DVec2::from(pos) - drag.pressed).dot(grip.screen_direction);
        if drag.tool != Tool::Move {
            let amount = if along.abs() < 0.5 {
                0.
            } else {
                along / grip.pixels_per_unit
            };
            let amount = if docked && drag.tool == Tool::Rotate {
                drag.ring_angle(pos, amount)
            } else { amount };
            let amount = if snap && docked {
                if drag.tool == Tool::Rotate { (amount / (std::f64::consts::PI / 12.)).round() * (std::f64::consts::PI / 12.) }
                else { ((amount.exp2()*10.).round().max(1.)/10.).log2() }
            } else { amount };
            if drag.amount != amount {
                drag.amount = amount;
                self.picture = None;
            }
            return;
        }
        let pixel = grip.pixel + grip.screen_direction * along;
        let distance = if along.abs() < 0.5 {
            0.
        } else {
            let Some(t) = drag.view.along(grip.at, grip.direction, pixel) else {
                self.cancel_drag();
                return;
            };
            t
        };
        let distance = if docked && snap { (distance / drag.voxel_m).round() * drag.voxel_m } else { distance };
        let delta = grip.direction * distance;
        if drag.delta != delta {
            drag.delta = delta;
            self.picture = None;
        }
    }

    pub fn cancel_drag(&mut self) -> bool {
        self.releasing_drag = false;
        if self.marquee.take().is_some() || self.cancel_row_drag() || self.cancel_asset_drag() { return true; }
        if self.brush.as_mut().is_some_and(|b| b.cancel_slab()) {
            self.status(None);
            return true;
        }
        if self.drag.take().is_none() {
            return false;
        }
        self.picture = None;
        true
    }

    /// Apply at most one pointer pose per draw, through the same live scene
    /// that feeds the near/far streamers, children, emitters and picker.
    pub fn sync_drag_preview(&mut self, scene: &mut Scene) -> Result<bool> {
        let Some(drag) = self.drag else {
            self.discard_obsolete_pose();
            return self.restore_drag_preview(scene);
        };
        // Large groups get an exact wire preview. Commit once on release
        // so dragging hundreds of dense grids never rebakes them per frame.
        if self.group.multiple() {
            if !self.releasing_drag { return Ok(false); }
            self.cancel_drag();
            if self.selected_id() != Some(drag.id) || drag.pose() == drag.initial {
                return Ok(false);
            }
            self.apply_transform(scene, drag.group_transform())?;
            self.refresh(scene, None)?;
            return Ok(true);
        }
        let desired = drag.pose();
        if desired == drag.initial || self.selected_id() != Some(drag.id) {
            self.invalidate_pending_pose();
            let changed = self.restore_drag_preview(scene)?;
            if self.releasing_drag { self.cancel_drag(); }
            return Ok(changed);
        }
        if self.drag_preview.as_ref().is_some_and(|p| p.pose == desired) {
            // The pointer returned to a pose already on screen while another
            // one was baking. A late result must never move it away again.
            self.invalidate_pending_pose();
            if self.releasing_drag { self.finish_displayed_drag(scene, drag.tool)?; return Ok(true); }
            return Ok(false);
        }
        let mut changed = false;
        if let Some(pending) = &self.pose_job {
            match pending.result.try_recv() {
                Ok(result) => {
                    let completed = self.pose_job.take().unwrap();
                    if completed.serial == self.drag_serial && (!self.releasing_drag || completed.pose == desired) {
                        match result {
                            Ok(prepared) => {
                                let before = self.capture_drag_start(scene, drag.id)?;
                                if scene.apply_model_pose(prepared)? {
                                    self.record_displayed_pose(before, completed.pose);
                                    changed = true;
                                }
                            }
                            Err(e) if completed.pose == desired => return Err(e),
                            Err(_) => {}
                        }
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.pose_job = None;
                    return Err(anyhow!("model transform worker stopped"));
                }
            }
        }
        if self.drag_preview.as_ref().is_some_and(|p| p.pose == desired) {
            if self.releasing_drag {
                self.finish_displayed_drag(scene, drag.tool)?;
                return Ok(true);
            }
            return Ok(changed);
        }
        if self.pose_job.is_some() { return Ok(changed); }
        let local = super::commands::local_pose(scene, drag.id, drag.tool, desired)?;
        if let Some(job) = scene.prepare_model_pose(drag.id, &local)? {
            let (send, result) = mpsc::channel();
            rayon::spawn_fifo(move || { let _ = send.send(job.rasterize()); });
            self.pose_job = Some(PendingPose { serial: self.drag_serial, pose: desired, result });
            return Ok(changed);
        }
        let before = self.capture_drag_start(scene, drag.id)?;
        scene.set(drag.id, &local)?;
        self.record_displayed_pose(before, desired);
        if self.releasing_drag { self.finish_displayed_drag(scene, drag.tool)?; }
        Ok(true)
    }

    fn capture_drag_start(&self, scene: &Scene, id: Id) -> Result<Option<voxel_scene::change::TransformPreview>> {
        self.drag_preview.is_none().then(|| scene.begin_transform_preview(id)).transpose()
    }

    fn record_displayed_pose(&mut self, before: Option<voxel_scene::change::TransformPreview>, pose: WorldTransform) {
        if let Some(before) = before {
            self.drag_preview = Some(PosePreview { before, pose });
        } else if let Some(preview) = &mut self.drag_preview {
            preview.pose = pose;
        }
    }

    fn finish_displayed_drag(&mut self, scene: &mut Scene, tool: Tool) -> Result<()> {
        self.cancel_drag();
        self.commit_displayed_pose(scene, tool)
    }

    pub fn has_cancelled_drag_preview(&self) -> bool {
        self.drag.is_none() && self.drag_preview.is_some()
    }

    fn discard_obsolete_pose(&mut self) {
        if self.pose_job.as_ref().is_some_and(|job| !matches!(job.result.try_recv(), Err(TryRecvError::Empty))) {
            self.pose_job = None;
        }
    }

    fn invalidate_pending_pose(&mut self) {
        if self.pose_job.as_ref().is_some_and(|job| job.serial == self.drag_serial) {
            self.drag_serial = self.drag_serial.wrapping_add(1);
        }
        self.discard_obsolete_pose();
    }

    pub fn needs_pose_poll(&self) -> bool {
        self.pose_job.is_some() || self.has_cancelled_drag_preview()
    }

    fn restore_drag_preview(&mut self, scene: &mut Scene) -> Result<bool> {
        let Some(preview) = &self.drag_preview else { return Ok(false) };
        preview.before.restore(scene)?;
        self.drag_preview = None;
        Ok(true)
    }

    pub fn release_drag(&mut self, scene: &mut Scene) -> Result<bool> {
        if self.drawing_slab() { return self.finish_slab(scene); }
        if self.drag.is_none() { return self.restore_drag_preview(scene); }
        self.releasing_drag = true;
        let result = self.sync_drag_preview(scene);
        if result.is_err() { self.cancel_drag(); }
        result
    }

    pub(super) fn drawn_grips(&self, view: Rect, panel: Rect, scale: f64) -> [Option<Grip>; 3] {
        let Some(drag) = self.drag else {
            return self.handles.grips;
        };
        let mut grip = drag.grip;
        let mut grips = [None; 3];
        let pixel = match drag.tool {
            Tool::Move => drag.view.project(grip.at + drag.delta),
            Tool::Rotate => {
                let pivot = DVec3::from(drag.initial.at);
                drag.view.project(
                    pivot
                        + glam::DQuat::from_axis_angle(grip.direction, drag.amount)
                            * (grip.at - pivot),
                )
            }
            Tool::Scale => {
                Some(grip.pixel + grip.screen_direction * (drag.amount * grip.pixels_per_unit))
            }
        };
        if let Some(rect) = pixel.and_then(|p| tile(p, tile_size(scale), view, panel)) {
            grip.rect = rect;
            grips[grip.axis] = Some(grip);
        }
        grips
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use voxel_scene::{Overrides, Project, Registry};
    use winit::keyboard::{KeyCode, ModifiersState};

    #[test]
    fn perspective_drag_previews_one_world_axis_then_commits_a_single_undo() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let mut scene = Scene::read(
            &project.scene("yard"),
            &Registry::core(),
            &Overrides::default(),
        )?;
        let camera = Camera {
            pos: DVec3::new(510., 34., 505.),
            yaw: 0.,
            pitch: 0.,
            fov_y: 60f32.to_radians(),
        };
        let shown = super::super::super::shown_area(
            1600,
            900,
            vk::Extent2D {
                width: 1600,
                height: 1200,
            },
        );
        let view = View::new(&camera, area(shown));
        let pos = |scene: &Scene| {
            DVec3::from(scene.stage().placed(scene.stage().row("post").unwrap()).at)
        };
        let start = pos(&scene);
        let mut editor = Editor::default();
        editor.toggle(true);
        editor.move_pointer(view.project(start + DVec3::Y * 2.).unwrap().into());
        editor.click(&scene, None, &camera, shown)?;
        assert_eq!(editor.selected_id(), scene.id("post"));
        let ctrl = ModifiersState::CONTROL;
        for axis in 0..3 {
            editor.update_scale(1.5);
            editor.update_handles(&scene, None, &camera, shown)?;
            let grip = editor.handles.grips[axis].expect("yard post grip");
            // Start off the centre of the grip and move the mouse sideways
            // as well as along the projected axis.
            let offset = DVec2::new(2., -1.);
            let pressed = grip.pixel + offset;
            let end = view.project(grip.at + grip.direction * 0.5).unwrap()
                + offset
                + grip.screen_direction.perp() * 17.;
            editor.move_pointer(pressed.into());
            editor.click(&scene, None, &camera, shown)?;
            assert!(editor.drag.is_some());
            for i in 1..=10 {
                editor.move_pointer(pressed.lerp(end, i as f64 / 10.).into());
            }
            assert!(editor
                .drag
                .unwrap()
                .delta
                .abs_diff_eq(grip.direction * 0.5, 1e-6));
            assert_eq!(pos(&scene), start);
            let lamp = scene.effects().emitters[0].pos;
            assert!(editor.sync_drag_preview(&mut scene)?);
            assert!(!editor.sync_drag_preview(&mut scene)?);
            assert!(pos(&scene).abs_diff_eq(start + grip.direction * 0.5, 1e-6));
            assert!(DVec3::from(scene.effects().emitters[0].pos)
                .abs_diff_eq(DVec3::from(lamp) + grip.direction * 0.5, 1e-6));
            assert!(editor.release_drag(&mut scene)?);
            assert!(pos(&scene).abs_diff_eq(start + grip.direction * 0.5, 1e-6));
            assert_eq!(editor.selected_id(), scene.id("post"));
            assert!(editor.key(&mut scene, KeyCode::KeyZ, ctrl)?);
            assert!(!editor.key(&mut scene, KeyCode::KeyZ, ctrl)?);
            assert_eq!(pos(&scene), start);
        }
        editor.update_scale(1.5);
        editor.update_handles(&scene, None, &camera, shown)?;
        let grip = editor.handles.grips[1].unwrap();
        for leave_viewport in [false, true] {
            editor.move_pointer(grip.pixel.into());
            editor.click(&scene, None, &camera, shown)?;
            editor.move_pointer((grip.pixel + grip.screen_direction * 14.).into());
            assert!(editor.sync_drag_preview(&mut scene)?);
            assert_ne!(pos(&scene), start);
            if leave_viewport {
                editor.move_pointer([900., 12.]);
            } else {
                assert!(editor.cancel_drag());
            }
            assert!(editor.sync_drag_preview(&mut scene)?);
            assert!(!editor.release_drag(&mut scene)?);
            assert_eq!(pos(&scene), start);
            editor.update_scale(1.5);
        }
        // A cancel leaves redo available, and a click without travel is a no-op.
        editor.move_pointer(grip.pixel.into());
        editor.click(&scene, None, &camera, shown)?;
        assert!(!editor.release_drag(&mut scene)?);
        assert!(editor.key(&mut scene, KeyCode::KeyY, ctrl)?);
        assert!(editor.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        editor.update_scale(1.5);
        editor.update_handles(&scene, None, &camera, shown)?;
        let grip = editor.handles.grips[1].unwrap();
        let blocker = (camera.pos.lerp(grip.at, 0.5) / scene.frame().voxel_m)
            .floor()
            .as_i64vec3()
            .to_array();
        scene.voxels()?.edit(|layer| layer.set(blocker, 2));
        editor.update_handles(&scene, None, &camera, shown)?;
        assert!(
            editor.handles.grips[1].is_none(),
            "terrain in front must hide the grip"
        );
        editor.move_pointer(grip.pixel.into());
        editor.click(&scene, None, &camera, shown)?;
        assert!(editor.drag.is_none());
        assert!(editor.selected_id().is_none());
        Ok(())
    }

    #[test]
    fn independent_placed_and_simulated_objects_occlude_the_same_handle() -> Result<()> {
        use crate::live::{
            tests::{yard, Told},
            Pace, Run,
        };
        use voxel_scene::{Change, IdText, Target};
        let (mut scene, mut live, mut camera) = yard(true);
        camera.pos = DVec3::new(510., 34., 505.);
        camera.yaw = 0.;
        camera.pitch = 0.;
        let view = View::new(
            &camera,
            Rect {
                x: 0,
                y: 0,
                w: 960,
                h: 540,
            },
        );
        let bounds = scene.placed_bounds(scene.id("post").unwrap())?.unwrap();
        let grip = Grip::for_axis(
            1,
            bounds,
            view,
            Rect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            1.,
        )
        .unwrap();
        assert!(grip.visible(&scene, None, camera.pos)?);
        let midpoint = camera.pos.lerp(grip.at, 0.5);
        let position = |name: &str, at: DVec3| Change::Set {
            target: Target::Entity(IdText(name.into())),
            kind: "Transform".into(),
            field: "at".into(),
            value: Some(voxel_scene::file::raw_of(&at.to_array()).unwrap()),
        };
        let blocker = scene.placed_bounds(scene.id("cairn").unwrap())?.unwrap();
        let center = (DVec3::from(blocker.lo) + DVec3::from(blocker.hi)) * 0.5;
        let row = scene.stage().row("cairn").unwrap();
        let authored = DVec3::from(scene.stage().placed(row).at);
        let undo = scene.apply(position("cairn", authored + midpoint - center))?;
        assert!(!grip.visible(&scene, None, camera.pos)?);
        scene.apply(undo)?;
        scene.apply(Change::SetOff {
            target: Target::Entity(IdText("crate".into())),
            off: false,
        })?;
        scene.apply(position("crate", midpoint))?;
        live.simulate(
            crate::scene_sim::simulation(&scene)?,
            Run::Here,
            glam::Vec3::Y,
            glam::Vec3::ZERO,
        );
        let mut picture = Told::default();
        live.frame(
            &camera,
            Pace::Here { step: true, on: 1. },
            &mut picture,
            &mut |_, _| Ok(()),
        )?;
        live.edit_mode(true);
        live.frame(&camera, Pace::Clock, &mut picture, &mut |_, _| Ok(()))?;
        assert!(grip.visible(&scene, None, camera.pos)?);
        assert!(!grip.visible(&scene, Some(&live), camera.pos)?);
        Ok(())
    }

    #[test]
    fn rotate_and_scale_an_import_at_signed_world_coordinates_with_a_transformed_parent(
    ) -> Result<()> {
        use voxel_scene::kinds::Transform;
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let base = project.scene("yard-import").canonicalize()?;
        let file = std::env::temp_dir().join(format!(
            "longvoxel-tool-test-{}.scene.ron",
            std::process::id()
        ));
        let source = format!(
            r#"(format:1,name:"transforms",role:Scene,layers:[File({base:?})],
          entities:[(id:"rig",parts:{{"Transform":(at:(-500000.125,48.125,600000.25),rot:YawPitch(43.0,12.0),scale:1.25)}})],
          over:(entities:{{"imported.arch":(parent:Some(Some("rig")),parts:{{"Transform":(at:(0.375,0.5,-0.625),rot:Yaw(-17.0),scale:0.8)}})}}))"#
        );
        for dpi in [0.8, 1.75] {
            std::fs::write(&file, &source)?;
            let open = || Scene::read(&file, &Registry::core(), &Overrides::default());
            let mut scene = open()?;
            let id = scene.id("imported.arch").unwrap();
            let get = |s: &Scene, id: &str| s.stage().placed(s.stage().row(id).unwrap());
            let initial = get(&scene, "imported.arch");
            let parent = get(&scene, "rig");
            let unrelated = get(&scene, "post");
            let local = scene.typed::<Transform>(id).unwrap().clone();
            let camera = Camera {
                pos: DVec3::from(initial.at) + DVec3::new(-5., 2.5, -5.),
                yaw: 45f32.to_radians(),
                pitch: -14f32.to_radians(),
                fov_y: 60f32.to_radians(),
            };
            let shown = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 150 },
                extent: vk::Extent2D {
                    width: 1600,
                    height: 900,
                },
            };
            let mut e = Editor::default();
            e.toggle(true);
            e.update_scale(dpi);
            let find = |s: &Scene, e: &mut Editor| -> Result<()> {
                let area = area(shown);
                let bounds =
                    super::super::screen_bounds(&camera, area, s.placed_bounds(id)?.unwrap())
                        .unwrap();
                for y in (bounds.y..bounds.end().1).step_by(4) {
                    for x in (bounds.x..bounds.end().0).step_by(4) {
                        let px = [x as f64, y as f64];
                        let direction = ray(&camera, area, px).unwrap();
                        if s.pick_placed(camera.pos.into(), direction.into(), 24.)?
                            .is_some_and(|hit| hit.id == id)
                        {
                            e.move_pointer(px);
                            e.click(s, None, &camera, shown)?;
                            if e.selected_id() == Some(id) {
                                return Ok(());
                            }
                        }
                    }
                }
                anyhow::bail!("could not pick the visible arch")
            };
            find(&scene, &mut e)?;
            let ctrl = ModifiersState::CONTROL;
            for (key, tool, amount) in [
                (KeyCode::KeyE, Tool::Rotate, 0.49),
                (KeyCode::KeyR, Tool::Scale, 1.5f64.log2()),
            ] {
                let before = get(&scene, "imported.arch");
                e.key(&mut scene, key, ModifiersState::empty())?;
                e.update_scale(dpi);
                e.update_handles(&scene, None, &camera, shown)?;
                let axis = if tool == Tool::Rotate { 1 } else { 0 };
                let grip = e.handles.grips[axis].expect("visible transform grip");
                let motion = grip.screen_direction * (amount * grip.pixels_per_unit);
                for cancel in [true, false] {
                    e.update_scale(dpi);
                    e.move_pointer(grip.pixel.into());
                    e.click(&scene, None, &camera, shown)?;
                    assert!(e.drag.is_some());
                    e.move_pointer((grip.pixel + motion * 0.3).into());
                    e.move_pointer((grip.pixel + motion).into());
                    let drag = e.drag.unwrap();
                    let predicted = drag.bounds(e.selected.as_ref().unwrap().bounds.unwrap()).unwrap();
                    let expected = drag.pose();
                    assert!(e.sync_drag_preview(&mut scene)?);
                    assert_eq!(Some(predicted), scene.placed_bounds(id)?);
                    let visible = get(&scene, "imported.arch");
                    assert!(visible.rot.abs_diff_eq(expected.rot, 1e-5));
                    assert!((visible.scale - expected.scale).abs() < 1e-5);
                    if cancel {
                        assert!(e.cancel_drag());
                        assert!(e.sync_drag_preview(&mut scene)?);
                        assert!(!e.release_drag(&mut scene)?);
                        assert_eq!(get(&scene, "imported.arch"), before);
                        continue;
                    }
                    assert!(e.release_drag(&mut scene)?);
                    let after = get(&scene, "imported.arch");
                    assert_eq!(after.at, initial.at);
                    assert!(after.rot.abs_diff_eq(expected.rot, 1e-5));
                    assert!((after.scale - expected.scale).abs() < 1e-5);
                    assert_eq!(Some(predicted), scene.placed_bounds(id)?);
                    if tool == Tool::Rotate {
                        assert!(after.rot.abs_diff_eq(
                            (Quat::from_rotation_y(amount as f32) * before.rot).normalize(),
                            1e-5
                        ));
                        assert_eq!(after.scale, before.scale);
                    } else {
                        assert!((after.scale - before.scale * 1.5).abs() < 1e-5);
                        assert_eq!(after.rot, before.rot);
                    }
                    assert_eq!(scene.typed::<Transform>(id).unwrap().at, local.at);
                    assert!(e.key(&mut scene, KeyCode::KeyZ, ctrl)?);
                    assert_eq!(get(&scene, "imported.arch"), before);
                    assert!(e.key(&mut scene, KeyCode::KeyY, ctrl)?);
                    assert_eq!(get(&scene, "imported.arch"), after);
                    assert_eq!(e.selected_id(), Some(id));
                }
            }
            e.key(&mut scene, KeyCode::KeyS, ctrl)?;
            let reopened = open()?;
            assert_eq!(get(&reopened, "rig"), parent);
            assert_eq!(get(&reopened, "post"), unrelated);
            assert_eq!(
                get(&reopened, "imported.arch"),
                get(&scene, "imported.arch")
            );
            assert_eq!(reopened.id("imported.arch"), Some(id));
            e.toggle(true);
            e.update_scale(dpi);
            find(&reopened, &mut e)?;
        }
        std::fs::remove_file(file)?;
        Ok(())
    }

    #[test]
    fn oblique_projection_reconstructs_drag_metres_half_a_million_metres_from_origin() {
        let camera = Camera {
            pos: DVec3::new(500_000., 180., -320_000.),
            yaw: 0.54,
            pitch: -0.24,
            fov_y: 59f32.to_radians(),
        };
        let view = View::new(
            &camera,
            Rect {
                x: 145,
                y: 34,
                w: 1440,
                h: 810,
            },
        );
        let center = camera.pos + camera.basis().z_axis.as_dvec3() * 15.;
        let bounds = Bounds {
            lo: (center - DVec3::ONE).into(),
            hi: (center + DVec3::ONE).into(),
        };
        let panel = Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        for axis in 0..3 {
            let grip = Grip::for_axis(axis, bounds, view, panel, 1.25).unwrap();
            for delta in [-1.375, 0.0625, 2.5] {
                let target = view.project(grip.at + grip.direction * delta).unwrap();
                let actual = view.along(grip.at, grip.direction, target).unwrap();
                assert!((actual - delta).abs() < 1e-5, "{actual} vs {delta}");
            }
        }
    }

    #[test]
    fn near_parallel_axes_viewport_edges_and_inspector_are_excluded() {
        let cam = Camera {
            pos: DVec3::ZERO,
            yaw: 0.,
            pitch: 0.,
            fov_y: 60f32.to_radians(),
        };
        let view = View::new(
            &cam,
            Rect {
                x: 16,
                y: 100,
                w: 1280,
                h: 720,
            },
        );
        let bounds = Bounds {
            lo: [5., -0.5, -0.5],
            hi: [6., 0.5, 0.5],
        };
        let none = Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        assert!(Grip::for_axis(0, bounds, view, none, 1.).is_none());
        let y = Grip::for_axis(1, bounds, view, none, 1.).unwrap();
        assert!(Grip::for_axis(1, bounds, view, y.rect, 1.).is_none());
        assert!(tile(DVec2::new(17., 101.), 18, view.rect, none).is_none());
        assert!(view.project(DVec3::NEG_X).is_none());
    }
}

#[cfg(test)]
mod large_pose;
