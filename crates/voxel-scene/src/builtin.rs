//! The engine's own registered code, as pack "core": what a scene can be
//! made of with no game's code at all.
//!
//! This file's text is the pack's fingerprint: change what `core:flat`
//! answers and the worlds cached of it are built again.

use crate::kinds::{Air, LayerDef, MaterialDef, Spawn, Sun, Transform, View, WorldDef};
use crate::registry::{Build, CodeInfo, Ground, Registry, Terrain, Tree};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use voxel_engine::place::VoxelModel;
use voxel_engine::source::{Prefab, RegionClass, VoxelSource};

pub(crate) fn register(reg: &mut Registry) {
    reg.pack("core", CodeInfo { version: 1, fingerprint: fingerprint() });
    reg.def::<WorldDef>();
    reg.def::<LayerDef>();
    reg.def::<crate::kinds::ModelDef>();
    reg.def::<MaterialDef>();
    reg.part::<Transform>();
    reg.part::<Sun>();
    reg.part::<Air>();
    reg.part::<View>();
    reg.part::<Spawn>();
    reg.generator::<FlatAsk>("core:flat", flat);
    reg.models::<BoxAsk>("core:box", a_box);
    reg.models::<BallAsk>("core:ball", a_ball);
}

/// FNV-1a of this file.
pub(crate) fn fingerprint() -> u64 {
    include_str!("builtin.rs").bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// `core:flat`: level ground - `surface` to `depth_m` under its top, and
/// `under` from there down without end.
///
/// Drawn as the test scene's ground is, and for its reason: a shell a few
/// cells thick and hollow under that, with what is really there said
/// apart (`buried`), for whatever rests on the ground or digs into it.
/// Nothing can see below the shell, and the cells under it would be most
/// of the tree. (Drawn solid all the way down it was also the wrong
/// colour: the engine makes one block of sixty-four solid ones, of the
/// material most of them are, and half a metre of turf on a world of
/// stone, its top on a block's face, was a plain of stone.)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FlatAsk {
    /// How high the ground's top is, metres.
    pub top_m: f64,
    /// The material on top, by name.
    pub surface: String,
    pub depth_m: f64,
    /// The material beneath (none said: the surface's, all the way down).
    pub under: String,
}

impl Default for FlatAsk {
    fn default() -> Self {
        Self { top_m: 32.0, surface: String::new(), depth_m: 0.5, under: String::new() }
    }
}

/// How many cells deep the ground is drawn, at whatever size its cells
/// are. (Each coarser shell holds every finer one: a block with nothing
/// drawn in it has nothing drawn in it at any finer size.)
const SHELL_CELLS: i64 = 3;

/// Level ground, in one tree's voxels.
struct Flat {
    /// The first layer of voxels with nothing in it.
    top: i64,
    /// The lowest layer of the surface's material.
    skin: i64,
    surface: u8,
    under: u8,
    top_m: f64,
}

fn flat(ask: &FlatAsk, tree: &Tree, build: &Build) -> Result<Ground> {
    ensure!(!ask.surface.is_empty(), "core:flat: no surface material is named");
    ensure!(ask.top_m.is_finite() && ask.depth_m.is_finite() && ask.depth_m >= 0.,
        "core:flat: use a finite height and a non-negative finite depth");
    ensure!(ask.top_m.abs() + ask.depth_m < i64::MAX as f64 * tree.voxel_m * 0.5,
        "core:flat: height or depth exceeds the signed voxel range");
    let surface = build.material(&ask.surface)?;
    let under = if ask.under.is_empty() { surface } else { build.material(&ask.under)? };
    // (to whole voxels of this tree, so that the two trees of one world
    // agree on where the top is as nearly as their voxels allow)
    let top = ((ask.top_m - tree.origin_m[1]) / tree.voxel_m).round() as i64;
    let deep = (ask.depth_m / tree.voxel_m).round() as i64;
    let ground = Arc::new(Flat { top, skin: top - deep, surface, under, top_m: ask.top_m });
    Ok(Ground { source: ground.clone(), terrain: Some(ground) })
}

