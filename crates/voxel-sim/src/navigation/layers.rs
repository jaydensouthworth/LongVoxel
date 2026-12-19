//! A small navigation graph for overlapping walkable floors.
//!
//! Bake only the neighbourhoods that need vertical detail. An XZ
//! column owns a contiguous slice of standing surfaces. An edge must
//! clear the body at both ends, the riser and (on a diagonal) both
//! corners. The graph is undirected, so one reverse search serves
//! every actor approaching a door, platform or exit.
use super::flow::{self, path::Network, Path, Pathfinder, Progress};
use crate::{voxels::Window, VOXEL_M};
use anyhow::{ensure, Result};
use glam::{IVec2, IVec3, Vec2, Vec3, Vec3Swizzles};
use std::{cmp::Reverse, collections::BinaryHeap};

/// Dimensions in voxels. `radius` is the half-width of a square
/// swept footprint and `step` is the maximum change of floor height.
#[derive(Clone, Copy, Debug)]
pub struct Clearance {
    pub radius: u8,
    pub height: u8,
    pub step: u8,
    pub stride: u8,
}

/// Index into the surfaces of one map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Floor(u32);

impl Floor {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

const NONE: Floor = Floor(u32::MAX);
const DIRECTIONS: [IVec2; 8] = [
    IVec2::X,
    IVec2::Y,
    IVec2::NEG_X,
    IVec2::NEG_Y,
    IVec2::ONE,
    IVec2::new(-1, 1),
    IVec2::NEG_ONE,
    IVec2::new(1, -1),
];

struct Tile {
    at: Vec3,
    column: IVec2,
    ceiling: f32,
    next: [Floor; 8],
}

pub struct WalkMap {
    id: u64,
    origin: Vec2,
    size: IVec2,
    pitch: f32,
    rise: f32,
    columns: Vec<u32>,
    floors: Vec<Tile>,
}

/// Temporary occupancy for placing stationary actors without cutting a
/// walkway. Only the affected neighbourhood is searched for each trial.
/// All tile indices come from the borrowed map.
pub struct Aisles<'a> {
    map: &'a WalkMap,
    blocked: Vec<bool>,
    seen: Vec<bool>,
    border: Vec<Floor>,
    removed: Vec<Floor>,
    walk: Vec<Floor>,
}

impl WalkMap {
    pub fn aisles(&self) -> Aisles<'_> {
        let count = self.floors.len();
        Aisles {
            map: self,
            blocked: vec![false; count],
            seen: vec![false; count],
            border: Vec::new(),
            removed: Vec::new(),
            walk: Vec::new(),
        }
    }
}

impl Aisles<'_> {
    /// Try to reserve a disc of foot positions on this storey. `radius`
    /// includes the passer-by. All unoccupied neighbours must still
    /// reach one another within `detour` metres of the proposed centre.
    /// A terminal niche is fine, a gate across the staircase isn't.
    /// On failure no reservations change.
    pub fn reserve(&mut self, floor: Floor, radius: f32, vertical: f32, detour: f32) -> bool {
        if self.blocked[floor.index()] || !(detour >= radius && radius >= 0. && vertical >= 0.) {
            return false;
        }
        let map = self.map;
        let p = map.feet(floor);
        self.removed.clear();
        for n in map.within(p, radius, vertical) {
            if !std::mem::replace(&mut self.blocked[n.index()], true) {
                self.removed.push(n);
            }
        }
        self.border.clear();
        for &n in &self.removed {
            self.border.extend(map.neighbours(n).filter(|b| !self.blocked[b.index()]));
        }

        // On an undirected graph every path through the removed tiles
        // must enter and leave via their border. Proving just this one
        // connection preserves reachability for the entire remaining map.
        self.walk.clear();
        if let Some(&first) = self.border.first() {
            self.walk.push(first);
            self.seen[first.index()] = true;
        }
        let mut head = 0;
        while head < self.walk.len() {
            for b in map.neighbours(self.walk[head]) {
                if self.blocked[b.index()] || self.seen[b.index()] {
                    continue;
                }
                if map.feet(b).distance_squared(p) <= detour * detour {
                    self.seen[b.index()] = true;
                    self.walk.push(b);
                }
            }
            head += 1;
        }
        let pass = !self.border.is_empty() && self.border.iter().all(|b| self.seen[b.index()]);
        for b in &self.walk {
            self.seen[b.index()] = false;
        }
        if !pass {
            for b in &self.removed {
                self.blocked[b.index()] = false;
            }
        }
        pass
    }
}

