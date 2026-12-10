//! What is cut loose falls.
//!
//! A world's source says which of its voxels are the ground itself
//! (`VoxelSource::grounded`); everything else - a tree set on it, a wall
//! built on it, rubble that has come to rest - stands because it is
//! joined to the ground, through itself or through other such things.
//! After a change to the world this finds what no longer is: the solid
//! things beside the change that are not ground and reach none, and the
//! slight things (leaves, needles: what a body passes through) that hang
//! on them ([`loose_from`]). What is done with them - they break up and
//! fall - is for whoever made the change.
//!
//! The ground itself does not stand for being ground: a lump of it that
//! craters have cut round is joined to nothing, and whatever stands on
//! it stands on nothing. That is looked for more coarsely
//! ([`islands`]), in cells of four voxels: what is solid beside the
//! change and can be followed, cell to cell, neither to ground that is
//! deep nor further than a thing can be that is to be broken up.
//!
//! What this does not do: weigh anything. A thing is one thing as far
//! as its voxels touch, and stands if it is joined to what stands -
//! asked only, where a change took its bed from under it, whether what
//! bears it is under its middle ([`loose_in`]). So an overhang of the
//! ground stays; and so does a lump of settled rubble that touches the
//! heap beside it with nothing under itself - one of some 750 pieces
//! thirty blasts in a row leave written, in a run in three
//! (`rubble::Census::hanging`). To bring that down, what settles would
//! have to be remembered lump by lump.

use crate::voxels::Phase;
use std::collections::{HashMap, HashSet};
use voxel_engine::edit::Keyed;
use voxel_engine::source::VoxelSource;

type Cell = [i64; 3];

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
}

/// The world's voxels, asked a block of 4³ at a time and kept.
pub struct Reader<'a> {
    src: &'a dyn VoxelSource,
    phase: [Phase; 256],
    blocks: Vec<Block>,
    index: HashMap<Cell, usize, Keyed>,
    /// The block last asked about (most askings are of it again).
    last: (Cell, usize),
}

impl<'a> Reader<'a> {
    pub fn new(src: &'a dyn VoxelSource, phase: &[Phase; 256]) -> Self {
        Self { src, phase: *phase, blocks: Vec::new(), index: HashMap::default(), last: ([i64::MIN; 3], 0) }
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
                    self.blocks.push(Block { mask, ground, mats, solid, liquid });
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

    /// The block `key` (a voxel's place / 4).
    pub fn block(&mut self, key: Cell) -> &Block {
        let at = self.find(key);
        &self.blocks[at]
    }

    /// The voxels `lo..=hi` have changed: what was kept of them is let
    /// go.
    pub fn forget(&mut self, lo: Cell, hi: Cell) {
        let (k0, k1) = (lo.map(|v| v >> 2), hi.map(|v| v >> 2));
        self.index.retain(|k, _| (0..3).any(|a| k[a] < k0[a] || k[a] > k1[a]));
        self.last = ([i64::MIN; 3], 0);
    }

    /// How many blocks have been asked of the source.
    pub fn read(&self) -> usize {
        self.blocks.len()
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
        if m == 0 || ground || phase[m as usize] != Phase::Solid {
            continue;
        }
        // a solid thing that is not ground: does it reach any?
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
                if ng && gone.is_some() {
                    reaches = true;
                    bears |= n[1] < c[1];
                    continue;
                }
                if ng || held.contains(&n) || thing.len() >= most_solid {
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
        if stands {
            held.extend(seen);
            continue;
        }
        // ... and what hangs on it
        let (slight, slight_of) = hung(r, &thing, &mut seen, most_slight, false);
        taken.extend(thing.iter().map(|t| t.0));
        out.push(Loose { solid: thing, ground: 0, slight, slight_of, wet });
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
/// first of them is of. `of_ground`: those that are the ground's own
/// too - the grass on a lump of it - and not only what was set on it.
fn hung(r: &mut Reader, thing: &[(Cell, u8)], seen: &mut HashSet<Cell, Keyed>, most: usize, of_ground: bool) -> (Vec<Cell>, u8) {
    let phase = r.phase;
    let Some(&(first, _)) = thing.first() else { return (Vec::new(), 0) };
    let (mut blo, mut bhi) = (first, first);
    for (c, _) in thing {
        blo = [0, 1, 2].map(|a| blo[a].min(c[a]));
        bhi = [0, 1, 2].map(|a| bhi[a].max(c[a]));
    }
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
            if (0..3).any(|a| n[a] < blo[a] - SLIGHT_REACH || n[a] > bhi[a] + SLIGHT_REACH) || seen.contains(&n) {
                continue;
            }
            let (nm, ng) = r.at(n);
            if nm == 0 || (ng && !of_ground) || phase[nm as usize] != Phase::Nothing {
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

/// The 26 voxels around one.
fn around(c: Cell) -> impl Iterator<Item = Cell> {
    (0..27i64).filter(|&i| i != 13).map(move |i| [c[0] + i % 3 - 1, c[1] + (i / 3) % 3 - 1, c[2] + i / 9 - 1])
}

// ---------------------------------------------------------------------
// islands

/// How deep under a cell the ground has to be ground all through for
/// the cell to be taken to stand, cells (four metres): a lump thicker
/// than that is too much to break up in any case.
const DEEP: i64 = 16;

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
/// `deep`: is the cube of sixteen voxels at this place ground all
/// through, as far as the source can say without being asked for its
/// voxels? (None: the voxels are asked for.) Ground is deep where
/// `DEEP` cells under it are ground all through.
///
/// Coarse, and on the side of leaving things be: two things in one cell
/// are one thing though a voxel or two of air part them, so that what
/// has settled on the ground a voxel short of touching it is not found
/// to hang; and a lump with four metres of itself under some part of it
/// stands. What is found to hang, hangs: cells are joined wherever
/// voxels are.
pub fn islands(
    r: &mut Reader,
    seeds: &mut dyn Iterator<Item = Cell>,
    deep: Option<&dyn Fn(Cell) -> bool>,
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
            Some(deep) => (1..=DEEP / 4).all(|k| {
                let cube = [c[0] >> 2, (c[1] >> 2) - k, c[2] >> 2];
                *deeps.entry(cube).or_insert_with(|| deep(cube.map(|v| v * 16)))
            }),
            None => (1..DEEP).all(|k| {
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
            let solid = r.block(seed).solid;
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
                let theirs = r.block(n).solid;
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
                let mut left = b.solid;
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
            let (slight, slight_of) = hung(r, &ground, &mut seen, most_slight, true);
            for &c in &cells {
                next.extend(ways().iter().map(|d| [c[0] + d[0], c[1] + d[1], c[2] + d[2]]));
            }
            taken.extend(cells);
            out.push(Loose { solid: ground, ground: grounds, slight, slight_of, wet });
        }
        if next.is_empty() {
            break;
        }
        seeds = next;
    }
    out
}
