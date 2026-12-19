//! The world's voxels as physics sees them.
//!
//! Asked of the scene's [`VoxelSource`] - what the renderer's tree is
//! built from - and not of the tree: the tree holds the world at the
//! detail the camera needs, and a body must land on the same ground
//! whether or not anything is looking at it. What has been asked is kept,
//! in chunks of 16³ voxels, for as long as there is room.

use glam::{IVec3, Vec3};
use std::collections::HashMap;
use std::sync::Arc;
use voxel_engine::source::{RegionClass, VoxelSource};

/// An inclusive voxel box edited outside the simulation. Invalidate the
/// collision queries before waking bodies and waking water at its rim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoxelsChanged {
    pub lo: [i64; 3],
    pub hi: [i64; 3],
}

impl VoxelsChanged {
    pub fn apply(self, world: &mut crate::ecs::World) {
        if world.has_resource::<WorldVoxels>() {
            crate::fluid::world_changed(world, self.lo, self.hi);
        }
        if world.try_read::<crate::soft::SoftBody>().is_some_and(|bodies| !bodies.is_empty()) {
            crate::soft::wake_near(world, self.lo, self.hi);
        }
        crate::gas::world_changed(world, self.lo, self.hi);
    }
}

/// Edge of a chunk, voxels.
pub const CHUNK: i64 = 16;

/// What a material is to a body that meets it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Deserialize)]
pub enum Phase {
    /// Stops it.
    #[default]
    Solid,
    /// Lets it in, bears it up and slows it.
    Liquid,
    /// Is not there: a blade of grass, the needles of a tree.
    Nothing,
}

#[derive(Clone)]
pub struct Mixed {
    /// A bit per voxel: row `y + 16 z`, bit `x`.
    pub solid: [u16; 256],
    pub liquid: [u16; 256],
    /// Material of every solid or liquid voxel, `x + 16 (y + 16 z)`.
    pub mats: [u8; 4096],
    /// The solid voxels that bear what comes to lie on them: those with
    /// something solid at three or more of their six faces (see
    /// [`Window::bears`]). Right for the voxels inside the chunk; of
    /// those at its faces, what is beyond the face is taken for nothing
    /// here, and whoever asks about one of them asks the voxels
    /// themselves.
    pub bears: [u16; 256],
}

impl Mixed {
    fn empty() -> Box<Self> {
        Box::new(Mixed { solid: [0; 256], liquid: [0; 256], mats: [0; 4096], bears: [0; 256] })
    }

    /// Work `bears` out of `solid`.
    fn bear(&mut self) {
        for z in 0..16usize {
            for y in 0..16usize {
                let row = self.solid[y + 16 * z];
                if row == 0 {
                    self.bears[y + 16 * z] = 0;
                    continue;
                }
                let side = |on: bool, at: usize| if on { self.solid[at] } else { 0 };
                let around = [
                    row << 1,
                    row >> 1,
                    side(y > 0, (y.max(1) - 1) + 16 * z),
                    side(y < 15, (y + 1).min(15) + 16 * z),
                    side(z > 0, y + 16 * (z.max(1) - 1)),
                    side(z < 15, y + 16 * (z + 1).min(15)),
                ];
                // (a bit a voxel, counted three deep: is it three or more?)
                let (mut one, mut two, mut three) = (0u16, 0u16, 0u16);
                for n in around {
                    three |= two & n;
                    two |= one & n;
                    one |= n;
                }
                self.bears[y + 16 * z] = row & three;
            }
        }
    }
}

#[derive(Clone)]
pub enum Chunk {
    Empty,
    Solid(u8),
    Liquid(u8),
    Mixed(Box<Mixed>),
}

use voxel_engine::edit::Keyed;

pub struct WorldVoxels {
    // Distinguish scene replacement and collision edits from ordinary cache eviction.
    pub(crate) collision_version: (u64, u64),
    pub(crate) navigation: crate::navigation::changes::Changes,
    source: Arc<dyn VoxelSource + Send + Sync>,
    /// The edit layer the source is read through, if it is one and
    /// whoever made this says so: what tells liquid the world gives - a
    /// lake - from liquid that was put there, a voxel at a time or as a
    /// shape (see [`Grounds::tops`]). None: all liquid is the world's.
    pub edits: Option<Arc<voxel_engine::edit::Edited>>,
    phase: [Phase; 256],
    chunks: HashMap<[i64; 3], Arc<Chunk>, Keyed>,
    /// Most chunks kept; past it, all are let go and asked for again as
    /// they are needed.
    pub capacity: usize,
    /// Chunks asked of the source so far.
    pub built: u64,
}

