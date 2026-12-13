//! The device, asset decoding and mixing live on the audio worker.
use super::{Listener, Mixer, OneShot, Source};
use anyhow::Result;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
#[path = "pulse.rs"]
mod backend;

#[cfg(not(target_os = "linux"))]
mod backend {
    pub struct Sink;
    impl Sink {
        pub fn open(_retry: bool) -> anyhow::Result<Self> {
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

/// A single editor preview with its own transport. Never replaces or
/// advances a game's listener, emitters or pending one-shots.
#[derive(Default)]
pub struct Audition {
    player: Player,
    done: Option<mpsc::Receiver<Result<()>>>,
}

impl Audition {
    const CENTER: Listener = Listener {
        at: glam::DVec3::ZERO,
        right: glam::DVec3::X,
    };
    /// Replace any outstanding preview and decode the file on the audio thread.
    pub fn play(&mut self, file: std::path::PathBuf, gain: f32) -> Result<()> {
        let source = Source {
            id: 1,
            file,
            at: glam::DVec3::ZERO,
            gain,
            range_m: 1.,
            looping: false,
            cue: None,
        };
        source.validate()?;
        self.stop();
        let (tx, rx) = mpsc::channel();
        self.player
            .submit(&Arc::from([source]), Self::CENTER, false, Some(tx));
        anyhow::ensure!(self.player.started(), "Cannot start audio worker");
        self.done = Some(rx);
        Ok(())
    }
    /// Send a reset even after drain so replaying the same file starts at zero.
    pub fn stop(&mut self) {
        if self.done.take().is_some() {
            self.player.update(&Arc::from([]), Self::CENTER, true);
        }
    }
    /// Returns once on completion or error. An explicit stop is silent.
    pub fn poll(&mut self) -> Option<Result<()>> {
        let result = match self.done.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(anyhow::anyhow!("Audio worker disconnected")),
        };
        self.stop();
        Some(result)
    }
}

struct State {
    completion: Option<mpsc::Sender<Result<()>>>,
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
        self.submit(sources, listener, paused, None);
    }
    fn submit(
        &mut self,
        sources: &Arc<[Source]>,
        listener: Listener,
        paused: bool,
        completion: Option<mpsc::Sender<Result<()>>>,
    ) {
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
                completion,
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

fn wait_for_retry<T>(
    receiver: &mpsc::Receiver<T>,
    deadline: Instant,
) -> Result<T, mpsc::RecvTimeoutError> {
    let wait = deadline.saturating_duration_since(Instant::now());
    if wait.is_zero() {
        return Err(mpsc::RecvTimeoutError::Timeout);
    }
    receiver.recv_timeout(wait)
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
    let mut retry_at = None;
    let mut completion: Option<mpsc::Sender<Result<()>>> = None;
    let mut commands = 0;
    loop {
        // Limit the work before the next block even if many actors
        // trigger sounds while the worker is draining the queue.
        let state = if active && commands >= 512 && retry_at.is_none() {
            None
        } else if !active {
            match receiver.recv() {
                Ok(s) => Some(s),
                Err(_) => return,
            }
        } else if let Some(deadline) = retry_at {
            // Scene updates and constant one-shots must not continually
            // postpone a lost device's next opportunity to reconnect.
            match wait_for_retry(&receiver, deadline) {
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
            completion = state.completion;
            if completion.is_some() {
                retry_at = None;
            }
            if loaded
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &state.sources))
            {
                if let Err(e) = mixer.sync_clips(&state.sources, |err| {
                    if completion.is_some() {
                        return Err(err);
                    }
                    log::error!("audio clip: {err:#}");
                    Ok(())
                }) {
                    if let Some(done) = completion.take() {
                        let _ = done.send(Err(e));
                    } else {
                        log::error!("audio scene: {e:#}");
                    }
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
                if let Some(done) = completion.take() {
                    let _ = done.send(Ok(()));
                }
                sink = None;
            }
            continue;
        }
        if !active {
            continue;
        }
        let result = (|| -> Result<()> {
            if sink.is_none() {
                sink = Some(backend::Sink::open(retry_at.is_some())?);
            }
            let pose = *listener.lock().unwrap();
            mixer.render(pose, &mut block);
            let device = sink.as_ref().unwrap();
            device.write(&block)?;
            if !mixer.playing() {
                device.drain()?;
                if let Some(done) = completion.take() {
                    let _ = done.send(Ok(()));
                }
                active = false;
                sink = None;
            }
            Ok(())
        })();
        match result {
            Ok(()) => retry_at = None,
            Err(e) => {
                if let Some(done) = completion.take() {
                    // Audition reports device failures immediately. Never replay
                    // an old preview when a device reconnects.
                    let _ = done.send(Err(e));
                    active = false;
                    sink = None;
                    continue;
                }
                if retry_at.is_none() {
                    log::warn!("audio output: {e:#}");
                }
                retry_at = Some(Instant::now() + Duration::from_secs(2));
                sink = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Audition;
    use std::time::{Duration, Instant};

    #[test]
    fn continuous_traffic_cannot_starve_a_device_retry() {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel();
        tx.send(1).unwrap();
        assert_eq!(
            super::wait_for_retry(&rx, Instant::now()),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        assert_eq!(
            super::wait_for_retry(&rx, Instant::now() + Duration::from_secs(1)),
            Ok(1)
        );
        drop(tx);
        assert_eq!(
            super::wait_for_retry(&rx, Instant::now() + Duration::from_secs(1)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn preview_decode_failure_is_observable_and_a_stop_cancels_delivery() -> anyhow::Result<()> {
        let mut player = Audition::default();
        assert!(player.play("missing.wav".into(), f32::NAN).is_err());
        let missing =
            std::env::temp_dir().join(format!("lv-no-preview-{}.wav", std::process::id()));
        for _ in 0..2 {
            player.play(missing.clone(), 0.4)?;
            player.stop();
            assert!(player.poll().is_none());
            player.play(missing.clone(), 0.4)?;
            let start = Instant::now();
            loop {
                if let Some(result) = player.poll() {
                    assert!(result.is_err());
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(())
    }
}
