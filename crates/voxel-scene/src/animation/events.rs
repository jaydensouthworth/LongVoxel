//! Query a clip timeline independently of pose sampling. Rendering, picking
//! and rewinding a preview never dispatch game events on their own.
use super::Animations;
use crate::{game::FixedTick, mesh::Meshes, Id};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// An authored point in a clip, in clip-local seconds. A game decides
/// what each name means, including whether to act on reverse crossings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub t: f64,
    pub name: String,
}

/// An entity can carry both kinds of actor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActorKind {
    Voxel,
    Mesh,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub actor: Id,
    pub kind: ActorKind,
    /// The actor's current transform at query time. This can differ
    /// from the authored transform when a game moves its actors.
    pub root: crate::WorldTransform,
    pub clip: Arc<str>,
    pub name: Arc<str>,
    /// Game time at which the crossing occurred.
    pub at_s: f64,
    /// The authored marker time, independent of direction and speed.
    pub local_s: f64,
    /// Zero for a non-repeating clip. Can be negative before cycle zero.
    pub cycle: i64,
    /// True when the interval travels backwards through the clip.
    pub reverse: bool,
    order: usize,
}

/// Reusable scratch for both actor types. Names are shared with the
/// compiled clips, so a warmed-up buffer needs no per-event allocations.
pub struct Events {
    items: Vec<Event>,
    limit: usize,
}

impl Events {
    /// Reject an interval that would produce more than this many events.
    /// Neither an extreme playback speed nor a long seek can force the
    /// caller to process an unbounded number of loops.
    pub fn new(limit: usize) -> Self {
        Self {
            items: Vec::new(),
            limit,
        }
    }

    /// Query consecutive fixed ticks with exactly shared endpoints.
    pub fn for_tick(
        &mut self,
        tick: FixedTick,
        voxels: Option<&Animations>,
        meshes: Option<&Meshes>,
    ) -> Result<&[Event]> {
        ensure!(
            tick.number > 0 && tick.dt.is_finite() && tick.dt > 0.,
            "invalid animation tick"
        );
        self.between(
            (tick.number - 1) as f64 * tick.dt,
            tick.number as f64 * tick.dt,
            voxels,
            meshes,
        )
    }

    /// Exclude the departure time and include the arrival time in either
    /// direction. Equal times, held poses and disabled actors are silent.
    /// A fade hands events to its destination immediately. Query the
    /// outgoing interval before changing playback, as for a pose edit.
    ///
    /// Events are ordered by game time in the direction of travel, then
    /// entity ID, actor kind, cycle in playback order and authored order.
    /// The result is all or nothing. Sampling never changes the actors.
    pub fn between(
        &mut self,
        from_s: f64,
        to_s: f64,
        voxels: Option<&Animations>,
        meshes: Option<&Meshes>,
    ) -> Result<&[Event]> {
        self.items.clear();
        ensure!(
            from_s.is_finite() && to_s.is_finite(),
            "invalid animation interval"
        );
        if from_s != to_s {
            let mut interval = Interval {
                from_s,
                to_s,
                out: self,
            };
            if let Some(actors) = voxels {
                actors.gather_events(&mut interval)?;
            }
            if let Some(actors) = meshes {
                actors.gather_events(&mut interval)?;
            }
            self.items.sort_unstable_by(|a, b| {
                let times = a.at_s.total_cmp(&b.at_s);
                (if from_s < to_s {
                    times
                } else {
                    times.reverse()
                })
                .then_with(|| a.actor.cmp(&b.actor))
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| {
                    if a.reverse {
                        b.cycle.cmp(&a.cycle)
                    } else {
                        a.cycle.cmp(&b.cycle)
                    }
                })
                .then_with(|| a.order.cmp(&b.order))
            });
        }
        Ok(&self.items)
    }
}

pub(crate) struct Interval<'a> {
    from_s: f64,
    to_s: f64,
    out: &'a mut Events,
}

