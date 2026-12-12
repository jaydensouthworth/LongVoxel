//! Camera-independent frames of a crowd. The game owns all mutable ECS
//! storage. A renderer can reuse this compact copy for any number of views.
use super::{Crowd, Unit};
use anyhow::{ensure, Result};
use glam::{DVec3, Vec2, Vec3Swizzles};
use std::sync::Arc;
use voxel_engine::{
    crowd::{Frame, Instance, Model},
    types::Camera,
};

struct Pose {
    id: crate::Id,
    previous: DVec3,
    delta: DVec3,
    facing: Vec2,
    gradient: Vec2,
    start: f32,
    travel: f32,
    model: u8,
    uniform: [u8; 2],
    selected: bool,
}

/// Progress of the selection's current group moves. Counts reflect
/// actual feet at this tick, including any yielding to a later arrival.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrivals {
    pub assigned: usize,
    pub arrived: usize,
}

#[derive(Default)]
pub struct Snapshot {
    arrivals: Arrivals,
    models: Arc<[Model]>,
    poses: Vec<Pose>,
}

impl Snapshot {
    pub fn len(&self) -> usize {
        self.poses.len()
    }
    pub fn is_empty(&self) -> bool {
        self.poses.is_empty()
    }
    pub fn models(&self) -> &[Model] {
        &self.models
    }

    /// Selected walkers with a live Rally or Translate assignment, and
    /// how many have finished the route within 12.5 cm of their slot.
    pub fn arrivals(&self) -> Arrivals {
        self.arrivals
    }

    /// Capture after simulation, before starting the next tick.
    pub fn capture(&mut self, crowd: &Crowd) {
        self.models = Arc::clone(&crowd.models);
        self.poses.clear();
        self.arrivals = Arrivals::default();
        let units = crowd.world.read::<Unit>();
        self.poses.reserve(units.len());
        for (_, u) in units.iter() {
            let g = &crowd.groups[u.group as usize];
            if u.selected() && u.reserved {
                self.arrivals.assigned += 1;
                self.arrivals.arrived +=
                    usize::from(u.settling() && u.shift.xz().length_squared() < 0.125 * 0.125);
            }
            self.poses.push(Pose {
                id: u.id(),
                previous: u.previous,
                delta: u.position() - u.previous,
                facing: u.facing,
                gradient: u.gradient,
                start: u.phase,
                travel: u.travel,
                model: g.model as u8,
                uniform: g.uniform,
                selected: u.selected(),
            });
        }
    }

    pub fn frame(
        &self,
        camera: Camera,
        viewport: [u32; 2],
        alpha: f32,
        out: &mut Frame,
    ) -> Result<()> {
        ensure!(
            (0.0..=1.).contains(&alpha),
            "invalid interpolation fraction"
        );
        let mut view = out.begin(&self.models, camera, viewport)?;
        for p in &self.poses {
            view.push_on_slope(
                p.model as usize,
                Instance {
                    at: p.previous + p.delta * f64::from(alpha),
                    facing: p.facing,
                    phase: (p.start + p.travel * alpha).fract(),
                    uniform: p.uniform,
                    selected: p.selected,
                },
                p.gradient,
            );
        }
        Ok(())
    }
}

impl Crowd {
    /// Fork a preview, sharing the read-only models, walk maps and routes.
    /// Copies unit state and IDs only. Game-specific ECS components belong
    /// to the original game world and are never moved to an editor worker.
    pub fn fork_preview(&self) -> Self {
        let mut other = Self {
            groups: self.groups.clone(),
            models: self.models.clone(),
            generation: self.generation.clone(),
            walk_stats: self.walk_stats,
            walk_stamp: self.walk_stamp.clone(),
            ..Default::default()
        };
        for (_, unit) in self.world.read::<Unit>().iter() {
            other.world.spawn_id(unit.id(), (unit.clone(),));
        }
        other.enable_spacing(!self.spacing.is_empty());
        other
    }

    /// Copy a preview's visible pose after seeking its source tick, e.g.
    /// to pause in Edit with identical local separation and foot phases.
    /// Preview membership must still match the authored world.
    pub fn match_preview(&mut self, frame: &Snapshot) -> Result<()> {
        ensure!(
            Arc::ptr_eq(&self.models, &frame.models) && self.len() == frame.len(),
            "preview membership changed"
        );
        let mut units = self.world.write::<Unit>();
        // Despawn + respawn can reorder dense component storage while
        // preserving its length. Validate the whole mapping before writes.
        ensure!(
            units
                .iter()
                .zip(&frame.poses)
                .all(|((_, u), p)| u.id() == p.id),
            "preview membership changed"
        );
        for ((_, u), p) in units.iter_mut().zip(&frame.poses) {
            u.previous = p.previous;
            u.shift = p.previous + p.delta - u.at;
            u.facing = p.facing;
            u.gradient = p.gradient;
            u.phase = p.start;
            u.travel = p.travel;
        }
        Ok(())
    }
}

impl Snapshot {
    fn envelopes(&self, alpha: f32) -> impl Iterator<Item = (crate::Id, crate::Bounds)> + '_ {
        self.poses.iter().map(move |p| {
            let at = p.previous + p.delta * f64::from(alpha);
            (
                p.id,
                super::queries::envelope(at, &self.models[p.model as usize]),
            )
        })
    }

    /// Pick exactly the poses being rendered, even while the simulation
    /// is working on the next tick. Clip reach against terrain first.
    pub fn pick(
        &self,
        eye: DVec3,
        dir: DVec3,
        reach: f64,
        alpha: f32,
    ) -> Result<Option<crate::spatial::BoxHit>> {
        super::queries::pick(self.envelopes(alpha), eye, dir, reach, alpha)
    }

    pub fn select(
        &self,
        volume: &crate::spatial::SelectionFrustum,
        mode: crate::spatial::Selection,
        alpha: f32,
        out: &mut Vec<crate::Id>,
    ) -> Result<()> {
        super::queries::select(self.envelopes(alpha), volume, mode, alpha, out)
    }
}
