//! Water that runs as a body.
//!
//! [`crate::fluid`] moves a liquid a voxel at a time: right for what is
//! poured from a bucket, and for a pit beside a lake. A shore blown out, a
//! river, a valley filling - those are millions of voxels a second, and no
//! one voxel of them matters. Here a liquid lying on the ground is a
//! **sheet**: over each cell of ground (a metre square, as set) a
//! column of it, so deep. What is kept is each column's depth and how
//! much is passing through each of the faces between it and its
//! neighbours (pipes between columns: Mei, Decaudin and Hu's, of
//! O'Brien and Hodgins'): a step pushes what is in each pipe by how much
//! higher the surface stands at one end than at the other, and moves the
//! liquid by what the pipes carry. What a pipe carries has a sign and is
//! kept from step to step, so a slope the other way slows a flow, stops
//! it, and turns it: the sheet has the weight of what is moving in it,
//! and a wave on it travels (at the square root of gravity times its
//! depth, as on any shallow water). Nothing is lost or made by it; it
//! finds its level, runs downhill, pools, sloshes and comes to rest, and
//! goes round what stands in its way. It costs by the ground it lies on,
//! not by its depth: a square kilometre of metre cells is a million
//! columns, a millisecond or two a step over a machine's threads (see
//! [`Sheets::step`] for what was measured).
//!
//! The ground is in **tiles** of [`TILE`] cells a side, there only where
//! liquid is or may come: a tile is *armed* - the height of the ground
//! under each of its cells found, from the world - when liquid comes
//! near its edge ([`StepNote::wants`]). A tile in which nothing moves is
//! not stepped.
//!
//! A **body the world gives** - a lake of the scene's source - stands at
//! its own height however much leaves it, for as long as its cells in a
//! tile are *held*: a sheet beside one is fed by it, or runs back into
//! it, and what has passed either way is kept count of
//! ([`Sheets::given`], [`Sheets::taken`]).
//!
//! This module is the liquid alone - cells, heights, a step. Where the
//! ground's heights come from, and who draws the sheet and floats on it,
//! is others' to say.

use rayon::prelude::*;
use std::collections::HashMap;

/// Cells to a tile's edge.
pub const TILE: usize = 64;
const CELLS: usize = TILE * TILE;
/// The four sides of a tile, and of a cell: +x, -x, +z, -z.
const SIDES: [[i64; 2]; 4] = [[1, 0], [-1, 0], [0, 1], [0, -1]];
const EAST: usize = 0;
const WEST: usize = 1;
const NORTH: usize = 2;
const SOUTH: usize = 3;
/// No body of the world's here.
pub const NONE: f32 = f32::NEG_INFINITY;
/// Ground that nothing gets over: a wall, however deep the liquid at its
/// foot. (Ground given as this high or higher is kept as this.)
pub const WALL: f32 = 1.0e30;
/// (no tile on that side)
const NO: u32 = u32::MAX;

/// How a sheet runs.
#[derive(Clone, Copy, Debug)]
pub struct SheetConfig {
    /// A cell's edge, metres.
    pub cell_m: f32,
    pub gravity: f32,
    /// The share of a flow lost a second whatever it is: what stops a
    /// pond sloshing for ever. (A wave loses half its height in
    /// 2 ln 2 / drag seconds: fourteen at 0.1.)
    pub drag: f32,
    /// How rough the ground is to what runs over it (Manning's n: 0.03
    /// for a clean channel, 0.06 and more for stones and turf). What it
    /// takes of a flow grows with the flow's speed and is the greater the
    /// shallower it runs: a film creeps, a stream a metre deep runs.
    pub rough: f32,
    /// Liquid thinner than this over a cell does not run (metres): a wet
    /// place, not a sheet.
    pub film_m: f32,
    /// What the ground takes of a sheet thinner than `soak_below_m`, in
    /// metres of depth a second: the last of a flood does not lie as a
    /// skin over a hillside for ever.
    pub soak_m_s: f32,
    pub soak_below_m: f32,
    /// A tile in which nothing has moved for this long (seconds) is not
    /// stepped until something touches it.
    pub rest_s: f32,
    /// ... and nothing moves in a tile through none of whose faces more
    /// than this passes, in metres of a cell's depth a second (a
    /// millimetre: a litre a second through the side of a metre cell).
    pub rest_m_s: f32,
}

impl Default for SheetConfig {
    fn default() -> Self {
        Self {
            cell_m: 1.0,
            gravity: 9.81,
            drag: 0.1,
            rough: 0.06,
            film_m: 0.002,
            soak_m_s: 0.0005,
            soak_below_m: 0.01,
            rest_s: 1.5,
            rest_m_s: 0.001,
        }
    }
}

/// A square of ground, [`TILE`] cells a side, and the liquid on it.
///
/// Heights within a tile are kept from the tile's own `base` (a whole
/// number of metres near its ground): a surface is its ground and its
/// depth added, and a mountain lake's stands twelve hundred metres up,
/// where a single-precision number is good to a tenth of a millimetre -
/// too coarse for a pond to find its level by, and enough to keep a
/// deep one from ever lying still. From the tile's own ground it is
/// good to a few thousandths of that.
pub struct Tile {
    /// Which tile: its low corner is at this many tiles along x and z.
    pub key: [i64; 2],
    base: f32,
    /// The top of the ground under each cell (from `base`), x within z.
    g: Box<[f32]>,
    /// How deep the liquid stands over each cell (metres): a sheet's
    /// column, or - over a held cell - the world's own body down to its
    /// bed.
    d: Box<[f32]>,
    /// Its surface over each cell (from `base`): ground and depth added,
    /// or - over a held cell - the body's level itself, so that two held
    /// cells stand at the same height to the last bit.
    h: Box<[f32]>,
    /// Where the world gives a body, the height its surface stands at
    /// (from `base`); [`NONE`] elsewhere.
    body: Box<[f32]>,
    /// A bit a cell (a word a row, bit x): the world's body there is
    /// held - it stands at its own level whatever passes.
    held: [u64; TILE],
    /// By rows, a bit to each eight cells along the row: a sheet's
    /// column there has liquid; and a held cell there has a neighbour
    /// that is not held, and may give to it or take from it.
    wet8: [u8; TILE],
    rim8: [u8; TILE],
    /// Counts up every time a depth in it changes by anything to speak of.
    pub version: u64,
    /// Seconds since anything in it moved.
    still_s: f32,
    awake: bool,
    /// How many of its cells have a sheet over them.
    pub wet: u32,
    // what the last step found of it
    moved: bool,
    gave: f64,
    took: f64,
    soaked: f64,
}

