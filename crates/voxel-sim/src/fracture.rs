//! What is cut loose falls.
//!
//! A world's source says which of its voxels are the ground itself
//! (`VoxelSource::grounded`); everything else - a tree set on it, a wall
//! built on it, rubble that has come to rest - stands because it is
//! joined to the ground, through itself or through other such things.
//! After a change to the world this finds what no longer is
//! ([`cut_loose`]): the solid things beside the change that are not
//! ground and reach none, and the slight things (leaves, needles: what a
//! body passes through) that hang on them. What is done with them - they
//! break up and fall - is for whoever made the change.
//!
//! **Each thing by itself.** What is not ground is of one of three
//! kinds, and a thing is followed only through its own: one of the
//! world's prefabs as it was set there (a tree: its voxels are told from
//! its neighbour's by the model each is of, [`Reader::whose`]); what the
//! world's source set there that is no prefab's; and what has been put
//! there since (`Block::edited`: rubble come to rest, a felled tree
//! written where it lay, what was built). A tree does not stand by the
//! bough of its neighbour that touches one of its own, nor by the heap
//! against its trunk, and neither comes down for the other's being cut.
//! (Followed as one thing wherever voxels touched - until 2026-12-10 -
//! a tree cut through whose bough touched a standing neighbour's either
//! hung there, held by the neighbour's roots, or took the neighbour down
//! with it as rubble.)
//!
//! **The ground** does not stand for being ground: a lump of it that
//! craters have cut round is joined to nothing, and whatever stands on
//! it stands on nothing. That is looked for more coarsely
//! ([`islands`]), in cells of four voxels: what is ground, or has been
//! put there since, beside the change, and can be followed, cell to
//! cell, neither to ground that is deep nor further than a thing can be
//! that is to be broken up. The world's prefabs are no part of it: what
//! stood on a lump is looked for when the lump has gone.
//!
//! **What has been written** is remembered thing by thing ([`Settled`])
//! and asked again, wherever the world changes near it, whether it still
//! lies ([`rests`]): a piece that settled at a crater's rim and touches
//! the heap beside it is one thing with the heap to anyone following
//! voxels, and hung there with nothing under itself - one of some 750
//! pieces that thirty blasts in a row leave written, in a run in three.
//!
//! What this does not do: weigh anything. A thing stands if it is joined
//! to what stands - asked only, where a change took its bed from under
//! it, whether what bears it is under its middle. So an overhang of the
//! ground stays.

use crate::voxels::Phase;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use voxel_engine::edit::{Edited, Keyed};
use voxel_engine::source::{Prefab, VoxelSource};

type Cell = [i64; 3];

/// One of the world's prefabs as it stands somewhere: which, and the
/// corner it stands from (voxels).
pub type Owner = (u32, Cell);

/// A block of 4³ voxels as the world has it: a bit a voxel (x + 4y +
/// 16z).
#[derive(Clone, Copy)]
pub struct Block {
    /// What is anything at all.
    pub mask: u64,
    /// What is the ground itself.
    pub ground: u64,
    pub mats: [u8; 64],
    /// What stops a body, and what is liquid.
    pub solid: u64,
    pub liquid: u64,
    /// What has been changed since the world was made - put there, or
    /// taken away - as far as the reader knows ([`Reader::over`]).
    pub edited: u64,
}

impl Block {
    /// The solid voxels that are the ground or have been put there
    /// since: not the world's own prefabs.
    #[inline]
    pub fn free(&self) -> u64 {
        self.solid & (self.ground | self.edited)
    }

    /// The solid voxels the world's source set on the ground.
    #[inline]
    pub fn placed(&self) -> u64 {
        self.solid & !self.ground & !self.edited
    }
}

/// Which of the world's prefabs stand where, as far as has been asked.
struct Owners {
    /// Edge of the blocks prefabs are placed in, voxels (0: there are
    /// none).
    block: i64,
    prefabs: Vec<Arc<dyn Prefab>>,
    /// Whose each block is that has been asked about (none: no one's
    /// alone - the ground is in it, or two trees' boughs).
    blocks: HashMap<Cell, Option<Owner>, Keyed>,
    /// Every prefab met so far, in the order they were met, and the
    /// size of each (voxels).
    known: Vec<Owner>,
    sizes: HashMap<Owner, Cell, Keyed>,
    /// Blocks of 4³ of the prefabs' own models, as they are asked for.
    models: HashMap<(u32, Cell), (u64, [u8; 64]), Keyed>,
}

/// The world's voxels, asked a block of 4³ at a time and kept.
pub struct Reader<'a> {
    src: &'a dyn VoxelSource,
    /// The edits the world is read through, if it is known to be.
    edits: Option<&'a Edited>,
    phase: [Phase; 256],
    blocks: Vec<Block>,
    index: HashMap<Cell, usize, Keyed>,
    /// The block last asked about (most askings are of it again).
    last: (Cell, usize),
    own: Owners,
}

impl<'a> Reader<'a> {
    /// Of a world that is all its source's: nothing of it is known to
    /// have been put there since (`Block::edited` is nothing).
    pub fn new(src: &'a dyn VoxelSource, phase: &[Phase; 256]) -> Self {
        let block = src.instance_block();
        Self {
            src,
            edits: None,
            phase: *phase,
            blocks: Vec::new(),
            index: HashMap::default(),
            last: ([i64::MIN; 3], 0),
            own: Owners {
                block,
                prefabs: if block > 0 { src.prefabs() } else { Vec::new() },
                blocks: HashMap::default(),
                known: Vec::new(),
                sizes: HashMap::default(),
                models: HashMap::default(),
            },
        }
    }

    /// Of a world with edits laid over it: what has been changed is told
    /// from what the world's source set there.
    pub fn over(edits: &'a Edited, phase: &[Phase; 256]) -> Self {
        let mut r = Self::new(edits, phase);
        r.edits = Some(edits);
        r
    }

    /// Where the block `key` (a voxel's place / 4) is kept.
    fn find(&mut self, key: Cell) -> usize {
        if self.last.0 != key {
            let at = match self.index.get(&key) {
                Some(&at) => at,
                None => {
                    let o = key.map(|k| k * 4);
                    let (mut mats, mut under, mut normal) = ([0u8; 64], [0u8; 64], [0f32; 3]);
                    let mut mask = self.src.sample_block(o, 1, &mut mats, &mut normal);
                    // (what the source leaves out as not to be seen is
                    // there too)
                    let mut more = self.src.buried(o, 1, &mut under) & !mask;
                    mask |= more;
                    while more != 0 {
                        let bit = more.trailing_zeros() as usize;
                        more &= more - 1;
                        mats[bit] = under[bit];
                    }
                    let (mut solid, mut liquid) = (0u64, 0u64);
                    let mut left = mask;
                    while left != 0 {
                        let bit = left.trailing_zeros() as usize;
                        left &= left - 1;
                        match self.phase[mats[bit] as usize] {
                            Phase::Solid => solid |= 1 << bit,
                            Phase::Liquid => liquid |= 1 << bit,
                            Phase::Nothing => {}
                        }
                    }
                    let ground = if mask == 0 { 0 } else { self.src.grounded(o) & mask };
                    // (asked only where something is that is not the
                    // ground: of the ground it makes no difference)
                    let edited = match self.edits {
                        Some(e) if mask & !ground != 0 => e.read(|l| if l.any_in(o, 4) { l.changed(o) } else { 0 }),
                        _ => 0,
                    };
                    self.blocks.push(Block { mask, ground, mats, solid, liquid, edited });
                    self.index.insert(key, self.blocks.len() - 1);
                    self.blocks.len() - 1
                }
            };
            self.last = (key, at);
        }
        self.last.1
    }

    /// The material at `p` (nothing: 0), and whether it is ground.
    pub fn at(&mut self, p: Cell) -> (u8, bool) {
        let key = p.map(|v| v >> 2);
        let at = self.find(key);
        let b = &self.blocks[at];
        let bit = (p[0] - key[0] * 4) + 4 * (p[1] - key[1] * 4) + 16 * (p[2] - key[2] * 4);
        if (b.mask >> bit) & 1 == 0 {
            (0, false)
        } else {
            (b.mats[bit as usize], (b.ground >> bit) & 1 != 0)
        }
    }

    /// Has the voxel at `p` been changed since the world was made?
    #[inline]
    pub fn edited(&mut self, p: Cell) -> bool {
        let key = p.map(|v| v >> 2);
        let at = self.find(key);
        let bit = (p[0] - key[0] * 4) + 4 * (p[1] - key[1] * 4) + 16 * (p[2] - key[2] * 4);
        (self.blocks[at].edited >> bit) & 1 != 0
    }

    /// Is the voxel at `p` something that stops a body?
    #[inline]
    pub fn solid(&mut self, p: Cell) -> bool {
        let key = p.map(|v| v >> 2);
        let at = self.find(key);
        let bit = (p[0] - key[0] * 4) + 4 * (p[1] - key[1] * 4) + 16 * (p[2] - key[2] * 4);
        (self.blocks[at].solid >> bit) & 1 != 0
    }

