//! Gases: smoke, dust, steam - what has no shape of its own and goes
//! where there is room.
//!
//! A gas here is how much of it there is in each cell of a grid: cubes of
//! the world's own voxels - a quarter of a metre, one metre or four on a side
//! according to how big the thing that made it was. Each step every cell
//! hands some of what it holds to its neighbours: upward while it is hot
//! (and down again, if it is the kind that settles, once it has cooled),
//! along with the wind, and from where there is more of it to where there
//! is less - the faster the more there is, which is what makes a blast's
//! smoke billow out of the place it was made in. Nothing goes into a cell
//! the world fills: smoke gathers under a roof and runs out along it, and
//! dust lies in a pit.
//!
//! A puff is an entity ([`GasVolume`]): a grid of its own with a place in
//! the world, which follows what is in it (smoke that rises out of the
//! top of its grid takes the grid with it), and is gone when its gas has
//! thinned to nothing. What kinds of gas there are, and how each behaves,
//! is data ([`GasKind`], `assets/physics.ron`). Nothing is simulated where
//! there is no gas, and there may be a hundred puffs at once, stepped
//! side by side.
//!
//! What is shown ([`GasShot`], in the step's snapshot) is not the puffs
//! but a few grids about the eye that all the puffs are gathered into -
//! cells of a metre near it, of three, nine and twenty-seven further
//! off: however many plumes stand on a mountainside, whoever draws them
//! walks a ray through no more than those.

use crate::app::{Plugin, Sim, StepSet, Time};
use crate::ecs::{Entity, World};
use crate::runner::SnapshotOut;
use crate::voxels::WorldVoxels;
use crate::VOXEL_M;
use glam::DVec3;
use std::sync::Arc;

/// Cells to a puff's grid (x, y, z).
pub const GAS_DIMS: [usize; 3] = [48, 40, 48];
/// Puffs there may be at once: a new one past that has the thinnest
/// let go.
pub const MAX_GAS: usize = 128;
/// ... and how many more may be on their way out at once.
const MAX_GOING: usize = 16;
/// What is shown of them is no more than this many grids ([`GasShot`]):
/// one of cells a metre wide about the eye, one of three metres about
/// that, then of nine and of twenty-seven - each holding the gas of
/// every kind.
/// (Three of them at first, of one metre, four and sixteen: a plume
/// fifteen metres through, watched from a hundred and fifty, was a few
/// cells of sixteen metres with what it holds spread through each - a
/// faint blur, and a block of smoke again from eighty metres, where the
/// cells of four began. With four grids each three times the last, what
/// is between 20 and 60 m off is in cells of three metres, to 180 m in
/// cells of nine, and to 540 m in cells of twenty-seven.)
pub const MAX_SHOWN: usize = 4;
const SHOWN_CELLS: [i64; MAX_SHOWN] = [16, 48, 144, 432];
/// What a byte of what is shown stands for at 255: how much a metre of
/// the gas in a cell hides, as an exponent (a density times its kind's
/// `thick`, all the kinds there are in the cell together).
pub const SHOWN_FULL: f32 = 8.0;

/// Less than this in a cell is none (and is not sent where there is
/// none).
/// (A thousandth, at first, and a cold puff's edge could not advance: its
/// outermost cells stood at 0.04-0.07 - what spreading and drift would
/// have sent on from less was under the limit - beside cells that held
/// exactly none, and the remnant of a blast hung over its crater with a
/// cell-shaped outline for half a minute, only fading. With this, and
/// what a kind loses a second whatever there is of it (`GasKind::gone`),
/// the outermost cell holds a hundredth at the most, and a puff thins
/// away from its edge.)
const THIN: f32 = 5e-5;

/// What is known of a cell (see `GasVolume::open`): its two low bits - 0
/// nothing, 1 open, 2 filled by the world; `STALE` - the world has
/// changed there since, and it is to be asked about again (and goes by
/// what was known until it has been); `ASKED` - it is being asked about
/// in this step. The most cells asked about in one step of one puff:
const STALE: u8 = 4;
const ASKED: u8 = 8;
const ASK_MOST: usize = 800;
/// ... and when gas is let out.
const ASK_AT_ONCE: usize = 1200;

/// What a cell's edge may be, voxels: the sizes the world's own blocks
/// come in (a quarter of a metre, one, four), since it is of the world's
/// source that a cell asks whether it is filled.
const CELLS: [i64; 2] = [16, 64];

/// How a kind of gas behaves.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GasKind {
    /// How fast it rises while hot, m/s.
    pub rise: f32,
    /// How fast it sinks once cold, m/s (below zero: it goes on rising).
    pub settle: f32,
    /// How fast it spreads from where there is more of it, m2/s ...
    pub spread: f32,
    /// ... and how much faster for each unit of density there (what a
    /// blast's smoke billows by).
    pub press: f32,
    /// How fast it is thrown about within itself, m/s.
    pub swirl: f32,
    /// The share of it lost a second ...
    pub fade: f32,
    /// ... and how much of it (a density) besides, however little there
    /// is: what ends a remnant that a share lost a second only thins.
    pub gone: f32,
    /// The share of its heat lost a second.
    pub cool: f32,
    /// How much of the wind's speed it takes on.
    pub drift: f32,
    /// What colour it is, and how much it hides: the share of what is
    /// behind a metre of it at density 1 that it takes, as an exponent.
    pub colour: [f32; 3],
    pub thick: f32,
}

impl Default for GasKind {
    fn default() -> Self {
        Self {
            rise: 3.0,
            settle: 0.0,
            spread: 0.5,
            press: 1.5,
            swirl: 0.6,
            fade: 0.1,
            gone: 0.002,
            cool: 0.5,
            drift: 1.0,
            colour: [0.2, 0.2, 0.2],
            thick: 1.2,
        }
    }
}

/// The kinds of gas there are.
#[derive(Clone, Debug, Default)]
pub struct GasKinds {
    pub kinds: Vec<GasKind>,
    pub names: Vec<String>,
}

impl GasKinds {
    pub fn named(&self, name: &str) -> Option<u32> {
        self.names.iter().position(|n| n == name).map(|i| i as u32)
    }
}

/// Where the eye is (voxels), for what is shown: none, and it is shown
/// about the middle of the gas there is.
#[derive(Clone, Copy, Debug, Default)]
pub struct GasEye(pub Option<[f64; 3]>);

/// A level of what is shown, cell by cell.
struct Level {
    /// The grid's low corner, voxels.
    origin: [i64; 3],
    /// How much a metre of the gas in each cell hides (an exponent; all
    /// its kinds together), and how much of the sun's light gets there.
    ext: Vec<f32>,
    lit: Vec<f32>,
    /// The cells that hold any: `lo..hi` (the same, where none does).
    lo: [usize; 3],
    hi: [usize; 3],
}

/// What was last shown, and of what state of the puffs.
#[derive(Default)]
struct Shown {
    /// (the puffs as they stood, and where the grids' corners were)
    puffs: u64,
    corners: u64,
    shots: Vec<GasShot>,
    /// Each level as it stands, and as it stood a step of the gases
    /// before - and the step of the simulation it came to stand so in.
    now: Vec<Level>,
    was: Vec<Level>,
    since: u64,
}

/// The wind gases drift on, m/s (x, y, z).
#[derive(Clone, Copy, Debug, Default)]
pub struct GasWind(pub [f32; 3]);

/// Where the sun stands (the direction to it): what is shown of a puff
/// says of each cell how much of the sun's light gets to it through the
/// rest.
#[derive(Clone, Copy, Debug)]
pub struct GasSun(pub [f32; 3]);

impl Default for GasSun {
    fn default() -> Self {
        Self([0.37, 0.84, 0.4])
    }
}

/// What the gases cost, the last step they were stepped in.
#[derive(Clone, Copy, Debug, Default)]
pub struct GasStats {
    pub volumes: u32,
    /// Cells with any gas in them.
    pub cells: u32,
    pub step_ms: f32,
    /// Cells the world's source was asked about, and what the asking
    /// took of the step.
    pub asked: u32,
    pub ask_ms: f32,
    /// What making the grids that are shown took, the last time they
    /// were made ([`GasShot`]; not part of `step_ms`).
    pub shown_ms: f32,
}

/// Is the simulation late - is the step after this one to follow at
/// once? (Said by whoever steps it: `runner`.) What is shown of the gas
/// is then not made anew for this step: nobody will be shown it.
/// (Made every step all the same, a thread that had fallen behind under
/// thirty blasts' smoke spent the steps it was catching up in gathering
/// grids that were replaced before a frame had read them.)
#[derive(Clone, Copy, Debug, Default)]
pub struct GasHurry(pub bool);

