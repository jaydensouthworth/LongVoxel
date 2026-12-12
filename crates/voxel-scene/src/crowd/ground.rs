use super::{walk::add, Crowd, Group, PathSearch, WalkMap};
use crate::Scene;
use anyhow::{ensure, Context, Result};
use glam::{DVec2, DVec3, Vec3Swizzles};
use rayon::prelude::*;
use std::sync::Arc;

pub(super) struct Ground {
    pub map: Arc<WalkMap>,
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
        area.members.sort_unstable();
        for index in area.members {
            let (g, count) = &mut groups[index];
            let mut starts = Vec::with_capacity(*count as usize);
            for slot in 0..*count {
                let desired = g.ideal(slot).xz();
                let start = map
                    .nearest(desired, 24, |n| !reserved[n])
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
                starts.push(start);
            }
            stats.grounded += starts.len();
            let slots = starts
                .par_iter()
                .map_init(Planner::default, |planner, &start| {
                    planner.plan(&map, start, &g.route)
                })
                .collect::<Result<Vec<_>>>()
                .with_context(|| format!("formation {:?} patrol", g.id))?;
            for slot in &slots {
                stats.diverted += usize::from(slot.offsets.len() > g.route.len());
                stats.segments += slot.offsets.len();
            }
            g.ground = Some(Ground {
                map: map.clone(),
                slots,
            });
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
    fn plan(&mut self, map: &WalkMap, start: usize, route: &[DVec3]) -> Result<Slot> {
        let at = map.foot(start);
        let mut current = start;
        let mut offsets = Vec::with_capacity(route.len());
        for delta in route {
            // The return leg can use exactly the same cleared cells. This
            // is common when a game has given a single out-and-back order.
            if route.len() == 2 && delta.xz() == DVec2::ZERO && !offsets.is_empty() {
                for i in (0..offsets.len() - 1).rev() {
                    offsets.push(offsets[i]);
                }
                offsets.push(DVec3::ZERO);
                break;
            }
            let goal = map
                .nearest(at.xz() + delta.xz(), 24, |n| {
                    map.components[n] == map.components[start]
                })
                .with_context(|| format!("no connected ground near {}", at.xz() + delta.xz()))?;
            ensure!(
                self.search.between(map, current, goal, &mut self.path),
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
