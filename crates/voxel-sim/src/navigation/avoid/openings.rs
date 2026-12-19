//! Short-range alternatives to a blocked preferred velocity. Feed the
//! result to the ordinary reciprocal solver, which still has the last
//! word on contact. A passing decision can outlive a single solve.
use glam::Vec2;

/// A straight approach, two obliques and a step past either shoulder.
/// Each sample stores time to first contact, normalised to one horizon.
pub struct Openings {
    forward: Vec2,
    distance: f32,
    horizon: f32,
    times: [f32; 7],
}

const DIRECTIONS: [Vec2; 7] = [
    Vec2::X,
    Vec2::new(0.8660254, 0.5),
    Vec2::new(0.8660254, -0.5),
    Vec2::new(0.5, 0.8660254),
    Vec2::new(0.5, -0.8660254),
    Vec2::Y,
    Vec2::NEG_Y,
];

impl Openings {
    pub fn new(forward: Vec2, distance: f32, horizon: f32) -> Self {
        debug_assert!(forward.is_normalized() && distance > 0. && horizon >= 0.);
        Self { forward, distance, horizon, times: [1.; 7] }
    }

    /// A moving disc at a relative position. Supply the combined radii.
    pub fn see(&mut self, offset: Vec2, velocity: Vec2, radius: f32) {
        let local = Vec2::new(self.forward.x, -self.forward.y);
        let p = local.rotate(offset);
        let v = local.rotate(velocity) * self.horizon;
        let gap = (p.length_squared() - radius * radius).max(0.);
        for (time, d) in self.times.iter_mut().zip(DIRECTIONS) {
            let ray = d * self.distance - v;
            let closing = p.dot(ray);
            if closing <= 0. { continue; }
            let discriminant = closing * closing - gap * ray.length_squared();
            if discriminant > 0. {
                let t = gap / (closing + discriminant.sqrt());
                *time = time.min(t);
            }
        }
    }

    /// Choose a visible passing direction. Prefer the previous shoulder
    /// when the openings are similar. If all are shut, keep facing the
    /// goal. `clear` tests the navigation surface along a displacement.
    pub fn best(&self, previous: Vec2, mut clear: impl FnMut(Vec2) -> bool) -> Vec2 {
        let mut best = self.forward;
        let mut score = self.times[0] + 0.11;
        if score >= 1.0 { return best; }
        for (t, d) in self.times.iter().zip(DIRECTIONS).skip(1) {
            let heading = self.forward.rotate(d);
            let merit = t * (0.57 + 0.43 * d.x)
                + (previous.dot(heading) - 0.55).max(0.) * 0.23;
            if merit > score && clear(heading * (self.distance * t)) {
                score = merit;
                best = heading;
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choose_a_clear_shoulder_and_keep_it_while_the_openings_are_equivalent() {
        for forward in [Vec2::X, Vec2::Y, Vec2::new(-0.6, 0.8)] {
            let mut options = Openings::new(forward, 3., 1.);
            options.see(forward * 1.06, Vec2::ZERO, 0.8);
            let side = options.best(Vec2::ZERO, |v| forward.perp_dot(v) < 0.);
            assert!(forward.perp_dot(side) < -0.7);
            assert!(side.dot(forward) > 0.);
            assert_eq!(side, options.best(side, |_|true));
            assert_eq!(forward, options.best(side, |_|false));
        }
    }

    #[test]
    fn moving_with_the_flow_does_not_create_a_detour() {
        let mut options = Openings::new(Vec2::X, 3., 1.);
        options.see(Vec2::X, Vec2::X * 3., 0.81);
        assert_eq!(options.best(Vec2::Y, |_|true), Vec2::X);
        options.see(Vec2::new(1.25, 1.1), Vec2::new(0., -2.), 0.7);
        assert!(options.best(Vec2::ZERO, |_|true).y < 0.);
    }
}
