//! Group moves in a running world. The ECS thread captures intentions,
//! a worker reserves independent destinations and plans routes, then the
//! ECS thread joins them to the walkers' current positions in small batches.
//! A slower plan cannot overwrite a later order, even for a single unit.
use super::{walk::add, Crowd, PathSearch, Unit, WalkMap};
use crate::Id;
use anyhow::{ensure, Result};
use glam::{DVec2, DVec3, Vec3Swizzles};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Destination {
    /// Shift the authored ranks of the selection so their centroid is here.
    /// Preserves orientation and spacing, including gaps between companies.
    Rally(DVec3),
    /// Preserve current offsets, including detours in progress.
    Translate(DVec3),
    /// Return to each unit's reserved spawn, then resume its patrol.
    Rejoin,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OrderReport {
    pub accepted: usize,
    pub diverted: usize,
    pub relocated: usize,
    pub unreachable: usize,
    pub superseded: usize,
}

impl OrderReport {
    pub fn total(self) -> usize {
        self.accepted + self.unreachable + self.superseded
    }
}
impl std::ops::AddAssign for OrderReport {
    fn add_assign(&mut self, rhs: Self) {
        self.accepted += rhs.accepted;
        self.diverted += rhs.diverted;
        self.relocated += rhs.relocated;
        self.unreachable += rhs.unreachable;
        self.superseded += rhs.superseded;
    }
}

struct Request {
    id: Id,
    intent: u32,
    area: Option<usize>,
    from: DVec3,
    target: DVec3,
}

/// Captures only the requested walkers and read-only maps. Safe to send
/// to a planner while the ECS continues walking the previous orders.
#[must_use]
pub struct MarchPlan {
    epoch: Arc<()>,
    maps: Vec<Arc<WalkMap>>,
    occupied: Vec<(usize, DVec2)>,
    requests: Vec<Request>,
    destination: Destination,
}

struct Field {
    map: Arc<WalkMap>,
    reserved: Vec<u8>,
}

impl Field {
    fn reserve(&mut self, id: usize) {
        // Prefer a metre between goals. In tight ranks a diagonal gap
        // (70.7 cm) is also viable, but never adjacent half-metre cells.
        for z in -1..=1 {
            for x in -1..=1 {
                let v = &mut self.reserved[add(id, x, z, self.map.width)];
                *v = (*v).max(if x * z == 0 { 2 } else { 1 });
            }
        }
    }
    fn target(&mut self, r: &Request, rejoin: bool) -> Option<(DVec3, bool)> {
        let goal = r.target.xz();
        let start = self.map.cell(r.from.xz())?;
        let wanted = self.map.cell(goal);
        // Patrol spawns can be displaced near the sampled map boundary.
        // A short order just across that boundary can still reserve a
        // nearby walkable slot. Never route beyond sampled ground.
        let nearest = goal.clamp(self.map.point(0), self.map.point(self.map.cells() - 1));
        if nearest.distance_squared(goal) > 12. * 12. {
            return None;
        }
        let component = self.map.components[start];
        if component == 0 {
            return None;
        }
        if rejoin {
            // Patrols start at the exact spawn, never an adjacent slot.
            return (self.map.components[wanted?] == component).then_some((r.target, false));
        }
        let find = |radius, max| {
            self.map.nearest(nearest, radius, |i| {
                self.map.components[i] == component && self.reserved[i] <= max
            })
        };
        let cell = find(5, 0).or_else(|| find(24, 1))?;
        if wanted.is_none() && self.map.point(cell).distance_squared(goal) > 12. * 12. {
            return None;
        }
        self.reserve(cell);
        Some((self.map.foot(cell), Some(cell) != wanted))
    }
}

pub struct MarchPlanner {
    epoch: Arc<()>,
    fields: Vec<Field>,
    pending: std::vec::IntoIter<Request>,
    search: PathSearch,
    rejoin: bool,
}

struct Route {
    id: Id,
    intent: u32,
    from: DVec3,
    points: Vec<DVec3>,
    relocated: bool,
}

/// Consumption is linear. Each resolved order is either installed once,
/// superseded, or reported as unreachable with the previous route intact.
#[must_use]
pub struct Orders {
    epoch: Arc<()>,
    routes: Vec<Route>,
    unreachable: usize,
    rejoin: bool,
}

/// Compact game-facing roster. IDs refer back to the authored formations,
/// while counts reflect live units, including any individual reassignments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Company {
    pub id: Id,
    pub team: u32,
    pub material: u8,
    pub units: usize,
    pub selected: usize,
}

