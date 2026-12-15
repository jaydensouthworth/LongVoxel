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
//!   class flags (bit 24 = mostly foliage, bit 25 = mostly transparent),
//!   [23:0] average albedo, sqrt-encoded RGB888 - or, for a mostly
//!   transparent node, in its low byte the material that is.

use crate::material::MaterialRegistry;
use crate::source::{InstanceRef, Prefab, RegionClass, VoxelSource};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use bytemuck::{Pod, Zeroable};

pub const META_LEAF: u32 = 1 << 31;
pub const META_HOMOG: u32 = 1 << 30;
/// On a leaf of true voxels: some of them move in the wind, and which is
/// said by a mask kept after the leaf's materials (see `BNode::Leaf`).
/// (The bits of a homogeneous node's `res`, which a leaf has no use for.)
pub const META_SWAY: u32 = 1 << 26;
/// On leaves, bits 28 and 29 select the material storage. 00 uses
/// occupied bytes, 01 names one material in `base`, 10 a pair per
/// group, and 11 a four-entry palette shared by the whole leaf.
pub const META_INLINE_MATERIAL: u32 = 1 << 28;
/// Four bytes encode the palette and occupancy-rank choices for sixteen cells.
pub const META_MATERIAL_PAIR: u32 = 1 << 29;
pub const META_MATERIAL_QUAD: u32 = META_INLINE_MATERIAL | META_MATERIAL_PAIR;
const MATERIAL_FORMAT: u32 = META_MATERIAL_QUAD;

/// Opt-in storage format for memory-constrained worlds. Immutable for one process
/// so initial builds, background refinements and edit packets agree on the layout.
pub fn material_pairs_enabled() -> bool {
    material_pairs_default(false)
}

/// Let a host opt in before loading its first material registry or
/// world. The first call fixes the format for the process. An explicit
/// LV_MATERIAL_PAIRS setting overrides the host's preference.
pub fn material_pairs_default(prefer: bool) -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| match std::env::var_os("LV_MATERIAL_PAIRS") {
        Some(value) => value == "1",
        None => prefer,
    })
}

/// Bytes in the material buffer owned by this leaf. Inline leaves use none.
pub fn leaf_bytes(mask: u64, meta: u32) -> usize {
    if meta & MATERIAL_FORMAT == META_INLINE_MATERIAL {
        return 0;
    }
    let cells = mask.count_ones() as usize;
    let sway = if meta & META_SWAY != 0 { 8 } else { 0 };
    if meta & META_MATERIAL_PAIR != 0 {
        // A byte allocator can place the block at any offset. Reserve up to
        // three bytes of padding so all palette groups are word aligned.
        3 + 4 * cells.div_ceil(16) + quad_bytes(meta) + sway
    } else {
        cells + sway
    }
}

fn quad_bytes(meta: u32) -> usize {
    if meta & MATERIAL_FORMAT == META_MATERIAL_QUAD { 4 } else { 0 }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct GpuNode {
    pub mask: [u32; 2],
    pub base: u32,
    pub meta: u32,
}

impl GpuNode {
    /// Material of a transparent node, including a shared prefab root.
    /// Keep aligned with mediumOf in svo.glsl.
    pub(crate) fn medium(&self) -> u8 {
        if self.meta & META_HOMOG != 0 { self.base as u8 } else { self.meta as u8 }
    }

    /// Exact material of occupied cell `rank` of a leaf, in stored mask order.
    pub fn leaf_material(&self, bytes: &[u8], rank: u32) -> u8 {
        if self.meta & MATERIAL_FORMAT == META_INLINE_MATERIAL {
            return self.base as u8;
        }
        let base = self.base as usize;
        if self.meta & META_MATERIAL_PAIR != 0 {
            let start = base.next_multiple_of(4);
            let at = start + 4 * (rank as usize / 16);
            if self.meta & MATERIAL_FORMAT == META_MATERIAL_QUAD {
                let byte = bytes[at + 4 + (rank as usize % 16) / 4];
                return bytes[start + ((byte >> (2 * (rank % 4))) & 3) as usize];
            }
            let choices = u16::from_le_bytes([bytes[at + 2], bytes[at + 3]]);
            return bytes[at + usize::from((choices >> (rank % 16)) & 1)];
        }
        bytes[base + rank as usize]
    }

    /// The logical stored bytes without address-dependent alignment padding.
    pub fn leaf_payload<'a>(&self, bytes: &'a [u8]) -> &'a [u8] {
        let mask = u64::from(self.mask[0]) | (u64::from(self.mask[1]) << 32);
        let size = leaf_bytes(mask, self.meta);
        if size == 0 { return &[]; }
        let base = self.base as usize;
        if self.meta & META_MATERIAL_PAIR != 0 {
            let aligned = base.next_multiple_of(4);
            &bytes[aligned..aligned + size - 3]
        } else {
            &bytes[base..base + size]
        }
    }

    /// The base word is a material ID on a homogeneous block or a single-material leaf.
    pub fn has_direct_material(&self) -> bool {
        self.meta & META_HOMOG != 0 || self.meta & (META_LEAF | MATERIAL_FORMAT) == (META_LEAF | META_INLINE_MATERIAL)
    }
}

pub struct World {
    /// The material pool can contain two-material leaves.
    pub material_pairs: bool,
    pub nodes: Vec<GpuNode>,
    /// Material bytes packed 4 per u32 (little-endian).
    pub materials_packed: Vec<u32>,
    /// Octahedral (8+8) node normals, packed 2 per u32, indexed by node.
    pub normals_packed: Vec<u32>,
    pub root_size_vox: u64,
    pub material_count: usize,
    /// Shared subtrees of the source's prefabs, if it has any.
    pub prefabs: Option<Arc<PrefabTable>>,
}

/// The node record every placement of one prefab block carries. Copying
/// these 16 bytes into a parent *is* the instance: its `base` leads to the
/// one shared copy of everything below.
#[derive(Clone, Copy, Debug)]
pub struct SharedNode {
    pub node: GpuNode,
    pub normal: u16,
}

/// Shared, immutable subtrees: every prefab block built once at full
/// detail. They live in a fixed range of the node and material arrays that
/// streaming never edits or frees.
pub struct PrefabTable {
    /// Edge of an instance block, voxels.
    pub block: i64,
    /// Per prefab: its size in blocks.
    pub dims: Vec<[u32; 3]>,
    /// Per prefab: one record per block (x + dx * (y + dy * z)).
    pub blocks: Vec<Vec<Option<SharedNode>>>,
    /// Node indices and material bytes the shared subtrees occupy.
    pub nodes: std::ops::Range<u32>,
    pub mats: std::ops::Range<u32>,
}

impl PrefabTable {
    pub fn get(&self, r: InstanceRef) -> Option<SharedNode> {
        let d = *self.dims.get(r.prefab as usize)?;
        if r.block[0] >= d[0] || r.block[1] >= d[1] || r.block[2] >= d[2] {
            return None;
        }
        let i = r.block[0] + d[0] * (r.block[1] + d[1] * r.block[2]);
        self.blocks[r.prefab as usize][i as usize]
    }

    /// Is this node record a link into the shared range? (An interior
    /// node whose children are a prefab's.)
    pub fn is_link(&self, n: &GpuNode) -> bool {
        n.meta & (META_LEAF | META_HOMOG) == 0 && self.nodes.contains(&n.base)
    }
}

pub struct BuildParams {
    /// Tree depth: root covers 4^depth voxels per axis.
    pub depth: u32,
    /// LOD anchor (usually the camera), voxel coords.
    pub anchor_vox: [f64; 3],
    /// Generation cut: stop subdividing when a child cell subtends less than
    /// this angle (radians) from the anchor. 0 disables the cut (full detail).
    pub gen_angle: f64,
    /// Shared subtrees to link where the source places prefab blocks.
    pub prefabs: Option<Arc<PrefabTable>>,
}

