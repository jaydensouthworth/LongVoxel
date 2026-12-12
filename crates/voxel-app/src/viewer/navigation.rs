//! Editor-only scene navigation. Nothing here binds gameplay actions or
//! mutates a View component. All projection math uses the displayed rect.
use super::*;
use std::collections::BTreeSet;
use winit::event::MouseButton;

enum Gesture {
    Fly,
    Pan(f64),
    Orbit { pivot: DVec3, local: DVec3 },
}

struct Drag {
    button: MouseButton,
    gesture: Gesture,
    keys: BTreeSet<KeyCode>,
}

pub(super) struct Navigation {
    drag: Option<Drag>,
    speed: f64,
    depth: f64,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            drag: None,
            speed: 7.,
            depth: 10.,
        }
    }
}

fn turn(camera: &mut Camera, dx: f64, dy: f64) {
    camera.yaw += dx as f32 * 0.0022;
    camera.pitch = (camera.pitch - dy as f32 * 0.0022).clamp(-1.569, 1.569);
}

impl Navigation {
    pub fn active(&self) -> bool {
        self.drag.is_some()
    }
    pub fn key(&mut self, key: KeyCode, down: bool) -> bool {
        let Some(drag) = &mut self.drag else {
            return false;
        };
        if down {
            drag.keys.insert(key);
        } else {
            drag.keys.remove(&key);
        }
        true
    }

    fn start(
        &mut self,
        button: MouseButton,
        camera: &Camera,
        point: Option<DVec3>,
        height: u32,
        orbit: bool,
    ) {
        let basis = camera.basis().as_dmat3();
        let point = point.filter(|p| (*p - camera.pos).dot(basis.z_axis) > 0.01);
        if let Some(p) = point {
            self.depth = (p - camera.pos).dot(basis.z_axis);
        }
        let gesture = if orbit {
            let pivot = point.unwrap_or(camera.pos + basis.z_axis * self.depth);
            Gesture::Orbit {
                pivot,
                local: basis.inverse() * (pivot - camera.pos),
            }
        } else if button == MouseButton::Middle {
            Gesture::Pan(
                self.depth * 2. * (0.5 * f64::from(camera.fov_y)).tan() / f64::from(height.max(1)),
            )
        } else {
            Gesture::Fly
        };
        self.drag = Some(Drag {
            button,
            gesture,
            keys: BTreeSet::new(),
        });
    }

    pub fn motion(&self, camera: &mut Camera, dx: f64, dy: f64) {
        if let Some(drag) = &self.drag {
            match drag.gesture {
                Gesture::Fly => turn(camera, dx, dy),
                Gesture::Pan(stride) => {
                    let basis = camera.basis().as_dmat3();
                    camera.pos += (basis.y_axis * dy - basis.x_axis * dx) * stride;
                }
                Gesture::Orbit { pivot, local } => {
                    turn(camera, dx, dy);
                    camera.pos = pivot - camera.basis().as_dmat3() * local;
                }
            }
        }
    }

    pub fn update(&self, camera: &mut Camera, dt: f64) {
        use KeyCode::*;
        let Some(Drag {
            gesture: Gesture::Fly,
            keys,
            ..
        }) = &self.drag
        else {
            return;
        };
        if keys.is_empty() {
            return;
        }
        let down = |a, b| keys.contains(&a) || keys.contains(&b);
        let axis = |a, b| {
            if a == b {
                0.
            } else if a {
                1.
            } else {
                -1.
            }
        };
        let basis = camera.basis().as_dmat3();
        let dir = basis.z_axis * axis(down(KeyW, KeyK), down(KeyS, KeyJ))
            + basis.x_axis * axis(down(KeyD, KeyL), down(KeyA, KeyH))
            + DVec3::Y * axis(down(KeyE, Space), down(KeyQ, KeyX));
        let factor = if down(ShiftLeft, ShiftRight) {
            8.
        } else if down(ControlLeft, ControlRight) {
            0.1
        } else {
            1.
        };
        camera.pos += dir.normalize_or_zero() * (self.speed * dt * factor);
    }

    fn dolly(&mut self, camera: &mut Camera, ray: DVec3, distance: f64, steps: f64) {
        // Move along the cursor ray. Its target stays under the cursor
        // across consecutive wheel events even on a very wide viewport.
        let ratio = 1.18f64.powf(-steps.clamp(-8., 8.));
        let travel = distance * (1. - ratio);
        camera.pos += ray * travel;
        self.depth = (self.depth - travel * ray.dot(camera.basis().z_axis.as_dvec3())).max(0.125);
    }
}

impl App {
    fn cursor_ray(&self) -> Option<(DVec3, u32)> {
        let (renderer, swap) = (self.renderer.as_ref()?, self.swap.as_ref()?);
        let shown = self
            .editor
            .viewport(renderer.width, renderer.height, swap.surface.extent);
        let [x, y] = self.editor.cursor?;
        let dir = self.cam.viewport_ray(
            [shown.extent.width, shown.extent.height],
            [x - f64::from(shown.offset.x), y - f64::from(shown.offset.y)],
        )?;
        Some((dir, shown.extent.height))
    }