    /// ... and liquid?
    #[inline]
    pub fn liquid(&mut self, p: Cell) -> bool {
        let key = p.map(|v| v >> 2);
        let at = self.find(key);
        let bit = (p[0] - key[0] * 4) + 4 * (p[1] - key[1] * 4) + 16 * (p[2] - key[2] * 4);
        (self.blocks[at].liquid >> bit) & 1 != 0
    }

    /// Does the voxel at `p` bear what comes to lie on it - is it solid,
    /// with something solid at three or more of its six faces? A bough
    /// of a standing tree, a line of bark one voxel through, has two:
    /// rubble does not lie on such (`voxels::Window::bears`, which this
    /// is the same as but at the edges of a chunk, where that takes what
    /// is beyond the edge for nothing).
    pub fn bears(&mut self, p: Cell) -> bool {
        if !self.solid(p) {
            return false;
        }
        let mut n = 0;
        for (a, d) in [(0, 1), (0, -1), (1, 1), (1, -1), (2, 1), (2, -1)] {
            let mut q = p;
            q[a] += d;
            n += self.solid(q) as u32;
        }
        n >= 3
    }

    /// The block `key` (a voxel's place / 4).
    pub fn block(&mut self, key: Cell) -> &Block {
        let at = self.find(key);
        &self.blocks[at]
    }

    /// The voxels `lo..=hi` have changed: what was kept of them is let
    /// go.
    pub fn forget(&mut self, lo: Cell, hi: Cell) {
        let (k0, k1) = (lo.map(|v| v >> 2), hi.map(|v| v >> 2));
        let boxed = (0..3).map(|a| (k1[a] - k0[a] + 1).max(0) as u128).product::<u128>();
        if boxed > self.index.len() as u128 {
            self.index.retain(|k, _| (0..3).any(|a| k[a] < k0[a] || k[a] > k1[a]));
        } else {
            for z in k0[2]..=k1[2] {
                for y in k0[1]..=k1[1] {
                    for x in k0[0]..=k1[0] {
                        self.index.remove(&[x, y, z]);
                    }
                }
            }
        }
        self.last = ([i64::MIN; 3], 0);
    }

    /// How many blocks have been asked of the source.
    pub fn read(&self) -> usize {
        self.blocks.len()
    }

    /// Whose alone the block of prefabs `p` is in is, as the world's
    /// source set it - before anything was changed there. (A block the
    /// ground is in, or two trees' boughs, is no one's alone.)
    fn owner_of_block(&mut self, p: Cell) -> Option<Owner> {
        let b = self.own.block;
        if b <= 0 {
            return None;
        }
        let o = p.map(|v| v.div_euclid(b) * b);
        if let Some(&got) = self.own.blocks.get(&o) {
            return got;
        }
        let inner: &dyn VoxelSource = match self.edits {
            Some(e) => &**e.inner(),
            None => self.src,
        };
        let got = inner.instance_at(o).map(|i| (i.prefab, [0, 1, 2].map(|a| o[a] - i.block[a] as i64 * b)));
        if let Some(owner) = got {
            if !self.own.sizes.contains_key(&owner) {
                let dims = self.own.prefabs.get(owner.0 as usize).map_or([0; 3], |m| m.dims().map(|d| d as i64 * b));
                self.own.sizes.insert(owner, dims);
                self.own.known.push(owner);
            }
        }
        self.own.blocks.insert(o, got);
        got
    }

    /// Has the model of `owner` the material `m` where the world's voxel
    /// `p` is?
    fn model_has(&mut self, owner: Owner, p: Cell, m: u8) -> bool {
        let Some(&dims) = self.own.sizes.get(&owner) else { return false };
        let l = [0, 1, 2].map(|a| p[a] - owner.1[a]);
        if (0..3).any(|a| l[a] < 0 || l[a] >= dims[a]) {
            return false;
        }
        let key = l.map(|v| v >> 2);
        let prefabs = &self.own.prefabs;
        let (mask, mats) = self.own.models.entry((owner.0, key)).or_insert_with(|| {
            let (mut mats, mut normal) = ([0u8; 64], [0f32; 3]);
            let mask = prefabs.get(owner.0 as usize).map_or(0, |model| model.sample_block(key.map(|v| v * 4), 1, &mut mats, &mut normal));
            (mask, mats)
        });
        let bit = ((l[0] & 3) + 4 * (l[1] & 3) + 16 * (l[2] & 3)) as usize;
        (*mask >> bit) & 1 != 0 && mats[bit] == m
    }

    /// Is the voxel at `p`, of material `m` and set there by the
    /// world's source, of the prefab `owner`? It is if the block is that
    /// prefab's alone; in a block that is no one's alone, if the
    /// prefab's model has that there.
    pub fn is_of(&mut self, owner: Owner, p: Cell, m: u8) -> bool {
        match self.owner_of_block(p) {
            Some(o) => o == owner,
            None => self.model_has(owner, p, m),
        }
    }

    /// Which of the world's prefabs the voxel at `p` (of material `m`,
    /// set there by the world's source) is of: the one whose block it is
    /// in or, in a block that is no one's alone, the first of those met
    /// so far whose model has that there. None: no prefab's that is
    /// known - yet, or at all (what stands askew to the blocks is never
    /// known).
    pub fn whose(&mut self, p: Cell, m: u8) -> Option<Owner> {
        if let Some(o) = self.owner_of_block(p) {
            return Some(o);
        }
        for i in 0..self.own.known.len() {
            let o = self.own.known[i];
            if self.model_has(o, p, m) {
                return Some(o);
            }
        }
        None
    }

    /// How many prefabs have been met so far.
    fn known(&self) -> usize {
        self.own.known.len()
    }
}

/// A thing that has come loose: its solid voxels and what they are of,
/// the slight voxels that hang on it, and the box of whatever liquid it
/// stood in (which has room to run into now).
pub struct Loose {
    /// (those that are the ground itself first: `ground` of them)
    pub solid: Vec<(Cell, u8)>,
    pub ground: usize,
    pub slight: Vec<Cell>,
    /// What the slight voxels are of (the first of them; 0: there are
    /// none).
    pub slight_of: u8,
    pub wet: Option<(Cell, Cell)>,
    /// The prefab it is what is left of, if it is of one.
    pub of: Option<Owner>,
    /// It was left hanging - a lump of the ground, what stood on it, a
    /// thing written that has lost what it lay on - and was not cut
    /// through: it drops where it is.
    pub hung: bool,
}

impl Loose {
    /// The box its voxels are in (none: it has none).
    pub fn bounds(&self) -> Option<(Cell, Cell)> {
        let mut all = self.solid.iter().map(|s| &s.0).chain(&self.slight);
        let first = *all.next()?;
        Some(all.fold((first, first), |(lo, hi), p| ([0, 1, 2].map(|a| lo[a].min(p[a])), [0, 1, 2].map(|a| hi[a].max(p[a])))))
    }
}

/// The voxels just outside a ball taken out of the world (middle `c`,
/// radius `r`, voxels): those within `thick` of it. A blast's rim, to
/// look along for what it cut loose - a ball of thirty metres has six
/// million voxels of rim and nine hundred million of box.
pub fn rim_of_ball(c: [f64; 3], r: f64, thick: f64) -> impl Iterator<Item = Cell> {
    let out = r + thick;
    let (lo, hi) = (c.map(|v| (v - out).floor() as i64 - 1), c.map(|v| (v + out).ceil() as i64 + 1));
    (lo[2]..=hi[2]).flat_map(move |z| (lo[1]..=hi[1]).map(move |y| (y, z))).flat_map(move |(y, z)| {
        let (dy, dz) = (y as f64 + 0.5 - c[1], z as f64 + 0.5 - c[2]);
        let rest = dy * dy + dz * dz;
        // (along x: from the outer ball's edge in to the inner's, on
        // either side - or straight across, where the inner is not met)
        let reach = (out * out - rest).max(-1.0);
        let inner = r * r - rest;
        let (a, b) = if reach < 0.0 {
            (0, -1)
        } else {
            ((c[0] - reach.sqrt()).floor() as i64 - 1, (c[0] + reach.sqrt()).ceil() as i64 + 1)
        };
        let gap = if inner > 0.0 {
            ((c[0] - inner.sqrt()).ceil() as i64 + 1, (c[0] + inner.sqrt()).floor() as i64 - 1)
        } else {
            (0, -1)
        };
        let spans = if gap.0 <= gap.1 { [(a, gap.0 - 1), (gap.1 + 1, b)] } else { [(a, b), (0, -1)] };
        spans.into_iter().flat_map(|(a, b)| a..=b).map(move |x| [x, y, z]).filter(move |p| {
            let d2: f64 = (0..3).map(|a| (p[a] as f64 + 0.5 - c[a]).powi(2)).sum();
            d2 > r * r && d2 <= out * out
        })
    })
}