/// A puff of gas: a grid of cells with a place in the world.
pub struct GasVolume {
    pub kind: u32,
    /// The grid's low corner, voxels (a whole number of cells).
    pub origin: [i64; 3],
    /// A cell's edge, voxels.
    pub cell: i64,
    /// How much gas each cell holds (1: thick), `x + 48 (y + 40 z)` ...
    pub rho: Vec<f32>,
    /// ... and how much heat with it (density times 0..1).
    heat: Vec<f32>,
    /// What is known of each cell: in its two low bits 0 nothing yet,
    /// 1 open, 2 filled by the world (and see `STALE`, `ASKED`).
    open: Vec<u8>,
    /// What a step moves, cell by cell (density, heat).
    moved: Vec<[f32; 2]>,
    /// How much there is in each layer of cells across each axis.
    layers: [Vec<f32>; 3],
    /// The cells that hold any, from `lo` up to (not including) `hi`.
    pub lo: [usize; 3],
    pub hi: [usize; 3],
    /// All there is in it, in cells of density 1.
    pub mass: f32,
    /// Counts the steps that changed it.
    pub version: u64,
    /// Cells asked about since this was last read, and the milliseconds
    /// that took.
    asked: (u32, f32),
    age: f32,
    /// One puff too many (see `emit`): it is let go, over a second.
    pub going: bool,
}

/// Is a cell of which `known` is known open - or filled by the world?
const fn is_open(known: u8) -> bool {
    known & 3 == 1
}
const fn is_filled(known: u8) -> bool {
    known & 3 == 2
}
/// Is it to be asked about (and not being asked about already)?
const fn unasked(known: u8) -> bool {
    known & ASKED == 0 && (known & 3 == 0 || known & STALE != 0)
}

const fn at(x: usize, y: usize, z: usize) -> usize {
    x + GAS_DIMS[0] * (y + GAS_DIMS[1] * z)
}

fn hash(v: [i64; 4]) -> u32 {
    let mut h = 0x9E37_79B9u32;
    for c in v {
        h ^= c as u32;
        h = h.wrapping_mul(0x85EB_CA6B);
        h ^= h >> 13;
        h = h.wrapping_mul(0xC2B2_AE35);
        h ^= h >> 16;
    }
    h
}

/// -1..1, the same for the same four numbers.
fn noise(v: [i64; 4]) -> f32 {
    (hash(v) & 0xFFFF) as f32 / 32767.5 - 1.0
}

impl GasVolume {
    /// An empty grid of cells `cell` voxels wide in which the place `p`
    /// (voxels) is in the middle, a quarter of the way up.
    pub fn about(kind: u32, p: [f64; 3], cell: i64) -> Self {
        let n = GAS_DIMS[0] * GAS_DIMS[1] * GAS_DIMS[2];
        let c = [0, 1, 2].map(|a| (p[a] / cell as f64).floor() as i64);
        let origin = [
            (c[0] - GAS_DIMS[0] as i64 / 2) * cell,
            (c[1] - GAS_DIMS[1] as i64 / 4) * cell,
            (c[2] - GAS_DIMS[2] as i64 / 2) * cell,
        ];
        Self {
            kind,
            origin,
            cell,
            rho: vec![0.0; n],
            heat: vec![0.0; n],
            open: vec![0; n],
            moved: vec![[0.0; 2]; n],
            layers: GAS_DIMS.map(|d| vec![0.0; d]),
            lo: [0; 3],
            hi: [0; 3],
            mass: 0.0,
            version: 0,
            asked: (0, 0.0),
            age: 0.0,
            going: false,
        }
    }

    /// A cell's edge, metres.
    pub fn cell_m(&self) -> f32 {
        self.cell as f32 * VOXEL_M
    }

    /// The cell the place `p` (voxels) is in, if it is in the grid at all.
    pub fn cell_of(&self, p: [f64; 3]) -> Option<[usize; 3]> {
        let mut c = [0usize; 3];
        for a in 0..3 {
            let v = ((p[a] - self.origin[a] as f64) / self.cell as f64).floor();
            if v < 0.0 || v >= GAS_DIMS[a] as f64 {
                return None;
            }
            c[a] = v as usize;
        }
        Some(c)
    }

    /// How much there is at the place `p` (voxels).
    pub fn density_at(&self, p: [f64; 3]) -> f32 {
        self.cell_of(p).map_or(0.0, |c| self.rho[at(c[0], c[1], c[2])])
    }

    /// Where the middle of what it holds is, voxels.
    pub fn middle(&self) -> [f64; 3] {
        let mut sum = [0f64; 3];
        let mut all = 0f64;
        for z in self.lo[2]..self.hi[2] {
            for y in self.lo[1]..self.hi[1] {
                for x in self.lo[0]..self.hi[0] {
                    let r = self.rho[at(x, y, z)] as f64;
                    all += r;
                    sum[0] += r * (x as f64 + 0.5);
                    sum[1] += r * (y as f64 + 0.5);
                    sum[2] += r * (z as f64 + 0.5);
                }
            }
        }
        [0, 1, 2].map(|a| self.origin[a] as f64 + sum[a] / all.max(1e-9) * self.cell as f64)
    }

    /// Find out of the cells `asked` (of which nothing is known yet)
    /// whether the world fills them. Asking is most of what a gas costs -
    /// each is a question to the world's source - so it is done for the
    /// cells a step needs and no others, and on every thread there is.
    fn learn(&mut self, asked: &[usize], voxels: &WorldVoxels) {
        use rayon::prelude::*;
        let (origin, cell) = (self.origin, self.cell);
        let ask = |&i: &usize| -> u8 {
            let c = [i % GAS_DIMS[0], (i / GAS_DIMS[0]) % GAS_DIMS[1], i / (GAS_DIMS[0] * GAS_DIMS[1])];
            let o = [0, 1, 2].map(|a| origin[a] + c[a] as i64 * cell);
            if voxels.blocked(o, cell) { 2 } else { 1 }
        };
        let t0 = std::time::Instant::now();
        let found: Vec<u8> = if asked.len() >= 64 { asked.par_iter().map(ask).collect() } else { asked.iter().map(ask).collect() };
        for (&i, f) in asked.iter().zip(found) {
            self.open[i] = f;
        }
        self.asked.0 += asked.len() as u32;
        self.asked.1 += t0.elapsed().as_secs_f32() * 1e3;
    }

