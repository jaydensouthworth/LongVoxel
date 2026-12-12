//! Local crowd separation. The route is a guide. Feet move around close
//! neighbours while remaining on connected, supported ground. Each pair
//! is considered once per iteration. Storage is reused across ticks.
use super::{Crowd, Unit, WalkMap};
use glam::{DVec2, DVec3, Vec2, Vec3Swizzles};

// Horizontal space for a walking body in close ranks, in metres.
const DISTANCE: f32 = 0.72;
// Start favouring the delayed walker after a two metre gap. Priority
// increases by one every four metres. It is used as an inverse mass
// during contact resolution, not as permission to skip a terrain test.
const LAG: f32 = 2.;
const PRIORITY_SPAN: f32 = 4.;
const CATCH_UP_MPS: f64 = 3.95;
const NONE: u32 = u32::MAX;

#[derive(Default)]
pub(super) struct Neighbors {
    origin: DVec2,
    pitch: usize,
    heads: Vec<u32>,
    points: Vec<Point>,
    pairs: Vec<(u32, u32)>,
    index: usize,
    orders: bool,
    search: super::PathSearch,
    correction: Vec<usize>,
    // A route search is pure for a pair of cells within this map. A foot
    // crosses one cell every few dozen ticks. Cache its first turn only.
    turns: Vec<[u32; 3]>,
}

struct Point {
    guide: Vec2,
    pos: Vec2,
    return_to: Vec2,
    priority: f32,
    yield_factor: f32,
    prior: Vec2,
    limit: f32,
    next: u32,
    moving: bool,
    settling: bool,
    give: f32,
    delay: f32,
    edges: u8,
}

impl Point {
    #[inline]
    fn constrain(&mut self) {
        // Keep successive pair corrections within a single step. These
        // are local half-metre cell coordinates, with the two-metre
        // border supplied by Neighbors::new. Bits follow walk::OFFSETS.
        // apply() rechecks the complete segment in world coordinates.
        let mut step = (self.pos - self.prior).clamp_length_max(self.limit);
        if self.edges != u8::MAX {
            let to = self.prior + step;
            let x = ((to.x * 2.) as i32 - (self.prior.x * 2.) as i32).signum();
            let z = ((to.y * 2.) as i32 - (self.prior.y * 2.) as i32).signum();
            if x != 0 && self.edges & (if x > 0 { 2 } else { 1 }) == 0 {
                step.x = 0.;
            }
            if z != 0 && self.edges & (if z > 0 { 8 } else { 4 }) == 0 {
                step.y = 0.;
            }
            if x != 0
                && z != 0
                && step.x != 0.
                && step.y != 0.
                && self.edges & (16 << (2 * i32::from(x > 0) + i32::from(z > 0))) == 0
            {
                if step.y.abs() > step.x.abs() {
                    step.x = 0.;
                } else {
                    step.y = 0.;
                }
            }
        }
        self.pos = self.prior + step;
    }
}

impl Neighbors {
    fn new(map: &WalkMap) -> Self {
        let pitch = map.width.div_ceil(2) + 4;
        let rows = map.rows().div_ceil(2) + 4;
        Self {
            origin: map.origin - DVec2::splat(2.),
            pitch,
            heads: vec![NONE; pitch * rows],
            ..Self::default()
        }
    }

    pub(super) fn clear(&mut self) {
        self.points.clear();
        self.index = 0;
        self.orders = false;
    }

    fn next_turn(&mut self, map: &WalkMap, from: DVec2, to: DVec2) -> Option<DVec2> {
        let start = map.cell(from)?;
        let goal = map.cell(to)?;
        if self.turns.is_empty() {
            self.turns
                .resize(map.cells().next_power_of_two().min(16384), [NONE; 3]);
        }
        let hash =
            (start as u32).wrapping_mul(0x9e37_79b9) ^ (goal as u32).wrapping_mul(0x85eb_ca6b);
        let index = ((hash as u64 * self.turns.len() as u64) >> 32) as usize;
        let entry = &mut self.turns[index];
        if entry[0] != start as u32 || entry[1] != goal as u32 {
            if !self
                .search
                .between(map, start, goal, &mut self.correction, true, &[])
            {
                return None;
            }
            *entry = [start as u32, goal as u32, *self.correction.first()? as u32];
        }
        let first = map.point(entry[2] as usize);
        // The segment was validated from the centre of the start cell.
        // Recheck from the actual feet, even on a cache hit.
        Some(if map.straight(from, first) {
            first
        } else {
            map.point(start)
        })
    }