    fn nav_distance(&self, ray: DVec3) -> Option<f64> {
        self.scene
            .surface_hit(self.cam.pos.into(), ray.into(), 128.)
            .ok()
            .flatten()
            .map(|hit| hit.distance_m)
            .filter(|d| *d > 0.01)
    }

    fn detach_lens(&mut self) {
        // Leaving a camera preview by navigation keeps that exact vantage
        // as the editor eye. Esc still returns to the previous free eye.
        self.editor.focus_viewport();
        if self.camera_preview.original.take().is_some() {
            self.cfg.env = self.scene.env();
            self.camera_preview = Default::default();
            if let Some(renderer) = &mut self.renderer {
                renderer.set_environment(self.cfg.env);
                renderer.discard_camera_history();
            }
        }
        self.editor.invalidate_handles();
    }

    pub(super) fn start_navigation(&mut self, button: MouseButton) -> bool {
        if self.navigation.active() {
            return true;
        }
        if !self.editor.viewport_navigation() {
            return false;
        }
        let orbit = match button {
            MouseButton::Right => false,
            MouseButton::Middle => self.modifiers.shift_key() || self.modifiers.alt_key(),
            MouseButton::Left if self.modifiers.alt_key() => true,
            _ => return false,
        };
        let Some((ray, height)) = self.cursor_ray() else {
            return false;
        };
        let point = if button == MouseButton::Right {
            None
        } else if orbit {
            self.editor
                .focus_point()
                .or_else(|| self.nav_distance(ray).map(|d| self.cam.pos + ray * d))
        } else {
            self.nav_distance(ray)
                .map(|d| self.cam.pos + ray * d)
                .or_else(|| self.editor.focus_point())
        };
        self.detach_lens();
        self.navigation
            .start(button, &self.cam, point, height, orbit);
        self.editor.status(Some(if orbit {
            "Orbit    Release to finish".into()
        } else if button == MouseButton::Middle {
            "Pan    Release to finish".into()
        } else {
            format!(
                "Fly   WASD / hjkl   E Q  Up/down   Wheel  {:.1} m/s",
                self.navigation.speed
            )
        }));
        self.set_locked(true);
        true
    }

    pub(super) fn end_navigation(&mut self, button: Option<MouseButton>) -> bool {
        if let Some(drag) = &self.navigation.drag {
            if button.is_none_or(|b| b == drag.button) {
                self.navigation.drag = None;
                self.set_locked(false);
                self.editor.status(None);
            }
            true
        } else {
            false
        }
    }

    pub(super) fn navigate_wheel(&mut self, steps: f64) -> bool {
        if let Some(drag) = &self.navigation.drag {
            if matches!(drag.gesture, Gesture::Fly) {
                self.navigation.speed =
                    (self.navigation.speed * 1.3f64.powf(steps)).clamp(0.1, 50000.);
                self.editor.status(Some(format!(
                    "Fly    {:.1} m/s    Shift  Fast    Ctrl  Slow",
                    self.navigation.speed
                )));
            }
            return true;
        }
        if !self.editor.viewport_navigation() {
            return false;
        }
        let Some((ray, _)) = self.cursor_ray() else {
            return false;
        };
        let depth = self
            .nav_distance(ray)
            .unwrap_or_else(|| {
                self.editor
                    .focus_point()
                    .map(|p| p.distance(self.cam.pos))
                    .unwrap_or(self.navigation.depth)
                    .min(1000.)
            })
            .max(0.125);
        self.detach_lens();
        self.navigation.dolly(&mut self.cam, ray, depth, steps);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_coordinates_orbit_pan_and_dolly_follow_the_displayed_pointer() {
        let mut camera = Camera {
            pos: DVec3::new(-2_000_000., 24., 2_000_000.),
            yaw: 1.35,
            pitch: 0.29,
            fov_y: 1.07,
        };
        let mut nav = Navigation::default();
        let ray = |cam: &Camera, x, y| cam.viewport_ray([1480, 595], [x, y]).unwrap();
        let pivot = camera.pos + ray(&camera, 714., 203.) * 121.5;
        let aligned = |c: &Camera, x, y| {
            assert!(ray(c, x, y).abs_diff_eq((pivot - c.pos).normalize(), 0.000001))
        };
        nav.start(MouseButton::Middle, &camera, Some(pivot), 595, true);
        for _ in 0..20 {
            nav.motion(&mut camera, 135., -45.);
            aligned(&camera, 714., 203.);
        }
        nav.start(MouseButton::Middle, &camera, Some(pivot), 595, false);
        nav.motion(&mut camera, 80., -22.);
        aligned(&camera, 794., 181.);
        let direction = ray(&camera, 794., 181.);
        let old = camera.pos;
        let dist = pivot.distance(old);
        nav.dolly(&mut camera, direction, dist, 2.);
        aligned(&camera, 794., 181.);
        let dist = pivot.distance(camera.pos);
        nav.dolly(&mut camera, direction, dist, -2.);
        assert!(old.abs_diff_eq(camera.pos, 0.00001));
    }
}