    /// Put `amount` of it (cells of density 1) into the open cells within
    /// `radius` cells of the place `p` (voxels), as hot as `heat` (0..1).
    /// What of it would go where the world is in the way is left out.
    pub fn add(&mut self, p: [f64; 3], amount: f32, radius: f32, heat: f32, voxels: &WorldVoxels) -> f32 {
        let q = [0, 1, 2].map(|a| ((p[a] - self.origin[a] as f64) / self.cell as f64) as f32);
        // (never so near that the cell the place is in is not one of them)
        let r = radius.max(0.87);
        let lo = [0, 1, 2].map(|a| (q[a] - r).floor().max(0.0) as usize);
        let hi = [0, 1, 2].map(|a| ((q[a] + r).ceil().max(0.0) as usize).min(GAS_DIMS[a]));
        let mut into = Vec::new();
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let d = [x as f32 + 0.5 - q[0], y as f32 + 0.5 - q[1], z as f32 + 0.5 - q[2]];
                    if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= r * r {
                        into.push(at(x, y, z));
                    }
                }
            }
        }
        // (no more than so many of them asked about at once - the nearest
        // the middle; the gas is let out into those, and billows into
        // the rest as it would anyway. A blast's dust asked of every
        // cell of a ball twelve metres across was 15 ms of the step.)
        let middle = |i: usize| {
            let c = [i % GAS_DIMS[0], (i / GAS_DIMS[0]) % GAS_DIMS[1], i / (GAS_DIMS[0] * GAS_DIMS[1])];
            (0..3).map(|a| (c[a] as f32 + 0.5 - q[a]).powi(2)).sum::<f32>()
        };
        let mut asked: Vec<usize> = into.iter().copied().filter(|&i| unasked(self.open[i])).collect();
        if asked.len() > ASK_AT_ONCE {
            asked.select_nth_unstable_by(ASK_AT_ONCE, |&a, &b| middle(a).total_cmp(&middle(b)));
            asked.truncate(ASK_AT_ONCE);
        }
        self.learn(&asked, voxels);
        into.retain(|&i| is_open(self.open[i]));
        if into.is_empty() {
            return 0.0;
        }
        // Most of it at the middle, and the hotter there: a ball of it
        // then goes up by its middle first and rounds over as it rises.
        // (As much in every cell of the ball, and as hot: a blast's
        // smoke went up as one slab, flat on top and straight at the
        // sides - from the ground, a dark rectangle standing on the
        // crater.)
        // (`heat` is how hot it is where it is hottest; at the rim of a
        // wide ball it is a third as hot: what is let out by a blast
        // stands as a stem and a head, not as a block)
        let share = |i: usize| (1.0 - middle(i) / (r * r)).max(0.05);
        let (mut all, mut most) = (0f32, 0f32);
        for &i in &into {
            all += share(i);
            most = most.max(share(i));
        }
        for &i in &into {
            let w = share(i);
            let each = amount * w / all;
            self.rho[i] += each;
            self.heat[i] += each * heat.clamp(0.0, 1.0) * (0.3 + 0.7 * w / most);
        }
        // (the cells that hold any now take these in)
        if self.mass <= 0.0 {
            (self.lo, self.hi) = (lo, hi);
        } else {
            for a in 0..3 {
                self.lo[a] = self.lo[a].min(lo[a]);
                self.hi[a] = self.hi[a].max(hi[a]);
            }
        }
        self.mass += amount;
        self.version += 1;
        amount
    }

    /// What the world holds of the voxels `lo..=hi` is not what it was:
    /// what was known of the cells there is asked again - and stands
    /// until it has been.
    /// (It was forgotten at once, at first, and a cell of which nothing
    /// is known neither gives nor takes: with eight hundred cells asked
    /// about in a step, a plume a crater was dug under stood still for
    /// two thirds of a second - twice a blast, since what the blast cut
    /// loose is a second change - and longer where blasts lay close: the
    /// "freeze". A crater's cells were stone a moment ago, and a step or
    /// two of taking them for stone still is nothing beside that.)
    pub fn forget(&mut self, lo: [i64; 3], hi: [i64; 3]) {
        let a = [0, 1, 2].map(|k| ((lo[k] - self.origin[k]).div_euclid(self.cell)).clamp(0, GAS_DIMS[k] as i64) as usize);
        let b = [0, 1, 2].map(|k| ((hi[k] - self.origin[k]).div_euclid(self.cell) + 1).clamp(0, GAS_DIMS[k] as i64) as usize);
        for z in a[2]..b[2] {
            for y in a[1]..b[1] {
                for x in a[0]..b[0] {
                    let i = at(x, y, z);
                    if self.open[i] != 0 {
                        self.open[i] |= STALE;
                    }
                }
            }
        }
    }

    /// `dt` seconds on. Returns how much left the grid by its sides.
    pub fn step(&mut self, kind: &GasKind, dt: f32, wind: [f32; 3], voxels: &WorldVoxels) -> f32 {
        self.age += dt;
        if self.mass <= 0.0 {
            return 0.0;
        }
        let cm = self.cell_m();
        // the cells that hold any, and one more all round
        let lo = [0, 1, 2].map(|a| self.lo[a].saturating_sub(1));
        let hi = [0, 1, 2].map(|a| (self.hi[a] + 1).min(GAS_DIMS[a]));
        // What is known of the cells this step can send gas into: those
        // beside a cell that holds any (and those that hold any, where
        // the world has changed about them). No more than so many are
        // asked about in a step - the rest are taken as closed until
        // the next, and the gas is a step later getting there. Cells of
        // which nothing is known come first, and after them, and besides,
        // half as many of those to be asked about again: left to take
        // their turn among those - as the cells lie, along z - a plume's
        // edge waited on the hundreds of cells of its own middle that a
        // crater under it had made stale.
        let step = [1, GAS_DIMS[0], GAS_DIMS[0] * GAS_DIMS[1]];
        let mut asked: Vec<usize> = Vec::new();
        let mut again: Vec<usize> = Vec::new();
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let i = at(x, y, z);
                    self.moved[i] = [0.0; 2];
                    if self.rho[i] <= 0.0 || (asked.len() >= ASK_MOST && again.len() >= ASK_MOST / 2) {
                        continue;
                    }
                    let c = [x, y, z];
                    let mut ask = |known: &mut u8, j: usize| {
                        if !unasked(*known) {
                            return;
                        }
                        let list = if *known & 3 == 0 { &mut asked } else { &mut again };
                        if list.len() < if *known & 3 == 0 { ASK_MOST } else { ASK_MOST / 2 } {
                            *known |= ASKED;
                            list.push(j);
                        }
                    };
                    ask(&mut self.open[i], i);
                    for a in 0..3 {
                        for j in [(c[a] > 0).then(|| i - step[a]), (c[a] + 1 < GAS_DIMS[a]).then(|| i + step[a])].into_iter().flatten() {
                            ask(&mut self.open[j], j);
                        }
                    }
                }
            }
        }
        asked.append(&mut again);
        if !asked.is_empty() {
            self.learn(&asked, voxels);
            for z in lo[2]..hi[2] {
                for y in lo[1]..hi[1] {
                    for x in lo[0]..hi[0] {
                        let i = at(x, y, z);
                        // (gas where the world has closed in is gone)
                        if is_filled(self.open[i]) && self.rho[i] > 0.0 {
                            (self.rho[i], self.heat[i]) = (0.0, 0.0);
                        }
                    }
                }
            }
        }
        // How far a cell's gas goes in a step, in cells: no more than
        // half of it leaves by the way it is going, and no more than
        // half by spreading, so that none is left owing.
        let per = dt / cm;
        let k_most = 0.05f32;
        let (k0, k1) = (kind.spread * dt / (cm * cm), kind.press * dt / (cm * cm));
        // (what a cell loses this step whatever it holds, and so the
        // least that is worth sending where there is none)
        let gone = kind.gone.max(0.0) * dt;
        let least = THIN + gone;
        // (what throws it about changes a few times a second, and is the
        // same over two cells each way)
        let t = self.age * 1.7;
        let (t0, tf) = (t.floor() as i64, t.fract());
        let world = [0, 1, 2].map(|a| self.origin[a].div_euclid(self.cell));
        let mut lost = 0f32;
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let i = at(x, y, z);
                    if !is_open(self.open[i]) {
                        continue;
                    }
                    let c = [x, y, z];
                    let r = self.rho[i];
                    if r > 0.0 {
                        let h = (self.heat[i] / r).clamp(0.0, 1.0);
                        let w = [world[0] + x as i64, world[1] + y as i64, world[2] + z as i64].map(|v| v >> 1);
                        let mut u = [0f32; 3];
                        for a in 0..3 {
                            let n = noise([w[0], w[1], w[2], t0 * 4 + a as i64]) * (1.0 - tf)
                                + noise([w[0], w[1], w[2], (t0 + 1) * 4 + a as i64]) * tf;
                            u[a] = (wind[a] * kind.drift + kind.swirl * n * (0.4 + 0.6 * h)) * per;
                        }
                        u[1] += (kind.rise * h - kind.settle * (1.0 - h)) * per;
                        let all = u[0].abs() + u[1].abs() + u[2].abs();
                        let scale = if all > 0.5 { 0.5 / all } else { 1.0 };
                        for a in 0..3 {
                            let part = u[a].abs() * scale;
                            if part <= 0.0 {
                                continue;
                            }
                            let up = u[a] > 0.0;
                            if (up && c[a] + 1 >= GAS_DIMS[a]) || (!up && c[a] == 0) {
                                // out of the grid by its side
                                lost += r * part;
                                self.moved[i][0] -= r * part;
                                self.moved[i][1] -= self.heat[i] * part;
                                continue;
                            }
                            let j = if up { i + step[a] } else { i - step[a] };
                            if !is_open(self.open[j]) {
                                continue;
                            }
                            // What goes on to the next cell: its share
                            // of this one, put right by how the gas lies
                            // across the three cells in a row - less of
                            // it where the next holds less, so that the
                            // edge of a puff stays an edge. (The share
                            // alone, every step, and a puff going up at
                            // half a cell a step is fifty cells long
                            // within ten seconds, and thin all along.)
                            let rj = self.rho[j];
                            let behind = if (up && c[a] == 0) || (!up && c[a] + 1 >= GAS_DIMS[a]) {
                                r
                            } else {
                                let k = if up { i - step[a] } else { i + step[a] };
                                if is_open(self.open[k]) { self.rho[k] } else { r }
                            };
                            let ahead = rj - r;
                            let limit = if ahead.abs() < 1e-9 {
                                0.0
                            } else {
                                let q = (r - behind) / ahead;
                                (2.0 * q).min(1.0).max(q.min(2.0)).max(0.0)
                            };
                            let f = (part * r + 0.5 * part * (1.0 - part) * limit * ahead).clamp(0.0, 1.3 * part * r);
                            // (nothing so thin as not to be kept goes
                            // where there is none: it would be dropped
                            // there, a little every step)
                            if rj <= 0.0 && f < least {
                                continue;
                            }
                            let hf = f * self.heat[i] / r;
                            self.moved[i][0] -= f;
                            self.moved[i][1] -= hf;
                            self.moved[j][0] += f;
                            self.moved[j][1] += hf;
                        }
                    }
                    // from where there is more to where there is less
                    // (each pair of neighbours once)
                    for a in 0..3 {
                        if c[a] + 1 >= hi[a] {
                            continue;
                        }
                        let j = i + step[a];
                        if !is_open(self.open[j]) {
                            continue;
                        }
                        let rj = self.rho[j];
                        if r <= 0.0 && rj <= 0.0 {
                            continue;
                        }
                        let k = (k0 + k1 * r.max(rj)).min(k_most);
                        let f = k * (r - rj);
                        if (r <= 0.0 || rj <= 0.0) && f.abs() < least {
                            continue;
                        }
                        let hf = if f > 0.0 { self.heat[i] / r.max(1e-9) } else { self.heat[j] / rj.max(1e-9) } * f;
                        self.moved[i][0] -= f;
                        self.moved[i][1] -= hf;
                        self.moved[j][0] += f;
                        self.moved[j][1] += hf;
                    }
                }
            }
        }
        // what is left of it, and where
        // (a puff that is being let go - one too many - loses most of
        // itself in a second)
        let fade = kind.fade + if self.going { 4.0 } else { 0.0 };
        let (keep, warm) = ((-fade * dt).exp(), (-kind.cool * dt).exp());
        let (mut nlo, mut nhi) = ([usize::MAX; 3], [0usize; 3]);
        let mut mass = 0f32;
        for l in &mut self.layers {
            l.iter_mut().for_each(|m| *m = 0.0);
        }
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let i = at(x, y, z);
                    let was = (self.rho[i] + self.moved[i][0]).max(0.0) * keep;
                    let mut r = (was - gone).max(0.0);
                    let mut h = (self.heat[i] + self.moved[i][1]).max(0.0) * keep * warm * if was > 0.0 { r / was } else { 0.0 };
                    if r < THIN {
                        (r, h) = (0.0, 0.0);
                    }
                    self.rho[i] = r;
                    self.heat[i] = h.min(r);
                    if r > 0.0 {
                        mass += r;
                        let c = [x, y, z];
                        for a in 0..3 {
                            nlo[a] = nlo[a].min(c[a]);
                            nhi[a] = nhi[a].max(c[a] + 1);
                            self.layers[a][c[a]] += r;
                        }
                    }
                }
            }
        }
        self.mass = mass;
        (self.lo, self.hi) = if mass > 0.0 { (nlo, nhi) } else { ([0; 3], [0; 3]) };
        self.version += 1;
        self.follow();
        lost
    }

    /// Move the grid after what it holds: where gas has come to within a
    /// few cells of one side and there is more room on the other, the
    /// grid is shifted that way by half the difference - whole cells that
    /// hold next to nothing (a puff that rises leaves a thin tail, which
    /// is let go).
    fn follow(&mut self) {
        if self.mass <= 0.0 {
            return;
        }
        // (A grid went after its gas once the gas was within four cells
        // of a side - the four over which what is shown of a puff is
        // faded toward its sides (`gather_level`) - and let go of as
        // much as a sixty-fifth of it at the other end: a rising
        // plume's top came back to full strength in one step each time
        // its grid caught up, and a strip of its tail went at once.)
        const NEAR: usize = 8;
        let spare = 0.004 * self.mass;
        let mut by = [0isize; 3];
        for a in 0..3 {
            let n = GAS_DIMS[a];
            // (how many layers from one end hold no more than can be
            // spared - the room there is at that end)
            let few = |from_low: bool| -> isize {
                let mut sum = 0f32;
                (0..2 * NEAR)
                    .take_while(|&k| {
                        sum += self.layers[a][if from_low { k } else { n - 1 - k }];
                        sum <= spare
                    })
                    .count() as isize
            };
            // (By all the room at the far end, at first, whenever any gas
            // at all was within eight cells of the near one: a plume
            // drawn out taller than twenty-four cells - its middle is the
            // hotter, and goes up the faster - was then near both ends,
            // and its grid went up ten cells in one step and down ten in
            // the next, for as long as it stood: its top in the cells
            // that are shown faintly every other step, and out of them
            // the next.)
            let (below, above) = (few(true), few(false));
            if above < NEAR as isize && below - above >= 4 {
                by[a] = (below - above) / 2;
            } else if below < NEAR as isize && above - below >= 4 {
                by[a] = -((above - below) / 2);
            }
        }
        if by == [0; 3] {
            return;
        }
        let n = self.rho.len();
        let (mut rho, mut heat, mut open) = (vec![0f32; n], vec![0f32; n], vec![0u8; n]);
        for z in 0..GAS_DIMS[2] {
            for y in 0..GAS_DIMS[1] {
                for x in 0..GAS_DIMS[0] {
                    // (the cell that was `by` further on is this one now)
                    let s = [x as isize + by[0], y as isize + by[1], z as isize + by[2]];
                    if (0..3).all(|a| s[a] >= 0 && (s[a] as usize) < GAS_DIMS[a]) {
                        let (i, j) = (at(x, y, z), at(s[0] as usize, s[1] as usize, s[2] as usize));
                        rho[i] = self.rho[j];
                        heat[i] = self.heat[j];
                        open[i] = self.open[j];
                    }
                }
            }
        }
        (self.rho, self.heat, self.open) = (rho, heat, open);
        // (what is left in it, and where: some was let go)
        let (mut lo, mut hi, mut mass) = ([usize::MAX; 3], [0usize; 3], 0f32);
        for z in 0..GAS_DIMS[2] {
            for y in 0..GAS_DIMS[1] {
                for x in 0..GAS_DIMS[0] {
                    let r = self.rho[at(x, y, z)];
                    if r > 0.0 {
                        mass += r;
                        let c = [x, y, z];
                        for a in 0..3 {
                            lo[a] = lo[a].min(c[a]);
                            hi[a] = hi[a].max(c[a] + 1);
                        }
                    }
                }
            }
        }
        self.mass = mass;
        (self.lo, self.hi) = if mass > 0.0 { (lo, hi) } else { ([0; 3], [0; 3]) };
        for a in 0..3 {
            self.origin[a] += by[a] as i64 * self.cell;
        }
    }
}