/// Should the node `[origin, origin + size)^3` be sampled as one block
/// (cells `size / 4`) for this anchor? The single rule that decides the
/// tree's shape; the streamer applies the same one.
pub fn lod_cut(anchor_vox: &[f64; 3], gen_angle: f64, origin: [i64; 3], size: i64) -> bool {
    gen_angle > 0.0 && ((size / 4) as f64) < aabb_dist(anchor_vox, origin, size) * gen_angle
}

/// May 64 solid blocks, the coarsest of them known in cells of `4^res`
/// voxels, be made the one block `[origin, origin + size)^3`? Only if
/// that block is then fine enough by the rule it will be held to - which
/// asks of a block by its nearest point: [`lod_cut`], as the streamer's
/// planner applies it to a block of one material.
///
/// (They were made one whatever they were known at, "as exact as its
/// coarsest part". A slab of lake that an LOD boundary runs through has
/// its far blocks known in cells of a metre, rightly, and its near ones
/// finer or exactly; made one block it was known in cells of a metre, and
/// too coarse for its near side. Every plan from scratch asked for it
/// again, built it again part by part, and it was made one again: the
/// same five to seven slabs 1.2 km from the test scene's spawn, each time
/// the camera came to rest. Left as its parts, each is asked of by its
/// own distance, which is the rule it was built by.)
pub fn whole_is_fine(anchor_vox: &[f64; 3], gen_angle: f64, origin: [i64; 3], size: i64, res: u8) -> bool {
    gen_angle <= 0.0 || (4i64.pow(res as u32) as f64) < aabb_dist(anchor_vox, origin, size) * gen_angle
}

/// Class flag: most of the node's content is foliage.
const CLASS_FOLIAGE: u8 = 1;
/// Class flag: most of the node's content lets light through. A ray
/// that takes the node whole (as an averaged LOD cell) passes through it;
/// its "colour" names the transparent material (see [`clear_avg`]).
const CLASS_CLEAR: u8 = 2;

/// At least one transparent AND at least one opaque cell. A thin film
/// can cover the entire top face without occupying half the volume.
/// Keep this information through aggregation so a primary ray can
/// still find both surfaces. Bit 27 belongs to the resolution on a
/// homogeneous node, which by definition has no such interface.
const CLASS_INTERFACE: u8 = 8;
pub(crate) fn packed_class(meta: u32) -> u8 {
    let mask = if meta & META_HOMOG == 0 { 3 | CLASS_INTERFACE } else { 3 };
    (meta >> 24) as u8 & mask
}

pub(crate) fn interface_bit(clear: u32, count: usize, children: u8) -> u8 {
    if clear > 0 && clear < count as u32 { CLASS_INTERFACE } else { children & CLASS_INTERFACE }
}

/// The stored colour of a mostly transparent node: nothing is ever
/// shaded with it, so it carries the material id instead (exactly, in the
/// red byte of the sqrt-encoded meta).
fn clear_avg(material: u8) -> [f32; 3] {
    let v = material as f32 / 255.0;
    [v * v, 0.0, 0.0]
}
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Palette {
    Raw, Pair, Quad,
}

pub(crate) enum BNode {
    /// A link to a prefab block (see [`PrefabTable`]).
    Shared { link: SharedNode, avg: [f32; 3], normal: [f32; 3], class: u8 },
    /// `mats`: a material for each cell there is, in the order of the
    /// mask's bits - and, if `sway`, eight bytes more: the mask (little
    /// end first) of the cells that move in the wind. When all occupied
    /// cells use one non-swaying material, `inline` holds it and `mats` is empty.
    /// Both palettes hold 16-cell words followed by any sway mask and
    /// three padding bytes. Align when the allocation base is known.
    Leaf { mask: u64, mats: Vec<u8>, inline: Option<u8>, palette: Palette, avg: [f32; 3], normal: [f32; 3], class: u8, sway: bool },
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
            BNode::Homog { .. } | BNode::Shared { .. } => [true; 6],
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
            BNode::Leaf { avg, .. }
            | BNode::Homog { avg, .. }
            | BNode::Inner { avg, .. }
            | BNode::Shared { avg, .. } => *avg,
        }
    }
    pub(crate) fn normal(&self) -> [f32; 3] {
        match self {
            BNode::Leaf { normal, .. }
            | BNode::Homog { normal, .. }
            | BNode::Inner { normal, .. }
            | BNode::Shared { normal, .. } => *normal,
        }
    }
    fn class(&self) -> u8 {
        match self {
            BNode::Leaf { class, .. }
            | BNode::Homog { class, .. }
            | BNode::Inner { class, .. }
            | BNode::Shared { class, .. } => *class,
        }
    }
    /// The transparent material of a node whose class is CLASS_CLEAR.
    fn clear_material(&self) -> u8 {
        match self {
            BNode::Homog { material, .. } => *material,
            BNode::Shared { link, .. } => link.node.medium(),
            _ => (self.avg()[0].max(0.0).sqrt() * 255.0 + 0.5) as u8,
        }
    }
}

fn albedo_f(mats: &MaterialRegistry, m: u8) -> [f32; 3] {
    mats.albedo(m)
}

pub(crate) fn class_of(mats: &MaterialRegistry, m: u8) -> u8 {
    (if mats.is_foliage(m) { CLASS_FOLIAGE } else { 0 })
        | (if mats.is_transparent(m) { CLASS_CLEAR } else { 0 })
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

// Publish the two diagnostics together at the end of a sibling run.
// Adjacent cells share no data with other generator threads. Bouncing a
// pair of global cache lines for each one serialises otherwise local work.
// Each recursive level owns its counter, so progress and cancellation
// still see all but the current groups, at most 64 children per level.
#[derive(Default)]
struct BuildCounts {
    classified: u64,
    sampled: u64,
}

impl Drop for BuildCounts {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        if self.classified != 0 {
            CLASSIFY_CALLS.fetch_add(self.classified, Relaxed);
        }
        if self.sampled != 0 {
            SAMPLE_CALLS.fetch_add(self.sampled, Relaxed);
        }
    }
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
    stop: Option<&AtomicBool>,
) -> Option<BNode> {
    build_counted(src, p, reg, origin, size, budget, stop, &mut BuildCounts::default())
}

fn build_counted(
    src: &dyn VoxelSource,
    p: &BuildParams,
    reg: &MaterialRegistry,
    origin: [i64; 3],
    size: i64,
    budget: u32,
    stop: Option<&AtomicBool>,
    counts: &mut BuildCounts,
) -> Option<BNode> {
    if stop.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
        return None;
    }
    if let Some(table) = p.prefabs.as_deref() {
        if size == table.block {
            if let Some(r) = src.instance_at(origin) {
                // one block of one prefab and nothing else: link it
                return table.get(r).map(|link| BNode::Shared {
                    link,
                    avg: meta_avg(link.node.meta),
                    normal: oct_decode(link.normal),
                    class: packed_class(link.node.meta),
                });
            }
        }
    }
    // size-4 nodes skip classify: sample_block below decides emptiness anyway
    if size > 4 {
        counts.classified += 1;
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
        counts.sampled += 1;
        return sample(src, reg, origin, size);
    }
    subdivide(src, p, reg, origin, size, budget, stop)
}

