//! Reusable A* work space and path smoothing. Integer supercover on cell
//! centres for planning, arbitrary world coordinates for direct game input.
use super::walk::{add, WalkMap, OFFSETS};
use glam::{DVec2, DVec3};
use std::{cmp::Reverse, collections::BinaryHeap};

#[derive(Default, Clone, Copy)]
struct Visit {
    stamp: u32,
    cost: u32,
    parent: u32,
}

/// Scratch for repeated route requests. Reuse one per game worker. Pages
/// are allocated only along routes visited by that worker.
#[derive(Default)]
pub struct PathSearch {
    visits: Vec<Option<Box<[Visit; 256]>>>,
    stamp: u32,
    queue: BinaryHeap<Reverse<(u32, u32, u32)>>,
    chain: Vec<usize>,
    path: Vec<usize>,
}

impl WalkMap {
    /// Can a player or unit walk straight between these points? This checks
    /// all cells crossed, including both sides of a diagonal corner.
    pub fn straight(&self, from: DVec2, to: DVec2) -> bool {
        let (Some(mut current), Some(end)) = (self.cell(from), self.cell(to)) else {
            return false;
        };
        if self.edges[current] == 0 || self.components[current] != self.components[end] {
            return false;
        }
        if current == end {
            return true;
        }
        let delta = to - from;
        let dir = delta.signum();
        let mut step = (self.point(current) - from) * dir + DVec2::splat(0.25);
        let size = delta.abs();
        let (mut x, mut z) = (current % self.width, current / self.width);
        let (end_x, end_z) = (end % self.width, end / self.width);
        while current != end {
            let ax = step.x * size.y;
            let az = step.y * size.x;
            // Use a small tolerance near an exact corner after converting
            // a distant origin back to cell space.
            let cross_x = x != end_x && (z == end_z || ax <= az + 1e-8);
            let cross_z = z != end_z && (x == end_x || az <= ax + 1e-8);
            if cross_x {
                x = (x as i32 + dir.x as i32) as usize;
                if self.edges[z * self.width + x] == 0 {
                    return false;
                }
                step.x += 0.5;
            }
            if cross_z {
                z = (z as i32 + dir.y as i32) as usize;
                if cross_x && self.edges[z * self.width + current % self.width] == 0 {
                    return false;
                }
                step.y += 0.5;
            }
            current = z * self.width + x;
            if self.edges[current] == 0 {
                return false;
            }
        }
        true
    }

    #[inline]
    pub(super) fn clear(&self, mut i: usize, end: usize, wide: bool, traffic: &[u16]) -> bool {
        // String pulling must not undo a deliberate detour around
        // a busy passage. Allow the endpoint load plus a few walkers.
        let limit = if traffic.is_empty() {
            u16::MAX
        } else {
            traffic[i].max(traffic[end]).saturating_add(24)
        };
        let w = self.width;
        let dx = (end % w) as i32 - (i % w) as i32;
        let dz = (end / w) as i32 - (i / w) as i32;
        let sx = dx.signum();
        let sz = dz.signum();
        let (dx, dz) = (dx.abs(), dz.abs());
        let mut err = dz - dx;
        while i != end {
            let x = err <= 0;
            let z = err >= 0;
            if x && z && (self.edges[add(i, sx, 0, w)] == 0 || self.edges[add(i, 0, sz, w)] == 0) {
                return false;
            }
            if x {
                i = add(i, sx, 0, w);
                err += 2 * dz;
            }
            if z {
                i = add(i, 0, sz, w);
                err -= 2 * dx;
            }
            if self.edges[i] == 0
                || (wide && self.edges[i] != u8::MAX && i != end)
                || (!traffic.is_empty() && traffic[i] > limit)
            {
                return false;
            }
        }
        true
    }

    // Prefer a nearby unobstructed cell, with stable tie breaking. For
    // spawn allocation 'accept' also tests already occupied positions.
    pub(super) fn nearest(
        &self,
        p: DVec2,
        radius: i32,
        accept: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let i = self.cell(p)?;
        let (x, z) = ((i % self.width) as i32, (i / self.width) as i32);
        let mut best = None;
        let mut distance = f64::INFINITY;
        for r in 0..=radius {
            for dz in -r..=r {
                if z + dz < 0 || z + dz >= self.rows() as i32 {
                    continue;
                }
                let mut dx = -r;
                while dx <= r {
                    if x + dx >= 0 && x + dx < self.width as i32 {
                        let n = add(i, dx, dz, self.width);
                        if self.edges[n] != 0 && accept(n) {
                            let d = (self.point(n) - p).length_squared();
                            if d < distance {
                                distance = d;
                                best = Some(n);
                            }
                        }
                    }
                    dx += if dz.abs() == r { 1 } else { 2 * r };
                }
            }
            if distance <= (0.5 * r as f64 + 0.25).powi(2) {
                break;
            }
        }
        best
    }
}