impl WorldVoxels {
    pub fn new(source: Arc<dyn VoxelSource + Send + Sync>, phase: [Phase; 256]) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_WORLD: AtomicU64 = AtomicU64::new(1);
        Self { collision_version: (NEXT_WORLD.fetch_add(1, Ordering::Relaxed), 0),
            navigation: Default::default(), source, edits: None, phase, chunks: HashMap::default(), capacity: 1 << 17, built: 0 }
    }

    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// A separate query cache over the same source, for parallel surveys
    /// during scene construction. Read only while source edits are paused.
    /// Chunks and change tracking stay private to the survey worker.
    pub fn survey(&self) -> WorldVoxels {
        let mut world = WorldVoxels::new(self.source.clone(), self.phase);
        world.capacity = 4096;
        world
    }

    /// True when the underlying generator proves no drawn geometry
    /// intersects this half-open cube. For a static survey only. This
    /// does not check in-memory patches or buried terrain.
    pub fn source_empty(&self, origin: [i64; 3], size: i64) -> bool {
        self.source.classify(origin, size) == voxel_engine::source::RegionClass::Empty
    }

    /// What each material is to a body.
    pub fn phases(&self) -> &[Phase; 256] {
        &self.phase
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Forget what was asked (the world changed).
    pub fn clear(&mut self) {
        self.collision_version.1 = self.collision_version.1.wrapping_add(1);
        self.navigation = Default::default();
        self.chunks.clear();
    }

    /// Forget what was asked of the voxels `lo..=hi`: they have changed.
    pub fn forget(&mut self, lo: [i64; 3], hi: [i64; 3]) {
        if (0..3).any(|a| lo[a] > hi[a]) { return; }
        self.collision_version.1 = self.collision_version.1.wrapping_add(1);
        self.navigation.forget(lo, hi);
        let (k0, k1) = (lo.map(|v| v.div_euclid(CHUNK)), hi.map(|v| v.div_euclid(CHUNK)));
        let boxed = (0..3).fold(1u128, |n, a| n.saturating_mul((k1[a] - k0[a] + 1) as u128));
        if boxed > self.chunks.len() as u128 {
            self.chunks.retain(|k, _| !(0..3).all(|a| k[a] >= k0[a] && k[a] <= k1[a]));
            return;
        }
        for z in k0[2]..=k1[2] {
            for y in k0[1]..=k1[1] {
                for x in k0[0]..=k1[0] {
                    self.chunks.remove(&[x, y, z]);
                }
            }
        }
    }

    fn uniform(&self, m: u8) -> Chunk {
        match self.phase[m as usize] {
            Phase::Solid => Chunk::Solid(m),
            Phase::Liquid => Chunk::Liquid(m),
            Phase::Nothing => Chunk::Empty,
        }
    }

    fn build(&self, key: [i64; 3]) -> Chunk {
        let o = [key[0] * CHUNK, key[1] * CHUNK, key[2] * CHUNK];
        let mut under = [0u8; 64];
        match self.source.classify(o, CHUNK) {
            // (nothing drawn here - but is the ground? a source may
            // leave out what cannot be seen: see `VoxelSource::buried`)
            RegionClass::Empty => match self.source.buried(o, CHUNK / 4, &mut under) {
                0 => return Chunk::Empty,
                u64::MAX => return self.uniform(under[0]),
                _ => {}
            },
            RegionClass::Solid(m) => return self.uniform(m),
            RegionClass::Mixed => {}
        }
        let mut mx = Mixed::empty();
        let mut any = false;
        // Keep a column together. Layered generators can reuse their
        // survey of the same sixteen columns up the whole stack.
        for bz in 0..4usize {
            for bx in 0..4usize {
                for by in 0..4usize {
                    let mut mats = [0u8; 64];
                    let mut normal = [0f32; 3];
                    let at = [o[0] + 4 * bx as i64, o[1] + 4 * by as i64, o[2] + 4 * bz as i64];
                    let mut mask = self.source.sample_block(at, 1, &mut mats, &mut normal);
                    let mut more = self.source.buried(at, 1, &mut under) & !mask;
                    mask |= more;
                    while more != 0 {
                        let bit = more.trailing_zeros() as usize;
                        more &= more - 1;
                        mats[bit] = under[bit];
                    }
                    while mask != 0 {
                        let bit = mask.trailing_zeros() as usize;
                        mask &= mask - 1;
                        let (x, y, z) = (4 * bx + (bit & 3), 4 * by + ((bit >> 2) & 3), 4 * bz + (bit >> 4));
                        let m = mats[bit];
                        match self.phase[m as usize] {
                            Phase::Solid => mx.solid[y + 16 * z] |= 1 << x,
                            Phase::Liquid => mx.liquid[y + 16 * z] |= 1 << x,
                            Phase::Nothing => continue,
                        }
                        mx.mats[x + 16 * (y + 16 * z)] = m;
                        any = true;
                    }
                }
            }
        }
        if any {
            mx.bear();
            Chunk::Mixed(mx)
        } else {
            Chunk::Empty
        }
    }

    fn chunk(&mut self, key: [i64; 3]) -> Arc<Chunk> {
        if let Some(c) = self.chunks.get(&key) {
            return c.clone();
        }
        if self.chunks.len() >= self.capacity {
            self.chunks.clear();
        }
        let c = Arc::new(self.build(key));
        self.built += 1;
        self.chunks.insert(key, c.clone());
        c
    }

    /// Have every chunk the boxes `min..=max` (voxel coordinates) reach
    /// asked for now, those not yet known side by side: what a step with
    /// many bodies in a place nothing has been before would otherwise ask
    /// for one after another (a blast's hundred pieces: a thousand chunks
    /// in their first step, and forty milliseconds of it).
    pub fn prepare(&mut self, boxes: &[([i64; 3], [i64; 3])]) {
        use rayon::prelude::*;
        let mut missing: Vec<[i64; 3]> = Vec::new();
        let mut asked = std::collections::HashSet::<[i64; 3], Keyed>::default();
        for &(min, max) in boxes {
            let (k0, k1) = (min.map(|v| v.div_euclid(CHUNK)), max.map(|v| v.div_euclid(CHUNK)));
            for z in k0[2]..=k1[2] {
                for y in k0[1]..=k1[1] {
                    for x in k0[0]..=k1[0] {
                        let key = [x, y, z];
                        if !self.chunks.contains_key(&key) && asked.insert(key) {
                            missing.push(key);
                        }
                    }
                }
            }
        }
        if missing.len() < 8 {
            return; // (as soon asked for as they are wanted)
        }
        if self.chunks.len() + missing.len() >= self.capacity {
            // Room is made by letting go what none of these boxes
            // reaches - not everything: with all of it let go, the
            // chunks every other body lay among were asked for again in
            // the same step, one by one. (Five hundred pieces of three
            // blasts flying: six to nine thousand chunks in one step,
            // a fifth of a second, every few seconds.)
            let mut needed = std::collections::HashSet::<[i64; 3], Keyed>::default();
            for &(min, max) in boxes {
                let (k0, k1) = (min.map(|v| v.div_euclid(CHUNK)), max.map(|v| v.div_euclid(CHUNK)));
                for z in k0[2]..=k1[2] {
                    for y in k0[1]..=k1[1] {
                        for x in k0[0]..=k1[0] {
                            needed.insert([x, y, z]);
                        }
                    }
                }
            }
            self.chunks.retain(|k, _| needed.contains(k));
        }
        let this = &*self;
        let built: Vec<Chunk> = missing.par_iter().map(|&key| this.build(key)).collect();
        self.built += built.len() as u64;
        for (key, chunk) in missing.into_iter().zip(built) {
            self.chunks.insert(key, Arc::new(chunk));
        }
    }

    /// Is there any liquid about the voxels `lo..=hi`, as far as the
    /// source shows at a glance - in cells of four metres? (A lake is
    /// seen; a puddle may not be.) A few questions to the source, where
    /// looking through the box chunk by chunk is thousands.
    pub fn liquid_about(&self, lo: [i64; 3], hi: [i64; 3]) -> bool {
        const BLOCK: i64 = 256;
        let (k0, k1) = (lo.map(|v| v.div_euclid(BLOCK)), hi.map(|v| v.div_euclid(BLOCK)));
        let (mut mats, mut n) = ([0u8; 64], [0f32; 3]);
        for z in k0[2]..=k1[2] {
            for y in k0[1]..=k1[1] {
                for x in k0[0]..=k1[0] {
                    let o = [x * BLOCK, y * BLOCK, z * BLOCK];
                    match self.source.classify(o, BLOCK) {
                        voxel_engine::source::RegionClass::Empty => continue,
                        voxel_engine::source::RegionClass::Solid(m) => {
                            if self.phase[m as usize] == Phase::Liquid {
                                return true;
                            }
                            continue;
                        }
                        voxel_engine::source::RegionClass::Mixed => {}
                    }
                    let mask = self.source.sample_block(o, BLOCK / 4, &mut mats, &mut n);
                    if (0..64).any(|b| (mask >> b) & 1 == 1 && self.phase[mats[b] as usize] == Phase::Liquid) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// What it takes to find the ground under a place, to be asked on
    /// any thread ([`Grounds::tops`]).
    pub fn grounds(&self) -> Grounds {
        Grounds { source: self.source.clone(), edits: self.edits.clone(), phase: self.phase }
    }

    /// [`Grounds::tops`] of a square of `n` by `n` cells.
    pub fn tops(&self, x0: i64, z0: i64, n: usize, cell: i64, y_hi: i64, y_lo: i64) -> (Vec<f32>, Vec<f32>) {
        self.grounds().tops(x0, z0, [n, n], cell, y_hi, y_lo)
    }

    /// Is the cube of `size` voxels at `origin` closed to what drifts - a
    /// gas? It is if more than half of it is something: solid or liquid,
    /// drawn by the source or only said to be there ([`VoxelSource::buried`]).
    /// Leaves and grass are not in its way. Asked of the source itself,
    /// at a quarter of the cube's edge - so `size` is to be a size the
    /// source's blocks come in, 4, 16, 64 ... - and nothing is kept of the
    /// answer here.
    pub fn blocked(&self, origin: [i64; 3], size: i64) -> bool {
        use voxel_engine::source::RegionClass;
        let class = self.source.classify(origin, size);
        if let RegionClass::Solid(m) = class {
            return self.phase[m as usize] != Phase::Nothing;
        }
        let cell = (size / 4).max(1);
        let mut mats = [0u8; 64];
        let mut mask = self.source.buried(origin, cell, &mut mats);
        if class == RegionClass::Mixed {
            let (mut drawn, mut n) = ([0u8; 64], [0f32; 3]);
            let shows = self.source.sample_block(origin, cell, &mut drawn, &mut n);
            for b in 0..64 {
                if (shows >> b) & 1 == 1 && (mask >> b) & 1 == 0 {
                    mats[b] = drawn[b];
                }
            }
            mask |= shows;
        }
        let mut filled = 0;
        for b in 0..64 {
            if (mask >> b) & 1 == 1 && self.phase[mats[b] as usize] != Phase::Nothing {
                filled += 1;
            }
        }
        filled > 32
    }

    /// Cast against the current physics voxels, including cached simulation
    /// changes. Choose which occupied phases and materials can stop the ray.
    /// The hit gives the exact voxel, entry face, distance in metres and material.
    pub fn raycast(
        &mut self,
        origin: glam::DVec3,
        direction: glam::DVec3,
        reach_m: f64,
        accepts: impl Fn(Phase, u8) -> bool,
    ) -> anyhow::Result<Option<voxel_engine::ray::VoxelHit<u8>>> {
        voxel_engine::ray::cast(origin, direction, reach_m, f64::from(crate::VOXEL_M), |cell| {
            let (phase, material) = self.at(cell);
            (phase != Phase::Nothing && accepts(phase, material)).then_some(material)
        })
    }

    /// What the voxel at `p` is to a body, and its material (nothing: 0).
    pub fn at(&mut self, p: [i64; 3]) -> (Phase, u8) {
        let key = p.map(|v| v.div_euclid(CHUNK));
        if !self.chunks.contains_key(&key) {
            self.chunk(key);
        }
        match &**self.chunks.get(&key).unwrap() {
            Chunk::Empty => (Phase::Nothing, 0),
            Chunk::Solid(m) => (Phase::Solid, *m),
            Chunk::Liquid(m) => (Phase::Liquid, *m),
            Chunk::Mixed(mx) => {
                let l = p.map(|v| v.rem_euclid(CHUNK) as usize);
                let row = l[1] + 16 * l[2];
                if (mx.solid[row] >> l[0]) & 1 != 0 {
                    (Phase::Solid, mx.mats[l[0] + 16 * row])
                } else if (mx.liquid[row] >> l[0]) & 1 != 0 {
                    (Phase::Liquid, mx.mats[l[0] + 16 * row])
                } else {
                    (Phase::Nothing, 0)
                }
            }
        }
    }

    /// The voxel at `p` has been made `mat` (0: nothing): what is kept of
    /// its chunk is put right where it stands. (For what changes a voxel
    /// at a time, many times a second - a liquid running: forgetting the
    /// chunk has the source asked for all of it again.)
    pub fn patch(&mut self, p: [i64; 3], mat: u8) {
        let phase = if mat == 0 { Phase::Nothing } else { self.phase[mat as usize] };
        let Some(c) = self.chunks.get_mut(&p.map(|v| v.div_euclid(CHUNK))) else {
            // A previous route may still refer to this evicted chunk.
            self.collision_version.1 = self.collision_version.1.wrapping_add(1);
            self.navigation.forget(p, p);
            return;
        };
        let chunk = Arc::make_mut(c);
        if !matches!(chunk, Chunk::Mixed(_)) {
            let mut mx = Mixed::empty();
            match *chunk {
                Chunk::Solid(m) => {
                    mx.solid = [u16::MAX; 256];
                    mx.bears = [u16::MAX; 256];
                    mx.mats = [m; 4096];
                }
                Chunk::Liquid(m) => {
                    mx.liquid = [u16::MAX; 256];
                    mx.mats = [m; 4096];
                }
                _ => {}
            }
            *chunk = Chunk::Mixed(mx);
        }
        let Chunk::Mixed(mx) = chunk else { unreachable!() };
        let l = p.map(|v| v.rem_euclid(CHUNK) as usize);
        let (row, bit) = (l[1] + 16 * l[2], 1u16 << l[0]);
        let was = mx.solid[row] & bit != 0;
        mx.solid[row] &= !bit;
        mx.liquid[row] &= !bit;
        mx.mats[l[0] + 16 * row] = 0;
        match phase {
            Phase::Solid => mx.solid[row] |= bit,
            Phase::Liquid => mx.liquid[row] |= bit,
            Phase::Nothing => {}
        }
        if phase != Phase::Nothing {
            mx.mats[l[0] + 16 * row] = mat;
        }
        // (what bears, only where something solid came or went: liquid
        // running, which this is for, changes none of it)
        if was != (phase == Phase::Solid) {
            self.collision_version.1 = self.collision_version.1.wrapping_add(1);
            self.navigation.forget(p, p);
            mx.bear();
        }
    }

    /// Whether the inclusive voxel box contains any material with solid
    /// physics phase. Uniform chunks terminate immediately and mixed chunks
    /// test only the intersecting bits of their exact voxel rows.
    pub fn any_solid(&mut self, lo: [i64; 3], hi: [i64; 3]) -> bool {
        self.solid_box::<false, false>(lo, hi, |_| true)
    }

    /// Like any_solid, accepting only solids passing a material filter.
    /// Only test the set bits of an occupied row.
    pub fn any_solid_where(&mut self, lo: [i64; 3], hi: [i64; 3], accept: impl Fn(u8) -> bool) -> bool {
        self.solid_box::<false, true>(lo, hi, accept)
    }

    /// Whether the entire inclusive box is solid, including mixed
    /// chunks. Used to prove continuous support for a flat walk.
    pub(crate) fn all_solid(&mut self, lo: [i64; 3], hi: [i64; 3]) -> bool {
        self.solid_box::<true, false>(lo, hi, |_| true)
    }

    fn solid_box<const ALL: bool, const FILTER: bool>(
        &mut self,
        lo: [i64; 3],
        hi: [i64; 3],
        accept: impl Fn(u8) -> bool,
    ) -> bool {
        if (0..3).any(|a| lo[a] > hi[a]) { return ALL; }
        let (first, last) = (lo.map(|v| v.div_euclid(CHUNK)), hi.map(|v| v.div_euclid(CHUNK)));
        for z in first[2]..=last[2] {
            for y in first[1]..=last[1] {
                for x in first[0]..=last[0] {
                    let origin = [x, y, z].map(|v| v * CHUNK);
                    match &*self.chunk([x, y, z]) {
                        Chunk::Empty | Chunk::Liquid(_) => if ALL { return false; },
                        Chunk::Solid(mat) => if !ALL && (!FILTER || accept(*mat)) { return true; },
                        Chunk::Mixed(m) => {
                            let a = [0, 1, 2].map(|i| lo[i].max(origin[i]) - origin[i]);
                            let b = [0, 1, 2].map(|i| hi[i].min(origin[i] + CHUNK - 1) - origin[i]);
                            let mask = (u16::MAX << a[0]) & (u16::MAX >> (15 - b[0]));
                            for z in a[2]..=b[2] {
                                for y in a[1]..=b[1] {
                                    let row = m.solid[(y + 16*z) as usize] & mask;
                                    if ALL {
                                        if row != mask { return false; }
                                    } else if FILTER {
                                        let mut bits = row;
                                        while bits != 0 {
                                            let i = bits.trailing_zeros() as usize + 16 * (y + 16*z) as usize;
                                            if accept(m.mats[i]) { return true; }
                                            bits &= bits - 1;
                                        }
                                    } else if row != 0 {
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        ALL
    }

    /// Every liquid voxel of the box `lo..=hi`, given to `f`.
    pub fn liquid_in(&mut self, lo: [i64; 3], hi: [i64; 3], mut f: impl FnMut([i64; 3])) {
        let chunks = (0..3).map(|a| (hi[a].div_euclid(CHUNK) - lo[a].div_euclid(CHUNK) + 1).max(0) as u128).product::<u128>();
        if chunks > 512 {
            // (a large box: not chunk by chunk)
            return self.liquid_where(lo, hi, &|_, _| true, &mut |p| f(p));
        }
        self.prepare(&[(lo, hi)]);
        let (k0, k1) = (lo.map(|v| v.div_euclid(CHUNK)), hi.map(|v| v.div_euclid(CHUNK)));
        for kz in k0[2]..=k1[2] {
            for ky in k0[1]..=k1[1] {
                for kx in k0[0]..=k1[0] {
                    let c = self.chunk([kx, ky, kz]);
                    let mx = match &*c {
                        Chunk::Empty | Chunk::Solid(_) => continue,
                        Chunk::Liquid(_) => None,
                        Chunk::Mixed(mx) => Some(mx),
                    };
                    let o = [kx * CHUNK, ky * CHUNK, kz * CHUNK];
                    let (a, b) = (
                        [0, 1, 2].map(|i| lo[i].max(o[i]) - o[i]),
                        [0, 1, 2].map(|i| hi[i].min(o[i] + CHUNK - 1) - o[i]),
                    );
                    for z in a[2]..=b[2] {
                        for y in a[1]..=b[1] {
                            let row = mx.map_or(u16::MAX, |m| m.liquid[(y + 16 * z) as usize]);
                            for x in a[0]..=b[0] {
                                if (row >> x) & 1 != 0 {
                                    f([o[0] + x, o[1] + y, o[2] + z]);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// As [`WorldVoxels::liquid_in`], of a box that may be very large:
    /// only cubes of voxels that `may(lo, hi)` says are worth looking
    /// into, and that the source does not say are empty or solid all
    /// through, are looked into. (A crater thirty metres across is asked
    /// about along its rim, where the rim is in water - not through its
    /// million chunks.)
    pub fn liquid_where(
        &mut self,
        lo: [i64; 3],
        hi: [i64; 3],
        may: &dyn Fn([i64; 3], [i64; 3]) -> bool,
        f: &mut dyn FnMut([i64; 3]),
    ) {
        const TOP: i64 = CHUNK * 64;
        let (k0, k1) = (lo.map(|v| v.div_euclid(TOP)), hi.map(|v| v.div_euclid(TOP)));
        for z in k0[2]..=k1[2] {
            for y in k0[1]..=k1[1] {
                for x in k0[0]..=k1[0] {
                    self.liquid_cube([x * TOP, y * TOP, z * TOP], TOP, lo, hi, may, f);
                }
            }
        }
    }

    fn liquid_cube(
        &mut self,
        o: [i64; 3],
        size: i64,
        lo: [i64; 3],
        hi: [i64; 3],
        may: &dyn Fn([i64; 3], [i64; 3]) -> bool,
        f: &mut dyn FnMut([i64; 3]),
    ) {
        let top = o.map(|v| v + size - 1);
        if (0..3).any(|a| top[a] < lo[a] || o[a] > hi[a]) || !may(o, top) {
            return;
        }
        if size > CHUNK {
            match self.source.classify(o, size) {
                RegionClass::Empty => return,
                RegionClass::Solid(m) if self.phase[m as usize] != Phase::Liquid => return,
                _ => {}
            }
            let s = size / 4;
            for i in 0..64i64 {
                self.liquid_cube([o[0] + (i & 3) * s, o[1] + ((i >> 2) & 3) * s, o[2] + (i >> 4) * s], s, lo, hi, may, f);
            }
            return;
        }
        let c = self.chunk(o.map(|v| v.div_euclid(CHUNK)));
        let mx = match &*c {
            Chunk::Empty | Chunk::Solid(_) => return,
            Chunk::Liquid(_) => None,
            Chunk::Mixed(mx) => Some(mx),
        };
        let (a, b) = ([0, 1, 2].map(|i| lo[i].max(o[i]) - o[i]), [0, 1, 2].map(|i| hi[i].min(top[i]) - o[i]));
        for z in a[2]..=b[2] {
            for y in a[1]..=b[1] {
                let row = mx.map_or(u16::MAX, |m| m.liquid[(y + 16 * z) as usize]);
                for x in a[0]..=b[0] {
                    if (row >> x) & 1 != 0 {
                        f([o[0] + x, o[1] + y, o[2] + z]);
                    }
                }
            }
        }
    }

    /// The voxels from `min` to `max` (voxel coordinates, both included),
    /// to be asked about without looking anything up.
    pub fn window(&mut self, min: [i64; 3], max: [i64; 3]) -> Window {
        let k0 = min.map(|v| v.div_euclid(CHUNK));
        let k1 = max.map(|v| v.div_euclid(CHUNK));
        let n = [0, 1, 2].map(|a| (k1[a] - k0[a] + 1).max(1) as i32);
        let mut chunks = Vec::with_capacity((n[0] * n[1] * n[2]) as usize);
        let (mut any_solid, mut any_liquid) = (false, false);
        for z in 0..n[2] as i64 {
            for y in 0..n[1] as i64 {
                for x in 0..n[0] as i64 {
                    let c = self.chunk([k0[0] + x, k0[1] + y, k0[2] + z]);
                    match &*c {
                        Chunk::Empty => {}
                        Chunk::Solid(_) => any_solid = true,
                        Chunk::Liquid(_) => any_liquid = true,
                        Chunk::Mixed(m) => {
                            any_solid |= m.solid.iter().any(|&r| r != 0);
                            any_liquid |= m.liquid.iter().any(|&r| r != 0);
                        }
                    }
                    chunks.push(c);
                }
            }
        }
        Window { base: k0.map(|k| k * CHUNK), n, chunks, any_solid, any_liquid, own_liquid: any_liquid, lying: None }
    }

    /// Is any voxel of the column over `p`, up to height `top` (voxels),
    /// solid? Gone up through chunk by chunk: of a chunk that is all one
    /// thing nothing is asked voxel by voxel. (For whoever asks whether a
    /// place is under the ground or open to the sky over it: a liquid
    /// that runs a voxel at a time, `crate::fluid`.)
    pub fn solid_over(&mut self, p: [i64; 3], top: i64) -> bool {
        let mut y = p[1] + 1;
        while y <= top {
            let key = [p[0].div_euclid(CHUNK), y.div_euclid(CHUNK), p[2].div_euclid(CHUNK)];
            let end = ((key[1] + 1) * CHUNK - 1).min(top);
            match &*self.chunk(key) {
                Chunk::Solid(_) => return true,
                Chunk::Empty | Chunk::Liquid(_) => {}
                Chunk::Mixed(mx) => {
                    let (x, z) = (p[0].rem_euclid(CHUNK) as usize, p[2].rem_euclid(CHUNK) as usize);
                    for at in y..=end {
                        if (mx.solid[at.rem_euclid(CHUNK) as usize + 16 * z] >> x) & 1 != 0 {
                            return true;
                        }
                    }
                }
            }
            y = end + 1;
        }
        false
    }
}

/// The ground of a world, as a liquid lying on it finds it: asked of the
/// world's source on whatever thread has the time (a tile of ground is
/// some thousands of questions: see [`Grounds::tops`]).
#[derive(Clone)]
pub struct Grounds {
    source: Arc<dyn VoxelSource + Send + Sync>,
    edits: Option<Arc<voxel_engine::edit::Edited>>,
    phase: [Phase; 256],
}

/// Edge of the blocks a column of the world is looked through in, voxels.
const BIG: i64 = 64;
/// How far above the heights given, and how far below, the ground is
/// still looked for (blocks: 256 m).
const LOOK_UP: i64 = 64;
const LOOK_DOWN: i64 = 64;
/// A solid thing this many quarter-metre cells thick, or more, is ground
/// to whatever comes down on it; a thinner one with air or liquid under
/// it - a bough, a plank, a floating log - is passed.
const THICK: u8 = 3;

/// One four-metre column of the world on its way down: the top of the
/// ground and of the world's own liquid in each of its 16 x 16
/// quarter-metre columns (voxels; `i64::MIN`: not found yet).
struct Shaft {
    ground: [i64; 256],
    /// Where the world's own liquid stands, as the world's source gives
    /// it - whatever has been dug out of it since.
    liquid: [i64; 256],
    /// ... and the top of what is still there of it, read through the
    /// edit layer (`i64::MIN`: none of it is).
    still: [i64; 256],
    /// A run of solid cells met and not yet known for ground: where it
    /// began, how many cells of it so far.
    run_top: [i64; 256],
    run_len: [u8; 256],
    left: usize,
}

impl Shaft {
    #[inline]
    fn solid(&mut self, c: usize, top: i64, cells: u8) {
        if self.ground[c] != i64::MIN {
            return;
        }
        if self.run_len[c] == 0 {
            self.run_top[c] = top;
        }
        self.run_len[c] = self.run_len[c].saturating_add(cells);
        if self.run_len[c] >= THICK {
            self.ground[c] = self.run_top[c];
            self.left -= 1;
        }
    }

    /// The run of column `c` has ended on something that is not solid:
    /// it is the ground all the same if `earth` (the world says there is
    /// earth under it that it does not draw), and passed over if not.
    #[inline]
    fn ends(&mut self, c: usize, earth: bool) {
        if self.ground[c] == i64::MIN && self.run_len[c] > 0 {
            if earth {
                self.ground[c] = self.run_top[c];
                self.left -= 1;
            }
            self.run_len[c] = 0;
        }
    }
}

impl Grounds {
    /// The top of the ground, and of the world's own liquid where there is
    /// any, over `n[0]` by `n[1]` cells of `cell` voxels (a multiple of 4)
    /// with their low corner at voxel `x0`, `z0`: metres up, x within z.
    /// No body of the world's over a cell: negative infinity there.
    ///
    /// Asked of the source and not of the chunks kept by `WorldVoxels` -
    /// a tile of ground under a sheet of water is a thousand columns, and
    /// a column a voxel at a time is no way to find a hillside: the source
    /// is asked which blocks hold anything, from four metres down to one,
    /// and of those what their quarter-metre cells hold. So the heights
    /// are right to a quarter of a metre.
    ///
    /// **Where it is looked for.** From voxel height `y_hi` down to
    /// `y_lo` - and on, where that finds none. A source may draw its
    /// ground as a shell with nothing under it (`VoxelSource::buried`):
    /// begun inside a hill, a look downward meets nothing at all, and the
    /// bottom of the band used to be given for ground - a pit 48 m deep
    /// under every cell uphill of a spring by more than the band, into
    /// which a flood would have drained. So the top of the band is asked
    /// about first, and if it is under the ground the look begins as much
    /// higher as it must; and a column with no ground by `y_lo` is
    /// followed down until it has one (256 m at the most: below that it
    /// is a hole, as deep as was looked).
    ///
    /// **What is ground.** What a liquid can lie on: a blade of grass and
    /// the needles of a tree are not (their `Phase` says), and neither is
    /// a thing under three quarters of a metre thick with air or liquid
    /// beneath it - a bough passed on the way down. A cell's ground is
    /// the mean of its quarter-metre columns, of those that stand no more
    /// than half a metre over its lower quartile if they are half of it
    /// or more: a trunk in a cell is not ground averaged in (four columns
    /// of sixteen, standing eight metres up, were two metres of ground
    /// that was not there: a dry square a metre across round every tree
    /// in a stream); a cell more than half filled by something is as high
    /// as it all comes to.
    ///
    /// **What is a body of the world's.** Liquid the world's source gives
    /// (a lake), over a cell whose ground is lower than its surface. Not
    /// liquid that was put there: read through an edit layer, a cell with
    /// one poured voxel in it is liquid, and a puddle armed as a lake was
    /// a spring without end. Where the layer has changed anything, the
    /// source under it is asked whether the liquid is its own.
    pub fn tops(&self, x0: i64, z0: i64, n: [usize; 2], cell: i64, y_hi: i64, y_lo: i64) -> (Vec<f32>, Vec<f32>) {
        let (ground, liquid, _) = self.tops_left(x0, z0, n, cell, y_hi, y_lo);
        (ground, liquid)
    }

    /// [`Grounds::tops`], and with them how high what is **left** of the
    /// world's body stands over each cell: its own level where nothing
    /// has been taken out of it, lower where something has (the ground,
    /// where none is left) - a blast's ball of air cut out of a lake.
    ///
    /// The two were one, and the one was read off what the edit layer
    /// had left: a cell under the rim of a crater in a lake was given a
    /// body standing where the crater's cut began - 2.75 m under the
    /// lake beside it, a quarter of a metre under it one cell on (`voxel
    /// --lake-test 480 --dig 12`, the tiles 464,473 and 463,473). Held
    /// there, it stood at that for ever: a step in the lake that no
    /// flow could level, and tiles never as the world gave them and so
    /// never given back. And a blast in open water left a bowl of held
    /// cells with nothing beside them to run: no wave. So where the
    /// layer has changed a block the world's own source is asked how
    /// high its liquid stands there (the level: the lake's), and the
    /// layer what of that it still has (what is left).
    pub fn tops_left(&self, x0: i64, z0: i64, n: [usize; 2], cell: i64, y_hi: i64, y_lo: i64) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
        use rayon::prelude::*;
        assert!(cell % 4 == 0 && cell > 0);
        let per = (cell / 4) as usize; // quarter-metre columns to a cell's edge
        let (fx, fz) = (n[0] * per, n[1] * per); // ... and to the rectangle's
        let (bx0, bz0) = (x0.div_euclid(BIG), z0.div_euclid(BIG));
        let (bx1, bz1) = ((x0 + n[0] as i64 * cell - 1).div_euclid(BIG), (z0 + n[1] as i64 * cell - 1).div_euclid(BIG));
        let (top_y, low_y) = (y_hi.div_euclid(BIG), y_lo.div_euclid(BIG));
        let blocks: Vec<(i64, i64)> = (bz0..=bz1).flat_map(|z| (bx0..=bx1).map(move |x| (x, z))).collect();
        let found: Vec<(i64, i64, Box<Shaft>)> =
            blocks.par_iter().map(|&(bx, bz)| (bx, bz, self.shaft(bx, bz, top_y, low_y))).collect();
        // the quarter-metre columns of the rectangle itself, then its cells
        let mut g = vec![i64::MIN; fx * fz];
        let mut l = vec![i64::MIN; fx * fz];
        let mut lf = vec![i64::MIN; fx * fz];
        for (bx, bz, shaft) in found {
            for c in 0..256usize {
                let (x, z) = (bx * BIG + 4 * (c & 15) as i64 - x0, bz * BIG + 4 * (c >> 4) as i64 - z0);
                if x < 0 || z < 0 || x >= n[0] as i64 * cell || z >= n[1] as i64 * cell {
                    continue;
                }
                let i = (x / 4) as usize + fx * (z / 4) as usize;
                g[i] = shaft.ground[c];
                l[i] = shaft.liquid[c];
                lf[i] = shaft.still[c];
            }
        }
        let v = crate::VOXEL_M as f64;
        let mut ground = Vec::with_capacity(n[0] * n[1]);
        let mut liquid = Vec::with_capacity(n[0] * n[1]);
        let mut left = Vec::with_capacity(n[0] * n[1]);
        let mut tops: Vec<i64> = Vec::with_capacity(per * per);
        // (a cell's quarter-metre columns, those nearest its middle first:
        // see where a cell's ground is asked again, below)
        let mut order: Vec<(usize, usize)> = (0..per * per).map(|i| (i % per, i / per)).collect();
        order.sort_by_key(|&(dx, dz)| {
            let m = per as i64 - 1;
            (2 * dx as i64 - m).pow(2) + (2 * dz as i64 - m).pow(2)
        });
        for cz in 0..n[1] {
            for cx in 0..n[0] {
                let mut level = i64::MIN;
                // (has any column of the cell less of the body than the
                // world gave it, and how deep what they have left is,
                // summed: voxels)
                let (mut cut, mut stands) = (false, 0i64);
                tops.clear();
                for dz in 0..per {
                    for dx in 0..per {
                        let i = (cx * per + dx) + fx * (cz * per + dz);
                        tops.push(g[i]);
                        level = level.max(l[i]);
                        if l[i] > g[i] {
                            cut |= lf[i] < l[i];
                            // A drained column has no remaining liquid level
                            // (i64::MIN). Only an actual depth contributes.
                            if lf[i] > g[i] {
                                stands += lf[i] - g[i];
                            }
                        }
                    }
                }
                tops.sort_unstable();
                let quartile = tops[(tops.len() - 1) / 4];
                let open = tops.iter().take_while(|&&t| t <= quartile + 8).count();
                let of = if open * 2 >= tops.len() { &tops[..open] } else { &tops[..] };
                let mut height = of.iter().map(|&t| t as f64).sum::<f64>() / of.len() as f64 * v;
                // That is where the ground is to a quarter of a metre, as
                // the source draws it at a quarter of a metre: and a
                // source's coarse cell is filled if anything in it may be
                // (`VoxelSource`) - its foot under the ground, and in the
                // test scene under the grass that stands on the ground.
                // Taken as it came, the ground under a sheet was found
                // 40-46 cm higher than the voxels that are drawn (over a
                // meadow, `LV_TOPS_CHECK=1 voxel --sheet-truth
                // 29986,30788`; never less than 8 cm), and a film of
                // water was drawn standing that high over the grass, in
                // stripes down a slope. So the ground of a cell is asked
                // again of the voxels themselves: of the quarter-metre
                // column nearest the cell's middle that stands where most
                // of its open columns do, and of the one across the
                // middle from it (on a slope two columns to one side of
                // the middle are both higher than it, or both lower) -
                // 32 voxel columns, a voxel at a time. Not under deep
                // water of the world's own: a lake's bed a third of a
                // metre out is nothing to a column of water metres deep,
                // and a lake is hundreds of tiles.
                let deep_under = level != i64::MIN && level as f64 * v - height > 1.0;
                if !deep_under && quartile != i64::MIN {
                    let most = of[of.len() / 2];
                    let at = |dx: usize, dz: usize| (cx * per + dx) + fx * (cz * per + dz);
                    let stands = |dx: usize, dz: usize| g[at(dx, dz)] != i64::MIN && (g[at(dx, dz)] - most).abs() <= 4;
                    if let Some(&(dx, dz)) = order.iter().find(|&&(dx, dz)| stands(dx, dz)) {
                        let across = (per - 1 - dx, per - 1 - dz);
                        let both = stands(across.0, across.1) && across != (dx, dz);
                        let (mut sum, mut asked) = (0f64, 0u32);
                        for (dx, dz) in [(dx, dz), across].into_iter().take(if both { 2 } else { 1 }) {
                            let (qx, qz) = (x0 + 4 * (cx * per + dx) as i64, z0 + 4 * (cz * per + dz) as i64);
                            sum += self.column_top(qx, g[at(dx, dz)], qz);
                            asked += 1;
                        }
                        height = sum / asked as f64 * v;
                    }
                }
                ground.push(height as f32);
                // (a body of the world's stands over the cell if it stands
                // over any of it and the cell's ground is under its surface:
                // so no cell beside one stands lower than the body and dry)
                let level = if level == i64::MIN { f64::NEG_INFINITY } else { level as f64 * v };
                liquid.push(if level > height { level as f32 } else { f32::NEG_INFINITY });
                // (what is left: the level itself where nothing is gone -
                // to the last bit, so that it can be told from less)
                left.push(if level <= height {
                    f32::NEG_INFINITY
                } else if cut {
                    (height + stands as f64 / (per * per) as f64 * v).min(level - 0.01) as f32
                } else {
                    level as f32
                });
            }
        }
        (ground, liquid, left)
    }

    /// How high, in the mean over the sixteen voxel columns of the
    /// quarter-metre column at `qx`, `qz`, the ground stands (voxels):
    /// the source's coarse cells say no higher than `top`, and its voxels
    /// are asked from the cell under that down - three cells at the most,
    /// which is as far as a coarse cell that stands for what grows on the
    /// ground stands over the ground.
    fn column_top(&self, qx: i64, top: i64, qz: i64) -> f64 {
        let (mut mats, mut normal) = ([0u8; 64], [0f32; 3]);
        let mut found = [i64::MIN; 16];
        let mut left = 16;
        let mut y = top;
        for _ in 0..3 {
            y -= 4;
            let mask = self.source.sample_block([qx, y, qz], 1, &mut mats, &mut normal);
            for (c, f) in found.iter_mut().enumerate().filter(|(_, f)| **f == i64::MIN) {
                for cy in (0..4usize).rev() {
                    let bit = (c & 3) + 4 * cy + 16 * (c >> 2);
                    if (mask >> bit) & 1 == 1 && self.phase[mats[bit] as usize] == Phase::Solid {
                        *f = y + cy as i64 + 1;
                        left -= 1;
                        break;
                    }
                }
            }
            if left == 0 {
                break;
            }
        }
        // (a voxel column with none of it so far down: no higher than that)
        found.iter().map(|&f| if f == i64::MIN { y } else { f } as f64).sum::<f64>() / 16.0
    }

    /// One four-metre column of the world, looked through from the top
    /// down ([`Grounds::tops`]).
    fn shaft(&self, bx: i64, bz: i64, mut top_y: i64, low_y: i64) -> Box<Shaft> {
        let mut s = Box::new(Shaft {
            ground: [i64::MIN; 256],
            liquid: [i64::MIN; 256],
            still: [i64::MIN; 256],
            run_top: [i64::MIN; 256],
            run_len: [0; 256],
            left: 256,
        });
        let (mut mats, mut normal, mut under) = ([0u8; 64], [0f32; 3], [0u8; 64]);
        // Under the ground at the top? (any cell of the block's top layer
        // filled, though nothing is drawn there) Then from higher.
        const TOP_LAYER: u64 = 0xF000_F000_F000_F000;
        for _ in 0..LOOK_UP {
            if self.source.buried([bx * BIG, top_y * BIG, bz * BIG], BIG / 4, &mut under) & TOP_LAYER == 0 {
                break;
            }
            top_y += 1;
        }
        let mut by = top_y;
        while s.left > 0 && by >= low_y - LOOK_DOWN {
            let o = [bx * BIG, by * BIG, bz * BIG];
            by -= 1;
            // (has anything been put into this block or taken out of it?
            // If not, the liquid in it is the world's without asking)
            let mut changed: Option<bool> = None;
            // (Where it has, the world's own source is asked where its
            // liquid stands in the block before the block is gone down
            // through as it now is: a ball of air cut out of a lake is
            // empty to the layer, and the lake's level is not to be
            // read off the water under the ball.)
            if self.edits.is_some() && self.changed(o, &mut changed) {
                self.own(&mut s, o);
            }
            let class = match self.source.classify(o, BIG) {
                // (all one liquid - but whose? Where the block has been
                // changed it is looked into a metre at a time)
                RegionClass::Solid(m) if self.phase[m as usize] == Phase::Liquid && self.changed(o, &mut changed) => {
                    RegionClass::Mixed
                }
                class => class,
            };
            match class {
                RegionClass::Empty => {
                    for mz in 0..4i64 {
                        for mx in 0..4i64 {
                            self.nothing(&mut s, [o[0] + 16 * mx, o[1] + 48, o[2] + 16 * mz], mx, mz, &mut under);
                        }
                    }
                    continue;
                }
                RegionClass::Solid(m) => {
                    for c in 0..256 {
                        self.all(&mut s, c, m, o[1] + BIG, 16);
                    }
                    continue;
                }
                RegionClass::Mixed => {}
            }
            // its metre blocks, from the top down
            for my in (0..4i64).rev() {
                for mz in 0..4i64 {
                    for mx in 0..4i64 {
                        let within = move |c: usize| (c & 15) as i64 / 4 == mx && (c >> 4) as i64 / 4 == mz;
                        if !(0..256).any(|c| within(c) && s.ground[c] == i64::MIN) {
                            continue;
                        }
                        let m = [o[0] + 16 * mx, o[1] + 16 * my, o[2] + 16 * mz];
                        let mask = match self.source.classify(m, 16) {
                            RegionClass::Empty => 0,
                            RegionClass::Solid(mat) if self.phase[mat as usize] != Phase::Liquid || !self.changed(o, &mut changed) => {
                                for c in (0..256).filter(|&c| within(c)) {
                                    self.all(&mut s, c, mat, m[1] + 16, 4);
                                }
                                continue;
                            }
                            _ => self.source.sample_block(m, 4, &mut mats, &mut normal),
                        };
                        if mask == 0 {
                            self.nothing(&mut s, m, mx, mz, &mut under);
                            continue;
                        }
                        // (what the source under the edits has in the
                        // same cells, where the two may differ)
                        let mut own: Option<(u64, [u8; 64])> = None;
                        // (... and what it says is there undrawn)
                        let mut earth: Option<u64> = None;
                        for cz in 0..4usize {
                            for cx in 0..4usize {
                                let c = (mx as usize * 4 + cx) + 16 * (mz as usize * 4 + cz);
                                for cy in (0..4usize).rev() {
                                    if s.ground[c] != i64::MIN {
                                        break;
                                    }
                                    let bit = cx + 4 * cy + 16 * cz;
                                    let top = m[1] + 4 * (cy as i64 + 1);
                                    let phase = if (mask >> bit) & 1 == 0 { Phase::Nothing } else { self.phase[mats[bit] as usize] };
                                    if phase == Phase::Solid {
                                        s.solid(c, top, 1);
                                        continue;
                                    }
                                    if s.run_len[c] > 0 {
                                        let e = *earth.get_or_insert_with(|| self.source.buried(m, 4, &mut under));
                                        s.ends(c, (e >> bit) & 1 != 0);
                                        if s.ground[c] != i64::MIN {
                                            break;
                                        }
                                    }
                                    if phase == Phase::Liquid && s.still[c] == i64::MIN {
                                        let mine = !self.changed(o, &mut changed) || {
                                            let (mask, mats) = own.get_or_insert_with(|| {
                                                let inner = self.edits.as_ref().unwrap().inner();
                                                let (mut mats, mut n) = ([0u8; 64], [0f32; 3]);
                                                (inner.sample_block(m, 4, &mut mats, &mut n), mats)
                                            });
                                            (*mask >> bit) & 1 != 0 && self.phase[mats[bit] as usize] == Phase::Liquid
                                        };
                                        // (the world's own, and still
                                        // there: the top of what is left
                                        // of it - and its level, if
                                        // nothing above it was the world's)
                                        if mine {
                                            s.still[c] = top;
                                            if s.liquid[c] == i64::MIN {
                                                s.liquid[c] = top;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        for c in 0..256 {
            if s.ground[c] == i64::MIN {
                // (a run still going where the look stopped is ground;
                // with none, a hole as deep as was looked)
                s.ground[c] = if s.run_len[c] > 0 { s.run_top[c] } else { (by + 1) * BIG };
            }
        }
        s
    }

    /// Has the edit layer changed anything in the block of [`BIG`] voxels
    /// at `o`? (Asked once a block: `known`.)
    #[inline]
    fn changed(&self, o: [i64; 3], known: &mut Option<bool>) -> bool {
        *known.get_or_insert_with(|| self.edits.as_ref().is_some_and(|e| e.read(|layer| layer.any_in(o, BIG))))
    }

    /// Column `c` of a shaft comes down on a whole region of `mat`, whose
    /// top is at `top` and which is `cells` quarter-metre cells deep.
    #[inline]
    fn all(&self, s: &mut Shaft, c: usize, mat: u8, top: i64, cells: u8) {
        if s.ground[c] != i64::MIN {
            return;
        }
        match self.phase[mat as usize] {
            Phase::Solid => s.solid(c, top, cells),
            // (a whole region of liquid is only ever come down on here
            // where the layer has changed nothing: the world's, all of it)
            Phase::Liquid => {
                s.ends(c, false);
                if s.liquid[c] == i64::MIN {
                    s.liquid[c] = top;
                }
                if s.still[c] == i64::MIN {
                    s.still[c] = top;
                }
            }
            Phase::Nothing => s.ends(c, false),
        }
    }

    /// In the block at `o`, which the edit layer has changed: where the
    /// liquid of the world's own source stands in each column that has
    /// not yet come to its ground or to any of it - the level of the
    /// body the world gives there, whatever the layer has since taken
    /// out of it. (A few questions to the source under the layer, of the
    /// blocks that hold liquid; only ever where something was changed.)
    fn own(&self, s: &mut Shaft, o: [i64; 3]) {
        let wants = |s: &Shaft, c: usize| s.ground[c] == i64::MIN && s.liquid[c] == i64::MIN;
        if !(0..256).any(|c| wants(s, c)) {
            return;
        }
        let inner = self.edits.as_ref().unwrap().inner();
        match inner.classify(o, BIG) {
            RegionClass::Empty => return,
            RegionClass::Solid(m) => {
                if self.phase[m as usize] == Phase::Liquid {
                    for c in (0..256).filter(|&c| wants(s, c)).collect::<Vec<_>>() {
                        s.liquid[c] = o[1] + BIG;
                    }
                }
                return;
            }
            RegionClass::Mixed => {}
        }
        let (mut mats, mut normal) = ([0u8; 64], [0f32; 3]);
        for my in (0..4i64).rev() {
            for mz in 0..4i64 {
                for mx in 0..4i64 {
                    let within = move |c: usize| (c & 15) as i64 / 4 == mx && (c >> 4) as i64 / 4 == mz;
                    if !(0..256).any(|c| within(c) && wants(s, c)) {
                        continue;
                    }
                    let m = [o[0] + 16 * mx, o[1] + 16 * my, o[2] + 16 * mz];
                    match inner.classify(m, 16) {
                        RegionClass::Empty => {}
                        RegionClass::Solid(mat) => {
                            if self.phase[mat as usize] == Phase::Liquid {
                                for c in (0..256).filter(|&c| within(c)) {
                                    if wants(s, c) {
                                        s.liquid[c] = m[1] + 16;
                                    }
                                }
                            }
                        }
                        RegionClass::Mixed => {
                            let mask = inner.sample_block(m, 4, &mut mats, &mut normal);
                            for cz in 0..4usize {
                                for cx in 0..4usize {
                                    let c = (mx as usize * 4 + cx) + 16 * (mz as usize * 4 + cz);
                                    if !wants(s, c) {
                                        continue;
                                    }
                                    for cy in (0..4usize).rev() {
                                        let bit = cx + 4 * cy + 16 * cz;
                                        if (mask >> bit) & 1 != 0 && self.phase[mats[bit] as usize] == Phase::Liquid {
                                            s.liquid[c] = m[1] + 4 * (cy as i64 + 1);
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// The columns of a shaft over the metre block `mx`, `mz` come down
    /// on nothing drawn - the block of a metre at `m` is empty. A run of
    /// solid that ends so is passed over, unless the source says there is
    /// earth there that it does not draw: then it was the ground's skin.
    fn nothing(&self, s: &mut Shaft, m: [i64; 3], mx: i64, mz: i64, under: &mut [u8; 64]) {
        let within = move |c: usize| (c & 15) as i64 / 4 == mx && (c >> 4) as i64 / 4 == mz;
        if !(0..256).any(|c| within(c) && s.ground[c] == i64::MIN && s.run_len[c] > 0) {
            return;
        }
        let earth = self.source.buried(m, 4, under);
        for cz in 0..4usize {
            for cx in 0..4usize {
                let c = (mx as usize * 4 + cx) + 16 * (mz as usize * 4 + cz);
                s.ends(c, (earth >> (cx + 12 + 16 * cz)) & 1 != 0);
            }
        }
    }
}

/// Liquid that lies over a window's ground and is not in its chunks - a
/// sheet ([`crate::sheet`]): of each cell of ground the window reaches,
/// and one more all round, where the liquid's surface stands and how it
/// runs. Whoever keeps the sheets lays it over the window
/// ([`Window::lay`]), and the window answers for it as for the world's
/// own liquid.
///
/// Laid over, and not written into the chunks: a metre cell a metre
/// deep is 4,096 voxels, and to the liquid that runs a voxel at a time
/// (`crate::fluid`) liquid in a chunk that nobody put there is a lake's,
/// with all of the lake behind it. A body is over a few dozen cells.
///
/// **The surface is the one that is drawn.** Over each voxel's column
/// it stands where the cells about it say - taken smoothly from one
/// cell's middle to the next, of the cells that have a surface, and to
/// the nearest voxel: `voxel-engine`'s `sheet.glsl` (`sheetAt`), which
/// reads the same heights (`crate::sheet::SheetShot::top`). What
/// floats, floats on what is seen. (To within what the image the pass
/// reads keeps of a height: four millimetres. And of a tile that is
/// one level all over the pass takes that level for every cell, where
/// this takes each cell's own, a voxel's rounding from it at the most.)
pub struct Lying {
    /// A cell's edge, voxels.
    pub cell: i32,
    /// The low corner of the first cell, voxels from the window's base
    /// along x and z; and how many cells there are each way.
    pub x0: i32,
    pub z0: i32,
    pub n: [i32; 2],
    /// What the sheets are of.
    pub mat: u8,
    /// The cells, x within z.
    pub cols: Vec<Lie>,
}

/// One cell of [`Lying`].
#[derive(Clone, Copy, Debug)]
pub struct Lie {
    /// Where the liquid's surface stands over the cell, voxels up from
    /// the window's base. Negative infinity: no liquid.
    pub top: f32,
    /// Nothing lower than this is of it (voxels up from the base): a
    /// cell's edge under its ground. What is under that is a place the
    /// sheet knows nothing of - a passage under a stream - and the
    /// chunks answer for it.
    pub bed: f32,
    /// How the liquid runs, m/s along x and z.
    pub run: [f32; 2],
    /// The liquid is a sheet's, to be answered for from here. If not,
    /// the surface is that of the world's own liquid, held: the chunks
    /// have it, and it is here for the cells beside it to be drawn to.
    pub sheet: bool,
    /// The world's own liquid over this cell is the sheets' now - taken,
    /// or dug into (see `crate::sheet`): what the chunks have of liquid
    /// from the bed up is not there. (A lake that has been taken and
    /// has run out is in the world's voxels still, at the level the
    /// world gave it.)
    pub gone: bool,
}

impl Lie {
    pub const NONE: Lie = Lie { top: f32::NEG_INFINITY, bed: f32::INFINITY, run: [0.0; 2], sheet: false, gone: false };
}

impl Lying {
    /// Of a block `tall` voxels high whose middle is `y` voxels up, in
    /// the column of the voxel `c` (which is not solid), `own` of which
    /// (0..1) the chunks say is in liquid of the world's: how much of it
    /// is in liquid, whether that is a sheet's, and how the liquid over
    /// its cell runs.
    ///
    /// Of a sheet the surface is known, and the block is in it as far
    /// as that stands up it: a voxel itself (`tall` 1, about its own
    /// middle) is in it or not, the surface being drawn to the voxel; a
    /// larger block by parts (see `physics`, where a body's weight is
    /// borne up).
    #[inline]
    fn at(&self, c: IVec3, y: f32, own: f32, tall: f32) -> (f32, bool, [f32; 2]) {
        let (x, z) = ((c.x - self.x0).div_euclid(self.cell), (c.z - self.z0).div_euclid(self.cell));
        if x < 0 || z < 0 || x >= self.n[0] || z >= self.n[1] {
            return (own, false, [0.0; 2]);
        }
        let me = &self.cols[(x + self.n[0] * z) as usize];
        if (c.y as f32) < me.bed {
            return (own, false, [0.0; 2]);
        }
        if own > 0.0 && !me.gone {
            return (own, false, me.run);
        }
        if !me.sheet {
            return (0.0, false, me.run);
        }
        (((self.surface(c, x, z, me) - (y - 0.5 * tall)) / tall).clamp(0.0, 1.0), true, me.run)
    }

    /// The height the surface is drawn at over the column of voxel `c`,
    /// which is in the cell `x`, `z` (`me`, which has a surface): voxels
    /// up from the base, a whole number of them.
    ///
    /// `sheet.glsl`'s `sheetAt`: at the column's middle, the four cells
    /// whose middles lie about it weighed by how near each is - those
    /// of them that have a surface; one with none says nothing of where
    /// this one's goes - and to the nearest voxel.
    #[inline]
    fn surface(&self, c: IVec3, x: i32, z: i32, me: &Lie) -> f32 {
        // where in the cell the column's middle is, from the cell's own
        let per = self.cell as f32;
        let f = [
            ((c.x - self.x0 - x * self.cell) as f32 + 0.5) / per - 0.5,
            ((c.z - self.z0 - z * self.cell) as f32 + 0.5) / per - 0.5,
        ];
        let o = [if f[0] < 0.0 { -1 } else { 0 }, if f[1] < 0.0 { -1 } else { 0 }];
        let w = [f[0] - o[0] as f32, f[1] - o[1] as f32];
        let (mut sum, mut top) = (0f32, 0f32);
        for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (ax, az) = (x + o[0] + dx, z + o[1] + dz);
            if ax < 0 || az < 0 || ax >= self.n[0] || az >= self.n[1] {
                continue;
            }
            let t = self.cols[(ax + self.n[0] * az) as usize].top;
            if t > f32::NEG_INFINITY {
                let k = (if dx == 1 { w[0] } else { 1.0 - w[0] }) * (if dz == 1 { w[1] } else { 1.0 - w[1] });
                sum += k;
                top += k * t;
            }
        }
        // (its own cell is one of the four, and never the furthest)
        if sum <= 0.0 {
            return (me.top + 0.5).floor();
        }
        (top / sum + 0.5).floor()
    }
}

/// A box of the world's voxels. Cells are named from its corner
/// ([`Window::base`], in voxel coordinates); a cell outside it is empty.
pub struct Window {
    pub base: [i64; 3],
    n: [i32; 3],
    chunks: Vec<Arc<Chunk>>,
    pub any_solid: bool,
    pub any_liquid: bool,
    /// (any in its chunks: the world's own, or put into the world)
    own_liquid: bool,
    /// Liquid lying in sheets about it, if any has been laid over it.
    lying: Option<Box<Lying>>,
}

impl Window {
    /// Lay liquid that lies in sheets over the window: from now on it
    /// answers for that too.
    pub fn lay(&mut self, lying: Lying) {
        self.any_liquid |= lying.cols.iter().any(|l| l.sheet);
        self.lying = Some(Box::new(lying));
    }

    /// Has liquid lying in sheets been laid over it?
    pub fn sheeted(&self) -> bool {
        self.lying.is_some()
    }

    /// The liquid the cell `c` is in, if it is in any: what it is of,
    /// how it runs (m/s along x and z; the world's own liquid in its
    /// voxels stands still, but for where a sheet draws on it), and
    /// whether it is a sheet's.
    #[inline]
    pub fn in_liquid(&self, c: IVec3) -> Option<(u8, [f32; 2], bool)> {
        self.immersed(c.as_vec3() + 0.5, 1.0).map(|(_, mat, run, sheet)| (mat, run, sheet))
    }

    /// As [`Window::in_liquid`], of a block `tall` voxels high whose
    /// middle is at `p` (voxels from the window's corner, anywhere in a
    /// cell): first, how much of the block is in the liquid, 0..1 (none
    /// of it, or its middle in something solid: `None`).
    ///
    /// By parts: as much of the block as the liquid's surface stands up
    /// it. In the world's own liquid that is the voxels of its column
    /// that are liquid, each for as much of the block as it holds; in a
    /// sheet's, up to the surface as it is drawn ([`Lying`]). A block of
    /// one voxel about a cell's middle is that cell: in, or out.
    ///
    /// (What a body's weight is borne up by, `physics`. All or nothing
    /// by the middle voxel - as it was, for the world's own liquid - a
    /// crate afloat had a whole layer of the points its volume is felt
    /// at go in and out together, a sixth of its lift: it rocked on a
    /// lake for as long as anyone looked, and never fell asleep.)
    #[inline]
    pub fn immersed(&self, p: Vec3, tall: f32) -> Option<(f32, u8, [f32; 2], bool)> {
        let c = p.floor().as_ivec3();
        let mut mat = match self.at(c)? {
            (Chunk::Solid(_), ..) => return None,
            (Chunk::Liquid(m), ..) => *m,
            (Chunk::Empty, ..) => 0,
            (Chunk::Mixed(m), row, x) => {
                if (m.solid[row] >> x) & 1 != 0 {
                    return None;
                }
                if (m.liquid[row] >> x) & 1 != 0 { m.mats[x + 16 * row] } else { 0 }
            }
        };
        // of the world's own: the voxels of the block's column, each for
        // as much of the block as is in it (a block a voxel high too,
        // wherever it is not just one voxel: a tile one voxel thick,
        // in or out with its middle, was the last thing afloat on a
        // lake that never lay still)
        let mut own = 0.0;
        if self.own_liquid {
            let (lo, hi) = (p.y - 0.5 * tall, p.y + 0.5 * tall);
            for y in lo.floor() as i32..=(hi.ceil() as i32 - 1) {
                let part = hi.min(y as f32 + 1.0) - lo.max(y as f32);
                let m = match self.at(IVec3::new(c.x, y, c.z)) {
                    Some((Chunk::Liquid(m), ..)) => *m,
                    Some((Chunk::Mixed(m), row, x)) if (m.liquid[row] >> x) & 1 != 0 => m.mats[x + 16 * row],
                    _ => continue,
                };
                own += part / tall;
                if mat == 0 {
                    mat = m;
                }
            }
        }
        let Some(l) = &self.lying else { return (own > 0.0).then_some((own, mat, [0.0; 2], false)) };
        let (part, sheet, run) = l.at(c, p.y, own, tall);
        (part > 0.0).then(|| (part, if sheet { l.mat } else { mat }, run, sheet))
    }

    #[inline]
    fn at(&self, c: IVec3) -> Option<(&Chunk, usize, usize)> {
        let (kx, ky, kz) = (c.x >> 4, c.y >> 4, c.z >> 4);
        if kx < 0 || ky < 0 || kz < 0 || kx >= self.n[0] || ky >= self.n[1] || kz >= self.n[2] {
            return None;
        }
        let chunk = &*self.chunks[(kx + self.n[0] * (ky + self.n[1] * kz)) as usize];
        Some((chunk, ((c.y & 15) + 16 * (c.z & 15)) as usize, (c.x & 15) as usize))
    }

    #[inline]
    pub fn solid(&self, c: IVec3) -> bool {
        match self.at(c) {
            Some((Chunk::Solid(_), ..)) => true,
            Some((Chunk::Mixed(m), row, x)) => (m.solid[row] >> x) & 1 != 0,
            _ => false,
        }
    }

    /// Does the cell bear what comes to lie on it: is it solid, with
    /// something solid at three or more of its six faces? The ground
    /// does, and a trunk, and a heap; the bough of a standing tree - a
    /// line of bark one voxel through - does not, nor a stub of one.
    /// Rubble is borne only by what bears (`physics`): on such a bough
    /// a lump came to rest, kept from turning off it, and was written
    /// into the world up in the crown.
    ///
    /// (Kept a bit a voxel with each chunk. At a chunk's faces the
    /// voxels themselves are asked: counted from the chunk alone, with
    /// what is beyond its face taken for nothing, the voxels of a slope
    /// along the upright edges of every chunk bore nothing - grooves a
    /// voxel wide, sixteen apart, in which what slid down a slope
    /// caught.)
    #[inline]
    pub fn bears(&self, c: IVec3) -> bool {
        match self.at(c) {
            Some((Chunk::Solid(_), ..)) => true,
            Some((Chunk::Mixed(m), row, x)) => {
                if (m.solid[row] >> x) & 1 == 0 {
                    return false;
                }
                let inside = |v: i32| (1..15).contains(&(v & 15));
                if inside(c.x) && inside(c.y) && inside(c.z) {
                    return (m.bears[row] >> x) & 1 != 0;
                }
                [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z].iter().filter(|&&d| self.solid(c + d)).count() >= 3
            }
            _ => false,
        }
    }

    /// Is the cell in liquid - the world's own, or a sheet's that has
    /// been laid over the window?
    #[inline]
    pub fn liquid(&self, c: IVec3) -> bool {
        if self.lying.is_some() {
            return self.in_liquid(c).is_some();
        }
        match self.at(c) {
            Some((Chunk::Liquid(_), ..)) => true,
            Some((Chunk::Mixed(m), row, x)) => (m.liquid[row] >> x) & 1 != 0,
            _ => false,
        }
    }

    /// Material of a solid or liquid cell; 0 for an empty one.
    #[inline]
    pub fn material(&self, c: IVec3) -> u8 {
        if self.lying.is_some() && !self.solid(c) {
            return self.in_liquid(c).map_or(0, |l| l.0);
        }
        match self.at(c) {
            Some((Chunk::Solid(m), ..)) | Some((Chunk::Liquid(m), ..)) => *m,
            Some((Chunk::Mixed(m), row, x)) => m.mats[x + 16 * row],
            _ => 0,
        }
    }
}
