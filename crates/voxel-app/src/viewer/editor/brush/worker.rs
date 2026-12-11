//! The viewport owns one lazy thread. While it casts one exact ray the
//! mailbox holds only the newest pending ray and the newest result.
use anyhow::{Context, Result};
use glam::DVec3;
use std::sync::{Arc, Condvar, Mutex};
use voxel_engine::{
    edit::Edited,
    ray::{cast_surface, VoxelHit},
};

pub(super) struct Ray {
    pub source: Arc<Edited>,
    pub eye: DVec3,
    pub dir: DVec3,
    pub reach: f64,
    pub unit: f64,
}
type Hit = Result<Option<VoxelHit<()>>>;

#[derive(Default)]
struct Mail {
    ticket: u64,
    pending: Option<Ray>,
    result: Option<Hit>,
    stop: bool,
}

pub(in super::super) struct Worker {
    inbox: Arc<(Mutex<Mail>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    pub(super) fn start() -> Result<Self> {
        let inbox = Arc::new((Mutex::new(Mail::default()), Condvar::new()));
        let job = inbox.clone();
        let thread = std::thread::Builder::new()
            .name("voxel-brush-ray".into())
            .spawn(move || {
                let (lock, wake) = &*job;
                loop {
                    let (ticket, ray) = {
                        let state = lock.lock().unwrap();
                        let mut state = wake
                            .wait_while(state, |s| !s.stop && s.pending.is_none())
                            .unwrap();
                        if state.stop {
                            return;
                        }
                        (state.ticket, state.pending.take().unwrap())
                    };
                    let result =
                        cast_surface(ray.source.as_ref(), ray.eye, ray.dir, ray.reach, ray.unit);
                    let mut state = lock.lock().unwrap();
                    if state.ticket == ticket {
                        state.result = Some(result);
                    }
                }
            })
            .context("starting voxel brush preview worker")?;
        Ok(Self {
            inbox,
            thread: Some(thread),
        })
    }

    pub(super) fn submit(&self, ray: Ray) -> u64 {
        let (lock, wake) = &*self.inbox;
        let mut state = lock.lock().unwrap();
        state.ticket = state.ticket.wrapping_add(1);
        state.pending = Some(ray);
        state.result = None;
        wake.notify_one();
        state.ticket
    }

    pub(super) fn take(&self, ticket: u64) -> Option<Hit> {
        let mut state = self.inbox.0.lock().unwrap();
        if state.ticket == ticket {
            state.result.take()
        } else {
            None
        }
    }

    pub(super) fn cancel(&self) {
        let mut state = self.inbox.0.lock().unwrap();
        state.ticket = state.ticket.wrapping_add(1);
        state.pending = None;
        state.result = None;
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let (lock, wake) = &*self.inbox;
        lock.lock().unwrap().stop = true;
        wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use voxel_engine::source::{RegionClass, VoxelSource};

    struct Gate {
        started: mpsc::Sender<()>,
        resume: Mutex<mpsc::Receiver<()>>,
        casts: AtomicUsize,
    }

    impl VoxelSource for Gate {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            RegionClass::Mixed
        }
        fn sample_block(&self, _: [i64; 3], _: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            if self.casts.fetch_add(1, Ordering::Relaxed) == 0 {
                self.started.send(()).unwrap();
                self.resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
            }
            mats.fill(1);
            u64::MAX
        }
    }

    #[test]
    fn a_busy_worker_discards_replaced_and_cancelled_rays() -> Result<()> {
        let (started, entered) = mpsc::channel();
        let (resume, proceed) = mpsc::channel();
        let gate = Arc::new(Gate {
            started,
            resume: Mutex::new(proceed),
            casts: AtomicUsize::new(0),
        });
        let source = Arc::new(Edited::new(gate.clone()));
        let worker = Worker::start()?;
        let submit = |x: i64| {
            worker.submit(Ray {
                source: source.clone(),
                eye: DVec3::new(x as f64 + 0.5, 0.5, 0.5),
                dir: DVec3::Y,
                reach: 1.,
                unit: 1.,
            })
        };
        let first = submit(0);
        entered.recv_timeout(Duration::from_secs(3))?;
        for i in 1..100 {
            submit(i);
        }
        worker.cancel();
        let latest = submit(100);
        resume.send(())?;
        let start = Instant::now();
        loop {
            if let Some(result) = worker.take(latest) {
                assert_eq!(result?.unwrap().voxel, [100, 0, 0]);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::yield_now();
        }
        assert!(worker.take(first).is_none());
        assert_eq!(gate.casts.load(Ordering::Relaxed), 2);
        Ok(())
    }
}
