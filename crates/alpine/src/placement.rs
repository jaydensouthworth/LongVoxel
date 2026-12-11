//! What the alpine test scene places through the engine's placement
//! layer (`place.rs`): boulders, lying about its slopes.
//!
//! All the scene says of them is here - what a boulder's voxels are, how
//! thickly boulders lie where, and how high the ground is. Where each
//! one lies, how it meets the ground, and what a slope strewn with them
//! looks like from across the valley are the engine's business.

use crate::terrain::{mat, tree_prefabs, AlpineSource, INST_VOX, TREE_GRID_M};
use voxel_engine::place::{chance_of, Placement, Placements, Scatter, Stand, VoxelModel};
use voxel_engine::source::Prefab;
use std::sync::Arc;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use voxel_scene::{Build, Ground};

/// A boulder: a few lumps run together, mossed over on top. `which`
/// makes each its own.
fn boulder(which: u32) -> VoxelModel {
    let roll = |k: u32| chance_of(which as u64 * 1000 + k as u64);
    let size = 22 + (roll(0) * 24.0) as u32; // 1.4 to 2.8 m across
    let tall = 18 + (roll(1) * 16.0) as u32; // 1.1 to 2.1 m, a part of it in the ground
    let lumps: Vec<([f32; 3], [f32; 3])> = (0..4)
        .map(|i| {
            let c = [
                size as f32 * (0.36 + 0.28 * roll(10 + i)),
                tall as f32 * (0.36 + 0.24 * roll(20 + i)),
                size as f32 * (0.36 + 0.28 * roll(30 + i)),
            ];
            let r = [
                size as f32 * (0.24 + 0.12 * roll(40 + i)),
                tall as f32 * (0.30 + 0.10 * roll(50 + i)),
                size as f32 * (0.24 + 0.12 * roll(60 + i)),
            ];
            (c, r)
        })
        .collect();
    let inside = |x: f32, y: f32, z: f32| {
        lumps.iter().any(|(c, r)| {
            let d = [(x - c[0]) / r[0], (y - c[1]) / r[1], (z - c[2]) / r[2]];
            d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 1.0
        })
    };
    VoxelModel::from_fn([size, tall, size], INST_VOX, |x, y, z| {
        let p = [x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5];
        if !inside(p[0], p[1], p[2]) {
            return 0;
        }
        let at = (x as u64) | (y as u64) << 16 | (z as u64) << 32 | (which as u64) << 48;
        // moss on a third of what faces up, in the upper half
        if y > tall / 2 && !inside(p[0], p[1] + 1.0, p[2]) && chance_of(at) < 0.33 {
            return mat::MOSS;
        }
        // rock, veined with paler stone in patches a hand across
        let patch = (x as u64 / 3) | (y as u64 / 2) << 16 | (z as u64 / 3) << 32 | (which as u64) << 48;
        if chance_of(patch ^ 0x57) < 0.22 {
            mat::STONE
        } else {
            mat::ROCK
        }
    })
}


/// The scene's forest, as the placement layer takes it: where the trees
/// stand, and how thickly. (The scene's own rule for that - a tree to a
/// plot of six metres, as the forest's density has it, its kind by the
/// height of the place - stays the scene's; what a tree or a hillside of
/// them is at any size is no longer said here at all.)
struct Forest {
    src: Arc<AlpineSource>,
    /// The widest tree model, metres.
    widest: f64,
}

impl Placements for Forest {
    fn within(&self, min: [i64; 3], max: [i64; 3], out: &mut Vec<Placement>) {
        // a tree's corner is half its width from its axis: the plots a
        // tree with its corner in the box can stand in
        let (x0, z0) = self.src.metres(min[0] as f64, min[2] as f64);
        let (x1, z1) = self.src.metres(max[0] as f64, max[2] as f64);
        // (its axis is within half a metre of where its plot has it, and
        // its corner a whole number of blocks from its axis, to the
        // nearest: a metre either way covers both)
        let pad = 0.5 * self.widest + 1.0;
        let plot = |m: f64| (m / TREE_GRID_M).floor() as i64;
        for gz in plot(z0 - 1.0)..=plot(z1 + pad) {
            for gx in plot(x0 - 1.0)..=plot(x1 + pad) {
                if let Some((model, origin)) = self.src.tree_placement(gx, gz) {
                    if (0..3).all(|a| origin[a] >= min[a] && origin[a] < max[a]) {
                        out.push(Placement { model, origin });
                    }
                }
            }
        }
    }

