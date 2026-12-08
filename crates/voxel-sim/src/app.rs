//! The frame of a simulation: a world, three schedules, and plugins that
//! fill them.

use bevy_ecs::prelude::*;
use bevy_ecs::schedule::ScheduleLabel;
use bevy_ecs::system::ScheduleSystem;

/// Run once, before the first step.
#[derive(ScheduleLabel, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Startup;

/// One step of simulated time ([`Time::dt`] seconds), at a fixed rate.
#[derive(ScheduleLabel, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Step;

/// After each step: systems here write down what the rest of the
/// application is shown (see [`crate::runner::Snapshot`]). Nothing in it
/// changes the simulation.
#[derive(ScheduleLabel, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Extract;

/// The order of things within a [`Step`]. A game's own systems go in
/// `Control` (decide what is wanted: input, AI, spawning) or `After`
/// (react to what happened); the engine's physics is in between.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepSet {
    Control,
    Physics,
    After,
}

/// Simulated time. Advances by `dt` a step, exactly: nothing in a step
/// depends on how long the last frame or the last step took to compute.
#[derive(Resource, Clone, Copy, Debug)]
pub struct Time {
    /// Seconds a step covers.
    pub dt: f32,
    /// Steps taken.
    pub step: u64,
}

impl Time {
    pub fn seconds(&self) -> f64 {
        self.step as f64 * self.dt as f64
    }
}

/// A part of a simulation that can be added to one: its resources and
/// its systems.
pub trait Plugin {
    fn build(self, sim: &mut Sim);
}

pub struct Sim {
    pub world: World,
    started: bool,
}

impl Sim {
    /// A simulation stepped `hz` times a second of its own time.
    pub fn new(hz: f32) -> Self {
        let mut world = World::new();
        world.insert_resource(Time { dt: 1.0 / hz, step: 0 });
        world.add_schedule(Schedule::new(Startup));
        let mut step = Schedule::new(Step);
        step.configure_sets((StepSet::Control, StepSet::Physics, StepSet::After).chain());
        world.add_schedule(step);
        world.add_schedule(Schedule::new(Extract));
        Self { world, started: false }
    }

    pub fn add_plugin(&mut self, plugin: impl Plugin) -> &mut Self {
        plugin.build(self);
        self
    }

    pub fn add_systems<M>(
        &mut self,
        schedule: impl ScheduleLabel,
        systems: impl IntoScheduleConfigs<ScheduleSystem, M>,
    ) -> &mut Self {
        self.world.resource_mut::<Schedules>().add_systems(schedule, systems);
        self
    }

    pub fn dt(&self) -> f32 {
        self.world.resource::<Time>().dt
    }

    /// One step of simulated time, and what it left written down.
    pub fn step(&mut self) {
        if !self.started {
            self.started = true;
            self.world.run_schedule(Startup);
        }
        self.world.run_schedule(Step);
        self.world.resource_mut::<Time>().step += 1;
        self.world.run_schedule(Extract);
    }
}
