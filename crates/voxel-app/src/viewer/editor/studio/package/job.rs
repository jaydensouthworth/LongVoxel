//! Copy, open and verify the staged distribution off the render thread.
use anyhow::{ensure, Context, Result};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use voxel_scene::{
    package::{Manifest, PackageOptions, Phase, Progress},
    Project, Registry,
};

pub(super) struct Step {
    pub phase: Phase,
    pub completed: usize,
    pub total: usize,
    pub file: String,
}

pub(super) struct Job {
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<Result<Manifest>>>,
    steps: mpsc::Receiver<Step>,
    pub current: Option<Step>,
    pub path: PathBuf,
    pub verify: bool,
}

impl Job {
    pub fn start(
        project: Project,
        registry: Registry,
        path: PathBuf,
        plan: Option<PackageOptions>,
    ) -> Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, steps) = mpsc::channel();
        let output = path.clone();
        let verify = plan.is_none();
        let worker = thread::Builder::new()
            .name("lv-package".into())
            .spawn(move || {
                let mut previous = None;
                let mut next = Instant::now();
                let report = |progress: Progress<'_>| -> Result<()> {
                    ensure!(!flag.load(Ordering::Relaxed), "Build cancelled");
                    let now = Instant::now();
                    if Some(progress.phase) != previous || now >= next {
                        tx.send(Step {
                            phase: progress.phase,
                            completed: progress.completed,
                            total: progress.total,
                            file: progress.path.to_string_lossy().into_owned(),
                        })
                        .context("Build window closed")?;
                        previous = Some(progress.phase);
                        next = now + Duration::from_millis(50);
                    }
                    Ok(())
                };
                match plan {
                    Some(opts) => project.package_with(&output, &registry, &opts, report),
                    None => Manifest::verify_with(&output, &registry, report),
                }
            })?;
        Ok(Self {
            cancel,
            worker: Some(worker),
            steps,
            current: None,
            path,
            verify,
        })
    }
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(|w| w.is_finished())
    }
    pub fn finish(mut self) -> Result<Manifest> {
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("Build worker stopped"))?
    }
    pub fn poll(&mut self) -> bool {
        if let Some(step) = self.steps.try_iter().last() {
            self.current = Some(step);
            return true;
        }
        false
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        // The document owns this worker. Closing a document or quitting
        // during copying must allow the staging directory guard to run.
        if let Some(worker) = self.worker.take() {
            self.cancel();
            let _ = worker.join();
        }
    }
}
