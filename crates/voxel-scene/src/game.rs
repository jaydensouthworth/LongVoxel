//! Host-driven gameplay on a scene's fixed simulation clock.
mod checkpoint;
pub mod slot;
use crate::{Scene, SimMode, Simulation};
use anyhow::{ensure, Result};
pub use checkpoint::{Checkpoint, GameState};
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
    /// Interpolated game time for drawing animation and other effects
    /// alongside the two fixed poses. Frozen during pause.
    pub sample_seconds: f64,
    pub snapshot: Option<Arc<Snapshot>>,
}

// Keep accumulated wall time exact across frame partitions. Ten-thousandths
// of a hertz resolve fractional rates such as 59.94 and recover the authored
// integer rate from a simulation's rounded single-precision dt.
const HZ_SCALE: f64 = 10_000.;
const TICK: u128 = 1_000_000_000 * HZ_SCALE as u128;
// Time scale in millionths. Carry even a fraction of a clock unit over
// speed changes. Store the extra digits separately in saves so old phase
// values and saves made at normal speed retain their original meaning.
const NORMAL: u32 = 1_000_000;
const SCALED_TICK: u128 = TICK * NORMAL as u128;

fn normal() -> u32 {
    NORMAL
}
fn is_normal(scale: &u32) -> bool {
    *scale == NORMAL
}
fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn accumulate(phase: u128, elapsed: Duration, rate: u64, scale: u32) -> (u128, u128) {
    // Even Duration::MAX times a u32 rate fits u128. Split off whole
    // ticks before multiplying by scale so the largest speed also fits.
    let units = elapsed.as_nanos() * u128::from(rate);
    let scale = u128::from(scale);
    let whole = (units / TICK) * scale;
    let fraction = phase + (whole % u128::from(NORMAL)) * TICK + (units % TICK) * scale;
    let due = whole / u128::from(NORMAL) + fraction / SCALED_TICK;
    (due, fraction % SCALED_TICK)
}

/// The host serializes this beside its game and physics state. The clock
/// alone cannot recreate a simulation or a game's callback-owned state.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameClock<C> {
    tick: u64,
    phase: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    phase_remainder: u32,
    #[serde(default = "normal", skip_serializing_if = "is_normal")]
    scale_ppm: u32,
    dt: f64,
    rate: u64,
    limit: u32,
    paused: bool,
    show_current: bool,
    commands: BTreeMap<u64, Vec<C>>,
}

impl<C> GameClock<C> {
    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn time_scale(&self) -> f64 {
        f64::from(self.scale_ppm) / f64::from(NORMAL)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.dt.is_finite()
                && self.dt > 0.
                && (1..=u64::from(u32::MAX)).contains(&self.rate)
                && self.scale_ppm > 0
                && self.rate == (HZ_SCALE / self.dt).round() as u64
                && self.limit > 0,
            "invalid saved clock rate or catch-up budget"
        );
        ensure!(
            u128::from(self.phase) < TICK
                && self.phase_remainder < NORMAL
                && self.tick < u64::MAX
                && self.commands.keys().all(|t| *t > self.tick),
            "invalid saved clock phase or command tick"
        );
        Ok(())
    }

    pub fn pending(&self) -> impl Iterator<Item = (u64, &C)> {
        self.commands
            .iter()
            .flat_map(|(&tick, commands)| commands.iter().map(move |c| (tick, c)))
    }
}

pub struct GameLoop<'a, C> {
    scene: &'a mut Scene,
    commands: BTreeMap<u64, Vec<C>>,
    snapshot: Option<Arc<Snapshot>>,
    dt: f64,
    rate: u64,
    phase: u128,
    scale_ppm: u32,
    tick: u64,
    limit: u32,
    state: State,
    show_current: bool,
    stopped: bool,
    save: Option<Box<(u64, crate::SessionEdits)>>,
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
            scale_ppm: NORMAL,
            tick: 0,
            limit: policy.max_steps_per_frame,
            state: State::Running,
            show_current: true,
            stopped: false,
            save: None,
        })
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn state(&self) -> State {
        self.state
    }

    /// How many game seconds accrue per wall second before the catch-up
    /// limit. Pause and single-step leave this value alone.
    pub fn time_scale(&self) -> f64 {
        f64::from(self.scale_ppm) / f64::from(NORMAL)
    }

    /// Change the rate of future wall time, keeping the fixed timestep,
    /// fractional progress and queued command ticks. The multiplier is
    /// rounded to millionths. Use `set_paused` to stop time.
    pub fn set_time_scale(&mut self, multiplier: f64) -> Result<()> {
        ensure!(self.state != State::Failed, "cannot retime a failed game");
        let scaled = (multiplier * f64::from(NORMAL)).round();
        ensure!(
            (1. ..=f64::from(u32::MAX)).contains(&scaled),
            "invalid time scale {multiplier}"
        );
        self.scale_ppm = scaled as u32;
        Ok(())
    }

    pub fn scene(&self) -> &Scene {
        self.scene
    }

    /// Capture between frames. No cloning or bookkeeping on ordinary ticks.
    pub fn clock(&self) -> Result<GameClock<C>>
    where
        C: Clone,
    {
        ensure!(
            self.state != State::Failed,
            "cannot save a partial fixed update"
        );
        Ok(GameClock {
            tick: self.tick,
            phase: (self.phase / u128::from(NORMAL)) as u64,
            phase_remainder: (self.phase % u128::from(NORMAL)) as u32,
            scale_ppm: self.scale_ppm,
            dt: self.dt,
            rate: self.rate,
            limit: self.limit,
            paused: self.state == State::Paused,
            show_current: self.show_current,
            commands: self.commands.clone(),
        })
    }

    /// Install into a freshly started game. For a simulated scene, restore
    /// its corresponding world in the `start_with` preparation callback.
    pub fn restore_clock(&mut self, saved: GameClock<C>) -> Result<()> {
        ensure!(
            self.tick == 0
                && self.phase == 0
                && self.commands.is_empty()
                && self.state == State::Running,
            "restore into a fresh game clock"
        );
        ensure!(
            self.dt.to_bits() == saved.dt.to_bits()
                && self.rate == saved.rate
                && self.limit == saved.limit,
            "save uses a different fixed clock policy"
        );
        saved.validate()?;
        ensure!(
            self.snapshot.as_ref().is_none_or(|s| s.step == saved.tick),
            "saved clock and restored simulation steps differ"
        );
        self.tick = saved.tick;
        self.phase =
            u128::from(saved.phase) * u128::from(NORMAL) + u128::from(saved.phase_remainder);
        self.scale_ppm = saved.scale_ppm;
        self.commands = saved.commands;
        self.show_current = saved.show_current;
        self.set_paused(saved.paused)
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
        let alpha = if self.show_current {
            1.
        } else {
            self.phase as f64 / SCALED_TICK as f64
        };
        Frame {
            tick: self.tick,
            steps,
            discarded,
            alpha,
            sample_seconds: if self.tick == 0 {
                0.
            } else {
                ((self.tick - 1) as f64 + alpha) * self.dt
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
        let (due, phase) = accumulate(self.phase, elapsed, self.rate, self.scale_ppm);
        let steps = due.min(u128::from(self.limit)) as u32;
        self.phase = phase;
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
