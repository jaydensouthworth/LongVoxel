use super::{Crowd, Group};
use crate::Id;
use anyhow::{ensure, Context, Result};
use glam::{DVec3, Vec2, Vec3Swizzles};
use voxel_engine::crowd::Instance;

/// A runtime component. An entity that receives an individual destination
/// leaves its patrol. It keeps its team, appearance, and original slot.
#[derive(Debug, Clone)]
pub struct Unit {
    id: Id,
    pub(super) group: u32,
    slot: u32,
    pub(super) at: DVec3,
    pub(super) previous: DVec3,
    pub(super) shift: DVec3,
    target: DVec3,
    pub(super) facing: Vec2,
    pub(super) phase: f32,
    pub(super) travel: f32,
    waypoint: Option<u32>,
    pending: Option<Box<std::vec::IntoIter<DVec3>>>,
    pub(super) gradient: Vec2,
    selected: bool,
    pub(super) intent: u32,
    rejoining: bool,
    pub(super) reserved: bool,
    pub(super) held_up: f32,
    redirected: bool,
}

pub(super) struct Prior {
    guide: DVec3,
    shift: DVec3,
    facing: Vec2,
    gradient: Vec2,
}

impl Unit {
    pub(super) fn new(id: Id, index: u32, group: &Group, slot: u32) -> Self {
        let at = group.spawn_at(slot);
        // Stable across iteration order changes and saves. Neighbours
        // should not all lift the same foot at the same instant.
        let seed = (id.0 as u32).wrapping_mul(0x9e37_79b9);
        let phase = (seed >> 8) as f32 * (1. / 16_777_216.);
        Self {
            id,
            group: index,
            slot,
            at,
            previous: at,
            shift: DVec3::ZERO,
            phase,
            travel: 0.,
            selected: false,
            intent: 0,
            rejoining: false,
            reserved: false,
            held_up: 0.,
            redirected: false,
            target: at + group.patrol(slot).first().copied().unwrap_or_default(),
            waypoint: (!group.patrol(slot).is_empty()).then_some(0),
            pending: None,
            gradient: group
                .ground
                .as_ref()
                .and_then(|g| g.map.surface(at.xz()))
                .map_or(Vec2::ZERO, |s| s.gradient),
            facing: group.facing,
        }
    }

    pub fn id(&self) -> Id {
        self.id
    }
    pub fn slot(&self) -> u32 {
        self.slot
    }
    pub fn position(&self) -> DVec3 {
        self.at + self.shift
    }

    /// The requested point along the route. Local spacing can move the
    /// feet to a neighbouring clear spot while the unit follows the path.
    pub fn guide(&self) -> DVec3 {
        self.at
    }
    pub fn destination(&self) -> DVec3 {
        self.target
    }
    /// Final point of the current individual order. On patrol, the next
    /// authored corner is the only active destination.
    pub fn goal(&self) -> DVec3 {
        self.pending
            .as_ref()
            .and_then(|path| path.as_slice().last().copied())
            .unwrap_or(self.target)
    }

    pub fn rejoining(&self) -> bool {
        self.rejoining
    }

    pub(super) fn follow(&mut self, path: Vec<DVec3>, rejoin: bool) -> Result<()> {
        let mut path = path.into_iter();
        self.move_to(path.next().context("empty unit route")?)?;
        if path.len() > 0 {
            self.pending = Some(Box::new(path));
        }
        self.rejoining = rejoin;
        Ok(())
    }

    pub fn facing(&self) -> Vec2 {
        self.facing
    }
    pub fn selected(&self) -> bool {
        self.selected
    }
    pub fn set_selected(&mut self, selected: bool) {
        self.selected = selected;
    }
    pub(super) fn settling(&self) -> bool {
        self.reserved && self.pending.is_none() && self.at == self.target
    }
    pub fn on_patrol(&self) -> bool {
        self.waypoint.is_some()
    }

    #[inline]
    pub fn interpolated(&self, alpha: f32) -> DVec3 {
        self.previous + (self.position() - self.previous) * f64::from(alpha)
    }