impl WalkMap {
    /// Survey an inclusive voxel box from an immutable world snapshot.
    /// The bounds and returned positions refer to the world, not the chunk.
    pub fn survey(window: &Window, lo: IVec3, hi: IVec3, body: Clearance) -> Result<Self> {
        Self::survey_where(window, lo, hi, body, |_| true)
    }

    /// Include only supported foot positions accepted by `allowed`.
    /// Evaluate it before linking neighbours so individual routes, reverse
    /// fields and swept traces agree at boundaries shared with another map.
    pub fn survey_where(
        window: &Window, lo: IVec3, hi: IVec3, body: Clearance,
        allowed: impl FnMut(Vec3) -> bool,
    ) -> Result<Self> {
        let base = glam::I64Vec3::from_array(window.base);
        Self::bake(lo, hi, body, allowed, |p| {
            window.solid((p.as_i64vec3() - base).as_ivec3())
        })
    }

    fn bake(
        lo: IVec3,
        hi: IVec3,
        body: Clearance,
        mut allowed: impl FnMut(Vec3) -> bool,
        mut solid: impl FnMut(IVec3) -> bool,
    ) -> Result<Self> {
        let r = i32::from(body.radius);
        let h = i32::from(body.height);
        let step = i32::from(body.step);
        let stride = i32::from(body.stride);
        ensure!(
            stride > 0 && stride <= 2 * r + 1,
            "horizontal probes must overlap"
        );
        ensure!(h > 2 * step, "ambiguous step and headroom");
        let extent = hi.as_i64vec3() - lo.as_i64vec3() + 1;
        ensure!(
            extent.min_element() > 0 && extent.max_element() < i32::MAX as i64,
            "invalid floor survey bounds"
        );
        let extent = extent.as_ivec3();
        ensure!(
            hi.y < i32::MAX - h - step && extent.y > h && extent.xz().min_element() > 2 * r,
            "body does not fit survey"
        );
        let size = (extent.xz() - 2 * r - 1) / stride + 1;
        let n = size.x as u64 * size.y as u64;
        ensure!(
            n < i32::MAX as u64 && n * ((extent.y / h) as u64) < u32::MAX as u64,
            "too many floor samples"
        );
        let first = lo.xz() + r;
        let pitch = stride as f32 * VOXEL_M;
        let mut map = Self {
            id: flow::fresh_id(),
            origin: (first.as_vec2() + 0.5) * VOXEL_M - Vec2::splat(0.5 * pitch),
            size,
            pitch,
            rise: step as f32 * VOXEL_M,
            columns: Vec::with_capacity(n as usize + 1),
            floors: Vec::new(),
        };
        // Reject empty columns at the centre before inspecting the
        // footprint. Survey headroom once, including the space swept
        // on a step up. Nothing is allocated for unwalkable space.
        for z in 0..size.y {
            for x in 0..size.x {
                map.columns.push(map.floors.len() as u32);
                let col = IVec2::new(x, z);
                let p = first + stride * col;
                let mut prev = solid(IVec3::new(p.x, lo.y, p.y));
                for y in lo.y + 1..=hi.y - h + 1 {
                    let at = IVec3::new(p.x, y, p.y);
                    let occupied = solid(at);
                    let base = prev && !occupied;
                    prev = occupied;
                    if !base {
                        continue;
                    }
                    let mut layer = |k: i32| {
                        (p.y - r..=p.y + r)
                            .any(|j| (p.x - r..=p.x + r).any(|i| solid(IVec3::new(i, k, j))))
                    };
                    // The leading edge can already be on the next tread.
                    // Require support directly beneath the actor within
                    // a single step, even at a balcony edge.
                    let floor = (y..y + step).rev().find(|&k| layer(k)).map_or(y, |k| k + 1);
                    if floor > hi.y - h + 1 || (floor..floor + h).any(&mut layer) {
                        continue;
                    }
                    let at = Vec3::new(p.x as f32 + 0.5, floor as f32, p.y as f32 + 0.5) * VOXEL_M;
                    if !allowed(at) { continue; }
                    let free = (0..step)
                        .take_while(|&k| floor + h + k <= hi.y && !layer(floor + h + k))
                        .count();
                    map.floors.push(Tile {
                        at,
                        column: col,
                        ceiling: (floor as f32 + free as f32) * VOXEL_M,
                        next: [NONE; 8],
                    });
                }
            }
        }
        map.columns.push(map.floors.len() as u32);
        map.link();
        Ok(map)
    }

