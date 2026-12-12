use super::walk::{dimensions, Input};
use super::{walk::add, Crowd, Group, PathSearch, WalkMap};
use anyhow::{ensure, Context, Result};
use glam::{DVec2, DVec3, Vec3Swizzles};
use rayon::prelude::*;
use std::sync::Arc;

pub(super) struct Ground {
    pub map: Arc<WalkMap>,
    pub area: usize,
    pub slots: Arc<[Slot]>,
    // A* uses the grid, rank/file schedule and exact reserved cells.
    // Recompute reservations before reusing these paths. An unrelated
    // company can displace a start or turn without editing this group.
    orders: Box<[u32]>,
    files: u32,
    stride: usize,
    paces: Box<[f64]>,
}

impl Ground {
    pub(super) fn pace(&self, slot: u32) -> f64 {
        self.paces.get(slot as usize).copied().unwrap_or(1.)
    }
}

pub(super) struct Slot {
    pub at: DVec3,
    pub offsets: Box<[DVec3]>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalkStats {
    pub maps: usize,
    pub reused_maps: usize,
    /// Individual patrols shared with the last build after reserving cells.
    pub reused_paths: usize,
    pub cells: usize,
    pub blocked: usize,
    pub grounded: usize,
    /// Slots shifted out of a blocked or already occupied spawn cell.
    pub relocated: usize,
    /// Units whose patrol required an intermediate corner.
    pub diverted: usize,
    pub segments: usize,
}

impl Crowd {
    pub fn walk_stats(&self) -> WalkStats {
        self.walk_stats
    }
    /// The ground snapshot covering a unit and its authored route. Games
    /// can use it to plan their own orders in the same coordinate space.
    pub fn walk_map(&self, id: crate::Id) -> Option<&WalkMap> {
        let i = self.unit(id)?.group as usize;
        Some(&self.groups[i].ground.as_ref()?.map)
    }
}

struct Area {
    min: DVec2,
    max: DVec2,
    members: Vec<usize>,
}

impl Area {
    fn of(index: usize, group: &Group) -> Self {
        let rank = group.rank_step.xz() * (group.source.size[0] - 1) as f64;
        let file = group.file_step.xz() * (group.files - 1) as f64;
        let mut lo = DVec2::ZERO;
        let mut hi = DVec2::ZERO;
        for at in &group.route {
            lo = lo.min(at.xz());
            hi = hi.max(at.xz());
        }
        let padding = DVec2::splat(14. + group.source.roam_m as f64);
        Self {
            min: group.origin.xz() + rank.min(DVec2::ZERO) + file.min(DVec2::ZERO) + lo - padding,
            max: group.origin.xz() + rank.max(DVec2::ZERO) + file.max(DVec2::ZERO) + hi + padding,
            members: vec![index],
        }
    }
    fn overlaps(&self, other: &Self) -> bool {
        self.min.cmple(other.max).all() && other.min.cmple(self.max).all()
    }
}

fn areas(groups: &[(Group, u32)]) -> Vec<Area> {
    let mut areas = Vec::<Area>::new();
    for (i, (group, _)) in groups.iter().enumerate() {
        if !group.source.grounded {
            continue;
        }
        let mut area = Area::of(i, group);
        // Nearby groups share storage and reserve spawns together. Widely
        // separated sites never cause sampling of the terrain in between.
        while let Some(index) = areas.iter().position(|a| a.overlaps(&area)) {
            let other = areas.swap_remove(index);
            area.min = area.min.min(other.min);
            area.max = area.max.max(other.max);
            area.members.extend(other.members);
        }
        areas.push(area);
    }
    areas
}

pub(super) fn validate(groups: &[(Group, u32)]) -> Result<()> {
    for area in areas(groups) {
        dimensions(area.min, area.max)?;
    }
    Ok(())
}

pub(super) fn prepare(input: &Input, groups: &mut [(Group, u32)]) -> Result<WalkStats> {
    let mut stats = WalkStats::default();
    for mut area in areas(groups) {
        let size = dimensions(area.min, area.max)?;
        let reuse = area
            .members
            .iter()
            .filter_map(|&i| input.previous.get(&groups[i].0.id))
            .find(|prior| prior.map.has_extent(size));
        let map = if let Some(prior) = reuse {
            stats.reused_maps += 1;
            prior.map.clone()
        } else {
            Arc::new(WalkMap::from_input(input, area.min, area.max)?)
        };
        stats.maps += 1;
        stats.cells += map.cells();
        stats.blocked += map.blocked();
        let mut reserved = vec![false; map.cells()];
        // Neighbours reach corresponding patrol turns together. Reserve
        // destinations even where a tree occupies the ideal slots. A sparse
        // table avoids multiplying the grid by the length of the route.
        let mut turning = std::collections::HashSet::new();
        area.members.sort_unstable();
        for index in area.members {
            let (g, count) = &mut groups[index];
            let stride = 1 + g.route.len();
            let mut orders = Vec::with_capacity(*count as usize * stride);
            for slot in 0..*count {
                let desired = g.ideal(slot).xz();
                let start = map
                    .nearest(desired, 24, |n| {
                        // A small island of clear ground may fit the
                        // walker but offer no exit past a steep ledge.
                        // Reserve a spawn only where its patrol can run.
                        !reserved[n]
                            && g.route.iter().all(|q| {
                                q.xz() == DVec2::ZERO
                                    || map
                                        .nearest(map.point(n) + q.xz(), 24, |goal| {
                                            map.components[goal] == map.components[n]
                                        })
                                        .is_some()
                            })
                    })
                    .with_context(|| {
                        format!(
                            "formation {:?} has no clear spawn near {desired} for slot {slot}",
                            g.id
                        )
                    })?;
                if Some(start) != map.cell(desired) {
                    stats.relocated += 1;
                }
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        reserved[add(start, dx, dz, map.width)] = true;
                    }
                }
                orders.push(start);
                for (index, delta) in g.route.iter().enumerate() {
                    if delta.xz() == DVec2::ZERO {
                        orders.push(start);
                        continue;
                    }
                    let p = map.point(start) + delta.xz();
                    let reachable = |n: usize| map.components[n] == map.components[start];
                    let chosen = map
                        .nearest(p, 24, |n| reachable(n) && !turning.contains(&(index, n)))
                        // A narrow passage can still be used in single file.
                        .or_else(|| map.nearest(p, 24, reachable))
                        .context("no reachable patrol turn")?;
                    orders.push(chosen);
                    for dz in -1..=1 {
                        for dx in -1..=1 {
                            turning.insert((index, add(chosen, dx, dz, map.width)));
                        }
                    }
                }
            }
            stats.grounded += *count as usize;
            let reuse = input.previous.get(&g.id).filter(|prior| {
                Arc::ptr_eq(&prior.map, &map)
                    && prior.files == g.files
                    && prior.stride == stride
                    && prior
                        .orders
                        .iter()
                        .map(|&x| x as usize)
                        .eq(orders.iter().copied())
            });
            let slots = if let Some(prior) = reuse {
                stats.reused_paths += prior.slots.len();
                prior.slots.clone()
            } else {
                Planner::routes(&map, g, &orders, stride)
                    .with_context(|| format!("formation {:?} patrol", g.id))?
                    .into()
            };
            for slot in slots.iter() {
                stats.diverted += usize::from(slot.offsets.len() > g.route.len());
                stats.segments += slot.offsets.len();
            }
            g.ground = Some(Arc::new(Ground {
                map: map.clone(),
                area: stats.maps - 1,
                slots,
                files: g.files,
                stride,
                paces: Box::default(),
                // dimensions() caps maps at 4,194,304 cells.
                orders: orders.into_iter().map(|n| n as u32).collect(),
            }));
        }
    }
    match_pace(groups);
    Ok(stats)
}