    /// Override the authored patrol with a straight line. Grounded units
    /// stop at blockers. Use Crowd::navigate_to to request a detour.
    pub fn move_to(&mut self, at: DVec3) -> Result<()> {
        ensure!(
            at.is_finite() && (at - self.at).length_squared().is_finite(),
            "invalid unit destination"
        );
        self.intent = self.intent.wrapping_add(1);
        self.rejoining = false;
        self.reserved = false;
        self.held_up = 0.;
        self.at = self.position();
        self.shift = DVec3::ZERO;
        self.target = at;
        self.waypoint = None;
        self.pending = None;
        Ok(())
    }

    pub fn halt(&mut self) {
        self.intent = self.intent.wrapping_add(1);
        self.rejoining = false;
        self.reserved = false;
        self.held_up = 0.;
        self.at = self.position();
        self.shift = DVec3::ZERO;
        self.target = self.at;
        self.waypoint = None;
        self.pending = None;
    }

    #[inline]
    pub(super) fn instance(&self, g: &Group, alpha: f32) -> Instance {
        Instance {
            at: self.interpolated(alpha),
            facing: self.facing,
            phase: (self.phase + self.travel * alpha).fract(),
            uniform: g.uniform,
            selected: self.selected,
        }
    }

    #[inline]
    fn advance(&mut self, g: &Group, seconds: f64) {
        if self.reserved {
            let tolerance = if self.settling() { 0.06 } else { 2. };
            self.held_up = if self.shift.xz().length_squared() > tolerance * tolerance {
                self.held_up + seconds as f32
            } else {
                0.
            };
        }
        self.previous = self.position();
        self.phase = (self.phase + self.travel).fract();
        self.travel = 0.;
        let mut delta = self.target - self.at;
        if g.ground.is_some() {
            delta.y = 0.;
        }
        let distance = delta.length();
        let pace = if self.on_patrol() {
            g.ground.as_ref().map_or(1., |gr| gr.pace(self.slot))
        } else {
            1.
        };
        // A live order has no common patrol clock. Slow its guide when
        // a queue forms instead of pulling feet through the people ahead.
        let pace = if self.reserved {
            pace * ((16. - self.shift.xz().length_squared()) / 12.).clamp(0.24, 1.)
        } else {
            pace
        };
        let step = seconds * g.speed_mps as f64 * pace;
        if distance > 1e-9 && step > 0. {
            let mut proposed = if step + 1e-9 >= distance {
                self.target
            } else {
                self.at + delta * (step / distance)
            };
            let mut slope = self.gradient;
            if let Some(ground) = &g.ground {
                if (self.waypoint.is_none() || self.redirected)
                    && !ground.map.straight(self.at.xz(), proposed.xz())
                {
                    return;
                }
                let Some(sample) = ground.map.surface(proposed.xz()) else {
                    return;
                };
                proposed.y = sample.height;
                slope = sample.gradient;
            }
            self.accept(g, self.at, proposed, slope);
        }
    }

    #[inline]
    fn accept(&mut self, g: &Group, from: DVec3, to: DVec3, gradient: Vec2) -> bool {
        let mut movement = to - from;
        if g.ground.is_some() {
            movement.y = 0.;
        }
        let moved = movement.length() as f32 * g.cycles_per_m;
        if !moved.is_finite() {
            return false;
        }
        self.at = to;
        self.gradient = gradient;
        self.travel = moved;
        let axis = Vec2::new(movement.x as f32, movement.z as f32);
        if let Some(forward) = axis.try_normalize() {
            self.facing = forward;
        }
        true
    }

    fn redirect(&mut self, g: &Group, mut at: DVec3) -> bool {
        if !at.is_finite() {
            return false;
        }
        let mut gradient = self.gradient;
        if let Some(ground) = &g.ground {
            if !ground.map.straight(self.previous.xz(), at.xz()) {
                return false;
            }
            let Some(sample) = ground.map.surface(at.xz()) else {
                return false;
            };
            at.y = sample.height;
            gradient = sample.gradient;
        }
        if at == self.previous || !self.accept(g, self.previous, at, gradient) {
            return false;
        }
        self.shift = DVec3::ZERO;
        // Patrol segments are prevalidated only from their authored path.
        self.redirected = true;
        true
    }

