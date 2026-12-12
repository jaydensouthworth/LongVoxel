//! Local navigation for large groups on outdoor ground. The expensive
//! queries into the composited voxel source happen here, outside the tick.
//! A map is local to the orders, never proportional to world/view distance.
use crate::Scene;
use anyhow::{ensure, Context, Result};
use glam::{DVec2, DVec3, Vec2};
use rayon::prelude::*;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use voxel_engine::source::VoxelSource;
use voxel_sim::voxels::Phase;

const CELLS_PER_M: f64 = 2.;
const MAX_CELLS: usize = 4_194_304;
const MAX_GRADE: f64 = 0.82;
const MIN_HEADROOM: f64 = 2.;
pub(super) const OFFSETS: [(i32, i32); 8] = [
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (-1, 1),
    (1, -1),
    (1, 1),
];

#[derive(Clone, Copy, Default)]
struct Sample {
    h: f64,
    blocked: bool,
}

/// A half-metre outdoor walk grid. Height, clearance and the connectivity
/// of each cell come from the same immutable snapshot. Not a cave or
/// multi-storey navigator. For stacked floors use voxel navigation.
pub struct WalkMap {
    pub(super) origin: DVec2,
    pub(super) width: usize,
    rows: usize,
    heights: Vec<f64>,
    // Valid outgoing edges. Bits follow OFFSETS.
    pub(super) edges: Vec<u8>,
    pub(super) components: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Surface {
    pub height: f64,
    /// dy/dx and dy/dz at the sampled point.
    pub gradient: Vec2,
}

/// The backing world can change without a new voxel source. Compare
/// every authored layer, the placed shapes and the material phases. A
/// weak identity distinguishes generator rebuilds without retaining an
/// obsolete world. A play session may write between ticks, so never
/// cache across it.
#[derive(Clone)]
pub(super) struct Stamp {
    world: Weak<dyn VoxelSource + Send + Sync>,
    placements: Arc<()>,
    layers: Vec<u64>,
    phases: [Phase; 256],
}
impl Stamp {
    pub(super) fn matches(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.world, &other.world)
            && Arc::ptr_eq(&self.placements, &other.placements)
            && self.layers == other.layers
            && self.phases == other.phases
    }
}

/// Long-running terrain sampling needs only these thread-safe readers.
/// The owner checks the scene/voxel revision before publishing a result.
pub(super) struct Input {
    terrain: Arc<dyn crate::Terrain>,
    voxels: Arc<dyn VoxelSource + Send + Sync>,
    phases: [Phase; 256],
    pub(super) stamp: Option<Stamp>,
    pub(super) previous: HashMap<crate::Id, Arc<super::ground::Ground>>,
}

impl Input {
    pub(super) fn capture(scene: &Scene, previous: Option<&super::Crowd>) -> Result<Self> {
        let voxels = scene.streaming_voxels()?;
        let phases = *scene.character_world()?.0.phases();
        let stamp = if scene.playing() {
            None
        } else {
            Some(Stamp {
                world: Arc::downgrade(&voxels),
                placements: scene.placement_generation.clone(),
                layers: scene.edit_revisions()?.collect(),
                phases,
            })
        };
        let mut old = HashMap::new();
        if let (Some(s), Some(p)) = (&stamp, previous) {
            if p.walk_stamp.as_ref().is_some_and(|v| s.matches(v)) {
                old.extend(
                    p.groups
                        .iter()
                        .filter_map(|g| Some((g.id, g.ground.clone()?))),
                );
            }
        }
        Ok(Self {
            terrain: scene
                .terrain()?
                .context("grounded formations require a terrain height source")?,
            voxels,
            phases,
            stamp,
            previous: old,
        })
    }
}