/// What passes through the faces of a tile's cells, and which of its
/// cells a step goes over: kept apart from the tile so that a step may
/// write the one while it reads the other of every tile at once.
struct Flux {
    /// Through each cell's face towards +x, and towards +z: cubic metres
    /// a second, against the axis if negative. (The faces on a tile's
    /// far sides are its own; those on its near sides its neighbours'.)
    qx: Box<[f32]>,
    qz: Box<[f32]>,
    /// By rows, a bit to each eight cells: liquid is there or beside it -
    /// the cells this step goes over.
    live: [u8; TILE],
    /// Liquid stands against a tile beside this one that is not being
    /// stepped: it is to be.
    stir: bool,
}

impl Tile {
    /// The height of the ground under a cell, metres up.
    #[inline]
    pub fn ground(&self, i: usize) -> f32 {
        self.g[i] + self.base
    }

    /// The depth of the sheet over a cell (none where the world's own
    /// body is held: that is no sheet).
    #[inline]
    pub fn depth(&self, i: usize) -> f32 {
        if self.is_held(i) {
            0.0
        } else {
            self.d[i]
        }
    }

    /// Is the world's own body held over this cell?
    #[inline]
    pub fn is_held(&self, i: usize) -> bool {
        (self.held[i / TILE] >> (i % TILE)) & 1 != 0
    }

    /// The level of the body the world gives over a cell, if it gives one.
    #[inline]
    pub fn body(&self, i: usize) -> Option<f32> {
        (self.body[i] > NONE).then(|| self.body[i] + self.base)
    }

    /// The height of the liquid's surface over a cell, if there is any
    /// (the world's body, or a sheet).
    #[inline]
    pub fn surface(&self, i: usize) -> Option<f32> {
        (self.d[i] > 0.0).then(|| self.h[i] + self.base)
    }

    pub fn is_awake(&self) -> bool {
        self.awake
    }

    /// (the bits of a row's eight-cell blocks that have a wet column)
    fn mark_wet(&mut self) {
        let mut wet = 0;
        for z in 0..TILE {
            let (mut bits, held) = (0u8, self.held[z]);
            for x in 0..TILE {
                if self.d[z * TILE + x] > 0.0 && (held >> x) & 1 == 0 {
                    bits |= 1 << (x / 8);
                    wet += 1;
                }
            }
            self.wet8[z] = bits;
        }
        self.wet = wet;
    }
}

/// What a step found, for whoever keeps the tiles.
#[derive(Default, Debug)]
pub struct StepNote {
    /// Tiles that are not there and that liquid has come near the edge
    /// of (within eight cells: the tile is asked for before the liquid
    /// stands waiting at its edge).
    pub wants: Vec<[i64; 2]>,
    /// Tiles in which liquid moved.
    pub changed: Vec<[i64; 2]>,
}

/// The sheets of a world.
pub struct Sheets {
    pub cfg: SheetConfig,
    tiles: Vec<Tile>,
    flux: Vec<Flux>,
    /// Of each tile, the tiles on its four sides ([`NO`]: none).
    beside: Vec<[u32; 4]>,
    stepped: Vec<bool>,
    index: HashMap<[i64; 2], usize>,
    /// Cubic metres the world's bodies have let out into sheets, and what
    /// has gone back into them or into the ground.
    pub given: f64,
    pub taken: f64,
    /// ... of that, into the ground.
    pub soaked: f64,
    /// Cubic metres poured ([`Sheets::pour`]), and what went with tiles
    /// dropped or was pushed aside by a body come to stand where it lay.
    pub poured: f64,
    pub lost: f64,
}

/// What a step goes by, worked out once.
#[derive(Clone, Copy)]
struct Consts {
    /// (dt g: a face's flow gains this times its depth times the drop)
    dtg: f32,
    /// The deepest a pipe counts as.
    cap: f32,
    film: f32,
    /// (1 + dt drag, dt g n² / l)
    slow: f32,
    rub: f32,
    /// A quarter of a cell's liquid, as a flow: area / (4 dt).
    quarter: f32,
    /// (dt / area: what a flow makes of a depth)
    dta: f32,
    rest_q: f32,
    soak: f32,
    soak_below: f32,
}

#[inline(always)]
fn fmax(a: f32, b: f32) -> f32 {
    if a > b {
        a
    } else {
        b
    }
}

#[inline(always)]
fn fmin(a: f32, b: f32) -> f32 {
    if a < b {
        a
    } else {
        b
    }
}