    fn link(&mut self) {
        for k in 0..self.floors.len() {
            let a = Floor(k as u32);
            for (i, d) in DIRECTIONS[..4].iter().enumerate() {
                let tile = &self.floors[k];
                let open = self.column(tile.column + *d).find(|&b| {
                    let other = &self.floors[b.index()];
                    (tile.at.y - other.at.y).abs() <= self.rise
                        && tile.at.y <= other.ceiling
                        && other.at.y <= tile.ceiling
                });
                if let Some(b) = open {
                    self.floors[a.index()].next[i] = b;
                }
            }
        }
        // A diagonal is valid only if both orders of the two axial
        // steps arrive on the very same storey and direct rise is legal.
        for k in 0..self.floors.len() {
            for i in 0..4 {
                let j = (i + 1) % 4;
                let x = self.floors[k].next[i];
                let z = self.floors[k].next[j];
                if x == NONE || z == NONE {
                    continue;
                }
                let b = self.floors[x.index()].next[j];
                if b == NONE || b != self.floors[z.index()].next[i] {
                    continue;
                }
                let h0 = self.floors[k].at.y;
                let h1 = self.feet(b).y;
                let top = h0.max(h1);
                if (h0 - h1).abs() <= self.rise
                    && top <= self.floors[k].ceiling
                    && top <= self.floors[b.index()].ceiling
                    && top <= self.floors[x.index()].ceiling
                    && top <= self.floors[z.index()].ceiling
                {
                    self.floors[k].next[i + 4] = b;
                }
            }
        }
    }

    fn cell(&self, p: Vec2) -> IVec2 {
        ((p - self.origin) / self.pitch).floor().as_ivec2()
    }

    fn column(&self, c: IVec2) -> impl Iterator<Item = Floor> {
        let span = if c.min_element() < 0 || c.cmpge(self.size).any() {
            0..0
        } else {
            let k = (c.y * self.size.x + c.x) as usize;
            self.columns[k]..self.columns[k + 1]
        };
        span.map(Floor)
    }