impl WalkMap {
    /// Build a bounded local map in absolute XZ metres. A terrain source
    /// supplies candidate floor heights. The live composed layer supplies
    /// support and clearance, including trunks, rock, edits and placements.
    /// Materials use the same solid, liquid and permeable phases as physics.
    pub fn from_scene(scene: &Scene, min: DVec2, max: DVec2) -> Result<Self> {
        Self::from_input(&Input::capture(scene, None)?, min, max)
    }
    pub(super) fn has_extent(&self, size: (DVec2, usize, usize)) -> bool {
        (self.origin, self.width, self.rows) == size
    }
    pub(super) fn from_input(input: &Input, min: DVec2, max: DVec2) -> Result<Self> {
        let Input {
            terrain,
            voxels,
            phases,
            ..
        } = input;
        let (origin, w, h) = dimensions(min, max)?;
        let mut samples = vec![Sample::default(); w * h];
        // One metre of XZ per batch. The four half-metre cells share
        // each aligned 4x4x4 query. A .25 m cell covers 4^3 voxels.
        samples
            .par_chunks_mut(w * 2)
            .enumerate()
            .try_for_each(|(z, rows)| -> Result<()> {
                let z = origin.y + z as f64;
                for x in 0..w / 2 {
                    let wx = origin.x + x as f64;
                    let mut floor = [0.; 4];
                    let mut low = f64::INFINITY;
                    let mut high = f64::NEG_INFINITY;
                    for (i, height) in floor.iter_mut().enumerate() {
                        *height = terrain.height_m(
                            wx + 0.25 + 0.5 * (i & 1) as f64,
                            z + 0.25 + 0.5 * (i / 2) as f64,
                            0.5,
                        );
                        ensure!(
                            height.is_finite() && height.abs() < 1e14,
                            "invalid terrain height at {wx}, {z}"
                        );
                        low = low.min(*height);
                        high = high.max(*height);
                    }
                    // A vertical discontinuity shouldn't trigger an unbounded
                    // stack of block queries at the side of a cliff.
                    let cliff = high - low > 1.5;
                    let mut blocked = [cliff; 4];
                    let mut support = [0u8; 4];
                    let mut mats = [0; 64];
                    if !cliff {
                        for y in (low - 0.55).floor() as i64..(high + MIN_HEADROOM).ceil() as i64 {
                            let base = [wx as i64 * 16, y * 16, z as i64 * 16];
                            // A 25 cm rendering sample can choose permeable needles
                            // over the wood within them. Cull only with conservative
                            // masks, then inspect the 6.25 cm cells as physics does.
                            let mut mask = voxels.child_mask(base, 16);
                            while mask != 0 {
                                let bit = mask.trailing_zeros() as usize;
                                mask &= mask - 1;
                                let corner = ((bit >> 1) & 1) | ((bit >> 4) & 2);
                                let above =
                                    y as f64 + ((bit >> 2) & 3) as f64 * 0.25 - floor[corner];
                                if blocked[corner] || above >= MIN_HEADROOM || above + 0.25 < -0.45
                                {
                                    continue;
                                }
                                let block = [
                                    base[0] + 4 * (bit as i64 & 3),
                                    base[1] + 4 * ((bit as i64 >> 2) & 3),
                                    base[2] + 4 * (bit as i64 >> 4),
                                ];
                                let mut bits =
                                    voxels.sample_block(block, 1, &mut mats, &mut [0., 1., 0.]);
                                while bits != 0 {
                                    let n = bits.trailing_zeros() as usize;
                                    bits &= bits - 1;
                                    let height = above + (((n >> 2) & 3) as f64 + 0.5) * 0.0625;
                                    let phase = phases[mats[n] as usize];
                                    if height > 0.38
                                        && height < MIN_HEADROOM
                                        && phase != Phase::Nothing
                                    {
                                        blocked[corner] = true;
                                        break;
                                    }
                                    if phase == Phase::Solid && (-0.45..=0.15).contains(&height) {
                                        support[corner] |= 1 << ((bit & 1) + ((bit >> 3) & 2));
                                    }
                                }
                            }
                        }
                    }
                    for i in 0..4 {
                        rows[x * 2 + (i & 1) + (i / 2) * w] = Sample {
                            h: floor[i],
                            blocked: blocked[i] || support[i].count_ones() < 2,
                        };
                    }
                }
                Ok(())
            })?;
        Self::finish(origin, w, h, samples)
    }