/// What passes through the face between two cells after a step, from
/// what passed before (`q`: from the first to the second, cubic metres a
/// second), their surfaces and their depths.
///
/// The pipe is as deep as the liquid stands over the sill between the
/// two - the higher of their grounds - from the higher of their
/// surfaces, and a cell wide. The drop between the surfaces pushes what
/// is in it; the ground rubs it, by how fast it already runs and how
/// shallow (Manning); and whatever it is, a share of it is lost. Then no
/// more may pass than a quarter of what the cell it comes from has over
/// its film - four faces, so no cell gives more than it has: this in
/// place of the scaling of all a cell's outflows together, which needs
/// the neighbours' answer before a face can be finished. It is a limit
/// on speed: a quarter of a cell a step, 15 m/s for metre cells at 60
/// steps a second - a flood down a 27-degree slope a metre deep runs at
/// 12 by its roughness.
#[inline(always)]
fn face(q: f32, ha: f32, hb: f32, da: f32, db: f32, k: &Consts) -> f32 {
    let (ga, gb) = (ha - da, hb - db);
    let deep = fmin(fmax(fmax(ha, hb) - fmax(ga, gb), 0.0), k.cap);
    let q0 = q + k.dtg * deep * (ha - hb);
    // (deep to the 4/3 as to the 21/16: two square roots twice over
    // where a power was the dearest thing in the step - within 5% of it
    // from a centimetre to ten metres)
    let d = fmax(deep, k.film);
    let r = d.sqrt().sqrt();
    let d73 = d * d * r * r.sqrt().sqrt();
    // q0 / (1 + dt (drag + g n² |q0| / (l d^(7/3)))), as one division
    let q1 = q0 * d73 / (d73 * k.slow + k.rub * q0.abs());
    let lim = fmax(if q1 > 0.0 { da } else { db } - k.film, 0.0) * k.quarter;
    let q2 = fmin(fmax(q1, -lim), lim);
    if deep > 0.0 {
        q2
    } else {
        0.0
    }
}

impl Sheets {
    pub fn new(cfg: SheetConfig) -> Self {
        Self {
            cfg,
            tiles: Vec::new(),
            flux: Vec::new(),
            beside: Vec::new(),
            stepped: Vec::new(),
            index: HashMap::new(),
            given: 0.0,
            taken: 0.0,
            soaked: 0.0,
            poured: 0.0,
            lost: 0.0,
        }
    }

    /// The tile a place is in, and the cell of it (metres along x and z).
    pub fn cell_of(&self, x_m: f64, z_m: f64) -> ([i64; 2], usize) {
        let (cx, cz) = ((x_m / self.cfg.cell_m as f64).floor() as i64, (z_m / self.cfg.cell_m as f64).floor() as i64);
        let key = [cx.div_euclid(TILE as i64), cz.div_euclid(TILE as i64)];
        (key, cx.rem_euclid(TILE as i64) as usize + TILE * cz.rem_euclid(TILE as i64) as usize)
    }

    /// A tile's edge, metres.
    pub fn tile_m(&self) -> f64 {
        self.cfg.cell_m as f64 * TILE as f64
    }

    pub fn has(&self, key: [i64; 2]) -> bool {
        self.index.contains_key(&key)
    }

    pub fn tile(&self, key: [i64; 2]) -> Option<&Tile> {
        self.index.get(&key).map(|&i| &self.tiles[i])
    }

    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    fn area(&self) -> f64 {
        (self.cfg.cell_m * self.cfg.cell_m) as f64
    }

    /// Arm a tile: the ground under its cells, and where the world gives a
    /// body its surface ([`NONE`] elsewhere). A tile armed again (the
    /// ground has changed) keeps its sheet, as deep over each cell as it
    /// was - dug under, it falls in; built up under, it is lifted and
    /// runs off - but where a body of the world's now stands (that is
    /// counted as taken).
    pub fn arm(&mut self, key: [i64; 2], ground: Vec<f32>, fixed: Vec<f32>) {
        assert!(ground.len() == CELLS && fixed.len() == CELLS);
        self.arm_part(key, [0, 0], [TILE, TILE], &ground, &fixed);
    }

    /// As [`Sheets::arm`], of the cells from `lo` up to (not including)
    /// `hi` of a tile (x, z), `ground` and `fixed` being of those alone, x
    /// within z: what a dig changed, and no more. A tile that is not
    /// there is made, all walls but for those cells.
    pub fn arm_part(&mut self, key: [i64; 2], lo: [usize; 2], hi: [usize; 2], ground: &[f32], fixed: &[f32]) {
        let (nx, nz) = (hi[0] - lo[0], hi[1] - lo[1]);
        assert!(hi[0] <= TILE && hi[1] <= TILE && ground.len() == nx * nz && fixed.len() == nx * nz);
        let area = self.area();
        let i = match self.index.get(&key) {
            Some(&i) => i,
            None => {
                // (kept from a whole number of metres at the foot of its ground)
                let low = ground.iter().copied().filter(|g| *g < 0.5 * WALL).fold(f32::MAX, f32::min);
                let base = if low < f32::MAX { low.floor() } else { 0.0 };
                self.index.insert(key, self.tiles.len());
                self.tiles.push(Tile {
                    key,
                    base,
                    g: vec![WALL; CELLS].into_boxed_slice(),
                    d: vec![0.0; CELLS].into_boxed_slice(),
                    h: vec![WALL; CELLS].into_boxed_slice(),
                    body: vec![NONE; CELLS].into_boxed_slice(),
                    held: [0; TILE],
                    wet8: [0; TILE],
                    rim8: [0; TILE],
                    version: 0,
                    still_s: 0.0,
                    awake: true,
                    wet: 0,
                    moved: false,
                    gave: 0.0,
                    took: 0.0,
                    soaked: 0.0,
                });
                self.flux.push(Flux {
                    qx: vec![0.0; CELLS].into_boxed_slice(),
                    qz: vec![0.0; CELLS].into_boxed_slice(),
                    live: [0; TILE],
                    stir: false,
                });
                self.neighbours();
                self.tiles.len() - 1
            }
        };
        let t = &mut self.tiles[i];
        let mut drowned = 0f64;
        for z in 0..nz {
            for x in 0..nx {
                let (c, from) = ((lo[0] + x) + TILE * (lo[1] + z), x + nx * z);
                let g = if ground[from] < 0.5 * WALL { ground[from] - t.base } else { WALL };
                // (a body stands over a cell where its surface is over the ground)
                let level = if fixed[from] > NONE && fixed[from] - t.base > g { fixed[from] - t.base } else { NONE };
                let was_held = t.is_held(c);
                t.g[c] = g;
                t.body[c] = level;
                if level > NONE {
                    if !was_held {
                        drowned += t.d[c] as f64;
                    }
                    t.held[c / TILE] |= 1 << (c % TILE);
                    t.d[c] = level - g;
                    t.h[c] = level;
                } else {
                    if was_held {
                        t.held[c / TILE] &= !(1 << (c % TILE));
                        t.d[c] = 0.0;
                    }
                    t.h[c] = g + t.d[c];
                }
            }
        }
        self.taken += drowned * area;
        t.version += 1;
        t.mark_wet();
        self.rims_about(key);
        self.wake_about(key);
    }

