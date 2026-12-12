//! Metadata needed to reject invalid inspector edits before publishing
//! a scene. This survives source file removal while an editor holds a GLB.
//! Geometry and joint palettes stay exclusively in the renderer's assets.
use super::{events, source, Asset, MeshActor, Stage};
use crate::animation::RootMotion;
use anyhow::{ensure, Context, Result};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

struct Entry {
    path: PathBuf,
    clips: BTreeMap<String, f64>,
    joints: BTreeMap<String, usize>,
}

#[derive(Default)]
pub(crate) struct Catalog(RefCell<BTreeMap<String, Entry>>);

impl Catalog {
    pub(crate) fn remember(&self, name: &str, path: PathBuf, asset: &Asset) {
        let mut joints = BTreeMap::new();
        for joint in asset.node_names() {
            *joints.entry(joint.to_owned()).or_default() += 1;
        }
        self.0.borrow_mut().insert(
            name.to_owned(),
            Entry {
                path,
                joints,
                clips: asset
                    .clips()
                    .map(|(name, duration)| (name.to_owned(), duration))
                    .collect(),
            },
        );
    }

    pub(crate) fn validate_edits(&self, stage: &Stage) -> Result<()> {
        let mut seen = BTreeSet::new();
        for (row, record) in stage.entities().iter().enumerate() {
            if !stage.in_use(row) {
                continue;
            }
            let Some(actor) = stage.part::<MeshActor>(record)? else {
                continue;
            };
            let name = actor.mesh;
            ensure!(
                actor.phase_s.is_finite() && actor.speed.is_finite(),
                "invalid mesh actor time on {}",
                record.id
            );
            if !seen.contains(&name) {
                let (path, def) = source(stage, &name)?;
                let cached = self
                    .0
                    .borrow()
                    .get(&name)
                    .is_some_and(|entry| entry.path == path);
                if !cached {
                    let asset = Asset::read(&path).with_context(|| {
                        format!("loading mesh {name:?} from {}", path.display())
                    })?;
                    self.remember(&name, path, &asset);
                }
                let catalog = self.0.borrow();
                let entry = &catalog[&name];
                for (clip, markers) in def.markers {
                    let seconds = entry.clips.get(&clip).with_context(|| {
                        format!("markers on unknown clip {clip:?} in mesh {name:?}")
                    })?;
                    events::Track::compile(&clip, *seconds, markers)?;
                }
                seen.insert(name.clone());
            }
            let catalog = self.0.borrow();
            let entry = &catalog[&name];
            ensure!(
                actor.clip.is_empty() || entry.clips.contains_key(&actor.clip),
                "unknown clip {:?} in mesh {name:?}",
                actor.clip
            );
            if let Some(motion) = stage.part::<RootMotion>(record)? {
                let joint = motion.joint;
                let count = entry.joints.get(&joint).with_context(|| {
                    format!("unknown root motion node {joint:?} on {}", record.id)
                })?;
                ensure!(
                    *count == 1,
                    "ambiguous root motion node {joint:?} on {}",
                    record.id
                );
            }
        }
        // Undo can refer to a different file for a name. Keep metadata only
        // for the active library, and compare resolved paths on each change.
        self.0.borrow_mut().retain(|name, _| {
            stage
                .defs
                .get("mesh")
                .is_some_and(|defs| defs.get(name).is_some())
        });
        Ok(())
    }
}