    pub fn floors(&self) -> impl ExactSizeIterator<Item = Floor> {
        (0..self.floors.len() as u32).map(Floor)
    }
    pub fn feet(&self, a: Floor) -> Vec3 {
        self.floors[a.index()].at
    }
    pub fn pitch(&self) -> f32 {
        self.pitch
    }
    pub fn neighbours(&self, a: Floor) -> impl Iterator<Item = Floor> + '_ {
        self.floors[a.index()]
            .next
            .iter()
            .copied()
            .filter(|&b| b != NONE)
    }
    /// Match the current storey. Never pick a floor through a ceiling.
    pub fn locate(&self, at: Vec3) -> Option<Floor> {
        self.column(self.cell(at.xz()))
            .find(|&n| (self.feet(n).y - at.y).abs() <= self.rise + 0.5 * VOXEL_M)
    }

    /// Standing positions inside a horizontal disc and a height band.
    /// This is a geometric query. It deliberately includes disconnected
    /// floors inside the band, for example when stamping body occupancy.
    pub fn within(
        &self,
        at: Vec3,
        reach: f32,
        vertical: f32,
    ) -> impl Iterator<Item = Floor> + '_ {
        let lo = self.cell(at.xz() - reach).max(IVec2::ZERO);
        let hi = self.cell(at.xz() + reach).min(self.size - 1);
        (lo.y..=hi.y)
            .flat_map(move |z| (lo.x..=hi.x).flat_map(move |x| self.column(IVec2::new(x, z))))
            .filter(move |&n| {
                let d = self.feet(n) - at;
                d.y.abs() <= vertical && d.xz().length_squared() <= reach * reach
            })
    }

    pub fn nearest(&self, at: Vec3, reach: f32, vertical: f32) -> Option<Floor> {
        self.within(at, reach, vertical).min_by(|&a, &b| {
            self.feet(a)
                .distance_squared(at)
                .total_cmp(&self.feet(b).distance_squared(at))
        })
    }

    /// Traverse a straight segment on this surface. Crossing an edge
    /// changes storey only through a walkable adjacent span. Failure
    /// means the caller should try sliding or follow a route.
    pub fn trace(&self, a: Floor, from: Vec2, to: Vec2) -> Option<Floor> {
        if self.cell(from) != self.floors[a.index()].column || !to.is_finite() {
            return None;
        }
        let end = self.cell(to);
        if end.min_element() < 0 || end.cmpge(self.size).any() {
            return None;
        }
        let d = to - from;
        let mut t = Vec2::splat(f32::INFINITY);
        let mut step = t;
        let here = self.cell(from);
        let mut ax = [0, 1];
        for i in 0..2 {
            if end[i] == here[i] {
                continue;
            }
            if d[i] < 0. {
                ax[i] += 2;
            }
            step[i] = self.pitch / d[i].abs();
            let p = here[i] + i32::from(d[i] > 0.);
            t[i] = (self.origin[i] + self.pitch * p as f32 - from[i]) / d[i];
        }
        let mut current = a;
        while self.floors[current.index()].column != end {
            let next = &self.floors[current.index()].next;
            if t.x == t.y {
                let diagonal = match (ax[0], ax[1]) {
                    (0, 1) => 4,
                    (2, 1) => 5,
                    (2, 3) => 6,
                    _ => 7,
                };
                current = next[diagonal];
                t += step;
            } else {
                let i = usize::from(t.y < t.x);
                current = next[ax[i]];
                t[i] += step[i];
            }
            if current == NONE {
                return None;
            }
            let at = self.floors[current.index()].column;
            if at.x == end.x {
                t.x = f32::INFINITY;
            }
            if at.y == end.y {
                t.y = f32::INFINITY;
            }
        }
        Some(current)
    }

    /// Compute shortest paths to the closest of any number of sources.
    /// Add a cost in metres to avoid crowded or dangerous tiles. Supply
    /// positive infinity to close a tile. A new search reuses storage.
    pub fn flood(
        &self,
        field: &mut Routes,
        goals: impl IntoIterator<Item = Floor>,
        cost: impl Fn(Floor) -> f32,
    ) {
        let count = self.floors.len();
        field.map = self.id;
        field.revision = flow::fresh_id();
        field.entries.clear();
        field.entries.resize(count, Entry::default());
        field.open.clear();
        for goal in goals {
            if goal.index() >= count || !cost(goal).is_finite() {
                continue;
            }
            field.entries[goal.index()] = Entry {
                distance: 0,
                next: NONE,
            };
            field.open.push(Reverse((0, goal)));
        }
        let step = |d: f32| (d * self.pitch * 4096.).round() as u32;
        let lengths = [step(1.), step(std::f32::consts::SQRT_2)];
        while let Some(Reverse((distance, a))) = field.open.pop() {
            if distance != field.entries[a.index()].distance {
                continue;
            }
            for (dir, &b) in self.floors[a.index()].next.iter().enumerate() {
                if b == NONE {
                    continue;
                }
                let e = &mut field.entries[b.index()];
                let base = distance.saturating_add(lengths[dir >> 2]);
                if e.distance <= base {
                    continue;
                }
                let extra = cost(b);
                if !extra.is_finite() {
                    continue;
                }
                let rise = (self.feet(a).y - self.feet(b).y).abs();
                let d = base.saturating_add(((extra.max(0.) + rise * 0.65) * 4096.) as u32);
                if d < e.distance {
                    *e = Entry {
                        distance: d,
                        next: a,
                    };
                    field.open.push(Reverse((d, b)));
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Entry {
    distance: u32,
    next: Floor,
}
impl Default for Entry {
    fn default() -> Self {
        Self {
            distance: u32::MAX,
            next: NONE,
        }
    }
}

#[derive(Default)]
pub struct Routes {
    map: u64,
    revision: u64,
    entries: Vec<Entry>,
    open: BinaryHeap<Reverse<(u32, Floor)>>,
}
impl Routes {
    pub fn distance(&self, from: Floor) -> f32 {
        self.entries
            .get(from.index())
            .filter(|e| e.distance != u32::MAX)
            .map_or(f32::INFINITY, |e| e.distance as f32 * (1. / 4096.))
    }
    pub fn next(&self, from: Floor) -> Option<Floor> {
        self.entries
            .get(from.index())
            .map(|e| e.next)
            .filter(|&b| b != NONE)
    }
    /// Farthest reachable corner along the path within the lookahead.
    /// A shortcut is valid only if the segment reaches the right floor.
    pub fn steer(&self, map: &WalkMap, from: Floor, at: Vec2, range: f32) -> Option<Floor> {
        if !self.distance(from).is_finite() {
            return None;
        }
        let mut target = from;
        while let Some(n) = self.next(target) {
            let p = map.feet(n).xz();
            if target != from && at.distance_squared(p) > range * range {
                break;
            }
            if map.trace(from, at, p) != Some(n) {
                break;
            }
            target = n;
        }
        Some(target)
    }
}


impl Network for WalkMap {
    fn id(&self) -> u64 {
        self.id
    }
    fn count(&self) -> usize {
        self.floors.len()
    }
    fn coordinates(&self, node: usize) -> IVec2 {
        self.floors[node].column
    }
    fn edges(&self, node: usize) -> impl Iterator<Item = (usize, IVec2, u32)> + '_ {
        let tile = &self.floors[node];
        tile.next.iter().enumerate().filter_map(move |(k, &n)| {
            if n == NONE {
                return None;
            }
            let dest = &self.floors[n.index()];
            let lift = (dest.at.y - tile.at.y).abs();
            let step = if k < 4 { 10 } else { 14 };
            let rise = (lift * 6.5 / self.pitch).round() as u32;
            Some((n.index(), dest.column, step + rise))
        })
    }
}

impl WalkMap {
    /// Start a point-to-point search in the same arena as outdoor paths.
    /// For many walkers with a fixed common goal, use [Self::flood].
    pub fn begin(&self, search: &mut Pathfinder, start: Floor, goal: Floor) {
        search.start(self, start.index(), goal.index());
    }

    /// Budget, cost units and preservation of the last complete path
    /// match [Pathfinder::advance]. A map change invalidates the search.
    pub fn advance(
        &self,
        search: &mut Pathfinder,
        out: &mut Path,
        mut extra: impl FnMut(Floor) -> u8,
        budget: usize,
    ) -> Progress {
        search.resume(self, out, |node| extra(Floor(node as u32)), budget)
    }

    /// Find a personal route to *any* seed of a reverse search. This
    /// lets walkers leave by a different door when the nominal nearest
    /// exit fills up. The flood must belong to this map and remain
    /// unchanged throughout the search.
    pub fn begin_to_any(&self, search: &mut Pathfinder, start: Floor, goals: &Routes) {
        search.start_region(self, start.index(), goals.revision);
    }

    /// `extra` uses the same units as [Self::advance]. The reverse
    /// distances supply a lower estimate for a zero-cost flood. A flood
    /// painted with additional costs gives a weighted search instead.
    pub fn advance_to_any(
        &self,
        search: &mut Pathfinder,
        goals: &Routes,
        out: &mut Path,
        mut extra: impl FnMut(Floor) -> u8,
        budget: usize,
    ) -> Progress {
        if goals.map != self.id {
            return Progress::Changed;
        }
        let steps = 9. / self.pitch;
        search.resume_region(
            self, goals.revision, out,
            |i| extra(Floor(i as u32)),
            |i| (goals.distance(Floor(i as u32)) * steps) as u32,
            |i| goals.entries[i].distance == 0,
            budget,
        )
    }

    pub fn destination(&self, path: &Path) -> Option<Floor> {
        path.nodes(self.id).first().copied().map(Floor)
    }

    /// Rejoin a path after being pushed, skipping corners only when a
    /// swept walk reaches the correct surface, including its elevation.
    pub fn steer(&self, path: &mut Path, from: Floor, at: Vec2, range: f32) -> Option<Floor> {
        let nodes = path.nodes(self.id);
        let mut best = None;
        let limit = range.max(1.5 * self.pitch).powi(2);
        for (i, &node) in nodes.iter().enumerate().rev().take(12) {
            let n = Floor(node);
            let p = self.feet(n).xz();
            if best.is_some() && at.distance_squared(p) > limit {
                break;
            }
            if self.trace(from, at, p) == Some(n) {
                best = Some((i, n));
            }
        }
        let (i, n) = best?;
        path.consume(i + 1);
        Some(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WALKER: Clearance = Clearance {
        radius: 1,
        height: 5,
        step: 1,
        stride: 2,
    };
    fn point(x: i32, y: i32, z: i32) -> Vec3 {
        Vec3::new(x as f32 + 0.5, y as f32, z as f32 + 0.5) * VOXEL_M
    }

    #[test]
    fn standing_discs_preserve_a_passing_lane_on_each_floor() -> Result<()> {
        let map = WalkMap::bake(
            IVec3::ZERO, IVec3::new(32, 19, 14), WALKER,
            |_| true, |p| p.y == 0 || p.y == 8,
        )?;
        let tile = |x, y, z| map.locate(point(x, y, z)).unwrap();
        let mut lane = map.aisles();
        let mut stand = |n| lane.reserve(n, 6.1 * VOXEL_M, 5. * VOXEL_M, 12. * VOXEL_M);
        // A disc in the middle blocks the whole hall.
        assert!(!stand(tile(15, 1, 7)));
        assert!(stand(tile(15, 1, 1)));
        // Blocking the far wall would complete a pinch. The rejected
        // reservation doesn't take away an accessible position nearby.
        assert!(!stand(tile(15, 1, 13)));
        assert!(stand(tile(23, 1, 13)));
        assert!(stand(tile(15, 9, 13)));
        assert!(!stand(tile(15, 9, 13)));
        Ok(())
    }

    #[test]
    fn crossing_under_a_platform_and_ascending_its_stairs_are_distinct() -> Result<()> {
        let map = WalkMap::bake(IVec3::ZERO, IVec3::new(36, 19, 19), WALKER, |_| true, |p| {
            let stair = if p.z <= 6 && p.x >= 8 {
                ((p.x - 8) / 2 + 1).min(8)
            } else {
                0
            };
            p.y <= stair || p.x >= 24 && p.y == 8
        })?;
        let low = map.locate(point(31, 1, 15)).unwrap();
        let top = map.locate(point(31, 9, 15)).unwrap();
        let other = map.locate(point(3, 1, 15)).unwrap();
        assert_ne!(low, top);
        let disc = |at, height| map.within(at, 0.25 * VOXEL_M, height).collect::<Vec<_>>();
        assert_eq!(disc(map.feet(low), 3. * VOXEL_M), vec![low]);
        assert_eq!(disc(map.feet(top), 3. * VOXEL_M), vec![top]);
        assert_eq!(disc(map.feet(top), 9. * VOXEL_M), vec![low, top]);
        assert_eq!(
            map.trace(low, map.feet(low).xz(), map.feet(other).xz()),
            Some(other)
        );
        let mut flow = Routes::default();
        map.flood(&mut flow, [top], |_| 0.);
        assert!(flow.distance(low) > 2.5 && flow.distance(low) < 6.);
        let mut a = low;
        let mut steps = 0;
        while let Some(b) = flow.next(a) {
            let next = flow.steer(&map, a, map.feet(a).xz(), 1.0).unwrap();
            assert!(flow.distance(next) <= flow.distance(b));
            assert_eq!(
                map.trace(a, map.feet(a).xz(), map.feet(next).xz()),
                Some(next)
            );
            assert!(flow.distance(a) > flow.distance(b));
            assert!(map.neighbours(b).any(|n| n == a));
            steps += usize::from(map.feet(a).y != map.feet(b).y);
            a = b;
        }
        assert_eq!(a, top);
        assert_eq!(steps, 8);
        let mut search = Pathfinder::default();
        let mut route = Path::default();
        map.begin(&mut search, low, top);
        assert_eq!(map.advance(&mut search, &mut route, |_| 0, 1), Progress::Searching);
        assert_eq!(map.destination(&route), None);
        while map.advance(&mut search, &mut route, |_| 0, 5) == Progress::Searching {}
        assert_eq!(map.destination(&route), Some(top));
        let mut here = low;
        for _ in 0..map.floors().len() {
            let next = map.steer(&mut route, here, map.feet(here).xz(), 0.49).unwrap();
            assert_eq!(map.trace(here, map.feet(here).xz(), map.feet(next).xz()), Some(next));
            assert_ne!(here, next);
            here = next;
            if here == top { break; }
        }
        assert_eq!(here, top);
        // A search resumed on an exterior grid cannot consume the
        // stacked route even if both maps use the same column numbers.
        let outside = flow::Grid::new(Vec2::ZERO, glam::UVec2::splat(8), 1., |_| true);
        assert_eq!(search.advance(&outside, &mut route, |_| 0, 1), Progress::Changed);
        assert_eq!(route.end(&outside), None);
        assert_eq!(map.destination(&route), Some(top));
        map.flood(&mut flow, [other], |n| {
            if map.feet(n).y == 5. * VOXEL_M {
                f32::INFINITY
            } else {
                0.
            }
        });
        assert!(!flow.distance(top).is_finite());
        assert!(flow.distance(low).is_finite());
        Ok(())
    }

    #[test]
    fn a_filtered_seam_blocks_routes_and_motion_together() -> Result<()> {
        let allowed = |p: Vec3| p.x < 16.*VOXEL_M || p.x > 20.*VOXEL_M;
        let map = WalkMap::bake(
            IVec3::ZERO, IVec3::new(40, 10, 20), WALKER, allowed, |p| p.y == 0,
        )?;
        let a = map.locate(point(13, 1, 9)).unwrap();
        let b = map.locate(point(25, 1, 9)).unwrap();
        assert!(map.locate(point(17, 1, 9)).is_none());
        assert_eq!(map.trace(a, map.feet(a).xz(), map.feet(b).xz()), None);
        let mut flow = Routes::default();
        map.flood(&mut flow, [b], |_| 0.);
        assert!(!flow.distance(a).is_finite());
        let mut path = Path::default();
        let mut search = Pathfinder::default();
        map.begin(&mut search, a, b);
        assert_eq!(map.advance(&mut search, &mut path, |_| 0, 500), Progress::Unreachable);
        Ok(())
    }

    #[test]
    fn a_queue_at_the_nearest_gate_can_change_the_exit() -> Result<()> {
        let map = WalkMap::bake(IVec3::ZERO, IVec3::new(40, 10, 20), WALKER, |_| true, |p| p.y == 0)?;
        let at = |x| map.locate(point(x, 1, 9)).unwrap();
        let (a, b, start) = (at(3), at(35), at(15));
        let mut flow = Routes::default();
        let mut path = Path::default();
        let mut search = Pathfinder::default();
        map.flood(&mut flow, [a, b], |_| 0.);
        map.begin_to_any(&mut search, start, &flow);
        let finish = |search: &mut _, path: &mut _, flow: &Routes, crowd| {
            while map.advance_to_any(search, flow, path, |k| {
                if crowd && map.feet(k).x < 8. * VOXEL_M { 71 } else { 0 }
            }, 7) == Progress::Searching {}
            map.destination(path)
        };
        assert_eq!(finish(&mut search, &mut path, &flow, false), Some(a));
        map.begin_to_any(&mut search, start, &flow);
        assert_eq!(finish(&mut search, &mut path, &flow, true), Some(b));
        map.begin_to_any(&mut search, start, &flow);
        assert_eq!(map.advance_to_any(&mut search, &flow, &mut path, |_| 0, 1), Progress::Searching);
        map.flood(&mut flow, [a], |_| 0.);
        assert_eq!(map.advance_to_any(&mut search, &flow, &mut path, |_| 0, 50), Progress::Changed);
        assert_eq!(map.destination(&path), Some(b));
        Ok(())
    }

    #[test]
    fn low_lintel_and_pinched_corners_stop_a_body() -> Result<()> {
        let map = WalkMap::bake(IVec3::ZERO, IVec3::new(16, 12, 16), WALKER, |_| true, |p| {
            p.y == 0
                || p.x == 8 && (p.z < 4 || p.z >= 10 || p.y >= 5)
                || p.x == 5 && p.z == 3
                || p.x == 3 && p.z == 5
        })?;
        let a = map.locate(point(3, 1, 3)).unwrap();
        let b = map.locate(point(5, 1, 5)).unwrap();
        assert_eq!(map.trace(a, map.feet(a).xz(), map.feet(b).xz()), None);
        let goal = map.locate(point(13, 1, 7)).unwrap();
        let mut flow = Routes::default();
        map.flood(&mut flow, [goal], |_| 0.);
        assert!(!flow.distance(a).is_finite());
        assert!(!flow.distance(b).is_finite());
        Ok(())
    }
}