// Match circuit durations across companies that share a march. The
// longest detour at its author's speed sets the minimum time. All cut
// their pace proportionately, including companies on other walk maps.
// Rounding to a fixed tick at each corner can still cause slight drift.
fn match_pace(groups: &mut [(Group, u32)]) {
    let mut times = std::collections::BTreeMap::<String, f64>::new();
    for (g, _) in groups.iter() {
        if let (Some(name), Some(ground)) = (&g.source.march, &g.ground) {
            let longest = ground.slots.iter().map(Slot::length).fold(0., f64::max);
            let time = times.entry(name.clone()).or_default();
            *time = time.max(longest / f64::from(g.speed_mps));
        }
    }
    for (g, _) in groups {
        if let (Some(name), Some(ground)) = (&g.source.march, &mut g.ground) {
            let full_distance = times[name] * f64::from(g.speed_mps);
            if full_distance > 0. {
                let ground = Arc::get_mut(ground).expect("ground has not been shared yet");
                // Pacing depends on other companies in this march, even on
                // other maps. Keep it separate from immutable path geometry.
                ground.paces = ground
                    .slots
                    .iter()
                    .map(|slot| (slot.length() / full_distance).min(1.))
                    .collect();
            }
        }
    }
}

impl Slot {
    fn length(&self) -> f64 {
        let mut last = DVec3::ZERO;
        let mut result = 0.;
        for &end in &self.offsets {
            result += last.distance(end);
            last = end;
        }
        result
    }

