//! The simulation on a thread of its own.
//!
//! The renderer never waits for a step. After each one the thread
//! publishes a [`Snapshot`]: where everything was a step ago and where it
//! is now. A frame takes the newest and shows a moment between the two -
//! a step behind what has been computed, and smooth at any frame rate.
//! Whatever the application wants of the simulation it sends as a job,
//! run on the simulation's thread before its next step.

mod pick;
pub use pick::BodyHit;

use crate::app::{Sim, Time};
use crate::physics::{PhysStats, Pose};
use crate::ecs::World;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct BodyPose {
    /// The same from step to step for the same body.
    pub id: u32,
    /// Stable scene entity ID, or zero for a body with no ID component.
    /// All rendered pieces of a soft body carry their owner's scene ID.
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

enum Request {
    Job(Job),
    Pause(bool),
    Step(mpsc::SyncSender<Arc<Snapshot>>),
    Stop,
}

/// Owns the simulation worker and its latest published snapshot.
pub struct SimHandle {
    requests: mpsc::Sender<Request>,
    out: Arc<Mutex<Arc<Snapshot>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SimHandle {
    /// Start stepping `sim` in real time.
    pub fn spawn(sim: Sim) -> Self {
        Self::start(sim, false)
    }

    /// Publish the initial world at its current step, and run subsequent
    /// edits on its thread. Only step_once or resuming advances its clock.
    pub fn spawn_paused(sim: Sim) -> Self {
        Self::start(sim, true)
    }

    fn start(mut sim: Sim, mut paused: bool) -> Self {
        let (requests, inbox) = mpsc::channel::<Request>();
        let out = Arc::new(Mutex::new(Arc::new(Snapshot::default())));
        let published = out.clone();
        if !sim.world.has_resource::<SnapshotOut>() {
            sim.world.insert_resource(SnapshotOut::default());
        }
        let (ready, initialized) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("simulation".into())
            .spawn(move || {
                if paused {
                    sim.world.remove_resource::<RealTime>();
                    hurry(&mut sim, false);
                    sim.extract();
                    publish(&sim, None, &published);
                    let _ = ready.send(());
                } else {
                    sim.world.insert_resource(RealTime);
                }
                let dt = Duration::from_secs_f32(sim.dt());
                let mut due = Instant::now();
                loop {
                    // A running world takes jobs before its next tick. A
                    // paused world wakes for edits, and costs nothing idle.
                    let first = if paused { inbox.recv().ok() } else { None };
                    if paused && first.is_none() {
                        return;
                    }
                    let mut changed = false;
                    for request in first.into_iter().chain(inbox.try_iter()) {
                        match request {
                            Request::Job(job) => {
                                job(&mut sim.world);
                                changed = true;
                            }
                            Request::Pause(on) if paused != on => {
                                paused = on;
                                if on {
                                    sim.world.remove_resource::<RealTime>();
                                    hurry(&mut sim, false);
                                    changed = true;
                                } else {
                                    sim.world.insert_resource(RealTime);
                                    due = Instant::now();
                                }
                            }
                            Request::Pause(_) => {}
                            Request::Step(reply) => {
                                if !paused {
                                    sim.world.remove_resource::<RealTime>();
                                    paused = true;
                                }
                                hurry(&mut sim, false);
                                sim.world.apply_deferred();
                                sim.step();
                                let snap = publish(&sim, None, &published);
                                let _ = reply.send(snap);
                                changed = false;
                            }
                            Request::Stop => return,
                        }
                    }

                    if paused {
                        if changed {
                            sim.extract();
                            publish(&sim, None, &published);
                        }
                        continue;
                    }
                    let now = Instant::now();
                    if now < due {
                        std::thread::park_timeout(due - now);
                        continue;
                    }
                    hurry(&mut sim, now.saturating_duration_since(due) > dt);
                    sim.step();
                    publish(&sim, Some(due), &published);
                    due += dt;
                    let now = Instant::now();
                    if now.saturating_duration_since(due) > 4 * dt {
                        due = now;
                    }
                }
            })
            .expect("simulation thread");
        if paused {
            initialized.recv().expect("simulation stopped before its initial snapshot");
        }
        Self { requests, out, thread: Some(thread) }
    }

    /// Order a world change before the next simulation step. While paused
    /// the updated snapshot is published as soon as queued edits finish.
    pub fn send(&self, job: impl FnOnce(&mut World) + Send + 'static) {
        let _ = self.requests.send(Request::Job(Box::new(job)));
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.out.lock().unwrap().clone()
    }

    pub fn set_paused(&self, on: bool) {
        let _ = self.requests.send(Request::Pause(on));
        self.wake();
    }

    /// Apply preceding jobs, run one fixed step, then stay paused. The
    /// returned snapshot is that step's final pose, ready to inspect.
    pub fn step_once(&self) -> anyhow::Result<Arc<Snapshot>> {
        let (reply, result) = mpsc::sync_channel(1);
        self.requests.send(Request::Step(reply)).map_err(|_| anyhow::anyhow!("simulation thread has stopped"))?;
        self.wake();
        Ok(result.recv()?)
    }

    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

fn hurry(sim: &mut Sim, on: bool) {
    if sim.world.has_resource::<crate::gas::GasHurry>() {
        sim.world.resource_mut::<crate::gas::GasHurry>().0 = on;
    }
}

fn publish(sim: &Sim, at: Option<Instant>, out: &Mutex<Arc<Snapshot>>) -> Arc<Snapshot> {
    let mut snapshot = sim.world.resource::<SnapshotOut>().0.clone();
    let time = sim.world.resource::<Time>();
    snapshot.step = time.step;
    snapshot.dt = time.dt;
    snapshot.at = at;
    let snapshot = Arc::new(snapshot);
    *out.lock().unwrap() = snapshot.clone();
    snapshot
}

impl Drop for SimHandle {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
