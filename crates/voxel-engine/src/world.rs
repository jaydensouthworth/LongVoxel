//! LOD-aware sparse voxel 64-tree builder over a [`VoxelSource`].
//!
//! Tree layout (matches shaders/svo.glsl):
//! - `GpuNode { mask: u64, base: u32, meta: u32 }`, 16 bytes.
//!   - Interior: `base` = index of first child; children contiguous, ordered
//!     by ascending set-bit index of `mask` (bit = x + 4y + 16z).
//!   - Leaf: `mask` = 4³ cell occupancy, `base` = byte index of the first
//!     material in the brick pool (compacted by popcount). Leaves exist at
//!     *any* scale: far from the anchor the builder cuts generation at the
//!     resolution the renderer can actually resolve (subpixel LOD).
//!   - Homogeneous solid: flag in `meta`, no children.
//! - `meta`: [31] leaf, [30] homog, [29:24] material, [23:0] avg RGB888.

use crate::source::{RegionClass, VoxelSource};
use crate::VOXEL_SIZE_M;
use bytemuck::{Pod, Zeroable};

pub const META_LEAF: u32 = 1 << 31;
pub const META_HOMOG: u32 = 1 << 30;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct GpuNode {
    pub mask: [u32; 2],
    pub base: u32,
    pub meta: u32,
}

/// Material palette. Must match PALETTE in svo.glsl.
pub const PALETTE: [[f32; 3]; 10] = [
    [0.00, 0.00, 0.00], // 0 air
    [0.27, 0.50, 0.22], // 1 grass
    [0.40, 0.30, 0.21], // 2 dirt
    [0.46, 0.46, 0.47], // 3 stone
    [0.93, 0.94, 0.97], // 4 snow
    [0.78, 0.72, 0.52], // 5 sand
    [0.16, 0.34, 0.56], // 6 water
    [0.49, 0.44, 0.40], // 7 rock (cliff)
    [0.42, 0.57, 0.30], // 8 alpine meadow
    [0.56, 0.52, 0.47], // 9 scree
];

fn color_u8(m: u8) -> [u8; 3] {
    let c = PALETTE[m as usize];
    [
        (c[0] * 255.0) as u8,
        (c[1] * 255.0) as u8,
        (c[2] * 255.0) as u8,
    ]
}

pub struct World {
    pub nodes: Vec<GpuNode>,
    /// Material bytes packed 4 per u32 (little-endian).
    pub materials_packed: Vec<u32>,
    pub root_size_vox: u64,
    pub material_count: usize,
}

pub struct BuildParams {
    /// Tree depth: root covers 4^depth voxels per axis.
    pub depth: u32,
    /// LOD anchor (usually the camera), voxel coords.
    pub anchor_vox: [f64; 3],
    /// Generation cut: stop subdividing when a child cell subtends less than
    /// this angle (radians) from the anchor. 0 disables the cut (full detail).
    pub gen_angle: f64,
}

enum BNode {
    Leaf { mask: u64, mats: Vec<u8>, avg: [u8; 3] },
    Homog { material: u8, avg: [u8; 3] },
    Inner { mask: u64, children: Vec<BNode>, avg: [u8; 3] },
}

impl BNode {
    fn avg(&self) -> [u8; 3] {
        match self {
            BNode::Leaf { avg, .. } | BNode::Homog { avg, .. } | BNode::Inner { avg, .. } => *avg,
        }
    }
}

/// Min distance (voxels) from anchor point to the AABB [o, o+s)³.
fn aabb_dist(anchor: &[f64; 3], o: [i64; 3], s: i64) -> f64 {
    let mut d2 = 0.0;
    for i in 0..3 {
        let lo = o[i] as f64;
        let hi = (o[i] + s) as f64;
        let c = anchor[i].clamp(lo, hi);
        let d = anchor[i] - c;
        d2 += d * d;
    }
    d2.sqrt()
}

