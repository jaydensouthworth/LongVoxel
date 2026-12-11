//! Alpine's registered ground generator and terrain queries.
use crate::AlpineSource;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use voxel_scene::{Build, Ground, Scene, Terrain, Tree};

pub(crate) const GROUND: &str = "alpine:ground";

impl Terrain for AlpineSource {
    fn height_m(&self, x: f64, z: f64, step_m: f64) -> f64 {
        AlpineSource::height_m(self, x, z, step_m).0
    }
}

pub(crate) fn as_source(terrain: Arc<dyn Terrain>) -> Option<Arc<AlpineSource>> {
    let any: Arc<dyn std::any::Any + Send + Sync> = terrain;
    any.downcast().ok()
}

/// Authored terrain; the diagnostic intrinsic forest can also be viewed alone.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct GroundAsk {
    pub(crate) seed: i32,
    pub(crate) water_level_m: f64,
    pub(crate) own_forest: bool,
}

impl Default for GroundAsk {
    fn default() -> Self {
        Self { seed: 1337, water_level_m: crate::terrain::LAKE_LEVEL_M, own_forest: false }
    }
}

/// The source used by both the tree and the placement rules.
pub(crate) fn ground(ask: &GroundAsk, tree: &Tree, build: &Build) -> Result<Ground> {
    ensure!(ask.water_level_m.is_finite(), "{GROUND}: water_level_m must be finite");
    let original = crate::terrain::materials();
    for id in 1..original.len() {
        let name = original.name(id as u8);
        ensure!(build.materials.name(id as u8) == name, "{GROUND} requires material {id} to be {name:?}");
    }
    if tree.far {
        let far = AlpineSource::with_voxel_size(ask.seed as u64, tree.voxel_m)
            .with_water_level(ask.water_level_m)
            .with_origin_offset(tree.origin_m[0], tree.origin_m[2]);
        return Ok(Ground { source: Arc::new(far), terrain: None });
    }
    let source = AlpineSource::new(ask.seed as u64).with_water_level(ask.water_level_m);
    let source = Arc::new(if ask.own_forest { source } else { source.ground_only() });
    Ok(Ground { source: source.clone(), terrain: Some(source) })
}

/// The alpine-specific probes ask the same source the voxel generator uses.
pub fn source(scene: &Scene) -> Result<Option<Arc<AlpineSource>>> {
    Ok(scene.terrain()?.and_then(as_source))
}

