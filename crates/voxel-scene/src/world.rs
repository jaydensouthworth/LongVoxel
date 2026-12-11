//! The scene's own world of entities: what its stage's rows are while
//! the scene is open.
//!
//! One entity a row, found by the row's id (`voxel_ecs::id`). It carries
//! its name, and each of its parts of a kind this build knows as a
//! component of that kind's own type - what `Scene::typed` reads, and
//! what the scene's effects are made from. With them, what is reckoned
//! for it: the entity it stands on ([`Parent`]), where it is in the world
//! once everything it stands on is reckoned in ([`WorldTransform`]), and
//! whether it is out of use ([`Off`]).
//!
//! A part of a kind nobody registered is no component: it is kept as the
//! row's text and is in no world. The world is the stage's and is made
//! again from it; nothing is written to it that the stage does not say
//! (`Scene::set` writes both).
//!
//! It is the scene's, on the thread that opened the scene. The
//! simulation has another, on its thread; the two share an id for a
//! thing and no memory.

use crate::kinds::{Rot, Transform};
use crate::registry::{Home, Registry};
use crate::stack::Stage;
use anyhow::{anyhow, ensure, Result};
use glam::{DMat3, DVec3, Quat};
use voxel_ecs::ecs::World;
use voxel_ecs::id::{Name, Parent};

/// Where a thing is in the world, with everything it stands on reckoned
/// in: its parents' places and turns composed with its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldTransform {
    /// Metres, the world's own.
    pub at: [f64; 3],
    /// What stands unturned looks along +x, with +y up (`kinds::Rot`).
    pub rot: glam::Quat,
    pub scale: f32,
}

impl Default for WorldTransform {
    fn default() -> Self {
        Self { at: [0.0; 3], rot: glam::Quat::IDENTITY, scale: 1.0 }
    }
}

impl WorldTransform {
    /// World metres in this frame's local coordinates. Invert the actual
    /// f64 map used by `of`. A stored f32 quaternion's tiny normalization
    /// error becomes a visible displacement over a long baseline.
    pub fn local_position(&self, at: [f64; 3]) -> Result<[f64; 3]> {
        ensure!(self.scale.is_finite() && self.scale != 0., "The parent has no invertible scale.");
        let q = self.rot.as_dquat();
        ensure!(q.is_finite() && q.length_squared() > 0., "The parent has no invertible rotation.");
        let basis = DMat3::from_cols(q * DVec3::X, q * DVec3::Y, q * DVec3::Z);
        let delta = DVec3::from(at) - DVec3::from(self.at);
        let local = basis.inverse() * delta / f64::from(self.scale);
        ensure!(local.is_finite(), "The local position is outside the supported range.");
        Ok(local.to_array())
    }

    /// Turn from this frame to the given world orientation, including roll.
    pub fn local_rotation(&self, world: Quat) -> Result<Rot> {
        ensure!(self.rot.is_finite() && world.is_finite() && self.rot.length_squared() > 0.
            && world.length_squared() > 0., "The parent and world rotations must be valid.");
        let rotation = (self.rot.normalize().conjugate() * world).normalize();
        ensure!(rotation.is_finite(), "The local rotation is outside the supported range.");
        let [x, y, z, w] = rotation.to_array();
        Ok(Rot::Quat(x, y, z, w))
    }

    /// The local transform of a world pose under this parent.
    pub fn to_local(&self, world: WorldTransform) -> Result<Transform> {
        let at = self.local_position(world.at)?;
        let scale = world.scale / self.scale;
        ensure!(scale.is_finite() && (scale != 0. || world.scale == 0.), "The local scale is outside the supported range.");
        Ok(Transform { at, rot: self.local_rotation(world.rot)?, scale })
    }