/// Gas as it stands after a step, for whoever draws it: one of the grids
/// about the eye that all the puffs are gathered into, every kind of gas
/// together.
/// (A grid to each kind, at first, laid over one another by whoever drew
/// them - the kind there was most of in front. Dust starts as the more
/// and fades the faster: two seconds after a blast its smoke passed it,
/// and every plume in sight went from pale to dark in one frame, and
/// back at the next blast. Where two kinds are in one cell there is no
/// order to them at all: the cell hides what both hide, and has the
/// colour of the two by how much each hides.)
#[derive(Clone, Debug)]
pub struct GasShot {
    /// Which of the grids it is: 0 the finest.
    pub id: u32,
    /// The grid's low corner (voxels), a cell's edge (voxels), and how
    /// many cells it is ([`GAS_DIMS`]).
    pub origin: [i64; 3],
    pub cell: i64,
    pub dims: [u32; 3],
    /// The cells that hold any, now or a step ago, and those beside
    /// them: from `lo` up to (not including) `hi`.
    pub lo: [u32; 3],
    pub hi: [u32; 3],
    /// Changes when the cells have.
    pub version: u64,
    /// The step of the simulation this state of the gas was reached in,
    /// and how long the gas took to it from the state before (seconds):
    /// both states are here, and whoever draws them shows a moment
    /// between the two, as bodies are shown between two poses. (Shown as
    /// of its last step, the gas went on in jumps thirty times a second,
    /// every cell at once.)
    pub since: u64,
    pub over: f32,
    /// How the gas is carried along, m/s: with the wind, and up or down
    /// as its kinds go once they have cooled.
    pub drift: [f32; 3],
    /// Four bytes a cell, `x + dims.x (y + dims.y z)`: the square root of
    /// what a metre of it hides over [`SHOWN_FULL`], and how much of the
    /// sun's light reaches it through the rest (each times 255) - then
    /// the same two as they were a step ago, for the same place in the
    /// world.
    pub cells: Arc<[u8]>,
    /// Four bytes a cell: its colour, and the most there is within
    /// [`near_cells`] of the cell, now or a step ago, as the first byte
    /// of `cells` has it (a cube of gas is drawn by the gas up to a metre
    /// and more to one side of it: whoever looks for cubes looks where
    /// this says there can be one) - 1 at the least if any cell of its
    /// block of four each way, or near that block, holds any, and 0 if
    /// none does: a ray may pass the whole block by.
    pub tints: Arc<[u8]>,
}

/// Gases in a simulation: the kinds there are, stepped `steps_hz` times a
/// second (of the simulation's own time; no oftener than it steps).
pub struct GasPlugin {
    pub kinds: Vec<(String, GasKind)>,
    pub steps_hz: f32,
}

