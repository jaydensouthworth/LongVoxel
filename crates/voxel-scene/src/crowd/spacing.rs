//! Local crowd separation. The route is a guide. Feet move around close
//! neighbours while remaining on connected, supported ground. Each pair
//! is considered once per iteration. Storage is reused across ticks.
use super::{Crowd, Unit, WalkMap};
use glam::{DVec2, DVec3, Vec2, Vec3Swizzles};

// Horizontal space for a walking body in close ranks, in metres.
const DISTANCE: f32 = 0.72;
// Prioritise walkers falling behind their route at a choke point.
const LAG: f32 = 2.5;
const NONE: u32 = u32::MAX;

#[derive(Default)]
pub(super) struct Neighbors {
    origin: DVec2,
    pitch: usize,
    heads: Vec<u32>,
    points: Vec<Point>,
    index: usize,
    search: super::PathSearch,
    correction: Vec<DVec3>,
}

struct Point {
    guide: Vec2,
    pos: Vec2,
    return_to: Vec2,
    priority: f32,
    next: u32,
    moving: bool,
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
    }

    #[inline]
    pub(super) fn add(&mut self, u: &Unit, dt: f64, map: &WalkMap, cycles: f32) {
        let guide = (u.at.xz() - self.origin).as_vec2();
        let mut bias = u.shift.xz().as_vec2();
        let mut priority = 0.;
        // An individual order may finish while the unit is still
        // displaced. Let it close the gap as its neighbours move on.
        let moving = u.travel > 0. || u.shift != DVec3::ZERO;
        if moving {
            bias *= (1. - dt as f32).max(0.);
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
                let limit = f64::from(u.travel / cycles) + dt * 1.5;
                let lag = bias.length();
                priority = ((lag - LAG) * 0.25).clamp(0., 1.);
                // When separated from the route, close directly on the
                // guide instead of copying its velocity past a corner.
                let mut step = if lag > LAG {
                    desired - prior
                } else {
                    desired + bias.as_dvec2() - prior
                };
                if !map.straight(prior, desired) {
                    step = DVec2::ZERO;
                    if self.search.route(map, prior, desired, &mut self.correction) {
                        if let Some(target) = self
                            .correction
                            .iter()
                            .map(|p| p.xz())
                            .find(|q| q.distance_squared(prior) > 1e-18)
                        {
                            step = target - prior;
                        }
                    }
                }
                bias = (prior + step.clamp_length_max(limit) - desired).as_vec2();
            }
        }
        self.points.push(Point {
            guide,
            pos: guide + bias,
            return_to: bias,
            priority,
            next: NONE,
            moving,
        });
    }

    fn solve(&mut self) {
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
            for row in [center - pitch, center, center + pitch] {
                for &first in &self.heads[row - 1..row + 2] {
                    let mut peer = first;
                    while peer != NONE {
                        let other = &mut seen[peer as usize];
                        let v = point.pos - other.pos;
                        let r2 = v.length_squared();
                        if r2 < DISTANCE * DISTANCE && (point.moving || other.moving) {
                            let diff = if r2 > 1e-10 {
                                v * (DISTANCE / r2.sqrt() - 1.)
                            } else {
                                // Exact ties, including intersecting paths,
                                // must still separate in a stable direction.
                                (point.guide - other.guide)
                                    .try_normalize()
                                    .unwrap_or(Vec2::Y)
                                    * DISTANCE
                            };
                            // A little clearance keeps following ranks
                            // from closing the gap in the next tick.
                            let diff = diff * 1.1;
                            let shift = if point.moving && other.moving {
                                diff * (0.5 + 0.5 * (other.priority - point.priority))
                            } else {
                                diff
                            };
                            if point.moving {
                                point.pos += shift;
                            }
                            if other.moving {
                                other.pos -= if point.moving { diff - shift } else { shift };
                            }
                        }
                        peer = other.next;
                    }
                }
            }
            point.next = self.heads[center];
            self.heads[center] = i as u32;
        }
    }

    #[inline]
    fn apply(&mut self, u: &mut Unit, map: &WalkMap, cycles: f32, dt: f64, seeking: bool) {
        let point = &self.points[self.index];
        self.index += 1;
        if !point.moving || (point.pos == point.guide && u.shift == DVec3::ZERO) {
            return;
        }
        let desired = u.at.xz();
        let prior = u.previous.xz();
        let mut next = desired + (point.pos - point.guide).as_dvec2();
        let max_step = f64::from(u.travel / cycles) + dt * 1.5;
        if !seeking {
            let step = next - prior;
            if step.length_squared() > max_step * max_step {
                next = prior + step.normalize() * max_step;
            }
        }
        let mut preferred = next;
        if !seeking && point.priority > 0. {
            preferred = desired + point.return_to.as_dvec2();
            // A gentle bias while yielding, strong only when a
            // choke point has put the route several metres ahead.
            next = next.lerp(preferred, f64::from(point.priority).powi(3));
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

    pub(super) fn settle(&mut self, dt: f64, seeking: bool) {
        if self.spacing.is_empty() {
            return;
        }
        for area in &mut self.spacing {
            for _ in 0..if seeking { 6 } else { 2 } {
                area.solve();
            }
        }
        for (_, u) in self.world.write::<Unit>().iter_mut() {
            let group = &self.groups[u.group as usize];
            if let Some(ground) = &group.ground {
                self.spacing[ground.area].apply(u, &ground.map, group.cycles_per_m, dt, seeking);
            }
        }
    }
}
