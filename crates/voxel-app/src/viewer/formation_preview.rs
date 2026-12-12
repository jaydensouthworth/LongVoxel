//! One build at a time, plus a dirty flag for the latest edit. The UI
//! keeps drawing the last complete ECS and its matching GPU buffers.
//! A superseded worker never replaces the newer document's preview.
use super::{editor::PreviewStatus, App};
use crate::animation::Formations;
use anyhow::{Context, Result};
use std::{
    thread::{Builder, JoinHandle},
    time::Instant,
};
use voxel_scene::{crowd::Crowd, Cost, Scene};

/// Sculpting and moving obstacles change grounded routes even when no
/// formation component changed. While a newer worker owns the next
/// preview, never update a superseded one in place.
pub(super) fn needs_plan(
    scene: &Scene,
    units: &mut Crowd,
    costs: &[Cost],
    pending: bool,
) -> Result<bool> {
    let ground = costs.contains(&Cost::Boxes) && (pending || units.follows_terrain());
    let verify = costs.contains(&Cost::Formation)
        || costs.contains(&Cost::Sim)
        || costs.contains(&Cost::Reupload);
    Ok(costs.contains(&Cost::Rig)
        || ground
        || (verify && (pending || !units.try_sync_instances(scene)?)))
}

struct Job {
    thread: JoinHandle<Result<Crowd>>,
    start: Instant,
    stale: bool,
}

#[derive(Default)]
pub(super) struct Queue {
    active: Option<Job>,
    dirty: bool,
}
impl Queue {
    pub(super) fn request(&mut self) {
        if let Some(active) = &mut self.active {
            active.stale = true;
        }
        self.dirty = true;
    }
    pub(super) fn cancel(&mut self) {
        if let Some(active) = &mut self.active {
            active.stale = true;
        }
        self.dirty = false;
    }
    fn poll(&mut self, scene: &Scene, current: &Crowd) -> Result<Option<Crowd>> {
        if let Some(active) = &self.active {
            if !active.thread.is_finished() {
                return Ok(None);
            }
            let active = self.active.take().unwrap();
            let result = active.thread.join();
            if !active.stale {
                let crowd = result.map_err(|_| anyhow::anyhow!("formation worker stopped"))??;
                log::info!(
                    "planned {} units in {:.2} ms (shared models: {})",
                    crowd.len(),
                    active.start.elapsed().as_secs_f64() * 1000.,
                    crowd.shares_models(current)
                );
                return Ok(Some(crowd));
            }
        }
        if std::mem::take(&mut self.dirty) {
            let start = Instant::now();
            let plan = scene.plan_crowd(Some(current))?;
            let thread = Builder::new()
                .name("formation-preview".into())
                .spawn(move || plan.run())
                .context("starting formation preview")?;
            self.active = Some(Job {
                thread,
                start,
                stale: false,
            });
        }
        Ok(None)
    }
}

impl App {
    pub(super) fn poll_formation_preview(&mut self) {
        if self.formation_preview.active.is_none() && !self.formation_preview.dirty {
            return;
        }
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let current = &mut live.animation.formations;
        let result = (|| -> Result<bool> {
            let Some(units) = self.formation_preview.poll(&self.scene, &current.units)? else {
                return Ok(false);
            };
            if let Some((gpu, swap)) = self.gpu.as_mut().zip(self.swap.as_mut()) {
                if !units.shares_models(&current.units)
                    || units.len() > swap.bodies.crowd_capacity()
                {
                    swap.bodies.set_crowd(gpu, units.models(), units.len())?;
                }
            }
            *current = Formations::new(units);
            Ok(true)
        })();
        match result {
            Ok(false) => {}
            Ok(true) => {
                self.editor.invalidate_handles();
                self.editor.set_formation_status(PreviewStatus::Ready);
            }
            Err(e) => {
                self.editor.set_formation_status(PreviewStatus::Failed);
                self.editor
                    .status(Some(format!("Formation preview failed   {e}")));
                log::error!("preparing formation preview: {e:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, time::Duration};
    use voxel_scene::{crowd::Formation, Overrides, Registry};

    fn project() -> Result<Scene> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/muster/muster.scene.ron");
        Scene::read(&file, &Registry::core(), &Overrides::default())
    }

    fn wait(queue: &Queue) {
        let start = Instant::now();
        let active = queue.active.as_ref().unwrap();
        while !active.thread.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn edits_coalesce_and_open_drops_the_previous_result() -> Result<()> {
        let mut scene = project()?;
        let mut queue = Queue::default();
        let initial = scene.crowd()?;
        let id = scene.id("lake.1").unwrap();
        let mut f = scene.typed::<Formation>(id).unwrap().clone();
        f.size = [3, 3];
        scene.set(id, &f)?;
        queue.request();
        assert!(queue.poll(&scene, &initial)?.is_none());
        f.size = [4, 4];
        scene.set(id, &f)?;
        queue.request();
        f.size = [5, 5];
        scene.set(id, &f)?;
        queue.request();
        wait(&queue);
        assert!(queue.poll(&scene, &initial)?.is_none());
        wait(&queue);
        let current = queue.poll(&scene, &initial)?.unwrap();
        assert_eq!(current.len(), initial.len() - 2048 + 25);
        assert!(current.shares_models(&initial));
        assert!(!queue.dirty && queue.active.is_none());
        queue.request();
        assert!(queue.poll(&scene, &current)?.is_none());
        queue.request();
        queue.cancel();
        wait(&queue);
        assert!(queue.poll(&scene, &initial)?.is_none());
        assert!(!queue.dirty && queue.active.is_none());
        Ok(())
    }

    #[test]
    fn sculpting_replans_grounded_routes_and_failed_previews_can_recover() -> Result<()> {
        let mut scene = project()?;
        let mut old = scene.crowd()?;
        let edits = [Cost::Boxes];
        assert!(!needs_plan(&scene, &mut old, &edits, false)?);
        assert!(needs_plan(&scene, &mut old, &edits, true)?);
        let id = scene.id("lake.1").unwrap();
        let mut f = scene.typed::<Formation>(id).unwrap().clone();
        f.grounded = true;
        f.size = [2, 2];
        f.patrol = vec![[1., 0., 1.]];
        scene.set(id, &f)?;
        assert!(needs_plan(&scene, &mut old, &[Cost::Formation], false)?);
        let mut next = scene.plan_crowd(Some(&old))?.run()?;
        assert!(needs_plan(&scene, &mut next, &edits, false)?);
        assert!(!needs_plan(&scene, &mut next, &[Cost::Effects], false)?);
        let mut editor = super::super::editor::Editor::default();
        for status in [PreviewStatus::Building, PreviewStatus::Failed] {
            editor.set_formation_status(status);
            assert!(editor.check_routes("Save").is_err());
            assert!(editor.can_start_play().is_err());
        }
        editor.set_formation_status(PreviewStatus::Ready);
        editor.check_routes("Save")?;
        Ok(())
    }
}
