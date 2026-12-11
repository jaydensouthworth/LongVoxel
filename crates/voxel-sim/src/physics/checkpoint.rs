//! Direct continuation for the authored rigid-body simulation. Shape and
//! material data are reconstructed from the matching authored scene.
use super::*;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use voxel_ecs::id::Id;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedBody {
    id: u64,
    // Contact keys and the wetness polling cadence use this solver slot.
    slot: u32,
    pose: Pose,
    previous: Pose,
    velocity: Velocity,
    sleep: Sleep,
    soak: Option<Soak>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RigidCheckpoint {
    step: u64,
    bodies: Vec<SavedBody>,
    impulses: BTreeMap<u64, Vec3>,
}

impl RigidCheckpoint {
    /// Capture only intact, authored bodies in a physics-only game. The
    /// caller owns the scene fingerprint and rejects unsupported subsystems.
    pub fn capture(world: &World) -> Result<Self> {
        ensure!(
            world.has_resource::<Scratch>(),
            "a rigid checkpoint requires physics"
        );
        ensure!(
            world.read::<Joint>().is_empty(),
            "saving joints and springs is unsupported"
        );
        let mut bodies = Vec::new();
        for (entity, body) in world.read::<RigidBody>().iter() {
            let id = *world
                .get::<Id>(entity)
                .context("saving an anonymous body is unsupported")?;
            ensure!(
                !id.session() && body.cut == Cut::default() && !body.shape.rubble,
                "saving spawned or fractured bodies is unsupported"
            );
            bodies.push(SavedBody {
                id: id.0,
                slot: entity.index,
                pose: *world.get::<Pose>(entity).context("body has no pose")?,
                previous: world
                    .get::<PrevPose>(entity)
                    .context("body has no previous pose")?
                    .0,
                velocity: *world
                    .get::<Velocity>(entity)
                    .context("body has no velocity")?,
                sleep: *world
                    .get::<Sleep>(entity)
                    .context("body has no sleep state")?,
                soak: world.get::<Soak>(entity).map(|v| *v),
            });
        }
        let impulses = world
            .resource::<Scratch>()
            .warm
            .iter()
            .map(|(&key, &v)| (key, v))
            .collect();
        Ok(Self {
            step: world.resource::<Time>().step,
            bodies,
            impulses,
        })
    }

    /// Apply to a new copy of the scene before its first worker extract.
    pub fn restore(self, world: &mut World) -> Result<()> {
        ensure!(
            world.has_resource::<Scratch>() && world.resource::<Time>().step == 0,
            "restore a rigid checkpoint into newly initialized physics"
        );
        ensure!(
            world.read::<Joint>().is_empty(),
            "loading joints and springs is unsupported"
        );
        let shapes = world.read::<RigidBody>();
        ensure!(
            shapes.len() == self.bodies.len(),
            "save has a different rigid body count"
        );
        ensure!(
            self.impulses.values().all(|v| v.is_finite()),
            "invalid saved contact impulse"
        );
        // Dense order influences contact solving. Check it before installing
        // any impulses, whose packed keys refer to the original solver slots.
        for ((entity, _), b) in shapes.iter().zip(&self.bodies) {
            ensure!(
                world.by_id(Id(b.id)) == Some(entity) && entity.index == b.slot,
                "saved rigid body {} has a different solver slot or order",
                b.id
            );
            let pose_ok = |p: Pose| {
                p.pos.is_finite()
                    && p.rot.is_finite()
                    && (p.rot.length_squared() - 1.).abs() < 0.001
            };
            ensure!(
                pose_ok(b.pose)
                    && pose_ok(b.previous)
                    && b.velocity.lin.is_finite()
                    && b.velocity.ang.is_finite()
                    && b.sleep.still_s.is_finite()
                    && b.sleep.stays_s.is_finite()
                    && b.sleep.at.is_none_or(pose_ok)
                    && b.soak.is_none_or(|s| s.part.is_finite()
                        && s.owed.is_finite()
                        && s.sunk.is_finite()),
                "invalid state for saved rigid body {}",
                b.id
            );
        }
        drop(shapes);
        for b in self.bodies {
            let e = world.by_id(Id(b.id)).unwrap();
            world.insert(e, b.pose);
            world.insert(e, PrevPose(b.previous));
            world.insert(e, b.velocity);
            world.insert(e, b.sleep);
            if let Some(soak) = b.soak {
                world.insert(e, soak);
            } else {
                world.remove::<Soak>(e);
            }
        }
        world.resource_mut::<Scratch>().warm = self.impulses.into_iter().collect();
        world.resource_mut::<Time>().step = self.step;
        // Initial extract republishes this tick and counts restored bodies.
        world.resource_mut::<SnapshotOut>().0.step = self.step;
        Ok(())
    }

    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }
}
