//! Put animated voxel parts in the same draw list as simulated bodies.
mod formations;
pub use formations::Formations;
pub(crate) use formations::orders::{Command as MarchCommand, Status as MarchStatus};
use anyhow::Result;
use glam::DVec3;
use voxel_engine::bodies::{BodyInstance, MAX_BODIES, PREFAB_BASE};
use voxel_scene::animation::{ActorKind, Animations, ClipPreview, Piece};
use voxel_scene::mesh::{Meshes, Poses};
use voxel_scene::{Bounds, Id, Scene};

/// Clock, admitted part count and editor-only clip revision.
pub(crate) type PoseStamp = (u64, usize, u64);

#[derive(Default)]
pub struct AnimatedDraw {
    pub actors: Animations,
    pub meshes: Meshes,
    pub formations: Formations,
    pub poses: Poses,
    pub time_override: Option<f64>,
    // After submission these are exactly the limbs admitted to the draw list.
    pieces: Vec<Piece>,
    paused: bool,
    resuming: bool,
    last_seconds: f64,
    played_seconds: f64,
    combined: Vec<BodyInstance>,
    preview: Option<(Id, ActorKind, String, f64)>,
    preview_revision: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub entity: Id,
    pub distance_m: f64,
    pub voxel_part: Option<usize>,
}

impl AnimatedDraw {
    pub fn replace_actors(&mut self, actors: Animations) {
        self.pieces.clear();
        self.actors = actors;
    }

    pub fn set_paused(&mut self, paused: bool) {
        if paused {
            if let Err(err) = self.formations.pause() { log::error!("formation pause failed {err:#}"); }
        }
        self.resuming = self.paused && !paused;
        self.paused = paused;
    }

    /// A paused viewer only advances the pose clock on an explicit step.
    pub(crate) fn step_paused(&mut self, dt: f64) {
        debug_assert!(self.paused);
        self.played_seconds += dt;
    }

    /// Still captures and editor scrubbing do not replay past contacts.
    pub fn sound_time(&self) -> Option<f64> {
        (!self.paused && self.time_override.is_none()).then_some(self.played_seconds)
    }

    /// The clock and admission count of the currently pickable pose. Camera,
    /// authored scene and physics frame changes are tracked by the viewport.
    pub fn editor_pose(&self) -> PoseStamp {
        (
            self.time_override.unwrap_or(self.played_seconds).to_bits(),
            self.pieces.len() + self.poses.frame().joints.len(),
            self.preview_revision,
        )
    }

    fn track_preview(&mut self, preview: Option<ClipPreview<'_>>) {
        match (&mut self.preview, preview) {
            (Some((id, kind, name, t)), Some(p))
                if (*id, *kind, name.as_str()) == (p.entity, p.kind, p.clip) =>
            {
                if *t == p.time_s {
                    return;
                }
                *t = p.time_s;
            }
            (None, None) => return,
            _ => self.preview = preview.map(|p| (p.entity, p.kind, p.clip.to_owned(), p.time_s)),
        }
        self.preview_revision = self.preview_revision.wrapping_add(1);
    }

    /// Walk the current pose once for a box selection, including actors
    /// whose origin is outside the box but whose limbs cross it.
    pub(crate) fn visit_parts(&self, mut visit: impl FnMut(Id, Bounds)) {
        for p in &self.pieces {
            visit(p.entity, p.bounds);
        }
        for (id, b) in self.poses.actor_bounds() {
            visit(id, b);
        }
        let f = &self.formations;
        f.units.visit_envelopes(f.alpha, visit);
    }

    pub fn bounds(&self, id: Id) -> Option<Bounds> {
        match (Animations::bounds(&self.pieces, id), self.poses.bounds(id)) {
            (Some(rig), Some(mesh)) => Some(rig.with(mesh)),
            (rig, mesh) => rig.or(mesh),
        }
    }