/// The same rim in cells of four voxels (a voxel's place / 4): every
/// cell some voxel of which may be of it.
pub fn rim_cells_of_ball(c: [f64; 3], r: f64, thick: f64) -> Vec<Cell> {
    let out = r + thick;
    let (lo, hi) = (c.map(|v| ((v - out).floor() as i64 - 1) >> 2), c.map(|v| ((v + out).ceil() as i64 + 1) >> 2));
    let mut cells = Vec::new();
    for z in lo[2]..=hi[2] {
        for y in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                // (how near the ball's middle the cell comes, and how far
                // from it it reaches)
                let (mut near, mut far) = (0f64, 0f64);
                for (a, k) in [x, y, z].into_iter().enumerate() {
                    let (a0, a1) = (k as f64 * 4.0 - c[a], k as f64 * 4.0 + 4.0 - c[a]);
                    let n = if a0 > 0.0 { a0 } else if a1 < 0.0 { -a1 } else { 0.0 };
                    near += n * n;
                    far += a0.abs().max(a1.abs()).powi(2);
                }
                if near <= out * out && far > r * r {
                    cells.push([x, y, z]);
                }
            }
        }
    }
    cells
}

/// How far from the solid part of a thing its slight part is followed,
/// voxels: the reach of a bough's needles, not the next tree's.
const SLIGHT_REACH: i64 = 40;

/// What has come loose beside the voxels `lo..=hi` of the world `src`,
/// which have just been changed. `beside`: which voxels of that box (and
/// the one voxel around it) can be next to the change at all - all of
/// them, or, for a ball taken out of the world, its rim: only those are
/// looked at for things to follow. A thing of more than `most_solid`
/// voxels is taken to stand (it is ground in all but name, or too much
/// to break up); of each loose thing at most `most_slight` slight voxels
/// are followed.
pub fn loose(
    src: &dyn VoxelSource,
    phase: &[Phase; 256],
    lo: Cell,
    hi: Cell,
    beside: &dyn Fn(Cell) -> bool,
    most_solid: usize,
    most_slight: usize,
) -> Vec<Loose> {
    let mut seeds = (lo[2] - 1..=hi[2] + 1)
        .flat_map(|z| (lo[1] - 1..=hi[1] + 1).map(move |y| (y, z)))
        .flat_map(|(y, z)| (lo[0] - 1..=hi[0] + 1).map(move |x| [x, y, z]))
        .filter(|&p| beside(p));
    loose_from(src, phase, &mut seeds, most_solid, most_slight)
}

/// As [`loose`], looking at the voxels `seeds` for things to follow.
pub fn loose_from(
    src: &dyn VoxelSource,
    phase: &[Phase; 256],
    seeds: &mut dyn Iterator<Item = Cell>,
    most_solid: usize,
    most_slight: usize,
) -> Vec<Loose> {
    loose_in(&mut Reader::new(src, phase), seeds, None, most_solid, most_slight)
}

/// As [`loose_from`], of the world as `r` reads it (and keeps it: one
/// reader serves this and [`islands`] after it).
///
/// `gone`: was this voxel just taken out of the world? Said, a thing
/// that still reaches the ground is asked a second thing: if what it
/// lay on has been taken from under some of it, is what still bears it
/// under its middle - within a few voxels of it, or on more sides of it
/// than one? A trunk left lying out over a crater from its rim, a heap
/// with all but an edge of its bed gone, reach the ground and stand on
/// none of it: they are loose. (What reaches the ground on both sides of
/// its middle - a trunk across a crater - stands; so does what has lost
/// nothing: a leaning tree is not asked whether it ought to stand.)
pub fn loose_in(
    r: &mut Reader,
    seeds: &mut dyn Iterator<Item = Cell>,
    gone: Option<&dyn Fn(Cell) -> bool>,
    most_solid: usize,
    most_slight: usize,
) -> Vec<Loose> {
    loose_with(r, seeds, gone, most_solid, most_slight, None)
}

/// What a thing is of, for the following of it: see the head of this
/// file.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// The ground's own, and what has been put on it since (a lump of
    /// the ground, with the rubble that settled on it).
    Ground,
    /// What has been put there since the world was made.
    Edit,
    /// What the world's source set there: of this prefab or, none, of
    /// none that is known.
    Placed(Option<Owner>),
}

impl Kind {
    /// Is the voxel at `p` - of material `m`, not the ground - of this
    /// kind?
    fn has(self, r: &mut Reader, p: Cell, m: u8) -> bool {
        let edited = r.edited(p);
        match self {
            Kind::Ground | Kind::Edit => edited,
            Kind::Placed(_) if edited => false,
            Kind::Placed(Some(own)) => r.is_of(own, p, m),
            Kind::Placed(None) => r.whose(p, m).is_none(),
        }
    }
}

/// As [`loose_in`]. `adrift`: the slight voxels among the seeds that are
/// not the ground's are left here, to be asked about when the solid
/// things have been ([`adrift`]).
fn loose_with(
    r: &mut Reader,
    seeds: &mut dyn Iterator<Item = Cell>,
    gone: Option<&dyn Fn(Cell) -> bool>,
    most_solid: usize,
    most_slight: usize,
    mut adrift: Option<&mut Vec<Cell>>,
) -> Vec<Loose> {
    let phase = r.phase;
    // voxels of things found to stand, and of things found loose
    let mut held: HashSet<Cell, Keyed> = HashSet::default();
    let mut taken: HashSet<Cell, Keyed> = HashSet::default();
    let mut out = Vec::new();
    for p in seeds {
        if held.contains(&p) || taken.contains(&p) {
            continue;
        }
        let (m, ground) = r.at(p);
        if m == 0 || ground {
            continue;
        }
        match phase[m as usize] {
            Phase::Solid => {}
            Phase::Nothing => {
                if let Some(adrift) = adrift.as_mut() {
                    adrift.push(p);
                }
                continue;
            }
            Phase::Liquid => continue,
        }
        // A solid thing that is not ground: does it reach any? It is
        // followed through voxels of its own kind only. Of what kind a
        // voxel in a block of two trees' boughs is, is known only when
        // both trees have been met: if another prefab is met while this
        // one is followed without its own being known, it is begun
        // again, knowing that one.
        let mut kind = if r.edited(p) { Kind::Edit } else { Kind::Placed(r.whose(p, m)) };
        let mut again = 0;
        let (thing, seen, stands, wet) = 'follow: loop {
            let known = r.known();
            let mut seen: HashSet<Cell, Keyed> = HashSet::default();
            seen.insert(p);
            let mut thing = vec![(p, m)];
            let mut stands = false;
            // (it reaches the ground; something was taken from under it;
            // and where the ground, or what stands, is under it)
            let (mut reaches, mut lost) = (false, false);
            let mut borne: Vec<[i64; 2]> = Vec::new();
            let mut wet: Option<(Cell, Cell)> = None;
            let mut i = 0;
            'thing: while i < thing.len() {
                let (c, _) = thing[i];
                i += 1;
                let mut bears = false;
                for n in around(c) {
                    if seen.contains(&n) {
                        continue;
                    }
                    let (nm, ng) = r.at(n);
                    if nm != 0 && phase[nm as usize] == Phase::Liquid {
                        wet = Some(match wet {
                            Some((a, b)) => ([0, 1, 2].map(|k| a[k].min(n[k])), [0, 1, 2].map(|k| b[k].max(n[k]))),
                            None => (n, n),
                        });
                    }
                    if nm == 0 || phase[nm as usize] != Phase::Solid {
                        lost |= n == [c[0], c[1] - 1, c[2]] && gone.is_some_and(|gone| gone(n));
                        continue;
                    }
                    if ng {
                        if gone.is_none() {
                            stands = true;
                            break 'thing;
                        }
                        reaches = true;
                        bears |= n[1] < c[1];
                        continue;
                    }
                    if !kind.has(r, n, nm) {
                        // (another thing - unless it is a prefab met
                        // only now, and this is of it too)
                        if kind == Kind::Placed(None) && r.known() != known && again < 8 {
                            again += 1;
                            kind = Kind::Placed(r.whose(p, m));
                            continue 'follow;
                        }
                        continue;
                    }
                    if held.contains(&n) || thing.len() >= most_solid {
                        stands = true;
                        break 'thing;
                    }
                    seen.insert(n);
                    thing.push((n, nm));
                }
                if bears {
                    borne.push([c[0], c[2]]);
                }
            }
            if !stands && reaches {
                stands = !lost || {
                    let n = thing.len() as f64;
                    let mid = [0, 2].map(|a| thing.iter().map(|t| t.0[a] as f64).sum::<f64>() / n);
                    over(&borne, mid)
                };
            }
            break (thing, seen, stands, wet);
        };
        if stands {
            held.extend(seen);
            continue;
        }
        // ... and what hangs on it
        let mut seen = seen;
        let (slight, slight_of) = hung(r, &thing, &mut seen, most_slight, kind);
        taken.extend(thing.iter().map(|t| t.0));
        let of = match kind {
            Kind::Placed(own) => own,
            _ => None,
        };
        out.push(Loose { solid: thing, ground: 0, slight, slight_of, wet, of, hung: false });
    }
    out
}

