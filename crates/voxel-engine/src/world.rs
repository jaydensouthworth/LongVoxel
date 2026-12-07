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
//!   - Homogeneous solid: flag in `meta`, no children, `base` = material id.
//! - `meta`: [31] leaf, [30] homog, [29:26] homogeneous nodes: resolution
//!   they were sampled at (log4 of the cell size, 15 = exact), [25:24]
//!   class flags (bit 24 = mostly foliage), [23:0] average albedo,
//!   sqrt-encoded RGB888.

use crate::material::MaterialRegistry;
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

pub struct World {
    pub nodes: Vec<GpuNode>,
    /// Material bytes packed 4 per u32 (little-endian).
    pub materials_packed: Vec<u32>,
    /// Octahedral (8+8) node normals, packed 2 per u32, indexed by node.
    pub normals_packed: Vec<u32>,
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

/// Should the node `[origin, origin + size)^3` be sampled as one block
/// (cells `size / 4`) for this anchor? The single rule that decides the
/// tree's shape; the streamer applies the same one.
pub fn lod_cut(anchor_vox: &[f64; 3], gen_angle: f64, origin: [i64; 3], size: i64) -> bool {
    gen_angle > 0.0 && ((size / 4) as f64) < aabb_dist(anchor_vox, origin, size) * gen_angle
}

/// Class flag: most of the node's content is foliage.
const CLASS_FOLIAGE: u8 = 1;
/// `res` of a homogeneous node known to be solid at every resolution.
pub const RES_EXACT: u8 = 15;

/// Resolution a homogeneous node was sampled at (log4 of the cell size in
/// voxels), or [`RES_EXACT`].
pub fn homog_res(meta: u32) -> u8 {
    ((meta >> 26) & 0xF) as u8
}

fn log4(cell: i64) -> u8 {
    (cell.trailing_zeros() / 2) as u8
}

pub(crate) enum BNode {
    Leaf { mask: u64, mats: Vec<u8>, avg: [f32; 3], normal: [f32; 3], class: u8 },
    /// `res`: see [`homog_res`]. A block that sampled as full at a coarse
    /// resolution may still have structure at a finer one.
    Homog { material: u8, avg: [f32; 3], normal: [f32; 3], class: u8, res: u8 },
    Inner { mask: u64, children: Vec<BNode>, avg: [f32; 3], normal: [f32; 3], class: u8 },
}

impl BNode {
    /// Which faces of its region (-x, +x, -y, +y, -z, +z) the node's
    /// content reaches.
    pub(crate) fn faces(&self) -> [bool; 6] {
        match self {
            BNode::Homog { .. } => [true; 6],
            BNode::Leaf { mask, .. } => FACE_CELLS.map(|f| mask & f != 0),
            BNode::Inner { mask, children, .. } => {
                let mut out = [false; 6];
                let mut rank = 0;
                for bit in 0..64 {
                    if mask & (1u64 << bit) == 0 {
                        continue;
                    }
                    let child = &children[rank];
                    rank += 1;
                    for (f, face) in FACE_CELLS.iter().enumerate() {
                        if face & (1u64 << bit) != 0 {
                            out[f] |= match child {
                                BNode::Leaf { mask: m, .. } => m & face != 0,
                                _ => true,
                            };
                        }
                    }
                }
                out
            }
        }
    }