    #[inline]
    pub(super) fn add(&mut self, u: &Unit, dt: f64, map: &WalkMap, cycles: f32) {
        let guide = (u.at.xz() - self.origin).as_vec2();
        let mut bias = u.shift.xz().as_vec2();
        let mut priority = 0.;
        let mut limit = f64::from(u.travel / cycles) + dt * 1.5;
        // An individual order may finish while the unit is still
        // displaced. Let it close the gap as its neighbours move on.
        // Early arrivals in a dense rally can yield their reserved slot
        // temporarily. A halted unit or a game-supplied stop stays fixed.
        let settling = u.settling();
        self.orders |= u.reserved;
        let moving = u.travel > 0. || u.shift != DVec3::ZERO;
        if moving {
            bias *= (1. - dt as f32 * if settling { 2. } else { 1. }).max(0.);
            if bias.length_squared() < 1e-6 {
                bias = Vec2::ZERO;
            }
            if u.shift != DVec3::ZERO {
                // A guide may have crossed to the far side of a tree
                // while neighbours pushed this walker sideways. Find
                // the next corner first, so a route correction cannot
                // overwrite separation or send a walker through a peer.
                let prior = u.previous.xz();
                let desired = u.at.xz();
                let lag = bias.length();
                if lag > 0.5 {
                    limit += (CATCH_UP_MPS * dt - limit).max(0.) * f64::from((lag - 0.5).min(1.));
                }
                priority = if settling {
                    ((lag - 0.42) / 1.25).clamp(0., 8.)
                } else {
                    ((lag - LAG) / PRIORITY_SPAN).clamp(0., 8.)
                };
                // When separated from the route, close directly on the
                // guide instead of copying its velocity past a corner.
                // A patrol can already be rounding its next bend at
                // walking speed. Cut across toward the guide after two
                // body widths of drift, before raising contact priority.
                let mut step = if lag > LAG || (u.on_patrol() && lag > 2. * DISTANCE) {
                    desired - prior
                } else {
                    desired + bias.as_dvec2() - prior
                };
                if !map.straight(prior, desired) {
                    step = self
                        .next_turn(map, prior, desired)
                        .map_or(DVec2::ZERO, |p| p - prior);
                }
                bias = (prior + step.clamp_length_max(limit) - desired).as_vec2();
            }
        }
        self.points.push(Point {
            guide,
            pos: guide + bias,
            return_to: bias,
            priority,
            yield_factor: if !moving && !settling {
                0.
            } else if priority == 0. {
                1.
            } else {
                (-12. * priority).exp2()
            },
            prior: (u.previous.xz() - self.origin).as_vec2(),
            limit: limit as f32,
            next: NONE,
            moving: moving || settling,
            settling,
            delay: u.held_up,
            give: ((u.held_up - 1.) * 0.5).clamp(0., 1.),
            edges: map.cell(u.previous.xz()).map_or(0, |i| map.edges[i]),
        });
    }

