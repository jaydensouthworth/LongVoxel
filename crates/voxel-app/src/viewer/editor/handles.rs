//! Screen-space grips on the world axes. A drag previews a translation until release.
use super::{area, ray, Camera, Editor, Live, Rect, Scene};
use anyhow::Result;
use ash::vk;
use glam::{DVec2, DVec3};
use voxel_scene::{Bounds, Id};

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
    screen_direction: DVec2,
    pixel: DVec2,
    pub rect: Rect,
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
            axis,
            at,
            direction,
            screen_direction,
            pixel,
            rect,
        })
    }

    fn visible(self, scene: &Scene, live: Option<&Live>, eye: DVec3) -> Result<bool> {
        let offset = self.at - eye;
        let reach = offset.length();
        if !(reach > 0. && reach <= super::SELECT_M) {
            return Ok(false);
        }
        let dir = offset / reach;
        if live
            .and_then(|l| l.pick_editor_body(eye, dir, reach))
            .is_some()
        {
            return Ok(false);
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
}

impl Editor {
    pub fn invalidate_handles(&mut self) {
        self.handles.key = None;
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
        if self.drag.is_some() || self.palette.is_some() {
            return Ok(());
        }
        let (Some(selected), Some(panel)) = (&self.selected, &self.picture) else {
            self.handles = Handles::default();
            return Ok(());
        };
        let view = View::new(cam, area(shown));
        let key = LayoutKey {
            id: selected.id,
            bounds: selected.bounds,
            view,
            scale: panel.scale,
            panel: panel.rect(view.rect),
            voxels: scene.voxels()?.revision(),
            snapshot: live.map_or(0, Live::editor_snapshot_id),
        };
        if self.handles.key == Some(key) {
            return Ok(());
        }
        let mut grips: [Option<Grip>; 3] = [None; 3];
        for axis in 0..3 {
            if let Some(grip) = Grip::for_axis(axis, key.bounds, view, key.panel, key.scale) {
                if !grips.iter().flatten().any(|g| g.rect.overlaps(grip.rect))
                    && grip.visible(scene, live, view.pos)?
                {
                    grips[axis] = Some(grip);
                }
            }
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
        let Some(grip) = self
            .handles
            .grips
            .iter()
            .flatten()
            .find(|g| g.rect.holds(pos))
            .copied()
        else {
            return Ok(false);
        };
        // Recheck the world at press time even if the display/layout was cached.
        if !grip.visible(scene, live, cam.pos)? {
            self.invalidate_handles();
            return Ok(false);
        }
        let Some(id) = self.selected_id() else {
            return Ok(false);
        };
        self.drag = Some(Drag {
            view: View::new(cam, area(shown)),
            grip,
            pressed: DVec2::from(pos),
            id,
            delta: DVec3::ZERO,
        });
        self.status(None);
        Ok(true)
    }

    pub fn move_pointer(&mut self, pos: [f64; 2]) {
        self.cursor = Some(pos);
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
        let delta = grip.direction * distance;
        if drag.delta != delta {
            drag.delta = delta;
            self.picture = None;
        }
    }

    pub fn cancel_drag(&mut self) -> bool {
        if self.drag.take().is_none() {
            return false;
        }
        self.picture = None;
        true
    }

    pub fn release_drag(&mut self, scene: &mut Scene) -> Result<bool> {
        let Some(drag) = self.drag.take() else {
            return Ok(false);
        };
        self.picture = None;
        if self.selected_id() == Some(drag.id) && drag.delta != DVec3::ZERO {
            return self.translate_selection(scene, drag.delta);
        }
        Ok(false)
    }

    pub(super) fn drawn_grips(&self, view: Rect, panel: Rect, scale: f64) -> [Option<Grip>; 3] {
        let Some(drag) = self.drag else {
            return self.handles.grips;
        };
        let mut grip = drag.grip;
        let mut grips = [None; 3];
        if let Some(rect) = drag
            .view
            .project(grip.at + drag.delta)
            .and_then(|p| tile(p, tile_size(scale), view, panel))
        {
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
            if leave_viewport {
                editor.move_pointer([900., 12.]);
            } else {
                assert!(editor.cancel_drag());
            }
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
