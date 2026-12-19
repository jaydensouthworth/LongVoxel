//! Making way before meeting.
//!
//! [super::traffic] keeps bodies apart once they touch. That is not how
//! people on foot avoid each other: they see who is coming from across
//! a street, lean to one side over several paces, and are past without
//! either having broken step. Left to the contact solver alone a crowd
//! walks as if nobody could see, and every meeting is a shove.
//!
//! For each walker and each neighbour, the velocities that would bring
//! the two together within a horizon of seconds form a cone (a velocity
//! obstacle). The least change of velocity that takes the walker out of
//! it is found, and the walker takes a share of that change: half when
//! the other can be expected to take the rest, all of it when the other
//! is standing or will not give way. Each neighbour then allows a half
//! plane of velocities, and the walker takes the allowed velocity
//! nearest the one it wanted (van den Berg, Guy, Lin and Manocha,
//! "Reciprocal n-body collision avoidance", 2011). Where no velocity is
//! allowed by all, the one that breaks the worst-broken least.
//!
//! Limits that are not negotiable (a wall, the edge of a walk, how fast
//! a person can step aside) are given as half planes of their own and
//! are never relaxed. All coordinates are metres and metres a second in
//! one flat frame.
use glam::Vec2;
mod openings;
pub use openings::Openings;

/// Velocities `v` with `direction.perp_dot(point - v) <= 0` are allowed:
/// those to the left of the line through `point` along `direction`.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub point: Vec2,
    pub direction: Vec2,
}

impl Line {
    /// Allows velocities whose component along `outward` (a unit
    /// vector) is at most `most`.
    pub fn at_most(outward: Vec2, most: f32) -> Self {
        Self {
            point: outward * most,
            direction: outward.perp(),
        }
    }

    #[inline]
    fn broken_by(&self, v: Vec2) -> f32 {
        self.direction.perp_dot(self.point - v)
    }
}

/// Somebody to be made way for.
#[derive(Clone, Copy, Debug)]
pub struct Other {
    /// Where they are from the walker.
    pub offset: Vec2,
    pub velocity: Vec2,
    /// The least distance between the two centres: both radii and
    /// whatever room is kept besides.
    pub radius: f32,
    /// The walker's share of making way: a half between two who both
    /// will, one for somebody standing or unyielding.
    pub share: f32,
    /// How many seconds ahead a meeting is avoided.
    pub horizon: f32,
}

const EPSILON: f32 = 1e-5;

fn line_for(own: Vec2, o: &Other, dt: f32) -> Line {
    let position = o.offset;
    let velocity = own - o.velocity;
    let apart = position.length_squared();
    let r = o.radius;
    let (direction, change);
    if apart > r * r {
        let inverse = 1. / o.horizon.max(dt);
        // From the centre of the cone's rounded end to the velocity.
        let w = velocity - inverse * position;
        let length = w.length_squared();
        let along = w.dot(position);
        if along < 0. && along * along > r * r * length {
            // Nearest the rounded end: they would only meet late.
            let length = length.sqrt();
            let unit = w / length;
            direction = Vec2::new(unit.y, -unit.x);
            change = (r * inverse - length) * unit;
        } else {
            // Nearest one of the two sides.
            let leg = (apart - r * r).sqrt();
            direction = if position.perp_dot(w) > 0. {
                Vec2::new(
                    position.x * leg - position.y * r,
                    position.x * r + position.y * leg,
                ) / apart
            } else {
                -Vec2::new(
                    position.x * leg + position.y * r,
                    -position.x * r + position.y * leg,
                ) / apart
            };
            change = velocity.dot(direction) * direction - velocity;
        }
    } else {
        // Already nearer than they should be: apart within one step.
        let inverse = 1. / dt;
        let w = velocity - inverse * position;
        let length = w.length();
        let unit = if length > EPSILON {
            w / length
        } else if apart > EPSILON * EPSILON {
            -position.normalize()
        } else {
            Vec2::X
        };
        direction = Vec2::new(unit.y, -unit.x);
        change = (r * inverse - length) * unit;
    }
    Line {
        point: own + o.share * change,
        direction,
    }
}

