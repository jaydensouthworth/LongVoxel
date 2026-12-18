//! Footfall planning for upright characters. Feed it the displacement
//! accepted by navigation, including avoidance, in the horizontal plane.
//! One plan per active character. There is no history per rendered frame.
//!
//! A foot stays fixed relative to the world from heel strike to toe-off.
//! Only the other foot can move to a new target. This works on bends, when
//! yielding sideways and when turning in place. The caller supplies the
//! ground heights and joint solve at the level of detail it needs.
use glam::Vec2;

/// A footprint in the ground plane. Yaw increases from +X toward +Y.
/// In a character's local frame X faces forwards and Y faces right.
#[derive(Clone, Copy, Debug, Default)]
pub struct Print {
    pub offset: Vec2,
    pub yaw: f32,
}

impl Print {
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            offset: self.offset.lerp(other.offset, t),
            yaw: self.yaw + difference(other.yaw, self.yaw) * t,
        }
    }
}

/// Metres. Foot order is left, right. The resting offsets can be
/// asymmetric, for example when leaning on a stick.
#[derive(Clone, Copy, Debug)]
pub struct Stride {
    pub rest: [Print; 2],
    /// Distance between successive contacts of the same foot at this
    /// person's comfortable walking pace.
    pub cycle: f32,
    /// Lateral offset from the centre of travel.
    pub half_track: f32,
}

impl Stride {
    /// The pace at which `cycle` applies. Builds of different size walk
    /// alike at the same Froude number, so it grows with the square root
    /// of the stride. An adult covering 1.42 m a cycle walks at 1.3 m/s.
    pub fn comfortable_speed(&self) -> f32 {
        1.091 * self.cycle.sqrt()
    }

    /// Distance covered by one cycle at a steady ground speed. A walker
    /// who slows down takes shorter steps as well as fewer of them. The
    /// stride follows roughly the 0.42 power of speed.
    pub fn cycle_at(&self, speed: f32) -> f32 {
        let pace = (speed / self.comfortable_speed()).clamp(0.12, 1.72);
        self.cycle * pace.powf(0.42)
    }

    /// Seconds from one heel strike to the opposite one. A slow shuffle
    /// still swings each leg within its pendulum period.
    pub fn step_time(&self, speed: f32) -> f32 {
        let longest = 0.82 * self.cycle.sqrt();
        (0.5 * self.cycle_at(speed) / speed.max(0.01)).min(longest)
    }
}

/// The interval between two placements of one sole. Offsets are from
/// the interpolated root, expressed on the world axes.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub start: Print,
    pub end: Print,
    /// When the destination moves during this tick, interpolate the
    /// heights of the two marks as well. Sampling terrain under the
    /// moving target can produce an abrupt change at a stair riser.
    pub correction: Option<(Print, Print, f32)>,
    /// Fraction of a complete step, including the roll on each end.
    /// Zero for a planted foot.
    pub progress: f32,
    /// Reduced on short steps and pivots.
    pub weight: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Balance {
    pub feet: [Step; 2],
    /// Left heel strike to left heel strike, in cycles.
    pub phase: f32,
    /// Weight shift and counter-swing. Fades only after coming to rest.
    pub amount: f32,
    /// Signed turn rate, radians/second, and recovery into a resting
    /// pose. Both interpolate across ticks independently of foot phase.
    pub turn: f32,
    pub rest: f32,
    /// Smoothed ground acceleration in metres per second squared.
    pub acceleration: Vec2,
    /// Smoothed ground velocity in metres per second.
    pub velocity: Vec2,
    /// Length of the cycle now being walked, in metres. A resting
    /// figure reports its comfortable stride.
    pub cycle: f32,
    /// Add to the linearly interpolated pelvis only. Leave the prints
    /// in place. Zero at either end of the tick.
    pub offset: Vec2,
    /// Add to the linearly interpolated heading before transforming
    /// the marks into local space. Radians.
    pub yaw: f32,
}