    /// Where a thing whose own transform is `own` is, standing on
    /// `parent` (on nothing: in the world's own space).
    ///
    /// A parent that is not turned and not scaled - a group, which is
    /// most of them - adds its place and nothing else: the sum is the
    /// two numbers added, with no turn of nothing worked through them,
    /// so that a height written under a parent is the height the engine
    /// is handed.
    pub fn of(parent: Option<&WorldTransform>, own: &Transform) -> WorldTransform {
        let turn = own.rot.quat();
        let Some(p) = parent else {
            return WorldTransform { at: own.at, rot: turn, scale: own.scale };
        };
        let mut from = glam::DVec3::from(own.at);
        if p.scale != 1.0 {
            from *= p.scale as f64;
        }
        if p.rot != glam::Quat::IDENTITY {
            from = p.rot.as_dquat() * from;
        }
        let rot = if p.rot == glam::Quat::IDENTITY {
            turn
        } else if turn == glam::Quat::IDENTITY {
            p.rot
        } else {
            (p.rot * turn).normalize()
        };
        WorldTransform { at: [p.at[0] + from.x, p.at[1] + from.y, p.at[2] + from.z], rot, scale: p.scale * own.scale }
    }
}

/// A box of the world, metres: what a thing takes up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub lo: [f64; 3],
    pub hi: [f64; 3],
}

impl Bounds {
    /// A box about a point: so far each way along x and z, and from so
    /// far below it to so far above.
    pub fn about(at: [f64; 3], radius: f64, below: f64, above: f64) -> Bounds {
        Bounds { lo: [at[0] - radius, at[1] - below, at[2] - radius], hi: [at[0] + radius, at[1] + above, at[2] + radius] }
    }

    /// The least box that holds both.
    pub fn with(self, other: Bounds) -> Bounds {
        Bounds { lo: std::array::from_fn(|a| self.lo[a].min(other.lo[a])), hi: std::array::from_fn(|a| self.hi[a].max(other.hi[a])) }
    }
}

/// The mark of an entity that is out of use: it is `off`, or something
/// it stands on is. Nothing is made of what such an entity carries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Off;

/// What an entity is tagged with.
#[derive(Clone, Debug, PartialEq)]
pub struct Tags(pub Vec<String>);

pub(crate) fn spawn_base(world: &mut World, record: &crate::Record, id: voxel_ecs::id::Id,
    pose: WorldTransform, active: bool) -> voxel_ecs::ecs::Entity {
    let e = world.spawn_id(id, (Name(record.name.clone()), pose));
    if !record.tags.is_empty() {
        world.insert(e, Tags(record.tags.clone()));
    }
    if !active {
        world.insert(e, Off);
    }
    e
}

fn spawn_record(world: &mut World, reg: &Registry, record: &crate::Record, id: voxel_ecs::id::Id,
    pose: WorldTransform, active: bool) -> Result<voxel_ecs::ecs::Entity> {
    let e = spawn_base(world, record, id, pose, active);
    for (kind, fields) in record.parts.iter() {
        // (one nobody registered is no component; one whose home is
        // another world is that world's to hold)
        if let Some(known) = reg.parts.get(kind).filter(|known| known.home == Home::Main) {
            if let Err(error) = (known.insert)(world, e, fields) {
                world.despawn(e);
                return Err(anyhow!("the entity {:?}, its {kind}: {error}", record.id.0));
            }
        }
    }
    Ok(e)
}