impl PathSearch {
    #[inline]
    fn record(&mut self, i: usize) -> &mut Visit {
        &mut self.visits[i >> 8].get_or_insert_with(|| Box::new([Visit::default(); 256]))[i & 255]
    }

    /// Connect two walkable points. The output omits the starting point
    /// and ends at the requested XZ position with its ground height.
    /// The caller owns the result and can reuse it across requests.
    pub fn route(&mut self, map: &WalkMap, from: DVec2, to: DVec2, out: &mut Vec<DVec3>) -> bool {
        self.route_to::<false>(map, from, to, out)
    }

    // A bounded detour is preferable to keeping thousands of live
    // units waiting. Individual navigation and authored patrols keep
    // their usual A* cost and smoothing rules.
    pub(super) fn march(
        &mut self,
        map: &WalkMap,
        from: DVec2,
        to: DVec2,
        out: &mut Vec<DVec3>,
    ) -> bool {
        self.route_to::<true>(map, from, to, out)
    }
    fn route_to<const MARCH: bool>(
        &mut self,
        map: &WalkMap,
        from: DVec2,
        to: DVec2,
        out: &mut Vec<DVec3>,
    ) -> bool {
        out.clear();
        let (Some(start), Some(end), Some(ground)) =
            (map.cell(from), map.cell(to), map.surface(to))
        else {
            return false;
        };
        if map.components[start] != map.components[end] {
            return false;
        }
        if !map.straight(from, to) {
            let mut path = std::mem::take(&mut self.path);
            if !self.find::<MARCH>(map, start, end, &mut path, MARCH, &[]) {
                self.path = path;
                return false;
            }
            if let Some(&first) = path.first() {
                if !map.straight(from, map.point(first)) {
                    out.push(map.foot(start));
                }
            }
            out.extend(path.iter().map(|&i| map.foot(i)));
            self.path = path;
            let before = out
                .iter()
                .rev()
                .nth(1)
                .map_or(from, |p| DVec2::new(p.x, p.z));
            if map.straight(before, to) {
                out.pop();
            }
        }
        let goal = DVec3::new(to.x, ground.height, to.y);
        if out.last() != Some(&goal) {
            out.push(goal);
        }
        true
    }

    pub(super) fn between(
        &mut self,
        map: &WalkMap,
        start: usize,
        end: usize,
        out: &mut Vec<usize>,
        wide: bool,
        traffic: &[u16],
    ) -> bool {
        self.find::<false>(map, start, end, out, wide, traffic)
    }