/// Seconds until a root moving at `pace` has left a planted sole, at
/// `support` from it now, farther off than `reach`. Zero when it
/// already has, or never comes within it.
///
/// The distance is taken whichever way the sole lies. Measured only
/// along the course, a sole planted before a sharp corner still looked
/// close after it: the root had gone off to one side, the other leg
/// finished its swing at leisure, and the planted one was left most of
/// a metre away with the hip pulled down to reach it.
fn room(support: Vec2, pace: Vec2, reach: f32) -> f32 {
    let v = pace.length_squared();
    if v < 1e-8 {
        return f32::INFINITY;
    }
    let b = support.dot(pace);
    let c = support.length_squared() - reach * reach;
    let d = b * b - v * c;
    if d <= 0. {
        return 0.;
    }
    ((b + d.sqrt()) / v).max(0.)
}

/// Fixed tick footprint controller. All offsets are local to the last
/// interval. It therefore keeps its precision on arbitrarily long walks.
#[derive(Clone, Copy, Debug)]
pub struct Footsteps {
    marks: [Print; 2],
    goal: Print,
    last_goal: Print,
    side: usize,
    start: f32,
    finish: f32,
    moving: bool,
    amount: [f32; 2],
    turn: [f32; 2],
    rest: [f32; 2],
    delta: Vec2,
    tangent: Vec2,
    angular: f32,
    prior_turn: f32,
    velocity: Vec2,
    pace: [Vec2; 2],
    acceleration: [Vec2; 2],
    cadence: f32,
    cycle: [f32; 2],
    error: f32,
    // Timing left over at the two double-support boundaries, in
    // fractions of this step. Sole exchanges stay deterministic at
    // tick boundaries. The swing and trunk use the continuous clock.
    timing: [f32; 2],
    weight: f32,
}

fn difference(a: f32, b: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let d = a - b;
    if d.abs() <= PI {
        d
    } else {
        (d + PI).rem_euclid(TAU) - PI
    }
}

impl Footsteps {
    pub fn standing(stride: Stride, heading: f32) -> Self {
        let dir = Vec2::from_angle(heading);
        let marks = stride.rest.map(|p| Print {
            offset: dir.rotate(p.offset),
            yaw: p.yaw + heading,
        });
        Self {
            marks,
            goal: marks[0],
            last_goal: marks[0],
            side: 0,
            start: 0.,
            finish: 0.,
            moving: false,
            amount: [0.; 2],
            turn: [0.; 2],
            rest: [1.; 2],
            delta: Vec2::ZERO,
            tangent: Vec2::ZERO,
            angular: 0.,
            prior_turn: 0.,
            velocity: Vec2::ZERO,
            pace: [Vec2::ZERO; 2],
            acceleration: [Vec2::ZERO; 2],
            cadence: 0.,
            cycle: [stride.cycle; 2],
            error: 0.,
            timing: [0.; 2],
            weight: 0.,
        }
    }

