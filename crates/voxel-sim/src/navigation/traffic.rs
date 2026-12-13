//! Local spacing for walkers on independently planned routes. The caller
//! supplies a tangent and the remaining space on each side, e.g. from a
//! path corridor. All horizontal coordinates are metres in a local frame.
//! Resolve a short step at a time (shorter than a body radius).
use glam::Vec2;

/// One requested step. A zero inverse mass follows its requested displacement
/// exactly and forces anyone else to make room. Use the same for obstacles.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub at: Vec2,
    pub feet: f32,
    pub height: f32,
    pub forward: Vec2,
    /// Signed advance along the unit tangent and its perpendicular.
    pub travel: Vec2,
    /// Limits of this step in the same coordinates, relative to `at`.
    pub low: Vec2,
    pub high: Vec2,
    pub radius: f32,
    pub inverse_mass: f32,
}

impl Step {
    fn world(&self) -> Vec2 {
        self.at + self.forward.rotate(self.travel)
    }

    #[inline]
    fn shift(&mut self, v: Vec2) {
        let local = Vec2::new(self.forward.dot(v), self.forward.perp_dot(v));
        self.travel = (self.travel + local).clamp(self.low, self.high);
    }
}

/// Spatial hash and scratch storage. Reuse for subsequent steps. No memory
/// is proportional to the area between two distant groups of people.
#[derive(Default)]
pub struct Traffic {
    heads: Vec<u32>,
    prev: Vec<u32>,
    pairs: Vec<(u32, u32)>,
}
const EMPTY: u32 = u32::MAX;

#[inline]
fn cell(x: i32, y: i32, mask: usize) -> usize {
    ((x as usize).wrapping_mul(0x9e37_79b1) ^ (y as usize).wrapping_mul(0x83d2_ea0b)) & mask
}

impl Traffic {
    /// Solve contacts in place. For counterflow, pass on the right if
    /// possible. A narrow route queues people in their order of approach.
    /// The same step array and iteration count always produce the same result.
    pub fn resolve(&mut self, steps: &mut [Step], iterations: usize) {
        self.resolve_with_clearance(steps, iterations, &[]);
    }

