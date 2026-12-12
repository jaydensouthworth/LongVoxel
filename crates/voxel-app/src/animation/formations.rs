//! Preview the game's unit ECS at a fixed tick rate, independently from
//! both the body simulation worker and the variable-rate camera.
use anyhow::{ensure, Result};
use voxel_engine::{crowd::Frame, types::Camera};
use voxel_scene::crowd::Crowd;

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
}

impl Formations {
    pub fn new(units: Crowd) -> Self {
        if !units.is_empty() {
            let walks = units.walk_stats();
            if walks.grounded > 0 {
                log::info!("crowd: {} grounded, {} detours, {} relocated, {} segments, {} blocked of {} cells in {} areas",
                    walks.grounded,walks.diverted,walks.relocated,walks.segments,walks.blocked,walks.cells,walks.maps);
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

    pub fn sample(&mut self, camera: Camera, viewport: [u32; 2], seconds: f64) -> Result<()> {
        if !self.any() {
            return Ok(());
        }
        ensure!(seconds.is_finite(), "invalid crowd clock");
        let time = seconds.max(0.) * HZ;
        let tick = (time.floor() as u64).saturating_add(1);
        if tick < self.tick || tick - self.tick > 60 {
            // Reset or seek the authored patrol without replaying old
            // ticks after a long pause or a still-capture time override.
            self.units.seek_patrol(tick, 1. / HZ)?;
        } else {
            for _ in self.tick..tick {
                self.units.step(1. / HZ)?;
            }
        }
        self.tick = tick;
        self.alpha = time.fract() as f32;
        self.units
            .frame(camera, viewport, self.alpha, &mut self.frame)?;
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
