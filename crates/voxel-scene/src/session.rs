//! Editor preview and play sessions. A preview publishes authored bodies
//! with the clock stopped. Play owns an additional row layer, voxel edits
//! and a simulation that can be advanced by hand or by the real-time clock.

use crate::{Change, Id, IdText, Record, Scene, Target};
use anyhow::{ensure, Context, Result};
use std::sync::Arc;
use voxel_ecs::id::IdMint;
use voxel_sim::runner::{SimHandle, Snapshot};
pub use voxel_sim::runner::BodyHit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimMode {
    None,
    Paused,
    Stepped,
    Threaded,
}

#[derive(Default)]
pub(crate) struct Session {
    running: Option<Running>,
    mint: IdMint,
    pub(crate) preview: bool,
}

pub(crate) struct Running {
    handle: SimHandle,
    mirror: crate::mirror::Mirror,
    library: voxel_sim::data::BodyLibrary,
    settled: crate::Changed,
}

impl Running {
    fn start(simulation: crate::Simulation, mode: SimMode) -> Self {
        let handle = if mode == SimMode::Threaded { SimHandle::spawn(simulation.sim) } else { SimHandle::spawn_paused(simulation.sim) };
        Self { handle, mirror: simulation.mirror, library: simulation.library, settled: simulation.settled }
    }
}

impl Session {
    /// Commit a validated batch before the worker's next step, preserving
    /// its current motion for every unchanged entity.
    pub(crate) fn sync(&mut self, stage: &crate::Stage) -> Result<()> {
        if let Some(running) = &mut self.running {
            let commands = running.mirror.sync_stage(stage)?;
            if !commands.is_empty() {
                running.handle.send(move |world| {
                    for command in commands { command.apply(world); }
                });
            }
        }
        Ok(())
    }

    pub(crate) fn replace_preview(&mut self, sim: Option<crate::Simulation>) {
        self.running = sim.map(|s| Running::start(s, SimMode::Paused));
    }

    pub(crate) fn active(&self) -> bool {
        self.running.is_some()
    }
}

impl Scene {
    /// Start play with the real-time clock. Tools can call
    /// `session(SimMode::Stepped)` to start a deterministic run instead.
    pub fn play(&mut self) -> Result<()> {
        self.session(SimMode::Threaded)
    }

    /// Change the clock. A paused simulation in edit mode only publishes
    /// poses. Starting a clock there opens a fresh play session first.
    pub fn session(&mut self, mode: SimMode) -> Result<()> {
        if mode == SimMode::None {
            if !self.playing() { self.session_state.preview = false; }
            self.session_state.running.take();
            return Ok(());
        }
        if !self.stack.playing() && matches!(mode, SimMode::Threaded | SimMode::Stepped) {
            if self.simulates() {
                return self.play_with(mode, |_, _| Ok(()));
            }
            self.begin_play_with(|_| Ok(()))?;
        } else if let Some(running) = &self.session_state.running {
            running.handle.set_paused(mode != SimMode::Threaded);
        } else if self.simulates() {
            self.start_simulation(mode, |_, _| Ok(()))?;
        }
        if !self.playing() && mode == SimMode::Paused { self.session_state.preview = true; }
        Ok(())
    }

    /// Open a disposable row and voxel layer for a host that owns its
    /// simulation clock. Construct its workers inside `prepare` so their
    /// writable handles can only reach the play layer. If preparation
    /// fails the authored scene remains active. Retire the workers before
    /// calling [Scene::stop] and apply the returned boxes to the streamer.
    pub fn play_external<T>(&mut self, prepare: impl FnOnce(&Scene) -> Result<T>) -> Result<T> {
        ensure!(!self.session_state.active(), "the scene already owns a simulation clock");
        self.begin_play_with(|scene| prepare(scene))
    }

    fn begin_play_with<T>(&mut self, prepare: impl FnOnce(&mut Scene) -> Result<T>) -> Result<T> {
        self.stack.begin_play()?;
        self.begin_voxel_session();
        match prepare(self) {
            Ok(value) => {
                self.session_state.mint = IdMint::new();
                Ok(value)
            }
            Err(error) => {
                self.end_voxel_session();
                self.stack.end_play()?;
                Err(error)
            }
        }
    }

