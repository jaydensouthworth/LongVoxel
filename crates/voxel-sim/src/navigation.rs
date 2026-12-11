//! Bounded local navigation for a grounded voxel character.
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
    version: (u64, u64),
}

impl GroundRoute {
    pub fn feet_m(&self) -> &[DVec3] {
        &self.feet_m
    }

    /// An edit, a collision-cache reset or a different world requires a new query.
    pub fn is_current(&self, world: &WorldVoxels) -> bool {
        self.version == world.collision_version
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
    version: (u64, u64),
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
            version: self.collision_version,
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

    /// Test a whole edge with the grounded controller. Short sweeps keep a
    /// character from crossing pits or thin obstacles between lattice points.
    fn edge(&self, world: &mut WorldVoxels, from: DVec3, to: DVec3) -> Result<Option<DVec3>> {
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

    fn finish(&mut self, mut node: Node) {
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
        self.route = Some(GroundRoute {
            feet_m: points,
            version: self.version,
        });
        self.status = GroundStatus::Found;
    }

    /// Examine at most `work` frontier entries, including obsolete entries.
    /// A zero budget leaves a current search resumable. The total expansion
    /// limit counts each live node once per expansion.
    pub fn advance(&mut self, world: &mut WorldVoxels, work: usize) -> Result<GroundStatus> {
        if self.version != world.collision_version {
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
                        self.finish(node);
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