impl Crowd {
    pub fn companies(&self) -> Vec<Company> {
        let mut roster: Vec<_> = self
            .groups
            .iter()
            .map(|g| Company {
                id: g.id,
                team: g.team,
                material: g.uniform[1],
                units: 0,
                selected: 0,
            })
            .collect();
        for (_, u) in self.world.read::<Unit>().iter() {
            let row = &mut roster[u.group as usize];
            row.units += 1;
            row.selected += usize::from(u.selected());
        }
        roster
    }

    /// Select exactly these runtime IDs, or add them to the existing set.
    /// Missing IDs are ignored. Return the new total.
    pub fn mark_units(&mut self, ids: &[Id], additive: bool) -> usize {
        let mut units = self.world.write::<Unit>();
        let mut count = 0;
        for (_, unit) in units.iter_mut() {
            if !additive {
                unit.set_selected(false);
            }
            count += usize::from(unit.selected());
        }
        for id in ids {
            if let Some(u) = self.world.by_id(*id).and_then(|e| units.get_mut(e)) {
                count += usize::from(!u.selected());
                u.set_selected(true);
            }
        }
        count
    }

    /// Select a whole company by its authored ID, or every unit with None.
    pub fn mark_formation(&mut self, formation: Option<Id>, additive: bool) -> usize {
        let mut count = 0;
        for (_, unit) in self.world.write::<Unit>().iter_mut() {
            let chosen = formation.is_none_or(|id| self.groups[unit.group as usize].id == id);
            unit.set_selected(chosen || (additive && unit.selected()));
            count += usize::from(unit.selected());
        }
        count
    }

    pub fn halt_selected(&mut self) -> usize {
        let mut count = 0;
        for (_, unit) in self.world.write::<Unit>().iter_mut() {
            if unit.selected() {
                unit.halt();
                count += 1;
            }
        }
        count
    }

    /// Issue an intent without stopping the units. A failed route keeps
    /// its old movement. A later command invalidates only overlapping IDs.
    pub fn plan_selected(&mut self, destination: Destination) -> Result<MarchPlan> {
        if let Destination::Rally(p) | Destination::Translate(p) = destination {
            ensure!(p.length_squared().is_finite(), "invalid group destination");
        }
        let mut maps = vec![None; self.walk_stats.maps];
        for group in &self.groups {
            if let Some(g) = &group.ground {
                maps[g.area] = Some(Arc::clone(&g.map));
            }
        }
        let mut requests = Vec::new();
        let mut occupied = Vec::new();
        for (_, u) in self.world.write::<Unit>().iter_mut() {
            let group = &self.groups[u.group as usize];
            let area = group.ground.as_ref().map(|g| g.area);
            if !u.selected() {
                if let Some(a) = area.filter(|_| !u.on_patrol()) {
                    occupied.push((a, u.goal().xz()));
                }
                continue;
            }
            let from = u.position();
            let target = match destination {
                Destination::Translate(delta) => from + delta,
                Destination::Rally(_) => group.ideal(u.slot()),
                Destination::Rejoin => group.spawn_at(u.slot()),
            };
            u.intent = u.intent.wrapping_add(1);
            requests.push(Request {
                id: u.id(),
                intent: u.intent,
                area,
                from,
                target,
            });
        }
        ensure!(!requests.is_empty(), "select units first");
        Ok(MarchPlan {
            epoch: self.order_epoch.clone(),
            maps: maps.into_iter().map(Option::unwrap).collect(),
            occupied,
            requests,
            destination,
        })
    }

    /// Install the portions still current. The walker can have moved while
    /// planning. Join at the first clear corner or stitch a short connector
    /// back to the planned route. Neither path teleports across a blocker.
    pub fn apply_orders(&mut self, orders: Orders, search: &mut PathSearch) -> OrderReport {
        let mut report = OrderReport {
            unreachable: orders.unreachable,
            ..Default::default()
        };
        if !Arc::ptr_eq(&orders.epoch, &self.order_epoch) {
            report.superseded = orders.routes.len();
            return report;
        }
        let mut units = self.world.write::<Unit>();
        let mut connector = Vec::new();
        for mut route in orders.routes {
            let Some(u) = self
                .world
                .by_id(route.id)
                .and_then(|e| units.get_mut(e))
                .filter(|u| u.intent == route.intent)
            else {
                report.superseded += 1;
                continue;
            };
            let here = u.position().xz();
            if let Some(g) = &self.groups[u.group as usize].ground {
                if here != route.from.xz() && !g.map.straight(here, route.points[0].xz()) {
                    if !search.route(&g.map, here, route.from.xz(), &mut connector) {
                        report.unreachable += 1;
                        continue;
                    }
                    route.points.splice(0..0, connector.drain(..));
                }
            }
            let diverted = route.points.len() > 1;
            if u.follow(route.points, orders.rejoin).is_ok() {
                u.reserved = !orders.rejoin;
                report.accepted += 1;
                report.diverted += usize::from(diverted);
                report.relocated += usize::from(route.relocated);
            } else {
                report.unreachable += 1;
            }
        }
        report
    }
}

