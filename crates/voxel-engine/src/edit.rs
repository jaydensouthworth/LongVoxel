//! Edits: voxels changed by hand or by what happens in a scene, laid over
//! whatever a [`VoxelSource`] generates.
//!
//! A world is its source's content and, on top, an [`EditLayer`]: for each
//! voxel that has been changed, what it is now (a material, or nothing).
//! [`Edited`] is the two seen as one source - the engine asks it exactly
//! as it asks any other, so the tree it draws, the physics that queries
//! it and anything else that reads the world agree about a hole that has
//! been dug or a wall that has been built. Only what was changed is
//! kept: a world that is all procedural costs nothing here, one that is
//! all placed by hand is one large edit, and anything between is both.
//!
//! Coarser cells follow the rule every source keeps (see `source.rs`): a
//! cell is filled if anything in it may be. One whose voxels have all
//! been taken away is empty; one that has had a voxel put into it is
//! filled.

pub mod archive;
mod residency;
pub use residency::{ChunkSummary, EditPage, EditResidency};
mod patch;
pub use patch::EditPatch;
mod far;
pub use far::{EditGrid, FarEdits};

use crate::source::{InstanceRef, Prefab, RegionClass, VoxelSource};
use std::collections::{HashMap, HashSet};

/// The hash of a block's or a chunk's place. (The standard one, made to
/// stand up to keys chosen in malice, was a tenth of the simulation's
/// time with a dozen blasts going: every chunk it builds, and every dig's
/// search for what has come loose, asks these maps many times over.)
#[derive(Default, Clone, Copy)]
pub struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut v = [0u8; 8];
            v[..part.len()].copy_from_slice(part);
            self.write_u64(u64::from_le_bytes(v));
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_i64(&mut self, v: i64) {
        self.write_u64(v as u64);
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
}

pub type Keyed = std::hash::BuildHasherDefault<KeyHasher>;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Edge of the blocks edits are kept in, voxels.
const CHUNK: i64 = 16;
/// Block sizes the layer keeps note of having edits in: 16, 64, ... up to
/// 16 * 4^(LEVELS-1) voxels (65 km).
const LEVELS: usize = 11;

/// A shape whose voxels can all be made one thing at a stroke
/// ([`EditLayer::fill`]): a crater, a tunnel's bore, a wall. Kept as
/// itself, a large one costs nothing to hold however many voxels it is
/// of, and is the same at every size of cell it is asked about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Every voxel whose middle is within `r` (voxels) of `c`.
    Ball { c: [f64; 3], r: f64 },
    /// The voxels `lo..=hi`.
    Box { lo: [i64; 3], hi: [i64; 3] },
}

/// How much of a box of voxels a shape holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    None,
    Some,
    All,
}

impl Shape {
    /// The box of voxels it may hold, both corners included.
    pub fn bounds(&self) -> ([i64; 3], [i64; 3]) {
        match *self {
            Shape::Ball { c, r } => (c.map(|v| (v - r).floor() as i64), c.map(|v| (v + r).ceil() as i64)),
            Shape::Box { lo, hi } => (lo, hi),
        }
    }

    /// Is the voxel `p` of it?
    #[inline]
    pub fn holds(&self, p: [i64; 3]) -> bool {
        match *self {
            Shape::Ball { c, r } => {
                let d = [p[0] as f64 + 0.5 - c[0], p[1] as f64 + 0.5 - c[1], p[2] as f64 + 0.5 - c[2]];
                d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= r * r
            }
            Shape::Box { lo, hi } => (0..3).all(|a| p[a] >= lo[a] && p[a] <= hi[a]),
        }
    }

    /// Of the voxels `lo..=hi`: all of them, some, none? (Exactly: the
    /// voxel of a box nearest a ball's middle is the nearest on each
    /// axis, the farthest is at a corner.)
    pub fn cover(&self, lo: [i64; 3], hi: [i64; 3]) -> Cover {
        match *self {
            Shape::Ball { c, r } => {
                let (mut near, mut far) = (0.0f64, 0.0f64);
                for a in 0..3 {
                    let (l, h) = (lo[a] as f64 + 0.5, hi[a] as f64 + 0.5);
                    let n = (c[a].floor() + 0.5).clamp(l, h) - c[a];
                    let f = (l - c[a]).abs().max((h - c[a]).abs());
                    near += n * n;
                    far += f * f;
                }
                if far <= r * r {
                    Cover::All
                } else if near <= r * r {
                    Cover::Some
                } else {
                    Cover::None
                }
            }
            Shape::Box { lo: l, hi: h } => {
                if (0..3).any(|a| hi[a] < l[a] || lo[a] > h[a]) {
                    Cover::None
                } else if (0..3).all(|a| lo[a] >= l[a] && hi[a] <= h[a]) {
                    Cover::All
                } else {
                    Cover::Some
                }
            }
        }
    }

    /// Is every voxel of `other` one of this?
    fn holds_all(&self, other: &Shape) -> bool {
        match (*self, *other) {
            (Shape::Ball { c, r }, Shape::Ball { c: oc, r: or }) => {
                let d: f64 = (0..3).map(|a| (c[a] - oc[a]).powi(2)).sum();
                d.sqrt() + or <= r
            }
            _ => {
                let (lo, hi) = other.bounds();
                self.cover(lo, hi) == Cover::All
            }
        }
    }

    /// How many voxels its box is of (what it would be to keep voxel by
    /// voxel).
    fn box_voxels(&self) -> f64 {
        let (lo, hi) = self.bounds();
        (0..3).map(|a| (hi[a] - lo[a] + 1) as f64).product()
    }
}

/// A shape larger than this many voxels (its box) is kept as a shape;
/// a smaller one is written out voxel by voxel, so that no number of
/// spadefuls makes a list to be gone through (a ball of 2.5 m).
const KEPT_AS_SHAPE: f64 = 81.0 * 81.0 * 81.0;

#[derive(Clone)]
struct EditChunk {
    /// Which voxels are changed: row `y + 16 z`, bit `x`.
    set: [u16; 256],
    /// What every changed voxel is now (0: nothing), while they are all
    /// the same - as those of a pit, or of a tree taken away, are: a
    /// ninth of the room.
    one: u8,
    /// What each is, `x + 16 (y + 16 z)`, once they differ.
    mats: Option<Box<[u8; 4096]>>,
    /// How many of the changed voxels are something (not taken away):
    /// see [`EditLayer::put`].
    put: u16,
}

impl EditChunk {
    #[inline]
    fn mat(&self, i: usize) -> u8 {
        match &self.mats {
            Some(m) => m[i],
            None => self.one,
        }
    }

    fn any(&self) -> bool {
        self.set.iter().any(|&r| r != 0)
    }
}

/// A shape made one thing (`mat`; 0: nothing), and its box.
struct Op {
    seq: u64,
    shape: Shape,
    mat: u8,
    lo: [i64; 3],
    hi: [i64; 3],
    /// Only its voxels at or below this height are made so (`i64::MAX`:
    /// all of them): a hollow filling with water is its shape up to the
    /// water's level, which rises ([`EditLayer::raise`]).
    top: i64,
    /// (taken out again: a later one holds all of it)
    dead: bool,
}

impl Op {
    #[inline]
    fn holds(&self, p: [i64; 3]) -> bool {
        p[1] <= self.top && self.shape.holds(p)
    }

    /// Actual voxel extent, including the cap of a partially raised fill.
    fn written_bounds(&self) -> Option<([i64; 3], [i64; 3])> {
        let (mut lo, mut hi) = (self.lo, self.hi);
        hi[1] = hi[1].min(self.top);
        if (0..3).any(|a| hi[a] < lo[a]) {
            return None;
        }
        if let Shape::Ball { c, .. } = self.shape {
            // On each axis the extreme attainable voxel has the other two
            // coordinates nearest the centre (within the height cap).
            let nearest = [0, 1, 2].map(|a| (c[a].floor() as i64).clamp(lo[a], hi[a]));
            if !self.shape.holds(nearest) {
                return None;
            }
            for a in 0..3 {
                let inside = |v| {
                    let mut p = nearest;
                    p[a] = v;
                    self.shape.holds(p)
                };
                let mut far = nearest[a];
                while lo[a] < far {
                    let mid = lo[a] + (far - lo[a]) / 2;
                    if inside(mid) {
                        far = mid;
                    } else {
                        lo[a] = mid + 1;
                    }
                }
                let mut near = nearest[a];
                while near < hi[a] {
                    let mid = hi[a] - (hi[a] - near) / 2;
                    if inside(mid) {
                        near = mid;
                    } else {
                        hi[a] = mid - 1;
                    }
                }
            }
        }
        Some((lo, hi))
    }

    fn cover(&self, lo: [i64; 3], hi: [i64; 3]) -> Cover {
        if lo[1] > self.top {
            Cover::None
        } else if hi[1] <= self.top {
            self.shape.cover(lo, hi)
        } else {
            match self.shape.cover(lo, [hi[0], self.top, hi[2]]) {
                Cover::None => Cover::None,
                _ => Cover::Some,
            }
        }
    }
}

/// The voxels that have been changed, and to what: shapes, in the order
/// they were made, and over them single voxels. (A voxel changed by
/// itself is as it was last made; one in a shape made since is the
/// shape's.)
#[derive(Default)]
pub struct EditLayer {
    archive: Option<Box<residency::Archive>>,
    chunks: HashMap<[i64; 3], Box<EditChunk>, Keyed>,
    /// By level: the blocks of 16 * 4^level voxels that hold a changed
    /// voxel.
    index: [HashSet<[i64; 3], Keyed>; LEVELS],
    /// By level: for each block of 16 * 4^level voxels, how many chunks
    /// in it hold a voxel that was put in one by one - made something,
    /// where a shape or the world beneath may have nothing. A cell of
    /// any size that holds one is a cell with something in it
    /// (`Edited::sample_block`): a wall built in the air is there from
    /// as far as its cell is drawn, and the streamer, which looks again
    /// only into cells that have something, finds it when the camera
    /// comes. (Cells larger than a chunk took no note of voxels changed
    /// one by one: such a wall, once the tree about it had been made
    /// coarse, was not in the tree at any distance again.)
    ///
    /// Counted, not noted: where water has run through, or rubble has
    /// been dug away again, nothing is left of it - the same layer is
    /// the same world, however it came to be.
    put: [HashMap<[i64; 3], u32, Keyed>; LEVELS],
    ops: Vec<Op>,
    next_seq: u64,
    /// Only slowly rising fills need an external handle. Compact archives
    /// preserve its sequence even after older overwritten shapes are gone.
    fills: HashMap<u64, usize, Keyed>,
    /// By level: the shapes no larger than that level's blocks (and
    /// larger than the level's below), by the blocks they are in.
    op_blocks: [HashMap<[i64; 3], Vec<u32>, Keyed>; LEVELS],
    op_level: [Vec<u32>; LEVELS],
    /// Shapes wider than the coarsest bucket are tested by their bounds.
    /// Such a shape should take one record even if it spans a continent.
    oversized: Vec<u32>,
    /// The box of all the shapes.
    op_bounds: Option<([i64; 3], [i64; 3])>,
}