    /// (who is beside whom: found again whenever a tile comes or goes)
    fn neighbours(&mut self) {
        self.beside.clear();
        for t in &self.tiles {
            self.beside.push(
                [0, 1, 2, 3].map(|s| self.index.get(&[t.key[0] + SIDES[s][0], t.key[1] + SIDES[s][1]]).map_or(NO, |&j| j as u32)),
            );
        }
    }

    /// The held cells of a tile and of those beside it that have a
    /// neighbour which is not held are found again (its cells, or theirs,
    /// have changed).
    fn rims_about(&mut self, key: [i64; 2]) {
        for d in [[0, 0], SIDES[0], SIDES[1], SIDES[2], SIDES[3]] {
            let Some(&i) = self.index.get(&[key[0] + d[0], key[1] + d[1]]) else { continue };
            // (the rows and columns of held bits just over each edge: all
            // held where there is no tile - nothing passes there)
            let over = |s: usize| {
                let j = self.beside[i][s];
                (j != NO).then(|| &self.tiles[j as usize])
            };
            let (east, west, north, south) = (over(EAST), over(WEST), over(NORTH), over(SOUTH));
            let t = &self.tiles[i];
            let mut rim8 = [0u8; TILE];
            for z in 0..TILE {
                let me = t.held[z];
                if me == 0 {
                    continue;
                }
                let e = east.map_or(1, |e| e.held[z] & 1);
                let w = west.map_or(1, |w| (w.held[z] >> (TILE - 1)) & 1);
                let up = if z + 1 < TILE { t.held[z + 1] } else { north.map_or(u64::MAX, |n| n.held[0]) };
                let down = if z > 0 { t.held[z - 1] } else { south.map_or(u64::MAX, |s| s.held[TILE - 1]) };
                let all = ((me >> 1) | (e << (TILE - 1))) & ((me << 1) | w) & up & down;
                let rim = me & !all;
                for b in 0..8 {
                    if (rim >> (8 * b)) & 0xFF != 0 {
                        rim8[z] |= 1 << b;
                    }
                }
            }
            self.tiles[i].rim8 = rim8;
        }
    }

    /// Take a tile away (what sheet it had is counted as lost).
    pub fn drop_tile(&mut self, key: [i64; 2]) {
        let Some(i) = self.index.remove(&key) else { return };
        let t = &self.tiles[i];
        self.lost += (0..CELLS).map(|c| t.depth(c) as f64).sum::<f64>() * self.area();
        self.tiles.swap_remove(i);
        self.flux.swap_remove(i);
        if i < self.tiles.len() {
            self.index.insert(self.tiles[i].key, i);
        }
        self.neighbours();
        self.rims_about(key);
    }

    /// A tile and those beside it are stepped again.
    pub fn wake_about(&mut self, key: [i64; 2]) {
        for dz in -1..=1 {
            for dx in -1..=1 {
                if let Some(&i) = self.index.get(&[key[0] + dx, key[1] + dz]) {
                    self.tiles[i].awake = true;
                    self.tiles[i].still_s = 0.0;
                }
            }
        }
    }

    /// Pour `volume_m3` onto the cell at a place (if its tile is armed
    /// and no body of the world's stands there): true if it was taken.
    pub fn pour(&mut self, x_m: f64, z_m: f64, volume_m3: f32) -> bool {
        let (key, c) = self.cell_of(x_m, z_m);
        let Some(&i) = self.index.get(&key) else { return false };
        let area = self.cfg.cell_m * self.cfg.cell_m;
        let t = &mut self.tiles[i];
        if t.is_held(c) || t.g[c] >= 0.5 * WALL {
            return false;
        }
        if t.d[c] <= 0.0 {
            t.wet += 1;
            t.wet8[c / TILE] |= 1 << ((c % TILE) / 8);
        }
        t.d[c] += volume_m3 / area;
        t.h[c] = t.g[c] + t.d[c];
        t.version += 1;
        self.poured += volume_m3 as f64;
        // (it and those beside it are stepped again)
        if !t.awake || t.still_s > 0.0 {
            self.wake_about(key);
        }
        true
    }

    /// The height of the liquid's surface at a place, if any stands there
    /// in an armed tile.
    pub fn surface_at(&self, x_m: f64, z_m: f64) -> Option<f32> {
        let (key, c) = self.cell_of(x_m, z_m);
        self.tile(key).and_then(|t| t.surface(c))
    }

    /// The depth of the sheet at a place (0 where there is none).
    pub fn depth_at(&self, x_m: f64, z_m: f64) -> f32 {
        let (key, c) = self.cell_of(x_m, z_m);
        self.tile(key).map_or(0.0, |t| t.depth(c))
    }

    /// Cubic metres of liquid in sheets (what the world's bodies hold is
    /// not counted: that is theirs).
    pub fn volume(&self) -> f64 {
        let mut sum = 0f64;
        for t in &self.tiles {
            for z in 0..TILE {
                let row = &t.d[z * TILE..(z + 1) * TILE];
                if t.held[z] == 0 {
                    sum += row.iter().map(|&d| d as f64).sum::<f64>();
                } else {
                    sum += (0..TILE).filter(|&x| (t.held[z] >> x) & 1 == 0).map(|x| row[x] as f64).sum::<f64>();
                }
            }
        }
        sum * self.area()
    }

    /// How many tiles are being stepped.
    pub fn awake(&self) -> usize {
        self.tiles.iter().filter(|t| t.awake).count()
    }