    #[inline]
    fn next_goal(&mut self, g: &Group) {
        let mut remaining = self.target - self.at;
        if g.ground.is_some() {
            remaining.y = 0.;
        }
        if remaining.length_squared() <= 1e-18 {
            self.redirected = false;
            if let Some(waypoint) = self.waypoint {
                let route = g.patrol(self.slot);
                let index = (waypoint as usize + 1) % route.len();
                self.waypoint = Some(index as u32);
                self.target = g.spawn_at(self.slot) + route[index];
            } else if let Some(next) = self.pending.as_mut().and_then(|p| p.next()) {
                self.target = next;
            } else {
                self.pending = None;
                if self.rejoining {
                    self.rejoining = false;
                    if let Some(first) = g.patrol(self.slot).first() {
                        self.waypoint = Some(0);
                        self.target = g.spawn_at(self.slot) + *first;
                    }
                }
            }
        }
    }
}

impl Crowd {
    pub fn unit(&self, id: Id) -> Option<std::cell::Ref<'_, Unit>> {
        self.world.get(self.world.by_id(id)?)
    }

    pub fn unit_mut(&mut self, id: Id) -> Option<std::cell::RefMut<'_, Unit>> {
        self.world.get_mut(self.world.by_id(id)?)
    }

    pub fn team(&self, id: Id) -> Option<u32> {
        Some(self.groups[self.unit(id)?.group as usize].team)
    }

    pub fn formation(&self, id: Id) -> Option<Id> {
        Some(self.groups[self.unit(id)?.group as usize].id)
    }

    /// Route a unit to a walkable destination through the same terrain
    /// map as its patrol. A failed request preserves its current orders.
    pub fn navigate_to(
        &mut self,
        id: Id,
        goal: DVec3,
        search: &mut super::PathSearch,
    ) -> Result<()> {
        let entity = self.world.by_id(id).context("unknown unit ID")?;
        let mut u = self.world.get_mut::<Unit>(entity).context("not a unit")?;
        ensure!(goal.is_finite(), "invalid goal");
        if let Some(ground) = &self.groups[u.group as usize].ground {
            let mut path = Vec::new();
            ensure!(
                search.route(&ground.map, u.position().xz(), goal.xz(), &mut path),
                "unreachable destination"
            );
            u.follow(path, false)?;
        } else {
            u.move_to(goal)?;
        }
        Ok(())
    }

    /// Give a selection a relative order. Resolve all IDs and validate
    /// destinations before modifying any of them. Existing gaps and
    /// relative positions are preserved.
    pub fn move_by(&mut self, ids: &[Id], offset: DVec3) -> Result<()> {
        ensure!(offset.length_squared().is_finite(), "invalid unit offset");
        let mut units = self.world.write::<Unit>();
        let mut orders = Vec::with_capacity(ids.len());
        for &id in ids {
            let entity = self.world.by_id(id).context("unknown unit ID")?;
            let current = units
                .get(entity)
                .context("entity is not a unit")?
                .position();
            let goal = current + offset;
            ensure!(
                goal.is_finite() && (goal - current).length_squared().is_finite(),
                "invalid goal"
            );
            orders.push((entity, goal));
        }
        for (e, goal) in orders {
            units.get_mut(e).unwrap().move_to(goal)?;
        }
        Ok(())
    }

    pub fn step(&mut self, seconds: f64) -> Result<()> {
        self.propose::<false>(seconds)
    }

    /// Advance all units once, including off-screen units. The callback
    /// sees the actual previous position and the proposed position after
    /// local avoidance. Return None to block the move or a point to slide
    /// to. A blocked step consumes neither a waypoint nor an animation step.
    pub fn step_with(
        &mut self,
        seconds: f64,
        mut resolve: impl FnMut(Id, DVec3, DVec3) -> Option<DVec3>,
    ) -> Result<()> {
        self.propose::<true>(seconds)?;
        if seconds == 0. {
            return Ok(());
        }
        let mut units = self.world.write::<Unit>();
        for ((_, u), before) in units.iter_mut().zip(&self.prior) {
            let group = &self.groups[u.group as usize];
            let to = u.position();
            if to != u.previous {
                let answer = resolve(u.id, u.previous, to);
                if answer != Some(to) && !answer.is_some_and(|at| u.redirect(group, at)) {
                    u.at = before.guide;
                    u.shift = before.shift;
                    u.gradient = before.gradient;
                    u.facing = before.facing;
                    u.travel = 0.;
                    continue;
                }
            }
            u.next_goal(group);
        }
        Ok(())
    }

    fn propose<const DEFER: bool>(&mut self, seconds: f64) -> Result<()> {
        ensure!(seconds.is_finite() && seconds >= 0., "invalid crowd step");
        if seconds == 0. {
            return Ok(());
        }
        if DEFER {
            self.prior.clear();
            self.prior.reserve(self.len());
        }
        for area in &mut self.spacing {
            area.clear();
        }
        for (_, u) in self.world.write::<Unit>().iter_mut() {
            let group = &self.groups[u.group as usize];
            if DEFER {
                self.prior.push(Prior {
                    guide: u.at,
                    shift: u.shift,
                    gradient: u.gradient,
                    facing: u.facing,
                });
            }
            u.advance(group, seconds);
            if !DEFER {
                u.next_goal(group);
            }
            if !self.spacing.is_empty() {
                if let Some(ground) = &group.ground {
                    self.spacing[ground.area].add(u, seconds, &ground.map, group.cycles_per_m);
                }
            }
        }
        self.settle(false);
        Ok(())
    }
}