fn level_of(size: i64) -> Option<usize> {
    let mut s = CHUNK;
    for l in 0..LEVELS {
        if s == size {
            return Some(l);
        }
        s *= 4;
    }
    None
}

/// Index cells overlapped by the inclusive world-space box. A window
/// slides in sixteenths of its size, so its upper levels can straddle
/// the boundaries of the absolute edit index.
fn cells_in(lo: [i64; 3], hi: [i64; 3], unit: i64) -> impl Iterator<Item = [i64; 3]> {
    let lo = lo.map(|v| v.div_euclid(unit));
    let hi = hi.map(|v| v.div_euclid(unit));
    (lo[2]..=hi[2]).flat_map(move |z| {
        (lo[1]..=hi[1]).flat_map(move |y| (lo[0]..=hi[0]).map(move |x| [x, y, z]))
    })
}

/// What has been done to a box of voxels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Touch {
    /// Nothing.
    None,
    /// All of it has been made this (0: nothing).
    All(u8),
    /// Some of it has been changed.
    Some,
}

impl EditLayer {
    pub fn is_empty(&self) -> bool {
        self.index[0].is_empty() && self.op_bounds.is_none()
    }

    /// Make the voxel at `p` be `mat` (0: nothing).
    /// The chunk `key` has come to hold a voxel that was put in, or has
    /// lost its last: every block it is in is told.
    fn put_crossed(&mut self, key: [i64; 3], has: bool) {
        let mut k = key;
        for level in self.put.iter_mut() {
            if has {
                *level.entry(k).or_insert(0) += 1;
            } else {
                match level.get_mut(&k) {
                    Some(n) if *n > 1 => *n -= 1,
                    _ => {
                        level.remove(&k);
                    }
                }
            }
            k = k.map(|v| v.div_euclid(4));
        }
    }

    /// The far and detailed grids need not line up. Look in the sparse
    /// index at a scale at which this box covers at most eight buckets.
    fn indexed_box(&self, (lo, hi): ([i64; 3], [i64; 3]), puts: bool) -> bool {
        if self.index[0].is_empty() {
            return false;
        }
        let span = (0..3).map(|a| hi[a].abs_diff(lo[a])).max().unwrap();
        let mut unit = CHUNK;
        let mut level = 0;
        while level + 1 < LEVELS && (unit as u64) <= span {
            unit *= 4;
            level += 1;
        }
        let from = lo.map(|v| v.div_euclid(unit));
        let to = hi.map(|v| v.div_euclid(unit));
        if (0..3).any(|a| to[a] - from[a] > 1) {
            let inside = |p: &[i64; 3]| (0..3).all(|a| from[a] <= p[a] && p[a] <= to[a]);
            return if puts { self.put[level].keys().any(inside) } else { self.index[level].iter().any(inside) };
        }
        cells_in(lo, hi, unit).any(|p| {
            if puts { self.put[level].contains_key(&p) } else { self.index[level].contains(&p) }
        })
    }

    /// Find a solid voxel in this exact box, regardless of alignment. The
    /// index skips empty space; a boundary chunk checks only its own rows.
    fn added_in(&self, bounds: ([i64; 3], [i64; 3])) -> Option<u8> {
        self.first_write(bounds, true)
    }

    fn first_write(&self, bounds @ (lo, hi): ([i64; 3], [i64; 3]), solids_only: bool) -> Option<u8> {
        if !self.indexed_box(bounds, solids_only) {
            return None;
        }
        let kl = lo.map(|v| v.div_euclid(CHUNK));
        let kh = hi.map(|v| v.div_euclid(CHUNK));
        if kl == kh {
            if (0..3).all(|a| lo[a].rem_euclid(CHUNK) == 0 && hi[a].rem_euclid(CHUNK) == CHUNK-1) {
                if let Some(first) = self.clean_first(&kl, solids_only) { return first; }
            }
            let chunk = self.chunk(&kl)?;
            let low = lo.map(|v| v.rem_euclid(CHUNK) as usize);
            let high = hi.map(|v| v.rem_euclid(CHUNK) as usize);
            let xs = (u16::MAX << low[0]) & (u16::MAX >> (15 - high[0]));
            for z in low[2]..=high[2] {
                for y in low[1]..=high[1] {
                    let row = y + 16 * z;
                    let mut bits = chunk.set[row] & xs;
                    while bits != 0 {
                        let x = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        let m = chunk.mat(x + 16 * row);
                        if !solids_only || m != 0 {
                            return Some(m);
                        }
                    }
                }
            }
            return None;
        }
        // Split the longest axis at a chunk edge, checking the lower half
        // first. Each half rejects itself with the sparse index.
        let a = (0..3).rev().max_by_key(|&a| kh[a] - kl[a]).unwrap();
        let split = (kl[a] + (kh[a] - kl[a]) / 2 + 1) * CHUNK;
        let mut lower_hi = hi;
        lower_hi[a] = split - 1;
        let mut upper_lo = lo;
        upper_lo[a] = split;
        self.first_write((lo, lower_hi), solids_only).or_else(|| self.first_write((upper_lo, hi), solids_only))
    }