    /// Let the sheets run for `dt` seconds.
    ///
    /// Two passes, each over the tiles side by side. The first is the
    /// faces: what passes through each from what passed before and the
    /// surfaces either side ([`face`]) - it reads the tiles and writes
    /// their fluxes. The second is the depths: each cell's by what its
    /// four faces carry - it reads the fluxes and writes the tiles. A
    /// face has one owner and is read by the cells on both its sides, so
    /// nothing is made or lost between two cells or two tiles; and a face
    /// on the border of a tile that is not being stepped carries nothing,
    /// where liquid sent into such a tile used to be lost.
    ///
    /// Rows, and of a row the eights of cells, that have no liquid in or
    /// beside them are passed over; nothing is allocated; each row is
    /// eight cells at a time to the processor.
    ///
    /// No step is too long for it: a pipe counts for no deeper than a
    /// wave on it can cross half a cell in a step (92 m for metre cells
    /// at 60 steps a second, 5 m at 10), and no face carries more than a
    /// quarter of what its cell has.
    ///
    /// Measured (`voxel --sheet-bench`: every cell wet and running, a
    /// Ryzen 7 9800X3D with other work on it): four million columns in
    /// 1.2-1.5 ms a step on its 16 threads, a million in 0.30-0.37; on
    /// one thread 2.1-2.3 ns a cell. The step this replaced - four
    /// outflows a cell, each neighbour found through a closure, a power
    /// a side, two buffers allocated a tile - took 28-47 ms, 6.7-41 ms
    /// and 52.6 ns a cell of the same.
    pub fn step(&mut self, dt: f32) -> StepNote {
        let cfg = self.cfg;
        let (l, area) = (cfg.cell_m, cfg.cell_m * cfg.cell_m);
        let film = cfg.film_m.max(1e-6);
        let k = Consts {
            dtg: dt * cfg.gravity,
            cap: 0.25 * l * l / (cfg.gravity * dt * dt),
            film,
            slow: 1.0 + dt * cfg.drag,
            rub: dt * cfg.gravity * cfg.rough * cfg.rough / l,
            quarter: area / (4.0 * dt),
            dta: dt / area,
            rest_q: cfg.rest_m_s * area,
            soak: cfg.soak_m_s * dt,
            soak_below: cfg.soak_below_m,
        };
        // a tile is stepped if it is awake, or a tile beside it is (liquid
        // may be on its way in)
        self.stepped.clear();
        for (i, t) in self.tiles.iter().enumerate() {
            let near = self.beside[i].iter().any(|&j| j != NO && self.tiles[j as usize].awake);
            self.stepped.push(t.awake || near);
        }
        let (tiles, beside, stepped) = (&self.tiles, &self.beside, &self.stepped);
        self.flux.par_iter_mut().enumerate().for_each(|(i, f)| {
            if stepped[i] {
                faces(i, f, tiles, beside, stepped, &k);
            }
        });
        let flux = &self.flux;
        self.tiles.par_iter_mut().enumerate().for_each(|(i, t)| {
            if stepped[i] {
                depths(i, t, flux, beside, stepped, &k);
            }
        });

        let mut note = StepNote::default();
        for i in 0..self.tiles.len() {
            if !self.stepped[i] {
                continue;
            }
            let t = &mut self.tiles[i];
            self.given += std::mem::take(&mut t.gave) * area as f64;
            self.taken += (std::mem::take(&mut t.took) + t.soaked) * area as f64;
            self.soaked += std::mem::take(&mut t.soaked) * area as f64;
            if t.moved || self.flux[i].stir {
                t.still_s = 0.0;
                t.awake = true;
            } else {
                t.still_s += dt;
                if t.still_s > cfg.rest_s {
                    t.awake = false;
                }
            }
            if t.moved {
                t.version += 1;
                note.changed.push(t.key);
            }
            if t.wet == 0 {
                continue;
            }
            // liquid within eight cells of an edge nothing is known beyond
            for s in 0..4 {
                if self.beside[i][s] != NO {
                    continue;
                }
                let near = match s {
                    EAST => t.wet8.iter().any(|m| m & 0x80 != 0),
                    WEST => t.wet8.iter().any(|m| m & 1 != 0),
                    NORTH => t.wet8[TILE - 8..].iter().any(|&m| m != 0),
                    _ => t.wet8[..8].iter().any(|&m| m != 0),
                };
                if near {
                    note.wants.push([t.key[0] + SIDES[s][0], t.key[1] + SIDES[s][1]]);
                }
            }
        }
        note.wants.sort_unstable();
        note.wants.dedup();
        note
    }
}