/// The best point on line `i` allowed by every line before it and
/// within `radius` of rest.
fn on_line(
    lines: &[Line],
    i: usize,
    radius: f32,
    wanted: Vec2,
    as_direction: bool,
    result: &mut Vec2,
) -> bool {
    let line = lines[i];
    let along = line.point.dot(line.direction);
    let within = along * along + radius * radius - line.point.length_squared();
    if within < 0. {
        return false;
    }
    let root = within.sqrt();
    let mut left = -along - root;
    let mut right = -along + root;
    for other in &lines[..i] {
        let denominator = line.direction.perp_dot(other.direction);
        let numerator = other.direction.perp_dot(line.point - other.point);
        if denominator.abs() <= EPSILON {
            if numerator < 0. {
                return false;
            }
            continue;
        }
        let t = numerator / denominator;
        if denominator >= 0. {
            right = right.min(t);
        } else {
            left = left.max(t);
        }
        if left > right {
            return false;
        }
    }
    let t = if as_direction {
        if wanted.dot(line.direction) > 0. {
            right
        } else {
            left
        }
    } else {
        line.direction.dot(wanted - line.point).clamp(left, right)
    };
    *result = line.point + t * line.direction;
    true
}

/// The allowed velocity nearest `wanted` (or farthest along it, taken
/// as a direction). Gives the number of the first line that cannot be
/// met with those before it, or the count of lines when all are.
fn nearest(
    lines: &[Line],
    radius: f32,
    wanted: Vec2,
    as_direction: bool,
    result: &mut Vec2,
) -> usize {
    *result = if as_direction {
        wanted * radius
    } else if wanted.length_squared() > radius * radius {
        wanted.normalize() * radius
    } else {
        wanted
    };
    for i in 0..lines.len() {
        if lines[i].broken_by(*result) > 0. {
            let before = *result;
            if !on_line(lines, i, radius, wanted, as_direction, result) {
                *result = before;
                return i;
            }
        }
    }
    lines.len()
}

/// No velocity is allowed by all. From line `begin` on, take the one
/// that breaks the worst-broken line least. The first `hard` are kept.
fn least_bad(
    lines: &[Line],
    hard: usize,
    begin: usize,
    radius: f32,
    result: &mut Vec2,
    scratch: &mut Vec<Line>,
) {
    let mut distance = 0.;
    for i in begin..lines.len() {
        let line = lines[i];
        if line.broken_by(*result) <= distance {
            continue;
        }
        scratch.clear();
        scratch.extend_from_slice(&lines[..hard.min(i)]);
        for other in &lines[hard.min(i)..i] {
            let determinant = line.direction.perp_dot(other.direction);
            let point = if determinant.abs() <= EPSILON {
                if line.direction.dot(other.direction) > 0. {
                    continue;
                }
                0.5 * (line.point + other.point)
            } else {
                line.point
                    + (other.direction.perp_dot(line.point - other.point) / determinant)
                        * line.direction
            };
            let Some(direction) = (other.direction - line.direction).try_normalize() else {
                continue;
            };
            scratch.push(Line { point, direction });
        }
        let before = *result;
        let inward = Vec2::new(-line.direction.y, line.direction.x);
        if nearest(scratch, radius, inward, true, result) < scratch.len() {
            *result = before;
        }
        distance = line.broken_by(*result);
    }
}

/// Scratch for [Avoidance::velocity], kept between calls.
#[derive(Default)]
pub struct Avoidance {
    lines: Vec<Line>,
    scratch: Vec<Line>,
}