/// The colour a block of 4x4x4 cells has when it is drawn as one: the
/// mean of what its sixteen columns show from above - of each, the
/// topmost cell there is that `colour` has one for (none for a cell
/// light passes through). None if no column shows anything.
///
/// (It was the mean of every cell in the block. For ground that is
/// mostly what lies under the surface: the shell of soil and stone, cell
/// upon cell, with the grass, the snow or the forest's crowns one layer
/// on top - and a hillside turned the colour of its subsoil where its
/// blocks were drawn whole, a ring further out than where they were
/// drawn cell by cell.)
pub(crate) fn top_mean(mask: u64, colour: impl Fn(usize) -> Option<[f32; 3]>) -> Option<[f32; 3]> {
    let (mut acc, mut n) = ([0f32; 3], 0u32);
    for col in 0..16usize {
        let (x, z) = (col & 3, col >> 2);
        for y in (0..4usize).rev() {
            let bit = x + 4 * y + 16 * z;
            if mask >> bit & 1 != 0 {
                if let Some(c) = colour(bit) {
                    for k in 0..3 {
                        acc[k] += c[k];
                    }
                    n += 1;
                    break;
                }
            }
        }
    }
    (n > 0).then(|| acc.map(|a| a / n as f32))
}

/// A block's children arrive in increasing mask order. Within a vertical
/// column this is bottom to top, so the last opaque cell is the only
/// one that contributes to the block's colour. Keep a one-based index
/// into either the sampled cells or the compacted children.
#[derive(Default)]
struct ColumnTops([u8; 16]);

impl ColumnTops {
    fn show(&mut self, bit: usize, index: usize) {
        self.0[(bit & 3) | ((bit >> 2) & 12)] = (index + 1) as u8;
    }

    /// For nonempty blocks with at least one opaque cell, in the same
    /// column order as top_mean so rounding stays identical.
    fn mean(&self, colour: impl Fn(usize) -> [f32; 3]) -> [f32; 3] {
        let mut sum = [0.0; 3];
        let mut n = 0;
        for &i in &self.0 {
            if i != 0 {
                let c = colour(usize::from(i - 1));
                for k in 0..3 {
                    sum[k] += c[k];
                }
                n += 1;
            }
        }
        debug_assert!(n > 0);
        sum.map(|v| v / n as f32)
    }
}

/// Sample a region as one 4x4x4 block of cells `size / 4`.
pub(crate) fn sample_cut(
    src: &dyn VoxelSource,
    reg: &MaterialRegistry,
    origin: [i64; 3],
    size: i64,
) -> Option<BNode> {
    SAMPLE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    sample(src, reg, origin, size)
}

