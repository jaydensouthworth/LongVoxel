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
//! but a few grids about the eye that all the puffs of a kind are
//! gathered into - cells of a metre near it, of four and of sixteen
//! further off: however many plumes stand on a mountainside, whoever
//! draws them walks a ray through no more than those.

use crate::app::{Plugin, Sim, StepSet, Time};
use crate::ecs::{Entity, World};
use crate::runner::SnapshotOut;
use crate::voxels::WorldVoxels;
use crate::VOXEL_M;
use glam::DVec3;
use std::sync::Arc;

/// Cells to a puff's grid (x, y, z).
pub const GAS_DIMS: [usize; 3] = [48, 40, 48];
/// Puffs there may be at once: a new one past that takes the place of
/// the thinnest.
pub const MAX_GAS: usize = 128;
/// What is shown of them is no more than this many grids ([`GasShot`]),
/// and of each kind of gas three: one of cells a metre wide about the
/// eye, one of four metres about that, one of sixteen about that.
pub const MAX_SHOWN: usize = 8;
const SHOWN_CELLS: [i64; 3] = [16, 64, 256];
/// The density a byte of what is shown stands for at 255, and the least
/// that is shown at all.
pub const SHOWN_FULL: f32 = 4.0;
pub const SHOWN_LEAST: f32 = 0.012;

/// Less than this in a cell is none (and is not sent where there is
/// none).
const THIN: f32 = 1e-3;

/// A cell being asked about (see `GasVolume::open`), and the most that
/// are in one step of one puff.
const ASKED: u8 = 3;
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
    /// The share of it lost a second.
    pub fade: f32,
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

