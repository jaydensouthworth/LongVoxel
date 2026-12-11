//! Host-driven gameplay on a scene's fixed simulation clock.
use crate::{Scene, SimMode, Simulation};
use anyhow::{ensure, Result};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use voxel_sim::runner::Snapshot;

#[derive(Clone, Copy, Debug)]
pub struct TimePolicy {
    /// Maximum fixed updates executed by a single presentation frame.
    pub max_steps_per_frame: u32,
    /// Fixed update frequency for scenes without a simulation.
    pub fallback_hz: u16,
}

impl Default for TimePolicy {
    fn default() -> Self {
        Self {
            max_steps_per_frame: 4,
            fallback_hz: 60,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Paused,
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub struct FixedTick {
    /// First tick is one. Commands with this tick execute before physics.
    pub number: u64,
    pub dt: f64,
}

pub struct Frame {
    pub tick: u64,
    pub steps: u32,
    /// Whole updates shed to stay within the host's catch-up budget.
    pub discarded: u128,
    /// Interpolation between the last two fixed poses, including BodyPose::at.
    pub alpha: f64,
    pub snapshot: Option<Arc<Snapshot>>,
}

// Keep accumulated wall time exact across frame partitions. Ten-thousandths
// of a hertz resolve fractional rates such as 59.94 and recover the authored
// integer rate from a simulation's rounded single-precision dt.
const HZ_SCALE: f64 = 10_000.;
const TICK: u128 = 1_000_000_000 * HZ_SCALE as u128;

pub struct GameLoop<'a, C> {
    scene: &'a mut Scene,
    commands: BTreeMap<u64, Vec<C>>,
    snapshot: Option<Arc<Snapshot>>,
    dt: f64,
    rate: u64,
    phase: u128,
    tick: u64,
    limit: u32,
    state: State,
    show_current: bool,
    stopped: bool,
}

impl<'a, C> GameLoop<'a, C> {
    pub fn start(scene: &'a mut Scene, policy: TimePolicy) -> Result<Self> {
        Self::start_with(scene, policy, |_, _| Ok(()))
    }

    /// Install a game's ECS plugins before the authored simulation starts.
    /// Scenes without simulation still run game commands and fixed callbacks.
    pub fn start_with(
        scene: &'a mut Scene,
        policy: TimePolicy,
        prepare: impl FnOnce(&Scene, &mut Simulation) -> Result<()>,
    ) -> Result<Self> {
        ensure!(!scene.playing(), "start the game from an authored scene");
        ensure!(
            policy.max_steps_per_frame > 0 && policy.fallback_hz > 0,
            "game clock must have a positive rate and catch-up budget"
        );
        let dt = if scene.simulates() {
            scene.play_with(SimMode::Stepped, |s, sim| {
                prepare(s, sim)?;
                let dt = f64::from(sim.sim.dt());
                ensure!(
                    dt > 0. && (1. ..=f64::from(u32::MAX)).contains(&(HZ_SCALE / dt).round()),
                    "unsupported game timestep {dt}"
                );
                Ok(dt)
            })?
        } else {
            scene.session(SimMode::Stepped)?;
            1. / f64::from(policy.fallback_hz)
        };
        let snapshot = scene.snapshot();
        Ok(Self {
            scene,
            commands: BTreeMap::new(),
            snapshot,
            dt,
            rate: (HZ_SCALE / dt).round() as u64,
            phase: 0,
            tick: 0,
            limit: policy.max_steps_per_frame,
            state: State::Running,
            show_current: true,
            stopped: false,
        })
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn scene(&self) -> &Scene {
        self.scene
    }

    /// Same-tick commands retain submission order. Late commands are rejected.
    pub fn command_at(&mut self, tick: u64, command: C) -> Result<()> {
        ensure!(
            self.state != State::Failed,
            "the game stopped on a failed fixed update"
        );
        ensure!(tick > self.tick, "command tick {tick} has already run");
        self.commands.entry(tick).or_default().push(command);
        Ok(())
    }

    pub fn command(&mut self, command: C) -> Result<()> {
        self.command_at(
            self.tick
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("game tick overflow"))?,
            command,
        )
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<()> {
        ensure!(
            self.state != State::Failed,
            "the game stopped on a failed fixed update"
        );
        self.state = if paused {
            State::Paused
        } else {
            State::Running
        };
        Ok(())
    }

    fn update(
        &mut self,
        control: &mut impl FnMut(&mut Scene, FixedTick, &[C]) -> Result<()>,
    ) -> Result<()> {
        let number = self
            .tick
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("game tick overflow"))?;
        let commands = self.commands.remove(&number).unwrap_or_default();
        // A callback may already have applied commands before an error.
        // Stop the session clock so a retry cannot execute them twice.
        let previous = self.state;
        self.state = State::Failed;
        control(
            self.scene,
            FixedTick {
                number,
                dt: self.dt,
            },
            &commands,
        )?;
        if self.snapshot.is_some() {
            self.snapshot = Some(self.scene.step_once()?);
        }
        self.tick = number;
        self.state = previous;
        Ok(())
    }

    fn frame(&self, steps: u32, discarded: u128) -> Frame {
        Frame {
            tick: self.tick,
            steps,
            discarded,
            alpha: if self.show_current {
                1.
            } else {
                self.phase as f64 / TICK as f64
            },
            snapshot: self.snapshot.clone(),
        }
    }

    /// Wall time belongs to the host. Excess whole ticks are discarded,
    /// retaining the fractional phase and all future simulation commands.
    pub fn advance(
        &mut self,
        elapsed: Duration,
        mut control: impl FnMut(&mut Scene, FixedTick, &[C]) -> Result<()>,
    ) -> Result<Frame> {
        ensure!(
            self.state != State::Failed,
            "the game stopped on a failed fixed update"
        );
        if self.state == State::Paused {
            return Ok(self.frame(0, 0));
        }
        let accumulated = self.phase + elapsed.as_nanos() * u128::from(self.rate);
        let due = accumulated / TICK;
        let steps = due.min(u128::from(self.limit)) as u32;
        self.phase = accumulated % TICK;
        for _ in 0..steps {
            self.update(&mut control)?;
        }
        if steps > 0 {
            self.show_current = false;
        }
        Ok(self.frame(steps, due - u128::from(steps)))
    }

    /// Execute one paused update and show its exact pose until the next live update.
    pub fn step_once(
        &mut self,
        mut control: impl FnMut(&mut Scene, FixedTick, &[C]) -> Result<()>,
    ) -> Result<Frame> {
        ensure!(
            self.state == State::Paused,
            "pause the game before stepping manually"
        );
        self.update(&mut control)?;
        self.phase = 0;
        self.show_current = true;
        Ok(self.frame(1, 0))
    }

    /// Restore the authored scene and return the voxel boxes to rebuild.
    pub fn stop(mut self) -> Result<Vec<([i64; 3], [i64; 3])>> {
        let result = self.scene.stop();
        self.stopped = true;
        result
    }
}

impl<C> Drop for GameLoop<'_, C> {
    fn drop(&mut self) {
        if !self.stopped && self.scene.playing() {
            if let Err(e) = self.scene.stop() {
                log::error!("stopping game: {e:#}");
            }
        }
    }
}