fn sample(
    src: &dyn VoxelSource,
    reg: &MaterialRegistry,
    origin: [i64; 3],
    size: i64,
) -> Option<BNode> {
    let cell = size / 4;
    let mut mats = [0u8; 64];
    let mut normal = [0.0f32, 1.0, 0.0];
    let mask = src.sample_block(origin, cell, &mut mats, &mut normal);
    if mask == 0 {
        // Nothing to draw: the block is not there. (If the source has
        // something here too slight for cells this size - it says so:
        // `VoxelSource::kept_empty` - it is whoever refines the tree as
        // the camera nears that looks into the block again: the
        // streamer's planner, for the slots of a node that are empty.)
        return None;
    }
    // A full mask describes occupancy. A homogeneous node also promises
    // one material on every face, including a vertical wall seen side-on.
    if mask == u64::MAX {
        let first = mats[0];
        let material = if mats.iter().all(|&m| m == first) {
            Some(first)
        } else if src.allows_dominant_material(origin, size)
            && mats.iter().all(|&m| reg.is_transparent(m) == reg.is_transparent(first)) {
            let mut counts = [0u8; 256];
            for z in 0..4 {
                for x in 0..4 { counts[mats[x + 12 + z * 16] as usize] += 1; }
            }
            Some((0..256).max_by_key(|&m| counts[m]).unwrap() as u8)
        } else {
            None
        };
        if let Some(material) = material {
            return Some(BNode::Homog {
                material, avg: albedo_f(reg, material), normal, class: class_of(reg, material), res: log4(cell),
            });
        }
    }
    // Gather on the stack. Many exposed blocks are one material (no
    // payload), and a two-material block needs only the packed bytes.
    let mut compact = [0u8; 64 + 8];
    let mut len = 0;
    let mut sway_mask = 0u64;
    let mut tops = ColumnTops::default();
    let mut foliage = 0u32;
    let (mut clear, mut clear_mat) = (0u32, 0u8);
    let mut left = mask;
    while left != 0 {
        let bit = left.trailing_zeros() as usize;
        left &= left - 1;
        let material = mats[bit];
        let class = class_of(reg, material);
        foliage += (class & CLASS_FOLIAGE) as u32;
        if class & CLASS_CLEAR != 0 {
            clear += 1;
            clear_mat = material;
        } else {
            tops.show(bit, bit);
        }
        // Only true voxels move in the wind.
        if cell == 1 && reg.sways(material) {
            sway_mask |= 1u64 << bit;
        }
        compact[len] = material;
        len += 1;
    }
    let n = len as f32;
    let mostly_clear = clear as f32 * 2.0 > n;
    let boundary = interface_bit(clear, len, 0);
    let (inline, palette, compact) = if sway_mask == 0 && compact[..len].iter().all(|&m| m == compact[0]) {
        (Some(compact[0]), Palette::Raw, Vec::new())
    } else if let Some((palette, words)) = material_pairs_enabled().then(|| pack_leaf(&compact[..len], sway_mask)).flatten() {
        (None, palette, words)
    } else {
        if sway_mask != 0 {
            compact[len..len + 8].copy_from_slice(&sway_mask.to_le_bytes());
            len += 8;
        }
        (None, Palette::Raw, compact[..len].to_vec())
    };
    Some(BNode::Leaf {
        mask,
        inline,
        palette,
        sway: sway_mask != 0,
        class: if foliage as f32 * 2.0 > n { CLASS_FOLIAGE } else { 0 }
            | if mostly_clear { CLASS_CLEAR } else { 0 }
            | boundary,
        mats: compact,
        avg: if mostly_clear {
            clear_avg(clear_mat)
        } else {
            tops.mean(|bit| albedo_f(reg, mats[bit]))
        },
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
    stop: Option<&AtomicBool>,
) -> Option<BNode> {
    let cell = size / 4;
    let may_hold = src.child_mask(origin, size);
    if may_hold == 0 {
        return None;
    }
    // The last 64 children are true voxel blocks. There is no LOD or
    // classify decision left. Count once per parent, and still honour a
    // source which can link whole prefabs at the finest size.
    let exact = cell == 4 && p.prefabs.as_ref().is_none_or(|table| table.block != cell);
    if exact {
        if stop.is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed)) {
            return None;
        }
        SAMPLE_CALLS.fetch_add(u64::from(may_hold.count_ones()), std::sync::atomic::Ordering::Relaxed);
    }
    let build_child = |i: usize, counts: &mut BuildCounts| -> Option<BNode> {
        let (cx, cy, cz) = ((i & 3) as i64, ((i >> 2) & 3) as i64, ((i >> 4) & 3) as i64);
        let o = [
            origin[0] + cx * cell,
            origin[1] + cy * cell,
            origin[2] + cz * cell,
        ];
        if exact {
            return sample(src, reg, o, cell);
        }
        // an unlimited budget stays unlimited
        let child_budget = if budget == u32::MAX { u32::MAX } else { budget - 1 };
        build_counted(src, p, reg, o, cell, child_budget, stop, counts)
    };
    // Parallel fan-out wherever a child subtree is big enough to be worth a
    // task. LOD concentrates nearly all work in the few nodes around the
    // anchor, so fanning out only near the root leaves most cores idle.
    let held_to = Some((p, origin, size));
    if size >= PAR_MIN_SIZE && budget == u32::MAX {
        use rayon::prelude::*;
        let results: Vec<_> = (0..64usize).into_par_iter().map(|i| {
            if may_hold >> i & 1 != 0 {
                build_child(i, &mut BuildCounts::default())
            } else {
                None
            }
        }).collect();
        assemble(reg, results.into_iter().enumerate(), held_to)
    } else {
        // Sources can rule out most children at once. Keep the original
        // bit positions when skipping them so that both the output mask
        // and the order used to sum colours and normals stay unchanged.
        let mut counts = BuildCounts::default();
        let mut left = may_hold;
        let children = std::iter::from_fn(|| {
            if left == 0 {
                return None;
            }
            let i = left.trailing_zeros() as usize;
            left &= left - 1;
            Some((i, build_child(i, &mut counts)))
        });
        assemble(reg, children, held_to)
    }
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
/// (`held_to`: the anchor and angle the block is built for, and where it
/// is - what a block made one of its parts has to be fine enough for.)
fn assemble(
    reg: &MaterialRegistry,
    results: impl IntoIterator<Item = (usize, Option<BNode>)>,
    held_to: Option<(&BuildParams, [i64; 3], i64)>,
) -> Option<BNode> {
    let mut mask = 0u64;
    let mut children = Vec::new();
    let mut tops = ColumnTops::default();
    let mut nsum = [0.0f32; 3];
    let mut foliage = 0u32;
    let (mut clear, mut clear_mat) = (0u32, 0u8);
    let mut classes = 0;
    for (i, r) in results {
        if let Some(child) = r {
            mask |= 1u64 << i;
            classes |= child.class();
            if child.class() & CLASS_CLEAR != 0 {
                clear += 1;
                // (of no material: a block kept with nothing drawn in
                // it - see `sample_cut` - which names nothing where a
                // sibling is water)
                let m = child.clear_material();
                if m != 0 || clear_mat == 0 {
                    clear_mat = m;
                }
            } else {
                tops.show(i, children.len());
            }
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
    let mostly_clear = clear as f32 * 2.0 > n;
    let avg = if mostly_clear {
        clear_avg(clear_mat)
    } else {
        tops.mean(|rank| children[rank].avg())
    };
    let class = if foliage as f32 * 2.0 > n { CLASS_FOLIAGE } else { 0 }
        | if mostly_clear { CLASS_CLEAR } else { 0 }
        | interface_bit(clear, children.len(), classes);
    let nlen = (nsum[0] * nsum[0] + nsum[1] * nsum[1] + nsum[2] * nsum[2])
        .sqrt()
        .max(1e-6);
    let normal = [nsum[0] / nlen, nsum[1] / nlen, nsum[2] / nlen];
    if children.len() == 64 {
        if let BNode::Homog { material, .. } = &children[0] {
            let material = *material;
            let same = children.iter().all(|child| matches!(child, BNode::Homog { material: m, .. } if *m == material));
            let mut res = 0u8;
            let mut exact = true;
            for c in &children {
                if let BNode::Homog { res: r, .. } = c {
                    if *r != RES_EXACT {
                        exact = false;
                        res = res.max(*r);
                    }
                }
            }
            // ... and only if, made one, it is fine enough for where it
            // is: `whole_is_fine`.
            let fine = exact || held_to.is_none_or(|(p, origin, size)| whole_is_fine(&p.anchor_vox, p.gen_angle, origin, size, res));
            if same && fine {
                return Some(BNode::Homog {
                    material,
                    avg: if mostly_clear { albedo_f(reg, material) } else { avg },
                    normal,
                    class: class_of(reg, material),
                    res: if exact { RES_EXACT } else { res },
                });
            }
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
        | (u32::from(class & (CLASS_FOLIAGE | CLASS_CLEAR | CLASS_INTERFACE)) << 24)
        | (q(avg[2]) << 16)
        | (q(avg[1]) << 8)
        | q(avg[0])
}

// Each group is one GPU load: two material IDs followed by sixteen selection
// bits. Refuse payloads that do not save space, including the alignment budget.
fn pair_words(mats: &[u8], words: &mut [u8]) -> bool {
    // IDs belong to the word. The next one may have a different pair.
    for (group, cells) in mats.chunks(16).enumerate() {
        let a = cells[0];
        let mut b = a;
        let mut choices = 0u16;
        for (i, &material) in cells.iter().enumerate().skip(1) {
            if material == a { continue; }
            if b != a && material != b { return false; }
            b = material;
            choices |= 1 << i;
        }
        let [lo, hi] = choices.to_le_bytes();
        words[group * 4..][..4].copy_from_slice(&[a, b, lo, hi]);
    }
    true
}

fn pack_leaf(mats: &[u8], sway: u64) -> Option<(Palette, Vec<u8>)> {
    let mut len = 4 * mats.len().div_ceil(16);
    if len + 3 >= mats.len() { return None; }
    let mut words = [0u8; 4 + 16 + 8 + 3];
    let format = if pair_words(mats, &mut words) {
        Palette::Pair
    } else {
        len += 4;
        if len + 3 >= mats.len() { return None; }
        // Overwrite every word (the pair attempt may be partly complete).
        words[..4].fill(0);
        let mut size = 0;
        for (j, group) in mats.chunks(16).enumerate() {
            let mut choices = 0u32;
            for (i, &m) in group.iter().enumerate() {
                let mut k = 0;
                while k < size && words[k] != m { k += 1; }
                if k == size {
                    if k == 4 { return None; }
                    words[k] = m;
                    size += 1;
                }
                choices |= (k as u32) << (2 * i);
            }
            let start = (j + 1) * 4;
            words[start..start + 4].copy_from_slice(&choices.to_le_bytes());
        }
        Palette::Quad
    };
    if sway != 0 {
        words[len..len + 8].copy_from_slice(&sway.to_le_bytes());
        len += 8;
    }
    Some((format, words[..len + 3].to_vec()))
}

#[cfg(test)]
fn pack_material_pair(mats: &[u8]) -> Option<Vec<u8>> {
    pack_leaf(mats, 0).filter(|v| v.0 == Palette::Pair).map(|v| v.1)
}

pub(crate) fn align_leaf_payload(mats: &mut [u8], base: u32, packed: bool) {
    if packed {
        mats.rotate_right((base.wrapping_neg() & 3) as usize);
    }
}

pub(crate) fn leaf_meta(avg: [f32; 3], class: u8, sway: bool, inline: Option<u8>, palette: Palette) -> u32 {
    let flags = META_LEAF
        | if sway { META_SWAY } else { 0 }
        | if inline.is_some() { META_INLINE_MATERIAL } else { 0 }
        | match palette {
            Palette::Raw => 0,
            Palette::Pair => META_MATERIAL_PAIR,
            Palette::Quad => META_MATERIAL_QUAD,
        };
    meta_of(avg, flags, class, 0)
}

/// Append a subtree's descendants to the arrays and return the record of
/// its root (which the caller stores: in a parent's children, or as the
/// tree's root).
fn emit(
    root: BNode,
    nodes: &mut Vec<GpuNode>,
    mats: &mut Vec<u8>,
    normals: &mut Vec<u16>,
) -> SharedNode {
    let mut out = SharedNode {
        node: GpuNode::zeroed(),
        normal: 0,
    };
    let mut stack: Vec<(usize, BNode)> = vec![(usize::MAX, root)];
    while let Some((idx, node)) = stack.pop() {
        let mut normal = oct_encode(node.normal());
        let rec = match node {
            BNode::Shared { link, .. } => {
                normal = link.normal;
                link.node
            }
            BNode::Leaf { mask, mats: mut m, inline, palette, avg, class, sway, .. } => {
                let base = mats.len() as u32;
                align_leaf_payload(&mut m, base, palette != Palette::Raw);
                mats.extend_from_slice(&m);
                GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: inline.map_or(base, u32::from),
                    meta: leaf_meta(avg, class, sway, inline, palette),
                }
            }
            BNode::Homog { material, avg, class, res, .. } => GpuNode {
                mask: [u32::MAX, u32::MAX],
                base: material as u32,
                meta: meta_of(avg, META_HOMOG, class, res),
            },
            BNode::Inner {
                mask,
                children,
                avg,
                class,
                ..
            } => {
                let base = nodes.len();
                nodes.resize(base + children.len(), GpuNode::zeroed());
                normals.resize(nodes.len(), 0);
                for (i, child) in children.into_iter().enumerate() {
                    stack.push((base + i, child));
                }
                GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: base as u32,
                    meta: meta_of(avg, 0, class, 0),
                }
            }
        };
        if idx == usize::MAX {
            out = SharedNode { node: rec, normal };
        } else {
            nodes[idx] = rec;
            normals[idx] = normal;
        }
    }
    out
}

/// How much of the node and material arrays a subtree takes when it is
/// written out, and the same for each of its inner children (in their
/// order): what `emit_spread` needs to know where everything goes
/// before any of it is written.
struct Tally {
    /// Child slots in the subtree (the node itself is in its parent's).
    nodes: usize,
    mats: usize,
    inner: Vec<Tally>,
}

fn tally(node: &BNode, depth: u32) -> Tally {
    use rayon::prelude::*;
    match node {
        BNode::Leaf { mats, .. } => Tally { nodes: 0, mats: mats.len(), inner: Vec::new() },
        BNode::Inner { children, .. } => {
            let of = |c: &BNode| match c {
                BNode::Inner { .. } => Some(tally(c, depth + 1)),
                _ => None,
            };
            // (the top of the tree in parallel: below it there is a task
            // for every core many times over)
            let inner: Vec<Tally> = if depth < 4 {
                children.par_iter().filter_map(of).collect()
            } else {
                children.iter().filter_map(of).collect()
            };
            let leaves: usize = children
                .iter()
                .map(|c| match c {
                    BNode::Leaf { mats, .. } => mats.len(),
                    _ => 0,
                })
                .sum();
            Tally {
                nodes: children.len() + inner.iter().map(|t| t.nodes).sum::<usize>(),
                mats: leaves + inner.iter().map(|t| t.mats).sum::<usize>(),
                inner,
            }
        }
        _ => Tally { nodes: 0, mats: 0, inner: Vec::new() },
    }
}

/// Where a subtree is written: the node arrays' part for the blocks of
/// children in it, the material bytes' part for its leaves, and where
/// those parts begin in the whole arrays.
struct Span<'a> {
    nodes: &'a mut [GpuNode],
    normals: &'a mut [u16],
    mats: &'a mut [u8],
    node_at: usize,
    mat_at: usize,
}

/// `emit`, with the tree's parts written side by side on every core: the
/// same arrays, element for element. (One walk down a stack was a quarter
/// of a world's build - five seconds of twenty for the near tree - with
/// every other core idle, most of it spent freeing the tree behind it.)
///
/// `emit` writes an inner node's block of children at the end of the
/// array when it comes to the node, then goes into its children last
/// first, each child's whole subtree before the next. So a subtree's
/// blocks lie together, the last child's first; and its leaves' materials
/// likewise. With every subtree's size known (`tally`), each can be handed
/// its part and written without waiting for the others.
fn emit_spread(root: BNode, nodes: &mut Vec<GpuNode>, mats: &mut Vec<u8>, normals: &mut Vec<u16>) -> SharedNode {
    let t = tally(&root, 0);
    let (node_at, mat_at) = (nodes.len(), mats.len());
    nodes.resize(node_at + t.nodes, GpuNode::zeroed());
    normals.resize(nodes.len(), 0);
    mats.resize(mat_at + t.mats, 0);
    let mut out = SharedNode {
        node: GpuNode::zeroed(),
        normal: 0,
    };
    spread(
        root,
        &t,
        &mut out.node,
        &mut out.normal,
        Span {
            nodes: &mut nodes[node_at..],
            normals: &mut normals[node_at..],
            mats: &mut mats[mat_at..],
            node_at,
            mat_at,
        },
    );
    out
}

/// Write `node` into `rec` (its place in its parent's block) and what is
/// below it into `span`. `t`: its tally, if it is an inner node.
fn spread(node: BNode, t: &Tally, rec: &mut GpuNode, normal: &mut u16, span: Span) {
    *normal = oct_encode(node.normal());
    match node {
        BNode::Shared { link, .. } => {
            *normal = link.normal;
            *rec = link.node;
        }
        BNode::Leaf { mask, mats: m, inline, palette, avg, class, sway, .. } => {
            span.mats.copy_from_slice(&m);
            align_leaf_payload(span.mats, span.mat_at as u32, palette != Palette::Raw);
            *rec = GpuNode {
                mask: [mask as u32, (mask >> 32) as u32],
                base: inline.map_or(span.mat_at as u32, u32::from),
                meta: leaf_meta(avg, class, sway, inline, palette),
            };
        }
        BNode::Homog { material, avg, class, res, .. } => {
            *rec = GpuNode {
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
            *rec = GpuNode {
                mask: [mask as u32, (mask >> 32) as u32],
                base: span.node_at as u32,
                meta: meta_of(avg, 0, class, 0),
            };
            let n = children.len();
            let (block, mut below) = span.nodes.split_at_mut(n);
            let (nblock, mut nbelow) = span.normals.split_at_mut(n);
            let mut mbelow = span.mats;
            let (mut node_at, mut mat_at) = (span.node_at + n, span.mat_at);
            // each child with its place and its part, the last child first
            // (its part comes first)
            static NONE: Tally = Tally { nodes: 0, mats: 0, inner: Vec::new() };
            let mut inner = t.inner.iter().rev();
            let mut jobs = Vec::with_capacity(n);
            for ((child, rec), normal) in children.into_iter().zip(block.iter_mut()).zip(nblock.iter_mut()).rev() {
                let (ct, cn, cm) = match &child {
                    BNode::Inner { .. } => {
                        let ct = inner.next().expect("a tally for every inner child");
                        (ct, ct.nodes, ct.mats)
                    }
                    BNode::Leaf { mats, .. } => (&NONE, 0, mats.len()),
                    _ => (&NONE, 0, 0),
                };
                let (a, rest) = below.split_at_mut(cn);
                below = rest;
                let (na, rest) = nbelow.split_at_mut(cn);
                nbelow = rest;
                let (ma, rest) = mbelow.split_at_mut(cm);
                mbelow = rest;
                jobs.push((child, ct, rec, normal, Span { nodes: a, normals: na, mats: ma, node_at, mat_at }));
                node_at += cn;
                mat_at += cm;
            }
            // (a subtree worth handing on is one of some size)
            if t.nodes >= 4096 {
                use rayon::prelude::*;
                jobs.into_par_iter().for_each(|(c, ct, rec, normal, span)| spread(c, ct, rec, normal, span));
            } else {
                for (c, ct, rec, normal, span) in jobs {
                    spread(c, ct, rec, normal, span);
                }
            }
        }
    }
}

/// A prefab seen as a content source in its own coordinates.
struct PrefabSource<'a>(&'a dyn Prefab);

impl VoxelSource for PrefabSource<'_> {
    fn classify(&self, _origin: [i64; 3], _size: i64) -> RegionClass {
        RegionClass::Mixed
    }
    fn sample_block(
        &self,
        origin_vox: [i64; 3],
        cell_vox: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        self.0.sample_block(origin_vox, cell_vox, mats, normal)
    }
}

/// Build every block of every prefab of `src` at full detail into the
/// arrays (after whatever they already hold).
fn build_prefabs(
    src: &dyn VoxelSource,
    reg: &MaterialRegistry,
    nodes: &mut Vec<GpuNode>,
    mats: &mut Vec<u8>,
    normals: &mut Vec<u16>,
) -> Option<Arc<PrefabTable>> {
    let block = src.instance_block();
    let prefabs = src.prefabs();
    if block == 0 || prefabs.is_empty() {
        return None;
    }
    assert!(block >= 16 && (block as u64).is_power_of_two() && block.trailing_zeros() % 2 == 0);
    let t0 = std::time::Instant::now();
    let full = BuildParams {
        depth: 0,
        anchor_vox: [0.0; 3],
        gen_angle: 0.0,
        prefabs: None,
    };
    let (n0, m0) = (nodes.len() as u32, mats.len() as u32);
    let mut dims = Vec::new();
    let mut blocks = Vec::new();
    for pf in &prefabs {
        use rayon::prelude::*;
        let d = pf.dims();
        let count = (d[0] * d[1] * d[2]) as usize;
        let built: Vec<Option<BNode>> = (0..count)
            .into_par_iter()
            .map(|i| {
                let i = i as u32;
                let b = [i % d[0], (i / d[0]) % d[1], i / (d[0] * d[1])];
                build_node(
                    &PrefabSource(pf.as_ref()),
                    &full,
                    reg,
                    [b[0] as i64 * block, b[1] as i64 * block, b[2] as i64 * block],
                    block,
                    u32::MAX,
                    None,
                )
            })
            .collect();
        blocks.push(
            built
                .into_iter()
                .map(|b| {
                    b.map(|b| {
                        let mut rec = emit(b, nodes, mats, normals);
                        if rec.node.meta & META_HOMOG != 0 {
                            // solid in true voxels: there is nothing finer
                            // to learn about it, at any distance
                            rec.node.meta |= (RES_EXACT as u32) << 26;
                        }
                        rec
                    })
                })
                .collect::<Vec<_>>(),
        );
        dims.push(d);
    }
    let table = PrefabTable {
        block,
        dims,
        blocks,
        nodes: n0..nodes.len() as u32,
        mats: m0..mats.len() as u32,
    };
    log::info!(
        "{} prefabs built in {:.2}s: {} blocks, {} nodes ({:.1} MB), {:.1} MB of voxels",
        prefabs.len(),
        t0.elapsed().as_secs_f32(),
        table.blocks.iter().map(|b| b.iter().flatten().count()).sum::<usize>(),
        table.nodes.len(),
        table.nodes.len() as f64 * 16.0 / 1e6,
        table.mats.len() as f64 / 1e6,
    );
    Some(Arc::new(table))
}

/// Nodes at least this many voxels wide build their children in parallel.
const PAR_MIN_SIZE: i64 = 1024;

pub static CLASSIFY_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static SAMPLE_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A build that was given up before it could take the machine down.
#[derive(Debug, Clone)]
pub struct BuildTooLarge {
    /// Blocks sampled when it was stopped.
    pub blocks: u64,
    /// Memory the machine had left then, and has in all (bytes).
    pub available: u64,
    pub total: u64,
}

impl std::fmt::Display for BuildTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the world asked for is too large for this machine: stopped after {:.1} million blocks with {:.1} of {:.1} GB \
             of memory left (a smaller generation angle is a finer world: each halving is about four times the blocks)",
            self.blocks as f64 / 1e6,
            self.available as f64 / 1e9,
            self.total as f64 / 1e9
        )
    }
}