pub(crate) struct Player {
    pub id: Id,
    pub kind: ActorKind,
    pub root: crate::WorldTransform,
    pub phase_s: f64,
    pub speed: f64,
    pub looping: bool,
    pub started_s: Option<f64>,
}

#[derive(Default)]
pub(crate) struct Track {
    clip: Arc<str>,
    duration: f64,
    points: Vec<(f64, Arc<str>)>,
}

impl Track {
    pub fn compile(clip: &str, duration: f64, markers: Vec<Marker>) -> Result<Self> {
        let mut points = Vec::with_capacity(markers.len());
        let mut last = 0.;
        for marker in markers {
            ensure!(
                !marker.name.trim().is_empty()
                    && marker.t.is_finite()
                    && marker.t >= last
                    && marker.t <= duration,
                "invalid or unordered marker {:?} at {} s in clip {clip:?} ({duration} s)",
                marker.name,
                marker.t
            );
            last = marker.t;
            points.push((marker.t, Arc::from(marker.name)));
        }
        Ok(Self {
            clip: Arc::from(clip),
            duration,
            points,
        })
    }

    pub fn gather(&self, interval: &mut Interval<'_>, actor: Player) -> Result<()> {
        if self.points.is_empty() || actor.speed == 0. || self.duration == 0. {
            return Ok(());
        }
        let start = actor.started_s.unwrap_or(f64::NEG_INFINITY);
        if interval.from_s.max(interval.to_s) < start {
            return Ok(());
        }
        let include_start = interval.from_s < start;
        let local = |t: f64| super::playback::time(actor.phase_s, actor.speed, t.max(start));
        let a = local(interval.from_s)?;
        let b = local(interval.to_s)?;
        if a == b && !include_start {
            return Ok(());
        }
        let reverse = (interval.to_s < interval.from_s) != (actor.speed < 0.);
        let (low, high) = if reverse { (b, a) } else { (a, b) };
        let out = &mut interval.out;
        let (first, last) = if actor.looping {
            let start = (low / self.duration).floor();
            let end = (high / self.duration).floor();
            // Beyond this the game clock cannot distinguish cycle numbers.
            ensure!(
                start.abs() < (1u64 << 52) as f64 && end.abs() < (1u64 << 52) as f64,
                "animation cycle outside the exact clock range"
            );
            // Every intervening whole cycle contributes all markers.
            // Include the cycles on either side for boundary rounding
            // and the end marker of the preceding cycle.
            let free = out.limit - out.items.len();
            ensure!(
                (end as i64 - start as i64) as u64
                    <= (free / self.points.len()).saturating_add(1) as u64,
                "animation event limit {} exceeded",
                out.limit
            );
            (start as i64 - 1, end as i64 + 1)
        } else {
            (0, 0)
        };
        for cycle in first..=last {
            let base = cycle as f64 * self.duration;
            let next = (cycle + 1) as f64 * self.duration;
            if next < low || base > high {
                continue;
            }
            // Use exactly the same instant for the end of one cycle
            // and the start of the next, even for a fractional period.
            let at = |t| if t == self.duration { next } else { base + t };
            let lo = self.points.partition_point(|&(t, _)| {
                if reverse || include_start {
                    at(t) < low
                } else {
                    at(t) <= low
                }
            });
            let hi = self.points.partition_point(|&(t, _)| {
                if reverse && !include_start {
                    at(t) < high
                } else {
                    at(t) <= high
                }
            });
            for order in lo..hi {
                let (t, name) = &self.points[order];
                let game_s = (at(*t) - actor.phase_s) / actor.speed;
                ensure!(
                    out.items.len() < out.limit,
                    "animation event limit {} exceeded",
                    out.limit
                );
                ensure!(game_s.is_finite(), "animation event time overflow");
                out.items.push(Event {
                    actor: actor.id,
                    kind: actor.kind,
                    root: actor.root,
                    clip: self.clip.clone(),
                    name: name.clone(),
                    at_s: if game_s == 0. { 0. } else { game_s },
                    local_s: *t,
                    cycle,
                    reverse,
                    order,
                });
            }
        }
        Ok(())
    }
}