    /// Alternative for a game that already has ground and clearance data.
    /// Return the floor in metres and whether a character fits above it.
    pub fn from_sampler(
        min: DVec2,
        max: DVec2,
        sample: impl Fn(DVec2) -> (f64, bool) + Sync,
    ) -> Result<Self> {
        let (origin, w, h) = dimensions(min, max)?;
        let samples = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (height, open) = sample(
                    origin + DVec2::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5) / CELLS_PER_M,
                );
                Sample {
                    h: height,
                    blocked: !open,
                }
            })
            .collect();
        Self::finish(origin, w, h, samples)
    }

    fn finish(origin: DVec2, w: usize, h: usize, samples: Vec<Sample>) -> Result<Self> {
        ensure!(
            samples.iter().all(|v| v.h.is_finite()),
            "invalid map height"
        );
        // Reserve clearance around solids and prevent both steep steps
        // and diagonal shortcuts across a blocked inside corner.
        let mut free = vec![false; w * h];
        for z in 1..h - 1 {
            for x in 1..w - 1 {
                let i = z * w + x;
                free[i] = !samples[i].blocked
                    && OFFSETS.iter().all(|&(dx, dz)| {
                        let n = &samples[add(i, dx, dz, w)];
                        let threshold = if dx * dz == 0 {
                            0.5
                        } else {
                            std::f64::consts::FRAC_1_SQRT_2
                        };
                        !n.blocked && (n.h - samples[i].h).abs() <= threshold * MAX_GRADE
                    });
            }
        }
        let mut edges = vec![0u8; w * h];
        for i in 0..w * h {
            if !free[i] {
                continue;
            }
            for (j, &(dx, dz)) in OFFSETS.iter().enumerate() {
                if free[add(i, dx, dz, w)]
                    && (j < 4 || (free[add(i, dx, 0, w)] && free[add(i, 0, dz, w)]))
                {
                    edges[i] |= 1 << j;
                }
            }
        }
        let mut components = vec![0; w * h];
        let mut stack = Vec::new();
        for i in 0..w * h {
            if edges[i] == 0 || components[i] != 0 {
                continue;
            }
            let tag = i as u32 + 1;
            components[i] = tag;
            stack.push(i);
            while let Some(current) = stack.pop() {
                let mut mask = edges[current] & 15;
                while mask != 0 {
                    let j = mask.trailing_zeros() as usize;
                    mask &= mask - 1;
                    let (dx, dz) = OFFSETS[j];
                    let next = add(current, dx, dz, w);
                    if components[next] == 0 {
                        components[next] = tag;
                        stack.push(next);
                    }
                }
            }
        }
        Ok(Self {
            origin,
            width: w,
            rows: h,
            heights: samples.into_iter().map(|v| v.h).collect(),
            edges,
            components,
        })
    }

    #[inline]
    pub(super) fn cell(&self, p: DVec2) -> Option<usize> {
        let local = (p - self.origin) * CELLS_PER_M;
        if local.x >= 0.
            && local.y >= 0.
            && local.x < self.width as f64
            && local.y < self.rows as f64
        {
            Some(local.y as usize * self.width + local.x as usize)
        } else {
            None
        }
    }

    #[inline]
    pub(super) fn point(&self, i: usize) -> DVec2 {
        self.origin
            + DVec2::new((i % self.width) as f64 + 0.5, (i / self.width) as f64 + 0.5) / CELLS_PER_M
    }

    /// Bilinear support and tangent at the feet. The outer ring is
    /// always blocked, so an open cell has all four required samples.
    #[inline]
    pub fn surface(&self, p: DVec2) -> Option<Surface> {
        let local = (p - self.origin) * CELLS_PER_M;
        if self.edges[self.cell(p)?] == 0 {
            return None;
        }
        let u = local.x - 0.5;
        let v = local.y - 0.5;
        let i = v as usize * self.width + u as usize;
        let tx = u - (u as usize) as f64;
        let tz = v - (v as usize) as f64;
        let row = &self.heights[i..i + self.width + 2];
        let a = row[0];
        let b = row[1];
        let c = row[self.width];
        let d = row[self.width + 1];
        let ax = a + (b - a) * tx;
        let bx = c + (d - c) * tx;
        Some(Surface {
            height: ax + (bx - ax) * tz,
            gradient: Vec2::new(
                ((b - a) + ((d - c) - (b - a)) * tz) as f32,
                (bx - ax) as f32,
            ) * CELLS_PER_M as f32,
        })
    }

    pub fn walkable(&self, p: DVec2) -> bool {
        self.cell(p).is_some_and(|i| self.edges[i] != 0)
    }
    pub(super) fn rows(&self) -> usize {
        self.rows
    }
    pub fn cells(&self) -> usize {
        self.edges.len()
    }
    pub fn blocked(&self) -> usize {
        self.edges.iter().filter(|&&e| e == 0).count()
    }

    pub(super) fn foot(&self, i: usize) -> DVec3 {
        let p = self.point(i);
        DVec3::new(p.x, self.heights[i], p.y)
    }
}

pub(super) fn dimensions(min: DVec2, max: DVec2) -> Result<(DVec2, usize, usize)> {
    ensure!(
        min.is_finite()
            && max.is_finite()
            && min.abs().max_element().max(max.abs().max_element()) < 1e14
            && min.cmplt(max).all(),
        "invalid walk map bounds"
    );
    let origin = min.floor();
    let extent = (max.ceil() - origin) * CELLS_PER_M;
    ensure!(
        extent.x >= 4. && extent.y >= 4. && extent.x * extent.y <= MAX_CELLS as f64,
        "walk map requires 4 cells per axis and at most {MAX_CELLS} cells"
    );
    Ok((origin, extent.x as usize, extent.y as usize))
}

#[inline]
pub(super) fn add(i: usize, dx: i32, dz: i32, w: usize) -> usize {
    (i as i64 + dx as i64 + dz as i64 * w as i64) as usize
}
