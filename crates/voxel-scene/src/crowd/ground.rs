use super::{walk::add, Crowd, Group, PathSearch, WalkMap};
use crate::Scene;
use anyhow::{ensure, Context, Result};
use glam::{DVec2, DVec3, Vec3Swizzles};
use rayon::prelude::*;
use std::sync::Arc;

pub(super) struct Ground {
    pub map: Arc<WalkMap>,
    pub area: usize,
    pub slots: Vec<Slot>,
}

pub(super) struct Slot {
    pub at: DVec3,
    pub offsets: Box<[DVec3]>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalkStats {
    pub maps: usize,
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
        let padding = DVec2::splat(14.);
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

pub(super) fn prepare(scene: &Scene, groups: &mut [(Group, u32)]) -> Result<WalkStats> {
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
    let mut stats = WalkStats::default();
    for mut area in areas {
        let map = Arc::new(WalkMap::from_scene(scene, area.min, area.max)?);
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
            let slots = orders
                .par_chunks(stride)
                .map_init(Planner::default, |planner, row| {
                    planner.plan(&map, row[0], &row[1..])
                })
                .collect::<Result<Vec<_>>>()
                .with_context(|| format!("formation {:?} patrol", g.id))?;
            for slot in &slots {
                stats.diverted += usize::from(slot.offsets.len() > g.route.len());
                stats.segments += slot.offsets.len();
            }
            g.ground = Some(Arc::new(Ground {
                map: map.clone(),
                area: stats.maps - 1,
                slots,
            }));
        }
    }
    Ok(stats)
}

#[derive(Default)]
struct Planner {
    search: PathSearch,
    path: Vec<usize>,
}

impl Planner {
    fn plan(&mut self, map: &WalkMap, start: usize, route: &[usize]) -> Result<Slot> {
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
                    .between(map, current, goal, &mut self.path, true),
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
