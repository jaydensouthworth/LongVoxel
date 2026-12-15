use super::FrameParams;
use glam::{DVec2, DVec3, Vec3};

// Keep the small projected grids for crowd shadows fixed under camera
// travel. Integrate translation in sunlight coordinates instead of
// projecting absolute positions every frame. A slowly turning sun now
// rotates the grids about the eye, not a far-away coordinate origin.
// Independent of screen history, viewport and the sliding voxel window.
#[derive(Default)]
pub(super) struct Grid {
    sun: Option<(Vec3, f64)>,
    previous: Option<Vec3>,
    eye: Option<DVec3>,
    phase: DVec2,
}

impl Grid {
    pub(super) fn write(&mut self, fp: &mut FrameParams, eye: DVec3, time: f64) {
        let sun = Vec3::from_slice(&fp.sun);
        [fp.right[3], fp.forward[3]] = self.advance(eye, sun);
        fp.prev_pos[3] = self.transition(sun, fp.sun[3], time);
        if let Some(d) = self.previous {
            // Stereographic projection. Both directions are above
            // the horizon so the projection stays inside a unit disc.
            fp.prev_right[3] = d.x / (1. + d.y);
            fp.prev_forward[3] = d.z / (1. + d.y);
        }
    }

    // When the clock advances in discrete steps, a small object at an
    // awning's edge can jump between full shade and full sun in one
    // frame. Interpolate the two directions' visibility for a fraction
    // of a second, always sampling the *current* geometry and pose.
    // Continuous animation and large changes don't need a second set.
    fn transition(&mut self, sun: Vec3, radius: f32, time: f64) -> f32 {
        const FADE: f64 = 0.20;
        let (last, since) = *self.sun.get_or_insert((sun, time));
        if sun != last || time < since {
            self.sun = Some((sun, time));
            self.previous = (time - since >= FADE
                && last.y > 0.
                && sun.y > 0.
                && last.distance_squared(sun) < (0.21 * radius).powi(2))
            .then_some(last);
        }
        let elapsed = time - self.sun.unwrap().1;
        if elapsed >= FADE {
            self.previous = None;
        }
        if self.previous.is_some() {
            (1. - elapsed / FADE) as f32
        } else {
            0.
        }
    }

    fn advance(&mut self, eye: DVec3, sun: Vec3) -> [f32; 2] {
        if let Some(old) = self.eye.replace(eye) {
            if old != eye && sun.y > 0. {
                let d = sun.as_dvec3();
                let across = DVec3::new(d.z, 0., -d.x);
                let reach = across.length();
                let u = if reach > 1e-5 {
                    across / reach
                } else {
                    DVec3::X
                };
                let v = d.cross(u) / (reach + 0.39 * d.y);
                let delta = eye - old;
                let p = self.phase + DVec2::new(delta.dot(u), delta.dot(v));
                // Every model fits an integer number of cells into
                // this period (crowd_sun.glsl). Bound error even on
                // long journeys and when summing submillimetre steps.
                self.phase = p - (p / 64.).round() * 64.;
            }
        }
        self.phase.as_vec2().to_array()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translating_a_fixed_actor_preserves_its_sun_rays() {
        let mut grid = Grid::default();
        let eye = DVec3::new(8183., 1350., 8193.);
        let sun = Vec3::new(2., 4., 3.).normalize();
        let across = DVec3::new(3., 0., -2.).normalize();
        let d = sun.as_dvec3();
        let above = d.cross(across) / (d.x.hypot(d.z) + 0.39 * d.y);
        let project = |v: DVec3| DVec2::new(v.dot(across), v.dot(above));
        let center = eye + DVec3::new(-3., 0.2, 4.);
        for i in 0..2048 {
            let p = eye + DVec3::new(0.00005, -0.023, 0.146) * i as f64;
            let phase = DVec2::from_array(grid.advance(p, sun).map(f64::from));
            assert!(phase.abs().max_element() <= 32.);
            let shift = phase + project(center - p) - project(center - eye);
            assert!((shift - (shift / 64.).round() * 64.).length() < 0.00002);
        }
    }

    #[test]
    fn blend_only_small_discrete_sun_steps() {
        let mut grid = Grid::default();
        let a = Vec3::Y;
        let b = (a + 0.0004 * Vec3::Z).normalize();
        let mut step = |sun, time| grid.transition(sun, 0.004, time);
        assert_eq!(step(a, 0.), 0.);
        assert_eq!(step(b, 1.), 1.);
        assert!((step(b, 1.1) - 0.5).abs() < 0.001);
        assert_eq!(step(b, 1.21), 0.);
        assert_eq!(step(a, 2.), 1.);
        assert_eq!(step(b, 2.01), 0.);
        assert_eq!(step(-a, 3.), 0.);
        assert_eq!(step(a, 4.), 0.);
        assert_eq!(step(b, 5.), 1.);
        assert_eq!(step(b, 1.), 0.);
    }
}
