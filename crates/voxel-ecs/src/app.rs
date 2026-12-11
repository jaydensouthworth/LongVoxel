//! The frame of a simulation: a world, and the systems run on it - once
//! at the start, at every step, and after every step to write down what
//! the rest of the application is shown.

use crate::ecs::World;

/// The order of things within a step. A game's own systems go in
/// `Control` (decide what is wanted: input, AI, spawning) or `After`
/// (react to what happened); the engine's physics is in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepSet {
    Control = 0,
    Physics = 1,
    After = 2,
}

/// Simulated time. Advances by `dt` a step, exactly: nothing in a step
/// depends on how long the last frame or the last step took to compute.
#[derive(Clone, Copy, Debug)]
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

/// A system: a function of the world. What it keeps between runs it
/// keeps itself (a closure's captures) or as a resource.
pub type System = Box<dyn FnMut(&mut World) + Send>;

pub struct Sim {
    pub world: World,
    startup: Vec<System>,
    step: [Vec<System>; 3],
    extract: Vec<System>,
    started: bool,
}

impl Sim {
    /// A simulation stepped `hz` times a second of its own time.
    pub fn new(hz: f32) -> Self {
        let mut world = World::new();
        world.insert_resource(Time { dt: 1.0 / hz, step: 0 });
        Self { world, startup: Vec::new(), step: [Vec::new(), Vec::new(), Vec::new()], extract: Vec::new(), started: false }
    }

    pub fn add_plugin(&mut self, plugin: impl Plugin) -> &mut Self {
        plugin.build(self);
        self
    }

    /// Run once, before the first step.
    pub fn on_startup(&mut self, system: impl FnMut(&mut World) + Send + 'static) -> &mut Self {
        self.startup.push(Box::new(system));
        self
    }

    /// Run every step, with the others of its set in the order added.
    pub fn on_step(&mut self, set: StepSet, system: impl FnMut(&mut World) + Send + 'static) -> &mut Self {
        self.step[set as usize].push(Box::new(system));
        self
    }

    /// Run after every step: systems here write down what the rest of
    /// the application is shown (`voxel-sim`'s `runner::Snapshot`).
    /// Nothing in them changes the simulation.
    pub fn on_extract(&mut self, system: impl FnMut(&mut World) + Send + 'static) -> &mut Self {
        self.extract.push(Box::new(system));
        self
    }

    pub fn dt(&self) -> f32 {
        self.world.resource::<Time>().dt
    }

    fn start(&mut self) {
        if !self.started {
            self.started = true;
            run(&mut self.world, &mut self.startup);
        }
    }

    /// Publish the current world without running a simulation step. Startup
    /// runs once even if the scene is first opened in a paused editor.
    pub fn extract(&mut self) {
        self.world.apply_deferred();
        self.start();
        run(&mut self.world, &mut self.extract);
    }

    /// One step of simulated time, and what it left written down.
    pub fn step(&mut self) {
        self.start();
        for set in &mut self.step {
            run(&mut self.world, set);
        }
        self.world.resource_mut::<Time>().step += 1;
        run(&mut self.world, &mut self.extract);
    }
}

fn run(world: &mut World, systems: &mut [System]) {
    for system in systems {
        system(world);
        world.apply_deferred();
    }
}