/// Every how many of the simulation's steps the gases are stepped.
struct Every(u64);

impl Plugin for GasPlugin {
    fn build(self, sim: &mut Sim) {
        let every = (1.0 / (sim.dt() * self.steps_hz.max(1.0))).round().max(1.0) as u64;
        let (names, kinds) = self.kinds.into_iter().unzip();
        sim.world.insert_resource(GasKinds { kinds, names });
        sim.world.insert_resource(GasWind::default());
        sim.world.insert_resource(GasSun::default());
        sim.world.insert_resource(GasEye::default());
        sim.world.insert_resource(Shown::default());
        sim.world.insert_resource(GasStats::default());
        sim.world.insert_resource(GasHurry::default());
        sim.world.insert_resource(Every(every));
        sim.world.register::<GasVolume>();
        sim.on_step(StepSet::After, step);
        sim.on_extract(extract);
    }
}

fn step(world: &mut World) {
    let time = *world.resource::<Time>();
    let every = world.resource::<Every>().0;
    if time.step % every != 0 {
        return;
    }
    let mut gone: Vec<Entity> = Vec::new();
    {
        let mut volumes = world.write::<GasVolume>();
        if volumes.is_empty() {
            *world.resource_mut::<GasStats>() = GasStats::default();
            return;
        }
        let shown_ms = world.resource::<GasStats>().shown_ms;
        let t0 = std::time::Instant::now();
        let kinds = world.resource::<GasKinds>();
        let wind = world.resource::<GasWind>().0;
        let voxels = world.resource::<WorldVoxels>();
        let dt = time.dt * every as f32;
        let mut stats = GasStats::default();
        // (each puff is its own: they are stepped side by side)
        let mut puffs: Vec<(Entity, &mut GasVolume)> = volumes.iter_mut().collect();
        {
            use rayon::prelude::*;
            let (kinds, voxels): (&GasKinds, &WorldVoxels) = (&kinds, &voxels);
            puffs.par_iter_mut().for_each(|(_, v)| {
                if let Some(kind) = kinds.kinds.get(v.kind as usize) {
                    v.step(kind, dt, wind, voxels);
                }
            });
        }
        for (e, v) in puffs {
            if kinds.kinds.get(v.kind as usize).is_none() {
                gone.push(e);
                continue;
            }
            // (thinned to where none of it shows)
            if v.mass < 0.05 {
                gone.push(e);
                continue;
            }
            stats.volumes += 1;
            stats.asked += v.asked.0;
            stats.ask_ms += v.asked.1;
            v.asked = (0, 0.0);
            stats.cells += ((v.hi[0] - v.lo[0]) * (v.hi[1] - v.lo[1]) * (v.hi[2] - v.lo[2])) as u32;
        }
        stats.step_ms = t0.elapsed().as_secs_f32() * 1e3;
        stats.shown_ms = shown_ms;
        *world.resource_mut::<GasStats>() = stats;
    }
    for e in gone {
        world.despawn(e);
    }
}

/// The sun's light at the place `p` (voxels) as the grids `levels` have
/// it (each with its cell's edge; the finest first): between the cells
/// of the first whose gas `p` lies among, and all of it where none does.
fn light_at(levels: &[(&Level, i64)], p: [f64; 3]) -> f32 {
    for &(l, cell) in levels {
        // (in its cells, from the middle of its first)
        let q = [0, 1, 2].map(|a| (p[a] - l.origin[a] as f64) / cell as f64 - 0.5);
        if (0..3).any(|a| q[a] < l.lo[a] as f64 - 0.5 || q[a] > l.hi[a] as f64 - 0.5) {
            continue;
        }
        let f = q.map(|v| v.floor());
        let t = [0, 1, 2].map(|a| (q[a] - f[a]) as f32);
        let mut sum = 0f32;
        for k in 0..8usize {
            let c = [0, 1, 2].map(|a| (f[a] as i64 + ((k >> a) & 1) as i64).clamp(0, GAS_DIMS[a] as i64 - 1) as usize);
            let w: f32 = (0..3).map(|a| if (k >> a) & 1 == 1 { t[a] } else { 1.0 - t[a] }).product();
            sum += w * l.lit[at(c[0], c[1], c[2])];
        }
        return sum;
    }
    1.0
}

/// How much of the sun's light gets to each cell of a grid of gas (`ext`:
/// what a metre of each cell hides, [`GAS_DIMS`]; the cells that hold any
/// are `lo..hi`, each `cell_m` wide): layer by layer across the axis the
/// sun stands most along, from the side it is on. A cell has what the
/// cell before it on the way to the sun has, less what that cell takes -
/// and that cell is between four of the layer before, by as much as the
/// sun stands aslant. `outside`: the light that comes to a cell from
/// beyond these cells - what a grid of coarser cells about this one makes
/// of it. (All of it, at first: the foot of a tall plume, in the grid of
/// metre cells that ends twenty metres over the eye, was in full sun
/// under ten metres of its own smoke - and dark in the cells of four
/// metres beside it, the dividing line jumping with the eye.)
fn lit_of(ext: &[f32], lo: [usize; 3], hi: [usize; 3], cell_m: f32, sun: [f32; 3], outside: &dyn Fn([usize; 3]) -> f32) -> Vec<f32> {
    let mut lit = vec![1.0f32; ext.len()];
    if (0..3).any(|a| lo[a] >= hi[a]) {
        return lit;
    }
    let len = (sun[0] * sun[0] + sun[1] * sun[1] + sun[2] * sun[2]).sqrt().max(1e-6);
    let s = sun.map(|c| c / len);
    let a = (0..3).max_by(|&i, &j| s[i].abs().total_cmp(&s[j].abs())).unwrap();
    let (b, c) = ((a + 1) % 3, (a + 2) % 3);
    let toward: isize = if s[a] >= 0.0 { 1 } else { -1 };
    let (sb, sc) = (s[b] / s[a].abs(), s[c] / s[a].abs());
    let takes = cell_m / s[a].abs();
    let cell_of = |pa: usize, pb: usize, pc: usize| {
        let mut p = [0usize; 3];
        (p[a], p[b], p[c]) = (pa, pb, pc);
        p
    };
    let index = |pa: usize, pb: usize, pc: usize| {
        let p = cell_of(pa, pb, pc);
        at(p[0], p[1], p[2])
    };
    // (the cells beside those that hold any are read too, where what is
    // drawn is worked out between one cell and the next: they have what
    // comes from outside)
    let (elo, ehi) = ([0, 1, 2].map(|k| lo[k].saturating_sub(1)), [0, 1, 2].map(|k| (hi[k] + 1).min(GAS_DIMS[k])));
    for z in elo[2]..ehi[2] {
        for y in elo[1]..ehi[1] {
            for x in elo[0]..ehi[0] {
                let p = [x, y, z];
                if (0..3).any(|k| p[k] < lo[k] || p[k] >= hi[k]) {
                    lit[at(x, y, z)] = outside(p);
                }
            }
        }
    }
    let layers: Vec<usize> = if toward > 0 { (lo[a]..hi[a]).rev().collect() } else { (lo[a]..hi[a]).collect() };
    for &la in &layers {
        let before = la as isize + toward;
        let first = before < lo[a] as isize || before >= hi[a] as isize;
        for pc in lo[c]..hi[c] {
            for pb in lo[b]..hi[b] {
                if first {
                    lit[index(la, pb, pc)] = outside(cell_of(la, pb, pc));
                    continue;
                }
                let (fb, fc) = (pb as f32 + sb, pc as f32 + sc);
                let (b0, c0) = (fb.floor(), fc.floor());
                let (tb, tc) = (fb - b0, fc - c0);
                let (mut light, mut thick) = (0f32, 0f32);
                let mut out = -1f32;
                for (db, dc, w) in [(0, 0, (1.0 - tb) * (1.0 - tc)), (1, 0, tb * (1.0 - tc)), (0, 1, (1.0 - tb) * tc), (1, 1, tb * tc)] {
                    let (qb, qc) = (b0 as isize + db, c0 as isize + dc);
                    if qb < lo[b] as isize || qb >= hi[b] as isize || qc < lo[c] as isize || qc >= hi[c] as isize {
                        // (clear of these cells: what comes from outside,
                        // and nothing here to take any)
                        if out < 0.0 {
                            out = outside(cell_of(la, pb, pc));
                        }
                        light += w * out;
                        continue;
                    }
                    let j = index(before as usize, qb as usize, qc as usize);
                    light += w * lit[j];
                    thick += w * ext[j];
                }
                lit[index(la, pb, pc)] = light * (-takes * thick).exp();
            }
        }
    }
    lit
}

