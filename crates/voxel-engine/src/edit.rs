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

use crate::source::{InstanceRef, Prefab, RegionClass, VoxelSource};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

/// Edge of the blocks edits are kept in, voxels.
const CHUNK: i64 = 16;
/// Block sizes the layer keeps note of having edits in: 16, 64, ... up to
/// 16 * 4^(LEVELS-1) voxels (65 km).
const LEVELS: usize = 11;

struct EditChunk {
    /// Which voxels are changed: row `y + 16 z`, bit `x`.
    set: [u16; 256],
    /// What a changed voxel is now (0: nothing), `x + 16 (y + 16 z)`.
    mats: [u8; 4096],
}

/// The voxels that have been changed, and to what.
#[derive(Default)]
pub struct EditLayer {
    chunks: HashMap<[i64; 3], Box<EditChunk>>,
    /// By level: the blocks of 16 * 4^level voxels that hold a change.
    index: [HashSet<[i64; 3]>; LEVELS],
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

impl EditLayer {
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Make the voxel at `p` be `mat` (0: nothing).
    pub fn set(&mut self, p: [i64; 3], mat: u8) {
        let key = p.map(|v| v.div_euclid(CHUNK));
        let l = p.map(|v| v.rem_euclid(CHUNK) as usize);
        let chunk = self
            .chunks
            .entry(key)
            .or_insert_with(|| Box::new(EditChunk { set: [0; 256], mats: [0; 4096] }));
        chunk.set[l[1] + 16 * l[2]] |= 1 << l[0];
        chunk.mats[l[0] + 16 * (l[1] + 16 * l[2])] = mat;
        let mut k = key;
        for level in self.index.iter_mut() {
            if !level.insert(k) {
                break; // (and so every block above it is noted already)
            }
            k = k.map(|v| v.div_euclid(4));
        }
    }

    /// What the voxel at `p` has been made, if it has been changed.
    pub fn get(&self, p: [i64; 3]) -> Option<u8> {
        let chunk = self.chunks.get(&p.map(|v| v.div_euclid(CHUNK)))?;
        let l = p.map(|v| v.rem_euclid(CHUNK) as usize);
        ((chunk.set[l[1] + 16 * l[2]] >> l[0]) & 1 != 0).then(|| chunk.mats[l[0] + 16 * (l[1] + 16 * l[2])])
    }

    /// Of the voxels of the cube at `origin` (an aligned one, `size` a
    /// power of four up to 16): how many have been changed to something,
    /// how many to nothing, and one of the somethings.
    fn count(&self, origin: [i64; 3], size: i64) -> (u32, u32, u8) {
        let Some(chunk) = self.chunks.get(&origin.map(|v| v.div_euclid(CHUNK))) else { return (0, 0, 0) };
        let l = origin.map(|v| v.rem_euclid(CHUNK) as usize);
        let s = size as usize;
        let (mut some, mut none, mut which) = (0, 0, 0u8);
        for z in l[2]..l[2] + s {
            for y in l[1]..l[1] + s {
                let mut row = (chunk.set[y + 16 * z] >> l[0]) & (((1u32 << s) - 1) as u16);
                while row != 0 {
                    let x = l[0] + row.trailing_zeros() as usize;
                    row &= row - 1;
                    match chunk.mats[x + 16 * (y + 16 * z)] {
                        0 => none += 1,
                        m => {
                            some += 1;
                            which = m;
                        }
                    }
                }
            }
        }
        (some, none, which)
    }

    /// Of the block at `origin` with cells `cell` wide: the cells that
    /// have been emptied - every voxel of them taken away. (Cells larger
    /// than a chunk are never counted so.)
    fn taken(&self, origin: [i64; 3], cell: i64) -> u64 {
        let mut mask = 0u64;
        if cell > CHUNK {
            return 0;
        }
        for bit in 0..64i64 {
            let o = [origin[0] + (bit & 3) * cell, origin[1] + ((bit >> 2) & 3) * cell, origin[2] + (bit >> 4) * cell];
            let gone = if cell == 1 {
                self.get(o) == Some(0)
            } else {
                self.count(o, cell).1 as i64 == cell * cell * cell
            };
            if gone {
                mask |= 1u64 << bit;
            }
        }
        mask
    }

    /// Of the 64 voxels of the block at `origin`: those that have been
    /// changed, to something or to nothing.
    fn changed(&self, origin: [i64; 3]) -> u64 {
        let mut mask = 0u64;
        for bit in 0..64i64 {
            if self.get([origin[0] + (bit & 3), origin[1] + ((bit >> 2) & 3), origin[2] + (bit >> 4)]).is_some() {
                mask |= 1u64 << bit;
            }
        }
        mask
    }

