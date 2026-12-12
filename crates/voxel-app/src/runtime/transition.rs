//! Prepare the next scene on a worker, while the current one continues to
//! render. Preparing a scene never grants access to the running game. The
//! typed receipt joins the game's new state to the first frame of the new
//! scene, after the host has installed the renderer and streamer.
use super::*;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
};

/// Select the instance stream for the destination. Shared keeps both
/// copies of the model library resident, even when no units are visible.
/// Instances themselves are always collected anew for the current view.
pub enum ActorSet {
    /// Draw authored formations, if present.
    Scene,
    /// Carry the active game library across the boundary.
    Shared,
    /// Replace the active library with new animation assets.
    Replace(Actors),
}

/// A scene with optional game-controlled instances. Leave cache_dir empty
/// for generated visits whose contents can differ from the authored file.
/// The anchor overrides the initial streaming centre for uncached visits.
pub struct Destination {
    pub scene: Scene,
    pub actors: ActorSet,
    pub cache_dir: Option<PathBuf>,
    pub anchor: Option<[f64; 3]>,
    /// Optional coarser initial cut for an uncached destination. 1 keeps
    /// full fidelity. Streaming uses the requested final density immediately.
    pub initial_bias: f64,
}
impl Destination {
    pub fn new(scene: Scene) -> Self {
        Self {
            scene,
            actors: ActorSet::Scene,
            cache_dir: None,
            anchor: None,
            initial_bias: 1.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loading {
    Generating,
    Uploading { bytes: u64, total: u64 },
    Starting,
}

/// Keep this alongside the old game state. Poll at the start of update.
/// A successful value belongs to the new scene. On error or cancellation
/// the old scene remains active. Callers decide whether to pause play.
#[must_use]
pub struct Arrival<T>(Receiver<Result<T>>);
impl<T> Arrival<T> {
    pub fn poll(&self) -> Option<Result<T>> {
        match self.0.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("scene request is no longer active")))
            }
        }
    }
}

pub(crate) type Accept = Box<dyn FnOnce() + Send>;
pub(crate) type Prepare = Box<dyn FnOnce() -> Result<(Destination, Accept)> + Send>;

pub(crate) struct Request {
    pub prepare: Option<Prepare>,
    failure: Box<dyn FnOnce(anyhow::Error)>,
    pub loading: Loading,
    pub cancelled: bool,
}
impl Request {
    fn new<T: Send + 'static>(
        job: impl FnOnce() -> Result<(Destination, T)> + Send + 'static,
    ) -> (Self, Arrival<T>) {
        let (sender, rx) = mpsc::channel();
        let reject = sender.clone();
        let prepare: Prepare = Box::new(move || {
            let (to, value) = job()?;
            if let ActorSet::Replace(actors) = &to.actors {
                check_actors(Some(actors))?;
            }
            ensure!(
                to.anchor.is_none_or(|a| a.into_iter().all(f64::is_finite)),
                "invalid streaming anchor"
            );
            ensure!(
                to.initial_bias.is_finite() && to.initial_bias >= 1.,
                "invalid initial detail"
            );
            ensure!(
                to.cache_dir.is_none() || (to.initial_bias == 1. && to.anchor.is_none()),
                "custom scene cuts cannot use the authored start cache"
            );
            let accept: Accept = Box::new(move || {
                let _ = sender.send(Ok(value));
            });
            Ok((to, accept))
        });
        (
            Self {
                prepare: Some(prepare),
                failure: Box::new(move |e| {
                    let _ = reject.send(Err(e));
                }),
                loading: Loading::Generating,
                cancelled: false,
            },
            Arrival(rx),
        )
    }
    pub fn fail(self, why: anyhow::Error) {
        (self.failure)(why);
    }
}
pub(super) fn check_actors(actors: Option<&Actors>) -> Result<()> {
    ensure!(
        actors.is_none_or(|a| !a.models.is_empty() && a.capacity > 0),
        "an actor stream needs models and a nonzero capacity"
    );
    Ok(())
}

impl Frame<'_> {
    /// Stage a complete transition. No work on the new scene runs here.
    /// T may hold game-specific controllers, precomputed paths, etc.
    pub fn open_scene<T: Send + 'static>(
        &mut self,
        job: impl FnOnce() -> Result<(Destination, T)> + Send + 'static,
    ) -> Result<Arrival<T>> {
        ensure!(
            self.request.is_none(),
            "a scene transition is already in progress"
        );
        let (request, arrival) = Request::new(job);
        *self.request = Some(request);
        Ok(arrival)
    }
    pub fn loading(&self) -> Option<Loading> {
        self.request.as_ref().map(|r| r.loading)
    }
    pub fn cancel_loading(&mut self) {
        if let Some(r) = self.request.as_mut() {
            r.cancelled = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preparation_error_is_delivered_once() {
        let (mut request, ticket) = Request::new::<()>(|| anyhow::bail!("not a playable place"));
        assert!(ticket.poll().is_none());
        let work = request.prepare.take().unwrap();
        let error = work().err().unwrap();
        // Failure must wait for ownership checks and renderer cleanup.
        assert!(ticket.poll().is_none());
        request.fail(error);
        assert_eq!(
            ticket.poll().unwrap().unwrap_err().to_string(),
            "not a playable place"
        );
    }
    #[test]
    fn cancellation_can_win_while_a_worker_is_still_running() {
        let (mut request, ticket) = Request::new::<usize>(|| unreachable!());
        let prepare = request.prepare.take().unwrap();
        request.fail(anyhow::anyhow!("cancelled"));
        assert_eq!(ticket.poll().unwrap().unwrap_err().to_string(), "cancelled");
        drop(prepare);
    }
}