impl Flat {
    /// What a cell from `y0` up, `size` high, is made of: the material of
    /// the highest voxel of ground in it. None: it is over the ground.
    fn cell(&self, y0: i64, size: i64) -> Option<u8> {
        (y0 < self.top).then(|| if (y0 + size).min(self.top) > self.skin { self.surface } else { self.under })
    }

    /// Is anything drawn in the block of four cells of `cell` from `y0`
    /// up? Not over the ground, and not under the shell: whole blocks
    /// only, since a block half hollow costs more than a solid one.
    fn drawn(&self, y0: i64, cell: i64) -> bool {
        y0 < self.top && y0 + 4 * cell > self.top - SHELL_CELLS * cell
    }

    /// A layer of a block's sixteen cells, all of one material.
    fn layer(y: i64, material: u8, mats: &mut [u8; 64]) -> u64 {
        for zx in 0..16 {
            mats[((zx & 3) + 4 * y + 16 * (zx >> 2)) as usize] = material;
        }
        0x000f_000f_000f_000f << (4 * y)
    }
}

impl VoxelSource for Flat {
    fn classify(&self, origin: [i64; 3], size: i64) -> RegionClass {
        // (as one block, and so as any finer blocks within it: nothing
        // is drawn. Never solid: a shell has no block that is.)
        if self.drawn(origin[1], (size / 4).max(1)) {
            RegionClass::Mixed
        } else {
            RegionClass::Empty
        }
    }

    fn child_mask(&self, origin: [i64; 3], size: i64) -> u64 {
        // (the layers of children that have anything drawn in them)
        let child = size / 4;
        (0..4).filter(|y| self.drawn(origin[1] + y * child, (child / 4).max(1))).fold(0u64, |mask, y| mask | 0x000f_000f_000f_000f << (4 * y))
    }

    fn sample_block(&self, origin: [i64; 3], cell: i64, mats: &mut [u8; 64], _normal: &mut [f32; 3]) -> u64 {
        if !self.drawn(origin[1], cell) {
            return 0;
        }
        // (a cell any of which is ground is ground. The normal is left
        // as it was handed over: up.)
        let mut mask = 0u64;
        for y in 0..4i64 {
            if let Some(material) = self.cell(origin[1] + y * cell, cell) {
                mask |= Self::layer(y, material, mats);
            }
        }
        mask
    }

    fn buried(&self, origin: [i64; 3], cell: i64, mats: &mut [u8; 64]) -> u64 {
        // (what is there, drawn or not: a cell whose middle is in the ground)
        let mut mask = 0u64;
        for y in 0..4i64 {
            let y0 = origin[1] + y * cell;
            if 2 * y0 + cell < 2 * self.top {
                mask |= Self::layer(y, self.cell(y0, cell).unwrap_or(self.under), mats);
            }
        }
        mask
    }
}

impl Terrain for Flat {
    fn height_m(&self, _x: f64, _z: f64, _step_m: f64) -> f64 {
        self.top_m
    }
}

/// `core:box`: a model that is a box of one material; `size` in voxels.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BoxAsk {
    pub size: [u32; 3],
    pub material: String,
}

fn a_box(ask: &BoxAsk, build: &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>> {
    ensure!(ask.size.iter().all(|&s| s > 0), "core:box: a box of {:?} voxels", ask.size);
    ensure!(build.block >= 16, "core:box: models are placed in the world's blocks, and it has none ({})", build.block);
    let material = build.material(&ask.material)?;
    let model: Arc<dyn Prefab> = Arc::new(VoxelModel::try_from_fn(ask.size, build.block, |_, _, _| material)?);
    // (one model, which has no name of its own beside its row's)
    Ok(vec![(String::new(), model)])
}

/// Radius in true voxels. The ball sits on its base pivot.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BallAsk {
    pub radius: f64,
    pub material: String,
}