impl std::error::Error for BuildTooLarge {}

/// Memory the machine has left for programs, and has in all, in bytes
/// (`None` where that cannot be told: then builds are not watched).
pub fn memory_left() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| -> Option<u64> {
        let line = text.lines().find(|l| l.starts_with(name))?;
        line[name.len()..].trim().trim_end_matches("kB").trim().parse::<u64>().ok().map(|kb| kb * 1024)
    };
    Some((field("MemAvailable:")?, field("MemTotal:")?))
}

/// The least memory a build leaves the machine: a tenth of what it has,
/// and no less than 2 GB. (The flatten that follows a build wants about
/// a fifth again of what the build took; a desktop wants the rest.)
fn memory_floor(total: u64) -> u64 {
    // (LV_BUILD_FLOOR_GB: another floor, to see the watch work)
    if let Some(gb) = std::env::var("LV_BUILD_FLOOR_GB").ok().and_then(|v| v.parse::<f64>().ok()) {
        return (gb * 1e9) as u64;
    }
    (total / 10).max(2 << 30)
}

/// [`try_build_world`], for callers with nothing to do about a world too
/// large but stop: panics with what [`BuildTooLarge`] says.
pub fn build_world(src: &dyn VoxelSource, p: &BuildParams, reg: &MaterialRegistry) -> World {
    try_build_world(src, p, reg).unwrap_or_else(|e| panic!("{e}"))
}