    fn solve(&mut self, seeking: bool) {
        self.pairs.clear();
        self.heads.fill(NONE);
        let pitch = self.pitch;
        for i in 0..self.points.len() {
            let (seen, rest) = self.points.split_at_mut(i);
            let point = &mut rest[0];
            // A one metre bin plus all eight neighbours contains every
            // possible contact. The padded border also covers corrections
            // close to an edge of the walkable surface.
            let x = (point.pos.x as usize).clamp(1, pitch - 2);
            let z = (point.pos.y as usize).clamp(1, self.heads.len() / pitch - 2);
            let center = z * pitch + x;
            let pair_limit = self.pairs.len() + 16;
            for row in [center - pitch, center, center + pitch] {
                for &first in &self.heads[row - 1..row + 2] {
                    let mut peer = first;
                    // Packed game orders can converge on a single target.
                    // Bound work per bin even for thousands of ties.
                    let mut visits = 0;
                    while peer != NONE && visits < 16 {
                        visits += 1;
                        let other = &mut seen[peer as usize];
                        let v = point.pos - other.pos;
                        let r2 = v.length_squared();
                        if r2 < 0.98 * 0.98 && (point.moving || other.moving) {
                            if !seeking && self.pairs.len() < pair_limit {
                                self.pairs.push((i as u32, peer));
                            }
                            Self::separate(point, other, v, r2, seeking, DISTANCE);
                        }
                        peer = other.next;
                    }
                }
            }
            point.next = self.heads[center];
            self.heads[center] = i as u32;
        }
        if seeking {
            return;
        }
        // Reserved places can exchange sides in a bottleneck. Pure radial
        // corrections leave two walkers facing one another indefinitely.
        // Step around the contact once, keeping the side already favoured
        // by their relative motion. Break exact ties by keeping right.
        if self.orders {
            for &(index, peer) in &self.pairs {
                let (seen, rest) = self.points.split_at_mut(index as usize);
                let a = &mut rest[0];
                let b = &mut seen[peer as usize];
                if !(a.settling || b.settling || a.give > 0. || b.give > 0.) {
                    continue;
                }
                let delta = a.prior - b.prior;
                let r2 = delta.length_squared();
                if !(1e-8..0.78 * 0.78).contains(&r2) {
                    continue;
                }
                let va = a.guide + a.return_to - a.prior;
                let vb = b.guide + b.return_to - b.prior;
                let approach = -(va - vb).dot(delta);
                if approach <= 0. {
                    continue;
                }
                let tangent = delta.perp();
                let side = (va - vb).dot(tangent);
                // When both are still queued in the last half-metre gap
                // after four seconds, try a definite side. Turn together and
                // reverse periodically so a blocked wall cannot pin the pair.
                let delay = a.delay.max(b.delay);
                let correction = if a.settling && b.settling && delay > 4. && r2 < 0.49 * 0.49 {
                    tangent
                        * (0.75 * a.limit.min(b.limit) / r2.sqrt())
                            .copysign(if delay as u32 & 2 == 0 { 1. } else { -1. })
                } else {
                    if side.abs() >= approach {
                        continue;
                    }
                    tangent
                        * (0.55 * (approach - side.abs()) / r2).copysign(if side.abs() < 1e-5 {
                            1.
                        } else {
                            side
                        })
                };
                if a.moving {
                    a.pos += correction;
                    a.constrain();
                }
                if b.moving {
                    b.pos -= correction;
                    b.constrain();
                }
            }
        }
        // Correct towards the next clear corner, then solve contacts
        // again. Restoring the route unconditionally here used to send
        // later ranks through walkers waiting behind a tree.
        for p in &mut self.points {
            if p.priority > 0. {
                p.pos = p
                    .pos
                    .lerp(p.guide + p.return_to, p.priority.min(1.).powi(3));
                p.constrain();
            }
        }
        // One bin walk found all the nearby pairs. Additional passes
        // cost only the active contacts, with a shrinking radius so
        // residual deep contacts take precedence over personal space.
        let passes = [DISTANCE, 0.69, 0.58, 0.53, 0.46];
        for &spacing in &passes[..4 + usize::from(self.orders)] {
            for &(index, peer) in &self.pairs {
                let (seen, rest) = self.points.split_at_mut(index as usize);
                let point = &mut rest[0];
                let other = &mut seen[peer as usize];
                let v = point.pos - other.pos;
                Self::separate(point, other, v, v.length_squared(), false, spacing);
            }
        }
    }