impl Avoidance {
    /// The velocity for a walker now moving at `own` that wants to move
    /// at `wanted`, no faster than `most`, among `others`. `hard` are
    /// limits that are never relaxed. `dt` is the length of a step in
    /// seconds, and how soon two already too close are parted.
    pub fn velocity(
        &mut self,
        own: Vec2,
        wanted: Vec2,
        most: f32,
        hard: &[Line],
        others: &[Other],
        dt: f32,
    ) -> Vec2 {
        self.lines.clear();
        self.lines.extend_from_slice(hard);
        self.lines
            .extend(others.iter().map(|o| line_for(own, o, dt)));
        let mut result = Vec2::ZERO;
        let met = nearest(&self.lines, most, wanted, false, &mut result);
        if met < self.lines.len() {
            least_bad(
                &self.lines,
                hard.len(),
                met,
                most,
                &mut result,
                &mut self.scratch,
            );
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 0.09375;

    #[derive(Clone, Copy)]
    struct Walker {
        at: Vec2,
        velocity: Vec2,
        goal: Vec2,
        pace: f32,
        still: bool,
    }

    fn walker(at: [f32; 2], goal: [f32; 2], pace: f32) -> Walker {
        Walker {
            at: at.into(),
            velocity: Vec2::ZERO,
            goal: goal.into(),
            pace,
            still: false,
        }
    }

    /// What a run showed: the least any two centres were apart, the
    /// most any walker moved across its own way of going, the slowest
    /// any went once under way, and the fastest any course turned.
    struct Run {
        nearest: f32,
        across: f32,
        slowest: f32,
        swing: f32,
        ends: Vec<Vec2>,
    }

    /// Walk them all for `seconds`, each a person: no faster than its
    /// pace, gathering and losing way at 2.5 m/s squared.
    fn run(mut all: Vec<Walker>, seconds: f32, walls: impl Fn(Vec2) -> Vec<Line>) -> Run {
        let mut plan = Avoidance::default();
        let mut out = Run {
            nearest: f32::INFINITY,
            across: 0.,
            slowest: f32::INFINITY,
            swing: 0.,
            ends: vec![],
        };
        let mut others = vec![];
        for tick in 0..(seconds / DT) as usize {
            let before = all.clone();
            for (i, w) in all.iter_mut().enumerate() {
                if w.still {
                    continue;
                }
                let to_goal = w.goal - w.at;
                let wanted = if to_goal.length() > 0.3 {
                    to_goal.normalize() * w.pace
                } else {
                    Vec2::ZERO
                };
                others.clear();
                for (j, o) in before.iter().enumerate() {
                    if i == j || o.at.distance(w.at) > 9. {
                        continue;
                    }
                    others.push(Other {
                        offset: o.at - w.at,
                        velocity: o.velocity,
                        radius: 0.7,
                        share: if o.still { 1. } else { 0.5 },
                        horizon: 3.,
                    });
                }
                let v = plan.velocity(w.velocity, wanted, w.pace * 1.1, &walls(w.at), &others, DT);
                let change = (v - w.velocity).clamp_length_max(2.5 * DT);
                let was = w.velocity;
                w.velocity += change;
                if tick > 12 && was.length() > 0.4 && w.velocity.length() > 0.4 {
                    out.swing = out.swing.max(was.angle_to(w.velocity).abs() / DT);
                }
                if to_goal.length() > 1.5 && tick > 12 {
                    let heading = to_goal.normalize();
                    out.across = out.across.max(w.velocity.perp_dot(heading).abs());
                    out.slowest = out.slowest.min(w.velocity.dot(heading));
                }
            }
            for w in &mut all {
                w.at += w.velocity * DT;
            }
            for i in 0..all.len() {
                for j in 0..i {
                    out.nearest = out.nearest.min(all[i].at.distance(all[j].at));
                }
            }
        }
        out.ends = all.iter().map(|w| w.at).collect();
        out
    }

    #[test]
    fn two_meeting_head_on_lean_aside_and_neither_breaks_step() {
        let r = run(
            vec![
                walker([-8., 0.], [8., 0.], 1.3),
                walker([8., 0.02], [-8., 0.02], 1.3),
            ],
            14.,
            |_| vec![],
        );
        // Past each other, never touching, at a sidestep no faster
        // than a person's, without stopping and without a jerk.
        assert!(r.ends[0].x > 7. && r.ends[1].x < -7., "{:?}", r.ends);
        assert!(r.nearest > 0.62, "{}", r.nearest);
        assert!(r.across < 0.55, "{}", r.across);
        assert!(r.slowest > 0.9, "{}", r.slowest);
        assert!(r.swing < 1.6, "{}", r.swing);
    }

    #[test]
    fn a_walker_goes_round_somebody_standing() {
        let mut stood = walker([0., 0.05], [0., 0.05], 0.);
        stood.still = true;
        let r = run(vec![walker([-7., 0.], [7., 0.], 1.3), stood], 13., |_| vec![]);
        assert!(r.ends[0].x > 6., "{:?}", r.ends);
        assert!(r.nearest > 0.62, "{}", r.nearest);
        assert!(r.across < 0.6 && r.slowest > 0.8, "{} {}", r.across, r.slowest);
    }

    #[test]
    fn crossing_at_right_angles_one_passes_behind_the_other() {
        // (One a pace nearer the crossing than the other. Two who
        // would arrive at the same instant from the same distance are
        // each other's mirror image, and turn aside together and walk
        // on abreast for a while: nothing here says who goes first.
        // The caller breaks such a tie, by the shares it gives.)
        let r = run(
            vec![
                walker([-6., 0.], [6., 0.], 1.3),
                walker([0., -6.9], [0., 6.], 1.3),
            ],
            13.,
            |_| vec![],
        );
        assert!(r.ends[0].x > 5. && r.ends[1].y > 5., "{:?}", r.ends);
        assert!(r.nearest > 0.62, "{}", r.nearest);
        assert!(r.slowest > 0.55, "{}", r.slowest);
    }

    #[test]
    fn the_quicker_overtakes_the_slower() {
        let r = run(
            vec![
                walker([-9., 0.], [12., 0.], 1.6),
                walker([-5., 0.03], [12., 0.03], 0.9),
            ],
            16.,
            |_| vec![],
        );
        assert!(r.ends[0].x > r.ends[1].x + 1., "{:?}", r.ends);
        assert!(r.nearest > 0.62, "{}", r.nearest);
        assert!(r.across < 0.6, "{}", r.across);
    }

    #[test]
    fn two_pass_in_a_lane_two_metres_wide_without_leaving_it() {
        // Walls at y = -1 and y = 1, less a body's half width.
        let walls = |at: Vec2| {
            vec![
                Line::at_most(Vec2::Y, (0.7 - at.y) / DT),
                Line::at_most(-Vec2::Y, (0.7 + at.y) / DT),
            ]
        };
        let r = run(
            vec![
                walker([-8., 0.], [8., 0.], 1.3),
                walker([8., 0.01], [-8., 0.01], 1.3),
            ],
            16.,
            walls,
        );
        assert!(r.ends[0].x > 7. && r.ends[1].x < -7., "{:?}", r.ends);
        assert!(r.ends.iter().all(|p| p.y.abs() < 0.72), "{:?}", r.ends);
        assert!(r.nearest > 0.6, "{}", r.nearest);
    }

    #[test]
    fn a_ring_of_twelve_change_places_without_touching() {
        let all = (0..12)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 12.;
                let p = Vec2::from_angle(a) * 6.;
                walker((p + Vec2::splat(0.01 * i as f32)).into(), (-p).into(), 1.3)
            })
            .collect();
        let r = run(all, 45., |_| vec![]);
        for (i, p) in r.ends.iter().enumerate() {
            let a = i as f32 * std::f32::consts::TAU / 12.;
            assert!(p.distance(-Vec2::from_angle(a) * 6.) < 1., "{i} at {p}");
        }
        assert!(r.nearest > 0.55, "{}", r.nearest);
    }
}
