//! Route named animation events to spatial sounds without sampling a rig
//! or loading a file on every update.
use crate::{
    animation::{Animations, Event, Events},
    mesh::Meshes,
    Id,
};
use anyhow::{ensure, Result};
use glam::DVec3;
use std::{collections::BTreeMap, sync::Arc};
use voxel_audio::{Cue, OneShot, Source, RATE};

struct Binding {
    id: u64,
    offset: DVec3,
}
type Bindings = BTreeMap<Id, BTreeMap<Arc<str>, Vec<Binding>>>;

/// A resolved audio table and reusable scratch. Update it with the same
/// source list given to the mixer or device worker.
pub struct MarkerSounds {
    sources: Option<Arc<[Source]>>,
    bindings: Bindings,
    events: Events,
    shots: Vec<OneShot>,
    limit: usize,
}

impl MarkerSounds {
    /// Bound both animation events and sounds produced by a single query.
    pub fn new(limit: usize) -> Self {
        Self {
            sources: None,
            bindings: Bindings::new(),
            events: Events::new(limit),
            shots: Vec::new(),
            limit,
        }
    }

    /// An unchanged scene costs one shared pointer comparison.
    pub fn sync(&mut self, sources: &Arc<[Source]>) {
        if self
            .sources
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, sources))
        {
            return;
        }
        self.sources = Some(sources.clone());
        self.bindings.clear();
        for s in sources.iter() {
            if let Some(Cue::Named {
                owner,
                name,
                offset,
            }) = &s.cue
            {
                self.bindings
                    .entry(Id(*owner))
                    .or_default()
                    .entry(name.clone())
                    .or_default()
                    .push(Binding {
                        id: s.id,
                        offset: *offset,
                    });
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// For games already collecting fixed-tick events. Each matching
    /// emitter produces an independent one-shot, ready to play immediately.
    pub fn shots<'a>(&'a self, event: &Event) -> impl Iterator<Item = OneShot> + 'a {
        route(&self.bindings, event)
    }

    /// Schedule one block from a running animation clock at normal rate.
    /// Delays are relative to the start of this block. The caller can
    /// skip this entirely during pause, scrubbing and camera-only renders.
    pub fn between(
        &mut self,
        from_s: f64,
        to_s: f64,
        voxels: Option<&Animations>,
        meshes: Option<&Meshes>,
    ) -> Result<&[OneShot]> {
        self.shots.clear();
        ensure!(
            from_s.is_finite() && to_s.is_finite() && from_s <= to_s,
            "invalid audio interval"
        );
        if !self.bindings.is_empty() {
            for event in self.events.between(from_s, to_s, voxels, meshes)? {
                let offset = ((event.at_s - from_s) * f64::from(RATE)).round().max(0.);
                ensure!(
                    offset <= f64::from(u32::MAX),
                    "audio cue delay out of range"
                );
                for mut shot in route(&self.bindings, event) {
                    ensure!(
                        self.shots.len() < self.limit,
                        "audio cue limit {} exceeded",
                        self.limit
                    );
                    shot.delay_frames = offset as u32;
                    self.shots.push(shot);
                }
            }
        }
        Ok(&self.shots)
    }
}

fn route<'a>(bindings: &'a Bindings, event: &Event) -> impl Iterator<Item = OneShot> + 'a {
    let root = event.root;
    bindings
        .get(&event.actor)
        .and_then(|map| map.get(event.name.as_ref()))
        .into_iter()
        .flatten()
        .map(move |binding| {
            let at = DVec3::from(root.at)
                + root.rot.as_dquat() * (binding.offset * f64::from(root.scale));
            OneShot {
                id: binding.id,
                at: Some(at),
                delay_frames: 0,
            }
        })
}
