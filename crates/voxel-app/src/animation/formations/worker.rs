//! One fixed tick of lookahead for an authored, input-free preview.
//! There is only one in-flight job. The camera consumes the requested
//! tick, never the most recent one that happened to be ready.
use super::HZ;
use anyhow::{Context, Result};
use std::{
    sync::mpsc::{sync_channel, Receiver, SyncSender},
    thread::JoinHandle,
};
use voxel_scene::crowd::{Crowd, Snapshot};

pub(super) struct Worker {
    jobs: Option<SyncSender<(u64, Snapshot)>>,
    complete: Receiver<Result<Snapshot>>,
    thread: Option<JoinHandle<()>>,
    pub pending: u64,
}

impl Worker {
    pub fn new(units: &Crowd, mut tick: u64) -> Result<Self> {
        let (tx, rx) = sync_channel::<(u64, Snapshot)>(1);
        let (done, complete) = sync_channel(1);
        let mut sim = units.fork_preview();
        let thread = std::thread::Builder::new()
            .name("formation-preview".into())
            .spawn(move || {
                while let Ok((to, mut frame)) = rx.recv() {
                    let result = (|| -> Result<Snapshot> {
                        if to < tick || to - tick > 60 {
                            sim.seek_patrol(to, 1. / HZ)?;
                        } else {
                            for _ in tick..to {
                                sim.step(1. / HZ)?;
                            }
                        }
                        tick = to;
                        frame.capture(&sim);
                        Ok(frame)
                    })();
                    if done.send(result).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            jobs: Some(tx),
            complete,
            thread: Some(thread),
            pending: tick,
        })
    }
    pub fn send(&mut self, to: u64, recycle: Snapshot) -> Result<()> {
        self.jobs
            .as_ref()
            .unwrap()
            .send((to, recycle))
            .map_err(|_| anyhow::anyhow!("crowd worker stopped"))?;
        self.pending = to;
        Ok(())
    }
    pub fn take(&self) -> Result<Snapshot> {
        self.complete.recv().context("crowd worker disconnected")?
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.jobs.take();
        // Only one job can be outstanding and the result slot is bounded
        // to one, so the sender can always finish without a receiver.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
