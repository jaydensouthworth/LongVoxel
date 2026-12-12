use super::{Crowd, Unit};
use crate::{
    spatial::{BoxHit, Selection, SelectionFrustum},
    Bounds, Id,
};
use anyhow::{ensure, Result};
use glam::DVec3;

pub(super) fn envelope(at: DVec3, model: &voxel_engine::crowd::Model) -> Bounds {
    let center = at + DVec3::Y * f64::from(model.center_y());
    let half = model.half_size().as_dvec3();
    Bounds {
        lo: (center - half).into(),
        hi: (center + half).into(),
    }
}

impl Crowd {
    pub fn bounds(&self, unit: &Unit, alpha: f32) -> Bounds {
        let group = &self.groups[unit.group as usize];
        let model = &self.models[group.model];
        envelope(unit.interpolated(alpha), model)
    }

    /// Query the same interpolation phase used for rendering. Bounds
    /// cover the entire animation so a swinging arm cannot break a drag.
    pub fn select(
        &self,
        volume: &SelectionFrustum,
        mode: Selection,
        alpha: f32,
        out: &mut Vec<Id>,
    ) -> Result<()> {
        select(
            self.world
                .read::<Unit>()
                .iter()
                .map(|(_, u)| (u.id(), self.bounds(u, alpha))),
            volume,
            mode,
            alpha,
            out,
        )
    }

    /// Nearest animation envelope. Set reach to the terrain ray hit to
    /// avoid selecting through hills and buildings.
    pub fn pick(&self, eye: DVec3, dir: DVec3, reach: f64, alpha: f32) -> Result<Option<BoxHit>> {
        pick(
            self.world
                .read::<Unit>()
                .iter()
                .map(|(_, u)| (u.id(), self.bounds(u, alpha))),
            eye,
            dir,
            reach,
            alpha,
        )
    }
}

pub(super) fn select(
    units: impl Iterator<Item = (Id, Bounds)>,
    volume: &SelectionFrustum,
    mode: Selection,
    alpha: f32,
    out: &mut Vec<Id>,
) -> Result<()> {
    ensure!(
        (0.0..=1.).contains(&alpha),
        "invalid interpolation fraction"
    );
    out.clear();
    for (id, bounds) in units {
        if volume.matches(bounds, mode) {
            out.push(id);
        }
    }
    out.sort_unstable();
    Ok(())
}

pub(super) fn pick(
    units: impl Iterator<Item = (Id, Bounds)>,
    eye: DVec3,
    dir: DVec3,
    reach: f64,
    alpha: f32,
) -> Result<Option<BoxHit>> {
    ensure!(
        eye.is_finite()
            && dir.is_finite()
            && dir != DVec3::ZERO
            && reach >= 0.
            && reach.is_finite()
            && (0.0..=1.).contains(&alpha),
        "invalid crowd ray"
    );
    let dir = (dir / dir.abs().max_element()).normalize();
    let mut best = None;
    let mut far = reach;
    let mut best_id = Id(u64::MAX);
    'unit: for (id, b) in units {
        let mut near = 0f64;
        let mut end = far;
        for axis in 0..3 {
            let lo = b.lo[axis] - eye[axis];
            let hi = b.hi[axis] - eye[axis];
            if dir[axis] == 0. {
                if lo > 0. || hi < 0. {
                    continue 'unit;
                }
            } else {
                let a = lo / dir[axis];
                let b = hi / dir[axis];
                near = near.max(a.min(b));
                end = end.min(a.max(b));
                if near > end {
                    continue 'unit;
                }
            }
        }
        if near < far || id <= best_id {
            best_id = id;
            best = Some(BoxHit {
                id,
                distance_m: near,
            });
            far = near;
        }
    }
    Ok(best)
}

impl Crowd {
    /// Visit the animation envelopes of all units, with their authored
    /// formation IDs. Tools can accumulate per-formation bounds or select
    /// formations by their members in one pass, without looking up units.
    pub fn visit_envelopes(&self, alpha: f32, mut visit: impl FnMut(Id, Bounds)) {
        for (_, unit) in self.world.read::<Unit>().iter() {
            visit(
                self.groups[unit.group as usize].id,
                self.bounds(unit, alpha),
            );
        }
    }

    /// The enclosing box of the units currently owned by this authored
    /// formation, including units that have received individual orders.
    pub fn formation_bounds(&self, formation: Id, alpha: f32) -> Option<Bounds> {
        let index = self.groups.iter().position(|group| group.id == formation)?;
        self.world
            .read::<Unit>()
            .iter()
            .filter(|(_, u)| u.group as usize == index)
            .map(|(_, u)| self.bounds(u, alpha))
            .reduce(Bounds::with)
    }
}