    fn avg(&self) -> [f32; 3] {
        match self {
            BNode::Leaf { avg, .. } | BNode::Homog { avg, .. } | BNode::Inner { avg, .. } => *avg,
        }
    }
    pub(crate) fn normal(&self) -> [f32; 3] {
        match self {
            BNode::Leaf { normal, .. }
            | BNode::Homog { normal, .. }
            | BNode::Inner { normal, .. } => *normal,
        }
    }
    fn class(&self) -> u8 {
        match self {
            BNode::Leaf { class, .. } | BNode::Homog { class, .. } | BNode::Inner { class, .. } => {
                *class
            }
        }
    }
}

fn albedo_f(mats: &MaterialRegistry, m: u8) -> [f32; 3] {
    mats.albedo(m)
}

pub(crate) fn class_of(mats: &MaterialRegistry, m: u8) -> u8 {
    if mats.is_foliage(m) {
        CLASS_FOLIAGE
    } else {
        0
    }
}

/// Octahedral-encode a (y-up) unit normal into 8+8 bits.
pub(crate) fn oct_encode(n: [f32; 3]) -> u16 {
    let (x, y, z) = (n[0], n[2], n[1]); // to z-up
    let inv = 1.0 / (x.abs() + y.abs() + z.abs()).max(1e-9);
    let (mut u, mut v) = (x * inv, y * inv);
    if z < 0.0 {
        let (ou, ov) = (u, v);
        u = (1.0 - ov.abs()) * ou.signum();
        v = (1.0 - ou.abs()) * ov.signum();
    }
    let q = |t: f32| ((t * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u16;
    q(u) | (q(v) << 8)
}

/// Min distance (voxels) from anchor point to the AABB [o, o+s)³.
pub fn aabb_dist(anchor: &[f64; 3], o: [i64; 3], s: i64) -> f64 {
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

/// Build the subtree of one region for the anchor in `p`.
///
/// `budget` bounds how many levels may be subdivided below this node before
/// sampling is forced regardless of the LOD rule (`u32::MAX` for none): the
/// streamer refines a level at a time so coarse detail lands first.
pub(crate) fn build_node(
    src: &dyn VoxelSource,
    p: &BuildParams,
    reg: &MaterialRegistry,
    origin: [i64; 3],
    size: i64,
    budget: u32,
) -> Option<BNode> {
    // size-4 nodes skip classify: sample_block below decides emptiness anyway
    if size > 4 {
        CLASSIFY_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        match src.classify(origin, size) {
            RegionClass::Empty => return None,
            RegionClass::Solid(m) => {
                return Some(BNode::Homog {
                    material: m,
                    avg: albedo_f(reg, m),
                    normal: [0.0, 1.0, 0.0],
                    class: class_of(reg, m),
                    res: RES_EXACT,
                })
            }
            RegionClass::Mixed => {}
        }
    }
    if size == 4 || budget == 0 || lod_cut(&p.anchor_vox, p.gen_angle, origin, size) {
        return sample_cut(src, reg, origin, size);
    }
    subdivide(src, p, reg, origin, size, budget)
}

/// Sample a region as one 4x4x4 block of cells `size / 4`.
pub(crate) fn sample_cut(
    src: &dyn VoxelSource,
    reg: &MaterialRegistry,
    origin: [i64; 3],
    size: i64,
) -> Option<BNode> {
    let cell = size / 4;
    SAMPLE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut mats = [0u8; 64];
    let mut normal = [0.0f32, 1.0, 0.0];
    let mask = src.sample_block(origin, cell, &mut mats, &mut normal);
    if mask == 0 {
        return None;
    }
    // Fully solid block -> homogeneous node. Interior material variation
    // is invisible; keep the dominant material of the top layer (the one
    // plausibly exposed).
    if mask == u64::MAX {
        let mut counts = [0u16; 256];
        for z in 0..4 {
            for x in 0..4 {
                counts[mats[x + 12 + z * 16] as usize] += 1; // y = 3 layer
            }
        }
        let dominant = (0..256).max_by_key(|&m| counts[m]).unwrap() as u8;
        return Some(BNode::Homog {
            material: dominant,
            avg: albedo_f(reg, dominant),
            normal,
            class: class_of(reg, dominant),
            res: log4(cell),
        });
    }
    let mut compact = Vec::with_capacity(mask.count_ones() as usize);
    let mut acc = [0f32; 3];
    let mut foliage = 0u32;
    for bit in 0..64 {
        if mask & (1u64 << bit) != 0 {
            let c = albedo_f(reg, mats[bit]);
            acc[0] += c[0];
            acc[1] += c[1];
            acc[2] += c[2];
            foliage += class_of(reg, mats[bit]) as u32;
            compact.push(mats[bit]);
        }
    }
    let n = compact.len() as f32;
    Some(BNode::Leaf {
        mask,
        class: if foliage as f32 * 2.0 > n { CLASS_FOLIAGE } else { 0 },
        mats: compact,
        avg: [acc[0] / n, acc[1] / n, acc[2] / n],
        normal,
    })
}

/// Build a region as an interior node: its 64 child regions each built
/// with one level less of `budget`.
pub(crate) fn subdivide(
    src: &dyn VoxelSource,
    p: &BuildParams,
    reg: &MaterialRegistry,
    origin: [i64; 3],
    size: i64,
    budget: u32,
) -> Option<BNode> {
    let cell = size / 4;
    let build_child = |i: usize| -> Option<BNode> {
        let (cx, cy, cz) = ((i & 3) as i64, ((i >> 2) & 3) as i64, ((i >> 4) & 3) as i64);
        let o = [
            origin[0] + cx * cell,
            origin[1] + cy * cell,
            origin[2] + cz * cell,
        ];
        // an unlimited budget stays unlimited
        let child_budget = if budget == u32::MAX { u32::MAX } else { budget - 1 };
        build_node(src, p, reg, o, cell, child_budget)
    };
    // Parallel fan-out wherever a child subtree is big enough to be worth a
    // task. LOD concentrates nearly all work in the few nodes around the
    // anchor, so fanning out only near the root leaves most cores idle.
    let results: Vec<Option<BNode>> = if size >= PAR_MIN_SIZE && budget == u32::MAX {
        use rayon::prelude::*;
        (0..64usize).into_par_iter().map(build_child).collect()
    } else {
        (0..64usize).map(build_child).collect()
    };

    assemble(reg, results)
}

/// Cells of a 4x4x4 mask lying on each face: -x, +x, -y, +y, -z, +z.
pub(crate) const FACE_CELLS: [u64; 6] = [
    0x1111_1111_1111_1111,
    0x8888_8888_8888_8888,
    0x000F_000F_000F_000F,
    0xF000_F000_F000_F000,
    0x0000_0000_0000_FFFF,
    0xFFFF_0000_0000_0000,
];

/// One interior node from its 64 child regions' results.
fn assemble(reg: &MaterialRegistry, results: Vec<Option<BNode>>) -> Option<BNode> {
    let mut mask = 0u64;
    let mut children = Vec::new();
    let mut acc = [0f32; 3];
    let mut nsum = [0.0f32; 3];
    let mut foliage = 0u32;
    for (i, r) in results.into_iter().enumerate() {
        if let Some(child) = r {
            mask |= 1u64 << i;
            let a = child.avg();
            acc[0] += a[0];
            acc[1] += a[1];
            acc[2] += a[2];
            let cn = child.normal();
            nsum[0] += cn[0];
            nsum[1] += cn[1];
            nsum[2] += cn[2];
            foliage += child.class() as u32 & 1;
            children.push(child);
        }
    }
    if children.is_empty() {
        return None;
    }
    let n = children.len() as f32;
    let avg = [acc[0] / n, acc[1] / n, acc[2] / n];
    let class = if foliage as f32 * 2.0 > n { CLASS_FOLIAGE } else { 0 };
    let nlen = (nsum[0] * nsum[0] + nsum[1] * nsum[1] + nsum[2] * nsum[2])
        .sqrt()
        .max(1e-6);
    let normal = [nsum[0] / nlen, nsum[1] / nlen, nsum[2] / nlen];
    if children.len() == 64 {
        // all solid -> collapse to dominant material (interior variation is
        // invisible; exposed faces lose only sub-node strata detail). The
        // result is only as exact as its coarsest part.
        let all_homog = children
            .iter()
            .all(|c| matches!(c, BNode::Homog { .. }));
        if all_homog {
            let mut counts = [0u16; 256];
            let mut res = 0u8;
            let mut exact = true;
            for c in &children {
                if let BNode::Homog { material, res: r, .. } = c {
                    counts[*material as usize] += 1;
                    if *r != RES_EXACT {
                        exact = false;
                        res = res.max(*r);
                    }
                }
            }
            let dominant = (0..256).max_by_key(|&m| counts[m]).unwrap() as u8;
            return Some(BNode::Homog {
                material: dominant,
                avg,
                normal,
                class: class_of(reg, dominant),
                res: if exact { RES_EXACT } else { res },
            });
        }
    }
    Some(BNode::Inner {
        mask,
        children,
        avg,
        normal,
        class,
    })
}

/// Average albedo is stored sqrt-encoded: 8 linear bits are far too coarse
/// for dark foliage, and a far-LOD colour that differs from the near one is
/// a visible LOD seam.
/// Inverse of [`oct_encode`].
pub(crate) fn oct_decode(e: u16) -> [f32; 3] {
    let u = (e & 0xFF) as f32 * (2.0 / 255.0) - 1.0;
    let v = (e >> 8) as f32 * (2.0 / 255.0) - 1.0;
    let (mut x, mut y) = (u, v);
    let z = 1.0 - u.abs() - v.abs();
    let t = (-z).max(0.0);
    x += if x >= 0.0 { -t } else { t };
    y += if y >= 0.0 { -t } else { t };
    let len = (x * x + y * y + z * z).sqrt().max(1e-9);
    // stored z-up; engine is y-up
    [x / len, z / len, y / len]
}

/// Average colour stored in a node's meta (see [`meta_of`]).
pub(crate) fn meta_avg(meta: u32) -> [f32; 3] {
    [0, 8, 16].map(|s| {
        let c = ((meta >> s) & 0xFF) as f32 / 255.0;
        c * c
    })
}

pub(crate) fn meta_of(avg: [f32; 3], flags: u32, class: u8, res: u8) -> u32 {
    let q = |v: f32| ((v.clamp(0.0, 1.0).sqrt() * 255.0) + 0.5) as u32;
    flags
        | ((res as u32 & 0xF) << 26)
        | ((class as u32 & 0x3) << 24)
        | (q(avg[2]) << 16)
        | (q(avg[1]) << 8)
        | q(avg[0])
}

fn flatten(root: BNode) -> (Vec<GpuNode>, Vec<u8>, Vec<u16>) {
    let mut nodes = vec![GpuNode::zeroed()];
    let mut mats: Vec<u8> = Vec::new();
    let mut normals: Vec<u16> = vec![oct_encode([0.0, 1.0, 0.0])];
    let mut stack: Vec<(usize, BNode)> = vec![(0, root)];
    while let Some((idx, node)) = stack.pop() {
        normals.resize(nodes.len().max(normals.len()), 0);
        normals[idx] = oct_encode(node.normal());
        match node {
            BNode::Leaf { mask, mats: m, avg, class, .. } => {
                nodes[idx] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: mats.len() as u32,
                    meta: meta_of(avg, META_LEAF, class, 0),
                };
                mats.extend_from_slice(&m);
            }
            BNode::Homog { material, avg, class, res, .. } => {
                nodes[idx] = GpuNode {
                    mask: [u32::MAX, u32::MAX],
                    base: material as u32,
                    meta: meta_of(avg, META_HOMOG, class, res),
                };
            }
            BNode::Inner {
                mask,
                children,
                avg,
                class,
                ..
            } => {
                let base = nodes.len();
                nodes.resize(base + children.len(), GpuNode::zeroed());
                nodes[idx] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: base as u32,
                    meta: meta_of(avg, 0, class, 0),
                };
                for (i, child) in children.into_iter().enumerate() {
                    stack.push((base + i, child));
                }
            }
        }
    }
    normals.resize(nodes.len(), 0);
    (nodes, mats, normals)
}

/// Nodes at least this many voxels wide build their children in parallel.
const PAR_MIN_SIZE: i64 = 1024;

pub static CLASSIFY_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SAMPLE_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn build_world(src: &dyn VoxelSource, p: &BuildParams, reg: &MaterialRegistry) -> World {
    let size = 4i64.pow(p.depth);
    let t0 = std::time::Instant::now();
    use std::sync::atomic::Ordering::Relaxed;
    let (c0, s0) = (CLASSIFY_CALLS.load(Relaxed), SAMPLE_CALLS.load(Relaxed));
    let done = std::sync::atomic::AtomicBool::new(false);
    let root = std::thread::scope(|sc| {
        // heartbeat so a long build is never silent
        sc.spawn(|| {
            let mut last = std::time::Instant::now();
            while !done.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if last.elapsed().as_secs_f32() >= 2.0 {
                    last = std::time::Instant::now();
                    log::info!(
                        "  generating... {:.0}s, {:.1}M regions classified, {:.1}M blocks sampled",
                        t0.elapsed().as_secs_f32(),
                        (CLASSIFY_CALLS.load(Relaxed) - c0) as f64 / 1e6,
                        (SAMPLE_CALLS.load(Relaxed) - s0) as f64 / 1e6,
                    );
                }
            }
        });
        let root = build_node(src, p, reg, [0, 0, 0], size, u32::MAX);
        done.store(true, Relaxed);
        root
    })
    .expect("world is entirely empty");
    log::info!(
        "classify calls: {}, sample calls: {}",
        CLASSIFY_CALLS.load(std::sync::atomic::Ordering::Relaxed),
        SAMPLE_CALLS.load(std::sync::atomic::Ordering::Relaxed)
    );
    let t_flatten = std::time::Instant::now();
    let (nodes, mats, normals) = flatten(root);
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
    let mut normals_packed = vec![0u32; nodes.len().div_ceil(2).max(1)];
    for (i, &nrm) in normals.iter().enumerate() {
        normals_packed[i / 2] |= (nrm as u32) << ((i % 2) * 16);
    }
    World {
        nodes,
        materials_packed,
        normals_packed,
        root_size_vox: size as u64,
        material_count,
    }
}

impl World {
    /// Height (voxels) of the highest occupied cell: nothing exists above
    /// it, so a ray climbing past it can stop.
    pub fn top_vox(&self) -> u64 {
        fn top(nodes: &[GpuNode], idx: u32, size: u64) -> u64 {
            let n = &nodes[idx as usize];
            let mask = n.mask[0] as u64 | ((n.mask[1] as u64) << 32);
            let cell = size / 4;
            // highest y layer with any cell (bit = x + 4y + 16z)
            const LAYER0: u64 = 0x000F_000F_000F_000F;
            let Some(cy) = (0..4u64).rev().find(|cy| mask & (LAYER0 << (cy * 4)) != 0) else {
                return 0;
            };
            if n.meta & (META_LEAF | META_HOMOG) != 0 {
                return (cy + 1) * cell;
            }
            let mut best = 0;
            for cz in 0..4u64 {
                for cx in 0..4u64 {
                    let bit = cx + cy * 4 + cz * 16;
                    if mask & (1 << bit) == 0 {
                        continue;
                    }
                    let child = n.base + (mask & ((1u64 << bit) - 1)).count_ones();
                    best = best.max(top(nodes, child, cell));
                    if best == cell {
                        return cy * cell + best;
                    }
                }
            }
            cy * cell + best
        }
        top(&self.nodes, 0, self.root_size_vox)
    }
}

/// Is there any content in the cell `[o, o + c)^3` of the tree rooted at
/// node `root` (`s` voxels wide)? `c` must be a cell size of the tree and
/// `o` aligned to it. Conservative: true whenever the tree has anything at
/// or above that resolution there.
fn cell_occupied(nodes: &[GpuNode], root: u32, s: f64, o: [f64; 3], c: f64) -> bool {
    if o.iter().any(|&v| v < 0.0 || v >= s) {
        return false;
    }
    let (mut idx, mut origin, mut size) = (root, [0f64; 3], s);
    loop {
        let n = &nodes[idx as usize];
        let cell = size / 4.0;
        let ci = [0, 1, 2].map(|a| (((o[a] - origin[a]) / cell) as u64).min(3));
        let bit = ci[0] + ci[1] * 4 + ci[2] * 16;
        let mask = n.mask[0] as u64 | ((n.mask[1] as u64) << 32);
        if mask & (1 << bit) == 0 {
            return false;
        }
        if cell <= c || n.meta & (META_LEAF | META_HOMOG) != 0 {
            return true;
        }
        idx = n.base + (mask & ((1u64 << bit) - 1)).count_ones();
        for a in 0..3 {
            origin[a] += ci[a] as f64 * cell;
        }
        size = cell;
    }
}

/// A distance (voxels) within which there is certainly no content around
/// `p` in the tree rooted at `root`: found from the deepest empty cell
/// containing `p` and its 26 neighbours. Zero inside content or outside
/// the tree.
pub fn clearance(nodes: &[GpuNode], root: u32, root_size: u64, p: [f64; 3]) -> f32 {
    let s = root_size as f64;
    if p.iter().any(|&v| v < 0.0 || v >= s) {
        return 0.0;
    }
    let (mut idx, mut origin, mut size) = (root, [0f64; 3], s);
    let (e, c) = loop {
        let n = &nodes[idx as usize];
        let cell = size / 4.0;
        let ci = [0, 1, 2].map(|a| (((p[a] - origin[a]) / cell) as u64).min(3));
        let bit = ci[0] + ci[1] * 4 + ci[2] * 16;
        let mask = n.mask[0] as u64 | ((n.mask[1] as u64) << 32);
        let o = [0, 1, 2].map(|a| origin[a] + ci[a] as f64 * cell);
        if mask & (1 << bit) == 0 {
            break (o, cell);
        }
        if n.meta & (META_LEAF | META_HOMOG) != 0 {
            return 0.0;
        }
        idx = n.base + (mask & ((1u64 << bit) - 1)).count_ones();
        origin = o;
        size = cell;
    };
    let mut best = f64::MAX;
    for dz in -1i32..=1 {
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let d = [dx, dy, dz];
                if d == [0, 0, 0] {
                    continue;
                }
                let o = [0, 1, 2].map(|a| e[a] + d[a] as f64 * c);
                if !cell_occupied(nodes, root, s, o, c) {
                    continue;
                }
                // L-infinity distance to that neighbour (<= Euclidean)
                let mut dist: f64 = 0.0;
                for a in 0..3 {
                    if d[a] > 0 {
                        dist = dist.max(e[a] + c - p[a]);
                    } else if d[a] < 0 {
                        dist = dist.max(p[a] - e[a]);
                    }
                }
                best = best.min(dist);
            }
        }
    }
    if best == f64::MAX {
        // nothing adjacent: clear at least to the far side of the neighbours
        for a in 0..3 {
            best = best.min(e[a] + 2.0 * c - p[a]).min(p[a] - (e[a] - c));
        }
    }
    best as f32
}