/// The first pass of a step, of one tile: which of its cells the step
/// goes over, and what passes through their faces.
fn faces(i: usize, f: &mut Flux, tiles: &[Tile], beside: &[[u32; 4]], stepped: &[bool], k: &Consts) {
    let t = &tiles[i];
    let going = |s: usize| {
        let j = beside[i][s];
        (j != NO && stepped[j as usize]).then(|| &tiles[j as usize])
    };
    let (east, west, north, south) = (going(EAST), going(WEST), going(NORTH), going(SOUTH));
    let act = |t: &Tile, z: usize| t.wet8[z] | t.rim8[z];
    for z in 0..TILE {
        // liquid in this row or the rows beside it, or over the tile's edge
        let below = if z > 0 { act(t, z - 1) } else { south.map_or(0, |s| act(s, TILE - 1)) };
        let above = if z + 1 < TILE { act(t, z + 1) } else { north.map_or(0, |n| act(n, 0)) };
        let mut m = below | act(t, z) | above;
        m |= (m << 1) | (m >> 1);
        if west.is_some_and(|w| act(w, z) & 0x80 != 0) {
            m |= 1;
        }
        if east.is_some_and(|e| act(e, z) & 1 != 0) {
            m |= 0x80;
        }
        let r = z * TILE;
        // (what was gone over and is no longer: nothing passes there)
        let gone = f.live[z] & !m;
        if gone != 0 {
            for b in (0..8).filter(|b| (gone >> b) & 1 != 0) {
                f.qx[r + 8 * b..r + 8 * b + 8].fill(0.0);
                f.qz[r + 8 * b..r + 8 * b + 8].fill(0.0);
            }
        }
        f.live[z] = m;
        if m == 0 {
            continue;
        }
        let (x0, x1) = (8 * m.trailing_zeros() as usize, 8 * (8 - m.leading_zeros() as usize));
        let n = x1 - x0;
        // the row, and one cell more: the next of it, or the first of the
        // tile beyond (a wall, if there is none or it is not stepped)
        let mut hh = [WALL; TILE + 1];
        let mut dd = [0f32; TILE + 1];
        hh[x0..x1].copy_from_slice(&t.h[r + x0..r + x1]);
        dd[x0..x1].copy_from_slice(&t.d[r + x0..r + x1]);
        if x1 < TILE {
            hh[x1] = t.h[r + x1];
            dd[x1] = t.d[r + x1];
        } else if let Some(e) = east {
            hh[TILE] = e.h[r] + (e.base - t.base);
            dd[TILE] = e.d[r];
        }
        {
            let (ha, hb, da, db) = (&hh[x0..x1], &hh[x0 + 1..x1 + 1], &dd[x0..x1], &dd[x0 + 1..x1 + 1]);
            let q = &mut f.qx[r + x0..r + x1];
            for j in 0..n {
                q[j] = face(q[j], ha[j], hb[j], da[j], db[j], k);
            }
        }
        // ... and the row beyond
        let mut hn = [WALL; TILE];
        let zero = [0f32; TILE];
        let (hb, db): (&[f32], &[f32]) = if z + 1 < TILE {
            (&t.h[r + TILE + x0..r + TILE + x1], &t.d[r + TILE + x0..r + TILE + x1])
        } else if let Some(nn) = north {
            let off = nn.base - t.base;
            for x in x0..x1 {
                hn[x] = nn.h[x] + off;
            }
            (&hn[x0..x1], &nn.d[x0..x1])
        } else {
            (&hn[x0..x1], &zero[x0..x1])
        };
        let (ha, da) = (&hh[x0..x1], &dd[x0..x1]);
        let q = &mut f.qz[r + x0..r + x1];
        for j in 0..n {
            q[j] = face(q[j], ha[j], hb[j], da[j], db[j], k);
        }
    }
    // Liquid standing against a tile that is not being stepped, higher
    // or lower than that tile's own by a millimetre: nothing passes this
    // step, and both are stepped the next.
    f.stir = false;
    for s in 0..4 {
        let j = beside[i][s];
        if j == NO || stepped[j as usize] {
            continue;
        }
        let o = &tiles[j as usize];
        let off = o.base - t.base;
        for e in 0..TILE {
            let (mine, theirs) = match s {
                EAST => (e * TILE + TILE - 1, e * TILE),
                WEST => (e * TILE, e * TILE + TILE - 1),
                NORTH => ((TILE - 1) * TILE + e, e),
                _ => (e, (TILE - 1) * TILE + e),
            };
            let (ha, hb) = (t.h[mine], o.h[theirs] + off);
            let deep = fmax(ha, hb) - fmax(ha - t.d[mine], hb - o.d[theirs]);
            if deep > k.film && (ha - hb).abs() > 1e-3 {
                f.stir = true;
            }
        }
    }
}

/// The second pass of a step, of one tile: each cell's depth by what its
/// four faces carry.
fn depths(i: usize, t: &mut Tile, flux: &[Flux], beside: &[[u32; 4]], stepped: &[bool], k: &Consts) {
    let f = &flux[i];
    let going = |s: usize| {
        let j = beside[i][s];
        (j != NO && stepped[j as usize]).then(|| &flux[j as usize])
    };
    let (west, south) = (going(WEST), going(SOUTH));
    let zero = [0f32; TILE];
    let (mut moved, mut wet) = (0u32, 0u32);
    let (mut gave, mut took, mut soaked) = (0f64, 0f64, 0f64);
    for z in 0..TILE {
        let m = f.live[z];
        if m == 0 {
            continue;
        }
        let r = z * TILE;
        let (x0, x1) = (8 * m.trailing_zeros() as usize, 8 * (8 - m.leading_zeros() as usize));
        let n = x1 - x0;
        // through each cell's near face along the row, and its far one
        let mut qw = [0f32; TILE + 1];
        qw[x0] = if x0 > 0 { f.qx[r + x0 - 1] } else { west.map_or(0.0, |w| w.qx[r + TILE - 1]) };
        qw[x0 + 1..x1 + 1].copy_from_slice(&f.qx[r + x0..r + x1]);
        let (qa, qb) = (&qw[x0..x1], &qw[x0 + 1..x1 + 1]);
        // ... and across the rows
        let qs: &[f32] = if z > 0 {
            &f.qz[r - TILE + x0..r - TILE + x1]
        } else {
            south.map_or(&zero[x0..x1], |s| &s.qz[(TILE - 1) * TILE + x0..(TILE - 1) * TILE + x1])
        };
        let qn = &f.qz[r + x0..r + x1];
        let (d, h, g) = (&mut t.d[r + x0..r + x1], &mut t.h[r + x0..r + x1], &t.g[r + x0..r + x1]);
        let held = (t.held[z] >> x0) & (if n == TILE { u64::MAX } else { (1u64 << n) - 1 });
        let mut thin = 0u32;
        if held == 0 {
            for j in 0..n {
                let net = qa[j] - qb[j] + qs[j] - qn[j];
                let nd = fmax(d[j] + k.dta * net, 0.0);
                d[j] = nd;
                h[j] = g[j] + nd;
                // (through none of its faces more than a trickle, and
                // its depth changing by no more: at rest)
                moved |= ((qb[j].abs() > k.rest_q) | (qn[j].abs() > k.rest_q) | (net.abs() > k.rest_q)) as u32;
                thin |= ((nd > 0.0) & (nd < k.soak_below)) as u32;
            }
        } else {
            for j in 0..n {
                let net = qa[j] - qb[j] + qs[j] - qn[j];
                moved |= ((qb[j].abs() > k.rest_q) | (qn[j].abs() > k.rest_q) | (net.abs() > k.rest_q)) as u32;
                if (held >> j) & 1 != 0 {
                    // (the world's body: what runs into it is gone, what
                    // runs out of it is given, and it stands as it stood)
                    if net > 0.0 {
                        took += (net * k.dta) as f64;
                    } else {
                        gave -= (net * k.dta) as f64;
                    }
                    continue;
                }
                let nd = fmax(d[j] + k.dta * net, 0.0);
                d[j] = nd;
                h[j] = g[j] + nd;
                thin |= ((nd > 0.0) & (nd < k.soak_below)) as u32;
            }
        }
        if thin != 0 && k.soak > 0.0 {
            // what the ground drinks of a film
            for j in 0..n {
                if (held >> j) & 1 == 0 && d[j] > 0.0 && d[j] < k.soak_below {
                    let s = fmin(k.soak, d[j]);
                    d[j] -= s;
                    h[j] = g[j] + d[j];
                    soaked += s as f64;
                }
            }
            // (a film being drunk is not at rest)
            moved |= 1;
        }
        // which eights of the row have a column with liquid, and how many cells
        let mut bits = 0u8;
        if held == 0 {
            for b in 0..n / 8 {
                let c = &d[8 * b..8 * b + 8];
                let mut cnt = 0u32;
                for v in c {
                    cnt += (*v > 0.0) as u32;
                }
                wet += cnt;
                bits |= ((cnt != 0) as u8) << b;
            }
        } else {
            for j in 0..n {
                if (held >> j) & 1 == 0 && d[j] > 0.0 {
                    wet += 1;
                    bits |= 1 << (j / 8);
                }
            }
        }
        t.wet8[z] = bits << (x0 / 8);
    }
    t.wet = wet;
    t.moved = moved != 0;
    t.gave = gave;
    t.took = took;
    t.soaked = soaked;
}