/// A layer of a puff's cells across one axis, for the grid it is being
/// gathered into: the cells of that grid it lies in along the axis -
/// `n` of them from `first` (none: it is outside the grid) - and how much
/// of each it takes up; and how much of it is shown for how near the
/// puff's own side it is (`side`).
struct Layer {
    first: usize,
    n: usize,
    part: [f32; 5],
    side: f32,
}

/// The least that shows of what a metre of a cell hides: what its byte
/// rounds to one for. The same for cells of every size.
/// (It was a density, at first, and less for the wider cells: thin smoke
/// was drawn in the cells of four metres and not in those of one, and
/// stopped twenty metres from the eye as at a wall - which jumped four
/// metres when the eye crossed a line.)
const SHOWN_LEAST: f32 = SHOWN_FULL * (0.5 / 255.0) * (0.5 / 255.0);

/// One of the grids that are shown: all there is of every kind of gas in
/// the puffs `puffs`, gathered into cells `cell` voxels wide from the
/// corner `origin` - of each cell how much a metre of what is in it
/// hides, and that times its colour. (The light is worked out after:
/// `lit_of`.)
fn gather_level(cell: i64, origin: [i64; 3], puffs: &[&GasVolume], kinds: &GasKinds) -> (Level, Vec<[f32; 3]>) {
    // Many puffs: gathered a few at a time side by side, and the lots
    // added up. (The grids are gathered side by side already, one to a
    // thread; there are four of them, and more threads than that.)
    let (ext, tint, tlo, thi) = if puffs.len() >= 8 {
        use rayon::prelude::*;
        puffs
            .par_chunks(puffs.len().div_ceil(4))
            .map(|some| gather_some(cell, origin, some, kinds))
            .reduce_with(|mut a, b| {
                a.0.iter_mut().zip(&b.0).for_each(|(a, b)| *a += b);
                a.1.iter_mut().zip(&b.1).for_each(|(a, b)| (0..3).for_each(|k| a[k] += b[k]));
                (a.0, a.1, [0, 1, 2].map(|k| a.2[k].min(b.2[k])), [0, 1, 2].map(|k| a.3[k].max(b.3[k])))
            })
            .unwrap()
    } else {
        gather_some(cell, origin, puffs, kinds)
    };
    // the cells that hold enough to be seen (of those a puff reaches:
    // all 92,000 of each grid were looked at for it, at first, every
    // step of the gas)
    let (mut lo, mut hi) = ([usize::MAX; 3], [0usize; 3]);
    let reach = |a: usize| if tlo[a] < thi[a] { tlo[a] as usize..thi[a] as usize } else { 0..0 };
    for z in reach(2) {
        for y in reach(1) {
            for x in reach(0) {
                if ext[at(x, y, z)] >= SHOWN_LEAST {
                    let c = [x, y, z];
                    for a in 0..3 {
                        lo[a] = lo[a].min(c[a]);
                        hi[a] = hi[a].max(c[a] + 1);
                    }
                }
            }
        }
    }
    if lo[0] == usize::MAX {
        (lo, hi) = ([0; 3], [0; 3]);
    }
    (Level { origin, ext, lit: Vec::new(), lo, hi }, tint)
}

