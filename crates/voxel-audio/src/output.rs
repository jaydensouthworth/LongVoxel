//! The device, asset decoding and mixing live on the audio worker.
use super::{Listener, Mixer, OneShot, Source};
use anyhow::Result;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

#[cfg(target_os = "linux")]
#[path = "pulse.rs"]
mod backend;

#[cfg(not(target_os = "linux"))]
mod backend {
    pub struct Sink;
    impl Sink {
        pub fn open() -> anyhow::Result<Self> {
            anyhow::bail!("native audio output is available on Linux")
        }
        pub fn drain(&self) -> anyhow::Result<()> {
            unreachable!()
        }
        pub fn write(&self, _: &[[f32; 2]]) -> anyhow::Result<()> {
            unreachable!()
        }
    }
}

struct State {
    sources: Arc<[Source]>,
    paused: bool,
}

enum Command {
    Scene(State),
    Trigger(u64),
    Play(OneShot),
}

struct Worker {
    sender: mpsc::Sender<Command>,
    queued: Arc<AtomicUsize>,
    listener: Arc<Mutex<Listener>>,
    last_listener: Listener,
    sources: Arc<[Source]>,
    paused: bool,
    thread: Option<thread::JoinHandle<()>>,
}

/// A silent scene leaves this empty. Active render frames publish a listener pose
/// without waiting for decode, mixing, device I/O or the audio worker.
#[derive(Default)]
pub struct Player {
    worker: Option<Worker>,
}

impl Player {
    /// Retrigger a currently enabled emitter on the device worker.
    pub fn trigger(&self, id: u64) {
        if let Some(worker) = &self.worker {
            let _ = worker.sender.send(Command::Trigger(id));
        }
    }

    /// Submit an overlapping sound to the worker. False means playback
    /// is paused, the worker is absent or its burst budget is full.
    /// The worker resolves the emitter against the last submitted scene.
    pub fn play_one_shot(&self, shot: OneShot) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        if worker.paused || shot.at.is_some_and(|p| !p.is_finite()) {
            return false;
        }
        if worker
            .queued
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 512).then_some(n + 1)
            })
            .is_err()
        {
            return false;
        }
        if worker.sender.send(Command::Play(shot)).is_err() {
            worker.queued.fetch_sub(1, Ordering::Relaxed);
            return false;
        }
        true
    }

    pub fn started(&self) -> bool {
        self.worker.is_some()
    }
    pub fn update(&mut self, sources: &Arc<[Source]>, listener: Listener, paused: bool) {
        if self.worker.is_none() {
            if paused || sources.is_empty() {
                return;
            }
            let (sender, receiver) = mpsc::channel();
            let shared = Arc::new(Mutex::new(listener));
            let audio_listener = shared.clone();
            let queued = Arc::new(AtomicUsize::new(0));
            let pending = queued.clone();
            let thread = thread::Builder::new()
                .name("audio".into())
                .spawn(move || run(receiver, audio_listener, pending));
            let thread = match thread {
                Ok(t) => t,
                Err(e) => {
                    log::error!("starting audio: {e}");
                    return;
                }
            };
            self.worker = Some(Worker {
                sender,
                queued,
                listener: shared,
                last_listener: listener,
                sources: Arc::from([]),
                paused: false,
                thread: Some(thread),
            });
        }
        let worker = self.worker.as_mut().unwrap();
        if worker.last_listener != listener {
            if let Ok(mut pose) = worker.listener.try_lock() {
                *pose = listener;
                worker.last_listener = listener;
            }
        }
        if !Arc::ptr_eq(&worker.sources, sources) || worker.paused != paused {
            worker.sources = sources.clone();
            worker.paused = paused;
            let _ = worker.sender.send(Command::Scene(State {
                sources: sources.clone(),
                paused,
            }));
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            drop(worker.sender);
            if let Some(thread) = worker.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

fn run(
    receiver: mpsc::Receiver<Command>,
    listener: Arc<Mutex<Listener>>,
    queued: Arc<AtomicUsize>,
) {
    let mut mixer = Mixer::default();
    let mut sink = None;
    let mut active = false;
    let mut paused = false;
    let mut loaded: Option<Arc<[Source]>> = None;
    let mut block = [[0.; 2]; 480];
    let mut failed_output = false;
    let mut commands = 0;
    loop {
        // Limit the work before the next block even if many actors
        // trigger sounds while the worker is draining the queue.
        let state = if active && commands >= 512 && !failed_output {
            None
        } else if !active {
            match receiver.recv() {
                Ok(s) => Some(s),
                Err(_) => return,
            }
        } else if failed_output {
            match receiver.recv_timeout(Duration::from_secs(2)) {
                Ok(s) => Some(s),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => return,
            }
        } else {
            match receiver.try_recv() {
                Ok(s) => Some(s),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(_) => return,
            }
        };
        // Apply topology changes in order. A disable followed by re-enable
        // restarts a one-shot even when both arrive within one device block.
        if state.is_some() {
            commands = (commands + 1).min(512);
        } else {
            commands = 0;
        }
        if let Some(Command::Play(shot)) = state {
            queued.fetch_sub(1, Ordering::Relaxed);
            if !paused && mixer.play_one_shot(shot) {
                active = true;
            }
            continue;
        }
        if let Some(Command::Trigger(id)) = state {
            if mixer.trigger(id) && !paused {
                active = true;
            }
            continue;
        }
        if let Some(Command::Scene(state)) = state {
            if loaded
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &state.sources))
            {
                if let Err(e) = mixer.sync_clips(&state.sources, |err| {
                    log::error!("audio clip: {err:#}");
                    Ok(())
                }) {
                    log::error!("audio scene: {e:#}");
                    mixer = Mixer::default();
                    active = false;
                    sink = None;
                    loaded = None;
                    continue;
                }
                loaded = Some(state.sources.clone());
            }
            paused = state.paused;
            active = !paused && mixer.playing();
            if !active {
                sink = None;
            }
            continue;
        }
        if !active {
            continue;
        }
        let result = (|| -> Result<()> {
            if sink.is_none() {
                sink = Some(backend::Sink::open()?);
            }
            let pose = *listener.lock().unwrap();
            mixer.render(pose, &mut block);
            let device = sink.as_ref().unwrap();
            device.write(&block)?;
            if !mixer.playing() {
                device.drain()?;
                active = false;
                sink = None;
            }
            Ok(())
        })();
        match result {
            Ok(()) => failed_output = false,
            Err(e) => {
                if !failed_output {
                    log::warn!("audio output: {e:#}");
                }
                failed_output = true;
                sink = None;
            }
        }
    }
}