    pub fn pick(&self, origin: DVec3, dir: DVec3, reach: f64) -> Result<Option<Hit>> {
        let rig = if self.pieces.is_empty() { None } else {
            self.actors.pick(&self.pieces, origin, dir, reach)?
                .map(|h| Hit {entity: h.entity, distance_m: h.distance_m, voxel_part: Some(h.part)})
        };
        if self.poses.frame().batches.is_empty() { return Ok(rig); }
        let triangle = self.meshes.pick(&self.poses, origin, dir, rig.map_or(reach, |h| h.distance_m))?;
        Ok(triangle.map(|h| Hit {entity: h.entity, distance_m: h.distance_m, voxel_part: None}).or(rig))
    }

    /// Preserve a rig's compiled models when a scene edit moves its parent or root.
    pub fn sync_roots(&mut self, scene: &Scene) {
        let stage = scene.stage();
        for actor in self.meshes.actors_mut() {
            let row = scene.id_text(actor.id).and_then(|id| stage.row(&id.0))
                .filter(|&r| stage.in_use(r) && stage.entities()[r].parts.get("MeshActor").is_some());
            actor.enabled = row.is_some();
            if let Some(row) = row { actor.root = stage.placed(row); }
        }
        for actor in &mut self.actors.actors {
            let row = scene.id_text(actor.id).and_then(|id| stage.row(&id.0))
                .filter(|&r| stage.in_use(r) && stage.entities()[r].parts.get("Animated").is_some());
            if let Some(row) = row {
                let root = stage.placed(row);
                let valid = (root.scale - 1.).abs() < 1e-6;
                if actor.enabled && !valid {
                    log::warn!("{} needs unit world scale to draw its voxel rig", stage.entities()[row].id);
                }
                actor.root = root;
                actor.enabled = valid;
            } else {
                actor.enabled = false;
            }
        }
    }

    pub fn collect_units(&mut self, camera: voxel_engine::types::Camera, size: [u32; 2]) -> Result<()> {
        self.formations.sample(camera, size, self.time_override.unwrap_or(self.played_seconds), !self.paused && self.time_override.is_none())
    }