impl World {
    /// See [`clearance`]; near tree (root at node 0).
    pub fn clearance_vox(&self, p: [f64; 3]) -> f32 {
        clearance(&self.nodes, 0, self.root_size_vox, p)
    }
}

/// Append `far` into `near`'s buffers, rebasing node/material indices.
/// Returns the far tree's root node index in the combined arrays.
pub fn append_world(near: &mut World, far: &World) -> u32 {
    // normals pack 2 per u32 by node index: keep the far block word-aligned
    if near.nodes.len() % 2 == 1 {
        near.nodes.push(GpuNode {
            mask: [0, 0],
            base: 0,
            meta: META_HOMOG, // never referenced
        });
    }
    assert_eq!(near.normals_packed.len(), near.nodes.len().div_ceil(2));
    let node_off = near.nodes.len() as u32;
    // materials pack 4 bytes per u32: far block starts on a word boundary
    let mat_off = (near.materials_packed.len() * 4) as u32;
    for n in &far.nodes {
        let mut n = *n;
        if n.meta & META_LEAF != 0 {
            n.base += mat_off;
        } else if n.meta & META_HOMOG == 0 {
            n.base += node_off;
        } // homogeneous: base is a material id, not an index
        near.nodes.push(n);
    }
    if far.nodes.len() % 2 == 1 {
        near.nodes.push(GpuNode {
            mask: [0, 0],
            base: 0,
            meta: META_HOMOG,
        });
    }
    near.normals_packed.extend_from_slice(&far.normals_packed);
    near.materials_packed.extend_from_slice(&far.materials_packed);
    near.material_count = near.materials_packed.len() * 4;
    node_off
}

