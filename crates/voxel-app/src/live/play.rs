//! A playtest runs on the ordinary viewer thread and streamer. Only the
//! simulation, advancing poses, orders and local voxel writes are temporary.
use super::*;
use crate::animation::{AnimatedDraw, Formations};
use anyhow::ensure;
use voxel_scene::Scene;

pub(crate) struct EditState {
    held: Option<Held>,
    poses: AnimatedDraw,
    pub dt: f64,
}

impl Live {
    pub(crate) fn begin_play(&mut self, scene: &mut Scene) -> Result<EditState> {
        ensure!(self.editing, "enter Edit before starting a playtest");
        let mut animation = AnimatedDraw::default();
        if self.animation.formations.any() {
            self.animation.formations.pause()?;
            let mut units = self.animation.formations.units.fork_preview();
            units.seek_patrol(0, 1. / 60.)?;
            animation.formations = Formations::new(units);
        }
        let simulate = self.sim.is_some();
        let simulation = scene
            .play_external(|scene| simulate.then(|| scene_sim::simulation(scene)).transpose())?;
        // The renderer already has the exact geometry. Each clip samples its
        // pose from time zero using the play clock. Keep editor poses, unit
        // state, physics bodies and animation time in the parked preview.
        std::mem::swap(&mut self.animation.actors, &mut animation.actors);
        std::mem::swap(&mut self.animation.meshes, &mut animation.meshes);
        let poses = std::mem::replace(&mut self.animation, animation);
        let held = self.sim.take();
        let mut dt = 1. / 60.;
        if let Some(sim) = simulation {
            dt = f64::from(sim.sim.dt());
            let wind = voxel_scene::sim::gas_wind(scene.effects().wind.as_ref());
            self.simulate(sim, Run::Apart, scene.env().sun_dir, wind.into());
        }
        self.edit_mode(false);
        Ok(EditState { held, poses, dt })
    }

    pub(crate) fn step_play(&mut self, dt: f64) -> Result<()> {
        ensure!(self.editing, "pause before stepping");
        if let Some(held) = &self.sim {
            match &held.run {
                Stepped::Apart(worker) => {
                    worker.step_once()?;
                }
                Stepped::Here(_) => anyhow::bail!("viewer needs a threaded simulation"),
            }
        }
        self.animation.step_paused(dt);
        Ok(())
    }

    pub(crate) fn end_play(
        &mut self,
        scene: &mut Scene,
        mut preview: EditState,
    ) -> Result<Vec<([i64; 3], [i64; 3])>> {
        self.disable_walking();
        // Dropping the running handle joins the clock before restoring the
        // preview. A background dig keeps a handle to the retired edit layer.
        self.sim = preview.held;
        std::mem::swap(&mut self.animation.actors, &mut preview.poses.actors);
        std::mem::swap(&mut self.animation.meshes, &mut preview.poses.meshes);
        self.animation = preview.poses;
        self.edit_mode(true);
        self.bodies.clear();
        self.gases.clear();
        self.sheets.clear();
        self.stats = PhysStats::default();
        scene.stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::tests::yard;

    #[test]
    fn rollback_after_failed_preparation_never_installs_a_runtime_layer() {
        let (mut scene, _, _) = yard(false);
        let authored = scene.voxels().unwrap();
        let result: Result<()> = scene.play_external(|s| {
            assert!(s.playing());
            assert!(!Arc::ptr_eq(&authored, &s.voxels()?));
            anyhow::bail!("game declined startup");
        });
        assert!(result.is_err());
        assert!(!scene.playing());
        assert!(Arc::ptr_eq(&authored, &scene.voxels().unwrap()));
    }

    #[test]
    fn pause_step_stop_and_replay_keep_authored_rows_writes_and_frozen_clock() -> Result<()> {
        let (mut scene, mut live, _) = yard(false);
        let pos = [8080, 540, 8080];
        let authored = scene.voxels()?;
        let revisions: Vec<_> = scene.edit_revisions()?.collect();
        let row = scene.stage().row("crate").unwrap();
        let crate_id = scene.stage().entities()[row].id.clone();
        let original = scene.stage().entities().len();
        live.edit_mode(true);
        live.simulate(
            scene_sim::simulation(&scene)?,
            Run::Apart,
            Vec3::Y,
            Vec3::ZERO,
        );
        let step = |live: &Live| {
            let Stepped::Apart(handle) = &live.sim.as_ref().unwrap().run else {
                panic!()
            };
            handle.snapshot().step
        };
        let frozen = step(&live);
        let initial_pose = live.animation.editor_pose();
        for _ in 0..2 {
            let preview = live.begin_play(&mut scene)?;
            assert!(!live.editing && scene.playing() && scene.snapshot().is_none());
            assert!(live.begin_play(&mut scene).is_err());
            let retired = scene.voxels()?;
            assert!(!Arc::ptr_eq(&authored, &retired));
            retired.edit(|e| e.set(pos, 2));
            scene.apply(voxel_scene::Change::SetOff {
                target: voxel_scene::Target::Entity(crate_id.clone()),
                off: false,
            })?;
            assert!(scene.stage().in_use(row));
            live.edit_mode(true);
            live.step_play(preview.dt)?;
            let current = step(&live);
            live.step_play(preview.dt)?;
            assert_eq!(step(&live), current + 1);
            assert_eq!(
                f64::from_bits(live.animation.editor_pose().0),
                preview.dt * 2.
            );
            let boxes = live.end_play(&mut scene, preview)?;
            assert!(boxes
                .iter()
                .any(|&(lo, hi)| (0..3).all(|i| lo[i] <= pos[i] && hi[i] >= pos[i])));
            assert!(live.editing && !scene.playing());
            assert_eq!(step(&live), frozen);
            assert_eq!(live.animation.editor_pose(), initial_pose);
            assert_eq!(scene.stage().entities().len(), original);
            assert!(!scene.stage().in_use(row));
            assert!(Arc::ptr_eq(&authored, &scene.voxels()?));
            retired.edit(|e| e.set(pos, 3));
            assert_eq!(scene.edit_revisions()?.collect::<Vec<_>>(), revisions);
        }
        Ok(())
    }
}