/// What `gather_level` gathers of some puffs: of each cell of the grid
/// how much a metre of what they have put in it hides, and that times
/// its colour; and the cells they reach, each way (from, up to).
#[allow(clippy::type_complexity)]
fn gather_some(cell: i64, origin: [i64; 3], puffs: &[&GasVolume], kinds: &GasKinds) -> (Vec<f32>, Vec<[f32; 3]>, [i64; 3], [i64; 3]) {
    let n = GAS_DIMS[0] * GAS_DIMS[1] * GAS_DIMS[2];
    let far = [0, 1, 2].map(|a| origin[a] + GAS_DIMS[a] as i64 * cell);
    let mut ext: Vec<f32> = vec![0.0; n];
    let mut tint: Vec<[f32; 3]> = vec![[0.0; 3]; n];
    // (the cells any puff reaches, each way)
    let (mut tlo, mut thi) = ([i64::MAX; 3], [i64::MIN; 3]);
    for v in puffs {
        let Some(kind) = kinds.kinds.get(v.kind as usize) else { continue };
        if v.mass <= 0.0 {
            continue;
        }
        // (where the puff's cells that hold any lie, voxels)
        let (plo, phi) = ([0, 1, 2].map(|a| v.origin[a] + v.lo[a] as i64 * v.cell), [0, 1, 2].map(|a| v.origin[a] + v.hi[a] as i64 * v.cell));
        if (0..3).any(|a| phi[a] <= origin[a] || plo[a] >= far[a]) {
            continue;
        }
        for a in 0..3 {
            tlo[a] = tlo[a].min((plo[a] - origin[a]).div_euclid(cell).max(0));
            thi[a] = thi[a].max(((phi[a] - 1 - origin[a]).div_euclid(cell) + 1).min(GAS_DIMS[a] as i64));
        }
        // A puff's cell goes into the cells of this grid it lies in, by
        // how much of each it takes up. (The two are any size to one
        // another: a puff's are a metre or four, this grid's a metre,
        // three, nine or twenty-seven.) Which those are, and how much of
        // each, is the same for every cell of a layer of the puff across
        // an axis: worked out once for each layer, each way.
        // (Worked out for every cell by itself - six divisions and nine
        // more for its parts - gathering the smoke of thirty blasts was
        // 2.5 ms of every step of the simulation, and 11 ms of one.)
        let layers: [Vec<Layer>; 3] = [0, 1, 2].map(|a| {
            (v.lo[a]..v.hi[a])
                .map(|c| {
                    let p = v.origin[a] + c as i64 * v.cell;
                    let (c0, c1) = ((p - origin[a]).div_euclid(cell), (p + v.cell - 1 - origin[a]).div_euclid(cell));
                    let mut l = Layer { first: c0.max(0) as usize, n: 0, part: [0.0; 5], side: c.min(GAS_DIMS[a] - 1 - c).min(4) as f32 / 4.0 };
                    for q in c0.max(0)..=c1.min(GAS_DIMS[a] as i64 - 1).min(c0.max(0) + 4) {
                        let (lo, hi) = (origin[a] + q * cell, origin[a] + (q + 1) * cell);
                        l.part[l.n] = ((p + v.cell).min(hi) - p.max(lo)) as f32 / cell as f32;
                        l.n += 1;
                    }
                    // (`side`: what reaches a puff's own sides is about
                    // to be lost by them: shown the fainter the nearer a
                    // side it is, over four cells. Shown in full, the
                    // thin dust of eight blasts stood in the air as a
                    // box.)
                    l
                })
                .collect()
        });
        let tinted = kind.colour.map(|c| c * kind.thick);
        for z in v.lo[2]..v.hi[2] {
            let lz = &layers[2][z - v.lo[2]];
            for y in v.lo[1]..v.hi[1] {
                let ly = &layers[1][y - v.lo[1]];
                if lz.n == 0 || ly.n == 0 {
                    continue;
                }
                for x in v.lo[0]..v.hi[0] {
                    let r = v.rho[at(x, y, z)];
                    if r <= 0.0 {
                        continue;
                    }
                    let lx = &layers[0][x - v.lo[0]];
                    let r = r * lx.side.min(ly.side).min(lz.side);
                    for kz in 0..lz.n {
                        for ky in 0..ly.n {
                            let (row, share) = (at(0, ly.first + ky, lz.first + kz), r * lz.part[kz] * ly.part[ky]);
                            for kx in 0..lx.n {
                                let (i, r) = (row + lx.first + kx, share * lx.part[kx]);
                                ext[i] += r * kind.thick;
                                for k in 0..3 {
                                    tint[i][k] += r * tinted[k];
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    (ext, tint, tlo, thi)
}

/// How many cells from a cell of this edge (voxels) the gas a cube is
/// drawn by can be: whoever draws them looks at the gas up to a metre and
/// a third from a cube's middle, and reads what a cell says between that
/// cell and the next. (And so many cells about those that hold any are
/// given with them.)
const fn near_cells(cell: i64) -> usize {
    if cell < 32 { 2 } else { 1 }
}

/// What whoever draws the gas is given of a level: as it stands (`now`,
/// with `tint` - what each cell hides times its colour) and as it stood
/// a step of the gases ago (`was`; none: there was no gas then). None if
/// there is nothing in it to see, now or then.
#[allow(clippy::too_many_arguments)]
fn shot_of(
    id: u32,
    cell: i64,
    now: &Level,
    tint: &[[f32; 3]],
    was: Option<&Level>,
    version: u64,
    since: u64,
    over: f32,
    drift: [f32; 3],
) -> Option<GasShot> {
    let n = GAS_DIMS[0] * GAS_DIMS[1] * GAS_DIMS[2];
    let dims = GAS_DIMS.map(|d| d as i64);
    // (where a cell of this grid is in the one of a step ago: the two
    // corners are a whole number of cells apart)
    let shift = was.map(|w| [0, 1, 2].map(|a| (now.origin[a] - w.origin[a]).div_euclid(cell)));
    // the cells that hold any, now or then
    let (mut lo, mut hi) = (now.lo.map(|c| c as i64), now.hi.map(|c| c as i64));
    let mut any = (0..3).all(|a| lo[a] < hi[a]);
    if let (Some(w), Some(shift)) = (was, shift) {
        if (0..3).all(|a| w.lo[a] < w.hi[a]) {
            let (wlo, whi) = ([0, 1, 2].map(|a| (w.lo[a] as i64 - shift[a]).max(0)), [0, 1, 2].map(|a| (w.hi[a] as i64 - shift[a]).min(dims[a])));
            if (0..3).all(|a| wlo[a] < whi[a]) {
                for a in 0..3 {
                    lo[a] = if any { lo[a].min(wlo[a]) } else { wlo[a] };
                    hi[a] = if any { hi[a].max(whi[a]) } else { whi[a] };
                }
                any = true;
            }
        }
    }
    if !any {
        return None;
    }
    // (... and those near them: read too where what is drawn is worked
    // out between one cell and the next, and where a cube is looked for
    // by the gas to one side of it)
    let near = near_cells(cell);
    let lo = [0, 1, 2].map(|a| (lo[a] - near as i64).max(0) as usize);
    let hi = [0, 1, 2].map(|a| (hi[a] + near as i64).min(dims[a]) as usize);
    let enc = |e: f32| ((e.max(0.0) / SHOWN_FULL).sqrt() * 255.0).round().clamp(0.0, 255.0) as u8;
    let byte = |l: f32| (l * 255.0).round().clamp(0.0, 255.0) as u8;
    let mut cells = vec![0u8; n * 4];
    let mut tints = vec![0u8; n * 4];
    // which blocks of four cells each way hold any, or have some beside
    // them
    const BLOCK: usize = 4;
    let blocks = GAS_DIMS.map(|d| d.div_ceil(BLOCK));
    let mut held = vec![false; blocks[0] * blocks[1] * blocks[2]];
    let mut some = false;
    // (the most there is in each cell, now or then, as its byte)
    let mut most = vec![0u8; n];
    for z in lo[2]..hi[2] {
        for y in lo[1]..hi[1] {
            for x in lo[0]..hi[0] {
                let i = at(x, y, z);
                let (e, l) = (now.ext[i], now.lit[i]);
                // (as it was a step ago, at the same place in the world -
                // or, where the grid of a step ago did not reach, as it
                // is)
                let (e0, l0) = match (was, shift) {
                    (Some(w), Some(s)) => {
                        let q = [x as i64 + s[0], y as i64 + s[1], z as i64 + s[2]];
                        if (0..3).all(|a| q[a] >= 0 && q[a] < dims[a]) {
                            let j = at(q[0] as usize, q[1] as usize, q[2] as usize);
                            (w.ext[j], w.lit[j])
                        } else {
                            (e, l)
                        }
                    }
                    _ => (0.0, l),
                };
                let (b, b0) = (enc(e), enc(e0));
                cells[4 * i..4 * i + 4].copy_from_slice(&[b, byte(l), b0, byte(if b0 > 0 { l0 } else { l })]);
                if b > 0 {
                    let t = tint[i];
                    for k in 0..3 {
                        tints[4 * i + k] = byte(t[k] / e);
                    }
                }
                if b > 0 || b0 > 0 {
                    some = true;
                    most[i] = b.max(b0);
                    let c = [x, y, z];
                    let (b0, b1) = ([0, 1, 2].map(|a| c[a].saturating_sub(near) / BLOCK), [0, 1, 2].map(|a| ((c[a] + near).min(GAS_DIMS[a] - 1)) / BLOCK));
                    for bz in b0[2]..=b1[2] {
                        for by in b0[1]..=b1[1] {
                            for bx in b0[0]..=b1[0] {
                                held[bx + blocks[0] * (by + blocks[1] * bz)] = true;
                            }
                        }
                    }
                }
            }
        }
    }
    if !some {
        return None;
    }
    // The most there is within `near` cells of each: along one axis
    // after another.
    let step = [1, GAS_DIMS[0], GAS_DIMS[0] * GAS_DIMS[1]];
    for a in 0..3 {
        let from = most.clone();
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let (i, c) = (at(x, y, z), [x, y, z][a]);
                    let mut m = from[i];
                    for k in 1..=near {
                        if c >= lo[a] + k {
                            m = m.max(from[i - k * step[a]]);
                        }
                        if c + k < hi[a] {
                            m = m.max(from[i + k * step[a]]);
                        }
                    }
                    most[i] = m;
                }
            }
        }
    }
    // A cell that holds none has the colour of those beside it that do:
    // what is drawn is worked out between one cell and the next, and the
    // edge of a puff is not to go dark for it. (And it is told how much
    // there is near it, and whether a ray may pass its block by.)
    for z in lo[2]..hi[2] {
        for y in lo[1]..hi[1] {
            for x in lo[0]..hi[0] {
                let i = at(x, y, z);
                tints[4 * i + 3] = if held[x / BLOCK + blocks[0] * (y / BLOCK + blocks[1] * (z / BLOCK))] { most[i].max(1) } else { 0 };
                if cells[4 * i] > 0 || tints[4 * i + 3] == 0 {
                    continue;
                }
                let (mut sum, mut all) = ([0f32; 3], 0f32);
                for nz in z.saturating_sub(1)..(z + 2).min(GAS_DIMS[2]) {
                    for ny in y.saturating_sub(1)..(y + 2).min(GAS_DIMS[1]) {
                        for nx in x.saturating_sub(1)..(x + 2).min(GAS_DIMS[0]) {
                            let j = at(nx, ny, nz);
                            if cells[4 * j] > 0 {
                                let w = now.ext[j];
                                all += w;
                                for k in 0..3 {
                                    sum[k] += tint[j][k];
                                }
                            }
                        }
                    }
                }
                if all > 0.0 {
                    for k in 0..3 {
                        tints[4 * i + k] = byte(sum[k] / all);
                    }
                } else {
                    // (the last of something, with nothing left beside
                    // it: no colour is known for it - a grey)
                    tints[4 * i..4 * i + 3].copy_from_slice(&[90, 86, 80]);
                }
            }
        }
    }
    Some(GasShot {
        id,
        origin: now.origin,
        cell,
        dims: GAS_DIMS.map(|d| d as u32),
        lo: lo.map(|c| c as u32),
        hi: hi.map(|c| c as u32),
        version,
        since,
        over,
        drift,
        cells: cells.into(),
        tints: tints.into(),
    })
}

fn extract(world: &mut World) {
    let mut out = world.resource_mut::<SnapshotOut>();
    let volumes = world.read::<GasVolume>();
    let mut shown = world.resource_mut::<Shown>();
    if volumes.is_empty() {
        out.0.gases.clear();
        *shown = Shown::default();
        return;
    }
    // (late, and another step to follow at once: what was shown last
    // stands - see `GasHurry`)
    if world.resource::<GasHurry>().0 && !shown.now.is_empty() {
        out.0.gases.clone_from(&shown.shots);
        return;
    }
    let t0 = std::time::Instant::now();
    let puffs: Vec<&GasVolume> = volumes.iter().map(|(_, v)| v).collect();
    // about the eye - or, if nobody has said where that is, about the
    // middle of the gas there is
    let eye = world.resource::<GasEye>().0.unwrap_or_else(|| {
        let (mut sum, mut all) = ([0f64; 3], 0f64);
        for v in &puffs {
            let (m, w) = (v.middle(), (v.mass * v.cell_m().powi(3)) as f64);
            for a in 0..3 {
                sum[a] += m[a] * w;
            }
            all += w;
        }
        sum.map(|c| c / all.max(1e-9))
    });
    // (a grid's corner is a whole number of four of its cells: it moves
    // with the eye in steps, and its cells stay where they are in the
    // world. What is drawn of a grid is what lies within four cells less
    // than half of it from the eye itself, which is in it wherever in
    // its step the eye stands: whoever draws it goes by that, not by
    // where the grid's sides happen to be.)
    let corner = |cell: i64| -> [i64; 3] {
        let step = 4 * cell;
        [0, 1, 2].map(|a| (eye[a] / step as f64).floor() as i64 * step - (GAS_DIMS[a] as i64 / 2) * cell)
    };
    // (the same puffs as last time, the eye where it was: the same grids)
    let mut key = puffs.len() as u64;
    for v in &puffs {
        key = (key.rotate_left(9) ^ v.version).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ v.origin[1] as u64;
    }
    let mut corners = 0x51u64;
    for &cell in &SHOWN_CELLS {
        for c in corner(cell) {
            corners = (corners.rotate_left(13) ^ c as u64).wrapping_mul(0x517C_C1B7_2722_0A95);
        }
    }
    if shown.puffs == key && shown.corners == corners && !shown.now.is_empty() {
        out.0.gases.clone_from(&shown.shots);
        return;
    }
    let kinds = world.resource::<GasKinds>();
    let sun = world.resource::<GasSun>().0;
    let wind = world.resource::<GasWind>().0;
    let time = *world.resource::<Time>();
    let every = world.resource::<Every>().0;
    // (diagnostic: LV_GAS_LEVELS=<bits> shows only those of the grids -
    // 1 the finest, 2 the next, and so on)
    let levels: usize = std::env::var("LV_GAS_LEVELS").ok().and_then(|v| v.parse().ok()).unwrap_or(15);
    let (kinds, puffs): (&GasKinds, &[&GasVolume]) = (&kinds, &puffs);
    let mut made: Vec<(Level, Vec<[f32; 3]>)> = {
        use rayon::prelude::*;
        (0..SHOWN_CELLS.len())
            .into_par_iter()
            .map(|g| {
                let none: &[&GasVolume] = &[];
                gather_level(SHOWN_CELLS[g], corner(SHOWN_CELLS[g]), if (levels >> g) & 1 == 1 { puffs } else { none }, kinds)
            })
            .collect()
    };
    // The light, from the coarsest grid in: what comes to a grid from
    // beyond its cells is what the coarser ones make of it.
    for g in (0..made.len()).rev() {
        let (inner, outer) = made.split_at_mut(g + 1);
        let l = &mut inner[g].0;
        let outer: Vec<(&Level, i64)> = outer.iter().zip(&SHOWN_CELLS[g + 1..]).map(|(m, &c)| (&m.0, c)).collect();
        let (origin, cell) = (l.origin, SHOWN_CELLS[g]);
        let outside = |c: [usize; 3]| light_at(&outer, [0, 1, 2].map(|a| origin[a] as f64 + (c[a] as f64 + 0.5) * cell as f64));
        l.lit = lit_of(&l.ext, l.lo, l.hi, cell as f32 * VOXEL_M, sun, &outside);
    }
    // How it is carried along: with the wind as far as its kinds take
    // that on, and up or down as they go once cold - each kind by how
    // much there is of it.
    let (mut carried, mut all) = ([0f32; 3], 0f32);
    for v in puffs {
        if let Some(k) = kinds.kinds.get(v.kind as usize) {
            let m = v.mass * v.cell_m().powi(3) * k.thick;
            carried = [carried[0] + m * wind[0] * k.drift, carried[1] + m * (wind[1] * k.drift - k.settle), carried[2] + m * wind[2] * k.drift];
            all += m;
        }
    }
    let drift = carried.map(|c| c / all.max(1e-9));
    // (the gas itself has moved on, or only the eye? With the eye alone,
    // what is shown is the same two states from other corners.)
    if shown.puffs != key {
        shown.was = std::mem::take(&mut shown.now);
        shown.since = time.step;
    }
    let (levels_now, tints): (Vec<Level>, Vec<Vec<[f32; 3]>>) = made.into_iter().unzip();
    shown.now = levels_now;
    let over = time.dt * every as f32;
    let since = shown.since;
    let version = key ^ corners.rotate_left(17);
    let shots: Vec<Option<GasShot>> = {
        use rayon::prelude::*;
        let (now, was) = (&shown.now, &shown.was);
        (0..now.len())
            .into_par_iter()
            .map(|g| shot_of(g as u32, SHOWN_CELLS[g], &now[g], &tints[g], was.get(g), version.wrapping_add(g as u64), since, over, drift))
            .collect()
    };
    shown.shots = shots.into_iter().flatten().collect();
    shown.puffs = key;
    shown.corners = corners;
    out.0.gases.clone_from(&shown.shots);
    world.resource_mut::<GasStats>().shown_ms = t0.elapsed().as_secs_f32() * 1e3;
}

/// The edge of the cells (voxels) for something `radius_m` across its
/// half: a metre, unless it is more than sixteen metres across its half -
/// then four. (What is drawn is finer than either: cubes of a quarter of
/// a metre, worked out between the cells.)
fn cell_for(radius_m: f32) -> i64 {
    let want = radius_m / 16.0 / VOXEL_M;
    *CELLS.iter().find(|&&c| c as f32 >= want).unwrap_or(&CELLS[CELLS.len() - 1])
}

/// Let `cubic_m` cubic metres of the gas `kind` (at density 1) out at
/// `at` (metres), within `radius_m` of it, as hot as `heat` (0..1). It
/// joins a puff of its kind that is there already, or is a new one.
pub fn emit(world: &mut World, kind: u32, at: DVec3, cubic_m: f32, radius_m: f32, heat: f32) {
    if !world.has_resource::<GasKinds>() || world.resource::<GasKinds>().kinds.len() <= kind as usize || cubic_m <= 0.0 {
        return;
    }
    let p = [at.x, at.y, at.z].map(|m| m / VOXEL_M as f64);
    let cell = cell_for(radius_m);
    let put = |v: &mut GasVolume, world: &World| {
        let cm = v.cell_m();
        let voxels = world.resource::<WorldVoxels>();
        v.add(p, cubic_m / (cm * cm * cm), radius_m / cm, heat, &voxels);
    };
    {
        let mut volumes = world.write::<GasVolume>();
        // one of its kind it is well inside of, of cells the size it
        // would have had to itself: all of what is let out, and four
        // cells more, within its grid.
        // (The middle of it four cells within, at first: a second blast
        // fifteen or twenty metres from the first was let out into the
        // first one's grid with a third of its ball past the side - cut
        // off flat there, and what was left of it in the cells that are
        // shown faintly because the side is about to lose them.)
        // (Below it, no more than a grid of its own would have had: a
        // puff's place is a quarter of the way up its grid.)
        let need = ((radius_m / (cell as f32 * VOXEL_M)).ceil() as usize + 4).min(GAS_DIMS[1] / 3);
        let under = need.min(GAS_DIMS[1] / 4);
        let near = volumes.iter_mut().find(|(_, v)| {
            v.kind == kind
                && v.cell == cell
                && !v.going
                && v.cell_of(p).is_some_and(|c| {
                    (0..3).all(|a| c[a] >= if a == 1 { under } else { need } && c[a] + need < GAS_DIMS[a])
                })
        });
        if let Some((_, v)) = near {
            put(v, world);
            return;
        }
    }
    // A new one. If there are as many as there may be, the thinnest of
    // them is let go: it fades out over a second (`GasVolume::going`).
    // (It was taken out on the spot, at first - whatever was to be seen
    // of it gone in one frame at the new blast - and the thinnest by its
    // cells, so that a wide thin puff of four-metre cells counted for
    // less than a small thick one.) A few puffs over the count are on
    // their way out at any time; past those, the thinnest of them does
    // go at once.
    let (thinnest, spare) = {
        let volumes = world.read::<GasVolume>();
        let by_gas = |a: &(Entity, &GasVolume), b: &(Entity, &GasVolume)| {
            (a.1.mass * a.1.cell_m().powi(3)).total_cmp(&(b.1.mass * b.1.cell_m().powi(3)))
        };
        let staying = volumes.iter().filter(|(_, v)| !v.going).count();
        let thinnest =
            (staying >= MAX_GAS).then(|| volumes.iter().filter(|(_, v)| !v.going).min_by(by_gas).map(|(e, _)| e)).flatten();
        let spare = (volumes.len() >= MAX_GAS + MAX_GOING)
            .then(|| volumes.iter().filter(|(_, v)| v.going).min_by(by_gas).map(|(e, _)| e))
            .flatten();
        (thinnest, spare)
    };
    if let Some(e) = thinnest {
        if let Some(v) = world.write::<GasVolume>().get_mut(e) {
            v.going = true;
        }
    }
    if let Some(e) = spare {
        world.despawn(e);
    }
    let mut v = GasVolume::about(kind, p, cell);
    put(&mut v, world);
    if v.mass > 0.0 {
        world.spawn((v,));
    }
}

/// The world's voxels `lo..=hi` are no longer what they were: the gases
/// ask again what is in their way there.
pub fn world_changed(world: &World, lo: [i64; 3], hi: [i64; 3]) {
    if !world.has_resource::<GasKinds>() {
        return;
    }
    let mut volumes = world.write::<GasVolume>();
    for (_, v) in volumes.iter_mut() {
        v.forget(lo, hi);
    }
}