fn avg3(acc: [u32; 3], n: u32) -> [u8; 3] {
    [(acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8]
}

fn build_node(
    src: &dyn VoxelSource,
    p: &BuildParams,
    origin: [i64; 3],
    size: i64,
    level: u32,
) -> Option<BNode> {
    // size-4 nodes skip classify: sample_block below decides emptiness anyway
    if size > 4 {
        let n = CLASSIFY_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n % (1 << 22) == 0 && n > 0 {
            log::info!(
                "...classify {}M, sample {}M (at size {} level {})",
                n >> 20,
                SAMPLE_CALLS.load(std::sync::atomic::Ordering::Relaxed) >> 20,
                size,
                level
            );
        }
        match src.classify(origin, size) {
            RegionClass::Empty => return None,
            RegionClass::Solid(m) => {
                return Some(BNode::Homog {
                    material: m,
                    avg: color_u8(m),
                })
            }
            RegionClass::Mixed => {}
        }
    }
    let cell = size / 4;
    let lod_cut = p.gen_angle > 0.0
        && (cell as f64) < aabb_dist(&p.anchor_vox, origin, size) * p.gen_angle;
    if size == 4 || lod_cut {
        SAMPLE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut mats = [0u8; 64];
        let mask = src.sample_block(origin, cell, &mut mats);
        if mask == 0 {
            return None;
        }
        // Fully solid block -> homogeneous node. Interior material variation
        // is invisible; keep the dominant material of the top layer (the one
        // plausibly exposed).
        if mask == u64::MAX {
            let mut counts = [0u16; 64];
            for z in 0..4 {
                for x in 0..4 {
                    counts[mats[x + 12 + z * 16] as usize] += 1; // y = 3 layer
                }
            }
            let dominant = (0..64).max_by_key(|&m| counts[m]).unwrap() as u8;
            return Some(BNode::Homog {
                material: dominant,
                avg: color_u8(dominant),
            });
        }
        let mut compact = Vec::with_capacity(mask.count_ones() as usize);
        let mut acc = [0u32; 3];
        for bit in 0..64 {
            if mask & (1u64 << bit) != 0 {
                let c = color_u8(mats[bit]);
                acc[0] += c[0] as u32;
                acc[1] += c[1] as u32;
                acc[2] += c[2] as u32;
                compact.push(mats[bit]);
            }
        }
        let n = compact.len() as u32;
        return Some(BNode::Leaf {
            mask,
            mats: compact,
            avg: avg3(acc, n),
        });
    }

    // recurse into 64 children; parallel fan-out near the root
    let build_child = |i: usize| -> Option<BNode> {
        let (cx, cy, cz) = ((i & 3) as i64, ((i >> 2) & 3) as i64, ((i >> 4) & 3) as i64);
        let o = [
            origin[0] + cx * cell,
            origin[1] + cy * cell,
            origin[2] + cz * cell,
        ];
        build_node(src, p, o, cell, level + 1)
    };
    let results: Vec<Option<BNode>> = if level < 2 {
        use rayon::prelude::*;
        (0..64usize).into_par_iter().map(build_child).collect()
    } else {
        (0..64usize).map(build_child).collect()
    };

    let mut mask = 0u64;
    let mut children = Vec::new();
    let mut acc = [0u32; 3];
    for (i, r) in results.into_iter().enumerate() {
        if let Some(child) = r {
            mask |= 1u64 << i;
            let a = child.avg();
            acc[0] += a[0] as u32;
            acc[1] += a[1] as u32;
            acc[2] += a[2] as u32;
            children.push(child);
        }
    }
    if children.is_empty() {
        return None;
    }
    let n = children.len() as u32;
    let avg = avg3(acc, n);
    if children.len() == 64 {
        // all solid -> collapse to dominant material (interior variation is
        // invisible; exposed faces lose only sub-node strata detail)
        let all_homog = children
            .iter()
            .all(|c| matches!(c, BNode::Homog { .. }));
        if all_homog {
            let mut counts = [0u16; 64];
            for c in &children {
                if let BNode::Homog { material, .. } = c {
                    counts[*material as usize] += 1;
                }
            }
            let dominant = (0..64).max_by_key(|&m| counts[m]).unwrap() as u8;
            return Some(BNode::Homog {
                material: dominant,
                avg,
            });
        }
    }
    Some(BNode::Inner {
        mask,
        children,
        avg,
    })
}

fn meta_of(avg: [u8; 3], flags: u32, material: u8) -> u32 {
    flags
        | ((material as u32 & 0x3f) << 24)
        | ((avg[2] as u32) << 16)
        | ((avg[1] as u32) << 8)
        | (avg[0] as u32)
}

fn flatten(root: BNode) -> (Vec<GpuNode>, Vec<u8>) {
    let mut nodes = vec![GpuNode::zeroed()];
    let mut mats: Vec<u8> = Vec::new();
    let mut stack: Vec<(usize, BNode)> = vec![(0, root)];
    while let Some((idx, node)) = stack.pop() {
        match node {
            BNode::Leaf { mask, mats: m, avg } => {
                nodes[idx] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: mats.len() as u32,
                    meta: meta_of(avg, META_LEAF, 0),
                };
                mats.extend_from_slice(&m);
            }
            BNode::Homog { material, avg } => {
                nodes[idx] = GpuNode {
                    mask: [u32::MAX, u32::MAX],
                    base: 0,
                    meta: meta_of(avg, META_HOMOG, material),
                };
            }
            BNode::Inner {
                mask,
                children,
                avg,
            } => {
                let base = nodes.len();
                nodes.resize(base + children.len(), GpuNode::zeroed());
                nodes[idx] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: base as u32,
                    meta: meta_of(avg, 0, 0),
                };
                for (i, child) in children.into_iter().enumerate() {
                    stack.push((base + i, child));
                }
            }
        }
    }
    (nodes, mats)
}