impl MarchPlan {
    pub fn count(&self) -> usize {
        self.requests.len()
    }

    pub fn planner(mut self) -> MarchPlanner {
        // Stable tie-breaking for slots near a blocker even if unrelated
        // game components have rearranged ECS storage.
        self.requests.sort_unstable_by_key(|r| r.id);
        if let Destination::Rally(center) = self.destination {
            let origin = self.requests[0].target;
            let centroid = self
                .requests
                .iter()
                .map(|r| r.target - origin)
                .sum::<DVec3>()
                / self.requests.len() as f64;
            for r in &mut self.requests {
                r.target = center + ((r.target - origin) - centroid);
            }
        }
        let mut fields: Vec<_> = self
            .maps
            .into_iter()
            .map(|map| Field {
                reserved: vec![0; map.cells()],
                map,
            })
            .collect();
        for (area, p) in self.occupied {
            let field = &mut fields[area];
            if let Some(cell) = field.map.cell(p).filter(|i| field.map.edges[*i] != 0) {
                field.reserve(cell);
            }
        }
        MarchPlanner {
            epoch: self.epoch,
            fields,
            pending: self.requests.into_iter(),
            search: Default::default(),
            rejoin: self.destination == Destination::Rejoin,
        }
    }
}

impl MarchPlanner {
    pub fn remaining(&self) -> usize {
        self.pending.len()
    }

    /// Batches share the same reservations and path search scratch. Varying
    /// the processing budget never changes the chosen slots or routes.
    pub fn next_batch(&mut self, budget: usize) -> Option<Orders> {
        self.next_batch_with(budget, &mut [])
    }

    /// Parallel version for a game with a routing pool. One workspace
    /// per partition. Reserve destinations in ID order, then compute the
    /// independent detours in parallel on the calling Rayon pool. Passing
    /// zero workspaces uses the planner's own serial search. Results are
    /// returned in the same order regardless of worker count.
    pub fn next_batch_with(&mut self, budget: usize, scratch: &mut [PathSearch]) -> Option<Orders> {
        use rayon::prelude::*;
        let count = self.remaining().min(budget);
        if count == 0 {
            return None;
        }
        let mut assigned = Vec::with_capacity(count);
        for mut r in self.pending.by_ref().take(count) {
            let mut relocated = false;
            if let Some(i) = r.area {
                let Some((target, moved)) = self.fields[i].target(&r, self.rejoin) else {
                    continue;
                };
                r.target = target;
                relocated = moved;
            }
            assigned.push((r, relocated));
        }
        let fields = &self.fields;
        let solve = |r: &Request, relocated: bool, search: &mut PathSearch| {
            let mut points = Vec::new();
            if let Some(i) = r.area {
                if !search.march(&fields[i].map, r.from.xz(), r.target.xz(), &mut points) {
                    return None;
                }
            } else {
                points.push(r.target);
            }
            Some(Route {
                id: r.id,
                intent: r.intent,
                from: r.from,
                points,
                relocated,
            })
        };
        let routes: Vec<_> = if scratch.len() < 2 || assigned.len() < 16 || fields.is_empty() {
            let search = scratch.first_mut().unwrap_or(&mut self.search);
            assigned
                .iter()
                .filter_map(|(r, m)| solve(r, *m, search))
                .collect()
        } else {
            let width = assigned.len().div_ceil(scratch.len());
            let solve = &solve;
            assigned
                .par_chunks(width)
                .zip(scratch.par_iter_mut())
                .flat_map_iter(|(part, search)| {
                    part.iter().filter_map(move |(r, m)| solve(r, *m, search))
                })
                .collect()
        };
        let unreachable = count - routes.len();
        Some(Orders {
            epoch: self.epoch.clone(),
            routes,
            unreachable,
            rejoin: self.rejoin,
        })
    }
}