    /// Update once, after resolving collisions. Pass the current facing
    /// and the displacement from the preceding tick, never the intended
    /// velocity. For teleports start a fresh plan at the destination.
    pub fn advance(
        &mut self,
        stride: Stride,
        displacement: Vec2,
        heading: f32,
        turn: f32,
        dt: f32,
    ) {
        debug_assert!(dt > 0. && stride.cycle > 0.);
        let landed = self.moving && self.finish >= 1.;
        if landed {
            self.marks[self.side] = self.goal;
            self.moving = false;
            self.side ^= 1;
            self.start = 0.;
            self.finish = 0.;
        }
        for p in &mut self.marks {
            p.offset -= self.delta;
        }
        self.goal.offset -= self.delta;
        self.last_goal = self.goal;
        // Carry the previous tangent across a simulation boundary.
        // Use actual displacement again by the end of this tick, so a
        // late avoidance correction never accumulates a position error.
        self.tangent = self.delta - displacement;
        self.angular = self.prior_turn - turn;
        self.prior_turn = turn;
        self.delta = displacement;
        let towards = Vec2::from_angle(heading);
        let pace = displacement / dt;
        let speed = pace.length();
        let size = stride.cycle;
        let accel = (pace - self.velocity) / dt;
        self.acceleration = [
            self.acceleration[1],
            self.acceleration[1].lerp(accel.clamp_length_max(5.), (dt * 5.).min(1.)),
        ];
        self.velocity = self.velocity.lerp(pace, (dt * 7.8).min(1.));
        self.pace = [self.pace[1], self.velocity];
        let natural = stride.cycle_at(speed);
        self.cycle = [
            self.cycle[1],
            self.cycle[1] + (natural - self.cycle[1]) * (dt * 4.).min(1.),
        ];
        self.amount[0] = self.amount[1];
        let turning = (turn.abs() / dt * 0.247).min(1.);
        let pace_ratio = (speed / size).min(2.8);
        let effort = (pace_ratio * 1.12).clamp(0., 1.).max(turning * 0.45);
        self.amount[1] += (effort - self.amount[1]).clamp(-dt * 2.25, dt * 3.25);
        self.turn[0] = self.turn[1];
        self.turn[1] += (turn / dt - self.turn[1]) * (dt * 6.43).min(1.);
        self.rest[0] = self.rest[1];
        // A trailing hand settles only after the body has come to
        // rest. A brief give-way in a crowd isn't an idle pose.
        let target = if effort > 0.12 {
            0.
        } else {
            1. - self.amount[1]
        };
        self.rest[1] += (target - self.rest[1]).clamp(-2.68 * dt, 0.98 * dt);
        let forward = towards.dot(pace);
        let lateral = towards.perp_dot(pace);
        // Shorter, quicker passes around a corner or a step backwards.
        let motion = (pace_ratio * 4.2).min(1.).max(turning);
        // The step a person would take at this speed on a straight
        // course. Sidling, backing and turning are quicker than that.
        let longest = 0.82 * size.sqrt();
        let natural = stride.step_time(speed);
        let hurried = turning
            .max(lateral.abs() / size * 1.07)
            .max(-forward / size * 0.97)
            .max(0.01);
        let desired = natural
            .min(0.365 / hurried)
            .clamp(0.225, 0.38 + motion * (longest - 0.38));
        let side_step = (lateral.abs() / speed.max(0.26)).powi(2);
        // A turn is taken in short open steps. Otherwise the planted
        // leg is twisted through most of a right angle before the
        // leading heel can take weight.
        let pivot = turning * (1. - 0.78 * pace_ratio.min(1.));
        let duration = desired
            .min(longest - (longest - 0.328) * side_step)
            .min(0.32 + (longest - 0.32) * (1. - pivot * 1.83).max(0.));
        let direction = (self.velocity + pace) * 0.5;
        let advance = direction * duration;
        let home = |i: usize| Print {
            offset: displacement + towards.rotate(stride.rest[i].offset),
            yaw: heading + stride.rest[i].yaw,
        };
        let away = |i: usize| {
            let d = self.marks[i].offset - home(i).offset;
            let phi = difference(self.marks[i].yaw, home(i).yaw);
            d.length_squared() + (phi * size * 0.097).powi(2)
        };
        if !self.moving {
            let a = away(0);
            let b = away(1);
            if a.max(b) < (size * 0.024).powi(2) && speed < size * 0.081 && turning < 0.09 {
                self.error = 0.;
                self.timing = [0.; 2];
                return;
            }
            // Step out on the turning side. When coming to a halt
            // reposition the foot furthest from its resting place first.
            if !landed || self.amount[0] == 0. {
                self.side = if lateral.abs() > 0.27 * speed.max(0.14) {
                    usize::from(lateral > 0.)
                } else if turn.abs() > 0.103 {
                    usize::from(turn > 0.)
                } else if speed > size * 0.16 {
                    usize::from((self.marks[1].offset - self.marks[0].offset).dot(pace) < 0.)
                } else {
                    usize::from(b > a)
                };
            }
            self.moving = true;
            self.finish = 0.;
            // Bound tick quantisation without having two swings
            // active at once. Both soles bear weight at the join.
            let mut ticks = ((duration + self.error) / dt).round().max(1.);
            // During a standing start only half the usual travel is
            // available behind the hip. Land sooner than the cruise
            // cadence instead of forcing a crouch on the rear leg.
            if speed > size * 0.14 {
                let support = self.marks[self.side ^ 1].offset;
                let behind = 0.273 + 0.118 * (forward / speed).max(0.);
                let left = room(support, pace, size * behind);
                // (No step is quicker than 0.22 s, however late: at
                // 0.16 s the knee of a figure rounding a corner went
                // at more than nine metres a second.)
                let limit = (left / dt + 0.08).floor().max((0.218 / dt).ceil().max(1.));
                ticks = ticks.min(limit);
            }
            // Walking out of a pivot is the worst case for the
            // supporting leg. Its sole still points along the old
            // bearing. Change feet before it takes a whole radian
            // of rotation as well as the forward displacement.
            if turn.abs() > 0.001 && speed > size * 0.2 {
                let swing = (0.977 / turn.abs()).floor().max((0.20 / dt).ceil());
                ticks = ticks.min(swing);
            }
            if pivot > 0.43 {
                ticks = ticks.min((0.312 / dt).floor().max(2.));
            }
            self.cadence = ticks.recip();
            // At either end of the swing, both feet are in contact
            // for roughly a tenth of a step. Borrow that time instead
            // of switching the angular velocity of every joint.
            let requested = duration + self.error;
            let miss = requested - ticks * dt;
            let correct = miss.abs() <= dt * 0.501 && speed > size * 0.23 && pivot < 0.36;
            self.error = if correct { miss } else { 0. };
            self.timing = [
                self.timing[1],
                (-self.error / duration).clamp(-0.092, 0.092),
            ];
        } else {
            // Conditions changed with a foot in the air. A walker who
            // brakes, turns or is pushed aside finishes a leisurely
            // step sooner instead of twisting on the planted sole.
            let mut quick = 0.8 * dt / duration;
            // One who speeds up runs out of ground behind the hip
            // before a step planned at the slower pace would land.
            if speed > size * 0.14 {
                let support = self.marks[self.side ^ 1].offset;
                let behind = 0.273 + 0.118 * (forward / speed).max(0.);
                let ticks = (room(support, pace, size * behind) / dt).max(1.);
                quick = quick.max((1. - self.finish) / ticks);
            }
            if quick > self.cadence {
                self.cadence = quick.min(1.);
                self.error = 0.;
            }
        }
        self.start = self.finish;
        self.finish = (self.start + self.cadence).min(1.);
        if self.finish > 0.9999 {
            self.finish = 1.;
        }

        // The early part of the swing tracks changes in course. Leave
        // the landing in place during the final approach to the ground.

        let i = self.side;
        let sign = 2. * i as f32 - 1.;
        let predict = (1. - self.finish - self.timing[1]).max(0.) / self.cadence * dt;
        let aim = heading + (turn * (predict / dt + 0.63 + pivot * 0.83)).clamp(-1.1, 1.1);
        let across = Vec2::from_angle(aim).perp() * sign;
        let spread = stride.half_track * (1. + 0.28 * turning + 0.56 * pivot);
        let toe = sign * (0.086 + turning * 0.092);
        let drive = (across.dot(direction) / speed.max(size * 0.23)).clamp(0., 1.);
        // A heel meets the ground slightly before the swing ends.
        // Leave enough of the stride behind the pelvis to extend
        // the stance leg and push off, even with a short final step.
        let lead = 0.49 - 0.108 * (forward / speed.max(0.15)).max(0.);
        let offset = direction * predict + advance * (lead + drive * 0.385);
        let mut mark = home(i).lerp(
            Print {
                offset: displacement + offset + across * spread,
                yaw: aim + toe,
            },
            motion,
        );
        // At a lateral pass keep the trailing shoe on its own side
        // of the supporting one and don't exceed the available reach.
        let support = self.marks[i ^ 1].offset;
        let overlap = stride.half_track * 1.52 - (mark.offset - support).dot(across);
        if overlap > 0. {
            mark.offset += across * overlap;
        }
        let center = displacement + pace * predict;
        mark.offset = center + (mark.offset - center).clamp_length_max(size * 0.289);
        if self.start == 0. {
            self.last_goal = mark;
            let d = self.marks[i].offset.distance(mark.offset);
            self.weight = (d / size * 1.31).clamp(0.22, 1.) * (1. - side_step * 0.41);
            self.goal = mark;
        } else {
            let previous = self.last_goal;
            let excess = (previous.offset - center).length() - size * 0.277;
            let adjust = (1. - self.start * 1.40).clamp(0., 1.);
            let mut next = previous.lerp(mark, adjust);
            // A collision or a stop can invalidate the remaining
            // stride. Don't let the heel drag the hip down to reach a
            // step planned for a root that is no longer advancing.
            let mut take = adjust;
            if excess > 0. {
                let over = previous.offset.distance(mark.offset).max(0.001);
                take = (excess / over).clamp(adjust, 1.);
            }
            // Nor is a sole put down behind a root that has set off
            // since the swing began: that leaves the other leg at
            // full stretch before it has taken a step. (At a steady
            // walk the landing is a fifth of a stride ahead.)
            if speed > size * 0.14 {
                let lag = (center - previous.offset).dot(pace) / speed;
                take = take.max(((lag - size * 0.04) / (size * 0.12)).clamp(0., 1.));
            }
            if take > adjust {
                next = previous.lerp(mark, take);
            }
            self.goal = next;
        }
    }