/// The world a stage's rows make. Every row is an entity, those out of
/// use among them (marked): a row is found by its id whatever it is.
pub(crate) fn build(stage: &Stage, reg: &Registry) -> Result<World> {
    let mut world = World::new();
    let mut made = Vec::with_capacity(stage.entities.len());
    for (row, record) in stage.entities.iter().enumerate() {
        // (two rows under one id, or one that is no number, were refused
        // when the stage was composed: the store stops the program on
        // either)
        let e = spawn_record(&mut world, reg, record, stage.ids[row], stage.placed[row], stage.in_use[row])?;
        made.push(e);
    }
    // (a parent is an entity of this world, and has to be in it before
    // its child can name it: so, once all of them are)
    for (row, parent) in stage.parents.iter().enumerate() {
        if let Some(parent) = parent {
            world.insert(made[row], Parent(made[*parent]));
        }
    }
    Ok(world)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kinds::Rot;

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < 1e-4)
    }

    #[test]
    fn a_child_is_where_its_parents_put_it() {
        let own = |at: [f64; 3], rot: Rot, scale: f32| Transform { at, rot, scale };
        // on nothing: as written
        let post = WorldTransform::of(None, &own([515.0, 32.0, 507.0], Rot::None, 1.0));
        assert_eq!(post, WorldTransform { at: [515.0, 32.0, 507.0], rot: glam::Quat::IDENTITY, scale: 1.0 });
        // on a parent that is only somewhere: the two added, to the bit
        let lantern = WorldTransform::of(Some(&post), &own([0.1, 3.1, -0.7], Rot::Yaw(40.0), 1.0));
        assert_eq!(lantern.at.map(f64::to_bits), [515.0 + 0.1, 32.0 + 3.1, 507.0 + -0.7f64].map(f64::to_bits));
        assert_eq!(lantern.rot, Rot::Yaw(40.0).quat());
        // on a parent turned a quarter round (+x towards +z): what was
        // ahead of the child's parent is now to the parent's +z
        let turned = WorldTransform::of(None, &own([10.0, 0.0, 10.0], Rot::Yaw(90.0), 2.0));
        let child = WorldTransform::of(Some(&turned), &own([1.0, 0.5, 0.0], Rot::None, 0.5));
        assert!(close(child.at, [10.0, 1.0, 12.0]), "{:?}", child.at);
        assert_eq!((child.rot, child.scale), (turned.rot, 1.0));
        // and a turn on a turn is both
        let grandchild = WorldTransform::of(Some(&child), &own([1.0, 0.0, 0.0], Rot::Yaw(90.0), 1.0));
        assert!(close(grandchild.at, [10.0, 1.0, 13.0]), "{:?}", grandchild.at);
        let (yaw, pitch) = crate::kinds::yaw_pitch_of(grandchild.rot);
        assert!((yaw.abs() - 180.0).abs() < 1e-3 && pitch.abs() < 1e-3, "{yaw} {pitch}");
    }

    #[test]
    fn a_turn_is_the_cameras() {
        // yaw and pitch as a camera has them: where +x is left looking
        for (yaw, pitch) in [(0.0f32, 0.0f32), (30.0, -4.0), (180.0, -6.0), (-177.49, -14.0), (300.0, 6.0), (90.0, 45.0)] {
            let ahead = Rot::YawPitch(yaw, pitch).quat() * glam::Vec3::X;
            let (sy, cy) = yaw.to_radians().sin_cos();
            let (sp, cp) = pitch.to_radians().sin_cos();
            assert!((ahead - glam::Vec3::new(cy * cp, sp, sy * cp)).length() < 1e-5, "{yaw} {pitch}: {ahead}");
            // its right is level, and to the right of where it looks
            let right = Rot::YawPitch(yaw, pitch).quat() * glam::Vec3::Z;
            assert!((right - glam::Vec3::new(-sy, 0.0, cy)).length() < 1e-5, "{yaw} {pitch}: {right}");
            let (y, p) = crate::kinds::yaw_pitch_of(Rot::YawPitch(yaw, pitch).quat());
            let turn = (y - yaw).rem_euclid(360.0);
            assert!(turn.min(360.0 - turn) < 1e-3 && (p - pitch).abs() < 1e-3, "{yaw} {pitch}: {y} {p}");
        }
        // written in degrees, it is read in them, to the bit
        assert_eq!(Rot::YawPitch(30.0, -4.0).yaw_pitch(), (30.0, -4.0));
        assert_eq!(Rot::Yaw(75.5).yaw_pitch(), (75.5, 0.0));
        let q = Rot::YawPitch(30.0, -4.0).quat();
        let (y, p) = Rot::Quat(q.x, q.y, q.z, q.w).yaw_pitch();
        assert!((y - 30.0).abs() < 1e-3 && (p + 4.0).abs() < 1e-3);
        assert_eq!(Bounds::about([10.0, 5.0, 20.0], 2.0, 1.0, 3.0), Bounds { lo: [8.0, 4.0, 18.0], hi: [12.0, 8.0, 22.0] });
    }
}