    fn find<const MARCH: bool>(
        &mut self,
        map: &WalkMap,
        start: usize,
        end: usize,
        out: &mut Vec<usize>,
        wide: bool,
        traffic: &[u16],
    ) -> bool {
        out.clear();
        if map.edges[start] == 0 || map.components[start] != map.components[end] {
            return false;
        }
        if start == end {
            return true;
        }
        if map.clear(start, end, wide, traffic) {
            out.push(end);
            return true;
        }
        let pages = map.cells().div_ceil(256);
        if self.visits.len() < pages {
            self.visits.resize_with(pages, || None);
        }
        if self.stamp == u32::MAX {
            self.visits.fill_with(|| None);
            self.stamp = 0;
        }
        self.stamp += 1;
        let stamp = self.stamp;
        self.queue.clear();
        let w = map.width;
        let (ex, ez) = (end % w, end / w);
        let estimate = |x: usize, z: usize| {
            let dx = x.abs_diff(ex) as u32;
            let dz = z.abs_diff(ez) as u32;
            let octile = dx.max(dz) * 10 + dx.min(dz) * 4;
            // Weighted A* for bulk orders. Use integers for stable ties.
            if MARCH {
                octile + octile / 2
            } else {
                octile
            }
        };
        *self.record(start) = Visit {
            stamp,
            cost: 0,
            parent: start as u32,
        };
        let h = estimate(start % w, start / w);
        self.queue.push(Reverse((h, h, start as u32)));
        while let Some(Reverse((f, h, index))) = self.queue.pop() {
            let current = index as usize;
            if current == end {
                self.chain.clear();
                let mut at = end;
                while at != start {
                    self.chain.push(at);
                    at = self.record(at).parent as usize;
                }
                // String pull forwards. Every final segment must clear
                // the complete swept line, including diagonal neighbours.
                let mut remaining = self.chain.len();
                let mut prev = start;
                while remaining > 0 {
                    let mut next = remaining - 1;
                    if MARCH {
                        // Rechecking a clear 100 m lead-in at each half
                        // metre costs quadratic line tests. Probe by
                        // doubling and refine the first blocked span.
                        // Visibility may resume past the blocker. Accept
                        // only a tested segment, even if a later one
                        // would have reached farther.
                        let mut step = 1;
                        while next > 0 {
                            let candidate = next.saturating_sub(step);
                            if !map.clear(prev, self.chain[candidate], wide, traffic) {
                                let mut blocked = candidate;
                                while next - blocked > 1 {
                                    let mid = blocked + (next - blocked) / 2;
                                    if map.clear(prev, self.chain[mid], wide, traffic) {
                                        next = mid
                                    } else {
                                        blocked = mid
                                    }
                                }
                                break;
                            }
                            next = candidate;
                            step *= 2;
                        }
                    } else {
                        while next > 0 && map.clear(prev, self.chain[next - 1], wide, traffic) {
                            next -= 1;
                        }
                    }
                    prev = self.chain[next];
                    out.push(prev);
                    remaining = next;
                }
                return true;
            }
            let g = f - h;
            if self.record(current).cost != g {
                continue;
            }
            let mut mask = map.edges[current];
            let (x, z) = (current % w, current / w);
            while mask != 0 {
                let j = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let (dx, dz) = OFFSETS[j];
                let next = add(current, dx, dz, w);
                // Groups should prefer a slightly longer route that
                // leaves room for their neighbours to pass on either
                // side. A single unit can still take a narrow shortcut.
                let penalty = if wide {
                    // Prefer a detour of up to 25 cells over sending
                    // an entire company through a single-file gap.
                    let exits = map.edges[next];
                    let squeeze = if exits & 3 == 0 || exits & 12 == 0 {
                        250
                    } else {
                        0
                    };
                    exits.count_zeros() * 12 + squeeze
                } else {
                    0
                };
                // Reservations are soft. The only open route is still
                // usable, and costs stay bounded on a fully packed map.
                let load = if traffic.is_empty() {
                    0
                } else {
                    (traffic[next] as u32 / 10).min(30)
                };
                let cost = g + penalty + load + if j < 4 { 10 } else { 14 };
                let visit = self.record(next);
                if visit.stamp == stamp && visit.cost <= cost {
                    continue;
                }
                *visit = Visit {
                    stamp,
                    cost,
                    parent: index,
                };
                let h = estimate((x as i32 + dx) as usize, (z as i32 + dz) as usize);
                self.queue.push(Reverse((cost + h, h, next as u32)));
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3Swizzles;

    #[test]
    fn mass_orders_clear_the_same_irregular_gates_as_single_walkers() {
        // Staggered walls with offset gates. Use non-centre endpoints
        // near a distant, signed world origin so corner tolerances matter.
        let base = DVec2::new(-185078., 255011.);
        let map = WalkMap::from_sampler(base, base + DVec2::splat(48.), |p| {
            let p = p - base;
            let wall = (p.x / 8.).floor() as i32;
            let gap = if wall % 2 == 0 { 6. } else { 10. };
            let clear = (p.x % 8. - 4.).abs() > 0.7 || (p.y % 16. - gap).abs() < 2.1;
            (10. + p.y * 0.1, clear)
        })
        .unwrap();
        let (mut exact, mut many) = (Vec::new(), Vec::new());
        let mut search = PathSearch::default();
        let mut total = 0.;
        let mut bulk = 0.;
        for i in 0..72 {
            let start = base + DVec2::new(1.01, 2. + (i * 37 % 171) as f64 * 0.25);
            let end = base + DVec2::new(46.77, 1.75 + (i * 67 % 177) as f64 * 0.25);
            assert!(search.route(&map, start, end, &mut exact));
            assert!(search.march(&map, start, end, &mut many));
            let check = |path: &[DVec3]| {
                let mut from = start;
                let mut d = 0.;
                for &p in path {
                    let to = p.xz();
                    assert!(map.straight(from, to), "{from:?} -> {to:?}");
                    assert_eq!(p.y, map.surface(to).unwrap().height);
                    d += from.distance(to);
                    from = to;
                }
                assert_eq!(from, end);
                d
            };
            let reference = check(&exact);
            let actual = check(&many);
            assert!(actual <= 1.5 * reference, "{actual} vs {reference} m");
            total += reference;
            bulk += actual;
        }
        eprintln!("bulk {bulk:.2} m / regular {total:.2} m");
        assert!(bulk < 1.2 * total);
    }
}
