//! Carry authored rigid motion across a paused replacement of the terrain.
//! Read on the simulation thread, after any outstanding editor commands.
//! The new scene supplies collision geometry, contacts and sleep state.
use super::*;
use std::sync::mpsc;
use voxel_scene::Id;
use voxel_sim::physics::{Cut, Pose, PrevPose, RigidBody, Velocity};

struct Motion {
    id: Id,
    model: u32,
    pose: Pose,
    previous: PrevPose,
    velocity: Velocity,
}

pub(crate) struct Preview(mpsc::Receiver<Vec<Motion>>);

impl Live {
    pub(crate) fn paused_preview(&self) -> Result<Option<Preview>> {
        anyhow::ensure!(self.editing, "pause the scene before replacing the terrain");
        let Some(held) = self.sim.as_ref() else {
            return Ok(None);
        };
        let (tx, rx) = mpsc::channel();
        let record = move |world: &World| {
            let mut motion = Vec::new();
            if let Some(bodies) = world.try_read::<RigidBody>() {
                for (entity, body) in bodies.iter() {
                    let Some(id) = world.get::<Id>(entity).map(|id| *id) else {
                        continue;
                    };
                    if id.session() || body.cut != Cut::default() || body.shape.rubble {
                        continue;
                    }
                    if let (Some(pose), Some(previous), Some(velocity)) = (
                        world.get::<Pose>(entity),
                        world.get::<PrevPose>(entity),
                        world.get::<Velocity>(entity),
                    ) {
                        motion.push(Motion {
                            id,
                            model: body.model,
                            pose: *pose,
                            previous: *previous,
                            velocity: *velocity,
                        });
                    }
                }
            }
            let _ = tx.send(motion);
        };
        match &held.run {
            Stepped::Here(sim) => record(&sim.world),
            Stepped::Apart(handle) => handle.send(move |world| record(world)),
        }
        Ok(Some(Preview(rx)))
    }
}

impl Preview {
    /// Called on the world preparation worker before the first extract.
    pub(crate) fn restore(self, world: &mut World) -> Result<()> {
        for saved in self.0.recv()? {
            let Some(entity) = world.by_id(saved.id) else {
                continue;
            };
            if world
                .get::<RigidBody>(entity)
                .is_none_or(|body| body.model != saved.model)
            {
                continue;
            }
            world.insert(entity, saved.pose);
            world.insert(entity, saved.previous);
            world.insert(entity, saved.velocity);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_scene::{Change, IdText, Target};

    #[test]
    fn paused_rebuild_carries_motion_by_scene_id_and_discards_old_contacts() -> Result<()> {
        let (mut scene, mut live, _) = super::super::tests::yard(false);
        scene.apply(Change::SetOff {
            target: Target::Entity(IdText("crate".into())),
            off: false,
        })?;
        let id = scene.id("crate").unwrap();
        for run in [Run::Here, Run::Apart] {
            live.edit_mode(true);
            live.simulate(scene_sim::simulation(&scene)?, run, Vec3::Y, Vec3::ZERO);
            // Queue a change immediately before the save. It must be
            // visible even if the last published frame was older.
            let at = DVec3::new(501., 63.5, 490.);
            let update = move |world: &mut World| {
                let e = world.by_id(id).unwrap();
                world.get_mut::<Pose>(e).unwrap().pos = at;
                world.get_mut::<Velocity>(e).unwrap().lin = Vec3::Z;
                world
                    .get_mut::<voxel_sim::physics::Sleep>(e)
                    .unwrap()
                    .asleep = true;
            };
            match &mut live.sim.as_mut().unwrap().run {
                Stepped::Here(sim) => update(&mut sim.world),
                Stepped::Apart(handle) => handle.send(update),
            }
            let mut fresh = scene_sim::simulation(&scene)?;
            let world = &mut fresh.sim.world;
            live.paused_preview()?.unwrap().restore(world)?;
            let e = world.by_id(id).unwrap();
            assert_eq!(world.get::<Pose>(e).unwrap().pos, at);
            assert_eq!(world.get::<Velocity>(e).unwrap().lin, Vec3::Z);
            assert!(!world.get::<voxel_sim::physics::Sleep>(e).unwrap().asleep);
        }
        Ok(())
    }
}
