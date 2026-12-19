//! Bounded local navigation for a grounded voxel character.
pub(crate) mod changes;
pub mod avoid;
pub mod flow;
pub mod layers;
pub mod height;
mod discs;
pub use discs::DiscMotion;
mod proximity;
pub use proximity::Proximity;
pub mod traffic;
pub mod search;
use crate::character::{sweep_box, Character};
use crate::voxels::WorldVoxels;
use crate::VOXEL_M;
use anyhow::{ensure, Result};
use glam::DVec3;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

const UNIT: f64 = VOXEL_M as f64;

/// The local search box extends this far from the start on each axis.
/// Larger strides use fewer nodes but may miss tight turns.
#[derive(Clone, Copy, Debug)]
pub struct GroundLimits {
    pub radius_voxels: u16,
    pub stride_voxels: u8,
    pub max_expansions: u32,
}

impl Default for GroundLimits {
    fn default() -> Self {
        Self {
            radius_voxels: 256,
            stride_voxels: 8,
            max_expansions: 2048,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroundStatus {
    Searching,
    Found,
    BlockedStart,
    BlockedGoal,
    OutsideBounds,
    Unreachable,
    BudgetExhausted,
    Invalidated,
}

#[derive(Clone, Debug)]
pub struct GroundRoute {
    /// Feet in absolute world metres, including both the start and the goal.
    feet_m: Vec<DVec3>,
    watch: changes::Watch,
}

impl GroundRoute {
    pub fn feet_m(&self) -> &[DVec3] {
        &self.feet_m
    }

    /// A nearby edit, a collision-cache reset or a different world
    /// requires a new query. Distant edits leave the route usable.
    pub fn is_current(&self, world: &WorldVoxels) -> bool {
        self.watch.current(world.collision_version)
    }
}

// X and Z are offsets from the start in strides. Y is a signed voxel floor
// plane, so a bridge and the passage under it remain distinct search nodes.
type Node = (i32, i64, i32);

struct Visited {
    centre: DVec3,
    cost: u32,
    parent: Option<Node>,
}

pub struct GroundSearch {
    agent: Character,
    goal: DVec3,
    limits: GroundLimits,
    stride: f64,
    watch: changes::Watch,
    status: GroundStatus,
    expanded: u32,
    // Prefer lower remaining distance when f scores tie. The node breaks
    // remaining ties deterministically, independently of hash table ordering.
    open: BinaryHeap<Reverse<(u32, u32, Node)>>,
    visited: HashMap<Node, Visited>,
    route: Option<GroundRoute>,
}

fn feet(centre: DVec3, half: DVec3) -> DVec3 {
    centre - DVec3::Y * half.y
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= (2. * f64::EPSILON * a.abs().max(b.abs())).clamp(1e-10, UNIT * 1e-5)
}

fn supported(world: &mut WorldVoxels, centre: DVec3, half: DVec3) -> Result<bool> {
    let hit = sweep_box(world, centre, half, -DVec3::Y * UNIT)?;
    Ok(hit.is_some_and(|h| !h.inside && h.normal[1] > 0 && h.fraction < 1e-6))
}

impl WorldVoxels {
    /// Cover the whole character and clearance checked by climb and
    /// support sweeps, including a voxel at plane and chunk boundaries.
    fn watch_ground(&mut self, lo: DVec3, hi: DVec3, agent: Character) -> changes::Watch {
        let pad = agent.half_m + DVec3::splat(UNIT) + DVec3::Y * agent.max_step_m;
        self.navigation.watch(
            self.collision_version,
            ((lo - pad) / UNIT).floor().as_i64vec3().to_array(),
            ((hi + pad) / UNIT).ceil().as_i64vec3().to_array(),
        )
    }

    /// Start a local path query from the character's current stance to an
    /// exact supported foot position. Advance the query in bounded slices.
    pub fn ground_path(
        &mut self,
        agent: Character,
        goal_feet_m: DVec3,
        limits: GroundLimits,
    ) -> Result<GroundSearch> {
        ensure!(
            limits.stride_voxels > 0,
            "navigation stride must be at least one voxel"
        );
        ensure!(
            goal_feet_m.is_finite() && agent.max_step_m.is_finite() && agent.max_step_m >= 0.,
            "invalid navigation goal or step height"
        );
        let goal = goal_feet_m + DVec3::Y * agent.half_m.y;
        let radius = f64::from(limits.radius_voxels) * UNIT;
        let status = if !supported(self, agent.centre_m, agent.half_m)? {
            GroundStatus::BlockedStart
        } else if (goal - agent.centre_m).abs().max_element() > radius {
            GroundStatus::OutsideBounds
        } else if !supported(self, goal, agent.half_m)? {
            GroundStatus::BlockedGoal
        } else {
            GroundStatus::Searching
        };
        let mut search = GroundSearch {
            agent,
            goal,
            limits,
            stride: f64::from(limits.stride_voxels) * UNIT,
            watch: self.watch_ground(agent.centre_m - radius, agent.centre_m + radius, agent),
            status,
            expanded: 0,
            open: BinaryHeap::new(),
            visited: HashMap::new(),
            route: None,
        };
        if status == GroundStatus::Searching {
            search.enqueue(
                (
                    0,
                    (feet(agent.centre_m, agent.half_m).y / UNIT).round() as i64,
                    0,
                ),
                agent.centre_m,
                0,
                None,
            );
        }
        Ok(search)
    }
}

impl GroundSearch {
    pub fn status(&self) -> GroundStatus {
        self.status
    }
    pub fn expanded(&self) -> u32 {
        self.expanded
    }
    pub fn route(&self) -> Option<&GroundRoute> {
        self.route.as_ref()
    }

    fn enqueue(&mut self, node: Node, centre: DVec3, cost: u32, parent: Option<Node>) {
        if self.visited.get(&node).is_some_and(|v| v.cost <= cost) {
            return;
        }
        // Only one diagonal connector to the exact endpoint is permitted.
        // Discount that final stride to keep the four-neighbour heuristic admissible.
        let dx = ((self.goal.x - centre.x).abs() / self.stride).ceil() as u32;
        let dz = ((self.goal.z - centre.z).abs() / self.stride).ceil() as u32;
        let h = (dx + dz).saturating_sub(u32::from(dx != 0 && dz != 0));
        self.visited.insert(
            node,
            Visited {
                centre,
                cost,
                parent,
            },
        );
        self.open.push(Reverse((cost.saturating_add(h), h, node)));
    }

    // If the whole swept box is free and there is solid support below
    // every point on the centre line, the controller can neither step
    // up nor fall. Use two box queries instead of checking each voxel
    // separately. Extra cells on the sides make the test conservative
    // at large signed coordinates and at voxel boundaries.
    fn level(&self, world: &mut WorldVoxels, from: DVec3, to: DVec3) -> bool {
        let half = self.agent.half_m / UNIT;
        let start = from / UNIT;
        let end = DVec3::new(to.x / UNIT, start.y, to.z / UNIT);
        let plane = (start.y - half.y).round();
        if start.y - plane != half.y
            || half.min_element() < 0.5
            || (start.abs().max(end.abs()) + half + (end - start).abs()).max_element()
                + self.agent.max_step_m / UNIT
                >= (1u64 << 52) as f64
        {
            return false;
        }
        let low = start.min(end);
        let high = start.max(end);
        let y = plane as i64;
        let lo = [
            (low.x - half.x).floor() as i64 - 1,
            y,
            (low.z - half.z).floor() as i64 - 1,
        ];
        let hi = [
            (high.x + half.x).ceil() as i64,
            y + (2. * half.y).ceil() as i64 - 1,
            (high.z + half.z).ceil() as i64,
        ];
        !world.any_solid(lo, hi)
            && world.all_solid(
                [low.x.floor() as i64, y - 1, low.z.floor() as i64],
                [high.x.floor() as i64, y - 1, high.z.floor() as i64],
            )
    }

    /// Short controller sweeps protect pits, stairs and thin obstacles
    /// between lattice points wherever the flat test is inconclusive.
    fn edge(&self, world: &mut WorldVoxels, from: DVec3, to: DVec3) -> Result<Option<DVec3>> {
        if (to.x - from.x).abs().max((to.z - from.z).abs()) > UNIT && self.level(world, from, to) {
            return Ok(Some(DVec3::new(to.x, from.y, to.z)));
        }
        self.sweep_edge(world, from, to)
    }

    fn sweep_edge(&self, world: &mut WorldVoxels, from: DVec3, to: DVec3) -> Result<Option<DVec3>> {
        let mut agent = self.agent;
        agent.centre_m = from;
        let delta = DVec3::new(to.x - from.x, 0., to.z - from.z);
        let radius = f64::from(self.limits.radius_voxels) * UNIT;
        let steps = (delta.abs().max_element() / UNIT).ceil() as u32;
        for i in 1..=steps {
            let next = if i == steps {
                to
            } else {
                from + delta * (f64::from(i) / f64::from(steps))
            };
            let horizontal = DVec3::new(next.x - agent.centre_m.x, 0., next.z - agent.centre_m.z);
            // A tiny downward displacement also tests contact with a flat
            // floor for a character configured with zero automatic step height.
            let moved = agent.follow_ground(world, horizontal, -UNIT * 1e-5)?;
            if moved.inside
                || (moved.centre_m.y - self.agent.centre_m.y).abs() > radius
                || !moved.floor
                || !close(moved.centre_m.x, next.x)
                || !close(moved.centre_m.z, next.z)
            {
                return Ok(None);
            }
            agent.centre_m = moved.centre_m;
        }
        Ok(Some(agent.centre_m))
    }

    fn finish(&mut self, world: &mut WorldVoxels, mut node: Node) {
        let mut points = vec![feet(self.goal, self.agent.half_m)];
        loop {
            let current = &self.visited[&node];
            let p = feet(current.centre, self.agent.half_m);
            if points.last() != Some(&p) {
                points.push(p);
            }
            let Some(parent) = current.parent else { break };
            node = parent;
        }
        points.reverse();
        // No future search nodes can influence this route. Keep the
        // envelope of its connectors, including intermediate stairs. An
        // edge samples once per voxel and can step at most once per sample.
        let (mut lo, mut hi) = (self.goal, self.goal);
        for &p in &points {
            let centre = p + DVec3::Y * self.agent.half_m.y;
            lo = lo.min(centre);
            hi = hi.max(centre);
        }
        let climb = self.agent.max_step_m * f64::from(self.limits.stride_voxels);
        let radius = f64::from(self.limits.radius_voxels) * UNIT;
        lo.y = (lo.y - climb).max(self.agent.centre_m.y - radius);
        hi.y = (hi.y + climb).min(self.agent.centre_m.y + radius);
        self.watch = world.watch_ground(lo, hi, self.agent);
        self.route = Some(GroundRoute {
            feet_m: points,
            watch: self.watch.clone(),
        });
        self.status = GroundStatus::Found;
    }

    /// Examine at most `work` frontier entries, including obsolete entries.
    /// A zero budget leaves a current search resumable. The total expansion
    /// limit counts each live node once per expansion.
    pub fn advance(&mut self, world: &mut WorldVoxels, work: usize) -> Result<GroundStatus> {
        if !self.watch.current(world.collision_version) {
            self.route = None;
            self.status = GroundStatus::Invalidated;
        }
        if self.status != GroundStatus::Searching {
            return Ok(self.status);
        }
        let start = self.agent.centre_m;
        let radius = f64::from(self.limits.radius_voxels) * UNIT;
        for _ in 0..work {
            let Some(Reverse((score, h, node))) = self.open.pop() else {
                self.status = GroundStatus::Unreachable;
                break;
            };
            let current = &self.visited[&node];
            let (from, cost) = (current.centre, current.cost);
            if score != cost.saturating_add(h) {
                continue;
            }
            if self.expanded >= self.limits.max_expansions {
                self.status = GroundStatus::BudgetExhausted;
                break;
            }
            self.expanded += 1;
            if (self.goal.x - from.x)
                .abs()
                .max((self.goal.z - from.z).abs())
                <= self.stride
            {
                if let Some(end) = self.edge(world, from, self.goal)? {
                    if close(end.y, self.goal.y) {
                        self.finish(world, node);
                        break;
                    }
                }
            }
            for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
                let (x, z) = (node.0 + dx, node.2 + dz);
                let target =
                    start + DVec3::new(f64::from(x) * self.stride, 0., f64::from(z) * self.stride);
                if (target - start).abs().max_element() > radius {
                    continue;
                }
                if let Some(end) = self.edge(world, from, target)? {
                    if (end.y - start.y).abs() <= radius {
                        let y = (feet(end, self.agent.half_m).y / UNIT).round() as i64;
                        self.enqueue((x, y, z), end, cost + 1, Some(node));
                    }
                }
            }
        }
        Ok(self.status)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowStatus {
    Walking,
    Arrived,
    Blocked,
    Invalidated,
}

impl GroundRoute {
    /// Follow one waypoint at walking speed using the normal gravity and
    /// collision step. Keep `next` (initially zero) with this agent. The
    /// caller can replan if the character is displaced or its route changes.
    pub fn walk(
        &self,
        next: &mut usize,
        world: &mut WorldVoxels,
        agent: &mut Character,
        speed_m_s: f64,
        gravity: f64,
        dt: f64,
    ) -> Result<FollowStatus> {
        if !self.is_current(world) {
            return Ok(FollowStatus::Invalidated);
        }
        ensure!(
            speed_m_s.is_finite() && speed_m_s > 0. && dt.is_finite() && dt > 0.,
            "invalid navigation speed or timestep"
        );
        let here = feet(agent.centre_m, agent.half_m);
        while let Some(&goal) = self.feet_m.get(*next) {
            let delta = DVec3::new(goal.x - here.x, 0., goal.z - here.z);
            if close(here.x, goal.x) && close(here.z, goal.z) {
                if !close(here.y, goal.y) {
                    return Ok(FollowStatus::Blocked);
                }
                *next += 1;
                continue;
            }
            let velocity = delta * (speed_m_s / delta.length()).min(1. / dt);
            let moved = agent.step(world, velocity, false, gravity, dt)?;
            if moved.inside
                || !moved.floor
                || (close(moved.centre_m.x, here.x) && close(moved.centre_m.z, here.z))
            {
                return Ok(FollowStatus::Blocked);
            }
            return Ok(FollowStatus::Walking);
        }
        Ok(FollowStatus::Arrived)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxels::Phase;
    use std::sync::Arc;
    use voxel_engine::source::{RegionClass, VoxelSource};

    struct Platform(i64);
    impl VoxelSource for Platform {
        fn classify(&self, o: [i64; 3], _: i64) -> RegionClass {
            if o[1] < self.0 {
                RegionClass::Solid(1)
            } else {
                RegionClass::Empty
            }
        }
        fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            unreachable!()
        }
    }

    #[test]
    fn flat_clearance_matches_controller_sweeps_with_pits_overhangs_and_chunk_seams() {
        let mut seed = 157u32;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            f64::from(seed) / f64::from(u32::MAX)
        };
        let mut fast = 0;
        for base in [-32_000_000i64, 0, 32_000_000] {
            let mut phase = [Phase::Nothing; 256];
            phase[1] = Phase::Solid;
            phase[2] = Phase::Liquid;
            let mut world = WorldVoxels::new(Arc::new(Platform(base)), phase);
            let origin = DVec3::splat(base as f64) * UNIT;
            let mut agent = Character::from_eye(origin + DVec3::Y * 1.625);
            agent.grounded = true;
            let mut search = world
                .ground_path(agent, origin, GroundLimits::default())
                .unwrap();
            for i in 0..4096 {
                let mut start =
                    origin + DVec3::new(32. * random() - 16., 0., 32. * random() - 16.) * UNIT;
                let end = start + DVec3::new(48. * random() - 24., 0., 48. * random() - 24.) * UNIT;
                let half =
                    DVec3::new([0.5, 1.25, 5., 7.2][i % 4], [9., 14., 14.1][i % 3], 3.) * UNIT;
                search.agent.half_m = half;
                search.agent.max_step_m = if i % 7 == 0 { 0. } else { 0.25 };
                start.y += half.y;
                let mut p = ((start + end) * (0.5 / UNIT))
                    .floor()
                    .as_i64vec3()
                    .to_array();
                p[1] = base + [-1, 0, 17, 28, 35][i % 5];
                let was = world.at(p).1;
                let mat = match i % 6 {
                    0 | 1 => 2,
                    2 => 0,
                    3 => was,
                    _ => 1,
                };
                world.patch(p, mat);
                let reference = search.sweep_edge(&mut world, start, end).unwrap();
                let result = search.edge(&mut world, start, end).unwrap();
                if search.level(&mut world, start, end) {
                    fast += 1;
                }
                assert_eq!(result.is_some(), reference.is_some(), "edge {i} at {base}");
                if let Some(point) = result {
                    assert!(point.abs_diff_eq(reference.unwrap(), 1e-9));
                }
                world.patch(p, was);
            }
        }
        assert!(fast > 3000, "only {fast} fast edges");
    }
}
