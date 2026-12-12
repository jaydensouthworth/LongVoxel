//! One fixed tick of lookahead for authored previews and live orders.
//! There is only one in-flight job. The camera consumes the requested
//! tick, never the most recent one that happened to be ready.
use super::{
    orders::{Command, Director, Status},
    HZ,
};
use anyhow::{Context, Result};
use std::{
    sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError},
    thread::JoinHandle,
};
use voxel_scene::crowd::{Crowd, Snapshot};

struct Job {
    to: u64,
    frame: Snapshot,
    commands: Vec<Command>,
}
pub(super) struct Worker {
    jobs: Option<SyncSender<Job>>,
    complete: Receiver<Result<(Snapshot, Status)>>,
    thread: Option<JoinHandle<()>>,
    pub pending: u64,
}

impl Worker {
    pub fn new(units: &Crowd, mut tick: u64) -> Result<Self> {
        let (tx, rx) = sync_channel::<Job>(1);
        let (done, complete) = sync_channel(1);
        let mut sim = units.fork_preview();
        let thread = std::thread::Builder::new()
            .name("formation-preview".into())
            .spawn(move || {
                let mut director = Director::default();
                let mut interactive = false;
                let mut logged = None;
                while let Ok(Job {
                    to,
                    mut frame,
                    commands,
                }) = rx.recv()
                {
                    let result = (|| -> Result<(Snapshot, Status)> {
                        interactive |= !commands.is_empty();
                        let mut input = commands.into_iter();
                        if !interactive && (to < tick || to - tick > 60) {
                            sim.seek_patrol(to, 1. / HZ)?;
                        } else {
                            for _ in tick..to {
                                if interactive {
                                    director.tick(&mut sim, input.by_ref())?;
                                }
                                sim.step(1. / HZ)?;
                            }
                        }
                        tick = to;
                        frame.capture(&sim);
                        let mut status = director.status.clone();
                        let slots = frame.arrivals();
                        status.arrivals = slots;
                        if logged != Some(status.id)
                            && status.total > 0
                            && status.pending == 0
                            && slots.assigned == status.total
                            && slots.arrived == slots.assigned
                        {
                            log::info!(
                                "orders: #{} all {} at their slots on tick {}",
                                status.id,
                                slots.arrived,
                                tick
                            );
                            logged = Some(status.id);
                        }
                        Ok((frame, status))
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
    pub fn send(&mut self, to: u64, recycle: Snapshot, commands: Vec<Command>) -> Result<()> {
        self.jobs
            .as_ref()
            .unwrap()
            .send(Job {
                to,
                frame: recycle,
                commands,
            })
            .map_err(|_| anyhow::anyhow!("crowd worker stopped"))?;
        self.pending = to;
        Ok(())
    }
    pub fn try_take(&self) -> Result<Option<(Snapshot, Status)>> {
        match self.complete.try_recv() {
            Ok(result) => result.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => anyhow::bail!("crowd worker disconnected"),
        }
    }
    pub fn take(&self) -> Result<(Snapshot, Status)> {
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
