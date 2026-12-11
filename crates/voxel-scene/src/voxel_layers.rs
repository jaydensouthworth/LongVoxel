//! Rules and model references that sit over the generator of a voxel stack.

use crate::key::KeyHasher;
use crate::kinds::{LayerDef, LayerIs, ModelDef, ModelRef, PlacementBy};
use crate::registry::{pack_of, Build, Ground, Registry};
use crate::{RawValue, Stage};
use anyhow::{ensure, Context, Result};
use voxel_engine::place::Composed;

struct Placed<'a> {
    name: &'a str,
    models: Vec<(String, ModelRef)>,
    kind: String,
    with: Box<RawValue>,
}

impl Stage {
    fn placement_layers(&self) -> Result<Vec<Placed<'_>>> {
        let mut placed = Vec::new();
        for (name, layer) in self.defs_of::<LayerDef>()? {
            let LayerIs::Placed {
                models,
                by: PlacementBy::Rule { kind, with },
            } = layer.is
            else {
                continue;
            };
            ensure!(!models.is_empty(), "placement layer {name:?} has no models");
            let mut sets = Vec::with_capacity(models.len());
            for model in models {
                let row = self
                    .defs
                    .get("model")
                    .and_then(|table| table.get(&model))
                    .with_context(|| {
                        format!("placement layer {name:?} names missing model {model:?}")
                    })?;
                sets.push((model, row.to::<ModelDef>()?.from));
            }
            placed.push(Placed {
                name,
                models: sets,
                kind,
                with,
            });
        }
        Ok(placed)
    }

    /// The order of placement layers and their models fixes prefab indices.
    /// Read and hash parameters through the same types their builders use.
    pub(crate) fn hash_placements(&self, reg: &Registry, hash: &mut KeyHasher) -> Result<()> {
        let include_code = |hash: &mut KeyHasher, name: &str| -> Result<()> {
            let pack = reg
                .packs
                .get(pack_of(name))
                .with_context(|| format!("unregistered pack for {name:?}"))?;
            hash.str(name);
            hash.u64(pack.fingerprint);
            Ok(())
        };
        for placed in self.placement_layers()? {
            let rule = reg.rules.get(placed.kind.as_str()).with_context(|| {
                format!(
                    "layer {:?} names unregistered placement rule {:?}",
                    placed.name, placed.kind
                )
            })?;
            include_code(hash, &placed.kind)?;
            hash.u64((rule.key)(&placed.with)?);
            hash.u64(placed.models.len() as u64);
            for (name, ModelRef::Made { by, with }) in placed.models {
                hash.str(&name);
                let maker = reg
                    .model_makers
                    .get(by.as_str())
                    .with_context(|| format!("unregistered model maker {by:?}"))?;
                include_code(hash, &by)?;
                hash.u64((maker.key)(&with)?);
            }
        }
        Ok(())
    }

    /// The near tree and its height queries share the generator instance.
    /// The far tree samples the generator at its own resolution.
    pub(crate) fn place_ground(
        &self,
        mut ground: Ground,
        reg: &Registry,
        build: &Build,
        seed: u64,
    ) -> Result<Ground> {
        let layers = self.placement_layers()?;
        if layers.is_empty() {
            return Ok(ground);
        }
        let block = build.block;
        ensure!(
            block >= 16 && block.count_ones() == 1 && block.trailing_zeros() % 2 == 0,
            "placement block {block} must be a power of four of at least 16 voxels"
        );
        let own = ground.source.instance_block();
        ensure!(
            own == 0 || own == block,
            "generator uses {own}-voxel prefab blocks, placed layers use {block}"
        );
        let mut composed = Composed::over_base(ground.source.clone(), block, seed);
        for placed in layers {
            let mut models = Vec::new();
            for (_, ModelRef::Made { by, with }) in placed.models {
                models.extend(
                    reg.make_models(&by, &with, build)?
                        .into_iter()
                        .map(|(_, model)| model),
                );
            }
            ensure!(
                !models.is_empty(),
                "placement layer {:?} has no models after resolving its makers",
                placed.name
            );
            let rule = reg
                .rules
                .get(placed.kind.as_str())
                .context("unregistered placement rule")?;
            let where_to = (rule.make)(&placed.with, &ground, &models, build)
                .with_context(|| format!("placement layer {:?}", placed.name))?;
            composed = composed.with(models, where_to);
        }
        ground.source = std::sync::Arc::new(composed);
        Ok(ground)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::raw_of;
    use crate::kinds::PlacementBy;
    use crate::{CodeInfo, Layer, Overrides, Project, Scene, Stack};
    use serde::{Deserialize, Serialize};
    use std::path::Path;
    use std::sync::Arc;
    use voxel_engine::place::{Placement, PlacementList, Placements};
    use voxel_engine::source::{Prefab, VoxelSource};

    #[derive(Deserialize, Serialize)]
    struct At([i64; 3]);

    fn one(at: &At, _: &Ground, _: &[Arc<dyn Prefab>], _: &Build) -> Result<Arc<dyn Placements>> {
        Ok(Arc::new(PlacementList::new([Placement {
            model: 0,
            origin: at.0,
        }])))
    }

    #[test]
    fn authored_placement_order_assigns_prefab_ids_and_a_hidden_layer_leaves_the_stack(
    ) -> Result<()> {
        let mut reg = Registry::core();
        reg.pack(
            "fixture",
            CodeInfo {
                version: 1,
                fingerprint: 7,
            },
        );
        reg.rule("fixture:one", one);
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let mut layer = Layer::read(&project.scene("yard"))?;
        let (a, b) = ([16, 640, 16], [48, 640, 16]);
        for (name, material, at) in [("first", "stone", a), ("second", "oak", b)] {
            let model = crate::builtin::BoxAsk {
                size: [16; 3],
                material: material.into(),
            };
            layer.define(
                "model",
                name,
                &ModelDef {
                    from: ModelRef::Made {
                        by: "core:box".into(),
                        with: raw_of(&model)?,
                    },
                },
            )?;
            layer.define(
                "layer",
                name,
                &LayerDef {
                    is: LayerIs::Placed {
                        models: vec![name.into()],
                        by: PlacementBy::Rule {
                            kind: "fixture:one".into(),
                            with: raw_of(&At(at))?,
                        },
                    },
                },
            )?;
        }
        let read = |layer: Layer, over: &Overrides| -> Result<Scene> {
            Scene::of(Stack::open_layer(layer, &reg, over)?, &reg, over)
        };
        let scene = read(layer.clone(), &Overrides::default())?;
        let voxels = scene.voxels()?;
        assert_eq!((voxels.voxel(a), voxels.voxel(b)), (2, 3));
        assert_eq!(voxels.instance_at(a).unwrap().prefab, 0);
        assert_eq!(voxels.instance_at(b).unwrap().prefab, 1);
        let hidden = read(
            layer.clone(),
            &Overrides {
                hide: vec![("layer".into(), "first".into())],
                ..Default::default()
            },
        )?;
        assert_eq!(hidden.voxels()?.voxel(a), 0);
        assert_eq!(hidden.voxels()?.instance_at(b).unwrap().prefab, 0);
        assert_ne!(
            scene.cache_key("near", 0.01),
            hidden.cache_key("near", 0.01)
        );

        let missing = Overrides {
            hide: vec![("model".into(), "first".into())],
            ..Default::default()
        };
        assert!(format!("{:#}", read(layer, &missing).err().unwrap()).contains("missing model"));
        Ok(())
    }
}