    /// Sample at the same fraction used to interpolate root position.
    pub fn sample(&self, alpha: f32) -> Balance {
        let t = alpha.clamp(0., 1.);
        let u = self.start + (self.finish - self.start) * t;
        let [lo, hi] = self.timing;
        let phase = u + (lo + (hi - lo) * u);
        // Remap only where the heel or the toe is stationary. The
        // target sole leaves at 12.8% and touches down again at 90.1%.
        let progress = if phase < 0.112 {
            u * (1. + hi - lo) * 0.112 / (0.112 - lo)
        } else if phase > 0.902 {
            1. - (1. - u) * (1. + hi - lo) * 0.098 / (0.098 + hi)
        } else {
            phase
        };
        let at = |mut p: Print| {
            p.offset -= self.delta * t;
            p
        };
        // Hermite basis for the incoming derivative. This bends the
        // path of the hips without sliding either point of support.
        let carry = t * (1. - t) * (1. - t);
        Balance {
            offset: self.tangent * carry,
            yaw: self.angular * carry,
            feet: std::array::from_fn(|i| {
                let start = at(self.marks[i]);
                if self.moving && i == self.side {
                    let f = t * t * (3. - 2. * t);
                    let adjust = self.last_goal.offset != self.goal.offset
                        || self.last_goal.yaw != self.goal.yaw;
                    Step {
                        start,
                        end: at(self.last_goal.lerp(self.goal, f)),
                        progress: progress.clamp(0., 1.),
                        weight: self.weight,
                        correction: adjust.then(|| (at(self.last_goal), at(self.goal), f)),
                    }
                } else {
                    Step {
                        start,
                        end: start,
                        progress: 0.,
                        weight: 0.,
                        correction: None,
                    }
                }
            }),
            phase: ((phase + self.side as f32 + 1.) * 0.5 + 0.043).fract(),
            amount: self.amount[0] + (self.amount[1] - self.amount[0]) * t,
            turn: self.turn[0] + (self.turn[1] - self.turn[0]) * t,
            rest: self.rest[0] + (self.rest[1] - self.rest[0]) * t,
            acceleration: self.acceleration[0].lerp(self.acceleration[1], t),
            velocity: self.pace[0].lerp(self.pace[1], t),
            cycle: self.cycle[0] + (self.cycle[1] - self.cycle[0]) * t,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PERSON: Stride = Stride {
        cycle: 1.344,
        half_track: 0.077,
        rest: [
            Print {
                offset: Vec2::new(0.04, -0.145),
                yaw: -0.3,
            },
            Print {
                offset: Vec2::new(-0.04, 0.145),
                yaw: 0.3,
            },
        ],
    };
    #[test]
    fn steps_open_in_both_directions_during_an_about_face() {
        let dt = 0.09375;
        for sign in [-1., 1.] {
            let mut plan = Footsteps::standing(PERSON, 0.);
            let mut yaw = 0.;
            let mut narrow = 1f32;
            let mut spin = 0f32;
            let mut gap = 1f32;
            for tick in 0..72 {
                let speed = match tick {
                    0..=2 => 0.,
                    3..=6 => (tick - 2) as f32 * 0.25,
                    7..=26 => 1.,
                    27..=30 => (30 - tick) as f32 * 0.25,
                    49..=52 => (tick - 48) as f32 * 0.25,
                    _ => 0.,
                };
                // A little over a second to reverse course at rest.
                let turn = sign
                    * match tick {
                        36 | 48 => 0.096,
                        37 | 47 => 0.19,
                        38..=46 => (std::f32::consts::PI - 0.572) / 9.,
                        _ => 0.,
                    };
                let delta = Vec2::from_angle(yaw) * (speed * PERSON.cycle * dt);
                plan.advance(PERSON, delta, yaw + turn, turn, dt);
                let s = plan.sample(1.);
                yaw += turn;
                let pos = s.feet.map(|f| {
                    let t = ((f.progress - 0.128) / 0.773).clamp(0., 1.);
                    let p = f.start.lerp(f.end, t * t * (3. - 2. * t));
                    (
                        Vec2::from_angle(-yaw).rotate(p.offset),
                        difference(p.yaw, yaw),
                    )
                });
                let across = pos[1].0 - pos[0].0;
                if (30..=50).contains(&tick) {
                    narrow = narrow.min(across.y);
                    gap = gap.min(across.length());
                    spin = spin.max(pos[0].1.abs().max(pos[1].1.abs()));
                }
            }
            assert!(
                narrow > 0.092 && spin < 1.54 && gap > 0.14,
                "foot crosses the stance leg: {narrow} lateral, {gap} apart, {spin} rad"
            );
        }
    }
    #[test]
    fn support_is_stationary_between_ticks() {
        for hz in [10.666667, 20., 60.] {
            let dt = 1. / hz;
            let mut plan = Footsteps::standing(PERSON, 0.);
            let mut pos = Vec2::ZERO;
            let mut heading = 0.;
            let mut last = plan.sample(1.);
            for n in 0..(12. * hz) as usize {
                let t = n as f32 * dt;
                let turn = match t {
                    t if t < 2. => 0.,
                    t if t < 3. => 1.57 * dt,
                    t if t < 7. => 0.,
                    t if t < 8. => 3.14 * dt,
                    _ => 0.,
                };
                heading += turn;
                let fwd = Vec2::from_angle(heading);
                let delta = dt
                    * match t {
                        t if t < 4. => fwd * 1.31,
                        t if t < 6. => fwd.perp() * 0.65,
                        t if t < 8. => Vec2::ZERO,
                        t if t < 9. => fwd * 1.53,
                        _ => Vec2::ZERO,
                    };
                plan.advance(PERSON, delta, heading, turn, dt);
                for f in [0., 0.11, 0.5, 0.79, 1.] {
                    let mut pose = plan.sample(f);
                    let mut planted = false;
                    for (i, step) in pose.feet.iter_mut().enumerate() {
                        let at = pos + delta * f;
                        assert!(step.start.offset.length() < 1.8 && step.end.offset.length() < 1.8);
                        step.start.offset += at;
                        step.end.offset += at;
                        let prev = last.feet[i];
                        let support = if prev.progress >= 1. {
                            prev.end
                        } else {
                            prev.start
                        };
                        let drift = step.start.offset.distance(support.offset);
                        if step.progress < 1. || prev.progress < 1. {
                            assert!(drift < 0.00001, "slip {drift} m at {t} + {f} on {i}");
                            assert!(difference(step.start.yaw, support.yaw).abs() < 1e-5);
                        }
                        planted |= step.progress == 0.;
                        if f == 0. {
                            assert!(
                                (prev.progress - step.progress).abs() < 0.0001
                                    || prev.progress == 1.
                            );
                            if prev.progress > 0. && prev.progress < 1. {
                                assert!(prev.end.offset.distance(step.end.offset) < 1e-5);
                            }
                        }
                    }
                    assert!(planted);
                    last = pose;
                }
                pos += delta;
            }
            assert_eq!(last.amount, 0.);
            for (p, q) in last.feet.iter().zip(PERSON.rest) {
                assert!(
                    p.progress == 0.
                        && p.start
                            .offset
                            .distance(pos + Vec2::from_angle(heading).rotate(q.offset))
                            < 0.033,
                    "failed to settle {p:?}"
                );
            }
        }
    }

    #[test]
    fn support_exchange_keeps_time_between_ticks() {
        for dt in [0.09375, 1. / 30., 1. / 60.] {
            let mut w = Footsteps::standing(PERSON, 0.);
            let velocity = Vec2::X * PERSON.cycle;
            for i in 0..(5. / dt) as i32 {
                w.advance(PERSON, velocity * dt, 0., 0., dt);
                if (i as f32) * dt < 1.4 {
                    continue;
                }
                let a = w.sample(0.);
                let b = w.sample(1.);
                let clock = (b.phase - a.phase).rem_euclid(1.);
                let period = 2. * PERSON.step_time(PERSON.cycle);
                assert!(
                    (clock - dt / period).abs() < 0.00001,
                    "tick {dt}, gait advanced {clock}"
                );
                assert!(a.offset == Vec2::ZERO && b.offset == Vec2::ZERO);
                assert!(w.sample(0.5).offset == Vec2::ZERO);
            }
            let sample = |t: f32, w: &Footsteps, d: Vec2, spin: f32| {
                let balance = w.sample(t);
                let p = t * d + balance.offset;
                glam::Vec3::new(p.x, p.y, t * spin + balance.yaw)
            };
            let mut last = (velocity * dt, 0.);
            let h = 0.001;
            for (d, spin) in [
                (Vec2::Y * 0.038, 0.238),
                (Vec2::ZERO, -0.11),
                (Vec2::ZERO, 0.),
            ] {
                let before =
                    (sample(1., &w, last.0, last.1) - sample(1. - h, &w, last.0, last.1)) / h;
                w.advance(PERSON, d, 0., spin, dt);
                let after = sample(h, &w, d, spin) / h;
                assert!(before.distance(after) < 0.001);
                last = (d, spin);
            }
        }
    }
    #[test]
    fn cadence_scales_with_reach_and_step_length() {
        for scale in [0.61, 0.84, 1., 1.17] {
            let mut stride = PERSON;
            stride.cycle *= scale;
            stride.half_track *= scale;
            for foot in &mut stride.rest {
                foot.offset *= scale;
            }
            for dt in [0.09375, 1. / 30., 1. / 144.] {
                let mut plan = Footsteps::standing(stride, 0.);
                let mut contacts = 0;
                let mut next = None;
                // Each build at its own comfortable pace, for ten of
                // its own step periods at twenty steps.
                let pace = stride.comfortable_speed();
                let advance = Vec2::X * dt * pace;
                let seconds = 20. * stride.step_time(pace);
                for _ in 0..(seconds / dt) as usize {
                    plan.advance(stride, advance, 0., 0., dt);
                    let pose = plan.sample(1.);
                    for (i, p) in pose.feet.iter().enumerate() {
                        if p.progress == 1. {
                            assert!(next.is_none_or(|m| m == i));
                            next = Some(i ^ 1);
                            contacts += 1;
                        }
                    }
                }
                assert!((19..=21).contains(&contacts), "{dt} s cadence {contacts}");
            }
        }
    }

    #[test]
    fn a_slower_walk_shortens_the_step_as_well_as_the_cadence() {
        // Adult strides and step rates measured on level ground:
        // metres per second, metres per cycle, steps per minute.
        for (speed, cycle, rate) in [
            (0.7, 1.05, 80.),
            (1.0, 1.22, 98.),
            (1.3, 1.36, 115.),
            (1.6, 1.48, 130.),
            (2.0, 1.63, 147.),
        ] {
            let found = PERSON.cycle_at(speed);
            assert!((found - cycle).abs() < 0.06, "{speed} m/s: {found} m");
            let dt = 1. / 60.;
            let mut plan = Footsteps::standing(PERSON, 0.);
            let mut contacts = 0;
            for i in 0..(24. / dt) as usize {
                plan.advance(PERSON, Vec2::X * speed * dt, 0., 0., dt);
                let pose = plan.sample(1.);
                if i as f32 * dt >= 4. {
                    contacts += pose.feet.iter().filter(|p| p.progress == 1.).count();
                    assert!((pose.cycle - found).abs() < 0.01);
                    assert!((pose.velocity.x - speed).abs() < 0.01);
                }
            }
            let measured = contacts as f32 * 3.;
            assert!(
                (measured - rate).abs() < 7.,
                "{speed} m/s: {measured} steps a minute"
            );
        }
        // Children and tall adults walk alike at the same Froude number.
        let mut child = PERSON;
        child.cycle *= 0.6;
        assert!((child.comfortable_speed() / PERSON.comfortable_speed() - 0.6f32.sqrt()).abs() < 1e-5);
    }
}
