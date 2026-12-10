//! The simulation on a thread of its own.
//!
//! The renderer never waits for a step. After each one the thread
//! publishes a [`Snapshot`]: where everything was a step ago and where it
//! is now. A frame takes the newest and shows a moment between the two -
//! a step behind what has been computed, and smooth at any frame rate.
//! Whatever the application wants of the simulation it sends as a job,
//! run on the simulation's thread before its next step.

use crate::app::Sim;
use crate::physics::{PhysStats, Pose};
use crate::ecs::World;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct BodyPose {
    /// The same from step to step for the same body.
    pub id: u32,
    /// Which thing of the scene it is: that thing's id
    /// ([`voxel_ecs::id::Id`]) - what its file, a save and whatever is
    /// said to the simulation about it call it by. Not `id` above, which
    /// is the body's slot in this world, used again once the body is
    /// gone, and what the renderer's slots and the contacts' keys are
    /// made of. 0: no thing of a scene's - the body is of the
    /// simulation's own making (a piece broken off, something thrown
    /// in); no thing's id is 0.
    ///
    /// Every body says 0 as yet: none is made from a scene's entity
    /// until a scene's things are mirrored into the simulation by id
    /// (docs/design/scene-and-entities.md, step 8).
    pub scene: u64,
    /// Which of the library's models it is.
    pub model: u32,
    pub prev: Pose,
    pub cur: Pose,
    pub asleep: bool,
    /// Its centre of mass from its model's corner (metres), how far it
    /// reaches from there, and what of its model is not there.
    pub com: glam::Vec3,
    pub radius: f32,
    pub cut: crate::physics::Cut,
    /// Some of it may be seen through liquid (see
    /// [`crate::physics::Sleep::wet`]).
    pub wet: bool,
    /// ... and that liquid may be one lying in sheets, which is not in
    /// the world's voxels - or the world's own may be gone from there,
    /// taken by the sheets (see [`crate::physics::Soak::sheet`]): what
    /// of the body is under water is not to be learnt from the world
    /// alone.
    pub sheet: bool,
}

impl BodyPose {
    /// Its pose `alpha` of the way from the last step to this one.
    pub fn at(&self, alpha: f32) -> Pose {
        if self.asleep {
            return self.cur;
        }
        Pose {
            pos: self.prev.pos.lerp(self.cur.pos, alpha as f64),
            rot: self.prev.rot.slerp(self.cur.rot, alpha),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub step: u64,
    pub dt: f32,
    /// When the step was due (it is shown from then on, for `dt`).
    pub at: Option<Instant>,
    pub bodies: Vec<BodyPose>,
    /// The puffs of gas there are (see [`crate::gas`]).
    pub gases: Vec<crate::gas::GasShot>,
    /// The tiles of liquid lying as sheets (see [`crate::sheet`]).
    pub sheets: Vec<crate::sheet::SheetShot>,
    pub stats: PhysStats,
}

impl Snapshot {
    /// How far between its two poses a frame drawn at `now` is.
    pub fn alpha(&self, now: Instant) -> f32 {
        match self.at {
            Some(at) if self.dt > 0.0 => (now.saturating_duration_since(at).as_secs_f32() / self.dt).clamp(0.0, 1.0),
            _ => 1.0,
        }
    }
}

/// A simulation's world has this (as a resource) when it is stepped by
/// the clock, on its own thread ([`SimHandle::spawn`]): what must not
/// keep a step waiting there - the ground of a tile of liquid being
/// asked of the world - goes by it. (Stepped by hand - a test, a run
/// with no window - it has none, and such things wait: the run is then
/// the same every time.)
pub struct RealTime;

/// What the systems run after a step write for the thread to publish.
#[derive(Default)]
pub struct SnapshotOut(pub Snapshot);

type Job = Box<dyn FnOnce(&mut World) + Send>;

pub struct SimHandle {
    jobs: mpsc::Sender<Job>,
    out: Arc<Mutex<Arc<Snapshot>>>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SimHandle {
    /// Start stepping `sim` in real time.
    pub fn spawn(mut sim: Sim) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let out = Arc::new(Mutex::new(Arc::new(Snapshot::default())));
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let (out2, stop2, paused2) = (out.clone(), stop.clone(), paused.clone());
        sim.world.insert_resource(RealTime);
        let thread = std::thread::Builder::new()
            .name("simulation".into())
            .spawn(move || {
                let dt = Duration::from_secs_f32(sim.dt());
                let mut due = Instant::now();
                while !stop2.load(Ordering::Relaxed) {
                    for job in inbox.try_iter() {
                        job(&mut sim.world);
                    }
                    if !paused2.load(Ordering::Relaxed) {
                        // (more than a step late: the next follows this
                        // one at once, and what is shown of the gas need
                        // not be made for this one - `gas::GasHurry`)
                        if sim.world.has_resource::<crate::gas::GasHurry>() {
                            sim.world.insert_resource(crate::gas::GasHurry(Instant::now().saturating_duration_since(due) > dt));
                        }
                        sim.step();
                        let mut snap = sim.world.resource::<SnapshotOut>().0.clone();
                        snap.at = Some(due);
                        *out2.lock().unwrap() = Arc::new(snap);
                    }
                    due += dt;
                    let now = Instant::now();
                    if due > now {
                        std::thread::sleep(due - now);
                    } else if now - due > 4 * dt {
                        // too far behind to catch up: simulated time
                        // slips, the steps stay whole
                        due = now;
                    }
                }
            })
            .expect("simulation thread");
        Self { jobs, out, stop, paused, thread: Some(thread) }
    }

    /// Have `job` run on the simulation's world before its next step.
    pub fn send(&self, job: impl FnOnce(&mut World) + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }

    /// The last finished step.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.out.lock().unwrap().clone()
    }

    pub fn set_paused(&self, on: bool) {
        self.paused.store(on, Ordering::Relaxed);
    }
}

impl Drop for SimHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