    // One sample per half metre on the dominant axis. Spread the cost
    // onto adjacent cells so a planner cannot dodge a queue by walking
    // along the other side of the same cell boundary. WalkMap blocks its
    // outer ring, so every sample has four neighbours.
    fn add_traffic(&self, map: &WalkMap, traffic: &mut [u16], round_trip: bool) {
        let mut prev = self.at.xz();
        let steps = self.offsets.len();
        let n = if round_trip { steps / 2 } else { steps };
        for &offset in &self.offsets[..n] {
            let end = self.at.xz() + offset.xz();
            let d = end - prev;
            let samples = (d.abs().max_element() * 2.).round() as usize;
            for j in 0..samples {
                let p = prev + d * (j as f64 / samples as f64);
                let i = map.cell(p).expect("a route stays inside its map");
                traffic[i] = traffic[i].saturating_add(2);
                for index in [i + 1, i - 1, i + map.width, i - map.width] {
                    traffic[index] = traffic[index].saturating_add(1);
                }
            }
            prev = end;
        }
    }
}

#[derive(Default)]
struct Planner {
    search: PathSearch,
    path: Vec<usize>,
}

impl Planner {
    // Interleave ranks and files. Each wave sees the same, immutable
    // reservations regardless of Rayon worker count. Later waves spread
    // onto available alternatives before steering begins.
    fn routes(map: &WalkMap, group: &Group, orders: &[usize], stride: usize) -> Result<Vec<Slot>> {
        let count = orders.len() / stride;
        let batches = if stride == 1 {
            1
        } else {
            count.div_ceil(256).min(16)
        };
        let mut traffic = if batches == 1 {
            Vec::new()
        } else {
            vec![0u16; map.cells()]
        };
        let mut slots: Vec<Option<Slot>> = (0..count).map(|_| None).collect();
        let mut schedule = vec![Vec::new(); batches];
        for i in 0..count {
            let rank = i / group.files as usize;
            let file = i % group.files as usize;
            schedule[(5 * rank + file) % batches].push(i);
        }
        for (batch, list) in schedule.into_iter().enumerate() {
            let planned = list
                .into_par_iter()
                .with_min_len(8)
                .map_init(Self::default, |planner, i| {
                    let row = &orders[i * stride..i * stride + stride];
                    planner
                        .plan(map, row[0], &row[1..], &traffic)
                        .map(|s| (i, s))
                })
                .collect::<Result<Vec<_>>>()?;
            for (i, slot) in planned {
                if batch + 1 < batches {
                    slot.add_traffic(map, &mut traffic, stride == 3);
                }
                slots[i] = Some(slot);
            }
        }
        Ok(slots
            .into_iter()
            .map(|s| s.expect("scheduled every slot"))
            .collect())
    }

    fn plan(
        &mut self,
        map: &WalkMap,
        start: usize,
        route: &[usize],
        traffic: &[u16],
    ) -> Result<Slot> {
        let at = map.foot(start);
        let mut current = start;
        let mut offsets = Vec::with_capacity(route.len());
        for &goal in route {
            // The return leg can use exactly the same cleared cells. This
            // is common when a game has given a single out-and-back order.
            if route.len() == 2 && goal == start && !offsets.is_empty() {
                for i in (0..offsets.len() - 1).rev() {
                    offsets.push(offsets[i]);
                }
                offsets.push(DVec3::ZERO);
                break;
            }
            ensure!(
                self.search
                    .between(map, current, goal, &mut self.path, true, traffic),
                "disconnected route"
            );
            for &cell in &self.path {
                let v = map.point(cell) - at.xz();
                offsets.push(DVec3::new(v.x, 0., v.y));
            }
            current = goal;
        }
        Ok(Slot {
            at,
            offsets: offsets.into_boxed_slice(),
        })
    }
}