/// Is the place `mid` (x and z, voxels) over the voxels `borne` (their x
/// and z): within four voxels of one of them, or with them on more sides
/// of it than one - no half of the way round it without one?
fn over(borne: &[[i64; 2]], mid: [f64; 2]) -> bool {
    let from: Vec<(f64, f64)> = borne.iter().map(|b| (b[0] as f64 - mid[0], b[1] as f64 - mid[1])).collect();
    if from.iter().any(|d| d.0 * d.0 + d.1 * d.1 <= 16.0) {
        return true;
    }
    if from.len() < 2 {
        return false;
    }
    let mut turns: Vec<f64> = from.iter().map(|d| d.1.atan2(d.0)).collect();
    turns.sort_by(|a, b| a.total_cmp(b));
    let mut widest = turns[0] + std::f64::consts::TAU - turns[turns.len() - 1];
    for k in 1..turns.len() {
        widest = widest.max(turns[k] - turns[k - 1]);
    }
    widest < 200f64.to_radians()
}

/// The slight voxels that hang on the solid ones `thing` (`seen`: those
/// not to be looked at again), at most `most` of them, and what the
/// first of them is of. Only what is of the thing's own `kind`: a tree's
/// needles are its own model's, and its neighbour's - whose crown
/// touches its own - are not taken with it; with a lump of the ground go
/// the ground's own (the grass on it) and what was put there since.
/// And of a prefab, only what is no lower than half a metre under the
/// lowest of the thing: with the top of a tree cut through half way up
/// went the needles of the stump it left, two and a half metres down -
/// out of the world, and on no body: the stump stood bare.
fn hung(r: &mut Reader, thing: &[(Cell, u8)], seen: &mut HashSet<Cell, Keyed>, most: usize, kind: Kind) -> (Vec<Cell>, u8) {
    let phase = r.phase;
    let Some(&(first, _)) = thing.first() else { return (Vec::new(), 0) };
    let (mut blo, mut bhi) = (first, first);
    for (c, _) in thing {
        blo = [0, 1, 2].map(|a| blo[a].min(c[a]));
        bhi = [0, 1, 2].map(|a| bhi[a].max(c[a]));
    }
    let floor = if matches!(kind, Kind::Placed(Some(_))) { blo[1] - 8 } else { i64::MIN };
    let mut slight: Vec<Cell> = Vec::new();
    let mut slight_of = 0u8;
    let mut i = 0;
    'hung: loop {
        // (from every solid voxel first, then from the slight ones found)
        let c = if i < thing.len() {
            thing[i].0
        } else if i - thing.len() < slight.len() {
            slight[i - thing.len()]
        } else {
            break;
        };
        i += 1;
        // (corner to corner too: a spray of needles joined to its bough
        // by a corner was left hanging in the air)
        for n in around(c) {
            if (0..3).any(|a| n[a] < blo[a] - SLIGHT_REACH || n[a] > bhi[a] + SLIGHT_REACH) || n[1] < floor || seen.contains(&n) {
                continue;
            }
            let (nm, ng) = r.at(n);
            if nm == 0 || phase[nm as usize] != Phase::Nothing {
                continue;
            }
            if if ng { kind != Kind::Ground } else { !kind.has(r, n, nm) } {
                continue;
            }
            seen.insert(n);
            slight.push(n);
            if slight_of == 0 {
                slight_of = nm;
            }
            if slight.len() >= most {
                break 'hung;
            }
        }
    }
    (slight, slight_of)
}

/// The slight things at the voxels `seeds` that hang on nothing: the
/// needles of a bough whose wood a ball took, of a crown whose trunk it
/// took - what nothing solid is left of to be found loose. Each is
/// followed through slight voxels of its own kind (at most `most` of
/// them: more is taken to hang on something); if none of them is next to
/// a solid voxel of that kind, it is adrift, and given as a thing with
/// nothing solid to it.
///
/// (They were left where they were: after one great blast in the forest,
/// tufts of needles stood in the air over the crater for good - seen
/// first on 2026-12-10, in the first pictures anyone took of it.)
pub fn adrift(r: &mut Reader, seeds: &[Cell], most: usize) -> Vec<Loose> {
    let phase = r.phase;
    // those found to hang on something, and those found adrift
    let mut kept: HashSet<Cell, Keyed> = HashSet::default();
    let mut out = Vec::new();
    for &p in seeds {
        if kept.contains(&p) {
            continue;
        }
        let (m, ground) = r.at(p);
        if m == 0 || ground || phase[m as usize] != Phase::Nothing {
            continue;
        }
        let kind = if r.edited(p) { Kind::Edit } else { Kind::Placed(r.whose(p, m)) };
        let mut seen: HashSet<Cell, Keyed> = HashSet::default();
        seen.insert(p);
        let mut tuft = vec![p];
        let mut hangs = false;
        let mut i = 0;
        'tuft: while i < tuft.len() {
            let c = tuft[i];
            i += 1;
            for n in around(c) {
                if seen.contains(&n) {
                    continue;
                }
                let (nm, ng) = r.at(n);
                if nm == 0 || ng || phase[nm as usize] == Phase::Liquid || !kind.has(r, n, nm) {
                    continue;
                }
                if phase[nm as usize] == Phase::Solid || kept.contains(&n) || tuft.len() >= most {
                    hangs = true;
                    break 'tuft;
                }
                seen.insert(n);
                tuft.push(n);
            }
        }
        kept.extend(seen);
        if !hangs {
            out.push(Loose { solid: Vec::new(), ground: 0, slight: tuft, slight_of: m, wet: None, of: None, hung: false });
        }
    }
    out
}

/// The 26 voxels around one.
fn around(c: Cell) -> impl Iterator<Item = Cell> {
    (0..27i64).filter(|&i| i != 13).map(move |i| [c[0] + i % 3 - 1, c[1] + (i / 3) % 3 - 1, c[2] + i / 9 - 1])
}

// ---------------------------------------------------------------------
// islands

/// How deep under a cell the ground has to be ground all through for
/// the cell to be taken to stand, cubes of sixteen voxels (four metres),
/// where whoever asks says nothing else: see [`Limits::deep`].
pub const DEEP: i64 = 4;

/// The 26 cells around one, the one under it first and those above it
/// last: what is followed is followed downward, where ground that is
/// deep is soonest met.
fn ways() -> &'static [[i64; 3]; 26] {
    static WAYS: std::sync::OnceLock<[[i64; 3]; 26]> = std::sync::OnceLock::new();
    WAYS.get_or_init(|| {
        let mut all: Vec<[i64; 3]> =
            (0..27i64).filter(|&i| i != 13).map(|i| [i % 3 - 1, (i / 3) % 3 - 1, i / 9 - 1]).collect();
        all.sort_by_key(|d| (d[1], d[0].abs() + d[2].abs()));
        all.try_into().unwrap()
    })
}

/// Of two blocks, the second `d` from the first (each of -1, 0, 1): is
/// any solid voxel of the one next to one of the other - face to face,
/// edge to edge or corner to corner, as voxels are joined?
fn joined(a: u64, b: u64, d: [i64; 3]) -> bool {
    // (for each way, and each voxel of a block: the voxels of the block
    // that way which are next to it)
    static NEXT: std::sync::OnceLock<Vec<[u64; 64]>> = std::sync::OnceLock::new();
    let next = NEXT.get_or_init(|| {
        let mut all = vec![[0u64; 64]; 27];
        for way in 0..27i64 {
            let d = [way % 3 - 1, (way / 3) % 3 - 1, way / 9 - 1];
            for v in 0..64i64 {
                let p = [v & 3, (v >> 2) & 3, v >> 4];
                for w in 0..64i64 {
                    let q = [(w & 3) + 4 * d[0], ((w >> 2) & 3) + 4 * d[1], (w >> 4) + 4 * d[2]];
                    if (0..3).all(|k| (p[k] - q[k]).abs() <= 1) {
                        all[way as usize][v as usize] |= 1 << w;
                    }
                }
            }
        }
        all
    });
    let table = &next[((d[0] + 1) + 3 * (d[1] + 1) + 9 * (d[2] + 1)) as usize];
    let mut left = a;
    while left != 0 {
        let v = left.trailing_zeros() as usize;
        left &= left - 1;
        if table[v] & b != 0 {
            return true;
        }
    }
    false
}