    /// Has anything in the cube at `origin` been changed? (`size`: a power
    /// of four, the cube aligned to it.)
    pub fn any_in(&self, origin: [i64; 3], size: i64) -> bool {
        if self.chunks.is_empty() {
            return false;
        }
        if size < CHUNK {
            let (some, none, _) = self.count(origin, size);
            return some + none > 0;
        }
        match level_of(size) {
            Some(l) => self.index[l].contains(&origin.map(|v| v.div_euclid(size))),
            None => true, // (larger than is noted, or no such block: assume so)
        }
    }

    /// Has anything been changed in the cube at `origin` or right beside
    /// it - within a chunk of it, at the least? (For a cube of a chunk or
    /// more: in it or in any of the cubes its size around it.)
    pub fn any_near(&self, origin: [i64; 3], size: i64) -> bool {
        if self.chunks.is_empty() {
            return false;
        }
        let (unit, l) = match level_of(size.max(CHUNK)) {
            Some(l) => (size.max(CHUNK), l),
            None => return true,
        };
        let k = origin.map(|v| v.div_euclid(unit));
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if self.index[l].contains(&[k[0] + dx, k[1] + dy, k[2] + dz]) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Make every voxel whose middle is within `radius` (voxels) of
    /// `centre` be `mat` (0: dig it out). Returns the box of voxels
    /// touched, both corners included.
    pub fn fill_sphere(&mut self, centre: [f64; 3], radius: f64, mat: u8) -> ([i64; 3], [i64; 3]) {
        let lo = centre.map(|c| (c - radius).floor() as i64);
        let hi = centre.map(|c| (c + radius).ceil() as i64);
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    let d = [x as f64 + 0.5 - centre[0], y as f64 + 0.5 - centre[1], z as f64 + 0.5 - centre[2]];
                    if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= radius * radius {
                        self.set([x, y, z], mat);
                    }
                }
            }
        }
        (lo, hi)
    }
}

/// A source with edits laid over it.
pub struct Edited {
    inner: Arc<dyn VoxelSource + Send + Sync>,
    layer: RwLock<EditLayer>,
    /// (so that a world with no edits pays nothing for the asking)
    any: AtomicBool,
}

impl Edited {
    pub fn new(inner: Arc<dyn VoxelSource + Send + Sync>) -> Self {
        Self { inner, layer: RwLock::new(EditLayer::default()), any: AtomicBool::new(false) }
    }

    /// Change the layer. (Whoever draws or simulates the world has then
    /// to be told what box of it changed: `Streamer::rebuild`, and the
    /// like.)
    pub fn edit<R>(&self, f: impl FnOnce(&mut EditLayer) -> R) -> R {
        let mut layer = self.layer.write().unwrap();
        let r = f(&mut layer);
        self.any.store(!layer.is_empty(), Ordering::Release);
        r
    }

    /// Look at the layer.
    pub fn read<R>(&self, f: impl FnOnce(&EditLayer) -> R) -> R {
        f(&self.layer.read().unwrap())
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
    fn edited(&self, origin: [i64; 3], size: i64) -> bool {
        self.any.load(Ordering::Acquire) && self.layer.read().unwrap().any_in(origin, size)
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
    fn instance_block(&self) -> i64 {
        self.inner.instance_block()
    }

    fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
        self.inner.prefabs()
    }

    fn instance_at(&self, origin_vox: [i64; 3]) -> Option<InstanceRef> {
        // (a block of a prefab that has been edited is no longer that
        // prefab's: it is sampled, edits and all)
        if self.edited(origin_vox, self.inner.instance_block()) {
            return None;
        }
        self.inner.instance_at(origin_vox)
    }

    fn classify(&self, origin_vox: [i64; 3], size_vox: i64) -> RegionClass {
        if self.edited(origin_vox, size_vox) {
            return RegionClass::Mixed;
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

    fn grounded(&self, origin_vox: [i64; 3]) -> u64 {
        // (what has been put there is not the ground, and what has been
        // taken away is not there)
        let mut mask = self.inner.grounded(origin_vox);
        if mask != 0 && self.any.load(Ordering::Acquire) {
            let layer = self.layer.read().unwrap();
            if layer.any_in(origin_vox, 4) {
                mask &= !layer.changed(origin_vox);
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
        let mut mask = self.inner.sample_block(origin_vox, cell_vox, mats, normal);
        if !self.any.load(Ordering::Acquire) {
            return mask;
        }
        let layer = self.layer.read().unwrap();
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
        if !layer.any_in(origin_vox, 4 * cell_vox) {
            return mask;
        }
        for bit in 0..64i64 {
            let o = [
                origin_vox[0] + (bit & 3) * cell_vox,
                origin_vox[1] + ((bit >> 2) & 3) * cell_vox,
                origin_vox[2] + (bit >> 4) * cell_vox,
            ];
            if cell_vox == 1 {
                match layer.get(o) {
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
            // (a cell larger than a chunk is left as the source has it:
            // a change that small is nothing at the distance such a cell
            // is drawn from)
        }
        mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stone below voxel height 0.
    struct Ground;
    impl VoxelSource for Ground {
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
}
