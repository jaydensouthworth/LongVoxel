//! Put animated voxel parts in the same draw list as simulated bodies.
use anyhow::Result;
use glam::DVec3;
use voxel_engine::bodies::{BodyInstance, MAX_BODIES, PREFAB_BASE};
use voxel_scene::animation::{Animations, Piece};

#[derive(Default)]
pub struct AnimatedDraw {
    pub actors: Animations,
    pub time_override: Option<f64>,
    pieces: Vec<Piece>,
    combined: Vec<BodyInstance>,
}
impl AnimatedDraw {
    pub fn bodies<'a>(
        &'a mut self,
        physics: &'a [BodyInstance],
        static_models: usize,
        camera: DVec3,
        seconds: f64,
    ) -> Result<&'a [BodyInstance]> {
        if self.actors.actors.is_empty() {
            return Ok(physics);
        }
        self.actors
            .pose(self.time_override.unwrap_or(seconds), &mut self.pieces)?;
        self.combined.clear();
        // Dynamic physics models follow the complete static GPU model table.
        let added = self.actors.models().count();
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
        for (index, p) in self.pieces.iter().enumerate() {
            let rel = p.joint - camera;
            let radius = (DVec3::from(p.bounds.hi) - DVec3::from(p.bounds.lo)).length() * 0.5;
            if rel.length() > 4000. * radius {
                continue;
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
                    break;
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
        }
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
        Ok(())
    }
}