    /// Attach gameplay systems to a fresh play simulation before its first
    /// step. The callback can return a tool bound to this session's voxels.
    pub fn play_with<T>(
        &mut self,
        mode: SimMode,
        prepare: impl FnOnce(&Scene, &mut crate::Simulation) -> Result<T>,
    ) -> Result<T> {
        ensure!(mode != SimMode::None, "play_with requires a simulation");
        self.begin_play_with(|scene| scene.start_simulation(mode, prepare))
    }

    fn start_simulation<T>(&mut self, mode: SimMode, prepare: impl FnOnce(&Scene, &mut crate::Simulation) -> Result<T>) -> Result<T> {
        let mut simulation = self.simulation()?;
        let value = prepare(self, &mut simulation)?;
        self.session_state.running = Some(Running::start(simulation, mode));
        Ok(value)
    }

    /// Enqueue gameplay work on the simulation. The next manual step
    /// includes every command queued before it.
    pub fn act(&self, job: impl FnOnce(&mut crate::Entities) + Send + 'static) -> Result<()> {
        ensure!(self.playing(), "gameplay commands require play");
        self.session_state.running.as_ref().context("the simulation is disabled")?.handle.send(job);
        Ok(())
    }

    pub fn playing(&self) -> bool {
        self.stack.playing()
    }

    pub fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.session_state.running.as_ref().map(|r| r.handle.snapshot())
    }

    /// Pick a body at the pose shown by the viewport. Supply the same
    /// snapshot and interpolation fraction used for that frame.
    pub fn pick_body(&self, frame: &Snapshot, origin: [f64; 3], direction: [f64; 3], reach_m: f64, alpha: f32) -> Option<BodyHit> {
        let models = &self.session_state.running.as_ref()?.library.models;
        frame.pick_body(models, origin.into(), direction.into(), reach_m, alpha)
    }

    /// Drain the inclusive voxel boxes written by physics since the last
    /// call, for the streamer and renderer.
    pub fn take_simulated_boxes(&self) -> Vec<([i64; 3], [i64; 3])> {
        self.session_state.running.as_ref().map_or_else(Vec::new, |r| std::mem::take(&mut *r.settled.lock().unwrap()))
    }

    /// Tell a running simulation about a brush stroke or other direct
    /// edit to its voxel source, before its next step or paused extract.
    pub fn voxels_changed(&self, lo: [i64; 3], hi: [i64; 3]) {
        if let Some(running) = &self.session_state.running {
            let edit = voxel_sim::voxels::VoxelsChanged { lo, hi };
            running.handle.send(move |world| edit.apply(world));
        }
    }

    /// Take one fixed physics step, including any earlier edits, then
    /// leave the clock stopped. An edit preview never steps authored voxels.
    pub fn step_once(&self) -> Result<Arc<Snapshot>> {
        ensure!(self.playing(), "start a stepped play session to advance the simulation");
        self.session_state.running.as_ref().context("the simulation is disabled")?.handle.step_once()
    }

    /// Join the simulation before retiring its writable voxel layer.
    /// Each returned inclusive voxel box needs a streamer rebuild.
    pub fn stop(&mut self) -> Result<Vec<([i64; 3], [i64; 3])>> {
        ensure!(self.playing(), "the scene is in edit mode");
        self.session_state.running.take();
        let boxes = self.end_voxel_session();
        self.stack.end_play()?;
        self.restage()?;
        if self.session_state.preview {
            self.session(SimMode::Paused)?;
        }
        Ok(boxes)
    }

    /// Give a runtime entity a reproducible session ID. Its record is
    /// visible to tools until it is despawned or the session stops.
    pub fn spawn(&mut self, mut record: Record) -> Result<Id> {
        ensure!(self.playing(), "spawning a runtime entity requires play");
        let id = self.session_state.mint.mint();
        record.id = IdText::of(id);
        self.apply(Change::Add(record))?;
        Ok(id)
    }

    /// An authored entity can be removed from play without deleting
    /// the authored row. Session-created entities are removed outright.
    pub fn despawn(&mut self, id: Id) -> Result<()> {
        ensure!(self.playing(), "despawning a runtime entity requires play");
        let name = self.id_text(id).context("no such scene entity")?.clone();
        let own = self.stack.layers()[self.stack.target()].entities.iter().any(|r| r.id == name);
        let change = if own { Change::Remove(name) } else { Change::SetOff { target: Target::Entity(name), off: true } };
        self.apply(change)?;
        Ok(())
    }
}