/// What a change to the world has left hanging, the ground itself
/// included: the solid things in or beside the cells `seeds` (blocks of
/// four voxels: a voxel's place / 4) that are joined to nothing that
/// stands. Each is followed from cell to cell - a cell is one thing, two
/// are joined where a solid voxel of the one is next to one of the
/// other - until it comes to ground that is deep (it stands), has been
/// followed through `most_cells` cells (it is taken to stand: too much
/// to break up), or there is no more of it: an island, whose solid
/// voxels are given with the slight ones that hang on them. What rests
/// on an island without being joined to it is looked for in its turn.
///
/// Of the ground, and of what has been put there since (`Block::free`):
/// what the world's source set on the ground - a tree - is no part of
/// an island and joins nothing to anything. (It was: the bough of a
/// tree standing on firm ground, touching a lump, held the lump up by
/// the tree's roots; and with a lump came every voxel that was in its
/// cells, the boughs of the trees beside it too.) What stood on an
/// island is to be looked for when the island has been taken out of
/// the world ([`cut_loose`]).
///
/// `deep`: is the cube of sixteen voxels at this place ground all
/// through, as far as the source can say without being asked for its
/// voxels? (None: the voxels are asked for.) Ground is deep where
/// `deep_cubes` such cubes under it are ground all through.
///
/// Coarse, and on the side of leaving things be: two things in one cell
/// are one thing though a voxel or two of air part them, so that what
/// has settled on the ground a voxel short of touching it is not found
/// to hang. What is found to hang, hangs: cells are joined wherever
/// voxels are.
pub fn islands(
    r: &mut Reader,
    seeds: &mut dyn Iterator<Item = Cell>,
    deep: Option<&dyn Fn(Cell) -> bool>,
    deep_cubes: i64,
    most_cells: usize,
    most_slight: usize,
) -> Vec<Loose> {
    // cells of things found to stand, and of things found to hang
    let mut held: HashSet<Cell, Keyed> = HashSet::default();
    let mut taken: HashSet<Cell, Keyed> = HashSet::default();
    let mut deeps: HashMap<Cell, bool, Keyed> = HashMap::default();
    let mut stands = |r: &mut Reader, c: Cell| -> bool {
        let b = r.block(c);
        if b.ground != u64::MAX || b.solid != u64::MAX {
            return false;
        }
        match deep {
            // (the cubes under the one it is in, as far down)
            Some(deep) => (1..=deep_cubes).all(|k| {
                let cube = [c[0] >> 2, (c[1] >> 2) - k, c[2] >> 2];
                *deeps.entry(cube).or_insert_with(|| deep(cube.map(|v| v * 16)))
            }),
            None => (1..deep_cubes * 4).all(|k| {
                let b = r.block([c[0], c[1] - k, c[2]]);
                b.ground == u64::MAX && b.solid == u64::MAX
            }),
        }
    };
    let mut out: Vec<Loose> = Vec::new();
    let mut seeds: Vec<Cell> = seeds.collect();
    // (what rested on what was found to hang: three times over at most)
    for _ in 0..3 {
        let mut next: Vec<Cell> = Vec::new();
        for &seed in &seeds {
            if held.contains(&seed) || taken.contains(&seed) {
                continue;
            }
            let solid = r.block(seed).free();
            if solid == 0 {
                continue;
            }
            let mut seen: HashSet<Cell, Keyed> = HashSet::default();
            seen.insert(seed);
            let mut hangs = !stands(r, seed);
            // (the cells it has been followed to, their solid voxels,
            // and which way is next to be looked from each)
            let mut stack: Vec<(Cell, u64, usize)> = vec![(seed, solid, 0)];
            while hangs {
                let Some(&(c, mine, way)) = stack.last() else { break };
                let Some(&d) = ways().get(way) else {
                    stack.pop();
                    continue;
                };
                stack.last_mut().unwrap().2 += 1;
                let n = [c[0] + d[0], c[1] + d[1], c[2] + d[2]];
                if seen.contains(&n) || taken.contains(&n) {
                    continue;
                }
                let theirs = r.block(n).free();
                if theirs == 0 || !joined(mine, theirs, d) {
                    continue;
                }
                if held.contains(&n) || seen.len() >= most_cells || stands(r, n) {
                    hangs = false;
                    break;
                }
                seen.insert(n);
                stack.push((n, theirs, 0));
            }
            if !hangs {
                held.extend(seen);
                continue;
            }
            // an island: its voxels - the ground's own first - and what
            // hangs on them; the liquid it stood in or by
            let mut cells: Vec<Cell> = seen.into_iter().collect();
            cells.sort_unstable();
            let (mut ground, mut others) = (Vec::new(), Vec::new());
            let mut wet: Option<(Cell, Cell)> = None;
            for &c in &cells {
                let b = *r.block(c);
                let mut left = b.free();
                while left != 0 {
                    let bit = left.trailing_zeros() as i64;
                    left &= left - 1;
                    let p = [c[0] * 4 + (bit & 3), c[1] * 4 + ((bit >> 2) & 3), c[2] * 4 + (bit >> 4)];
                    if (b.ground >> bit) & 1 != 0 { &mut ground } else { &mut others }.push((p, b.mats[bit as usize]));
                }
                for d in std::iter::once(&[0, 0, 0]).chain(ways()) {
                    let n = [c[0] + d[0], c[1] + d[1], c[2] + d[2]];
                    if r.block(n).liquid != 0 {
                        let (a, b) = (n.map(|v| v * 4), n.map(|v| v * 4 + 3));
                        wet = Some(match wet {
                            Some((lo, hi)) => ([0, 1, 2].map(|k| lo[k].min(a[k])), [0, 1, 2].map(|k| hi[k].max(b[k]))),
                            None => (a, b),
                        });
                    }
                }
            }
            let grounds = ground.len();
            ground.extend(others);
            let mut seen: HashSet<Cell, Keyed> = ground.iter().map(|v| v.0).collect();
            let (slight, slight_of) = hung(r, &ground, &mut seen, most_slight, Kind::Ground);
            for &c in &cells {
                next.extend(ways().iter().map(|d| [c[0] + d[0], c[1] + d[1], c[2] + d[2]]));
            }
            taken.extend(cells);
            out.push(Loose { solid: ground, ground: grounds, slight, slight_of, wet, of: None, hung: true });
        }
        if next.is_empty() {
            break;
        }
        seeds = next;
    }
    out
}