    pub fn bodies<'a>(
        &'a mut self,
        physics: &'a [BodyInstance],
        static_models: usize,
        camera: DVec3,
        seconds: f64,
    ) -> Result<&'a [BodyInstance]> {
        self.bodies_with_preview(physics, static_models, camera, seconds, None)
    }

    pub fn bodies_with_preview<'a>(
        &'a mut self,
        physics: &'a [BodyInstance],
        static_models: usize,
        camera: DVec3,
        seconds: f64,
        preview: Option<ClipPreview<'_>>,
    ) -> Result<&'a [BodyInstance]> {
        self.track_preview(preview);
        let added = self.actors.models().count();
        if self.actors.actors.is_empty() && added == 0 && self.meshes.actors().is_empty() && !self.formations.any() {
            self.pieces.clear();
            self.poses.clear();
            return Ok(physics);
        }
        if !self.paused && !std::mem::take(&mut self.resuming) {
            self.played_seconds += seconds - self.last_seconds;
        }
        self.last_seconds = seconds;
        let time = self.time_override.unwrap_or(self.played_seconds);
        self.meshes.pose_with_preview(time, camera, &mut self.poses, preview)?;
        if self.actors.actors.is_empty() && added == 0 {
            self.pieces.clear();
            return Ok(physics);
        }
        self.actors.pose_with_preview(time, &mut self.pieces, preview)?;
        self.combined.clear();
        // Dynamic physics models follow the complete static GPU model table.
        let mut occupied = [0u64; MAX_BODIES.div_ceil(64)];
        for mut body in physics.iter().copied() {
            let m = body.model as usize;
            if m >= static_models && m < (PREFAB_BASE as usize) {
                body.model += added as f32;
            }
            let slot = body.slot as usize;
            if slot < MAX_BODIES {
                occupied[slot / 64] |= 1u64 << (slot % 64);
            }
            self.combined.push(body);
        }
        let mut fallback = 0;
        let mut pose_index = 0;
        self.pieces.retain(|p| {
            let index = pose_index;
            pose_index += 1;
            // Physics IDs can alias one light slot. A spare light slot alone
            // does not guarantee that the GPU has room for another instance.
            if self.combined.len() >= MAX_BODIES { return false; }
            let rel = p.joint - camera;
            let radius = (DVec3::from(p.bounds.hi) - DVec3::from(p.bounds.lo)).length() * 0.5;
            if rel.length() > 4000. * radius {
                return false;
            }
            let preferred = MAX_BODIES - 1 - index % MAX_BODIES;
            let slot = if occupied[preferred / 64] & (1 << (preferred % 64)) == 0 {
                preferred
            } else {
                while fallback < MAX_BODIES && occupied[fallback / 64] & (1 << (fallback % 64)) != 0
                {
                    fallback += 1;
                }
                if fallback == MAX_BODIES {
                    return false;
                }
                fallback
            };
            occupied[slot / 64] |= 1 << (slot % 64);
            self.combined.push(BodyInstance {
                pos: rel.as_vec3().to_array(),
                model: (static_models + p.model) as f32,
                rot: p.rotation.as_quat().to_array(),
                com: p.pivot_m.as_vec3().to_array(),
                slot: slot as f32,
                ..BodyInstance::default()
            });
            true
        });
        Ok(&self.combined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, path::Path};
    use voxel_scene::{Overrides, Registry, Scene};

    #[test]
    fn composed_list_preserves_physics_dynamic_and_prefab_model_indices_and_light_slots(
    ) -> Result<()> {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/scenes/walker/walker.scene.ron");
        let scene = Scene::read(&file, &Registry::core(), &Overrides::default())?;
        let mut draw = AnimatedDraw {
            actors: scene.animations()?,
            ..Default::default()
        };
        let body = |model: u32, slot: usize| BodyInstance {
            model: model as f32,
            slot: slot as f32,
            ..Default::default()
        };
        let physical = [
            body(0, MAX_BODIES - 1),
            body(3, 10),
            body(PREFAB_BASE + 2, 11),
        ];
        let count = draw.actors.models().count();
        let far = DVec3::new(204800.03125, 8., -204800.0625);
        draw.actors.actors[0].root.at = far.into();
        let list = draw.bodies(&physical, 2, far, 0.25)?;
        assert_eq!(list.len(), 19);
        assert_eq!(list[0].model, 0.);
        assert_eq!(list[1].model, (3 + count) as f32);
        assert_eq!(list[2].model, (PREFAB_BASE + 2) as f32);
        let used: BTreeSet<_> = list.iter().map(|b| b.slot as usize).collect();
        assert_eq!(used.len(), list.len());
        assert!(list[3..].iter().all(|b| b.model >= 2.
            && b.model < (2 + count) as f32
            && DVec3::from(b.pos.map(f64::from)).length() < 4.));
        let slots: Vec<_> = list[3..].iter().map(|b| b.slot).collect();
        let next = draw.bodies(&physical, 2, far, 1.)?;
        assert_eq!(next[3..].iter().map(|b| b.slot).collect::<Vec<_>>(), slots);
        let actor = draw.actors.actors[0].id;
        assert!(draw.bounds(actor).is_some());
        draw.bodies(&physical, 2, DVec3::ZERO, 2.)?;
        assert!(draw.bounds(actor).is_none());
        let full: Vec<_> = (0..MAX_BODIES).map(|slot| body(0, slot / 2)).collect();
        draw.bodies(&full, 2, far, 3.)?;
        assert!(draw.bounds(actor).is_none());
        assert!(draw.pick(far + 2. * DVec3::Y, -DVec3::Y, 4.)?.is_none());
        // Deleting the last actor retains the rigs for undo. The dynamic
        // physics slot still follows those grids in the shared GPU table.
        draw.actors.actors.clear();
        let list = draw.bodies(&physical, 2, far, 4.)?;
        assert_eq!(list.len(), physical.len());
        assert_eq!(list[1].model, (3 + count) as f32);
        assert_eq!(list[2].model, (PREFAB_BASE + 2) as f32);
        draw.replace_actors(Animations::default());
        assert_eq!(draw.bodies(&physical, 2, far, 5.)?[1].model, 3.);
        Ok(())
    }
}
