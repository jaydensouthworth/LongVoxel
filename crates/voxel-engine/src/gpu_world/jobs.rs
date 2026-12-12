//! Queue-free Vulkan work for large scene transitions. The GPU owns
//! the queue of allocation jobs and the sole slot awaiting publication.
//! Only the render thread ever records or submits transfers.
use super::*;
use std::{
    sync::{
        mpsc::{self, Receiver, Sender, TryRecvError},
        Mutex,
    },
    thread::{self, JoinHandle},
};
type Receipt = Receiver<Result<WorldUpload>>;

enum Work {
    Reserve(Box<World>, u32, u32, Sender<Result<WorldUpload>>),
    // Ordered after the corresponding reserve, even if its sender has
    // already published when cancellation happens.
    Discard(Receipt),
    Retire(Box<GpuWorld>),
}
impl Work {
    fn run(self, heap: &Buffers) {
        match self {
            Work::Reserve(source, n, m, tx) => {
                let result = WorldUpload::allocate(heap, *source, n, m);
                if let Err(mpsc::SendError(Ok(upload))) = tx.send(result) {
                    upload.target.release(heap);
                }
            }
            Work::Discard(rx) => {
                if let Ok(Ok(upload)) = rx.recv() {
                    upload.target.release(heap);
                }
            }
            Work::Retire(old) => old.release(heap),
        }
    }
}

pub(crate) struct Jobs {
    // The thread alone owns this sender's receiver. Never detach it
    // while it has access to the Vulkan device.
    thread: Option<(Sender<Work>, JoinHandle<()>)>,
    waiting: Option<Mutex<Receipt>>,
}
impl Jobs {
    fn get(gpu: &mut Gpu) -> Result<&mut Self> {
        if gpu.world_jobs.is_none() {
            let (send, rx) = mpsc::channel::<Work>();
            let heap = gpu.buffers().clone();
            let handle = thread::Builder::new()
                .name("world-buffers".into())
                .spawn(move || {
                    for work in rx {
                        work.run(&heap);
                    }
                })?;
            gpu.world_jobs = Some(Self {
                thread: Some((send, handle)),
                waiting: None,
            });
        }
        Ok(gpu.world_jobs.as_mut().unwrap())
    }
    fn sender(&self) -> &Sender<Work> {
        &self.thread.as_ref().unwrap().0
    }
    fn discard(&mut self) {
        if let Some(rx) = self.waiting.take() {
            let _ = self.sender().send(Work::Discard(rx.into_inner().unwrap()));
        }
    }
}
impl Drop for Jobs {
    fn drop(&mut self) {
        self.discard();
        if let Some((tx, h)) = self.thread.take() {
            drop(tx);
            if h.join().is_err() {
                log::error!("world allocation worker failed");
            }
        }
    }
}

impl WorldUpload {
    /// Start allocating buffers without touching the queue. One request
    /// may be pending on the device. Poll or cancel it before starting more.
    pub fn request(gpu: &mut Gpu, world: World, node_cap: u32, mat_cap: u32) -> Result<()> {
        let jobs = Jobs::get(gpu)?;
        anyhow::ensure!(jobs.waiting.is_none(), "world allocation already pending");
        let (tx, rx) = mpsc::channel();
        jobs.sender()
            .send(Work::Reserve(Box::new(world), node_cap, mat_cap, tx))
            .map_err(|_| anyhow::anyhow!("world allocation worker stopped"))?;
        jobs.waiting = Some(Mutex::new(rx));
        Ok(())
    }
    pub fn poll(gpu: &mut Gpu) -> Result<Option<Self>> {
        let jobs = gpu.world_jobs.as_mut().context("no allocation worker")?;
        let rx = jobs
            .waiting
            .as_mut()
            .context("no pending world allocation")?
            .get_mut()
            .unwrap();
        let answer = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("world allocation worker stopped"))
            }
        };
        jobs.waiting = None;
        answer.map(Some)
    }
    /// The reservation has no submitted work, including when it just completed.
    pub fn cancel_request(gpu: &mut Gpu) {
        if let Some(jobs) = &mut gpu.world_jobs {
            jobs.discard();
        }
    }
}

impl GpuWorld {
    /// Release a superseded world off the render thread. First wait for
    /// all submissions that used it. No later command may reference it.
    pub fn retire(self, gpu: &mut Gpu) {
        if let Ok(jobs) = Jobs::get(gpu) {
            if let Err(error) = jobs.sender().send(Work::Retire(Box::new(self))) {
                error.0.run(gpu.buffers());
            }
        } else {
            self.destroy(gpu)
        }
    }
}
