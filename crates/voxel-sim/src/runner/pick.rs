//! CPU picking of the dense voxel models in a published body snapshot.

use super::Snapshot;
use crate::shape::VoxelShape;
use glam::{DVec3, IVec3};
use std::sync::Arc;
use voxel_ecs::id::Id;
use voxel_engine::bodies::{MAX_BODIES, PREFAB_BASE};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyHit {
    /// Authored or session entity. All pieces of a soft body share its ID.
    pub scene: Option<Id>,
    /// Body or piece key from the snapshot.
    pub body: u32,
    /// Slot used by the body renderer for this key.
    pub slot: u32,
    /// Distance along the normalized ray, in metres.
    pub distance: f64,
    /// World-space entry point, in metres.
    pub at: DVec3,
}

impl Snapshot {
    /// Find the nearest occupied voxel along a ray, up to and including
    /// `max_m`. Supply the interpolation fraction used to draw the snapshot.
    /// The model slice can include runtime models in their assigned slots.
    /// World prefabs have separate tree geometry and are skipped here.
    pub fn pick_body(
        &self,
        models: &[Arc<VoxelShape>],
        origin: DVec3,
        direction: DVec3,
        max_m: f64,
        alpha: f32,
    ) -> Option<BodyHit> {
        if !origin.is_finite() || !direction.is_finite() || max_m.is_nan() || max_m < 0.0 || !alpha.is_finite() {
            return None;
        }
        let scale = direction.abs().max_element();
        if scale == 0.0 {
            return None;
        }
        let dir = (direction / scale).normalize();
        let alpha = alpha.clamp(0.0, 1.0);
        let mut best: Option<BodyHit> = None;
        for body in &self.bodies {
            if body.model >= PREFAB_BASE {
                continue;
            }
            let Some(model) = models.get(body.model as usize) else { continue };
            let pose = body.at(alpha);
            let back = pose.rot.as_dquat().normalize().conjugate();
            // Subtract in world metres before changing basis. Two bodies a
            // voxel apart may be thousands of kilometres from the world origin.
            let cell = model.cell as f64;
            let from = (back * (origin - pose.pos) + body.com.as_dvec3()) / cell;
            let along = (back * dir) / cell;
            let reach = best.as_ref().map_or(max_m, |h| h.distance);
            let Some(distance) = grid_hit(model, from, along, reach) else { continue };
            if best.is_some_and(|h| distance == h.distance && h.body <= body.id) {
                continue;
            }
            best = Some(BodyHit {
                scene: (body.scene != 0).then_some(Id(body.scene)),
                body: body.id,
                slot: (body.id as usize % MAX_BODIES) as u32,
                distance,
                at: origin + dir * distance,
            });
        }
        best
    }
}

