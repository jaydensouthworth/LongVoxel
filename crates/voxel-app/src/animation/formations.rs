//! Preview the game's unit ECS at a fixed tick rate, independently from
//! both the body simulation worker and the variable-rate camera.
mod worker;
use anyhow::{ensure, Result};
use voxel_engine::{crowd::Frame, types::Camera};
use voxel_scene::crowd::{Crowd, Snapshot};
use worker::Worker;

const HZ: f64 = 60.;

#[derive(Default)]
pub struct Formations {
    pub units: Crowd,
    pub frame: Frame,
    tick: u64,
    pub alpha: f32,
    frames: u64,
    min_submitted: usize,
    max_submitted: usize,
    peak_geometry: usize,
    worker: Option<Worker>,
    current: Snapshot,
    waited: u64,
    requests: u64,
    seeks: u64,
}

impl Formations {
    pub fn new(units: Crowd) -> Self {
        if !units.is_empty() {
            let walks = units.walk_stats();
            if walks.grounded > 0 {
                log::info!("crowd: {} grounded, {} detours, {} relocated, {} segments, {} blocked of {} cells in {} areas",
                    walks.grounded,walks.diverted,walks.relocated,walks.segments,walks.blocked,walks.cells,walks.maps);
                if walks.reused_maps > 0 {
                    log::info!("crowd: reused {} maps and {} paths", walks.reused_maps, walks.reused_paths);
                }
            }
            log::info!(
                "crowd: {} ECS units, {} shared rigs, {} bytes, {HZ} Hz",
                units.len(),
                units.models().len(),
                units.models().iter().map(|m| m.bytes()).sum::<usize>()
            );
        }
        Self {
            units,
            ..Self::default()
        }
    }

    pub fn bounds(&self, id: voxel_scene::Id) -> Option<voxel_scene::Bounds> {
        self.units.formation_bounds(id, self.alpha)
    }

    pub fn any(&self) -> bool {
        !self.units.models().is_empty()
    }

    pub fn pause(&mut self) -> Result<()> {
        if self.worker.take().is_some() && !self.current.is_empty() {
            self.units.seek_patrol(self.tick, 1. / HZ)?;
            self.units.match_preview(&self.current)?;
            self.current = Snapshot::default();
        }
        Ok(())
    }

    fn receive(&mut self, to: u64) -> Result<()> {
        if self.worker.is_none() {
            let mut worker = Worker::new(&self.units, self.tick)?;
            worker.send(to, Snapshot::default())?;
            self.worker = Some(worker);
        }
        if to == self.tick && !self.current.is_empty() {
            return Ok(());
        }
        let worker = self.worker.as_mut().unwrap();
        let start = std::time::Instant::now();
        let mut next = worker.take()?;
        if worker.pending != to {
            if to < worker.pending || to - worker.pending > 60 {
                self.seeks += 1;
            }
            worker.send(to, next)?;
            next = worker.take()?;
        }
        if start.elapsed().as_micros() >= 100 {
            self.waited += 1;
        }
        self.requests += 1;
        let old = std::mem::replace(&mut self.current, next);
        worker.send(to.saturating_add(1), old)?;
        Ok(())
    }

    pub fn sample(
        &mut self,
        camera: Camera,
        viewport: [u32; 2],
        seconds: f64,
        running: bool,
    ) -> Result<()> {
        if !self.any() {
            return Ok(());
        }
        ensure!(seconds.is_finite(), "invalid crowd clock");
        let time = seconds.max(0.) * HZ;
        let tick = (time.floor() as u64).saturating_add(1);
        let parallel = running && self.units.len() >= 4096;
        if parallel {
            self.receive(tick)?;
        } else {
            self.pause()?;
            if tick < self.tick || tick - self.tick > 60 {
                // Reset or seek the authored patrol without replaying old
                // ticks after a long pause or a still-capture time override.
                self.units.seek_patrol(tick, 1. / HZ)?;
            } else {
                for _ in self.tick..tick {
                    self.units.step(1. / HZ)?;
                }
            }
        }
        self.tick = tick;
        self.alpha = time.fract() as f32;
        if parallel {
            self.current
                .frame(camera, viewport, self.alpha, &mut self.frame)?;
        } else {
            self.units
                .frame(camera, viewport, self.alpha, &mut self.frame)?;
        }
        let n = self.frame.counts();
        if self.frames == 0 {
            log::info!(
                "crowd: {} detailed + {} distant + {} culled",
                n.geometry,
                n.distant,
                n.culled
            );
            self.min_submitted = n.submitted();
        }
        self.frames += 1;
        self.min_submitted = self.min_submitted.min(n.submitted());
        self.max_submitted = self.max_submitted.max(n.submitted());
        self.peak_geometry = self.peak_geometry.max(n.geometry);
        Ok(())
    }

    pub fn report(&self) {
        if self.requests > 0 {
            log::info!(
                "crowd: {} tick exchanges, {} waited over 100 us, {} seeks",
                self.requests,
                self.waited,
                self.seeks
            );
        }
        if self.frames > 0 {
            log::info!(
                "crowd: {} units, {} frames, ticks through {}, submitted {}..{}, peak geometry {}",
                self.units.len(),
                self.frames,
                self.tick,
                self.min_submitted,
                self.max_submitted,
                self.peak_geometry
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;
    use std::path::Path;
    use voxel_scene::{crowd::Unit, Overrides, Registry, Scene};

    #[test]
    fn one_tick_lookahead_never_publishes_a_later_pose() -> Result<()> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/muster/muster.scene.ron");
        let scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
        let mut direct = scene.crowd()?;
        let mut preview = Formations::new(direct.fork_preview());
        let camera = Camera {
            pos: DVec3::new(366., 274., 512.),
            yaw: 0.,
            pitch: (-66.5f32).to_radians(),
            fov_y: 60f32.to_radians(),
        };
        let mut current = 0;
        for time in [0., 0.4, 1., 1.32, 5.7, 7.4, 10.2, 80.2, 18.2, 19.2, 20.] {
            let t = time / HZ;
            let tick = (t * HZ).floor() as u64 + 1;
            preview.sample(camera, [2560, 1440], t, true)?;
            assert_eq!(preview.worker.as_ref().unwrap().pending, tick + 1);
            assert_eq!(preview.tick, tick);
            assert_eq!(preview.frame.counts().submitted(), 32768);
            if tick < current || tick - current > 60 {
                direct.seek_patrol(tick, 1. / HZ)?;
            } else {
                for _ in current..tick {
                    direct.step(1. / HZ)?;
                }
            }
            current = tick;
            if [1, 6, 11, 81, 19, 21].contains(&tick) {
                preview.pause()?;
                for ((_, p), (_, q)) in direct
                    .world()
                    .read::<Unit>()
                    .iter()
                    .zip(preview.units.world().read::<Unit>().iter())
                    .step_by(241)
                {
                    assert_eq!(p.id(), q.id());
                    assert!(
                        p.interpolated(preview.alpha)
                            .distance(q.interpolated(preview.alpha))
                            < 1e-8
                    );
                }
                preview.sample(camera, [2560, 1440], t, false)?;
                assert!(preview.worker.is_none());
            }
        }
        Ok(())
    }
}
