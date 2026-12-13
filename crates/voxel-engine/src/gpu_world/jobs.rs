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
    // At most one retired allocation. The renderer has already waited for
    // its last reader. Never retain a scene, streamer or CPU tree with it.
    spare: Option<Box<GpuWorld>>,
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
                spare: None,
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
        if let Some(old) = self.spare.take() {
            let _ = self.sender().send(Work::Retire(old));
        }
        if let Some((tx, h)) = self.thread.take() {
            drop(tx);
            if h.join().is_err() {
                log::error!("world allocation worker failed");
            }
        }
    }
}

impl WorldUpload {
    /// Space available specifically to the *next* replacement. The spare
    /// either serves that request or is released before allocation starts.
    pub fn replacement_budget(gpu: &Gpu) -> Option<u64> {
        let spare = gpu
            .world_jobs
            .as_ref()
            .and_then(|j| j.spare.as_ref())
            .map_or(0, |s| s.bytes());
        gpu.memory_available()
            .map(|free| free.saturating_add(spare))
    }
    /// Start allocating buffers without touching the queue. One request
    /// may be pending on the device. Poll or cancel it before starting more.
    pub fn request(gpu: &mut Gpu, world: World, node_cap: u32, mat_cap: u32) -> Result<()> {
        // Recheck pressure. If another process needed the memory between
        // visits, don't let spare capacity inflate the new world's budget.
        let use_spare = gpu.world_jobs.as_ref().is_some_and(|j| j.spare.is_some())
            && gpu.memory_available().is_some_and(|n| n >= 1 << 30);
        let jobs = Jobs::get(gpu)?;
        anyhow::ensure!(jobs.waiting.is_none(), "world allocation already pending");
        let (tx, rx) = mpsc::channel();
        if let Some(old) = jobs.spare.take() {
            if use_spare
                && old.node_cap >= node_cap
                && old.mat_cap >= mat_cap
                && world.nodes.len() <= old.node_cap as usize
                && world.materials_packed.len() <= old.mat_cap as usize / 4
                && world.normals_packed.len() as u64 * 4 <= old.normals.size
            {
                log::debug!("reusing {} MB of world buffers", old.bytes() / 1_000_000);
                let result = Self::into_buffers(gpu.buffers(), world, *old);
                // Preserve the same poll/cancel contract as a fresh reservation.
                tx.send(result).unwrap_or_else(|_| unreachable!());
                gpu.world_jobs.as_mut().unwrap().waiting = Some(Mutex::new(rx));
                return Ok(());
            }
            // Ordered before the new reservation, even on a small heap.
            if let Err(error) = jobs.sender().send(Work::Retire(old)) {
                error.0.run(gpu.buffers());
                anyhow::bail!("world allocation worker stopped");
            }
        }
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
    /// Once all readers have drained, keep a second set of buffers for
    /// frequent back-and-forth scene changes on devices with ample room.
    /// Ordinary editor rebuilds and very large streaming worlds retire.
    pub fn recycle(self, gpu: &mut Gpu) {
        if self.bytes() <= 1536 << 20
            && gpu
                .memory_available()
                .is_some_and(|free| free >= (1 << 30).max(self.bytes()))
        {
            if let Ok(jobs) = Jobs::get(gpu) {
                if let Some(old) = jobs.spare.replace(Box::new(self)) {
                    old.retire(gpu);
                }
                return;
            }
        }
        self.retire(gpu);
    }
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