/// Ray in model-cell coordinates. Its parameter remains world metres.
/// Intersect the whole box first, then visit only cells crossed by the ray.
fn grid_hit(model: &VoxelShape, from: DVec3, along: DVec3, reach: f64) -> Option<f64> {
    if !from.is_finite() || !along.is_finite() {
        return None;
    }
    let dims = IVec3::from_array(model.dims.map(|d| d as i32));
    let (mut enter, mut exit) = (0.0f64, f64::INFINITY);
    for a in 0..3 {
        let high = dims[a] as f64;
        if along[a] == 0.0 {
            if from[a] < 0.0 || from[a] >= high {
                return None;
            }
        } else {
            let lo = -from[a] / along[a];
            let hi = (high - from[a]) / along[a];
            enter = enter.max(lo.min(hi));
            exit = exit.min(lo.max(hi));
        }
    }
    if enter >= exit || enter > reach {
        return None;
    }

    let entry = along.mul_add(DVec3::splat(enter), from);
    let mut cell = IVec3::ZERO;
    let mut step = IVec3::ZERO;
    let mut next = DVec3::splat(f64::INFINITY);
    let delta = along.recip().abs();
    for a in 0..3 {
        // On a shared face choose the cell entered in the direction of travel.
        let index = if along[a] < 0.0 { entry[a].ceil() - 1.0 } else { entry[a].floor() };
        cell[a] = (index as i32).clamp(0, dims[a] - 1);
        if along[a] != 0.0 {
            step[a] = if along[a] > 0.0 { 1 } else { -1 };
            let boundary = cell[a] + i32::from(step[a] > 0);
            next[a] = (boundary as f64 - from[a]) / along[a];
        }
    }
    let mut distance = enter;
    loop {
        if model.solid(cell) {
            return Some(distance);
        }
        distance = next.min_element();
        if distance >= exit || distance > reach {
            return None;
        }
        // At an edge or corner the adjacent cells touched for zero length
        // are skipped together.
        for a in 0..3 {
            if next[a] == distance {
                cell[a] += step[a];
                next[a] += delta[a];
            }
        }
        if cell.cmplt(IVec3::ZERO).any() || cell.cmpge(dims).any() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Sim;
    use crate::physics::{Cut, Pose};
    use crate::runner::{BodyPose, SnapshotOut};
    use crate::soft::{SoftBody, SoftKind, SoftPlugin};
    use crate::VOXEL_M;
    use glam::{Quat, Vec3};

    fn body(model: u32, key: u32, at: DVec3) -> BodyPose {
        let pose = Pose { pos: at, rot: Quat::IDENTITY };
        BodyPose {
            id: key,
            scene: 0,
            model,
            prev: pose,
            cur: pose,
            asleep: false,
            com: Vec3::ZERO,
            radius: 1.0,
            cut: Cut::default(),
            wet: false,
            sheet: false,
        }
    }

    #[test]
    fn picks_the_interpolated_rotated_voxel_at_a_far_world_position() {
        let v = VOXEL_M as f64;
        let models = [Arc::new(
            VoxelShape::from_fn(
                [4, 2, 3],
                |x, y, z| u8::from((x, y, z) == (2, 1, 0) || (x, y, z) == (0, 0, 2)),
                |_| 1.0,
            )
            .unwrap(),
        )];
        let far = DVec3::new(10_000_000_000., 20_000_000_000., -10_000_000_000.);
        let mut item = body(0, MAX_BODIES as u32 + 23, far);
        item.scene = Id::SESSION | 29;
        // Snapshot COM may describe an offset submodel.
        item.com = Vec3::new(0.5, 1.0, 0.25) * VOXEL_M;
        item.prev.rot = Quat::from_xyzw(0.0, 1.0, 0.0, 0.0);
        item.cur.rot = item.prev.rot;
        item.cur.pos.y += 4.0;
        let snap = Snapshot { bodies: vec![item], ..Default::default() };
        // At alpha .25 the half turn maps local +X to world -X.
        let origin = far + DVec3::new(1.5 * v, 1.0 + 0.5 * v, -0.25 * v);
        let at = origin - DVec3::X * (3.0 * v);
        let hit = snap.pick_body(&models, origin, -DVec3::X * 50.0, 3.0 * v, 0.25).unwrap();
        assert_eq!((hit.scene, hit.body, hit.slot), (Some(Id(item.scene)), item.id, 23));
        assert_eq!((hit.at, hit.distance), (at, 3.0 * v));
        assert!(snap.pick_body(&models, origin, -DVec3::X, 3.0 * v - 0.001, 0.25).is_none());
        assert!(snap.pick_body(&models, origin - DVec3::Z * v, -DVec3::X, 1., 0.25).is_none());
        assert!(snap.pick_body(&models, origin, -DVec3::X, 1., 0.0).is_none());
        assert!(snap.pick_body(&models, origin, -DVec3::X, 1., 1.0).is_none());
    }

    #[test]
    fn picks_the_nearest_occupied_cell_across_overlapping_boxes() {
        let v = VOXEL_M as f64;
        let models = [
            Arc::new(VoxelShape::from_fn([4, 1, 1], |x, _, _| u8::from(x == 3), |_| 1.).unwrap()),
            Arc::new(VoxelShape::cuboid([1; 3], 2, 1.)),
        ];
        let origin = DVec3::new(-v, 0.5 * v, 0.5 * v);
        let mut snap = Snapshot {
            bodies: vec![
                body(PREFAB_BASE, 0, DVec3::ZERO),
                body(999, 1, DVec3::ZERO),
                body(0, 5, DVec3::ZERO),
                body(1, 4, 2. * v * DVec3::X),
            ],
            ..Default::default()
        };
        for _ in 0..2 {
            let hit = snap.pick_body(&models, origin, DVec3::X, f64::INFINITY, 1.).unwrap();
            assert_eq!((hit.body, hit.scene, hit.distance), (4, None, 3. * v));
            snap.bodies.reverse();
        }
        let hit = snap.pick_body(&models, origin + 6. * v * DVec3::X, -DVec3::X, 2. * v, 1.).unwrap();
        assert_eq!((hit.body, hit.distance), (5, v));
        let inside = origin + 3.5 * v * DVec3::X;
        assert_eq!(snap.pick_body(&models, inside, DVec3::Y, 0., 1.).unwrap().distance, 0.);
        assert!(snap.pick_body(&models, inside, DVec3::ZERO, 1., 1.).is_none());
        assert!(snap.pick_body(&models, inside, DVec3::X, -1., 1.).is_none());
        // A face belongs to the cell entered in the ray's direction.
        let face = origin + 3. * v * DVec3::X;
        assert!(snap.pick_body(&models, face, -DVec3::X, 0., 1.).is_none());
        assert_eq!(snap.pick_body(&models, face, DVec3::X, 0., 1.).unwrap().body, 4);
    }

    #[test]
    fn a_diagonal_skips_occupied_cells_that_it_only_touches_at_a_corner() {
        let models = [Arc::new(VoxelShape::from_fn([2, 2, 1], |x, y, _| u8::from(x != y), |_| 1.).unwrap())];
        let snap = Snapshot { bodies: vec![body(0, 7, DVec3::ZERO)], ..Default::default() };
        let v = VOXEL_M as f64;
        let origin = DVec3::new(-1., -1., 0.5) * v;
        assert!(snap.pick_body(&models, origin, DVec3::new(1., 1., 0.), 1., 1.).is_none());
        assert!(snap.pick_body(&models, origin + DVec3::X * (v / 8.0), DVec3::new(1., 1., 0.), 1., 1.).is_some());
        let outer_face = DVec3::new(v * 2., -v, 0.5 * v);
        assert!(snap.pick_body(&models, outer_face, DVec3::Y, 1., 1.).is_none());
    }

    #[test]
    fn picking_two_soft_pieces_finds_their_owner_and_their_individual_slots() {
        let mut sim = Sim::new(60.);
        sim.world.insert_resource(SnapshotOut::default());
        sim.add_plugin(SoftPlugin);
        let model = Arc::new(VoxelShape::cuboid([4, 1, 4], 1, 1.));
        let cloth =
            SoftBody::cloth(SoftKind::default(), 0, model.clone(), DVec3::ZERO, Vec3::X, Vec3::Z, (2, 1), |_, _| false);
        let id = Id(0x1234_5678_9abc_def0);
        sim.world.spawn_id(id, (cloth,));
        sim.extract();
        let out = sim.world.resource::<SnapshotOut>();
        assert_eq!(out.0.bodies.len(), 2);
        let models = [model];
        for piece in &out.0.bodies {
            let hit = out.0.pick_body(&models, piece.cur.pos + DVec3::Y, -DVec3::Y, 2., 1.).unwrap();
            assert_eq!((hit.scene, hit.body), (Some(id), piece.id));
            assert_eq!(hit.distance, 1. - VOXEL_M as f64 / 2.);
        }
    }
}