    #[inline]
    fn separate(
        point: &mut Point,
        other: &mut Point,
        v: Vec2,
        r2: f32,
        seeking: bool,
        distance: f32,
    ) {
        if r2 >= distance * distance {
            return;
        }
        // Let close ranks compress when one member has fallen 5–6 m behind.
        let rush = (4. * point.priority.max(other.priority) - 3.).clamp(0., 1.);
        let distance = (distance - rush * 0.10).max(0.53);
        // Two goals can be diagonal neighbours (70.7 cm apart).
        let distance = if point.settling && other.settling {
            distance.min(0.70 - 0.29 * point.give.max(other.give))
        } else {
            distance.min(DISTANCE - 0.21 * point.give.max(other.give))
        };
        if r2 >= distance * distance {
            return;
        }
        let diff = if r2 > 1e-10 {
            v * (distance / r2.sqrt() - 1.)
        } else {
            (point.guide - other.guide)
                .try_normalize()
                .unwrap_or(Vec2::Y)
                * DISTANCE
        } * 1.1;
        let a = point.yield_factor;
        let b = other.yield_factor;
        let mut share = a / (a + b);
        if distance <= 0.58 && point.moving && other.moving {
            share = if point.give + other.give > 0. && r2 < 0.46 * 0.46 {
                0.5
            } else {
                share.clamp(0.18, 0.82)
            };
        }
        if point.moving {
            point.pos += share * diff;
            if !seeking {
                point.constrain();
            }
        }
        if other.moving {
            other.pos -= (1. - share) * diff;
            if !seeking {
                other.constrain();
            }
        }
    }

    #[inline]
    fn apply(&mut self, u: &mut Unit, map: &WalkMap, cycles: f32, seeking: bool) {
        let point = &self.points[self.index];
        self.index += 1;
        if !point.moving || (point.pos == point.guide && u.shift == DVec3::ZERO) {
            return;
        }
        let desired = u.at.xz();
        let prior = u.previous.xz();
        let mut next = desired + (point.pos - point.guide).as_dvec2();
        let max_step = f64::from(point.limit);
        if !seeking {
            let step = next - prior;
            if step.length_squared() > max_step * max_step {
                next = prior + step.normalize() * max_step;
            }
        }
        let mut preferred = next;
        if !seeking && point.priority > 0. {
            preferred = desired + point.return_to.as_dvec2();
            // Persistent queues get a final bias toward the next clear
            // corner between 6.5 and 8.5 m of lag. This is soft spacing.
            // The same speed and collision limits still apply.
            if point.priority > 1.125 {
                let recover =
                    ((point.priority - 1.125) * 2.).min(if u.reserved { 0.48 } else { 1. });
                next = next.lerp(preferred, f64::from(recover));
            }
        }
        // Do not trade a contact between walkers for one with a tree.
        let p = if map.straight(prior, next) {
            next
        } else if point.priority > 0. && map.straight(prior, preferred) {
            preferred
        } else {
            let x = DVec2::new(next.x, prior.y);
            let z = DVec2::new(prior.x, next.y);
            if map.straight(prior, x) && x != prior {
                x
            } else if map.straight(prior, z) && z != prior {
                z
            } else {
                prior
            }
        };
        let Some(surface) = map.surface(p) else {
            return;
        };
        u.shift = DVec3::new(p.x, surface.height, p.y) - u.at;
        u.gradient = surface.gradient;
        if !seeking {
            u.travel = p.distance(prior) as f32 * cycles;
        }
    }
}

impl Crowd {
    /// Enabled by default for grounded units. Disable for a game that
    /// implements its own local avoidance in the movement callback.
    pub fn enable_spacing(&mut self, enabled: bool) {
        if enabled == !self.spacing.is_empty() || self.walk_stats.maps == 0 {
            return;
        }
        if enabled {
            for group in &self.groups {
                if let Some(g) = &group.ground {
                    if g.area >= self.spacing.len() {
                        self.spacing.resize_with(g.area + 1, Neighbors::default);
                    }
                    if self.spacing[g.area].pitch == 0 {
                        self.spacing[g.area] = Neighbors::new(&g.map);
                    }
                }
            }
        } else {
            self.spacing.clear();
            for (_, u) in self.world.write::<Unit>().iter_mut() {
                u.shift = DVec3::ZERO;
            }
        }
    }

    pub(super) fn settle(&mut self, seeking: bool) {
        if self.spacing.is_empty() {
            return;
        }
        for area in &mut self.spacing {
            for _ in 0..if seeking { 6 } else { 1 } {
                area.solve(seeking);
            }
        }
        for (_, u) in self.world.write::<Unit>().iter_mut() {
            let group = &self.groups[u.group as usize];
            if let Some(ground) = &group.ground {
                self.spacing[ground.area].apply(u, &ground.map, group.cycles_per_m, seeking);
            }
        }
    }
}