/// What a ball taken out of the world (middle `c`, radius `radius`,
/// voxels) has left with nothing under it, of the ground and of what was
/// put on it: the roof of the hollow. In cells of four voxels, from the
/// ball's middle up: a cell stands if the cell under it does, or one of
/// the eight round that - what leans out no further than it rises, as a
/// bank of earth stands - and what does not stand comes down. (A cell
/// with fewer than eight voxels to it props nothing: the hollow's own
/// round wall is a voxel or two of every cell it passes through, and
/// propped a roof all the way in from each.) So the lip a blast in a
/// hillside undercuts breaks back to a bank, and the arch of turf left
/// between two craters, joined to firm ground at both its ends, falls.
///
/// ([`islands`] asks only whether a thing is joined to ground that
/// stands, and such a roof is. Twelve blasts along the benchmark's
/// hillside left a strip of it a metre thick and fifteen long spanning
/// the craters, grass, trees and all - seen 2026-12-10, and in the
/// picture this work began from. What this does not ask: how strong
/// anything is. A roof of rock comes down like one of turf.)
///
/// One thing, its voxels the ground's own first; none if nothing is
/// unpropped, or more than `most_cells` cells are (it is taken to
/// stand: too much to break up).
pub fn unpropped(r: &mut Reader, c: [f64; 3], radius: f64, most_cells: usize, most_slight: usize) -> Option<Loose> {
    // (the cells about the ball, two further out than it reaches: those
    // at the edge of that stand if there is anything to them - they are
    // the ground beyond the blast)
    let reach = (radius / 4.0).ceil() as i64 + 2;
    let mid = [c[0], c[1], c[2]].map(|v| (v / 4.0).floor() as i64);
    let wide = (2 * reach + 1) as usize;
    let at = |x: i64, z: i64| (x + reach) as usize + wide * (z + reach) as usize;
    // (is there anything to a cell: asked of the source a cube of
    // sixteen voxels at a time first - most of what is asked about is
    // the hollow itself, and the air over the ground - and of the
    // voxels only where such a cube is neither all nor nothing)
    let mut cubes: HashMap<Cell, Option<u32>, Keyed> = HashMap::default();
    // (how many voxels there are to it: 64 stands for all)
    let mut solid = |r: &mut Reader, x: i64, y: i64, z: i64| -> u32 {
        let cell = [mid[0] + x, mid[1] + y, mid[2] + z];
        let cube = cell.map(|v| v >> 2);
        let all = *cubes.entry(cube).or_insert_with(|| match r.src.classify(cube.map(|v| v * 16), 16) {
            voxel_engine::source::RegionClass::Empty => Some(0),
            voxel_engine::source::RegionClass::Solid(m) => (r.phase[m as usize] == Phase::Solid).then_some(64),
            voxel_engine::source::RegionClass::Mixed => None,
        });
        all.unwrap_or_else(|| r.block(cell).free().count_ones())
    };
    const PROPS: u32 = 8;
    // the layer under the ball's middle stands, where there is any of it
    let mut under = vec![false; wide * wide];
    for z in -reach..=reach {
        for x in -reach..=reach {
            under[at(x, z)] = solid(r, x, -1, z) >= PROPS;
        }
    }
    let mut fell: Vec<Cell> = Vec::new();
    let top = reach + 6;
    // (a column is asked about no further up than its first cell with
    // nothing to it where nothing has been taken away either - not this
    // hollow, nor an older one: over that is the air as the world was
    // made, and the crowns of trees - most of what there is to read
    // over a forest floor, and none of it a roof. With all of it asked
    // about, this was 130 ms of a great blast's search, and 150,000
    // blocks read.)
    let mut open = vec![false; wide * wide];
    for y in 0..=top {
        let mut here = vec![false; wide * wide];
        let mut any = false;
        for z in -reach..=reach {
            for x in -reach..=reach {
                if open[at(x, z)] {
                    continue;
                }
                // (all of the cell in the ball: the hollow; none of it
                // in the ball, and nothing to it: the air over the
                // ground)
                let (mut near, mut far) = (0f64, 0f64);
                for (d, (m, c)) in [x, y, z].iter().zip(mid.iter().zip(&c)) {
                    let lo = (m + d) as f64 * 4.0 - c;
                    far += lo.abs().max((lo + 4.0).abs()).powi(2);
                    near += if lo > 0.0 { lo * lo } else if lo + 4.0 < 0.0 { (lo + 4.0).powi(2) } else { 0.0 };
                }
                if far <= radius * radius {
                    continue;
                }
                let voxels = solid(r, x, y, z);
                if voxels == 0 {
                    let o = [mid[0] + x, mid[1] + y, mid[2] + z].map(|v| v * 4);
                    open[at(x, z)] = near > radius * radius && !r.edits.is_some_and(|e| e.read(|l| l.any_in(o, 4)));
                    continue;
                }
                any = true;
                let edge = x.abs() == reach || z.abs() == reach;
                let propped = edge
                    || (-1..=1i64).any(|dz| (-1..=1i64).any(|dx| (x + dx).abs() <= reach && (z + dz).abs() <= reach && under[at(x + dx, z + dz)]));
                if propped {
                    here[at(x, z)] = voxels >= PROPS;
                } else {
                    fell.push([mid[0] + x, mid[1] + y, mid[2] + z]);
                }
            }
        }
        // (over the ball and over the ground: nothing more)
        if !any && y > reach {
            break;
        }
        under = here;
    }
    if fell.is_empty() || fell.len() > most_cells {
        return None;
    }
    let (mut ground, mut others) = (Vec::new(), Vec::new());
    for &cell in &fell {
        let b = *r.block(cell);
        let mut left = b.free();
        while left != 0 {
            let bit = left.trailing_zeros() as i64;
            left &= left - 1;
            let p = [cell[0] * 4 + (bit & 3), cell[1] * 4 + ((bit >> 2) & 3), cell[2] * 4 + (bit >> 4)];
            if (b.ground >> bit) & 1 != 0 { &mut ground } else { &mut others }.push((p, b.mats[bit as usize]));
        }
    }
    let grounds = ground.len();
    ground.extend(others);
    let mut seen: HashSet<Cell, Keyed> = ground.iter().map(|v| v.0).collect();
    let (slight, slight_of) = hung(r, &ground, &mut seen, most_slight, Kind::Ground);
    Some(Loose { solid: ground, ground: grounds, slight, slight_of, wet: None, of: None, hung: true })
}

// ---------------------------------------------------------------------
// what has been written

/// How far under a thing the world is looked into for what bears it,
/// voxels: under any of its undersides, straight down or a voxel aside.
pub const UNDER_NEAR: i64 = 2;

/// The voxel under one, and the eight round that.
pub const UNDER: [(i64, i64); 9] = [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)];

/// How a thing that was written into the world lies there now.
pub struct Rest {
    /// What is left of it: its voxels that are still solid, and not the
    /// ground.
    pub left: Vec<(Cell, u8)>,
    /// Something is under it: the world bears it under one of its
    /// undersides - and, of a long thing, under its middle - or liquid
    /// does.
    pub held: bool,
}

/// Of a thing written into the world - `voxels`: its solid voxels as
/// they were written - what is left there now, and whether that lies on
/// anything: something of the world that bears ([`Reader::bears`])
/// within two voxels under one of its undersides, as they now are (a
/// thing a crater took half of has new ones), or liquid right under
/// one. `long`: a thing that reaches far from its middle - a trunk - is
/// held only if what bears it is under its middle too: within four
/// voxels of it, or on more sides of it than one. A piece is all
/// middle.
pub fn rests(r: &mut Reader, voxels: &[Cell], long: bool) -> Rest {
    let phase = r.phase;
    let mut left: Vec<(Cell, u8)> = Vec::new();
    for &p in voxels {
        let (m, ground) = r.at(p);
        if m != 0 && !ground && phase[m as usize] == Phase::Solid {
            left.push((p, m));
        }
    }
    if left.is_empty() {
        return Rest { left, held: true };
    }
    let own: HashSet<Cell, Keyed> = left.iter().map(|v| v.0).collect();
    let mut borne: Vec<[i64; 2]> = Vec::new();
    for &(p, _) in &left {
        if own.contains(&[p[0], p[1] - 1, p[2]]) {
            continue;
        }
        if r.liquid([p[0], p[1] - 1, p[2]]) {
            return Rest { left, held: true };
        }
        'under: for k in 1..=UNDER_NEAR {
            for (dx, dz) in UNDER {
                let q = [p[0] + dx, p[1] - k, p[2] + dz];
                if !own.contains(&q) && r.bears(q) {
                    borne.push([p[0], p[2]]);
                    break 'under;
                }
            }
        }
    }
    let held = !borne.is_empty() && (!long || {
        let n = left.len() as f64;
        let mid = [0, 2].map(|a| left.iter().map(|t| t.0[a] as f64).sum::<f64>() / n);
        over(&borne, mid)
    });
    Rest { left, held }
}

/// The things that have been written into the world - rubble come to
/// rest, trees lying where they fell - each by itself: its solid voxels
/// as they were written. To the world they are voxels like any others,
/// and a lump that touches the heap beside it is one thing with the
/// heap; remembered so, each can be asked again whether it still lies
/// on anything ([`rests`]) when the world changes near it, and be let
/// fall again if it does not ([`cut_loose`]).
///
/// (And one search at a time: see [`cut_loose`].)
#[derive(Default)]
pub struct Settled {
    things: Mutex<Things>,
    search: Mutex<()>,
}

/// Edge of the cells the things are found by, voxels (four metres).
const FIND: i64 = 64;
/// The most things remembered: past that the longest written are
/// forgotten (they are the world's like anything built there, and stand
/// or fall as that does).
const REMEMBERED: usize = 32_768;

#[derive(Default)]
struct Things {
    all: HashMap<u32, Thing, Keyed>,
    /// (which are in each cell of `FIND` voxels)
    at: HashMap<Cell, Vec<u32>, Keyed>,
    next: u32,
    oldest: u32,
}

struct Thing {
    voxels: Arc<[Cell]>,
    lo: Cell,
    hi: Cell,
    whole: bool,
    afloat: bool,
}

impl Things {
    fn cells(lo: Cell, hi: Cell) -> impl Iterator<Item = Cell> {
        let (a, b) = (lo.map(|v| v.div_euclid(FIND)), hi.map(|v| v.div_euclid(FIND)));
        (a[2]..=b[2]).flat_map(move |z| (a[1]..=b[1]).flat_map(move |y| (a[0]..=b[0]).map(move |x| [x, y, z])))
    }

    fn remove(&mut self, id: u32) {
        let Some(thing) = self.all.remove(&id) else { return };
        for c in Self::cells(thing.lo, thing.hi) {
            if let Some(list) = self.at.get_mut(&c) {
                list.retain(|&i| i != id);
                if list.is_empty() {
                    self.at.remove(&c);
                }
            }
        }
    }
}

impl Settled {
    /// A thing has been written: its solid voxels; whether it came down
    /// whole (a tree: a long thing), and whether it was liquid that
    /// bore it.
    pub fn add(&self, voxels: Vec<Cell>, whole: bool, afloat: bool) {
        let Some(&first) = voxels.first() else { return };
        let (lo, hi) = voxels.iter().fold((first, first), |(lo, hi), p| ([0, 1, 2].map(|a| lo[a].min(p[a])), [0, 1, 2].map(|a| hi[a].max(p[a]))));
        let mut things = self.things.lock().unwrap();
        let id = things.next;
        things.next += 1;
        for c in Things::cells(lo, hi) {
            things.at.entry(c).or_default().push(id);
        }
        things.all.insert(id, Thing { voxels: voxels.into(), lo, hi, whole, afloat });
        while things.all.len() > REMEMBERED && things.oldest < things.next {
            let old = things.oldest;
            things.oldest += 1;
            things.remove(old);
        }
    }

