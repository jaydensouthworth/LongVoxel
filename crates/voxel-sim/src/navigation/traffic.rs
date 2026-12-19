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
    /// `low` should not exceed `high` in either coordinate. A caller
    /// whose corridor has just narrowed past a walker can produce a
    /// pair the wrong way round (the least it must move is more than
    /// the most it may); the solver then holds that coordinate at the
    /// middle of the two rather than fail.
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
    fn yielding(&self) -> bool {
        self.inverse_mass > 0.
            && self.travel.x <= 0.
            && (self.travel.x < 0. || self.travel.y.abs() > 0.045)
    }

    #[inline]
    fn brake_before(&mut self, leader: &mut Self, push: Vec2) {
        let before = self.travel;
        self.shift(push);
        // A follower backing up against an end stop may not have
        // enough room. Return the clipped component to the leader.
        if leader.inverse_mass > 0. && self.travel.x <= self.low.x && self.low.x > -0.035 {
            let used = self.forward.rotate(self.travel - before);
            if (push - used).length_squared() > 1e-6 {
                leader.shift(used - push);
            }
        }
    }

    #[inline]
    fn shift(&mut self, v: Vec2) {
        let local = Vec2::new(self.forward.dot(v), self.forward.perp_dot(v));
        self.travel = (self.travel + local).clamp(self.low, self.high);
    }
}

/// A shared passing side for two opposing walkers. Each uses their
/// own left or their own right. The answer is invariant to swap order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    Left,
    Right,
}

impl Pass {
    /// Project the combined remaining clearance (left, right) and
    /// separation onto the common lateral axis. Returns a side only
    /// if only one bank has room to reliably pass at this width.
    /// A look-ahead controller can use this same choice before contact.
    pub fn required(
        forward: Vec2,
        other_forward: Vec2,
        to_other: Vec2,
        room: Vec2,
        radii: f32,
    ) -> Option<Pass> {
        Self::select(forward, other_forward, to_other, room, radii, false)
    }

    fn select(
        forward: Vec2,
        other_forward: Vec2,
        to_other: Vec2,
        room: Vec2,
        radii: f32,
        contact: bool,
    ) -> Option<Pass> {
        if forward.dot(other_forward) >= -0.66 {
            return None;
        }
        let axis = (forward - other_forward) * 0.5;
        let gap = -axis.perp_dot(to_other);
        let open = room * axis.length_squared();
        let need = radii * axis.length();
        let left = open.x - gap - need;
        let right = open.y + gap - need;
        if left < 0. || right < 0. {
            return if left >= 0. {
                Some(Pass::Left)
            } else if right >= 0. {
                Some(Pass::Right)
            } else {
                None
            };
        }
        // A few centimetres of taper between consecutive steps can
        // otherwise flip the only possible pass into a right-of-way
        // choice and back again forever. Leave a shoulder's movement
        // in reserve when a wider bank is available.
        if left.min(right) < 0.068 && (left - right).abs() > 0.11 {
            return Some(if left > right {
                Pass::Left
            } else {
                Pass::Right
            });
        }
        // In contact, preserve an established side until abreast.
        // Normal route centring can cancel a sidestep against a kerb.
        if contact
            && axis.length_squared() >= 0.9
            && axis.dot(to_other) > 0.
            && gap.abs() >= radii * 0.26
        {
            return Some(if gap > 0. { Pass::Right } else { Pass::Left });
        }
        None
    }

    // A near-bank request can cancel the slide every frame. While
    // changing sides reserve the lateral step itself. Make only as
    // much room lengthwise as necessary to cross without overlap.
    fn apply(self, a: &mut Step, b: &mut Step, range: f32) {
        let direction = match self {
            Pass::Left => -1.,
            Pass::Right => 1.,
        };
        let axis = (a.forward - b.forward).normalize();
        let d = a.at - b.at;
        let gap = axis.perp_dot(d) * direction;
        let ahead = -axis.dot(d);
        if gap < 0. && ahead >= 0. {
            let back = (0.5 * (ahead - range - 0.005)).min(0.);
            a.travel.x = back.clamp(a.low.x, a.high.x);
            b.travel.x = back.clamp(b.low.x, b.high.x);
        }
        let request = (range + 0.005 - gap).clamp(0., 0.095);
        for step in [a, b] {
            step.travel.y =
                (direction * request.max(direction * step.travel.y)).clamp(step.low.y, step.high.y);
        }
    }
}