/// One shared route evaluation per formation when jumping the preview clock.
struct PatrolSample {
    offset: DVec3,
    phase: f32,
    facing: Vec2,
    target: Option<u32>,
}

impl Group {
    fn sample_patrol(
        &self,
        route: &[DVec3],
        ticks: u64,
        seconds: f64,
        pace: f64,
    ) -> Result<PatrolSample> {
        let mut sample = PatrolSample {
            offset: DVec3::ZERO,
            phase: 0.,
            facing: self.facing,
            target: (!route.is_empty()).then_some(0),
        };
        let stride = seconds * self.speed_mps as f64 * pace;
        if ticks == 0 || stride == 0. || route.is_empty() {
            return Ok(sample);
        }
        let duration = |distance: f64| (((distance - 1e-9) / stride).ceil() as u64).max(1);
        let mut total = 0u64;
        let mut length = 0.;
        let mut at = DVec3::ZERO;
        for &waypoint in route {
            let distance = at.distance(waypoint);
            total = total
                .checked_add(duration(distance))
                .context("patrol period overflow")?;
            length += distance;
            at = waypoint;
        }
        // End-of-segment ticks hold the target. The next tick starts
        // the next segment. Complete circuits finish at the origin.
        let cycles = (ticks - 1) / total;
        let mut remaining = (ticks - 1) % total + 1;
        let mut traveled = cycles as f64 * length;
        for (i, &waypoint) in route.iter().enumerate() {
            let delta = waypoint - at;
            let distance = delta.length();
            let steps = duration(distance);
            if remaining <= steps {
                let moved = if remaining == steps {
                    distance
                } else {
                    remaining as f64 * stride
                };
                traveled += moved;
                ensure!(traveled.is_finite(), "patrol distance overflow");
                sample.phase = (traveled * f64::from(self.cycles_per_m)).fract() as f32;
                sample.offset = if remaining == steps {
                    waypoint
                } else {
                    at + delta * (moved / distance)
                };
                sample.target = Some(
                    (if remaining == steps {
                        (i + 1) % route.len()
                    } else {
                        i
                    }) as u32,
                );
                if let Some(facing) = Vec2::new(delta.x as f32, delta.z as f32).try_normalize() {
                    sample.facing = facing;
                }
                break;
            }
            remaining -= steps;
            traveled += distance;
            at = waypoint;
            if let Some(facing) = Vec2::new(delta.x as f32, delta.z as f32).try_normalize() {
                sample.facing = facing;
            }
        }
        Ok(sample)
    }
}

