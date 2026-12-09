//! What is cut loose falls.
//!
//! A world's source says which of its voxels are the ground itself
//! (`VoxelSource::grounded`); everything else - a tree set on it, a wall
//! built on it, rubble that has come to rest - stands because it is
//! joined to the ground, through itself or through other such things.
//! After a change to the world this finds what no longer is: the solid
//! things beside the change that are not ground and reach none, and the
//! slight things (leaves, needles: what a body passes through) that hang
//! on them. What is done with them - they break up and fall - is for
//! whoever made the change.

use crate::voxels::Phase;
use std::collections::{HashMap, HashSet};
use voxel_engine::source::VoxelSource;

type Cell = [i64; 3];

struct Block {
    mask: u64,
    ground: u64,
    mats: [u8; 64],
}

/// The world's voxels, asked a block of 4³ at a time and kept.
struct Reader<'a> {
    src: &'a dyn VoxelSource,
    blocks: Vec<Block>,
    index: HashMap<Cell, usize>,
    /// The block last asked about (most askings are of it again).
    last: (Cell, usize),
}

impl<'a> Reader<'a> {
    fn new(src: &'a dyn VoxelSource) -> Self {
        Self { src, blocks: Vec::new(), index: HashMap::new(), last: ([i64::MIN; 3], 0) }
    }

    /// The material at `p` (nothing: 0), and whether it is ground.
    fn at(&mut self, p: Cell) -> (u8, bool) {
        let key = p.map(|v| v >> 2);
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
                    self.blocks.push(Block { mask, ground: self.src.grounded(o), mats });
                    self.index.insert(key, self.blocks.len() - 1);
                    self.blocks.len() - 1
                }
            };
            self.last = (key, at);
        }
        let b = &self.blocks[self.last.1];
        let bit = (p[0] - key[0] * 4) + 4 * (p[1] - key[1] * 4) + 16 * (p[2] - key[2] * 4);
        if (b.mask >> bit) & 1 == 0 {
            (0, false)
        } else {
            (b.mats[bit as usize], (b.ground >> bit) & 1 != 0)
        }
    }
}

/// A thing that has come loose: its solid voxels and what they are of,
/// the slight voxels that hang on it, and the box of whatever liquid it
/// stood in (which has room to run into now).
pub struct Loose {
    pub solid: Vec<(Cell, u8)>,
    pub slight: Vec<Cell>,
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
    let mut r = Reader::new(src);
    // voxels of things found to stand, and of things found loose
    let mut held: HashSet<Cell> = HashSet::new();
    let mut taken: HashSet<Cell> = HashSet::new();
    let mut out = Vec::new();
    {
        {
            for p in seeds {
                if held.contains(&p) || taken.contains(&p) {
                    continue;
                }
                let (m, ground) = r.at(p);
                if m == 0 || ground || phase[m as usize] != Phase::Solid {
                    continue;
                }
                // a solid thing that is not ground: does it reach any?
                let mut seen: HashSet<Cell> = HashSet::from([p]);
                let mut thing = vec![(p, m)];
                let mut stands = false;
                let mut wet: Option<(Cell, Cell)> = None;
                let mut i = 0;
                'thing: while i < thing.len() {
                    let (c, _) = thing[i];
                    i += 1;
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
                            continue;
                        }
                        if ng || held.contains(&n) || thing.len() >= most_solid {
                            stands = true;
                            break 'thing;
                        }
                        seen.insert(n);
                        thing.push((n, nm));
                    }
                }
                if stands {
                    held.extend(seen);
                    continue;
                }
                // ... and what hangs on it
                let (mut blo, mut bhi) = (p, p);
                for (c, _) in &thing {
                    blo = [0, 1, 2].map(|a| blo[a].min(c[a]));
                    bhi = [0, 1, 2].map(|a| bhi[a].max(c[a]));
                }
                let mut slight: Vec<Cell> = Vec::new();
                let mut i = 0;
                'hung: loop {
                    // (from every solid voxel first, then from the slight
                    // ones found)
                    let c = if i < thing.len() {
                        thing[i].0
                    } else if i - thing.len() < slight.len() {
                        slight[i - thing.len()]
                    } else {
                        break;
                    };
                    i += 1;
                    // (corner to corner too: a spray of needles joined to
                    // its bough by a corner was left hanging in the air)
                    for n in around(c) {
                        if (0..3).any(|a| n[a] < blo[a] - SLIGHT_REACH || n[a] > bhi[a] + SLIGHT_REACH) || seen.contains(&n) {
                            continue;
                        }
                        let (nm, ng) = r.at(n);
                        if nm == 0 || ng || phase[nm as usize] != Phase::Nothing {
                            continue;
                        }
                        seen.insert(n);
                        slight.push(n);
                        if slight.len() >= most_slight {
                            break 'hung;
                        }
                    }
                }
                taken.extend(thing.iter().map(|t| t.0));
                out.push(Loose { solid: thing, slight, wet });
            }
        }
    }
    out
}

/// The 26 voxels around one.
fn around(c: Cell) -> impl Iterator<Item = Cell> {
    (0..27i64).filter(|&i| i != 13).map(move |i| [c[0] + i % 3 - 1, c[1] + (i / 3) % 3 - 1, c[2] + i / 9 - 1])
}