    fn stand(&self, min: [i64; 2], max: [i64; 2]) -> Option<Stand> {
        let v = self.src.voxel_m();
        let mut st = Stand { per_area: 0.0, models: Vec::new(), ground: [f64::MAX, f64::MIN] };
        let mut shares: [(u32, f32); 3] = [(0, 0.0); 3];
        for (fx, fz) in [(0.5, 0.5), (0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let x = min[0] as f64 + (max[0] - min[0]) as f64 * fx;
            let z = min[1] as f64 + (max[1] - min[1]) as f64 * fz;
            let (mx, mz) = self.src.metres(x, z);
            let (chance, ground, kinds) = self.src.forest_stand(mx, mz);
            st.per_area += chance / 5.0;
            st.ground = [st.ground[0].min(ground / v), st.ground[1].max(ground / v)];
            if (fx, fz) == (0.5, 0.5) {
                shares = kinds;
            }
        }
        let plot = TREE_GRID_M / v;
        st.per_area /= (plot * plot) as f32;
        let slack = st.ground[1] - st.ground[0] + 16.0;
        st.ground = [st.ground[0] - slack, st.ground[1] + slack];
        st.models = shares.iter().filter(|k| k.1 > 0.0).copied().collect();
        Some(st)
    }

    /// Trees are listed while cells are four metres or finer: a single
    /// tree on a slope is where it stands from as far as it can be told
    /// from its neighbours.
    fn list_most(&self) -> i64 {
        256
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct BoulderModels { pub count: u32 }

impl Default for BoulderModels {
    fn default() -> Self { Self { count: 5 } }
}

pub(crate) fn boulder_models(ask: &BoulderModels, build: &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>> {
    ensure!(build.block == INST_VOX, "boulders require {INST_VOX}-voxel placement blocks");
    Ok((0..ask.count).map(|k| (k.to_string(), Arc::new(boulder(k)) as Arc<dyn Prefab>)).collect())
}

pub(crate) fn tree_models(_: &(), build: &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>> {
    ensure!(build.block == INST_VOX, "forest models require {INST_VOX}-voxel placement blocks");
    Ok(tree_prefabs().into_iter().enumerate().map(|(i, prefab)| {
        (crate::terrain::tree_model_name(i), prefab)
    }).collect())
}

fn terrain(ground: &Ground) -> Result<Arc<AlpineSource>> {
    ground.terrain.clone().and_then(crate::ground::as_source).context("this placement rule requires Alpine terrain")
}

pub(crate) fn forest(_: &(), ground: &Ground, models: &[Arc<dyn Prefab>], _: &Build) -> Result<Arc<dyn Placements>> {
    let ground = terrain(ground)?;
    ensure!(models.len() == crate::terrain::TREE_MODEL_COUNT, "forest rule requires the complete tree model set");
    let widest = models.iter().map(|m| m.dims()[0].max(m.dims()[2])).max().unwrap_or(1) as f64
        * INST_VOX as f64 * ground.voxel_m();
    Ok(Arc::new(Forest { src: ground, widest }))
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct BoulderRule {
    seed: u64, plot: i64, sunk: i64, whole_blocks: bool,
    base: f64, high: f64, from_m: f64, over_m: f64, dry_m: f64,
}

impl Default for BoulderRule {
    fn default() -> Self {
        Self { seed: 0xB01D, plot: 6, sunk: 6, whole_blocks: false, base: 0.03, high: 0.22, from_m: 1250.0, over_m: 700.0, dry_m: 0.5 }
    }
}

pub(crate) fn boulders(ask: &BoulderRule, ground: &Ground, models: &[Arc<dyn Prefab>], build: &Build) -> Result<Arc<dyn Placements>> {
    let ask = *ask;
    ensure!(ask.plot > 0 && ask.over_m > 0.0 && [ask.base, ask.high, ask.from_m, ask.over_m, ask.dry_m].iter().all(|v| v.is_finite()),
            "boulder plot and over_m must be positive and all parameters finite");
    let src = terrain(ground)?;
    let v = src.voxel_m();
    let for_density = src.clone();
    let scatter = Scatter {
        memo: Default::default(),
        plot: ask.plot,
        models: (0..models.len() as u32).map(|k| (k, 1.0)).collect(),
        seed: ask.seed,
        density: Box::new(move |x, z| {
            let (mx, mz) = for_density.metres(x, z);
            let h = for_density.height_m(mx, mz, 2.0).0;
            if h < for_density.water_level() + ask.dry_m {
                return 0.0;
            }
            let high = ((h - ask.from_m) / ask.over_m).clamp(0.0, 1.0);
            let open = 1.0 - for_density.forest_density(mx, mz, h).clamp(0.0, 1.0);
            ((ask.base + ask.high * high * high) * open * open) as f32
        }),
        ground: Box::new(move |x, z| {
            let (mx, mz) = src.metres(x, z);
            src.height_m(mx, mz, 0.5).0 / v
        }),
        sunk: ask.sunk,
        whole_blocks: ask.whole_blocks,
        block: build.block,
    };
    Ok(Arc::new(scatter))
}