/// What was last shown, and of what state of the puffs.
#[derive(Default)]
struct Shown {
    key: u64,
    shots: Vec<GasShot>,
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
}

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
    /// What is known of each cell: 0 nothing yet, 1 open, 2 filled by
    /// the world.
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
        let mut asked: Vec<usize> = into.iter().copied().filter(|&i| self.open[i] == 0).collect();
        if asked.len() > ASK_AT_ONCE {
            asked.select_nth_unstable_by(ASK_AT_ONCE, |&a, &b| middle(a).total_cmp(&middle(b)));
            asked.truncate(ASK_AT_ONCE);
        }
        self.learn(&asked, voxels);
        into.retain(|&i| self.open[i] == 1);
        if into.is_empty() {
            return 0.0;
        }
        let each = amount / into.len() as f32;
        for &i in &into {
            self.rho[i] += each;
            self.heat[i] += each * heat.clamp(0.0, 1.0);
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
    /// what was known of the cells there is asked again.
    pub fn forget(&mut self, lo: [i64; 3], hi: [i64; 3]) {
        let a = [0, 1, 2].map(|k| ((lo[k] - self.origin[k]).div_euclid(self.cell)).clamp(0, GAS_DIMS[k] as i64) as usize);
        let b = [0, 1, 2].map(|k| ((hi[k] - self.origin[k]).div_euclid(self.cell) + 1).clamp(0, GAS_DIMS[k] as i64) as usize);
        for z in a[2]..b[2] {
            for y in a[1]..b[1] {
                for x in a[0]..b[0] {
                    self.open[at(x, y, z)] = 0;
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
        // the world has changed about them). No more than a few thousand
        // are asked about in a step - the rest are taken as closed until
        // the next, and the gas is a step later getting there.
        let step = [1, GAS_DIMS[0], GAS_DIMS[0] * GAS_DIMS[1]];
        let mut asked: Vec<usize> = Vec::new();
        'ask: for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let i = at(x, y, z);
                    self.moved[i] = [0.0; 2];
                    if self.rho[i] <= 0.0 {
                        continue;
                    }
                    let c = [x, y, z];
                    if self.open[i] == 0 {
                        self.open[i] = ASKED;
                        asked.push(i);
                    }
                    for a in 0..3 {
                        for j in [(c[a] > 0).then(|| i - step[a]), (c[a] + 1 < GAS_DIMS[a]).then(|| i + step[a])].into_iter().flatten() {
                            if self.open[j] == 0 {
                                self.open[j] = ASKED;
                                asked.push(j);
                            }
                        }
                    }
                    if asked.len() >= ASK_MOST {
                        break 'ask;
                    }
                }
            }
        }
        if !asked.is_empty() {
            self.learn(&asked, voxels);
            // (and the cells the loop above did not come to)
            for z in lo[2]..hi[2] {
                for y in lo[1]..hi[1] {
                    for x in lo[0]..hi[0] {
                        let i = at(x, y, z);
                        self.moved[i] = [0.0; 2];
                        // (gas where the world has closed in is gone)
                        if self.open[i] == 2 && self.rho[i] > 0.0 {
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
                    if self.open[i] != 1 {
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
                            if self.open[j] != 1 {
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
                                if self.open[k] == 1 { self.rho[k] } else { r }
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
                            if rj <= 0.0 && f < THIN {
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
                        if self.open[j] != 1 {
                            continue;
                        }
                        let rj = self.rho[j];
                        if r <= 0.0 && rj <= 0.0 {
                            continue;
                        }
                        let k = (k0 + k1 * r.max(rj)).min(k_most);
                        let f = k * (r - rj);
                        if (r <= 0.0 || rj <= 0.0) && f.abs() < THIN {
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
        let (keep, warm) = ((-kind.fade * dt).exp(), (-kind.cool * dt).exp());
        let (mut nlo, mut nhi) = ([usize::MAX; 3], [0usize; 3]);
        let mut mass = 0f32;
        for l in &mut self.layers {
            l.iter_mut().for_each(|m| *m = 0.0);
        }
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let i = at(x, y, z);
                    let mut r = (self.rho[i] + self.moved[i][0]).max(0.0) * keep;
                    let mut h = (self.heat[i] + self.moved[i][1]).max(0.0) * keep * warm;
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
    /// few cells of one side, the grid is shifted that way by as many
    /// whole cells as hold next to nothing on the other (a puff that
    /// rises leaves a thin tail, which is let go).
    fn follow(&mut self) {
        if self.mass <= 0.0 {
            return;
        }
        const MOST: usize = 10;
        let spare = 0.015 * self.mass;
        let mut by = [0isize; 3];
        for a in 0..3 {
            let n = GAS_DIMS[a];
            // (how many layers from one end hold no more than can be
            // spared)
            let few = |from_low: bool| -> usize {
                let mut sum = 0f32;
                (0..MOST)
                    .take_while(|&k| {
                        sum += self.layers[a][if from_low { k } else { n - 1 - k }];
                        sum <= spare
                    })
                    .count()
            };
            let (near_high, near_low) = (n - self.hi[a] < 4, self.lo[a] < 4);
            if near_high && !near_low || near_high && self.layers[a][..4].iter().sum::<f32>() <= spare {
                by[a] = few(true) as isize;
            } else if near_low && self.layers[a][n - 4..].iter().sum::<f32>() <= spare {
                by[a] = -(few(false) as isize);
            }
            if by[a].abs() < 2 {
                by[a] = 0;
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
/// about the eye that the puffs of a kind are gathered into.
#[derive(Clone, Debug)]
pub struct GasShot {
    /// The same from step to step for the same grid (a kind's, of cells
    /// one size).
    pub id: u32,
    pub kind: u32,
    pub colour: [f32; 3],
    pub thick: f32,
    /// The grid's low corner (voxels), a cell's edge (voxels), and how
    /// many cells it is ([`GAS_DIMS`]).
    pub origin: [i64; 3],
    pub cell: i64,
    pub dims: [u32; 3],
    /// The cells that hold any and those beside them: from `lo` up to
    /// (not including) `hi`.
    pub lo: [u32; 3],
    pub hi: [u32; 3],
    /// The box (voxels) a grid of finer cells shows: that stretch of a
    /// ray through this one is to be left out.
    pub inner: Option<([i64; 3], [i64; 3])>,
    /// Changes when the cells have.
    pub version: u64,
    /// Four bytes a cell, `x + dims.x (y + dims.y z)`: the square root of
    /// its density over [`SHOWN_FULL`], how much of the sun's light
    /// reaches it through the rest of the puff (each times 255), 255 if
    /// it or a cell beside it holds any, and the most (as the first) that
    /// it or any cell beside it holds.
    pub cells: Arc<[u8]>,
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
        *world.resource_mut::<GasStats>() = stats;
    }
    for e in gone {
        world.despawn(e);
    }
}

/// How much of the sun's light gets to each cell of a grid of gas
/// (`rho`, [`GAS_DIMS`]; the cells that hold any are `lo..hi`), for a gas
/// each cell of which at density 1 takes `takes` of it (an exponent):
/// layer by layer across the axis the sun stands most along, from the
/// side it is on. A cell has what the cell before it on the way to the
/// sun has, less what that cell takes - and that cell is between four of
/// the layer before, by as much as the sun stands aslant.
fn lit_of(rho: &[f32], lo: [usize; 3], hi: [usize; 3], takes: f32, sun: [f32; 3]) -> Vec<f32> {
    let mut lit = vec![1.0f32; rho.len()];
    let len = (sun[0] * sun[0] + sun[1] * sun[1] + sun[2] * sun[2]).sqrt().max(1e-6);
    let s = sun.map(|c| c / len);
    let a = (0..3).max_by(|&i, &j| s[i].abs().total_cmp(&s[j].abs())).unwrap();
    let (b, c) = ((a + 1) % 3, (a + 2) % 3);
    let toward: isize = if s[a] >= 0.0 { 1 } else { -1 };
    let (sb, sc) = (s[b] / s[a].abs(), s[c] / s[a].abs());
    let takes = takes / s[a].abs();
    let index = |pa: usize, pb: usize, pc: usize| {
        let mut p = [0usize; 3];
        (p[a], p[b], p[c]) = (pa, pb, pc);
        at(p[0], p[1], p[2])
    };
    let layers: Vec<usize> = if toward > 0 { (lo[a]..hi[a]).rev().collect() } else { (lo[a]..hi[a]).collect() };
    for &la in &layers {
        let before = la as isize + toward;
        if before < lo[a] as isize || before >= hi[a] as isize {
            continue;
        }
        for pc in lo[c]..hi[c] {
            for pb in lo[b]..hi[b] {
                let (fb, fc) = (pb as f32 + sb, pc as f32 + sc);
                let (b0, c0) = (fb.floor(), fc.floor());
                let (tb, tc) = (fb - b0, fc - c0);
                let (mut light, mut thick) = (0f32, 0f32);
                for (db, dc, w) in [(0, 0, (1.0 - tb) * (1.0 - tc)), (1, 0, tb * (1.0 - tc)), (0, 1, (1.0 - tb) * tc), (1, 1, tb * tc)] {
                    let (qb, qc) = (b0 as isize + db, c0 as isize + dc);
                    if qb < lo[b] as isize || qb >= hi[b] as isize || qc < lo[c] as isize || qc >= hi[c] as isize {
                        // (clear of the gas: all the light, and nothing
                        // to take any)
                        light += w;
                        continue;
                    }
                    let j = index(before as usize, qb as usize, qc as usize);
                    light += w * lit[j];
                    thick += w * rho[j];
                }
                lit[index(la, pb, pc)] = light * (-takes * thick).exp();
            }
        }
    }
    lit
}

/// One of the grids that is shown: all there is of the gas `kind` in the
/// puffs `puffs`, gathered into cells `cell` voxels wide from the corner
/// `origin`. `inner`: the box (voxels) that a grid of finer cells shows -
/// said to whoever draws this one, who leaves that stretch of a ray out
/// (the gas in it is gathered here all the same: a cell half in that box
/// is then as thick as the cells beside it, and there is no seam along
/// the box's sides). None if nothing in it is thick enough to be seen.
fn gather(
    id: u32,
    kind: u32,
    of: &GasKind,
    cell: i64,
    origin: [i64; 3],
    puffs: &[&GasVolume],
    inner: Option<([i64; 3], [i64; 3])>,
    sun: [f32; 3],
) -> Option<GasShot> {
    let n = GAS_DIMS[0] * GAS_DIMS[1] * GAS_DIMS[2];
    let far = [0, 1, 2].map(|a| origin[a] + GAS_DIMS[a] as i64 * cell);
    let mut rho: Vec<f32> = Vec::new();
    let mut version = (origin[0] as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (origin[1] as u64).rotate_left(21) ^ (origin[2] as u64).rotate_left(42);
    for v in puffs {
        if v.kind != kind || v.mass <= 0.0 {
            continue;
        }
        // (where the puff's cells that hold any lie, voxels)
        let (plo, phi) = ([0, 1, 2].map(|a| v.origin[a] + v.lo[a] as i64 * v.cell), [0, 1, 2].map(|a| v.origin[a] + v.hi[a] as i64 * v.cell));
        if (0..3).any(|a| phi[a] <= origin[a] || plo[a] >= far[a]) {
            continue;
        }
        version = (version.rotate_left(7) ^ v.version).wrapping_mul(0x517C_C1B7_2722_0A95) ^ (v.origin[1] as u64);
        if rho.is_empty() {
            rho = vec![0.0; n];
        }
        // a puff's cell goes into the cell of this grid it is in - or,
        // if it is the larger, into every one it covers
        let share = if v.cell < cell { ((v.cell as f32) / cell as f32).powi(3) } else { 1.0 };
        let wide = (v.cell / cell).max(1) as usize;
        for z in v.lo[2]..v.hi[2] {
            for y in v.lo[1]..v.hi[1] {
                for x in v.lo[0]..v.hi[0] {
                    let r = v.rho[at(x, y, z)];
                    if r <= 0.0 {
                        continue;
                    }
                    let p = [v.origin[0] + x as i64 * v.cell, v.origin[1] + y as i64 * v.cell, v.origin[2] + z as i64 * v.cell];
                    // (What reaches a puff's own sides is about to be
                    // lost by them: shown the fainter the nearer a side
                    // it is, over four cells. Shown in full, the thin
                    // dust of eight blasts stood in the air as a box.)
                    let edge = [x, y, z]
                        .iter()
                        .zip(GAS_DIMS)
                        .map(|(&c, n)| c.min(n - 1 - c))
                        .min()
                        .unwrap();
                    let r = r * (edge as f32 / 4.0).min(1.0);
                    let c = [0, 1, 2].map(|a| (p[a] - origin[a]).div_euclid(cell));
                    if wide == 1 {
                        if (0..3).all(|a| c[a] >= 0 && (c[a] as usize) < GAS_DIMS[a]) {
                            rho[at(c[0] as usize, c[1] as usize, c[2] as usize)] += r * share;
                        }
                        continue;
                    }
                    for dz in 0..wide as i64 {
                        for dy in 0..wide as i64 {
                            for dx in 0..wide as i64 {
                                let q = [c[0] + dx, c[1] + dy, c[2] + dz];
                                if (0..3).all(|a| q[a] >= 0 && (q[a] as usize) < GAS_DIMS[a]) {
                                    rho[at(q[0] as usize, q[1] as usize, q[2] as usize)] += r;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if rho.is_empty() {
        return None;
    }
    // What is thick enough to be seen: the wider the cell, the less it
    // takes - a ray goes further through it. (The same least for cells
    // of every size, and thin smoke that showed in the cells of a metre
    // was gone in those of four, where it lay in patches: the smoke
    // stopped at the sides of the finest grid as at a wall.)
    let least = SHOWN_LEAST * 16.0 / cell as f32;
    // the cells thick enough to be seen
    let (mut lo, mut hi) = ([usize::MAX; 3], [0usize; 3]);
    for z in 0..GAS_DIMS[2] {
        for y in 0..GAS_DIMS[1] {
            for x in 0..GAS_DIMS[0] {
                if rho[at(x, y, z)] >= least {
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
        return None;
    }
    let lit = lit_of(&rho, lo, hi, of.thick * cell as f32 * VOXEL_M, sun);
    // (the cells beside those are read too, where what is drawn is worked
    // out between one cell and the next: they are given all the light,
    // so that the gas is not dark at its edge)
    let (elo, ehi) = ([0, 1, 2].map(|a| lo[a].saturating_sub(1)), [0, 1, 2].map(|a| (hi[a] + 1).min(GAS_DIMS[a])));
    let mut bytes = vec![0u8; n * 4];
    for z in elo[2]..ehi[2] {
        for y in elo[1]..ehi[1] {
            for x in elo[0]..ehi[0] {
                bytes[4 * at(x, y, z) + 1] = 255;
            }
        }
    }
    for z in lo[2]..hi[2] {
        for y in lo[1]..hi[1] {
            for x in lo[0]..hi[0] {
                let i = at(x, y, z);
                bytes[4 * i + 1] = (lit[i] * 255.0).round().clamp(0.0, 255.0) as u8;
                if rho[i] >= least {
                    // (the thinnest that shows is a step of the byte)
                    bytes[4 * i] = ((rho[i] / SHOWN_FULL).sqrt() * 255.0).round().clamp(1.0, 255.0) as u8;
                    // ... and it and the cells beside it are marked as
                    // having some near
                    // (... and with the most that any of them holds:
                    // what is worked out between this cell and the
                    // next is no more than that)
                    let most = bytes[4 * i];
                    for nz in z.saturating_sub(1)..(z + 2).min(GAS_DIMS[2]) {
                        for ny in y.saturating_sub(1)..(y + 2).min(GAS_DIMS[1]) {
                            for nx in x.saturating_sub(1)..(x + 2).min(GAS_DIMS[0]) {
                                let j = 4 * at(nx, ny, nz);
                                bytes[j + 2] = 255;
                                bytes[j + 3] = bytes[j + 3].max(most);
                            }
                        }
                    }
                }
            }
        }
    }
    Some(GasShot {
        id,
        kind,
        colour: of.colour,
        thick: of.thick,
        origin,
        cell,
        dims: GAS_DIMS.map(|d| d as u32),
        lo: elo.map(|c| c as u32),
        hi: ehi.map(|c| c as u32),
        inner,
        version,
        cells: bytes.into(),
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
    // world)
    let corner = |cell: i64| -> [i64; 3] {
        let step = 4 * cell;
        [0, 1, 2].map(|a| (eye[a] / step as f64).floor() as i64 * step - (GAS_DIMS[a] as i64 / 2) * cell)
    };
    // (the same puffs as last time, the eye where it was: the same grids)
    let mut key = puffs.len() as u64;
    for v in &puffs {
        key = (key.rotate_left(9) ^ v.version).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ v.origin[1] as u64;
    }
    for &cell in &SHOWN_CELLS {
        for c in corner(cell) {
            key = (key.rotate_left(13) ^ c as u64).wrapping_mul(0x517C_C1B7_2722_0A95);
        }
    }
    if shown.key == key && !shown.shots.is_empty() {
        out.0.gases.clone_from(&shown.shots);
        return;
    }
    let kinds = world.resource::<GasKinds>();
    let sun = world.resource::<GasSun>().0;
    // the kinds there are any of, the most of first
    let mut of_kind: Vec<(u32, f32)> = Vec::new();
    for v in &puffs {
        let m = v.mass * v.cell_m().powi(3);
        match of_kind.iter_mut().find(|(k, _)| *k == v.kind) {
            Some((_, all)) => *all += m,
            None => of_kind.push((v.kind, m)),
        }
    }
    of_kind.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut wanted: Vec<(u32, usize)> = Vec::new();
    // (diagnostic: LV_GAS_LEVELS=<bits> shows only those of the grids -
    // 1 the finest, 2 the next, 4 the coarsest)
    let levels: usize = std::env::var("LV_GAS_LEVELS").ok().and_then(|v| v.parse().ok()).unwrap_or(7);
    for &(k, _) in &of_kind {
        for level in 0..SHOWN_CELLS.len() {
            if (levels >> level) & 1 == 1 {
                wanted.push((k, level));
            }
        }
    }
    let shots: Vec<Option<GasShot>> = {
        use rayon::prelude::*;
        let (kinds, puffs): (&GasKinds, &[&GasVolume]) = (&kinds, &puffs);
        wanted
            .par_iter()
            .map(|&(k, level)| {
                let of = kinds.kinds.get(k as usize)?;
                let cell = SHOWN_CELLS[level];
                // (what the grid of finer cells within this one shows)
                let but = (level > 0).then(|| {
                    let (c, o) = (SHOWN_CELLS[level - 1], corner(SHOWN_CELLS[level - 1]));
                    (o, [0, 1, 2].map(|a| o[a] + GAS_DIMS[a] as i64 * c))
                });
                gather(k * 4 + level as u32, k, of, cell, corner(cell), puffs, but, sun)
            })
            .collect()
    };
    shown.shots = shots.into_iter().flatten().take(MAX_SHOWN).collect();
    shown.key = key;
    out.0.gases.clone_from(&shown.shots);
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
        // would have had to itself
        let near = volumes.iter_mut().find(|(_, v)| {
            v.kind == kind
                && v.cell == cell
                && v.cell_of(p).is_some_and(|c| (0..3).all(|a| c[a] >= 4 && c[a] + 4 < GAS_DIMS[a]))
        });
        if let Some((_, v)) = near {
            put(v, world);
            return;
        }
    }
    // a new one - in the place of the thinnest, if there are as many as
    // there may be
    let thinnest = {
        let volumes = world.read::<GasVolume>();
        (volumes.len() >= MAX_GAS)
            .then(|| volumes.iter().min_by(|a, b| a.1.mass.total_cmp(&b.1.mass)).map(|(e, _)| e))
            .flatten()
    };
    if let Some(e) = thinnest {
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