    /// How many are remembered.
    pub fn len(&self) -> usize {
        self.things.lock().unwrap().all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Those any of whose voxels may be in one of the boxes (voxels,
    /// both corners included): which, its voxels, and whether it came
    /// down whole.
    fn near(&self, boxes: &[(Cell, Cell)]) -> Vec<(u32, Arc<[Cell]>, bool)> {
        let things = self.things.lock().unwrap();
        let mut ids: Vec<u32> = Vec::new();
        for &(lo, hi) in boxes {
            for c in Things::cells(lo, hi) {
                if let Some(list) = things.at.get(&c) {
                    ids.extend(list.iter().filter(|i| {
                        let t = &things.all[i];
                        (0..3).all(|a| t.lo[a] <= hi[a] && t.hi[a] >= lo[a])
                    }));
                }
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter().map(|i| (i, things.all[&i].voxels.clone(), things.all[&i].whole)).collect()
    }

    fn remove(&self, id: u32) {
        self.things.lock().unwrap().remove(id);
    }

    /// Every thing remembered: its voxels, and whether it came down
    /// whole.
    pub fn all(&self) -> Vec<(Arc<[Cell]>, bool)> {
        let things = self.things.lock().unwrap();
        let mut ids: Vec<&u32> = things.all.keys().collect();
        ids.sort_unstable();
        ids.into_iter().map(|i| (things.all[i].voxels.clone(), things.all[i].whole)).collect()
    }

    /// The boxes of those that liquid bore when they were written, and
    /// that `still` (asked of a few of the voxels of each) says it bears
    /// no longer: they are to be asked how they lie ([`cut_loose`], of
    /// each box). Each is given once.
    pub fn stranded(&self, mut still: impl FnMut(&[Cell]) -> bool) -> Vec<(Cell, Cell)> {
        let mut things = self.things.lock().unwrap();
        let mut out = Vec::new();
        for thing in things.all.values_mut().filter(|t| t.afloat) {
            // (a few of its voxels, spread through it)
            let every = (thing.voxels.len() / 12).max(1);
            let some: Vec<Cell> = thing.voxels.iter().step_by(every).copied().collect();
            if !still(&some) {
                thing.afloat = false;
                out.push((thing.lo, thing.hi));
            }
        }
        out
    }

    /// Of the things remembered, how many hang as the world now is:
    /// something is left of what was written, and it does not rest on
    /// anything ([`rests`]) - of pieces, and of things that came down
    /// whole.
    pub fn hanging(&self, edits: &Edited, phase: &[Phase; 256]) -> [u32; 2] {
        let mut r = Reader::over(edits, phase);
        let mut hang = [0u32; 2];
        for (voxels, whole) in self.all() {
            hang[whole as usize] += !rests(&mut r, &voxels, whole).held as u32;
        }
        hang
    }

    /// ... and of each that hangs, what and where: for whoever would
    /// look at it.
    pub fn hangers(&self, edits: &Edited, phase: &[Phase; 256]) -> Vec<String> {
        let mut r = Reader::over(edits, phase);
        let v = crate::VOXEL_M as f64;
        let mut out = Vec::new();
        for (voxels, whole) in self.all() {
            let rest = rests(&mut r, &voxels, whole);
            if rest.held {
                continue;
            }
            let first = rest.left[0].0;
            let (lo, hi) = rest.left.iter().fold((first, first), |(lo, hi), p| ([0, 1, 2].map(|a| lo[a].min(p.0[a])), [0, 1, 2].map(|a| hi[a].max(p.0[a]))));
            // (how far under its lowest voxels the world is)
            let low: Vec<Cell> = rest.left.iter().map(|p| p.0).filter(|p| p[1] == lo[1]).take(4).collect();
            let under: Vec<i64> = low.iter().map(|p| (1..40).find(|k| r.solid([p[0], p[1] - k, p[2]])).unwrap_or(99)).collect();
            out.push(format!(
                "{} of {} voxels written, {} left, between {:.2},{:.2},{:.2} and {:.2},{:.2},{:.2} m; under its lowest voxels the world is {:?} voxels down",
                if whole { "a tree" } else { "a piece" },
                voxels.len(),
                rest.left.len(),
                lo[0] as f64 * v,
                lo[1] as f64 * v,
                lo[2] as f64 * v,
                (hi[0] + 1) as f64 * v,
                (hi[1] + 1) as f64 * v,
                (hi[2] + 1) as f64 * v,
                under
            ));
        }
        out
    }
}

// ---------------------------------------------------------------------
// a change, and all that it cut loose

/// How far the things a change cut loose are followed.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// A thing is followed as far as this many solid voxels (a larger
    /// one is taken to stand) and this many slight ones.
    pub solid: usize,
    pub slight: usize,
    /// A lump of the ground is followed as far as this many cells of
    /// four voxels: a larger one is taken to stand.
    pub cells: usize,
    /// Ground is deep - what is joined to it stands - where this many
    /// cubes of sixteen voxels under it are ground all through that no
    /// change has touched. Deeper than any crater dug so far is across:
    /// the top a crater leaves of a pillar between others it has
    /// undercut has that much of itself under some part of it, and
    /// stood for it. (`DEEP`, four metres, where nothing so great is
    /// dug.)
    pub deep: i64,
}

/// What a change to the world cut loose ([`cut_loose`]).
pub struct Cut {
    /// Each thing: taken out of the world already.
    pub things: Vec<Loose>,
    /// The box of all the voxels taken out of the world for them (none:
    /// nothing was loose).
    pub touched: Option<(Cell, Cell)>,
    /// What it cost, for whoever would know: milliseconds looking for
    /// what came loose, for what was left hanging, for what stood on
    /// that, for what was written and lies no longer and what is
    /// adrift; and the blocks of the world read.
    pub ms: [f32; 4],
    pub read: usize,
}

/// Is the cube of sixteen voxels at `o` ground all through, and no
/// change in it - as far as can be said without asking for its voxels:
/// a cube no change has touched, under the ground all through, as the
/// cube over it is (so that no voxel of it is at the surface)?
fn deep_ground(edits: &Edited, o: Cell) -> bool {
    if edits.read(|l| l.any_in(o, 16)) {
        return false;
    }
    let inner = edits.inner();
    let mut mats = [0u8; 64];
    inner.buried(o, 4, &mut mats) == u64::MAX && inner.buried([o[0], o[1] + 16, o[2]], 4, &mut mats) == u64::MAX
}

/// Take `things` out of the world; `touched` grows by the box of each.
fn take(edits: &Edited, r: &mut Reader, things: &[Loose], touched: &mut Option<(Cell, Cell)>) {
    if things.is_empty() {
        return;
    }
    edits.edit(|layer| {
        for thing in things {
            for p in thing.solid.iter().map(|s| &s.0).chain(&thing.slight) {
                layer.set(*p, 0);
            }
        }
    });
    // (forgotten thing by thing: the box of all of them together is
    // the whole rim of a crater, to be read again for the next search)
    for thing in things {
        let Some((lo, hi)) = thing.bounds() else { continue };
        r.forget(lo, hi);
        *touched = Some(match *touched {
            Some((a, b)) => ([0, 1, 2].map(|k| a[k].min(lo[k])), [0, 1, 2].map(|k| b[k].max(hi[k]))),
            None => (lo, hi),
        });
    }
}

/// All that a change to the world `edits` has cut loose, found and
/// taken out of it: after a ball taken out (`ball`: its middle and
/// radius, voxels), or wherever something may have lost what it lay on
/// (`about`: such a box of voxels - liquid that bore a thing has run
/// off).
///
/// In turn: what at the ball's rim is not the ground and no longer
/// reaches any, or has lost its bed from under its middle
/// ([`loose_in`]); what that, or the ball, has left hanging that is the
/// ground or was put on it ([`islands`]); what stood on such a lump -
/// each tree by itself, to come down whole; what was written into the
/// world there before and lies on nothing now (`settled`: [`rests`]),
/// and what lay on that, as long as any is found; and the slight things
/// left with nothing to hang on ([`adrift`]).
///
/// **One search at a time** (where `settled` is given: it keeps the
/// turn). Two digs side by side each read the world before the other
/// had taken anything out of it, each found the tree between them
/// loose, and each sent it to come down: two bodies of one tree. A
/// ball is taken out of the world at once, whoever is searching - a
/// crater shows as soon as it did - and the search for what it cut
/// loose waits its turn, and reads the world as the searches before it
/// left it.
pub fn cut_loose(
    edits: &Edited,
    phase: &[Phase; 256],
    settled: Option<&Settled>,
    ball: Option<([f64; 3], f64)>,
    about: Option<(Cell, Cell)>,
    limits: &Limits,
) -> Cut {
    let _turn = settled.map(|s| s.search.lock().unwrap_or_else(|e| e.into_inner()));
    let mut r = Reader::over(edits, phase);
    let mut things: Vec<Loose> = Vec::new();
    let mut touched: Option<(Cell, Cell)> = None;
    let mut slight: Vec<Cell> = Vec::new();
    let t0 = std::time::Instant::now();
    let (mut t1, mut t2, mut t3) = (t0, t0, t0);
    if let Some((c, radius)) = ball {
        // (what the ball took: asked, of what still reaches the ground,
        // whether it has anything left under its middle)
        let gone = |p: Cell| (0..3).map(|a| (p[a] as f64 + 0.5 - c[a]).powi(2)).sum::<f64>() <= radius * radius;
        let loose = loose_with(&mut r, &mut rim_of_ball(c, radius, 2.0), Some(&gone), limits.solid, limits.slight, Some(&mut slight));
        take(edits, &mut r, &loose, &mut touched);
        t1 = std::time::Instant::now();
        // ... then what that, or the ball, has left hanging: looked for
        // from the cells of the ball's rim, and from those beside what
        // has just been taken out.
        let mut seeds = rim_cells_of_ball(c, radius, 2.0);
        {
            let mut by: HashSet<Cell, Keyed> = HashSet::default();
            for (p, _) in loose.iter().flat_map(|t| &t.solid) {
                let k = p.map(|v| v >> 2);
                if by.insert(k) {
                    for (a, d) in [(0, 1), (0, -1), (1, 1), (1, -1), (2, 1), (2, -1)] {
                        let mut n = k;
                        n[a] += d;
                        by.insert(n);
                    }
                }
            }
            seeds.extend(by);
        }
        things.extend(loose);
        // (the roof of the hollow first: what is left of it when that
        // has come down may be joined to nothing)
        let mut hanging: Vec<Loose> = unpropped(&mut r, c, radius, limits.cells, limits.slight).into_iter().collect();
        take(edits, &mut r, &hanging, &mut touched);
        let deep = |o: Cell| deep_ground(edits, o);
        let lumps = islands(&mut r, &mut seeds.into_iter(), Some(&deep), limits.deep, limits.cells, limits.slight);
        take(edits, &mut r, &lumps, &mut touched);
        hanging.extend(lumps);
        t2 = std::time::Instant::now();
        // ... and what stood on those lumps: whatever the world's
        // source set on the ground in or beside the cells they were in
        // is asked, each thing by itself, whether it still reaches any.
        if !hanging.is_empty() {
            let mut cells: HashSet<Cell, Keyed> = HashSet::default();
            for (p, _) in hanging.iter().flat_map(|t| &t.solid) {
                cells.insert(p.map(|v| v >> 2));
            }
            let mut beside: HashSet<Cell, Keyed> = HashSet::default();
            for c in &cells {
                beside.insert(*c);
                beside.extend(ways().iter().map(|d| [c[0] + d[0], c[1] + d[1], c[2] + d[2]]));
            }
            let mut stood: Vec<Cell> = Vec::new();
            for c in beside {
                let mut placed = r.block(c).placed();
                while placed != 0 {
                    let bit = placed.trailing_zeros() as i64;
                    placed &= placed - 1;
                    stood.push([c[0] * 4 + (bit & 3), c[1] * 4 + ((bit >> 2) & 3), c[2] * 4 + (bit >> 4)]);
                }
            }
            stood.sort_unstable();
            let gone = |p: Cell| cells.contains(&p.map(|v| v >> 2));
            let mut fell = loose_with(&mut r, &mut stood.into_iter(), Some(&gone), limits.solid, limits.slight, None);
            take(edits, &mut r, &fell, &mut touched);
            for thing in &mut fell {
                thing.hung = true;
            }
            things.extend(hanging);
            things.extend(fell);
        }
        t3 = std::time::Instant::now();
    }
    // What was written here before: does each thing still lie? Asked of
    // those in or beside the change and whatever has just been taken
    // out, and then of those beside what that brought down.
    if let Some(settled) = settled {
        let wide = |(lo, hi): (Cell, Cell)| (lo.map(|v| v - 3), hi.map(|v| v + 3));
        let mut boxes: Vec<(Cell, Cell)> = Vec::new();
        if let Some((c, radius)) = ball {
            boxes.push(wide((c.map(|v| (v - radius).floor() as i64), c.map(|v| (v + radius).ceil() as i64))));
        }
        boxes.extend(about.map(wide));
        boxes.extend(things.iter().filter(|t| !t.solid.is_empty()).filter_map(|t| t.bounds()).map(wide));
        for _ in 0..8 {
            let mut fell: Vec<Loose> = Vec::new();
            for (id, voxels, whole) in settled.near(&boxes) {
                let rest = rests(&mut r, &voxels, whole);
                if rest.left.is_empty() {
                    settled.remove(id);
                } else if !rest.held {
                    settled.remove(id);
                    // (with what was written of it that is slight: a
                    // lying tree's needles)
                    let mut seen: HashSet<Cell, Keyed> = rest.left.iter().map(|v| v.0).collect();
                    let (slight, slight_of) = hung(&mut r, &rest.left, &mut seen, limits.slight, Kind::Edit);
                    fell.push(Loose { solid: rest.left, ground: 0, slight, slight_of, wet: None, of: None, hung: true });
                }
            }
            if fell.is_empty() {
                break;
            }
            take(edits, &mut r, &fell, &mut touched);
            boxes = fell.iter().filter_map(|t| t.bounds()).map(wide).collect();
            things.extend(fell);
        }
    }
    // ... and the slight things at the rim that are left with nothing
    // to hang on
    if !slight.is_empty() {
        let tufts = adrift(&mut r, &slight, limits.slight);
        take(edits, &mut r, &tufts, &mut touched);
        things.extend(tufts);
    }
    let t4 = std::time::Instant::now();
    Cut {
        things,
        touched,
        ms: [t1 - t0, t2 - t1, t3 - t2, t4 - t3].map(|d| d.as_secs_f32() * 1e3),
        read: r.read(),
    }
}

/// What searches have left hanging about the balls `balls` (each: its
/// middle and radius, voxels), asked again of the world as it now is
/// with nothing taken to stand for being large: the things at their
/// rims that are not the ground and reach none (but for what liquid is
/// by: it may float), and the lumps of the ground that are joined to
/// nothing deep (`limits.deep`). Each as a line saying what and where.
/// For a test to ask at its end: nothing is taken out of the world.
///
/// What is all of a thing that was written and lies (`settled`:
/// [`rests`]) is not counted, though it be joined to nothing: a bough of
/// a tree that lies there, which is written as the voxels its bark
/// falls in - a line one voxel through, turned, is dots - and is asked
/// about with its tree.
pub fn left_hanging(
    edits: &Edited,
    phase: &[Phase; 256],
    settled: Option<&Settled>,
    balls: &[([f64; 3], f64)],
    limits: &Limits,
) -> (Vec<String>, Vec<String>) {
    let mut r = Reader::over(edits, phase);
    let v = crate::VOXEL_M as f64;
    let say = |what: &str, t: &Loose| {
        let (lo, hi) = t.bounds().unwrap_or(([0; 3], [0; 3]));
        format!(
            "{what} of {} solid voxels ({} of them ground) between {:.1},{:.1},{:.1} and {:.1},{:.1},{:.1} m",
            t.solid.len(),
            t.ground,
            lo[0] as f64 * v,
            lo[1] as f64 * v,
            lo[2] as f64 * v,
            (hi[0] + 1) as f64 * v,
            (hi[1] + 1) as f64 * v,
            (hi[2] + 1) as f64 * v
        )
    };
    let mut lies: HashSet<Cell, Keyed> = HashSet::default();
    for (voxels, whole) in settled.map(|s| s.all()).unwrap_or_default() {
        if rests(&mut r, &voxels, whole).held {
            lies.extend(voxels.iter().copied());
        }
    }
    // (a thing at the rims of two balls is found from each: once)
    let mut seen: HashSet<Cell, Keyed> = HashSet::default();
    let (mut things, mut lumps) = (Vec::new(), Vec::new());
    let deep = |o: Cell| deep_ground(edits, o);
    for &(c, radius) in balls {
        for t in loose_in(&mut r, &mut rim_of_ball(c, radius, 2.0), None, 4_000_000, 0) {
            if t.wet.is_none() && !t.solid.iter().all(|s| lies.contains(&s.0)) && t.solid.iter().map(|s| s.0).min().is_some_and(|f| seen.insert(f)) {
                things.push(say(if t.of.is_some() { "a tree" } else { "a thing" }, &t));
            }
        }
        for t in islands(&mut r, &mut rim_cells_of_ball(c, radius, 2.0).into_iter(), Some(&deep), limits.deep, 1 << 20, 0) {
            if !t.solid.iter().all(|s| lies.contains(&s.0)) && t.solid.iter().map(|s| s.0).min().is_some_and(|f| seen.insert(f)) {
                lumps.push(say("a lump", &t));
            }
        }
    }
    (things, lumps)
}