/// Build the world's tree. The build watches the machine's memory, and
/// gives up (freeing what it had made) rather than run it out: a
/// generation angle a few times too small asks for tens of times the
/// blocks, and a machine out of memory does not come back.
pub fn try_build_world(src: &dyn VoxelSource, p: &BuildParams, reg: &MaterialRegistry) -> Result<World, BuildTooLarge> {
    let size = 4i64.pow(p.depth);
    let t0 = std::time::Instant::now();
    // node 0 is the root; prefabs follow it, then the world itself
    let mut nodes = vec![GpuNode::zeroed()];
    let mut mats: Vec<u8> = Vec::new();
    let mut normals: Vec<u16> = vec![oct_encode([0.0, 1.0, 0.0])];
    let prefabs = build_prefabs(src, reg, &mut nodes, &mut mats, &mut normals);
    let p = &BuildParams {
        depth: p.depth,
        anchor_vox: p.anchor_vox,
        gen_angle: p.gen_angle,
        prefabs: prefabs.clone(),
    };
    use std::sync::atomic::Ordering::Relaxed;
    let (c0, s0) = (CLASSIFY_CALLS.load(Relaxed), SAMPLE_CALLS.load(Relaxed));
    let (finished, watch) = std::sync::mpsc::channel::<()>();
    let stop = AtomicBool::new(false);
    let too_large: std::sync::Mutex<Option<BuildTooLarge>> = std::sync::Mutex::new(None);
    let root = std::thread::scope(|sc| {
        // heartbeat so a long build is never silent - and the watch on
        // the machine's memory
        sc.spawn(|| {
            use std::sync::mpsc::RecvTimeoutError;
            let watch = watch;
            let mut last = std::time::Instant::now();
            let tick = std::time::Duration::from_millis(100);
            while let Err(RecvTimeoutError::Timeout) = watch.recv_timeout(tick) {
                if let Some((available, total)) = memory_left() {
                    if available < memory_floor(total) && !stop.swap(true, Relaxed) {
                        *too_large.lock().unwrap() =
                            Some(BuildTooLarge { blocks: SAMPLE_CALLS.load(Relaxed) - s0, available, total });
                    }
                }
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
        // Drop the sender before scope joins, on success or panic.
        // A short build also wakes the monitor without waiting a tick.
        let _finish_on_drop = finished;
        build_node(src, p, reg, [0, 0, 0], size, u32::MAX, Some(&stop))
    });
    if let Some(e) = too_large.lock().unwrap().take() {
        return Err(e);
    }
    log::info!(
        "classify calls: {}, sample calls: {}",
        CLASSIFY_CALLS.load(std::sync::atomic::Ordering::Relaxed),
        SAMPLE_CALLS.load(std::sync::atomic::Ordering::Relaxed)
    );
    let t_flatten = std::time::Instant::now();
    // With no content, the reserved root remains an interior node with
    // an empty mask. Edits can insert any of its children later.
    if let Some(root) = root {
        let rec = if std::env::var_os("LV_EMIT_SERIAL").is_some() {
            emit(root, &mut nodes, &mut mats, &mut normals)
        } else {
            emit_spread(root, &mut nodes, &mut mats, &mut normals)
        };
        nodes[0] = rec.node;
        normals[0] = rec.normal;
    }
    normals.resize(nodes.len(), 0);
    let t_flatten = t_flatten.elapsed().as_secs_f32();
    // exact per-level histogram of the final tree
    let mut hist = vec![[0u64; 3]; p.depth as usize + 1];
    let mut links = 0u64;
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
        if kind == 2 && prefabs.as_deref().is_some_and(|t| t.is_link(n)) {
            links += 1;
            continue; // shared: counted once, where it was built
        }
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
    if links > 0 {
        log::info!("  {links} prefab blocks placed");
    }
    log::info!(
        "built in {:.2}s (flatten {:.2}s): {} nodes ({:.1} MB), {} mats ({:.1} MB), root {size} voxels wide",
        t0.elapsed().as_secs_f32(),
        t_flatten,
        nodes.len(),
        (nodes.len() * 16) as f64 / 1e6,
        mats.len(),
        mats.len() as f64 / 1e6,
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
    Ok(World {
        material_pairs: material_pairs_enabled(),
        nodes,
        materials_packed,
        normals_packed,
        root_size_vox: size as u64,
        material_count,
        prefabs,
    })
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
/// Is the point inside transparent matter - under water? (More exactly:
/// in an occupied cell of a block that is mostly transparent.)
pub fn submerged(nodes: &[GpuNode], root: u32, root_size: u64, p: [f64; 3]) -> bool {
    let s = root_size as f64;
    if p.iter().any(|&v| v < 0.0 || v >= s) {
        return false;
    }
    let (mut idx, mut origin, mut size) = (root, [0f64; 3], s);
    loop {
        let n = &nodes[idx as usize];
        let cell = size / 4.0;
        let ci = [0, 1, 2].map(|a| (((p[a] - origin[a]) / cell) as u64).min(3));
        let bit = ci[0] + ci[1] * 4 + ci[2] * 16;
        let mask = n.mask[0] as u64 | ((n.mask[1] as u64) << 32);
        if mask & (1 << bit) == 0 {
            return false;
        }
        if n.meta & (META_LEAF | META_HOMOG) != 0 {
            return (n.meta >> 24) as u8 & CLASS_CLEAR != 0;
        }
        idx = n.base + (mask & ((1u64 << bit) - 1)).count_ones();
        origin = [0, 1, 2].map(|a| origin[a] + ci[a] as f64 * cell);
        size = cell;
    }
}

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
    near.material_pairs |= far.material_pairs;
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
        if !n.has_direct_material() {
            n.base += if n.meta & META_LEAF != 0 { mat_off } else { node_off };
        }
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

mod compare;
pub use compare::compare_trees;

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
        prefabs: None,
    };
    let mut cell = size / 4;
    for levels in 1..=max_levels {
        cell /= 4;
        if cell < 1 {
            break;
        }
        if subdivide(src, &p, reg, origin, size, levels, None).is_none() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod leaf_material_tests {
    use super::*;
    use crate::material::Material;

    #[test]
    #[should_panic(expected = "bad column")]
    fn a_failing_generator_can_unwind_past_the_memory_monitor() {
        struct Fault;
        impl VoxelSource for Fault {
            fn classify(&self, _: [i64; 3], _: i64) -> RegionClass { RegionClass::Mixed }
            fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                panic!("bad column")
            }
        }
        let params = BuildParams { depth: 1, anchor_vox: [0.0; 3], gen_angle: 0.0, prefabs: None };
        build_world(&Fault, &params, &MaterialRegistry::new());
    }

    #[test]
    fn sparse_subdivision_retains_original_bits_and_sample_order() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

        const TEST: u64 = 1 | 1 << 3 | 1 << 17 | 1 << 63;
        struct Sparse {
            cell: i64,
            visited: AtomicU64,
        }
        impl VoxelSource for Sparse {
            fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
                RegionClass::Mixed
            }

            fn child_mask(&self, _: [i64; 3], _: i64) -> u64 {
                TEST
            }

            fn sample_block(&self, p: [i64; 3], _: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                let [x, y, z] = p.map(|a| a / self.cell);
                let bit = x + 4 * y + 16 * z;
                let m = 1u64 << bit;
                assert_eq!(self.visited.fetch_or(m, Relaxed) & m, 0);
                mats.fill(bit as u8 + 1);
                if bit == 17 { 0 } else { u64::MAX }
            }
        }

        let params = BuildParams { depth: 0, anchor_vox: [1e12; 3], gen_angle: 1., prefabs: None };
        let reg = MaterialRegistry::new();
        for (size, budget) in [(16, 1), (64, 1), (PAR_MIN_SIZE, u32::MAX)] {
            let source = Sparse { cell: size / 4, visited: AtomicU64::new(0) };
            let node = subdivide(&source, &params, &reg, [0; 3], size, budget, None);
            assert_eq!(source.visited.load(Relaxed), TEST);
            let Some(BNode::Inner { children, mask, .. }) = node else { panic!("expected sparse interior") };
            assert_eq!(mask, TEST ^ (1 << 17));
            let mats: Vec<_> = children.iter().map(|node| match node {
                BNode::Homog { material, .. } => *material,
                _ => panic!("expected homogeneous children"),
            }).collect();
            assert_eq!(mats, [1, 4, 64]);
        }
    }

    #[test]
    fn count_only_the_work_a_child_reaches_before_cancellation() {
        let reg = MaterialRegistry::new();
        let params = BuildParams { depth: 0, anchor_vox: [0.; 3], gen_angle: 0., prefabs: None };
        let src = TwoCells([2, 3]);
        let mut counts = BuildCounts::default();
        let mut run = |size, stop| {
            build_counted(&src, &params, &reg, [0; 3], size, 0, Some(&AtomicBool::new(stop)), &mut counts)
        };
        assert!(run(16, false).is_some());
        assert!(run(4, false).is_some());
        assert!(run(64, true).is_none());
        assert_eq!((counts.classified, counts.sampled), (1, 2));
    }

    #[test]
    fn column_tops_match_the_reference_sum_for_both_index_spaces() {
        // Distinct low-order fractions make any change in the addition
        // order visible when the result is compared bit for bit.
        let colour = |bit: usize| {
            [0.013_f32, 0.017, 0.019].map(|f| (f * (bit + 1) as f32).fract())
        };
        let mut state = 0x3774_a51e_7e19_4a5du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..4096 {
            let mask = match round {
                0..64 => 1 << round,
                64..128 => u64::MAX,
                _ => next(),
            };
            let clear: u64 = match round {
                0..=64 => 0,
                65..128 => !(1 << (round - 64)),
                _ => next(),
            };
            let Some(expected) = top_mean(mask, |bit| {
                (clear & (1 << bit) == 0).then(|| colour(bit))
            }) else {
                continue;
            };
            let mut cells = ColumnTops::default();
            let mut children = ColumnTops::default();
            let mut compact = Vec::new();
            for bit in 0..64 {
                if mask & (1 << bit) == 0 {
                    continue;
                }
                if clear & (1 << bit) == 0 {
                    cells.show(bit, bit);
                    children.show(bit, compact.len());
                }
                compact.push(colour(bit));
            }
            assert_eq!(cells.mean(colour), expected);
            assert_eq!(children.mean(|i| compact[i]), expected);
        }
    }

    struct TwoCells([u8; 2]);

    impl VoxelSource for TwoCells {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            RegionClass::Mixed
        }

        fn sample_block(&self, _: [i64; 3], _: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            mats[1] = self.0[0];
            mats[61] = self.0[1];
            (1 << 1) | (1 << 61)
        }
    }

    #[test]
    fn two_material_groups_decode_at_all_word_offsets_and_occupancy_counts() {
        for cells in 2..=64usize {
            let mask = u64::MAX >> (64 - cells);
            let original: Vec<u8> = (0..cells).map(|i| if i % 7 < 2 { 254 } else { 9 }).collect();
            for base in 0..4 {
                let packed = pack_material_pair(&original);
                let pair = packed.is_some();
                let mut payload = packed.unwrap_or_else(|| original.clone());
                assert_eq!(pair, 4 * cells.div_ceil(16) + 3 < cells);
                let n = GpuNode {
                    base, mask: [mask as u32, (mask >> 32) as u32],
                    meta: META_LEAF | if pair { META_MATERIAL_PAIR } else { 0 },
                };
                assert_eq!(leaf_bytes(mask, n.meta), payload.len());
                align_leaf_payload(&mut payload, base, pair);
                let mut bytes = vec![0; base as usize];
                bytes.extend_from_slice(&payload);
                for (rank, &expected) in original.iter().enumerate() {
                    assert_eq!(n.leaf_material(&bytes, rank as u32), expected);
                }
                assert_eq!(n.leaf_payload(&bytes).len(), if pair { 4 * cells.div_ceil(16) } else { cells });
            }
        }
        let mut three = vec![5; 64];
        three[30] = 6;
        three[31] = 7;
        assert!(pack_material_pair(&three).is_none());
    }

    #[test]
    fn pair_palette_is_local_to_each_word_including_the_tail() {
        let mut original = [213; 57];
        for (rank, v) in original.iter_mut().enumerate().skip(16) {
            *v = (rank / 16 * 2 + (rank % 3 == 0) as usize) as u8;
        }
        for base in 0..4 {
            let mut words = pack_material_pair(&original).unwrap();
            let node = GpuNode {
                mask: [0x0fff_ffff, 0x1fff_ffff], base,
                meta: META_LEAF | META_MATERIAL_PAIR,
            };
            assert_eq!(leaf_bytes(0x1fff_ffff_0fff_ffff, node.meta), words.len());
            align_leaf_payload(&mut words, base, true);
            let mut bytes = vec![0; base as usize];
            bytes.extend(words);
            for (i, m) in original.iter().enumerate() {
                assert_eq!(node.leaf_material(&bytes, i as u32), *m);
            }
        }
        original[56] = 98;
        assert!(pack_material_pair(&original).is_none());
    }

    #[test]
    fn four_material_groups_and_wind_round_trip_at_every_alignment() {
        for len in 2..=64usize {
            let mask = u64::MAX >> (64 - len);
            for unique in [1, 2, 3, 4, 5] {
                let original: Vec<u8> = (0..len)
                    .map(|i| [10, 255, 7, 102, 18][i % unique])
                    .collect();
                for wind in [0, 0x801008438fffc331 & mask] {
                    let packed = pack_leaf(&original, wind);
                    let fits = 4 * len.div_ceil(16) + 3 + if unique > 2 { 4 } else { 0 } < len;
                    assert_eq!(packed.is_some(), unique < 5 && fits);
                    let Some((palette, encoded)) = packed else { continue };
                    let meta = leaf_meta([0.; 3], 0, wind != 0, None, palette);
                    assert_eq!(leaf_bytes(mask, meta), encoded.len());
                    for base in 0..4 {
                        let n = GpuNode { base, mask: [mask as u32, (mask >> 32) as u32], meta };
                        assert!(!n.has_direct_material());
                        let mut block = encoded.clone();
                        align_leaf_payload(&mut block, base, true);
                        let mut bytes = vec![0; base as usize];
                        bytes.extend(block);
                        let logical = n.leaf_payload(&bytes);
                        assert_eq!(logical, &encoded[..encoded.len() - 3]);
                        if wind != 0 { assert!(logical.ends_with(&wind.to_le_bytes())); }
                        for (k, &mat) in original.iter().enumerate() {
                            assert_eq!(n.leaf_material(&bytes, k as u32), mat);
                        }
                    }
                }
            }
        }
        // Three complete pair words followed by a third colour. The
        // rejected layout must leave no bits in the new palette.
        let mut table = [10; 64];
        table[50..54].fill(20);
        table[60] = 30;
        assert_eq!(pack_leaf(&table, 0).unwrap().0, Palette::Quad);
    }

    #[test]
    fn a_thin_interface_survives_even_when_all_children_are_classified_opaque() {
        let params = BuildParams { depth: 2, anchor_vox: [0.0; 3], gen_angle: 0.0, prefabs: None };
        let mut reg = MaterialRegistry::new();
        reg.set(17, "stone", Material::solid([0.4; 3], 0.0, 0.0));
        reg.set(39, "glass", Material::clear([0.02; 3], [0.3; 3], 0.04));
        for (cells, want) in [
            ([17, 17], 0),
            ([17, 39], CLASS_INTERFACE),
            ([39, 39], CLASS_CLEAR),
        ] {
            let world = build_world(&TwoCells(cells), &params, &reg);
            assert_eq!(world.nodes.len(), 65);
            for node in &world.nodes {
                assert_eq!(packed_class(node.meta), want);
            }
        }
        for res in 0..=RES_EXACT {
            let meta = meta_of([0.1; 3], META_HOMOG, CLASS_CLEAR, res);
            assert_eq!(packed_class(meta), CLASS_CLEAR);
            assert_eq!(homog_res(meta), res);
            let node = GpuNode { mask: [u32::MAX; 2], base: 39, meta };
            let shared = BNode::Shared {
                link: SharedNode { node, normal: 0 },
                avg: meta_avg(meta),
                normal: [0., 1., 0.],
                class: packed_class(meta),
            };
            assert_eq!(shared.clear_material(), 39);
        }
    }

    #[test]
    fn sparse_leaf_keeps_occupancy_and_only_owns_necessary_material_bytes() {
        let params = BuildParams { depth: 1, anchor_vox: [0.0; 3], gen_angle: 0.0, prefabs: None };
        let mut reg = MaterialRegistry::new();
        let solid = Material::solid([0.4; 3], 0.0, 0.0);
        reg.set(234, "stone", solid);
        reg.set(235, "grass", solid.swaying());
        let inline = build_world(&TwoCells([234, 234]), &params, &reg);
        let mut mixed = build_world(&TwoCells([234, 235]), &params, &reg);
        let grass = build_world(&TwoCells([235, 235]), &params, &reg);
        for world in [&inline, &mixed, &grass] {
            assert_eq!(world.nodes[0].mask, [2, 1 << 29]);
            assert_ne!(world.nodes[0].meta & META_LEAF, 0);
        }
        assert_eq!(inline.material_count, 0);
        assert_eq!(inline.nodes[0].base, 234);
        assert!(inline.nodes[0].has_direct_material());
        for (world, ids, sway) in [(&mixed, [234, 235], 1u64 << 61),
                                    (&grass, [235, 235], (1u64 << 1) | (1u64 << 61))] {
            assert!(!world.nodes[0].has_direct_material());
            assert_eq!(world.material_count, 10);
            let bytes: &[u8] = bytemuck::cast_slice(&world.materials_packed);
            assert_eq!(bytes[..2], ids);
            assert_eq!(bytes[2..10], sway.to_le_bytes());
        }
        let far = append_world(&mut mixed, &inline);
        assert_eq!(mixed.nodes[far as usize].base, 234);
        let prior_material_words = mixed.materials_packed.len();
        let far = append_world(&mut mixed, &grass);
        assert_eq!(mixed.nodes[far as usize].base as usize, prior_material_words * 4);
    }
}