// ---- the sheets of a world, joined to it ------------------------------------

use crate::app::{Plugin, Sim, StepSet, Time};
use crate::ecs::World;
use crate::runner::SnapshotOut;
use crate::voxels::WorldVoxels;
use std::collections::VecDeque;
use std::sync::Arc;

/// The sheets of a simulation's world: tiles armed from the world's own
/// voxels as liquid comes to them, stepped with the rest, and shown.
pub struct Sheeted {
    pub sheets: Sheets,
    /// A cell's edge in voxels (a multiple of 4).
    pub cell_vox: i64,
    /// No more tiles than this are kept (a sheet that would run further
    /// stops at the last tile's edge, as at a wall).
    pub most_tiles: usize,
    /// Tiles armed in a step at the most: finding a tile's ground is some
    /// thousands of questions to the world.
    pub arm_at_once: usize,
    wanted: VecDeque<[i64; 2]>,
    /// Boxes of the world's voxels changed from outside since the last step.
    disturbed: Vec<([i64; 3], [i64; 3])>,
    /// Springs: where liquid comes out of the ground (metres: x, y, z),
    /// and how much of it a second.
    pub springs: Vec<([f64; 3], f32)>,
    shown: HashMap<[i64; 2], SheetShot>,
    pub stats: SheetStats,
}

/// A tile of a sheet, as it is shown: the height of the liquid's surface
/// over each of its cells.
#[derive(Clone, Debug)]
pub struct SheetShot {
    pub key: [i64; 2],
    /// A cell's edge (metres): the tile's low corner is at `key` times
    /// [`TILE`] of them.
    pub cell_m: f32,
    /// The surface over each cell, metres up (x within z, [`TILE`] a
    /// side); [`NONE`] where there is no sheet. Where the world gives a
    /// body, none either: that is in the world as it is.
    pub top: Arc<[f32]>,
    /// The lowest and the highest of them.
    pub span: [f32; 2],
    pub version: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SheetStats {
    pub tiles: u32,
    pub awake: u32,
    pub wet_cells: u32,
    /// Milliseconds the last step's liquid took, and the arming of tiles
    /// in it.
    pub step_ms: f32,
    pub arm_ms: f32,
    pub armed: u64,
}

impl Sheeted {
    pub fn new(cfg: SheetConfig) -> Self {
        let cell_vox = ((cfg.cell_m / crate::VOXEL_M / 4.0).round() as i64).max(1) * 4;
        let cfg = SheetConfig { cell_m: cell_vox as f32 * crate::VOXEL_M, ..cfg };
        Self {
            sheets: Sheets::new(cfg),
            cell_vox,
            most_tiles: 1024,
            arm_at_once: 2,
            wanted: VecDeque::new(),
            disturbed: Vec::new(),
            springs: Vec::new(),
            shown: HashMap::new(),
            stats: SheetStats::default(),
        }
    }

    fn tile_vox(&self) -> i64 {
        self.cell_vox * TILE as i64
    }

    /// Arm (or arm again) the tile `key` from the world, looking for its
    /// ground between two heights (voxels).
    fn arm_from(&mut self, voxels: &WorldVoxels, key: [i64; 2], y_hi: i64, y_lo: i64) {
        let t = self.tile_vox();
        let (ground, lake) = voxels.tops(key[0] * t, key[1] * t, TILE, self.cell_vox, y_hi, y_lo);
        self.sheets.arm(key, ground, lake);
        self.stats.armed += 1;
    }