    /// As [Self::resolve], with each walker’s total available travel
    /// (left, right) to the edges of its corridor in metres. These are
    /// positive distances, independent of this tick's speed limits. If
    /// both walkers supply them, use a side they can actually pass on.
    /// Trailing obstacles or walkers with unknown clearance can be omitted.
    pub fn resolve_with_clearance(
        &mut self,
        steps: &mut [Step],
        iterations: usize,
        space: &[Vec2],
    ) {
        if steps.is_empty() {
            return;
        }
        let mut reach = 0f32;
        for s in steps.iter_mut() {
            s.travel = s.travel.clamp(s.low, s.high);
            reach = reach.max(s.radius + s.low.abs().max(s.high.abs()).length());
        }
        if reach <= 0. || iterations == 0 {
            return;
        }
        self.heads
            .resize((steps.len() * 4).next_power_of_two().max(16), EMPTY);
        self.heads.fill(EMPTY);
        self.prev.clear();
        self.pairs.clear();
        let mask = self.heads.len() - 1;
        let scale = 1. / (reach * 2.);
        for (i, a) in steps.iter().enumerate() {
            let tile = (a.at * scale).floor().as_ivec2();
            let key = cell(tile.x, tile.y, mask);
            self.prev.push(self.heads[key]);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let x = tile.x + dx;
                    let y = tile.y + dy;
                    let mut j = self.heads[cell(x, y, mask)];
                    while j != EMPTY {
                        let b = &steps[j as usize];
                        let v = a.at - b.at;
                        if v.length_squared() <= (2. * reach) * (2. * reach)
                            && a.feet < b.feet + b.height
                            && b.feet < a.feet + a.height
                            && (b.at * scale).floor().as_ivec2() == glam::ivec2(x, y)
                            && a.inverse_mass + b.inverse_mass > 0.
                        {
                            self.pairs.push((i as u32, j));
                        }
                        j = self.prev[j as usize];
                    }
                }
            }
            self.heads[key] = i as u32;
        }
        for pass in 0..iterations {
            let mut settled = true;
            for k in 0..self.pairs.len() {
                let (i, j) = self.pairs[if pass & 1 == 0 {
                    k
                } else {
                    self.pairs.len() - 1 - k
                }];
                let (left, right) = steps.split_at_mut(i as usize);
                let a = &mut right[0];
                let b = &mut left[j as usize];
                let mut d = a.world() - b.world();
                let range = a.radius + b.radius;
                if pass == 0 && d.length_squared() < (range + 0.24).powi(2) {
                    // A head-on pair has no lateral normal. Break the
                    // symmetry before contact, also at a stopped obstacle.
                    // On offset paths the two right edges can coincide.
                    // In that case a nominal right-hand pass drives both
                    // walkers into the same wall. Preserve an established
                    // left-side separation or take the only free opening.
                    // Project symmetrically so registration order is immaterial.
                    let across = if b.inverse_mass == 0. {
                        a.forward.perp_dot(d)
                    } else if a.inverse_mass == 0. {
                        -b.forward.perp_dot(d)
                    } else {
                        (a.forward - b.forward).perp_dot(d) * 0.5
                    };
                    let margin = (range - across.abs()).max(0.);
                    let right = a.high.y.max(0.) + b.high.y.max(0.);
                    let left = (-a.low.y).max(0.) + (-b.low.y).max(0.);
                    let mut pass_left =
                        across < -range * 0.26 || (across < 0.02 && right < 0.01 && left > 0.04);
                    let mut retreat = false;
                    if (i as usize) < space.len()
                        && a.inverse_mass > 0.
                        && b.inverse_mass > 0.
                        && a.forward.dot(b.forward) < -0.66
                        && a.forward.dot(d) < 0.
                        && b.forward.dot(d) > 0.
                    {
                        // Two routes can be slightly offset. A positive gap on
                        // the right does not imply enough room for both bodies.
                        // Project the full available motion onto their common
                        // lateral axis. Use current positions, not the proposed
                        // steps, since the limits were measured before motion.
                        let axis = (a.forward - b.forward) * 0.5;
                        let gap = axis.perp_dot(a.at - b.at);
                        let available =
                            (space[i as usize] + space[j as usize]) * axis.length_squared();
                        let need = range * axis.length();
                        let clear_left = available.x - gap >= need;
                        let clear_right = available.y + gap >= need;
                        if clear_left != clear_right {
                            pass_left = clear_left;
                            retreat = if clear_left { gap > 0. } else { gap < 0. };
                        }
                    }
                    // Reverse a little to give shoulders space to move past
                    // the centre line, then let the contact solver take over.
                    if retreat {
                        a.travel.x = a.low.x;
                        b.travel.x = b.low.x;
                    }
                    let slide = (if retreat {
                        0.095
                    } else {
                        (0.22 * margin).min(0.095)
                    }) * if pass_left { -1. } else { 1. };
                    if a.inverse_mass > 0.
                        && a.forward.dot(d) < 0.
                        && (b.inverse_mass == 0. || a.forward.dot(b.forward) < -0.36)
                    {
                        a.travel.y = (a.travel.y + slide).clamp(a.low.y, a.high.y);
                    }
                    if b.inverse_mass > 0.
                        && b.forward.dot(d) > 0.
                        && (a.inverse_mass == 0. || b.forward.dot(a.forward) < -0.36)
                    {
                        b.travel.y = (b.travel.y + slide).clamp(b.low.y, b.high.y);
                    }
                    d = a.world() - b.world();
                }
                let d2 = d.length_squared();
                if d2 >= range * range {
                    continue;
                }
                let push = if d2 > 1e-10 {
                    d * (range / d2.sqrt() - 1.)
                } else {
                    a.forward.perp() * range
                };
                settled &= push.length_squared() < 0.000004;
                // In the same file, let the follower brake. Splitting
                // the correction pushes a queue forward into a blockage
                // and requires a quadratic number of passes to settle.
                if a.forward.dot(b.forward) > 0.78 {
                    let longitudinal = a.forward.dot(d);
                    if longitudinal * longitudinal > 0.55 * d2 {
                        if longitudinal < 0. && a.inverse_mass > 0. {
                            a.shift(push);
                            continue;
                        }
                        if longitudinal > 0. && b.inverse_mass > 0. {
                            b.shift(-push);
                            continue;
                        }
                    }
                }
                let v = push / (a.inverse_mass + b.inverse_mass);
                a.shift(v * a.inverse_mass);
                b.shift(-v * b.inverse_mass);
            }
            if settled {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn walk(x: f32, sign: f32) -> Step {
        Step {
            at: Vec2::X * x,
            forward: Vec2::X * sign,
            feet: 0.,
            height: 1.75,
            travel: Vec2::X * 0.139,
            low: Vec2::new(-0.11, -0.13),
            high: Vec2::new(0.139, 0.13),
            radius: 0.32,
            inverse_mass: 1.,
        }
    }
    #[test]
    fn closed_door_queues_then_releases_in_order() {
        let mut q: Vec<_> = (0..12).map(|i| walk(-1.1 * i as f32, 1.)).collect();
        q[0].inverse_mass = 0.;
        let mut t = Traffic::default();
        for tick in 0..180 {
            for s in &mut q {
                s.travel = Vec2::X * 0.139;
                s.low.y = 0.;
                s.high.y = 0.;
            }
            if tick < 100 {
                q[0].travel.x = 0.;
            }
            t.resolve(&mut q, 6);
            for s in &mut q {
                s.at = s.world();
            }
            if tick == 99 {
                assert_eq!(q[0].at.x, 0.);
                assert!(q[11].at.x < -6.8 && q[11].at.x > -7.6, "{}", q[11].at.x);
            }
            assert!(q.windows(2).all(|w| w[0].at.x > w[1].at.x + 0.52));
        }
        assert!(q[11].at.x > 3.8);
    }
    #[test]
    fn pass_a_stranger_without_crossing_a_wall() {
        let mut pair = [walk(-2., 1.), walk(2., -1.)];
        let mut traffic = Traffic::default();
        for _ in 0..48 {
            for b in &mut pair {
                b.travel = Vec2::X * 0.139;
                b.high.y = 0.13f32.min(0.42 - b.at.y * b.forward.x);
            }
            traffic.resolve(&mut pair, 4);
            for b in &mut pair {
                b.at = b.world();
                assert!(b.at.y.abs() <= 0.421);
            }
            assert!(pair[0].at.distance(pair[1].at) > 0.62);
        }
        assert!(pair[0].at.x > 3. && pair[1].at.x < -3.);
    }
    #[test]
    fn staggered_corridors_can_clear_on_the_open_side() {
        for reverse in [false, true] {
            let mut pair = [walk(-1., 1.), walk(1., -1.)];
            if reverse {
                pair.reverse()
            }
            let mut traffic = Traffic::default();
            for _ in 0..44 {
                for b in &mut pair {
                    let here = b.at.y * b.forward.x;
                    b.low.y = (-0.105f32).max(-0.49 - here);
                    b.high.y = 0.105f32.min(-here);
                    b.travel = Vec2::new(0.139, -0.12 * here);
                }
                traffic.resolve(&mut pair, 4);
                for b in &mut pair {
                    b.at = b.world();
                    assert!((-0.491..=0.0001).contains(&(b.at.y * b.forward.x)));
                }
                assert!(pair[0].at.distance(pair[1].at) > 0.619);
            }
            assert!(pair.iter().all(|b| b.forward.x * b.at.x > 2.));
        }
    }
    #[test]
    fn offset_right_banks_leave_too_little_room_for_two_loads() {
        for reverse in [false, true] {
            for at_wall in [false, true] {
                let mut pair = [walk(-0.45, 1.), walk(0.45, -1.)];
                let mut traffic = Traffic::default();
                if reverse {
                    pair.reverse();
                }
                for p in &mut pair {
                    p.radius = 0.43;
                    p.at.y = p.forward.x * if at_wall { 0.24 } else { 0.0 };
                }
                for _ in 0..70 {
                    let margins = pair.map(|p| {
                        let y = p.forward.x * p.at.y;
                        Vec2::new(0.71 + y, 0.24 - y)
                    });
                    for (p, limits) in pair.iter_mut().zip(margins) {
                        p.low.y = (-0.086f32).max(-limits.x);
                        p.high.y = 0.086f32.min(limits.y);
                        p.travel = Vec2::new(0.112, -0.148 * (p.at.y * p.forward.x + 0.039));
                        p.high.x = p.travel.x;
                    }
                    traffic.resolve_with_clearance(&mut pair, 3, &margins);
                    for p in &mut pair {
                        p.at = p.world();
                        assert!((-0.711..=0.241).contains(&(p.at.y * p.forward.x)));
                    }
                    assert!(pair[0].at.distance(pair[1].at) > 0.849, "{pair:?}");
                }
                assert!(pair.iter().all(|b| b.forward.x * b.at.x > 3.), "{pair:?}");
            }
        }
    }
    #[test]
    fn decks_and_distant_groups_are_independent() {
        let mut pair = [walk(-0.21, 1.), walk(0.21, -1.), walk(-20000., 1.)];
        pair[0].feet = 2.5;
        Traffic::default().resolve(&mut pair, 3);
        assert!(pair.iter().all(|b| b.travel == Vec2::X * 0.139));
    }
}