fn a_ball(ask: &BallAsk, build: &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>> {
    let edge = (2. * ask.radius).ceil();
    ensure!(ask.radius.is_finite() && ask.radius > 0. && edge <= f64::from(u32::MAX), "invalid core:ball radius {}", ask.radius);
    let mat = build.material(&ask.material)?;
    let model = VoxelModel::try_from_fn([edge as u32; 3], build.block, |x, y, z| {
        let r2 = [x, y, z].map(|v| (f64::from(v) + 0.5 - edge / 2.).powi(2)).iter().sum::<f64>();
        if r2 <= ask.radius.powi(2) { mat } else { 0 }
    })?;
    Ok(vec![(String::new(), Arc::new(model))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::raw;
    use voxel_engine::material::{Material, MaterialRegistry};

    fn materials() -> MaterialRegistry {
        let mut m = MaterialRegistry::new();
        m.set(1, "turf", Material::foliage([0.1, 0.2, 0.05], 0.3, 0.3));
        m.set(2, "stone", Material::hard([0.3, 0.3, 0.3], 0.2, 0.2));
        m
    }

    fn ground(with: &str, voxel_m: f64) -> Arc<dyn VoxelSource + Send + Sync> {
        let m = materials();
        let build = Build { materials: &m, block: 16, anchor: None, content: &[] };
        let reg = Registry::core();
        let tree = Tree { voxel_m, origin_m: [0.0; 3], far: false };
        (reg.generators["core:flat"].make)(&raw(with).unwrap(), &tree, &build).unwrap().source
    }

    /// The flat ground voxel by voxel - what is drawn of it, and what is
    /// there - and that every coarser view of it is one the engine's
    /// contract allows: a region said to be empty has nothing drawn in it
    /// at any size, a block with nothing drawn in it has nothing drawn in
    /// it at any finer size, and a cell is filled if anything in it is.
    #[test]
    fn flat_ground_is_level_and_says_so_at_every_size() {
        let g = ground("(top_m: 2.0, surface: \"turf\", depth_m: 0.5, under: \"stone\")", 0.0625);
        // top at 32 voxels, turf from 24; what a block of `cell`s at `y0` holds, layer by layer
        let block = |y0: i64, cell: i64, buried: bool| -> [u8; 4] {
            let (mut mats, mut n) = ([0u8; 64], [0f32; 3]);
            let mask = if buried { g.buried([8, y0, 12], cell, &mut mats) } else { g.sample_block([8, y0, 12], cell, &mut mats, &mut n) };
            // (level ground: every layer is all or nothing, and of one material)
            [0, 1, 2, 3].map(|y| {
                let layer = (mask >> (4 * y)) & 0x000f_000f_000f_000f;
                assert!(layer == 0 || layer == 0x000f_000f_000f_000f);
                let m = mats[4 * y + 1 + 16 * 2];
                assert!(layer == 0 || (0..16).all(|zx| mats[(zx & 3) + 4 * y + 16 * (zx >> 2)] == m));
                if layer == 0 { 0 } else { m }
            })
        };
        let voxel = |y: i64, buried: bool| block(y.div_euclid(4) * 4, 1, buried)[y.rem_euclid(4) as usize];
        // drawn: the top block of voxels, whole, and nothing under it
        assert_eq!([27, 28, 31, 32].map(|y| voxel(y, false)), [0, 1, 1, 0]);
        // there: turf for its half metre, and stone as deep as anyone digs
        assert_eq!([-400, 0, 23, 24, 27, 31, 32, 200].map(|y| voxel(y, true)), [2, 2, 2, 1, 1, 1, 0, 0]);
        // (what is drawn is there, and is what is there)
        for y in -64..64 {
            assert!(voxel(y, false) == 0 || voxel(y, false) == voxel(y, true), "voxel {y}");
        }

        for cell in [1i64, 4, 16, 64] {
            let size = 4 * cell;
            for y0 in (-1024..1024).step_by(size as usize) {
                let here = block(y0, cell, false);
                // the blocks of finer cells within this one, each as (where, layers)
                let finer: Vec<(i64, [u8; 4])> = if cell == 1 { Vec::new() } else { (0..4).map(|k| (y0 + k * cell, block(y0 + k * cell, cell / 4, false))).collect() };
                for (k, (_, within)) in finer.iter().enumerate() {
                    // a cell is filled if anything in it is, at the next finer size
                    assert!(here[k] != 0 || *within == [0; 4], "cells of {cell} at {y0}, cell {k}");
                }
                if size > 4 {
                    let empty = g.classify([0, y0, 64], size) == RegionClass::Empty;
                    assert_eq!(empty, here == [0; 4], "{size} at {y0}");
                    let may_hold = g.child_mask([0, y0, 64], size);
                    for (k, (at, _)) in finer.iter().enumerate() {
                        let (child_may, child_empty): (bool, bool) = ((may_hold >> (4 * k)) & 1 != 0, g.classify([0, *at, 64], cell) == RegionClass::Empty);
                        assert_eq!(child_may, !child_empty, "{size} at {y0}, child {k}");
                    }
                }
                // what is there: a cell whose middle is in the ground, of what its highest voxel of ground is
                let there = block(y0, cell, true);
                for k in 0..4i64 {
                    let (lo, hi) = (y0 + k * cell, y0 + (k + 1) * cell);
                    let truth = if 2 * lo + cell < 64 { if hi.min(32) > 24 { 1 } else { 2 } } else { 0 };
                    assert_eq!(there[k as usize], truth, "cells of {cell} at {y0}, cell {k}");
                }
            }
        }
        // the same ground in a far tree's voxels of 16 m: two of them high,
        // and its half metre of turf no voxel of those
        let far = ground("(top_m: 32.0, surface: \"turf\", under: \"stone\")", 16.0);
        let (mut mats, mut n) = ([0u8; 64], [0f32; 3]);
        assert_eq!(far.sample_block([0, 0, 0], 1, &mut mats, &mut n), 0x00ff_00ff_00ff_00ff);
        assert_eq!((mats[0], mats[4], mats[8]), (2, 2, 0));
        assert_eq!([far.classify([0, 0, 0], 16), far.classify([0, 16, 0], 16), far.classify([0, -32, 0], 16)], [RegionClass::Mixed, RegionClass::Empty, RegionClass::Empty]);
        // and with no second material named
        let one = ground("(surface: \"stone\")", 0.0625);
        assert_eq!(one.buried([0, 0, 0], 64, &mut mats), u64::MAX);
        assert!(mats.iter().all(|&m| m == 2));
    }

    #[test]
    fn what_flat_ground_is_asked_wrongly() {
        let m = materials();
        let build = Build { materials: &m, block: 16, anchor: None, content: &[] };
        let reg = Registry::core();
        let tree = Tree { voxel_m: 0.0625, origin_m: [0.0; 3], far: false };
        let make = |with: &str| (reg.generators["core:flat"].make)(&raw(with).unwrap(), &tree, &build).err().map(|e| e.to_string());
        assert!(make("(top_m: 2.0)").unwrap().contains("no surface"));
        assert!(make("(surface: \"sand\")").unwrap().contains("no material \"sand\""));
        assert!(make("(surface: \"turf\", height: 3.0)").unwrap().contains("core:flat"));
    }

    #[test]
    fn a_box_is_a_model_of_one_material() {
        let m = materials();
        let build = Build { materials: &m, block: 16, anchor: None, content: &[] };
        let reg = Registry::core();
        let made = reg.make_models("core:box", &raw("(size: (96, 40, 8), material: \"stone\")").unwrap(), &build).unwrap();
        assert_eq!(made.len(), 1);
        let model = &made[0].1;
        // 6 x 2.5 x 0.5 m in blocks of a metre
        assert_eq!(model.dims(), [6, 3, 1]);
        let (mut mats, mut n) = ([0u8; 64], [0f32; 3]);
        assert_eq!(model.sample_block([92, 36, 4], 1, &mut mats, &mut n), u64::MAX);
        assert!(mats.iter().all(|&m| m == 2));
        // its last layers of voxels: full to x = 95, y = 39, z = 7 and nothing past them
        let mask = model.sample_block([92, 36, 4], 1, &mut mats, &mut n) & model.sample_block([96, 36, 4], 1, &mut mats, &mut n);
        assert_eq!(mask, 0);
        assert!(reg.make_models("core:box", &raw("(size: (0, 4, 4), material: \"stone\")").unwrap(), &build).is_err());
        assert!(reg.make_models("core:ball", &raw("()").unwrap(), &build).is_err());
    }
}