    /// The heights between which the ground of a tile is to be looked
    /// for, by the tiles there are beside it: a little above the highest
    /// surface among them, well below their lowest ground.
    fn band_about(&self, key: [i64; 2]) -> Option<(i64, i64)> {
        let (mut hi, mut lo) = (f32::MIN, f32::MAX);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let Some(t) = self.sheets.tile([key[0] + dx, key[1] + dz]) else { continue };
                for c in (0..TILE * TILE).filter(|&c| t.ground(c) < 0.5 * WALL) {
                    lo = lo.min(t.ground(c));
                    hi = hi.max(t.surface(c).unwrap_or(t.ground(c)));
                }
            }
        }
        (hi >= lo).then(|| (((hi + 8.0) / crate::VOXEL_M) as i64, ((lo - 48.0) / crate::VOXEL_M) as i64))
    }

    /// Have liquid come out of the ground at a place (metres), so much a
    /// second, from now on. Its tile is armed if it is not.
    pub fn spring(&mut self, voxels: &WorldVoxels, at: [f64; 3], m3_s: f32) {
        let (key, _) = self.sheets.cell_of(at[0], at[2]);
        if !self.sheets.has(key) {
            let y = (at[1] / crate::VOXEL_M as f64) as i64;
            self.arm_from(voxels, key, y + 256, y - 768);
        }
        self.springs.push((at, m3_s));
    }

    /// Pour so much at a place, once (as [`Self::spring`]).
    pub fn pour(&mut self, voxels: &WorldVoxels, at: [f64; 3], m3: f32) -> bool {
        let (key, _) = self.sheets.cell_of(at[0], at[2]);
        if !self.sheets.has(key) {
            let y = (at[1] / crate::VOXEL_M as f64) as i64;
            self.arm_from(voxels, key, y + 256, y - 768);
        }
        self.sheets.pour(at[0], at[2], m3)
    }

    fn step(&mut self, voxels: &WorldVoxels, dt: f32) {
        let began = std::time::Instant::now();
        // The world has changed under or beside a tile: its ground is
        // found again. (Beside liquid where no tile is yet - a pit dug at
        // a lake's shore: one is armed.)
        let t = self.tile_vox();
        for (lo, hi) in std::mem::take(&mut self.disturbed) {
            let m = self.cell_vox;
            for kz in (lo[2] - m).div_euclid(t)..=(hi[2] + m).div_euclid(t) {
                for kx in (lo[0] - m).div_euclid(t)..=(hi[0] + m).div_euclid(t) {
                    let key = [kx, kz];
                    let there = self.sheets.has(key);
                    if !there && (self.sheets.tiles().len() >= self.most_tiles || !voxels.liquid_about(lo.map(|v| v - 64), hi.map(|v| v + 64)))
                    {
                        continue;
                    }
                    let (mut y_hi, mut y_lo) = (hi[1] + 256, lo[1] - 512);
                    if let Some((a, b)) = self.band_about(key) {
                        (y_hi, y_lo) = (y_hi.max(a), y_lo.min(b));
                    }
                    self.arm_from(voxels, key, y_hi, y_lo);
                }
            }
        }
        // ... and the tiles liquid has come to the edge of
        for _ in 0..self.arm_at_once {
            let Some(key) = self.wanted.pop_front() else { break };
            if self.sheets.has(key) || self.sheets.tiles().len() >= self.most_tiles {
                continue;
            }
            if let Some((y_hi, y_lo)) = self.band_about(key) {
                self.arm_from(voxels, key, y_hi, y_lo);
            }
        }
        let armed = began.elapsed().as_secs_f32() * 1e3;
        // (A spring comes out of the ground over as much of it as its
        // water needs - a square some metres across for a river's worth:
        // all of it out of one cell stood there as a column twenty metres
        // high.)
        for i in 0..self.springs.len() {
            let (at, rate) = self.springs[i];
            let cell = self.sheets.cfg.cell_m as f64;
            let half = ((rate as f64).sqrt() * 0.5 / cell).floor().clamp(0.0, 24.0) as i64;
            let each = rate * dt / ((2 * half + 1) * (2 * half + 1)) as f32;
            for dz in -half..=half {
                for dx in -half..=half {
                    self.sheets.pour(at[0] + dx as f64 * cell, at[2] + dz as f64 * cell, each);
                }
            }
        }
        let note = self.sheets.step(dt);
        for key in note.wants {
            if !self.wanted.contains(&key) {
                self.wanted.push_back(key);
            }
        }
        self.stats = SheetStats {
            tiles: self.sheets.tiles().len() as u32,
            awake: self.sheets.awake() as u32,
            wet_cells: self.sheets.tiles().iter().map(|t| t.wet).sum(),
            arm_ms: armed,
            step_ms: began.elapsed().as_secs_f32() * 1e3 - armed,
            armed: self.stats.armed,
        };
    }

    /// The tiles with a sheet on them, as they are to be shown.
    fn shots(&mut self) -> Vec<SheetShot> {
        let cell_m = self.sheets.cfg.cell_m;
        let mut out = Vec::new();
        for t in self.sheets.tiles() {
            if t.wet == 0 {
                self.shown.remove(&t.key);
                continue;
            }
            if self.shown.get(&t.key).is_none_or(|s| s.version != t.version) {
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                let top: Vec<f32> = (0..TILE * TILE)
                    .map(|c| {
                        if t.depth(c) <= 0.0 {
                            return NONE;
                        }
                        let s = t.ground(c) + t.depth(c);
                        lo = lo.min(s);
                        hi = hi.max(s);
                        s
                    })
                    .collect();
                self.shown.insert(
                    t.key,
                    SheetShot {
                        key: t.key,
                        cell_m,
                        top: top.into(),
                        span: [lo, hi],
                        version: t.version,
                    },
                );
            }
            out.push(self.shown[&t.key].clone());
        }
        out
    }
}

/// Liquid that runs as a body, in a simulation.
pub struct SheetPlugin(pub SheetConfig);

impl Plugin for SheetPlugin {
    fn build(self, sim: &mut Sim) {
        sim.world.insert_resource(Sheeted::new(self.0));
        sim.on_step(StepSet::After, |world: &mut World| {
            let dt = world.resource::<Time>().dt;
            let mut sheeted = world.resource_mut::<Sheeted>();
            let voxels = world.resource::<WorldVoxels>();
            sheeted.step(&voxels, dt);
        });
        sim.on_extract(|world: &mut World| {
            let shots = world.resource_mut::<Sheeted>().shots();
            world.resource_mut::<SnapshotOut>().0.sheets = shots;
        });
    }
}

/// The world's voxels `lo..=hi` have been changed from outside the
/// simulation: the ground under the sheets there is found again.
pub fn disturbed(world: &World, lo: [i64; 3], hi: [i64; 3]) {
    if world.has_resource::<Sheeted>() {
        world.resource_mut::<Sheeted>().disturbed.push((lo, hi));
    }
}