/// Spatial hash and scratch storage. Reuse for subsequent steps. No memory
/// is proportional to the area between two distant groups of people.
#[derive(Default)]
pub struct Traffic {
    neighbours: super::Proximity,
    pairs: Vec<(u32, u32)>,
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
        self.resolve_contacts(steps, iterations, space, |_, _, _| {});
    }

    /// As [Self::resolve_with_clearance], also report each first-pass
    /// contact *after* attempts to steer clear. The vector points away
    /// from the second participant, with length equal to their closing
    /// distance along the contact normal in this step. Solver repairs
    /// of an existing overlap at rest do not produce impacts.
    pub fn resolve_contacts(
        &mut self,
        steps: &mut [Step],
        iterations: usize,
        space: &[Vec2],
        mut touch: impl FnMut(usize, usize, Vec2),
    ) {
        if steps.is_empty() {
            return;
        }
        let mut reach = 0f32;
        for s in steps.iter_mut() {
            // Limits the wrong way round would panic in every clamp
            // below (and did, in a street whose width changed under a
            // walker at the kerb). Meet in the middle.
            let middle = 0.5 * (s.low + s.high);
            let wrong = s.low.cmpgt(s.high);
            s.low = Vec2::select(wrong, middle, s.low);
            s.high = Vec2::select(wrong, middle, s.high);
            s.travel = s.travel.clamp(s.low, s.high);
            reach = reach.max(s.radius + s.low.abs().max(s.high.abs()).length());
        }
        if reach <= 0. || iterations == 0 {
            return;
        }
        self.pairs.clear();
        let pairs = &mut self.pairs;
        self.neighbours.pairs(
            steps,
            2. * reach,
            |s| Some(s.at),
            |i, j| {
                let a = &steps[i];
                let b = &steps[j];
                if a.feet < b.feet + b.height
                    && b.feet < a.feet + a.height
                    && a.inverse_mass + b.inverse_mass > 0.
                {
                    pairs.push((i as u32, j as u32));
                }
            },
        );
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
                // A pedestrian deliberately backing around someone
                // has already chosen a gap. Resolve collisions normally,
                // but do not cancel a retreat with a passing suggestion.
                if pass == 0
                    && d.length_squared() < (range + 0.24).powi(2)
                    && !a.yielding()
                    && !b.yielding()
                {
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
                    let forced =
                        if (i as usize) < space.len() && a.inverse_mass > 0. && b.inverse_mass > 0.
                        {
                            Pass::select(
                                a.forward,
                                b.forward,
                                b.at - a.at,
                                space[i as usize] + space[j as usize],
                                range,
                                true,
                            )
                        } else {
                            None
                        };
                    if let Some(side) = forced {
                        side.apply(a, b, range);
                    } else {
                        let pass_left = across < -range * 0.26
                            || (across < 0.02 && right < 0.01 && left > 0.04);
                        let slide = (0.22 * margin).min(0.095) * if pass_left { -1. } else { 1. };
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
                if pass == 0 {
                    let separation = a.at - b.at;
                    let normal = d.try_normalize().or_else(|| separation.try_normalize());
                    if let Some(n) = normal {
                        let closing = (separation - d).dot(n);
                        if closing > 0. {
                            touch(i as usize, j as usize, n * closing);
                        }
                    }
                }
                settled &= push.length_squared() < 0.000004;
                // In the same file, let the follower brake. Splitting
                // the correction pushes a queue forward into a blockage
                // and requires a quadratic number of passes to settle.
                if a.forward.dot(b.forward) > 0.78 {
                    let longitudinal = a.forward.dot(d);
                    if longitudinal * longitudinal > 0.55 * d2 {
                        if longitudinal < 0. && a.inverse_mass > 0. {
                            a.brake_before(b, push);
                            continue;
                        }
                        if longitudinal > 0. && b.inverse_mass > 0. {
                            b.brake_before(a, -push);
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
    #[test]
    fn contact_reports_relative_motion_once_in_world_space() {
        let mut steps = [walk(0., 1.), walk(0.72, -1.)];
        for s in &mut steps {
            s.low.y = 0.;
            s.high.y = 0.;
        }
        let mut contacts = Vec::new();
        let mut traffic = Traffic::default();
        traffic.resolve_contacts(&mut steps, 6, &[], |i, j, impulse| {
            assert!(impulse.dot(steps_at(i) - steps_at(j)) > 0.);
            contacts.push(impulse.length());
        });
        fn steps_at(i: usize) -> Vec2 {
            Vec2::X * (i as f32 * 0.72)
        }
        assert_eq!(contacts.len(), 1);
        assert!((contacts[0] - 0.278).abs() < 1e-5);
        steps[1].at.x = 0.4;
        for s in &mut steps { s.travel = Vec2::ZERO; }
        traffic.resolve_contacts(&mut steps, 6, &[], |_, _, _| panic!("stationary pair"));
    }

    #[test]
    fn limits_the_wrong_way_round_meet_in_the_middle() {
        // Two walkers abreast, close enough to push each other. One
        // is 0.14 m outside its corridor and may move 0.09 m a tick.
        let mut steps = [walk(0., 1.), walk(0.3, 1.)];
        steps[1].at = Vec2::new(0., 0.5);
        steps[0].low.y = -0.09;
        steps[0].high.y = -0.14;
        Traffic::default().resolve_with_clearance(&mut steps, 4, &[]);
        assert!((steps[0].travel.y + 0.115).abs() < 1e-6, "{:?}", steps[0].travel);
        assert!(steps.iter().all(|s| s.travel.is_finite()));
    }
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
    fn end_of_lane_limits_how_far_a_queue_can_back_up() {
        for order in [false, true] {
            let mut front = walk(0.64, 1.);
            front.travel.x = -0.085;
            let mut next = walk(0., 1.);
            next.low.x = -0.014;
            next.travel.x = 0.;
            let mut pair = if order { [next, front] } else { [front, next] };
            Traffic::default().resolve(&mut pair, 4);
            assert!((pair[0].world().distance(pair[1].world()) - 0.64).abs() < 0.0001);
            assert!(pair.iter().all(|s| (s.travel.x + 0.014).abs() < 1e-5));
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
    fn lateral_requests_do_not_cancel_a_required_pass() {
        // Start on the right with a route planner trying to use that
        // much closer bank. Only the left has room for two shoulders.
        for reverse in [false, true] {
            let mut pair = [walk(-0.51, 1.), walk(0.51, -1.)];
            if reverse {
                pair.reverse();
            }
            let mut solver = Traffic::default();
            for p in &mut pair {
                p.radius = 0.38;
                p.at.y = p.forward.x * 0.27;
            }
            let mut closest = f32::MAX;
            for _ in 0..62 {
                let edges = pair.map(|p| {
                    let y = p.at.y * p.forward.x;
                    Vec2::new(y + 0.51, 0.27 - y)
                });
                for (p, free) in pair.iter_mut().zip(edges) {
                    p.low.y = (-0.086f32).max(-free.x);
                    p.high.y = 0.086f32.min(free.y);
                    p.travel = Vec2::new(0.115, 0.086);
                }
                solver.resolve_with_clearance(&mut pair, 3, &edges);
                for p in &mut pair {
                    p.at = p.world();
                    assert!((-0.511..=0.271).contains(&(p.at.y * p.forward.x)));
                }
                closest = closest.min(pair[0].at.distance(pair[1].at));
            }
            assert!(pair.iter().all(|p| p.forward.x * p.at.x > 2.), "{pair:?}");
            assert!(closest > 0.74, "{closest}");
        }
    }
    #[test]
    fn stalled_counterflow_can_pass_with_either_bank_open() {
        // Opposite door-to-shop routes overlap at a pinch point.
        // One pedestrian is against the kerb, the other keeps turning
        // back into that pedestrian under pressure from the queue.
        for reverse in [false, true] {
            let mut pair = [walk(0., 1.), walk(0.421, -1.)];
            pair[1].at.y = -0.243;
            if reverse {
                pair.reverse();
            }
            let mut solver = Traffic::default();
            for _ in 0..32 {
                let edges = pair.map(|p| {
                    if p.forward.x > 0. {
                        Vec2::new(0.48 + p.at.y, -p.at.y)
                    } else {
                        Vec2::new(0.716 - p.at.y, 0.716 + p.at.y)
                    }
                });
                for (p, free) in pair.iter_mut().zip(edges) {
                    p.radius = 0.243;
                    p.low.y = (-0.086f32).max(-free.x);
                    p.high.y = 0.086f32.min(free.y);
                    p.travel = if p.forward.x > 0. {
                        Vec2::new(0.021, 0.086)
                    } else {
                        Vec2::new(0.025, -0.062)
                    };
                }
                solver.resolve_with_clearance(&mut pair, 4, &edges);
                for p in &mut pair {
                    p.at = p.world();
                }
                assert!(pair[0].at.distance(pair[1].at) > 0.479);
            }
            assert!(
                pair.iter().all(|p| p.forward.x * (p.at.x - 0.21) > 0.1),
                "{pair:?}"
            );
        }
    }
    #[test]
    fn a_centimetre_of_taper_does_not_reverse_a_shared_pass() {
        for (d, room) in [
            (Vec2::new(0.426, -0.19), Vec2::new(1.82, 0.274)),
            (Vec2::new(0.471, -0.017), Vec2::new(1.65, 0.46)),
        ] {
            for f in [-Vec2::X, Vec2::X] {
                assert_eq!(
                    Pass::required(f, -f, f.rotate(d), room, 0.467),
                    Some(Pass::Left)
                );
            }
        }
    }
    #[test]
    fn stepping_back_for_a_wider_pass_preserves_the_chosen_side() {
        for sign in [-1., 1.] {
            let mut walker = walk(0., 1.);
            walker.travel = Vec2::new(-0.051, sign * 0.078);
            let mut other = walk(0.704, -1.);
            other.at.y = 0.16 * sign;
            other.travel = Vec2::ZERO;
            other.inverse_mass = 0.;
            let mut pair = [walker, other];
            Traffic::default().resolve(&mut pair, 4);
            assert_eq!(pair[0].travel, walker.travel);
            // A voluntary retreat must still stop at a solid obstacle.
            other.at = -Vec2::X * (walker.radius + other.radius);
            pair = [walker, other];
            Traffic::default().resolve(&mut pair, 4);
            assert!(pair[0].world().distance(other.at) > 0.639);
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