impl Crowd {
    /// Seek all surviving units back onto their authored paths, dropping
    /// game orders. Preserve ECS identities, selection and game components.
    /// Cost is independent of the number of elapsed ticks.
    pub fn seek_patrol(&mut self, tick: u64, seconds: f64) -> Result<()> {
        ensure!(seconds.is_finite() && seconds > 0., "invalid patrol step");
        self.order_epoch = Default::default();
        for area in &mut self.spacing {
            area.clear();
        }
        let samples = self
            .groups
            .iter()
            .map(|g| g.sample_patrol(&g.route, tick.saturating_sub(1), seconds, 1.))
            .collect::<Result<Vec<_>>>()?;
        for (_, u) in self.world.write::<Unit>().iter_mut() {
            let group = &self.groups[u.group as usize];
            let route = group.patrol(u.slot);
            let terrain_sample;
            let sample = if let Some(ground) = &group.ground {
                terrain_sample = group.sample_patrol(
                    route,
                    tick.saturating_sub(1),
                    seconds,
                    ground.pace(u.slot),
                )?;
                &terrain_sample
            } else {
                &samples[u.group as usize]
            };
            let selected = u.selected;
            *u = Unit::new(u.id, u.group, group, u.slot);
            u.selected = selected;
            u.target = u.at + sample.target.map_or(DVec3::ZERO, |i| route[i as usize]);
            u.waypoint = sample.target;
            u.at += sample.offset;
            if let Some(ground) = &group.ground {
                let field = ground
                    .map
                    .surface(u.at.xz())
                    .context("patrol crosses blocked ground")?;
                u.at.y = field.height;
                u.gradient = field.gradient;
            }
            u.phase = (u.phase + sample.phase).fract();
            u.facing = sample.facing;
            if tick > 0 {
                u.advance(group, seconds);
                u.next_goal(group);
            }
            if !self.spacing.is_empty() {
                if let Some(ground) = &group.ground {
                    self.spacing[ground.area].add(u, seconds, &ground.map, group.cycles_per_m);
                }
            }
        }
        self.settle(true);
        Ok(())
    }
}

impl Crowd {
    /// Retain runtime IDs, travel, game components and GPU assets when a
    /// formation or its parent moves. False requests a fresh spawn table.
    /// Changes to source voxel data require rebuilding the models.
    pub fn try_sync_instances(&mut self, scene: &crate::Scene) -> Result<bool> {
        use super::Formation;
        // Collision phases can change without moving a formation or
        // editing a voxel. Never update units against an obsolete map.
        if self.follows_terrain() {
            let current = super::walk::Input::capture(scene, None)?.stamp;
            if !matches!((&self.walk_stamp,current),(Some(old),Some(now)) if old.matches(&now)) {
                return Ok(false);
            }
        }
        let world = scene.world();
        let Some(formations) = world.try_read::<Formation>() else {
            return Ok(self.groups.is_empty());
        };
        let ids = world.read::<Id>();
        let active = formations
            .iter()
            .filter(|(e, _)| {
                ids.get(*e)
                    .and_then(|id| scene.row_of(*id))
                    .is_some_and(|row| scene.stage().in_use(row))
            })
            .count();
        if active != self.groups.len() {
            return Ok(false);
        }
        let mut changes = Vec::new();
        for (index, g) in self.groups.iter().enumerate() {
            let Some(row) = scene.row_of(g.id).filter(|&i| scene.stage().in_use(i)) else {
                return Ok(false);
            };
            let Some(f) = world.by_id(g.id).and_then(|e| formations.get(e)) else {
                return Ok(false);
            };
            if f != &g.source {
                return Ok(false);
            }
            let root = scene.stage().placed(row);
            if g.root != root {
                if g.ground.is_some() {
                    return Ok(false);
                }
                if changes.is_empty() {
                    changes.resize_with(active, || None);
                }
                let relative =
                    root.rot.as_dquat().normalize() * g.root.rot.as_dquat().normalize().conjugate();
                let next = super::formation_group(scene.materials(), g.id, root, f, g.model)?;
                changes[index] = Some((next, relative));
            }
        }
        if !changes.is_empty() {
            self.order_epoch = Default::default();
            for (_, unit) in self.world.write::<Unit>().iter_mut() {
                let i = unit.group as usize;
                if let Some((group, turn)) = &changes[i] {
                    let old = self.groups[i].origin;
                    let mapped = |p: DVec3| group.origin + *turn * (p - old);
                    unit.previous = mapped(unit.previous);
                    unit.at = mapped(unit.at);
                    unit.target = mapped(unit.target);
                    let dir = *turn * DVec3::new(unit.facing.x as f64, 0., unit.facing.y as f64);
                    unit.facing = Vec2::new(dir.x as f32, dir.z as f32);
                }
            }
            for (g, update) in self.groups.iter_mut().zip(changes) {
                if let Some((next, _)) = update {
                    *g = next;
                }
            }
        }
        Ok(true)
    }
}