pub static CLASSIFY_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SAMPLE_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn build_world(src: &dyn VoxelSource, p: &BuildParams) -> World {
    let size = 4i64.pow(p.depth);
    let t0 = std::time::Instant::now();
    let root = build_node(src, p, [0, 0, 0], size, 0).expect("world is entirely empty");
    log::info!(
        "classify calls: {}, sample calls: {}",
        CLASSIFY_CALLS.load(std::sync::atomic::Ordering::Relaxed),
        SAMPLE_CALLS.load(std::sync::atomic::Ordering::Relaxed)
    );
    let t_flatten = std::time::Instant::now();
    let (nodes, mats) = flatten(root);
    let t_flatten = t_flatten.elapsed().as_secs_f32();
    // exact per-level histogram of the final tree
    let mut hist = vec![[0u64; 3]; p.depth as usize + 1];
    let mut stack: Vec<(u32, u32)> = vec![(0, 0)]; // (node idx, level)
    while let Some((idx, lvl)) = stack.pop() {
        let n = &nodes[idx as usize];
        let kind = if n.meta & META_LEAF != 0 {
            0
        } else if n.meta & META_HOMOG != 0 {
            1
        } else {
            2
        };
        hist[lvl as usize][kind] += 1;
        if kind == 2 {
            let count = n.mask[0].count_ones() + n.mask[1].count_ones();
            for i in 0..count {
                stack.push((n.base + i, lvl + 1));
            }
        }
    }
    for (lvl, h) in hist.iter().enumerate() {
        if h.iter().sum::<u64>() > 0 {
            log::info!(
                "  level {lvl} (size {}): leaf {}, homog {}, inner {}",
                4i64.pow(p.depth - lvl as u32),
                h[0],
                h[1],
                h[2]
            );
        }
    }
    log::info!(
        "built in {:.2}s (flatten {:.2}s): {} nodes ({:.1} MB), {} mats ({:.1} MB), world {:.1} km",
        t0.elapsed().as_secs_f32(),
        t_flatten,
        nodes.len(),
        (nodes.len() * 16) as f64 / 1e6,
        mats.len(),
        mats.len() as f64 / 1e6,
        size as f64 * VOXEL_SIZE_M as f64 / 1000.0,
    );
    let material_count = mats.len();
    let mut materials_packed = vec![0u32; mats.len().div_ceil(4).max(1)];
    for (i, &m) in mats.iter().enumerate() {
        materials_packed[i / 4] |= (m as u32) << ((i % 4) * 8);
    }
    World {
        nodes,
        materials_packed,
        root_size_vox: size as u64,
        material_count,
    }
}