/// Compare a streamed tree `a` with a freshly built one `b`, node for node:
/// kind everywhere; colour, class, sampled resolution and material of every
/// block (a leaf's material bytes are summarised by its average colour).
///
/// `b` may hold children `a` lacks only where `padding(origin, size)` says
/// so (blocks the streamer rightly dropped because they are empty at a
/// finer resolution); `a` may never hold anything `b` lacks. Returns
/// (nodes compared, padding blocks skipped) or the first real difference.
pub fn compare_trees(
    a: &[GpuNode],
    a_root: u32,
    b: &[GpuNode],
    b_root: u32,
    root_size: i64,
    padding: &mut dyn FnMut([i64; 3], i64) -> bool,
) -> Result<(u64, u64), String> {
    let mut stack = vec![(a_root, b_root, [0i64; 3], root_size)];
    let (mut count, mut skipped) = (0u64, 0u64);
    while let Some((ia, ib, origin, size)) = stack.pop() {
        let (na, nb) = (&a[ia as usize], &b[ib as usize]);
        count += 1;
        let at = || format!("at {origin:?} size {size}");
        // an interior node's average colour summarises the subtree as it
        // was when the node was written; only its kind has to agree
        let inner = na.meta & (META_LEAF | META_HOMOG) == 0;
        let care = if inner {
            META_LEAF | META_HOMOG
        } else if na.meta & META_HOMOG != 0 {
            0xFF00_0000 // kind, resolution, class; colour checked below
        } else {
            u32::MAX
        };
        let colour_off = (0..3).any(|c| {
            ((na.meta >> (c * 8)) & 0xFF).abs_diff((nb.meta >> (c * 8)) & 0xFF) > 1
        });
        if (na.meta ^ nb.meta) & care != 0 || (!inner && colour_off) {
            return Err(format!("meta differs {}: {:08x} vs {:08x}", at(), na.meta, nb.meta));
        }
        let ma = na.mask[0] as u64 | ((na.mask[1] as u64) << 32);
        let mb = nb.mask[0] as u64 | ((nb.mask[1] as u64) << 32);
        if !inner {
            if ma != mb {
                return Err(format!("block mask differs {}: {ma:016x} vs {mb:016x}", at()));
            }
            if na.meta & META_HOMOG != 0 && na.base != nb.base {
                return Err(format!("material differs {}", at()));
            }
            continue;
        }
        if ma & !mb != 0 {
            return Err(format!("streamed tree has children the fresh one lacks {}: {ma:016x} vs {mb:016x}", at()));
        }
        let cell = size / 4;
        let (mut ra, mut rb) = (0u32, 0u32);
        for bit in 0..64i64 {
            let (in_a, in_b) = (ma >> bit & 1 == 1, mb >> bit & 1 == 1);
            let co = [
                origin[0] + (bit & 3) * cell,
                origin[1] + ((bit >> 2) & 3) * cell,
                origin[2] + ((bit >> 4) & 3) * cell,
            ];
            if in_a && in_b {
                stack.push((na.base + ra, nb.base + rb, co, cell));
            } else if in_b {
                if !padding(co, cell) {
                    return Err(format!("streamed tree lacks real content at {co:?} size {cell}"));
                }
                skipped += 1;
            }
            ra += in_a as u32;
            rb += in_b as u32;
        }
    }
    Ok((count, skipped))
}

/// Is a region empty once sampled finely enough? Refines level by level
/// (up to `max_levels`) and reports true as soon as a level comes back
/// empty: the content contract says nothing finer can then appear.
pub fn empty_when_refined(
    src: &dyn VoxelSource,
    reg: &MaterialRegistry,
    origin: [i64; 3],
    size: i64,
    max_levels: u32,
) -> bool {
    let p = BuildParams {
        depth: 0,
        anchor_vox: [0.0; 3],
        gen_angle: 0.0, // no LOD cut: only the level budget stops it
    };
    let mut cell = size / 4;
    for levels in 1..=max_levels {
        cell /= 4;
        if cell < 1 {
            break;
        }
        if subdivide(src, &p, reg, origin, size, levels).is_none() {
            return true;
        }
    }
    false
}