    /// What a voxel put in one by one somewhere in the cube at `origin`
    /// is made of, if there is one (`size`: 16 * 4^n voxels): of those in it, the first by where it is - the
    /// lowest block of each smaller size in z, then y, then x, and in its
    /// chunk the first voxel likewise. (By where, and not by when it was
    /// put: the same layer answers the same.)
    pub fn put_in(&self, origin: [i64; 3], size: i64) -> Option<u8> {
        let mut l = level_of(size)?;
        if origin.iter().any(|v| v.rem_euclid(size) != 0) {
            return self.added_in((origin, origin.map(|v| v + size - 1)));
        }
        let mut k = origin.map(|v| v.div_euclid(size));
        if !self.put[l].contains_key(&k) {
            return None;
        }
        while l > 0 {
            l -= 1;
            let base = k.map(|v| v * 4);
            let mut found = None;
            'find: for z in 0..4 {
                for y in 0..4 {
                    for x in 0..4 {
                        let c = [base[0] + x, base[1] + y, base[2] + z];
                        if self.put[l].contains_key(&c) {
                            found = Some(c);
                            break 'find;
                        }
                    }
                }
            }
            k = found?;
        }
        if let Some(solid) = self.clean_first(&k, true) { return solid; }
        let chunk = self.chunk(&k)?;
        for (row, &bits) in chunk.set.iter().enumerate() {
            let mut bits = bits;
            while bits != 0 {
                let x = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let m = chunk.mat(x + 16 * row);
                if m != 0 {
                    return Some(m);
                }
            }
        }
        None
    }

    pub fn set(&mut self, p: [i64; 3], mat: u8) {
        let key = p.map(|v| v.div_euclid(CHUNK));
        let l = p.map(|v| v.rem_euclid(CHUNK) as usize);
        if !self.promote(&key) { return; }
        let chunk = self
            .chunks
            .entry(key)
            .or_insert_with(|| Box::new(EditChunk { set: [0; 256], one: mat, mats: None, put: 0 }));
        let at = l[0] + 16 * (l[1] + 16 * l[2]);
        let was_put = (chunk.set[l[1] + 16 * l[2]] >> l[0]) & 1 != 0 && chunk.mat(at) != 0;
        if chunk.mats.is_none() && chunk.one != mat {
            if chunk.any() {
                chunk.mats = Some(Box::new([chunk.one; 4096]));
            } else {
                chunk.one = mat;
            }
        }
        chunk.set[l[1] + 16 * l[2]] |= 1 << l[0];
        if let Some(m) = chunk.mats.as_mut() {
            m[at] = mat;
        }
        let had = chunk.put > 0;
        chunk.put = chunk.put + (mat != 0) as u16 - was_put as u16;
        let has = chunk.put > 0;
        if had != has {
            self.put_crossed(key, has);
        }
        let mut k = key;
        for level in self.index.iter_mut() {
            if !level.insert(k) {
                break; // (and so every block above it is noted already)
            }
            k = k.map(|v| v.div_euclid(4));
        }
    }

    /// The shapes that may hold any of the voxels `lo..=hi`, oldest
    /// first.
    fn ops_in(&self, lo: [i64; 3], hi: [i64; 3], out: &mut Vec<u32>) {
        out.clear();
        let Some((blo, bhi)) = self.op_bounds else { return };
        if (0..3).any(|a| hi[a] < blo[a] || lo[a] > bhi[a]) {
            return;
        }
        let mut block = CHUNK;
        for l in 0..LEVELS {
            if !self.op_level[l].is_empty() {
                let (kl, kh) = (lo.map(|v| v.div_euclid(block)), hi.map(|v| v.div_euclid(block)));
                let blocks = (0..3).map(|a| (kh[a] - kl[a] + 1).min(9)).product::<i64>();
                let mut take = |i: u32| {
                    let op = &self.ops[i as usize];
                    if !op.dead && (0..3).all(|a| hi[a] >= op.lo[a] && lo[a] <= op.hi[a]) {
                        out.push(i);
                    }
                };
                if blocks <= 8 {
                    if l + 1 == LEVELS { self.oversized.iter().for_each(|&i| take(i)); }
                    for z in kl[2]..=kh[2] {
                        for y in kl[1]..=kh[1] {
                            for x in kl[0]..=kh[0] {
                                if let Some(list) = self.op_blocks[l].get(&[x, y, z]) {
                                    list.iter().for_each(|&i| take(i));
                                }
                            }
                        }
                    }
                } else {
                    self.op_level[l].iter().for_each(|&i| take(i));
                }
            }
            block *= 4;
        }
        out.sort_unstable();
        out.dedup();
    }

    /// What the shapes have made of the voxel at `p`, if it is in any.
    fn op_at(&self, p: [i64; 3]) -> Option<u8> {
        self.op_bounds?;
        let mut ops = Vec::new();
        self.ops_in(p, p, &mut ops);
        ops.iter().rev().map(|&i| &self.ops[i as usize]).find(|op| op.holds(p)).map(|op| op.mat)
    }

    /// What the voxel at `p` has been made, if it has been changed.
    pub fn get(&self, p: [i64; 3]) -> Option<u8> {
        self.try_get(p).ok().flatten()
    }

    /// Exact read with an error for an unreadable or damaged authored page.
    pub fn try_get(&self, p: [i64; 3]) -> anyhow::Result<Option<u8>> {
        if let Some(chunk) = self.try_chunk(&p.map(|v| v.div_euclid(CHUNK)))? {
            let l = p.map(|v| v.rem_euclid(CHUNK) as usize);
            if (chunk.set[l[1] + 16 * l[2]] >> l[0]) & 1 != 0 {
                return Ok(Some(chunk.mat(l[0] + 16 * (l[1] + 16 * l[2]))));
            }
        }
        Ok(self.op_at(p))
    }

    /// Count positive and empty individual edits in a cube up to a chunk
    /// across. Return one positive material if present.
    fn count(&self, origin: [i64; 3], size: i64) -> (u32, u32, u8) {
        let hi = origin.map(|v| v + size - 1);
        let (mut some, mut none, mut which) = (0, 0, 0u8);
        for key in cells_in(origin, hi, CHUNK) {
            let Some(chunk) = self.chunk(&key) else { continue };
            let base = key.map(|v| v * CHUNK);
            let lo = [0, 1, 2].map(|a| (origin[a] - base[a]).max(0) as usize);
            let end = [0, 1, 2].map(|a| (hi[a] - base[a] + 1).min(CHUNK) as usize);
            let x_mask = ((1u32 << end[0]) - (1u32 << lo[0])) as u16;
            for z in lo[2]..end[2] {
                for y in lo[1]..end[1] {
                    let mut row = chunk.set[y + 16 * z] & x_mask;
                    while row != 0 {
                        let x = row.trailing_zeros() as usize;
                        row &= row - 1;
                        match chunk.mat(x + 16 * (y + 16 * z)) {
                            0 => none += 1,
                            m => {
                                some += 1;
                                which = m;
                            }
                        }
                    }
                }
            }
        }
        (some, none, which)
    }

    /// The corners of the cell `bit` of the block at `origin` whose
    /// cells are `cell` wide.
    #[inline]
    fn cell_box(origin: [i64; 3], cell: i64, bit: i64) -> ([i64; 3], [i64; 3]) {
        let o = [origin[0] + (bit & 3) * cell, origin[1] + ((bit >> 2) & 3) * cell, origin[2] + (bit >> 4) * cell];
        (o, o.map(|v| v + cell - 1))
    }

    /// Lay the shapes `ops` (oldest first) over the 64 cells of a block:
    /// a cell all in a shape is what the shape is of; one partly in a
    /// shape that is of something is filled (a cell is filled if
    /// anything in it may be), one partly in a shape of nothing is as it
    /// was.
    fn lay_ops(&self, ops: &[u32], origin: [i64; 3], cell: i64, mask: &mut u64, mats: &mut [u8; 64]) {
        let hi = origin.map(|v| v + 4 * cell - 1);
        for &i in ops {
            let op = &self.ops[i as usize];
            match op.cover(origin, hi) {
                Cover::None => {}
                Cover::All => {
                    if op.mat == 0 {
                        *mask = 0;
                    } else {
                        *mask = u64::MAX;
                        *mats = [op.mat; 64];
                    }
                }
                Cover::Some => {
                    for bit in 0..64i64 {
                        let (lo, hi) = Self::cell_box(origin, cell, bit);
                        match op.cover(lo, hi) {
                            Cover::None => {}
                            Cover::All if op.mat == 0 => *mask &= !(1u64 << bit),
                            Cover::Some if op.mat == 0 || (*mask >> bit) & 1 != 0 => {}
                            _ => {
                                *mask |= 1u64 << bit;
                                mats[bit as usize] = op.mat;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Of the block at `origin` with cells `cell` wide: the cells that
    /// have been emptied - every voxel of them taken away, one by one or
    /// by a shape, and nothing put there since.
    fn taken(&self, origin: [i64; 3], cell: i64) -> u64 {
        let mut mask = 0u64;
        let mut ops = Vec::new();
        self.ops_in(origin, origin.map(|v| v + 4 * cell - 1), &mut ops);
        for bit in 0..64i64 {
            let (lo, hi) = Self::cell_box(origin, cell, bit);
            // one by one (cells larger than a chunk are never counted so)
            let (some, none) = if cell == 1 {
                match self.voxel_set(lo) {
                    Some(0) => (0, 1),
                    Some(_) => (1, 0),
                    None => (0, 0),
                }
            } else if cell <= CHUNK {
                let (some, none, _) = self.count(lo, cell);
                (some as i64, none as i64)
            } else {
                (0, 0)
            };
            if some > 0 {
                continue;
            }
            let mut gone = none == cell * cell * cell;
            // by a shape: the newest that holds all of it, if none that
            // is of something has been laid over any of it since
            for &i in ops.iter().rev() {
                if gone {
                    break;
                }
                let op = &self.ops[i as usize];
                match op.cover(lo, hi) {
                    Cover::None => {}
                    Cover::All if op.mat == 0 => gone = true,
                    Cover::Some if op.mat == 0 => {}
                    _ => break,
                }
            }
            if gone {
                mask |= 1u64 << bit;
            }
        }
        mask
    }

    /// What the voxel at `p` has been made by itself (not by a shape).
    #[inline]
    fn voxel_set(&self, p: [i64; 3]) -> Option<u8> {
        let chunk = self.chunk(&p.map(|v| v.div_euclid(CHUNK)))?;
        let l = p.map(|v| v.rem_euclid(CHUNK) as usize);
        ((chunk.set[l[1] + 16 * l[2]] >> l[0]) & 1 != 0).then(|| chunk.mat(l[0] + 16 * (l[1] + 16 * l[2])))
    }

    /// Of the 64 voxels of the block at `origin`: those that have been
    /// changed, to something or to nothing.
    pub fn changed(&self, origin: [i64; 3]) -> u64 {
        let mut ops = Vec::new();
        self.ops_in(origin, origin.map(|v| v + 3), &mut ops);
        let mut mask = 0u64;
        for bit in 0..64i64 {
            let p = [origin[0] + (bit & 3), origin[1] + ((bit >> 2) & 3), origin[2] + (bit >> 4)];
            if self.voxel_set(p).is_some() || ops.iter().any(|&i| self.ops[i as usize].holds(p)) {
                mask |= 1u64 << bit;
            }
        }
        mask
    }

    /// Has any voxel of the cube at `origin` been changed by itself?
    /// (`size` is a power of four.)
    fn voxels_in(&self, origin: [i64; 3], size: i64) -> bool {
        if self.index[0].is_empty() {
            return false;
        }
        if size < CHUNK {
            let (some, none, _) = self.count(origin, size);
            return some + none > 0;
        }
        self.indexed_box((origin, origin.map(|v| v + size - 1)), false)
    }

    /// What has been done to the cube at `origin` (`size`: a power of
    /// four).
    fn touch(&self, origin: [i64; 3], size: i64) -> Touch {
        if self.voxels_in(origin, size) {
            return Touch::Some;
        }
        if self.op_bounds.is_none() {
            return Touch::None;
        }
        let hi = origin.map(|v| v + size - 1);
        let mut ops = Vec::new();
        self.ops_in(origin, hi, &mut ops);
        // (newest first: the first that holds all of it is what it is,
        // unless something newer has changed a part of it - a part of it
        // taken away again from what is all nothing changes nothing)
        let mut part = false;
        for &i in ops.iter().rev() {
            let op = &self.ops[i as usize];
            match op.cover(origin, hi) {
                Cover::None => {}
                Cover::All if !part || op.mat == 0 => return Touch::All(op.mat),
                Cover::All => return Touch::Some,
                Cover::Some if op.mat == 0 => part = true,
                Cover::Some => return Touch::Some,
            }
        }
        if part { Touch::Some } else { Touch::None }
    }

    /// Has anything in the cube at `origin` been changed? (`size`: a power
    /// of four, the cube aligned to it.)
    pub fn any_in(&self, origin: [i64; 3], size: i64) -> bool {
        self.touch(origin, size) != Touch::None
    }

    /// Has anything been changed in the cube at `origin` or right beside
    /// it - within a chunk of it, at the least? (For a cube of a chunk or
    /// more: in it or in any of the cubes its size around it.) Deep in a
    /// shape is not beside a change: its edge is.
    pub fn any_near(&self, origin: [i64; 3], size: i64) -> bool {
        let unit = size.max(CHUNK);
        if !self.index[0].is_empty() {
            let Some(l) = level_of(unit) else { return true };
            let lo = origin.map(|v| v - unit);
            let hi = origin.map(|v| v + size - 1 + unit);
            if cells_in(lo, hi, unit).any(|k| self.index[l].contains(&k)) {
                return true;
            }
        }
        if self.op_bounds.is_some() {
            let (lo, hi) = (origin.map(|v| v - unit), origin.map(|v| v + size - 1 + unit));
            let mut ops = Vec::new();
            self.ops_in(lo, hi, &mut ops);
            return ops.iter().any(|&i| self.ops[i as usize].cover(lo, hi) == Cover::Some);
        }
        false
    }

    /// Make every voxel of `shape` be `mat` (0: take them away). Returns
    /// the box of voxels touched, both corners included. A large shape
    /// is kept as itself - a crater a hundred metres across is no more
    /// to hold or to make than a spadeful.
    pub fn fill(&mut self, shape: Shape, mat: u8) -> ([i64; 3], [i64; 3]) {
        let (lo, hi) = shape.bounds();
        if shape.box_voxels() <= KEPT_AS_SHAPE {
            for z in lo[2]..=hi[2] {
                for y in lo[1]..=hi[1] {
                    for x in lo[0]..=hi[0] {
                        if shape.holds([x, y, z]) {
                            self.set([x, y, z], mat);
                        }
                    }
                }
            }
            return (lo, hi);
        }
        self.clear_overrides(shape);
        // shapes that are now all inside this one: forgotten too
        for i in 0..self.ops.len() {
            if !self.ops[i].dead && shape.holds_all(&self.ops[i].shape) {
                self.ops[i].dead = true;
            }
        }
        self.keep(shape, mat, i64::MAX);
        (lo, hi)
    }

    /// Present one-metre chunks in the brush bounds. A local brush probes
    /// only local buckets. A continent-sized brush scans the sparse map.
    fn chunk_keys_in(&self, shape: Shape) -> Vec<[i64; 3]> {
        let (lo, hi) = shape.bounds();
        let (kl, kh) = (lo.map(|x| x.div_euclid(CHUNK)), hi.map(|x| x.div_euclid(CHUNK)));
        let count = (0..3).fold(1u128, |n, a| n.saturating_mul((kh[a] - kl[a] + 1) as u128));
        if count <= self.index[0].len() as u128 {
            return cells_in(lo, hi, CHUNK).filter(|k| self.index[0].contains(k)).collect();
        }
        self.index[0].iter().filter(|k| (0..3).all(|a| kl[a] <= k[a] && k[a] <= kh[a])).copied().collect()
    }

    fn unindex_chunk(&mut self, mut key: [i64; 3]) {
        self.index[0].remove(&key);
        for level in 1..LEVELS {
            key = key.map(|x| x.div_euclid(4));
            let lo = key.map(|x| x * 4);
            if cells_in(lo, lo.map(|x| x + 3), 1).any(|k| self.index[level - 1].contains(&k)) {
                break;
            }
            self.index[level].remove(&key);
        }
    }

    fn clear_overrides(&mut self, shape: Shape) {
        for key in self.chunk_keys_in(shape) {
            let o = key.map(|v| v * CHUNK);
            match shape.cover(o, o.map(|v| v + CHUNK - 1)) {
                Cover::None => continue,
                Cover::All => {
                    if self.remove_chunk(&key) {
                        self.put_crossed(key, false);
                    }
                    self.unindex_chunk(key);
                }
                Cover::Some => {
                    if !self.promote(&key) { continue; }
                    let chunk = self.chunks.get_mut(&key).unwrap();
                    let had = chunk.put > 0;
                    for z in 0..16 {
                        for y in 0..16 {
                            let mut row = chunk.set[y + 16 * z];
                            while row != 0 {
                                let x = row.trailing_zeros() as usize;
                                row &= row - 1;
                                if shape.holds([o[0] + x as i64, o[1] + y as i64, o[2] + z as i64]) {
                                    chunk.put -= (chunk.mat(x + 16 * (y + 16 * z)) != 0) as u16;
                                    chunk.set[y + 16 * z] &= !(1 << x);
                                }
                            }
                        }
                    }
                    let (has, any) = (chunk.put > 0, chunk.any());
                    if had && !has {
                        self.put_crossed(key, false);
                    }
                    if !any {
                        self.chunks.remove(&key);
                        self.unindex_chunk(key);
                    }
                }
            }
        }
    }

    /// Keep `shape` as a shape, made `mat` up to the height `top`.
    fn keep(&mut self, shape: Shape, mat: u8, top: i64) -> usize {
        let seq = self.next_seq;
        self.keep_at(seq, shape, mat, top);
        seq as usize
    }

    fn keep_at(&mut self, seq: u64, shape: Shape, mat: u8, top: i64) {
        let (lo, hi) = shape.bounds();
        let widest = (0..3).map(|a| hi[a] - lo[a] + 1).max().unwrap();
        let (mut level, mut block) = (0, CHUNK);
        while block < widest && level + 1 < LEVELS {
            block *= 4;
            level += 1;
        }
        let i = self.ops.len() as u32;
        self.next_seq = seq + 1;
        self.ops.push(Op { seq, shape, mat, lo, hi, top, dead: false });
        if top != i64::MAX {
            self.fills.insert(seq, i as usize);
        }
        self.op_level[level].push(i);
        let (bl, bh) = (lo.map(|v| v.div_euclid(block)), hi.map(|v| v.div_euclid(block)));
        if (0..3).any(|a| bh[a] - bl[a] > 1) {
            self.oversized.push(i);
        } else {
            for z in bl[2]..=bh[2] {
                for y in bl[1]..=bh[1] {
                    for x in bl[0]..=bh[0] {
                        self.op_blocks[level].entry([x, y, z]).or_default().push(i);
                    }
                }
            }
        }
        self.op_bounds = Some(match self.op_bounds {
            Some((a, b)) => ([0, 1, 2].map(|k| a[k].min(lo[k])), [0, 1, 2].map(|k| b[k].max(hi[k]))),
            None => (lo, hi),
        });
    }

    /// Begin filling `shape` with `mat` from the bottom: none of it is
    /// made so yet - [`EditLayer::raise`] says how far up it is. (A
    /// crater a lake has broken into: the water in it is the crater's
    /// own shape up to a level, whatever its size.) Returns what to
    /// raise it by.
    pub fn fill_from_below(&mut self, shape: Shape, mat: u8) -> usize {
        let bottom = shape.bounds().0[1];
        self.keep(shape, mat, bottom - 1)
    }

    /// The filling `fill` (of [`EditLayer::fill_from_below`]) now
    /// reaches the height `top` (voxels; it only rises). Voxels in what
    /// it has risen through that were emptied one by one, or made what
    /// it is of, are its own now. Returns the box of voxels changed, if
    /// any were.
    pub fn raise(&mut self, fill: usize, top: i64) -> Option<([i64; 3], [i64; 3])> {
        let index = *self.fills.get(&(fill as u64))?;
        let (shape, mat, was, lo, hi) = {
            let op = &self.ops[index];
            if op.dead { return None; }
            (op.shape, op.mat, op.top, op.lo, op.hi)
        };
        let top = top.min(hi[1]);
        if top <= was {
            return None;
        }
        self.ops[index].top = top;
        let (lo, hi) = ([lo[0], (was + 1).max(lo[1]), lo[2]], [hi[0], top, hi[2]]);
        if !self.index[0].is_empty() {
            let (kl, kh) = (lo.map(|v| v.div_euclid(CHUNK)), hi.map(|v| v.div_euclid(CHUNK)));
            let within = |k: &[i64; 3]| (0..3).all(|a| k[a] >= kl[a] && k[a] <= kh[a]);
            let keys: Vec<[i64; 3]> = self.index[0].iter().filter(|k| within(k)).copied().collect();
            for key in keys {
                let o = key.map(|v| v * CHUNK);
                if shape.cover(o, o.map(|v| v + CHUNK - 1)) == Cover::None {
                    continue;
                }
                if !self.promote(&key) { continue; }
                let chunk = self.chunks.get_mut(&key).unwrap();
                let had = chunk.put > 0;
                for z in 0..16usize {
                    for y in 0..16usize {
                        let wy = o[1] + y as i64;
                        if wy < lo[1] || wy > top {
                            continue;
                        }
                        let mut row = chunk.set[y + 16 * z];
                        while row != 0 {
                            let x = row.trailing_zeros() as usize;
                            row &= row - 1;
                            let m = chunk.mat(x + 16 * (y + 16 * z));
                            if (m == 0 || m == mat) && shape.holds([o[0] + x as i64, wy, o[2] + z as i64]) {
                                chunk.put -= (m != 0) as u16;
                                chunk.set[y + 16 * z] &= !(1 << x);
                            }
                        }
                    }
                }
                if had && chunk.put == 0 {
                    self.put_crossed(key, false);
                }
                if !self.chunks[&key].any() {
                    self.chunks.remove(&key);
                    self.unindex_chunk(key);
                }
            }
        }
        Some((lo, hi))
    }

    /// Make every voxel whose middle is within `radius` (voxels) of
    /// `centre` be `mat` (0: dig it out). Returns the box of voxels
    /// touched, both corners included.
    pub fn fill_sphere(&mut self, centre: [f64; 3], radius: f64, mat: u8) -> ([i64; 3], [i64; 3]) {
        self.fill(Shape::Ball { c: centre, r: radius }, mat)
    }

    /// Inclusive bounds of the changes still present, in coordinate order.
    /// Each sparse chunk contributes only its written extent. Kept shapes
    /// contribute a box each, however far they reach.
    fn regions(&self) -> Vec<([i64; 3], [i64; 3])> {
        let mut regions = Vec::with_capacity(self.index[0].len() + self.ops.len());
        let mut add = |key: &[i64; 3], (lo, hi): ([u8; 3], [u8; 3])| {
            regions.push(([0, 1, 2].map(|a| key[a] * CHUNK + i64::from(lo[a])),
                          [0, 1, 2].map(|a| key[a] * CHUNK + i64::from(hi[a]))));
        };
        for (key, chunk) in &self.chunks {
            add(key, EditChunk::bounds(&chunk.set));
        }
        if let Some(archive) = &self.archive {
            archive.visit_bounds(add);
        }
        regions.extend(self.ops.iter().filter(|op| !op.dead).filter_map(Op::written_bounds));
        regions.sort_unstable();
        regions.dedup();
        regions
    }

    /// How much there is of it: voxels changed one by one are kept in
    /// this many blocks (of which this many hold more than one thing),
    /// and this many shapes.
    pub fn size(&self) -> (usize, usize, usize) {
        (
            self.index[0].len(),
            self.chunks.values().filter(|c| c.mats.is_some()).count() + self.archive.as_ref().map_or(0, |a| a.mixed()),
            self.ops.iter().filter(|o| !o.dead).count(),
        )
    }
}

/// A source with edits laid over it.
pub struct Edited {
    standing: bool,
    /// Lower authored layers, only when one can contain finite water.
    water_layers: Vec<Arc<Edited>>,
    as_ground: bool,
    inner: Arc<dyn VoxelSource + Send + Sync>,
    layer: RwLock<EditLayer>,
    /// (so that a world with no edits pays nothing for the asking)
    any: AtomicBool,
    revision: AtomicU64,
    /// A play handle wakes its stream on the first edit. The generation
    /// keeps a late worker from waking a later session.
    session: Option<(u64, Arc<AtomicU64>)>,
    /// Changes that are afoot (see [`Edited::begin`]): which, and the
    /// box of each.
    afoot: std::sync::Mutex<(u64, Vec<(u64, [i64; 3], [i64; 3])>)>,
}

impl Edited {
    pub fn new(inner: Arc<dyn VoxelSource + Send + Sync>) -> Self {
        Self {
            inner,
            as_ground: false,
            standing: false,
            water_layers: Vec::new(),
            layer: RwLock::new(EditLayer::default()),
            any: AtomicBool::new(false),
            revision: AtomicU64::new(0),
            session: None,
            afoot: std::sync::Mutex::new((0, Vec::new())),
        }
    }

    /// A change somewhere in the voxels `lo..=hi` is afoot: it will be
    /// made by something other than whoever simulates the world - a dig,
    /// on a thread of its own - and the simulation told of it only when
    /// it has been made. Until then ([`Edited::told`]) what the
    /// simulation knows of that box may be the world as it was; it can
    /// ask ([`Edited::afoot`]) before it does there what cannot be
    /// undone. Returns what to say `told` of.
    pub fn begin(&self, lo: [i64; 3], hi: [i64; 3]) -> u64 {
        let mut afoot = self.afoot.lock().unwrap();
        afoot.0 += 1;
        let id = afoot.0;
        afoot.1.push((id, lo, hi));
        id
    }

    /// The simulation has been told of all of the change `id`.
    pub fn told(&self, id: u64) {
        self.afoot.lock().unwrap().1.retain(|c| c.0 != id);
    }

    /// Is a change afoot that may reach the voxels `lo..=hi`?
    pub fn afoot(&self, lo: [i64; 3], hi: [i64; 3]) -> bool {
        self.afoot.lock().unwrap().1.iter().any(|c| (0..3).all(|a| c.1[a] <= hi[a] && c.2[a] >= lo[a]))
    }

    /// The source the edits are laid over, as it is without them.
    pub fn inner(&self) -> &Arc<dyn VoxelSource + Send + Sync> {
        &self.inner
    }

    /// Change the layer. (Whoever draws or simulates the world has then
    /// to be told what box of it changed: `Streamer::rebuild`, and the
    /// like.)
    pub fn edit<R>(&self, f: impl FnOnce(&mut EditLayer) -> R) -> R {
        let mut layer = self.layer.write().unwrap();
        let r = f(&mut layer);
        let any = !layer.is_empty();
        if let Some((id, active)) = &self.session {
            let was = self.any.load(Ordering::Relaxed);
            if was != any {
                let _ = active.compare_exchange(
                    id | u64::from(was),
                    id | u64::from(any),
                    Ordering::Release,
                    Ordering::Relaxed,
                );
            }
        }
        self.any.store(any, Ordering::Release);
        // All writers hold this layer's write lock.
        self.revision.store(self.revision.load(Ordering::Relaxed).wrapping_add(1), Ordering::Release);
        r
    }

    pub fn revision(&self) -> u64 { self.revision.load(Ordering::Acquire) }

    /// Changing cache residency has no effect on the scene revision.
    pub fn set_clean_budget(&self, bytes: usize) {
        self.layer.write().unwrap().set_clean_budget(bytes);
    }

    pub fn mark_archive_saved(&self, revision: u64, generation: u64) {
        let mut layer = self.layer.write().unwrap();
        if self.revision() == revision { layer.mark_archive_saved(generation); }
    }

    /// Look at the layer.
    pub fn read<R>(&self, f: impl FnOnce(&EditLayer) -> R) -> R {
        f(&self.layer.read().unwrap())
    }

    /// Whether liquid at this point belongs to a standing source. The
    /// caller already holds this handle's read lock while visiting cells.
    /// A finite authored pond participates in flow without duplicating
    /// its sparse chunks or enumerating the voxels of a large shape.
    pub fn standing_at(&self, top: &EditLayer, p: [i64; 3]) -> bool {
        if top.get(p).is_some() { return self.standing; }
        self.water_layers.iter().rev().find_map(|s| {
            if !s.any.load(Ordering::Acquire) { return None; }
            s.read(|l| l.get(p).map(|_| s.standing))
        }).unwrap_or(true)
    }

    /// The material of one voxel as the world now has it (0: none).
    pub fn voxel(&self, p: [i64; 3]) -> u8 {
        let o = p.map(|v| v.div_euclid(4) * 4);
        let mut mats = [0u8; 64];
        let mut normal = [0f32; 3];
        let mask = self.sample_block(o, 1, &mut mats, &mut normal);
        let bit = (p[0] - o[0]) + 4 * (p[1] - o[1]) + 16 * (p[2] - o[2]);
        if (mask >> bit) & 1 != 0 {
            mats[bit as usize]
        } else {
            0
        }
    }

    #[inline]
    fn touch(&self, origin: [i64; 3], size: i64) -> Touch {
        if !self.any.load(Ordering::Acquire) {
            return Touch::None;
        }
        self.layer.read().unwrap().touch(origin, size)
    }

    /// In or beside a change: where what the source leaves out as not to
    /// be seen (`VoxelSource::buried`) may now be seen - the wall of a
    /// pit, the floor of it.
    #[inline]
    fn near(&self, origin: [i64; 3], size: i64) -> bool {
        self.any.load(Ordering::Acquire) && self.layer.read().unwrap().any_near(origin, size)
    }

    /// The box of voxels whose look a change to `lo..=hi` can have
    /// altered: the chunks it is in and those around them. (What to tell
    /// a streamer to build again, and a simulation to ask about afresh.)
    pub fn reach(lo: [i64; 3], hi: [i64; 3]) -> ([i64; 3], [i64; 3]) {
        (lo.map(|v| (v.div_euclid(CHUNK) - 1) * CHUNK), hi.map(|v| (v.div_euclid(CHUNK) + 2) * CHUNK - 1))
    }
}

impl VoxelSource for Edited {
    fn allows_dominant_material(&self, o: [i64; 3], size: i64) -> bool {
        self.inner.allows_dominant_material(o, size) && self.touch(o, size) == Touch::None
    }

    fn instance_block(&self) -> i64 {
        self.inner.instance_block()
    }

    fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
        self.inner.prefabs()
    }

    fn instance_at(&self, origin_vox: [i64; 3]) -> Option<InstanceRef> {
        // (a block of a prefab that has been edited is no longer that
        // prefab's: it is sampled, edits and all)
        if self.touch(origin_vox, self.inner.instance_block()) != Touch::None {
            return None;
        }
        self.inner.instance_at(origin_vox)
    }

    fn classify(&self, origin_vox: [i64; 3], size_vox: i64) -> RegionClass {
        match self.touch(origin_vox, size_vox) {
            // (all of it in a shape, and no voxel of it changed since:
            // the middle of a crater is one empty region, unasked)
            Touch::All(0) => return RegionClass::Empty,
            Touch::All(m) => return RegionClass::Solid(m),
            Touch::Some => return RegionClass::Mixed,
            Touch::None => {}
        }
        match self.inner.classify(origin_vox, size_vox) {
            // (empty as the source draws it - but beside a change, what
            // it leaves out may be there to see: look closer)
            RegionClass::Empty if self.near(origin_vox, size_vox) => RegionClass::Mixed,
            class => class,
        }
    }

    fn child_mask(&self, origin_vox: [i64; 3], size_vox: i64) -> u64 {
        if self.near(origin_vox, size_vox) {
            return u64::MAX;
        }
        self.inner.child_mask(origin_vox, size_vox)
    }

    fn kept_empty(&self, origin_vox: [i64; 3], size_vox: i64) -> bool {
        // (a voxel put into a cell fills the cell at every size: no
        // change of this layer's is ever too slight to show)
        self.inner.kept_empty(origin_vox, size_vox)
    }

    fn kept_slots(&self, origin_vox: [i64; 3], size_vox: i64) -> u64 {
        self.inner.kept_slots(origin_vox, size_vox)
    }

    fn keeps_from(&self) -> i64 {
        self.inner.keeps_from()
    }

    fn keeps_to(&self) -> i64 {
        self.inner.keeps_to()
    }

    fn grounded(&self, origin_vox: [i64; 3]) -> u64 {
        // (what has been put there is not the ground, and what has been
        // taken away is not there)
        let mut mask = self.inner.grounded(origin_vox);
        if (mask != 0 || self.as_ground) && self.any.load(Ordering::Acquire) {
            let layer = self.layer.read().unwrap();
            if layer.any_in(origin_vox, 4) {
                let mut changed = layer.changed(origin_vox);
                mask &= !changed;
                if self.as_ground {
                    while changed != 0 {
                        let bit = changed.trailing_zeros();
                        changed &= changed - 1;
                        let p = [0, 1, 2].map(|a| origin_vox[a] + i64::from((bit >> (2*a)) & 3));
                        if layer.get(p).is_some_and(|m| m != 0) { mask |= 1 << bit; }
                    }
                }
            }
        }
        mask
    }

    fn buried(&self, origin_vox: [i64; 3], cell_vox: i64, mats: &mut [u8; 64]) -> u64 {
        let mut mask = self.inner.buried(origin_vox, cell_vox, mats);
        if mask != 0 && self.any.load(Ordering::Acquire) {
            let layer = self.layer.read().unwrap();
            if layer.any_in(origin_vox, 4 * cell_vox) {
                mask &= !layer.taken(origin_vox, cell_vox);
            }
        }
        mask
    }

    fn sample_block(&self, origin_vox: [i64; 3], cell_vox: i64, mats: &mut [u8; 64], normal: &mut [f32; 3]) -> u64 {
        if !self.any.load(Ordering::Acquire) {
            return self.inner.sample_block(origin_vox, cell_vox, mats, normal);
        }
        let layer = self.layer.read().unwrap();
        let touch = layer.touch(origin_vox, 4 * cell_vox);
        match touch {
            Touch::All(0) => return 0,
            Touch::All(m) => {
                *mats = [m; 64];
                return u64::MAX;
            }
            _ => {}
        }
        let mut mask = self.inner.sample_block(origin_vox, cell_vox, mats, normal);
        if layer.any_near(origin_vox, 4 * cell_vox) {
            // beside a change, what the source leaves out is drawn too
            let mut under = [0u8; 64];
            let mut more = self.inner.buried(origin_vox, cell_vox, &mut under) & !mask;
            mask |= more;
            while more != 0 {
                let bit = more.trailing_zeros() as usize;
                more &= more - 1;
                mats[bit] = under[bit];
            }
        }
        if touch == Touch::None {
            return mask;
        }
        // shapes first, oldest first; then the voxels changed one by one
        let mut ops = Vec::new();
        layer.ops_in(origin_vox, origin_vox.map(|v| v + 4 * cell_vox - 1), &mut ops);
        layer.lay_ops(&ops, origin_vox, cell_vox, &mut mask, mats);
        if !layer.voxels_in(origin_vox, 4 * cell_vox) {
            return mask;
        }
        for bit in 0..64i64 {
            let o = [
                origin_vox[0] + (bit & 3) * cell_vox,
                origin_vox[1] + ((bit >> 2) & 3) * cell_vox,
                origin_vox[2] + (bit >> 4) * cell_vox,
            ];
            if cell_vox == 1 {
                match layer.voxel_set(o) {
                    Some(0) => mask &= !(1u64 << bit),
                    Some(m) => {
                        mask |= 1u64 << bit;
                        mats[bit as usize] = m;
                    }
                    None => {}
                }
            } else if cell_vox <= CHUNK {
                let (some, none, which) = layer.count(o, cell_vox);
                if none as i64 == cell_vox * cell_vox * cell_vox {
                    mask &= !(1u64 << bit);
                } else if some > 0 && (mask >> bit) & 1 == 0 {
                    mask |= 1u64 << bit;
                    mats[bit as usize] = which;
                }
            }
            // (A cell larger than a chunk: voxels taken away one by one
            // are nothing to it - a change that small is nothing at the
            // distance such a cell is drawn from, and what stood there
            // stands in the cell yet. A voxel put in is a cell with
            // something in it at every size: `EditLayer::put`. A shape is
            // laid over cells of every size, above.)
            else if (mask >> bit) & 1 == 0 {
                if let Some(m) = layer.put_in(o, cell_vox) {
                    mask |= 1u64 << bit;
                    mats[bit as usize] = m;
                }
            }
        }
        mask
    }
}

/// A streaming source held across Play and Stop. A play handle writes
/// its own layer over the authored voxels. Once detached, outstanding
/// references to that session can only change their private world.
pub struct SessionVoxels {
    /// Authored layers below the strongest writable layer, in file order.
    lower: Vec<Arc<Edited>>,
    authored: Arc<Edited>,
    session: RwLock<Option<Arc<Edited>>>,
    /// A generation counter, with bit zero set when the session holds edits.
    /// Clean streaming needs neither a lock nor an extra sampled layer.
    active: Arc<AtomicU64>,
}

impl SessionVoxels {
    pub fn new(ground: Arc<dyn VoxelSource + Send + Sync>) -> Self {
        Self::from_layers(ground, Vec::new())
    }

    pub fn from_layers(mut ground: Arc<dyn VoxelSource + Send + Sync>, layers: Vec<(EditLayer, bool, bool)>) -> Self {
        let mut sources = Vec::with_capacity(layers.len());
        for (layer, as_ground, standing) in layers {
            let mut edited = Edited::new(ground);
            edited.as_ground = as_ground;
            edited.standing = standing;
            if sources.iter().any(|s: &Arc<Edited>| !s.standing) {
                edited.water_layers = sources.clone();
            }
            edited.any.store(!layer.is_empty(), Ordering::Relaxed);
            *edited.layer.get_mut().unwrap() = layer;
            let source = Arc::new(edited);
            ground = source.clone();
            sources.push(source);
        }
        let authored = sources.pop().unwrap_or_else(|| Arc::new(Edited::new(ground)));
        Self {
            lower: sources, authored,
            session: RwLock::new(None),
            active: Arc::new(AtomicU64::new(0)),
        }
    }

    /// File-backed layers in the same order used for sampling and saving.
    pub fn authored_layers(&self) -> impl Iterator<Item = &Arc<Edited>> {
        self.lower.iter().chain(std::iter::once(&self.authored))
    }

    /// Begin a fresh session over the authored edits.
    pub fn begin(&self) {
        let mut slot = self.session.write().unwrap();
        assert!(slot.is_none());
        let id = self.active.load(Ordering::Relaxed) + 2;
        let mut edits = Edited::new(self.authored.clone());
        edits.session = Some((id, self.active.clone()));
        if self.authored_layers().any(|s| !s.standing && s.any.load(Ordering::Acquire)) {
            edits.water_layers = self.authored_layers().cloned().collect();
        }
        *slot = Some(Arc::new(edits));
        self.active.store(id, Ordering::Release);
    }

    /// The handle for new writers, both in edit mode and during play.
    pub fn edits(&self) -> Arc<Edited> {
        self.session.read().unwrap().as_ref().unwrap_or(&self.authored).clone()
    }

    /// Drop the session from the stream and return its changed regions,
    /// before the streaming halo added by `Edited::reach`.
    pub fn end(&self) -> Vec<([i64; 3], [i64; 3])> {
        let retired = {
            let mut slot = self.session.write().unwrap();
            let Some(ended) = slot.take() else { return Vec::new() };
            ended.edit(|layer| {
                let generation = self.active.load(Ordering::Relaxed) & !1;
                self.active.store(generation + 2, Ordering::Release);
                std::mem::take(layer)
            })
        };
        retired.regions()
    }

    /// Whether an authored or active session write supplies this true voxel.
    pub fn written_at(&self, voxel: [i64; 3]) -> bool {
        if !self.has_edits() { return false; }
        let written = |s: &Arc<Edited>| s.any.load(Ordering::Acquire) && s.read(|l| l.get(voxel).is_some());
        self.authored_layers().any(written) || (self.active.load(Ordering::Acquire) & 1 != 0
            && self.session.read().unwrap().as_ref().is_some_and(written))
    }

    /// Inclusive world-space regions required to layer the current authored
    /// and play voxels over a procedural cache. The base and session may
    /// both contribute in the same region.
    pub fn regions(&self) -> Vec<([i64; 3], [i64; 3])> {
        let mut regions = self.authored_layers().flat_map(|layer| layer.read(EditLayer::regions)).collect::<Vec<_>>();
        if let Some(session) = self.session.read().unwrap().as_ref() {
            regions.extend(session.read(EditLayer::regions));
        }
        regions
    }

    /// A tree made through this source would contain authored or play edits.
    pub fn has_edits(&self) -> bool {
        self.authored.any.load(Ordering::Acquire) || self.active.load(Ordering::Acquire) & 1 != 0 || self.lower.iter().any(|s| s.any.load(Ordering::Acquire))
    }

    #[inline]
    fn sample<T>(&self, sample: impl FnOnce(&Edited) -> T) -> T {
        if self.active.load(Ordering::Acquire) & 1 == 0 {
            return sample(&self.authored);
        }
        let slot = self.session.read().unwrap();
        sample(slot.as_ref().unwrap_or(&self.authored))
    }
}

impl VoxelSource for SessionVoxels {
    fn allows_dominant_material(&self, o: [i64; 3], size: i64) -> bool {
        self.sample(|s| s.allows_dominant_material(o, size))
    }

    fn instance_block(&self) -> i64 {
        self.authored.instance_block()
    }

    fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
        self.authored.prefabs()
    }

    fn instance_at(&self, o: [i64; 3]) -> Option<InstanceRef> {
        self.sample(|s| s.instance_at(o))
    }

    fn classify(&self, o: [i64; 3], size: i64) -> RegionClass {
        self.sample(|s| s.classify(o, size))
    }

    fn child_mask(&self, o: [i64; 3], size: i64) -> u64 {
        self.sample(|s| s.child_mask(o, size))
    }

    fn kept_empty(&self, o: [i64; 3], size: i64) -> bool {
        self.authored.kept_empty(o, size)
    }

    fn kept_slots(&self, o: [i64; 3], size: i64) -> u64 {
        self.authored.kept_slots(o, size)
    }

    fn keeps_from(&self) -> i64 {
        self.authored.keeps_from()
    }

    fn keeps_to(&self) -> i64 {
        self.authored.keeps_to()
    }

    fn grounded(&self, o: [i64; 3]) -> u64 {
        self.sample(|s| s.grounded(o))
    }

    fn buried(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64]) -> u64 {
        self.sample(|s| s.buried(o, cell, mats))
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], normal: &mut [f32; 3]) -> u64 {
        self.sample(|s| s.sample_block(o, cell, mats, normal))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_observes_the_written_volume_of_every_authored_layer() {
        let (mut lower, mut upper) = (EditLayer::default(), EditLayer::default());
        lower.set([3,4,5], 0);
        upper.set([7,8,9], 6);
        let stream = SessionVoxels::from_layers(Arc::new(Ground), vec![(lower, false, false), (upper, false, false)]);
        assert!(stream.written_at([3,4,5]) && stream.written_at([7,8,9]));
        assert!(!stream.written_at([3,4,6]));
        assert_eq!(stream.regions(), vec![([3,4,5], [3,4,5]), ([7,8,9], [7,8,9])]);
        stream.begin();
        stream.edits().edit(|l| l.set([3,4,6], 0));
        assert!(stream.regions().contains(&([3,4,6], [3,4,6])));
        assert!(stream.written_at([3,4,6]));
        stream.end();
        assert!(!stream.written_at([3,4,6]) && stream.written_at([3,4,5]));
    }

    #[test]
    fn a_stream_follows_play_and_stop_while_old_writers_stay_in_their_session() {
        let stream = SessionVoxels::new(Arc::new(Ground));
        let at = [0, 4, 0];
        let seen = || {
            let mut mats = [0; 64];
            let mask = stream.sample_block(at, 1, &mut mats, &mut [0.0; 3]);
            if mask & 1 != 0 { mats[0] } else { 0 }
        };
        let authored = stream.edits();
        authored.edit(|layer| layer.set(at, 8));
        stream.begin();
        let first = stream.edits();
        assert_eq!(first.voxel(at), 8);
        first.edit(|layer| layer.set(at, 0));
        assert_eq!((seen(), authored.voxel(at)), (0, 8));
        assert_eq!(stream.end(), [(at, at)]);
        assert_eq!(seen(), 8);
        assert!(first.read(EditLayer::is_empty));
        assert!(Arc::ptr_eq(&authored, &stream.edits()));

        stream.begin();
        let never_used = stream.edits();
        assert!(stream.end().is_empty());
        stream.begin();
        let next = stream.edits();
        // Both an old writer and a worker making its very first edit late.
        first.edit(|layer| layer.set(at, 4));
        never_used.edit(|layer| layer.set(at, 7));
        assert_eq!(stream.active.load(Ordering::Relaxed) & 1, 0);
        assert_eq!(seen(), 8);
        next.edit(|layer| layer.set(at, 6));
        assert_eq!((seen(), authored.voxel(at)), (6, 8));
        assert_eq!(stream.end(), [(at, at)]);
        assert_eq!(seen(), 8);
    }

    #[test]
    fn stop_bounds_are_local_sorted_and_follow_the_waterline_in_a_kept_shape() {
        let stream = SessionVoxels::new(Arc::new(Ground));
        stream.begin();
        stream.edits().edit(|layer| {
            layer.set([4097, 60, -1], 1);
            layer.set([-3, 6, 8], 1);
            layer.set([-8, 5, 10], 0);
            layer.fill(Shape::Box { lo: [-400; 3], hi: [-300; 3] }, 1);
            layer.fill(Shape::Box { lo: [-410; 3], hi: [-280; 3] }, 0);
            layer.fill_from_below(Shape::Box { lo: [500; 3], hi: [800; 3] }, 2);
            let lake = layer.fill_from_below(Shape::Ball { c: [200.5; 3], r: 100.0 }, 4);
            layer.raise(lake, 120);
        });
        assert_eq!(stream.end(), [
            ([-410; 3], [-280; 3]),
            ([-8, 5, 8], [-3, 6, 10]),
            ([140, 100, 140], [260, 120, 260]),
            ([4097, 60, -1], [4097, 60, -1]),
        ]);
        assert!(!stream.has_edits());
    }

    #[test]
    fn terrain_material_reduction_stops_where_an_author_paints() {
        let edit = Edited::new(Arc::new(Ground));
        assert!(edit.allows_dominant_material([0, -4, 0], 4));
        edit.edit(|l| l.set([0, -3, 1], 9));
        assert!(!edit.allows_dominant_material([0, -4, 0], 4));
        assert!(edit.allows_dominant_material([16, -4, 0], 4));
    }

    /// Stone below voxel height 0.
    struct Ground;
    impl VoxelSource for Ground {
        fn allows_dominant_material(&self, _: [i64; 3], _: i64) -> bool { true }
        fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
            if o[1] + s <= 0 {
                RegionClass::Solid(3)
            } else if o[1] >= 0 {
                RegionClass::Empty
            } else {
                RegionClass::Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64usize {
                if o[1] + ((i >> 2) & 3) as i64 * cell < 0 {
                    mask |= 1 << i;
                    mats[i] = 3;
                }
            }
            mask
        }
    }

    fn world() -> Edited {
        Edited::new(Arc::new(Ground))
    }

    /// The same ground drawn as a crust: two voxels of turf (5), and
    /// nothing under it that anyone sees - but stone, if asked.
    struct Crust;
    impl VoxelSource for Crust {
        fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
            if o[1] >= 0 || o[1] + s <= -2 { RegionClass::Empty } else { RegionClass::Mixed }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64usize {
                let y = o[1] + ((i >> 2) & 3) as i64 * cell;
                if y < 0 && y + cell > -2 {
                    mask |= 1 << i;
                    mats[i] = 5;
                }
            }
            mask
        }
        fn buried(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64usize {
                if o[1] + ((i >> 2) & 3) as i64 * cell < 0 {
                    mask |= 1 << i;
                    mats[i] = 3;
                }
            }
            mask
        }
    }

    #[test]
    fn edit_queries_follow_a_shifted_window_across_index_cells() {
        for start in [-96, 96] {
            let origin = [start; 3];
            let mut edits = EditLayer::default();
            let outside = origin.map(|v| v - 1);
            edits.set(outside, 3);
            assert_eq!(edits.put_in(origin, 64), None);
            let inside = origin.map(|v| v + 63);
            edits.set(inside, 2);
            assert!(edits.any_in(origin, 64));
            assert_eq!(edits.put_in(origin, 64), Some(2));
            let narrow = inside.map(|v| v - 6);
            assert_eq!(edits.count(narrow, 16), (1, 0, 2));
            edits.set(inside, 0);
            assert_eq!(edits.put_in(origin, 64), None);
            assert_eq!(edits.count(narrow, 16), (0, 1, 0));
            assert!(edits.any_in(origin, 64));
        }
    }

    #[test]
    fn a_pit_through_a_crust_has_walls_and_a_floor() {
        let w = Edited::new(Arc::new(Crust));
        // untouched, the world is its crust and nothing else
        assert_eq!(w.voxel([8, -1, 8]), 5);
        assert_eq!(w.voxel([8, -5, 8]), 0);
        assert_eq!(w.classify([0, -64, 0], 16), RegionClass::Empty);
        // a pit twelve voxels deep at (8, 8)
        w.edit(|l| {
            for z in 4..12 {
                for y in -12..0 {
                    for x in 4..12 {
                        l.set([x, y, z], 0);
                    }
                }
            }
        });
        // in it: air; its walls and floor: what was under the crust
        assert_eq!(w.voxel([8, -5, 8]), 0);
        assert_eq!(w.voxel([8, -13, 8]), 3, "the floor");
        assert_eq!(w.voxel([3, -6, 8]), 3, "a wall");
        assert_eq!(w.voxel([3, -1, 8]), 5, "the crust at the rim, as it was");
        // ... and regions about it are there to be built, as deep as the
        // chunk under the pit - while far from it nothing has changed
        assert_eq!(w.classify([0, -16, 0], 16), RegionClass::Mixed);
        assert_eq!(w.classify([0, -32, 0], 16), RegionClass::Mixed);
        assert_eq!(w.classify([512, -64, 512], 16), RegionClass::Empty);
        assert_eq!(w.voxel([520, -5, 520]), 0);
        // the box to build again reaches the chunks around the change
        assert_eq!(Edited::reach([4, -12, 4], [11, -1, 11]), ([-16, -32, -16], [31, 15, 31]));
    }

    /// Every voxel of `shape` taken away one by one: what a shape kept as
    /// itself has to be the same as.
    fn written_out(w: &Edited, shape: Shape, mat: u8) {
        let (lo, hi) = shape.bounds();
        w.edit(|l| {
            for z in lo[2]..=hi[2] {
                for y in lo[1]..=hi[1] {
                    for x in lo[0]..=hi[0] {
                        if shape.holds([x, y, z]) {
                            l.set([x, y, z], mat);
                        }
                    }
                }
            }
        });
    }

    /// The two worlds are the same voxel for voxel in and about the box
    /// `lo..=hi`: what is there (drawn or, under a crust, only to be
    /// had for the asking) is the same, and whatever either draws the
    /// other has. (How far beside a change what is under a crust is
    /// drawn is each one's own affair: `drawn` is the most they may
    /// differ in it, voxels.)
    fn same_voxels(a: &Edited, b: &Edited, lo: [i64; 3], hi: [i64; 3]) {
        let (lo, hi) = (lo.map(|v| v.div_euclid(4) - 2), hi.map(|v| v.div_euclid(4) + 2));
        let (mut ma, mut mb, mut ua, mut ub, mut n) = ([0u8; 64], [0u8; 64], [0u8; 64], [0u8; 64], [0f32; 3]);
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    let o = [x * 4, y * 4, z * 4];
                    let (ka, kb) = (a.sample_block(o, 1, &mut ma, &mut n), b.sample_block(o, 1, &mut mb, &mut n));
                    let (ba, bb) = (a.buried(o, 1, &mut ua), b.buried(o, 1, &mut ub));
                    assert_eq!(ka | ba, kb | bb, "the block at {o:?}");
                    for i in 0..64 {
                        let at = |k: u64, m: &[u8; 64], u: &[u8; 64]| if (k >> i) & 1 == 1 { m[i] } else { u[i] };
                        if ((ka | ba) >> i) & 1 == 1 {
                            assert_eq!(at(ka, &ma, &ua), at(kb, &mb, &ub), "voxel {i} of the block at {o:?}");
                        }
                    }
                    assert_eq!(a.grounded(o), b.grounded(o), "the ground of the block at {o:?}");
                }
            }
        }
    }

    /// Every voxel of the world that touches an empty one, in and about
    /// the box `lo..=hi`, is drawn: no way through a wall into what a
    /// crust leaves out.
    fn no_way_through(w: &Edited, lo: [i64; 3], hi: [i64; 3]) {
        let (mut m, mut u, mut n) = ([0u8; 64], [0u8; 64], [0f32; 3]);
        let there = |p: [i64; 3]| {
            let o = p.map(|v| v.div_euclid(4) * 4);
            let (mut m, mut u, mut n) = ([0u8; 64], [0u8; 64], [0f32; 3]);
            let bit = (p[0] - o[0]) + 4 * (p[1] - o[1]) + 16 * (p[2] - o[2]);
            ((w.sample_block(o, 1, &mut m, &mut n) | w.buried(o, 1, &mut u)) >> bit) & 1 == 1
        };
        for z in (lo[2]..=hi[2]).step_by(4) {
            for y in (lo[1]..=hi[1]).step_by(4) {
                for x in (lo[0]..=hi[0]).step_by(4) {
                    let o = [x, y, z].map(|v: i64| v.div_euclid(4) * 4);
                    let drawn = w.sample_block(o, 1, &mut m, &mut n);
                    let mut hid = w.buried(o, 1, &mut u) & !drawn;
                    while hid != 0 {
                        let i = hid.trailing_zeros() as i64;
                        hid &= hid - 1;
                        let p = [o[0] + (i & 3), o[1] + ((i >> 2) & 3), o[2] + (i >> 4)];
                        for d in [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]] {
                            let q = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
                            assert!(there(q), "{p:?} is not drawn, and {q:?} beside it is empty");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_crater_is_kept_as_a_shape() {
        for crust in [false, true] {
            let new = || if crust { Edited::new(Arc::new(Crust)) } else { world() };
            let (a, b) = (new(), new());
            let ball = Shape::Ball { c: [10.3, -20.0, 7.7], r: 60.0 };
            let (lo, hi) = a.edit(|l| l.fill(ball, 0));
            written_out(&b, ball, 0);
            // one shape, and not a voxel kept
            assert_eq!(a.read(|l| l.size()), (0, 0, 1));
            same_voxels(&a, &b, lo, hi);
            no_way_through(&a, lo, hi);
            // its middle is one empty region, its rim is looked into
            assert_eq!(a.classify([0, -32, 0], 16), RegionClass::Empty);
            assert_eq!(a.classify([64, -64, 0], 64), RegionClass::Mixed);
            // a voxel put into it afterwards is there; a later crater
            // over that takes it away again - and, holding all of the
            // first, is the only shape kept
            for w in [&a, &b] {
                w.edit(|l| l.set([10, -20, 8], 9));
                assert_eq!(w.voxel([10, -20, 8]), 9);
            }
            assert_eq!(a.classify([0, -32, 0], 16), RegionClass::Mixed);
            same_voxels(&a, &b, lo, hi);
            let wider = Shape::Ball { c: [12.0, -18.0, 7.0], r: 70.0 };
            let (lo, hi) = a.edit(|l| l.fill(wider, 0));
            written_out(&b, wider, 0);
            assert_eq!(a.read(|l| l.size()), (0, 0, 1));
            assert_eq!(a.voxel([10, -20, 8]), 0);
            same_voxels(&a, &b, lo, hi);
            // a hill put half into it, and a bite out of the hill
            let hill = Shape::Ball { c: [60.0, -10.0, 0.0], r: 45.0 };
            let bite = Shape::Box { lo: [40, -30, -60], hi: [140, 60, 0] };
            for (shape, mat) in [(hill, 9), (bite, 0)] {
                a.edit(|l| l.fill(shape, mat));
                written_out(&b, shape, mat);
            }
            assert_eq!(a.read(|l| l.size()).2, 3);
            assert_eq!(a.voxel([60, -10, 10]), 9);
            assert_eq!(a.voxel([60, -10, -10]), 0);
            same_voxels(&a, &b, [-70, -90, -70], [140, 60, 80]);
            no_way_through(&a, [-70, -90, -70], [140, 60, 80]);
            assert_eq!(a.classify([64, -16, 16], 16), RegionClass::Solid(9));
            // coarser cells: one that comes back empty holds no voxel,
            // one all inside the hill is the hill's
            let mut mats = [0u8; 64];
            let mut n = [0f32; 3];
            for cell in [4i64, 16, 64] {
                for bz in -2..2 {
                    for by in -2..2 {
                        for bx in -2..2 {
                            let o = [bx * 4 * cell, by * 4 * cell, bz * 4 * cell];
                            let coarse = a.sample_block(o, cell, &mut mats, &mut n);
                            for i in 0..64i64 {
                                if (coarse >> i) & 1 == 1 {
                                    continue;
                                }
                                let c = [o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell, o[2] + (i >> 4) * cell];
                                for (dx, dy, dz) in [(0, 0, 0), (cell - 1, cell - 1, cell - 1), (cell / 2, 0, cell / 2)] {
                                    let p = [c[0] + dx, c[1] + dy, c[2] + dz];
                                    assert_eq!(a.voxel(p), 0, "cell {c:?} of {cell} is empty, voxel {p:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_crater_fills_from_below() {
        let (a, b) = (world(), world());
        let ball = Shape::Ball { c: [10.3, -20.0, 7.7], r: 60.0 };
        let (lo, hi) = a.edit(|l| l.fill(ball, 0));
        written_out(&b, ball, 0);
        // something lying in it, and a voxel of water that ran down ahead
        for w in [&a, &b] {
            w.edit(|l| {
                l.set([10, -70, 8], 3);
                l.set([10, -60, 8], 7);
                l.set([12, -60, 8], 0);
            });
        }
        let fill = a.edit(|l| l.fill_from_below(ball, 7));
        same_voxels(&a, &b, lo, hi);
        for top in [-70i64, -41, -40, -12] {
            let changed = a.edit(|l| l.raise(fill, top)).expect("it rose");
            assert_eq!(changed.1[1], top);
            // (written out: every voxel of the ball up to there that is
            // not the stone lying in it)
            b.edit(|l| {
                for z in lo[2]..=hi[2] {
                    for y in lo[1]..=top {
                        for x in lo[0]..=hi[0] {
                            if ball.holds([x, y, z]) && [x, y, z] != [10, -70, 8] {
                                l.set([x, y, z], 7);
                            }
                        }
                    }
                }
            });
            same_voxels(&a, &b, lo, hi);
            assert_eq!(a.voxel([14, top, 8]), 7);
            assert_eq!(a.voxel([14, top + 1, 8]), 0);
        }
        assert_eq!(a.voxel([10, -70, 8]), 3, "what lay in it lies there still");
        assert_eq!(a.voxel([12, -60, 8]), 7, "a voxel emptied before the water came is water");
        assert!(a.edit(|l| l.raise(fill, -30)).is_none(), "it does not sink");
        // deep in it is one region of water; nothing but two shapes and
        // the stone is kept
        assert_eq!(a.classify([0, -48, 0], 16), RegionClass::Solid(7));
        assert_eq!(a.read(|l| l.size()), (1, 0, 2));
    }

    #[test]
    fn nothing_changed_is_the_source() {
        let w = world();
        assert_eq!(w.classify([0, -64, 0], 64), RegionClass::Solid(3));
        assert_eq!(w.classify([0, 0, 0], 64), RegionClass::Empty);
        assert_eq!(w.voxel([5, -1, 5]), 3);
        assert_eq!(w.voxel([5, 0, 5]), 0);
    }

    #[test]
    fn a_hole_and_a_post() {
        let w = world();
        let (lo, hi) = w.edit(|l| l.fill_sphere([8.0, -2.0, 8.0], 6.0, 0));
        w.edit(|l| {
            for y in 0..5 {
                l.set([40, y, 40], 9);
            }
        });
        assert!(lo[1] <= -8 && hi[1] >= 4);
        // voxels: gone in the hole, there in the post, as they were elsewhere
        assert_eq!(w.voxel([8, -2, 8]), 0);
        assert_eq!(w.voxel([8, -8, 8]), 0);
        assert_eq!(w.voxel([8, -9, 8]), 3);
        assert_eq!(w.voxel([40, 4, 40]), 9);
        assert_eq!(w.voxel([40, 5, 40]), 0);
        assert_eq!(w.voxel([30, -1, 30]), 3);
        // regions that hold a change are no longer one thing all through
        assert_eq!(w.classify([0, -16, 0], 16), RegionClass::Mixed);
        assert_eq!(w.classify([0, -64, 0], 64), RegionClass::Mixed);
        assert_eq!(w.classify([32, 0, 32], 16), RegionClass::Mixed);
        assert_eq!(w.classify([64, -64, 64], 64), RegionClass::Solid(3));
        // (air right beside a change is looked into closer: what a source
        // leaves out as not to be seen may show there; further off it is
        // as empty as it was)
        assert_eq!(w.classify([64, 0, 64], 64), RegionClass::Mixed);
        assert_eq!(w.classify([256, 0, 256], 64), RegionClass::Empty);
        assert_eq!(w.child_mask([0, -64, 0], 64), u64::MAX);
        // coarser cells: one all dug out is empty, one with any stone
        // left is filled, one with a voxel put in it is filled
        let mut mats = [0u8; 64];
        let mut n = [0f32; 3];
        let m = w.sample_block([0, -16, 0], 4, &mut mats, &mut n);
        let bit = |x: i64, y: i64, z: i64| (m >> (x + 4 * y + 16 * z)) & 1;
        assert_eq!(bit(1, 3, 1), 0, "the cell at the middle of the hole");
        assert_eq!(bit(1, 0, 1), 1, "the cell under the hole");
        assert_eq!(bit(3, 3, 3), 1, "a cell the hole only bites into");
        let m = w.sample_block([32, 0, 32], 4, &mut mats, &mut n);
        assert_eq!((m >> (2 + 4 * 0 + 16 * 2)) & 1, 1, "the post's cell");
        assert_eq!(mats[2 + 16 * 2], 9);
        assert_eq!((m >> (2 + 4 * 2 + 16 * 2)) & 1, 0, "above the post");
        // every level agrees with the voxels about emptiness: a block
        // that comes back empty holds no voxel
        for cell in [4i64, 16] {
            for bz in -2..2 {
                for by in -2..2 {
                    for bx in -2..2 {
                        let o = [bx * 4 * cell, by * 4 * cell, bz * 4 * cell];
                        let coarse = w.sample_block(o, cell, &mut mats, &mut n);
                        for i in 0..64i64 {
                            if (coarse >> i) & 1 == 1 {
                                continue;
                            }
                            let c = [o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell, o[2] + (i >> 4) * cell];
                            for (dx, dy, dz) in [(0, 0, 0), (cell - 1, cell - 1, cell - 1), (cell / 2, 0, cell / 2)] {
                                assert_eq!(w.voxel([c[0] + dx, c[1] + dy, c[2] + dz]), 0, "cell {c:?} of {cell} is empty");
                            }
                        }
                    }
                }
            }
        }
    }

    /// What the cell of `cell` voxels that holds `at` is, in the block
    /// of 64 such cells it is asked about with: its material, or nothing.
    fn cell_at(w: &Edited, at: [i64; 3], cell: i64) -> Option<u8> {
        let block = 4 * cell;
        let o = at.map(|v| v.div_euclid(block) * block);
        let (mut mats, mut n) = ([0u8; 64], [0f32; 3]);
        let m = w.sample_block(o, cell, &mut mats, &mut n);
        let c = [0, 1, 2].map(|a| (at[a] - o[a]).div_euclid(cell));
        let bit = (c[0] + 4 * c[1] + 16 * c[2]) as usize;
        ((m >> bit) & 1 == 1).then(|| mats[bit])
    }

    /// A voxel put in by itself is a cell with something in it at every
    /// size of cell - and when it has been taken away again, nothing is
    /// left of it at any. (Cells larger than a chunk took no note of
    /// voxels changed one by one: a wall built in the air was no cell of
    /// four metres, and a streamer that had once made the tree coarse
    /// about it never looked there again.)
    #[test]
    fn a_voxel_put_in_the_air_is_a_cell_at_every_size() {
        let w = world();
        // three voxels of a wall, forty metres up, far from anything else
        let at = [5000i64, 640, -3000];
        w.edit(|l| (0..3).for_each(|x| l.set([at[0] + x, at[1], at[2]], 9)));
        for cell in [1i64, 4, 16, 64, 256, 1024, 4096, 16384] {
            assert_eq!(cell_at(&w, at, cell), Some(9), "cells of {cell} voxels");
            let block = 4 * cell;
            assert_eq!(w.classify(at.map(|v| v.div_euclid(block) * block), block), RegionClass::Mixed);
        }
        // a cell beside it is as empty as it was
        assert_eq!(cell_at(&w, [at[0] + 300, at[1], at[2]], 64), None);
        // one of the three taken away: the others are there still
        w.edit(|l| l.set(at, 0));
        assert_eq!((cell_at(&w, at, 1), cell_at(&w, at, 64), cell_at(&w, at, 4096)), (None, Some(9), Some(9)));
        // all of them: nothing, at any size
        w.edit(|l| (1..3).for_each(|x| l.set([at[0] + x, at[1], at[2]], 0)));
        for cell in [1i64, 4, 16, 64, 256, 1024, 4096, 16384] {
            assert_eq!(cell_at(&w, at, cell), None, "cells of {cell} voxels, the wall gone");
        }
        assert!(w.read(|l| l.put.iter().all(|level| level.is_empty())));
    }

    /// Voxels put in that a shape made since has taken for its own are
    /// counted out with the rest of what is forgotten of them.
    #[test]
    fn what_a_shape_takes_over_is_no_longer_counted_as_put_in() {
        let w = world();
        let at = [5000i64, 640, -3000];
        w.edit(|l| {
            l.set(at, 9);
            l.set([at[0] + 200, at[1], at[2]], 7);
        });
        // a hollow about the first far larger than is kept voxel by voxel
        w.edit(|l| l.fill_sphere(at.map(|v| v as f64), 60.0, 0));
        assert!(w.read(|l| l.size().2) >= 1, "it is kept as a shape");
        assert_eq!(cell_at(&w, at, 64), None);
        assert_eq!(cell_at(&w, [at[0] + 200, at[1], at[2]], 64), Some(7), "the one outside it stands");
        assert_eq!(cell_at(&w, at, 1024), None, "the cell of 64 m about the hollow holds nothing put in");
        assert_eq!(cell_at(&w, at, 4096), Some(7), "... and the one they share holds the one that stands");
        w.edit(|l| l.set([at[0] + 200, at[1], at[2]], 0));
        assert!(w.read(|l| l.put.iter().all(|level| level.is_empty())));
    }

    /// The same layer answers the same, however it came to be: what a
    /// large cell is said to hold goes by where the voxels in it are,
    /// not by the order they were put in, nor by what was once there.
    #[test]
    fn what_a_large_cell_holds_goes_by_where_and_not_by_when() {
        let (p1, p2, p3) = ([5000i64, 640, -3000], [5040i64, 700, -2990], [5020i64, 650, -2995]);
        let a = world();
        a.edit(|l| {
            l.set(p1, 9);
            l.set(p2, 7);
        });
        let b = world();
        b.edit(|l| {
            l.set(p2, 7);
            l.set(p3, 4); // (water, say, that has since run on)
            l.set(p1, 9);
            l.set(p3, 0);
        });
        for cell in [64i64, 256, 1024, 4096] {
            assert_eq!(cell_at(&a, p1, cell), cell_at(&b, p1, cell), "cells of {cell} voxels");
            assert!(cell_at(&a, p1, cell).is_some());
        }
        let counts = |w: &Edited| {
            w.read(|l| {
                l.put
                    .iter()
                    .map(|level| {
                        let mut all: Vec<_> = level.iter().map(|(k, n)| (*k, *n)).collect();
                        all.sort_unstable();
                        all
                    })
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(counts(&a), counts(&b));
    }
}
