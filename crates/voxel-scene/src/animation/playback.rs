//! The same game clock controls both voxel and skinned actors.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// A requested clip. Its local time is `phase_s` at the instant a
/// transition starts, even if the game clock has been running for hours.
/// Set `speed` to zero to hold a pose, or a negative value to play it
/// backwards. Leaving `looping` unset uses the voxel clip's own setting
/// or repeats a GLB animation. An empty GLB name selects its rest pose.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Playback {
    pub clip: String,
    #[serde(default)]
    pub phase_s: f64,
    #[serde(default = "super::unit_speed")]
    pub speed: f64,
    #[serde(default)]
    pub looping: Option<bool>,
}

impl Playback {
    pub fn new(clip: impl Into<String>) -> Self {
        Self {
            clip: clip.into(),
            phase_s: 0.,
            speed: 1.,
            looping: None,
        }
    }

    // Actor fields use the original scene convention, an offset from
    // the game clock's zero. Convert once, before changing the actor.
    pub(crate) fn aligned(mut self, start_s: f64, duration_s: f64) -> Result<Self> {
        let end = start_s + duration_s;
        ensure!(
            duration_s >= 0.
                && start_s.is_finite()
                && end.is_finite()
                && (duration_s == 0. || end > start_s),
            "invalid transition clock"
        );
        self.phase_s -= start_s * self.speed;
        time(self.phase_s, self.speed, end)?;
        Ok(self)
    }
}

pub(crate) fn time(phase_s: f64, speed: f64, seconds: f64) -> Result<f64> {
    let t = phase_s + speed * seconds;
    ensure!(t.is_finite(), "invalid animation time");
    Ok(t)
}

pub(crate) enum Source<T> {
    // Offset from time zero, like the active actor. The outgoing clip
    // advances at its own speed while the new one fades in.
    Clip(Playback),
    // A single local pose when a transition is interrupted. Capturing
    // this avoids both a jump and an ever-growing stack of sources.
    Frozen(Box<[T]>),
}

pub(crate) struct Fade<T> {
    pub start_s: f64,
    pub duration_s: f64,
    pub source: Source<T>,
}

impl<T> Fade<T> {
    /// At the endpoint the old source no longer needs sampling. Keep
    /// the transition available for backwards scrubbing.
    pub fn active(&self, seconds: f64) -> Option<(&Source<T>, f64)> {
        if seconds >= self.start_s + self.duration_s {
            return None;
        }
        Some((
            &self.source,
            ((seconds - self.start_s) / self.duration_s).clamp(0., 1.),
        ))
    }
}
