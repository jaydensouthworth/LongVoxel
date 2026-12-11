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
//! A **body the world gives** - a lake of the scene's source - is, over
//! each cell of an armed tile, either *held* or *taken*. Held, it is the
//! world's still: it stands at its own height however much leaves it, a
//! sheet beside it is fed by it or runs back into it, and what has
//! passed either way is kept count of ([`Sheets::given`],
//! [`Sheets::taken`]). Taken, it is a column like any other, as deep as
//! the body stood over its bed: the lake there can fall, rise and rock.
//! A small body is taken whole when it is armed. A larger one that
//! lies within reach is one body: a reservoir to whatever runs out of
//! it, taken only where a wave strains it, until it has given two
//! centimetres of all of itself - and then taken whole, at once. One
//! that goes on beyond reach is a sea, taken tile by tile where liquid
//! runs into it or out of it faster than a trickle. There is always a
//! rim of held cells or a shore round what is taken, which waves leave
//! by and do not come back from. What is taken and lies still again at
//! the world's level is given back; where the world's own water has
//! been dug out of a body (a blast's ball of air), what is left of it
//! is the simulation's for good. See [`Sheets::step`] for the rule and
//! its numbers.
//!
//! [`Sheets`] is the liquid alone - cells, heights, a step. [`Sheeted`]
//! joins it to a simulation's world: where the ground's heights come
//! from, and what the rest of the simulation has of it -
//!
//! - **a body** is borne up by a sheet, slowed by it and taken along
//!   with it: the sheets lay what lies about a body over the body's
//!   window of the world ([`Sheeted::over`]; `physics`, where a body is
//!   immersed), at the surface that is drawn;
//! - **liquid in the open is the sheets' and no one else's**: the
//!   liquid that runs a voxel at a time asks whose a place is before it
//!   puts a voxel there ([`Sheeted::place`]; `fluid`), keeps what is
//!   under the ground, and pours into the sheets what it finds loose in
//!   the open.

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
    /// No face carries more than this times the flow that is critical
    /// over its sill (as fast as a wave on water that deep): what runs
    /// over a weir, or out through a breach. With no such limit a breach
    /// with a drop behind it ran at the quarter-cell limit, 15 m/s - some
    /// three times a weir's flow, and another at another step length -
    /// and the lake let into a crater stood 2.7 m over its own level on
    /// the far wall.
    pub froude: f32,
    /// What is held of the world's body is taken when what it has given
    /// (or been given) comes to this depth (metres) - it would have
    /// moved so far had it been its own. Over what, depends: a body
    /// that lies within reach is judged as one, by all that its tiles
    /// have given over all its cells (`body_tiles`); in a sea each held
    /// tile is judged alone, by what it has given over its own cells,
    /// less what a trickle would have given in the time. Under half a
    /// voxel, so that no border between held and taken shows as a step.
    ///
    /// (Tile by tile, how far a crater's taking reaches goes as the
    /// square of its volume: each tile round it passes on what the next
    /// gives and is taken for it in its turn, and they are refilled at a
    /// trickle a tile. That was the only rule once; see `body_tiles`.)
    pub release_m: f32,
    /// ... a trickle being what would move a tile of a sea by
    /// `release_m` in this long (seconds): what it gives is forgotten
    /// at that rate. (Of a body judged as one nothing is forgotten: a
    /// lake leaking under a trickle falls all the same.)
    pub trickle_s: f32,
    /// ... or when a column beside one of its cells has stood more than
    /// `release_m` off its level, through a way at least `strain_way_m`
    /// deep, for `strain_s` seconds: a wave too large to leave by it.
    pub strain_way_m: f32,
    pub strain_s: f32,
    /// A taken tile is given back - held again - when it has been asleep
    /// this long (seconds) with every cell of the body within
    /// `hold_dh_m` of the world's level, and none beside it is awake.
    pub hold_after_s: f32,
    pub hold_dh_m: f32,
    /// A body of the world's of no more cells than this that lies wholly
    /// within armed tiles is taken whole when it is armed: a pond is its
    /// own from the start, and can be drained. (Four tiles' worth: a
    /// pond 140 m across at metre cells.)
    pub pond_cells: usize,
    /// A larger body that lies wholly within no more armed tiles than
    /// this is **judged as one**: it is taken - all of it at once - when
    /// all its held tiles together have given (or been given)
    /// `release_m` over all its cells, with nothing forgotten; until
    /// then it is a reservoir to whatever runs out of it, and only
    /// strain takes tiles of it. A body that goes on beyond so many
    /// tiles is a **sea**: there each held tile is judged by itself, as
    /// said under `release_m` and `trickle_s`. (512 tiles are 2 km2 at
    /// metre cells; the test scene's lake lies in 231.) See
    /// [`Sheets::step`] for why, and what each does.
    pub body_tiles: usize,
    /// ... or one that is being measured - the rest of it asked for,
    /// since a tile of it gave a tile's worth - and for which no tile
    /// has come in this long (seconds): there are no more tiles to be
    /// had, and what cannot be known whole is judged tile by tile.
    pub measure_s: f32,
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
            froude: 1.0,
            release_m: 0.02,
            trickle_s: 60.0,
            strain_way_m: 0.25,
            strain_s: 0.5,
            hold_after_s: 4.0,
            hold_dh_m: 0.003,
            pond_cells: 16384,
            body_tiles: 512,
            measure_s: 10.0,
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
    /// What of each column's last changes was too small for its depth
    /// to take, kept for the next: a depth of ten metres is a number
    /// good to a millionth of a metre, and what a slow flow moves in a
    /// step is less. Dropped, a deep cell giving to a shallow one lost
    /// nothing while the shallow one gained: a tarn running slowly out
    /// over its sill made 4 m3 of its 8,900 in an hour.
    carry: Box<[f32]>,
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
    /// A bit a cell: the world's body over it has been **dug into** -
    /// something has taken out of the world some of the liquid the world
    /// gave there (a blast's ball of air in a lake). What is left of it
    /// is a column from then on, and is never held again: the world no
    /// longer has its water there for anyone to hold. `body` keeps the
    /// world's level for it all the same. See [`Sheets::arm_cut`].
    cut: [u64; TILE],
    /// By rows, a bit to each eight cells along the row: a sheet's
    /// column there has liquid; and a held cell there has a neighbour
    /// that is not held, and may give to it or take from it.
    wet8: [u8; TILE],
    rim8: [u8; TILE],
    /// Counts up every time a depth in it changes by anything to speak of.
    pub version: u64,
    /// ... and every time any of its ground is found again.
    arms: u64,
    /// Seconds since anything in it moved.
    still_s: f32,
    awake: bool,
    /// How many of its cells have a sheet over them.
    pub wet: u32,
    /// How many of its cells the world gives a body over, and over how
    /// many of those it is held; whether any lie on each of its edges.
    body_n: u32,
    held_n: u32,
    cut_n: u32,
    edge_body: [bool; 4],
    /// ... and whether any held cell lies on each of its edges.
    edge_held: [bool; 4],
    /// The body over it is known for a sea: more tiles than are judged
    /// as one ([`SheetConfig::body_tiles`]).
    sea: bool,
    /// What its held cells have given to columns, less what they have
    /// taken (cubic metres) - in a sea, less what a trickle would have;
    /// and for how long a column beside one of them has stood off its
    /// level.
    lent: f64,
    strain_s: f32,
    /// The step it fell asleep in.
    slept: u64,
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
    /// A column stands off the level of a held cell beside it: a cell of
    /// this tile, of the tile to +x, of the tile to +z.
    strain: [bool; 3],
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

    /// Has the world's body over this cell been dug into (see `Tile::cut`)?
    #[inline]
    pub fn is_cut(&self, i: usize) -> bool {
        (self.cut[i / TILE] >> (i % TILE)) & 1 != 0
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

    /// Has its liquid moved within the last quarter of a second - more
    /// than the trickle a tile at rest may have (`SheetConfig::rest_m_s`)?
    pub fn runs(&self) -> bool {
        self.awake && self.still_s < 0.25
    }

    /// Has any of the world's body over this tile been taken - is it the
    /// simulation's there, a column that may fall and rise?
    pub fn taken(&self) -> bool {
        self.body_n > self.held_n
    }

    /// ... and may any of that be held again: has it cells taken that
    /// have not been dug into? (Those that have are columns for good.)
    pub fn loose(&self) -> bool {
        self.body_n > self.held_n + self.cut_n
    }

    /// Has the world's body been dug into over any cell of it?
    pub fn dug(&self) -> bool {
        self.cut_n > 0
    }

    /// How many of its cells the world's body is held over.
    pub fn held_cells(&self) -> u32 {
        self.held_n
    }

    /// How many of its cells the world gives a body over.
    pub fn body_cells(&self) -> u32 {
        self.body_n
    }

    /// (how many cells have a body, how many are held, which edges have any)
    fn count(&mut self) {
        (self.body_n, self.held_n, self.edge_body) = (0, 0, [false; 4]);
        for c in 0..CELLS {
            if self.body[c] > NONE {
                self.body_n += 1;
                let (x, z) = (c % TILE, c / TILE);
                self.edge_body[EAST] |= x == TILE - 1;
                self.edge_body[WEST] |= x == 0;
                self.edge_body[NORTH] |= z == TILE - 1;
                self.edge_body[SOUTH] |= z == 0;
            }
        }
        self.held_n = self.held.iter().map(|m| m.count_ones()).sum();
        self.cut_n = self.cut.iter().map(|m| m.count_ones()).sum();
        self.edge_held = [
            self.held.iter().any(|m| (m >> (TILE - 1)) & 1 != 0),
            self.held.iter().any(|m| m & 1 != 0),
            self.held[TILE - 1] != 0,
            self.held[0] != 0,
        ];
    }

    /// Does every cell of the body that has been taken stand within
    /// `within` of the world's level - and, if `only`, is nothing else
    /// in the tile wet? (The body's shallows are not asked: over a shelf
    /// a few centimetres under the level what is left of a wave creeps
    /// back as a film, long after everything is asleep, and a tile's
    /// worth of lake was kept for a cupful out of place.)
    /// Cells dug into are passed over - they are never held again,
    /// whatever lies beside them - unless `only`: a tile with one is not
    /// the world's to draw as it stands, and is not let go.
    fn as_given(&self, within: f32, only: bool) -> bool {
        (0..CELLS).all(|c| {
            if self.is_held(c) {
                true
            } else if self.is_cut(c) {
                !only
            } else if self.body[c] > NONE {
                self.body[c] - self.g[c] < 0.05 || (self.d[c] > 0.0 && (self.h[c] - self.body[c]).abs() <= within)
            } else {
                !only || self.d[c] <= 0.0
            }
        })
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
    /// Cubic metres of the world's bodies that became columns when they
    /// were taken, and of columns that became the world's again when
    /// they were given back. What lies in sheets is, to the rounding of
    /// the numbers, poured + given + released - taken - returned - lost
    /// ([`Sheets::books`]).
    pub released: f64,
    pub returned: f64,
    /// What the world's bodies gave before they were taken and never had
    /// taken off them (the shallows cannot pay), with what they stood
    /// off the world's level by when they were given back: the lake's
    /// own gain, in cubic metres.
    pub written_off: f64,
    /// How many times liquid has been shouldered aside by a body, or
    /// let back ([`Sheets::shoulder`]).
    pub shoulders: u64,
    steps: u64,
    dt_last: f32,
    strained: Vec<bool>,
    /// Tiles a small body goes on into, to be asked for ([`Sheets::ponds`]).
    pond_wants: Vec<[i64; 2]>,
    /// The bodies of the world's there are tiles of, each as far as its
    /// tiles are armed, and which of them each tile is of ([`NO`]: the
    /// world gives no body over it). Found again ([`Sheets::regroup`])
    /// when `dirty`: a tile has come or gone, or its cells have changed.
    groups: Vec<Group>,
    group: Vec<u32>,
    dirty: bool,
    /// Bodies being measured: the lowest tile of each, how many tiles of
    /// it were here when one last came, and for how long none has.
    measured: Vec<([i64; 2], u32, f32)>,
}

/// One body of the world's, by tiles: those joined edge to edge by
/// cells the world gives it over on both sides. (By tiles and not by
/// cells: two waters that share a tile and never meet in it are counted
/// as one. All this is for is how much a body may give before it is
/// taken, and a pond is looked for cell by cell: [`Sheets::ponds`].)
#[derive(Clone, Copy, Default, Debug)]
struct Group {
    tiles: u32,
    /// Cells the world gives it over, and those of them still held.
    cells: u64,
    held: u64,
    /// No tile of it has the body at an edge with no tile beyond: all of
    /// it is here.
    closed: bool,
    sea: bool,
    /// What its held tiles have given, less what they have taken.
    lent: f64,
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
    /// (froude l sqrt(g): times a depth to the 3/2, the most a face carries)
    crit: f32,
    /// (l sqrt(g): times the root of a depth and a height, a wave's flow)
    wave: f32,
    way: f32,
    release: f32,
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
/// the neighbours' answer before a face can be finished. And before
/// that, no more than is critical over the sill ([`SheetConfig::froude`]):
/// the pipes know nothing of the speed water has to gain to pass, and
/// without it a breach runs as fast as the quarter allows.
#[inline(always)]
fn face(q: f32, ha: f32, hb: f32, da: f32, db: f32, k: &Consts) -> f32 {
    let (ga, gb) = (ha - da, hb - db);
    let deep = fmin(fmax(fmax(ha, hb) - fmax(ga, gb), 0.0), k.cap);
    let q0 = q + k.dtg * deep * (ha - hb);
    // (deep to the 4/3 as to the 21/16: two square roots twice over
    // where a power was the dearest thing in the step - within 5% of it
    // from a centimetre to ten metres)
    let d = fmax(deep, k.film);
    let root = d.sqrt();
    let r = root.sqrt();
    let d73 = d * d * r * r.sqrt().sqrt();
    // q0 / (1 + dt (drag + g n² |q0| / (l d^(7/3)))), as one division
    let q1 = q0 * d73 / (d73 * k.slow + k.rub * q0.abs());
    let crit = k.crit * deep * root;
    let q1 = fmin(fmax(q1, -crit), crit);
    let lim = fmax(if q1 > 0.0 { da } else { db } - k.film, 0.0) * k.quarter;
    let q2 = fmin(fmax(q1, -lim), lim);
    if deep > 0.0 {
        q2
    } else {
        0.0
    }
}

/// What passes through the face between a cell of the world's body,
/// held at its level, and a column beside it (from the first cell to the
/// second, whichever is the held one: `a_held`), and whether the column
/// stands off the body's level by more than a held tile leaves be.
///
/// The body's edge is open water. A wave so high in water so deep
/// carries its height times its speed past a place, and that is what
/// passes here, by how far the column stands off the level: so a wave
/// that comes to a held cell leaves by it and does not come back (a
/// wall, or a level held fast, sends it back whole) - and nothing of it
/// is kept for the next step, so what the body gives never carries on
/// past the level and stands the column over the lake. No more than
/// runs over a weir (0.544 of the depth over the sill, at the speed of
/// a wave on it), and into the body no more than a quarter of what the
/// column has.
#[inline]
fn open_face(ha: f32, hb: f32, da: f32, db: f32, a_held: bool, k: &Consts) -> (f32, bool) {
    let deep = fmax(ha, hb) - fmax(ha - da, hb - db);
    if deep <= 0.0 {
        return (0.0, false);
    }
    // how far the body stands over the column, and what the column has
    let (dh, has) = if a_held { (ha - hb, db) } else { (hb - ha, da) };
    if dh < 0.0 && has <= k.film {
        return (0.0, false);
    }
    let mut q = k.wave * fmin(deep, k.cap).sqrt() * fmin(dh.abs(), 0.544 * deep);
    if dh < 0.0 {
        q = -fmin(q, fmax(has - k.film, 0.0) * k.quarter);
    }
    (if a_held { q } else { -q }, deep > k.way && dh.abs() > k.release)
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
            released: 0.0,
            returned: 0.0,
            written_off: 0.0,
            shoulders: 0,
            steps: 0,
            dt_last: 1.0 / 60.0,
            strained: Vec::new(),
            pond_wants: Vec::new(),
            groups: Vec::new(),
            group: Vec::new(),
            dirty: true,
            measured: Vec::new(),
        }
    }

    /// What should lie in sheets by what has been counted in and out
    /// (cubic metres): [`Sheets::volume`], to the rounding of the numbers.
    pub fn books(&self) -> f64 {
        self.poured + self.given + self.released - self.taken - self.returned - self.lost
    }

    /// (for a log: the tiles that are awake, and what of them)
    pub fn say_awake(&self) -> String {
        let mut out = String::new();
        for (i, t) in self.tiles.iter().enumerate().filter(|(_, t)| t.awake) {
            let (mut q, mut at) = (0f32, 0usize);
            for c in 0..CELLS {
                let m = self.flux[i].qx[c].abs().max(self.flux[i].qz[c].abs());
                if m > q {
                    (q, at) = (m, c);
                }
            }
            out += &format!(
                "\n        {:?}: {} wet, body {} held {}{}, moved {} stir {}, still {:.1} s, lent {:.2}, strain {:.2} s, most through a face {:.5} m3/s at cell {},{} (ground {:.3} depth {:.4} held {} body {:?})",
                t.key, t.wet, t.body_n, t.held_n, if t.sea { " (a sea)" } else { "" }, t.moved, self.flux[i].stir, t.still_s, t.lent, t.strain_s, q, at % TILE, at / TILE, t.ground(at), t.d[at], t.is_held(at), t.body(at)
            );
        }
        out
    }

    /// (for a log: the tiles some of the world's body is taken in, and
    /// what of it does not lie as the world gave it)
    pub fn say_taken(&self) -> String {
        let mut out = String::new();
        for t in self.tiles.iter().filter(|t| t.taken()) {
            let off: Vec<usize> = (0..CELLS)
                .filter(|&c| !t.is_held(c) && !t.is_cut(c) && t.body[c] > NONE && t.body[c] - t.g[c] >= 0.05 && !(t.d[c] > 0.0 && (t.h[c] - t.body[c]).abs() <= self.cfg.hold_dh_m))
                .collect();
            out += &format!(
                "\n        {:?}: awake {} (asleep {} steps), body {} held {} dug into {}, {} cells off the level{}",
                t.key, t.awake, self.steps.saturating_sub(t.slept), t.body_n, t.held_n, t.cut_n, off.len(),
                off.first().map_or(String::new(), |&c| format!(": {},{} stands {:+.4} m off, {:.3} m deep", c % TILE, c / TILE, t.h[c] - t.body[c], t.d[c]))
            );
        }
        out
    }

    /// How many tiles have any of the world's body taken in them that
    /// may be held again ([`Tile::loose`]).
    pub fn taken_tiles(&self) -> usize {
        self.tiles.iter().filter(|t| t.loose()).count()
    }

    /// How many tiles the world's body has been dug into in ([`Tile::dug`]).
    pub fn dug_tiles(&self) -> usize {
        self.tiles.iter().filter(|t| t.dug()).count()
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
        self.arm_cut(key, lo, hi, ground, fixed, fixed);
    }

    /// As [`Sheets::arm_part`], where the world may no longer have all
    /// of the body it gives: `left` is how high what it still has of it
    /// stands over each cell (`fixed` itself where nothing has been
    /// taken out of it; see `Grounds::tops_left`). A cell with less left
    /// than the world gave has been **dug into**: it is a column of what
    /// is left from now on (counted as released), and is never held -
    /// the cells round it, held at the body's level, are open water to
    /// it, and run into the hole as into any other; the tiles are taken
    /// as far as that goes, and the lake has its wave. Where such a cell
    /// was a column already - its tile taken before the dig - it keeps
    /// what it had, and falls in.
    pub fn arm_cut(&mut self, key: [i64; 2], lo: [usize; 2], hi: [usize; 2], ground: &[f32], fixed: &[f32], left: &[f32]) {
        let (nx, nz) = (hi[0] - lo[0], hi[1] - lo[1]);
        assert!(hi[0] <= TILE && hi[1] <= TILE && ground.len() == nx * nz && fixed.len() == nx * nz && left.len() == nx * nz);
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
                    carry: vec![0.0; CELLS].into_boxed_slice(),
                    h: vec![WALL; CELLS].into_boxed_slice(),
                    body: vec![NONE; CELLS].into_boxed_slice(),
                    held: [0; TILE],
                    cut: [0; TILE],
                    wet8: [0; TILE],
                    rim8: [0; TILE],
                    version: 0,
                    arms: 0,
                    still_s: 0.0,
                    awake: true,
                    wet: 0,
                    body_n: 0,
                    held_n: 0,
                    cut_n: 0,
                    edge_body: [false; 4],
                    edge_held: [false; 4],
                    sea: false,
                    lent: 0.0,
                    strain_s: 0.0,
                    slept: 0,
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
                    strain: [false; 3],
                });
                self.beside.push([NO; 4]);
                self.link(self.tiles.len() - 1);
                self.tiles.len() - 1
            }
        };
        let t = &mut self.tiles[i];
        // (where the body has been taken it is the simulation's: the
        // world's word that a body stands there holds nothing again)
        let loose = t.loose();
        let (mut drowned, mut freed) = (0f64, 0f64);
        for z in 0..nz {
            for x in 0..nx {
                let (c, from) = ((lo[0] + x) + TILE * (lo[1] + z), x + nx * z);
                let g = if ground[from] < 0.5 * WALL { ground[from] - t.base } else { WALL };
                // (a body stands over a cell where its surface is over the ground)
                let level = if fixed[from] > NONE && fixed[from] - t.base > g { fixed[from] - t.base } else { NONE };
                let (was_held, was_body) = (t.is_held(c), t.body[c] > NONE);
                // (dug into: the world has less of it left there than it
                // gave - by a millimetre and more; once so, always)
                let cut = level > NONE && (t.is_cut(c) || left[from] - t.base < level - 1e-3);
                t.g[c] = g;
                t.body[c] = level;
                if cut {
                    // What the world still has there becomes a column -
                    // unless the cell was one already: then the liquid
                    // was the simulation's, and no dig takes it away.
                    let mut d = if was_held { 0.0 } else { t.d[c] };
                    if was_held || !was_body {
                        let still = fmax(fmin(left[from] - t.base, level) - g, 0.0);
                        d += still;
                        freed += still as f64;
                    }
                    t.held[c / TILE] &= !(1 << (c % TILE));
                    t.cut[c / TILE] |= 1 << (c % TILE);
                    t.d[c] = d;
                    t.h[c] = g + d;
                } else if level > NONE && (was_held || !loose) {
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
        self.released += freed * area;
        t.version += 1;
        t.arms += 1;
        t.mark_wet();
        t.count();
        self.dirty = true;
        // (It is stepped again - and with it, as beside any tile awake,
        // those about it: if liquid stands against it there, they wake.
        // Woken outright, each tile that came woke those about it, which
        // asked for the tiles beyond them, which woke them again when
        // they came: a lake's worth of tiles taken and at rest had 1,678
        // tiles armed and let go in ten minutes.)
        (t.awake, t.still_s) = (true, 0.0);
        let held = t.held_n > 0;
        self.rims_about(key);
        // (whenever anything of a tile with held cells is armed - not
        // only when cells are held that were not: a pond that lay still
        // was given back, and a dig at its rim is this)
        if held {
            self.ponds(key, false);
        }
        // ... and from the tiles beside it whose held cells come to the
        // edge they share where this one has no body: a pond that
        // reached its tile's last column and no further had the tile
        // beyond asked for, and was to be looked at again when it came -
        // which it was only from a tile with held cells of its own. The
        // land came, and the pond stayed held.
        for s in 0..4 {
            let j = self.beside[i][s];
            if j == NO || self.tiles[j as usize].held_n == 0 || self.tiles[i].edge_body[s] {
                continue;
            }
            // (the cells of that tile along the edge it shares with this)
            let n = &self.tiles[j as usize];
            let edge = match s {
                EAST => n.held.iter().any(|m| m & 1 != 0),
                WEST => n.held.iter().any(|m| (m >> (TILE - 1)) & 1 != 0),
                NORTH => n.held[0] != 0,
                _ => n.held[TILE - 1] != 0,
            };
            if edge {
                let beside = n.key;
                self.ponds(beside, false);
            }
        }
        // (and what this tile has shut in of a body taken beside it)
        self.remnants_about(i);
    }

    /// The small bodies with a cell in the tile `key` are taken whole: a
    /// group of held cells, joined side to side through whatever tiles,
    /// of no more than [`SheetConfig::pond_cells`] and nowhere at an edge
    /// beyond which no tile is armed. (Where a small one is at such an
    /// edge it may go on there: the tile beyond is asked for, and it is
    /// looked at again when that comes. So a touch at a lake's shore has
    /// the four tiles beside it armed, and no more: by then it is more
    /// than a pond.) Looked for whenever a tile with held cells is
    /// armed, in whole or in part. A pond that comes to lie still at the
    /// world's level is given back like any other taken tile, and taken
    /// again when next something is dug at it: while it is held, what
    /// leaves it under a trickle it gives without end.
    ///
    /// Each group's cells are marked with the group's own number. A
    /// group that is followed no further than it takes to know it for
    /// more than a pond leaves cells of its body unmarked beyond, and a
    /// second piece of the same body in this tile - a bay behind a spit,
    /// joined to the rest through the tile beside - used to be followed
    /// only as far as the first one's marks: it counted itself and
    /// whatever the first had not come to, and was taken for a pond
    /// (3,338 cells and 16,690 m3 of a sea, in the test of it). A group
    /// that meets another's mark is of that other's body: no pond.
    ///
    /// `held_only`: the look for what is **left held** of a body that
    /// has been taken round it ([`Sheets::remnants_about`]) - groups of
    /// held cells followed through held cells alone, taken if they are
    /// small, have a tile beyond every edge they come to, and lie
    /// against cells of the body that are columns. Nothing is asked for.
    fn ponds(&mut self, key: [i64; 2], held_only: bool) {
        let Some(&first) = self.index.get(&key) else { return };
        let mut seen: Vec<Option<Box<[u8; CELLS]>>> = (0..self.tiles.len()).map(|_| None).collect();
        // (the number a cell is marked with; 0: none - and it is marked)
        let mark = |seen: &mut Vec<Option<Box<[u8; CELLS]>>>, i: usize, c: usize, id: u8| -> u8 {
            let m = seen[i].get_or_insert_with(|| Box::new([0; CELLS]));
            let was = m[c];
            if was == 0 {
                m[c] = id;
            }
            was
        };
        let mut groups = 0u8;
        for start in 0..CELLS {
            if !self.tiles[first].is_held(start) || seen[first].as_ref().is_some_and(|m| m[start] != 0) {
                continue;
            }
            // (more pieces in one tile than there are numbers: the rest
            // are left held)
            if groups == u8::MAX {
                break;
            }
            groups += 1;
            let id = groups;
            mark(&mut seen, first, start, id);
            let mut joined = false;
            // one group, from this cell: is it open (it goes on where no
            // tile is), and is it more than a pond?
            // (What has been taken of it already is of it still: a tile
            // armed beside a lake's taken tiles is no pond's.)
            let mut group: Vec<(usize, usize)> = Vec::new();
            let mut front = vec![(first, start)];
            let (mut open, mut big, mut cells) = (false, false, 0usize);
            // (does it lie against a column of the body: a cell taken, or dug into?)
            let mut against = false;
            let mut beyond: Vec<[i64; 2]> = Vec::new();
            while let Some((i, c)) = front.pop() {
                if !big {
                    if self.tiles[i].is_held(c) {
                        group.push((i, c));
                    }
                    cells += 1;
                    // (what is left held: a quarter of a tile's worth
                    // at the most - more than that gives enough to be
                    // taken by what it gives)
                    big = cells > if held_only { CELLS / 4 } else { self.cfg.pond_cells };
                }
                let (x, z) = ((c % TILE) as i64, (c / TILE) as i64);
                for s in 0..4 {
                    let (nx, nz) = (x + SIDES[s][0], z + SIDES[s][1]);
                    let (j, nc) = if nx < 0 || nz < 0 || nx >= TILE as i64 || nz >= TILE as i64 {
                        let j = self.beside[i][s];
                        if j == NO {
                            open = true;
                            let key = self.tiles[i].key;
                            beyond.push([key[0] + SIDES[s][0], key[1] + SIDES[s][1]]);
                            continue;
                        }
                        (j as usize, nx.rem_euclid(TILE as i64) as usize + TILE * nz.rem_euclid(TILE as i64) as usize)
                    } else {
                        (i, nx as usize + TILE * nz as usize)
                    };
                    // (once it is known for more than a pond, only the
                    // rest of it in this tile is gone over, so as not to
                    // be begun again)
                    let of_it = if held_only { self.tiles[j].is_held(nc) } else { self.tiles[j].body[nc] > NONE };
                    against |= self.tiles[j].body[nc] > NONE && !self.tiles[j].is_held(nc);
                    if (!big || j == first) && of_it {
                        match mark(&mut seen, j, nc, id) {
                            0 => front.push((j, nc)),
                            other => joined |= other != id,
                        }
                    }
                }
            }
            if big || joined {
                continue;
            }
            if open {
                // (small so far, and it goes on where no tile is: those
                // tiles are asked for, and it is looked at again when
                // they come - a pond is taken whole, not a tile of it)
                if !held_only {
                    self.pond_wants.extend(beyond);
                }
                continue;
            }
            if held_only && !against {
                continue;
            }
            let area = self.area();
            // (its tiles, and how many of its cells are in each)
            let mut tiles: Vec<(usize, u32)> = Vec::new();
            for &(i, _) in &group {
                match tiles.iter_mut().find(|t| t.0 == i) {
                    Some(t) => t.1 += 1,
                    None => tiles.push((i, 1)),
                }
            }
            if group.is_empty() {
                continue;
            }
            // (what its tiles gave while it was held - the steps it took
            // to find it whole - comes off it: it had no more to give)
            // (... but of what is left of a larger body, no more than
            // would have had it taken: the rest the body gave, not it)
            // Of what a tile gave, its share by the held cells it has in
            // this group: a tile may hold a lake too. (A bay a 30 m
            // crater had cut off from the test scene's lake was charged
            // all its tile had given of the lake's: 521 m3 written off
            // that the lake then never paid.)
            let mut lent = 0f64;
            for &(i, n) in &tiles {
                let t = &mut self.tiles[i];
                let share = t.lent * n as f64 / t.held_n.max(1) as f64;
                t.lent -= share;
                lent += share;
            }
            let most = if held_only { self.cfg.release_m as f64 * group.len() as f64 * area } else { f64::MAX };
            let drop = (lent.clamp(-most, most) / (group.len() as f64 * area)) as f32;
            let mut paid = 0f64;
            for &(i, c) in &group {
                let t = &mut self.tiles[i];
                t.held[c / TILE] &= !(1 << (c % TILE));
                let d = fmax(t.d[c] - drop, 0.0);
                paid += (t.d[c] - d) as f64 * area;
                t.d[c] = d;
                t.h[c] = t.g[c] + d;
                self.released += d as f64 * area;
            }
            // What it could not pay. Of a pond, written off. Of what was
            // left held of a larger body, still the body's to pay where
            // the body is judged as one - lent by whatever of it is held
            // yet. (The cells left held round a 30 m crater's bowl had
            // given the crater 521 m3 in its first second; written off
            // here, that was 521 m3 the lake never fell by.)
            let rest = lent - paid;
            let mut heir = None;
            if held_only && !self.tiles[tiles[0].0].sea {
                if self.dirty {
                    self.regroup();
                }
                let g = self.group[tiles[0].0];
                heir = (0..self.tiles.len()).find(|&j| self.group[j] == g && self.tiles[j].held_n > 0 && !tiles.iter().any(|t| t.0 == j));
            }
            match heir {
                Some(j) => self.tiles[j].lent += rest,
                None => self.written_off += rest,
            }
            for (i, _) in tiles {
                let t = &mut self.tiles[i];
                t.version += 1;
                t.mark_wet();
                t.count();
                (t.awake, t.still_s) = (true, 0.0);
                let key = t.key;
                self.rims_about(key);
            }
            self.dirty = true;
        }
    }

    /// What is **left held** of a body beside the tile `i`, whose cells
    /// have just become columns (or which has just come): held cells
    /// with the simulation's own water on one side of them and no more
    /// of the world's beyond are no rim - they are a spring, or a sink.
    /// The whole of the test scene's lake, taken for a 30 m crater and
    /// come to stand 8 cm low, kept three held cells 0.2 m deep in one
    /// tile's corner and one in another's: under what a tile is taken
    /// for, too shallow to strain, they gave 0.1 m3/s and 7 l/s without
    /// end, and 213 of 237 tiles were stepped for good (`voxel
    /// --lake-test 420 --dig 30`). So the tile and those beside it are
    /// looked at: where the held cells of one go on into no more than
    /// four tiles, each with a tile beyond every edge they come to
    /// (asked of the tiles, at no cost: the rim of a lake is none such),
    /// they are followed cell by cell, and a group of no more than a
    /// quarter of a tile's worth is taken ([`Sheets::ponds`]). More than
    /// that is no remnant: it gives enough to be taken for what it
    /// gives, or is the reservoir a body judged as one still has.
    fn remnants_about(&mut self, i: usize) {
        let mut look: Vec<[i64; 2]> = Vec::new();
        for j in std::iter::once(i as u32).chain(self.beside[i]) {
            if j != NO && self.tiles[j as usize].held_n > 0 && self.few_held(j as usize) {
                look.push(self.tiles[j as usize].key);
            }
        }
        for key in look {
            self.ponds(key, true);
        }
    }

    /// (do the held cells of the tile `j` and of the tiles they go on
    /// into lie in four tiles at the most, with a tile beyond every edge
    /// they come to?)
    fn few_held(&self, j: usize) -> bool {
        let mut of = [j; 4];
        let (mut n, mut at) = (1, 0);
        while at < n {
            let i = of[at];
            at += 1;
            for s in 0..4 {
                if !self.tiles[i].edge_held[s] {
                    continue;
                }
                let k = self.beside[i][s];
                if k == NO {
                    return false;
                }
                if self.tiles[k as usize].edge_held[s ^ 1] && !of[..n].contains(&(k as usize)) {
                    if n == of.len() {
                        return false;
                    }
                    of[n] = k as usize;
                    n += 1;
                }
            }
        }
        true
    }

    /// The bodies of the world's are found again, by tiles ([`Group`]).
    fn regroup(&mut self) {
        self.dirty = false;
        let n = self.tiles.len();
        self.group.clear();
        self.group.resize(n, NO);
        self.groups.clear();
        let mut front: Vec<usize> = Vec::new();
        for start in 0..n {
            if self.group[start] != NO || self.tiles[start].body_n == 0 {
                continue;
            }
            let id = self.groups.len() as u32;
            let mut g = Group { closed: true, ..Group::default() };
            self.group[start] = id;
            front.push(start);
            while let Some(i) = front.pop() {
                let t = &self.tiles[i];
                g.tiles += 1;
                g.cells += t.body_n as u64;
                g.held += t.held_n as u64;
                g.sea |= t.sea;
                g.lent += t.lent;
                for s in 0..4 {
                    if !t.edge_body[s] {
                        continue;
                    }
                    let j = self.beside[i][s];
                    if j == NO {
                        g.closed = false;
                    } else if self.group[j as usize] == NO && self.tiles[j as usize].edge_body[s ^ 1] {
                        self.group[j as usize] = id;
                        front.push(j as usize);
                    }
                }
            }
            // (once a sea, a sea: its tiles are let go again, and it is
            // not to be measured anew for each that comes back)
            g.sea |= g.tiles as usize > self.cfg.body_tiles;
            self.groups.push(g);
        }
        for i in 0..n {
            if self.group[i] != NO {
                self.tiles[i].sea = self.groups[self.group[i] as usize].sea;
            }
        }
    }

    /// Is the tile `key` to be kept though nothing lies on it or moves
    /// in it? It is while the body over it is being measured, or has
    /// given what it may yet be taken for: a body judged as one
    /// ([`SheetConfig::body_tiles`]) is known for what it is only while
    /// its tiles are all here, and what its tiles have given is kept
    /// with them. (Let go and asked for again, the 231 tiles of the
    /// test scene's lake are 12 s of the threads that find ground.)
    ///
    /// And so is a tile beside one of those where that one's body comes
    /// to their shared edge, body or no body of its own: it is what
    /// says the body ends there. (Let go as dry land, the tile beyond a
    /// shore that runs along a tile's edge left the lake no longer known
    /// whole: it was asked for again, came, was let go again - and a
    /// pond that lay against it was taken afresh each time it came: 172
    /// tiles let go in half an hour of a lake at rest.)
    pub fn keeps(&self, key: [i64; 2]) -> bool {
        let Some(&i) = self.index.get(&key) else { return false };
        let kept = |i: usize| {
            let t = &self.tiles[i];
            if t.body_n == 0 || t.sea {
                return false;
            }
            // (not yet looked at since something changed: kept until it is)
            if self.dirty || self.group.len() != self.tiles.len() || self.group[i] == NO {
                return true;
            }
            self.groups[self.group[i] as usize].lent.abs() > self.measure_at()
        };
        kept(i) || (0..4).any(|s| self.beside[i][s] != NO && self.tiles[self.beside[i][s] as usize].edge_body[s ^ 1] && kept(self.beside[i][s] as usize))
    }

    /// What the tiles of a body that are here have given, all told,
    /// when the rest of it is asked for (cubic metres): `release_m` over
    /// the most cells a pond has - a body with fewer was taken whole
    /// when it was armed, so none can be due to be taken for less. (A
    /// spadeful dug at a lake's shore, 47 m3 into a 3 m crater, has
    /// nothing asked for and nothing kept.)
    fn measure_at(&self) -> f64 {
        self.cfg.release_m as f64 * self.cfg.pond_cells.max(CELLS / 4) as f64 * self.area()
    }

    /// Take the world's body over the tile `key` now, whatever it has
    /// lent (for whoever knows it is to move: a test; a keeper that has
    /// had something dropped in a lake). False if there is none held there.
    pub fn take_tile(&mut self, key: [i64; 2]) -> bool {
        let Some(&i) = self.index.get(&key) else { return false };
        if self.tiles[i].held_n == 0 {
            return false;
        }
        self.take(i);
        true
    }

    /// The world's body over the tile `i` is taken: every held cell of it
    /// becomes a column, as deep as the body stood there - less what the
    /// tile has lent (or more by what it was lent), as far as would have
    /// had it taken for lending: so the taking makes no liquid that the
    /// body had already given.
    ///
    /// What it has lent beyond that stays lent: by the tiles of the body
    /// still held beside it, where the body is judged as one (so that
    /// the body, when it is taken, has given what it gave); in a sea it
    /// is the sea's gain, written off.
    fn take(&mut self, i: usize) {
        let area = self.area();
        // (no more comes off it than would move it as far as has it taken)
        let share = self.cfg.release_m as f64 * self.tiles[i].held_n as f64 * area;
        if self.tiles[i].held_n == 0 {
            return;
        }
        if self.dirty {
            self.regroup();
        }
        let lent = self.tiles[i].lent;
        let want = lent.clamp(-share, share);
        let paid = self.columns(i, (want / (self.tiles[i].held_n as f64 * area)) as f32);
        let rest = lent - paid;
        // (a tile beside it, or failing that any of its body)
        let heir = (0..4)
            .filter(|&s| self.beside[i][s] != NO && self.tiles[i].edge_body[s] && self.tiles[self.beside[i][s] as usize].edge_body[s ^ 1])
            .map(|s| self.beside[i][s] as usize)
            .chain((0..self.tiles.len()).filter(|&j| self.group[j] == self.group[i]))
            .find(|&j| j != i && self.tiles[j].held_n > 0);
        match heir {
            Some(j) if !self.tiles[i].sea => self.tiles[j].lent += rest,
            _ => self.written_off += rest,
        }
        self.remnants_about(i);
    }

    /// Every held cell of the tile `i` becomes a column, `drop` lower
    /// than the body stood (higher, if negative) or dry. Returns what
    /// came off it so, cubic metres.
    fn columns(&mut self, i: usize, drop: f32) -> f64 {
        let area = self.area();
        let t = &mut self.tiles[i];
        let (mut became, mut stood) = (0f64, 0f64);
        for c in 0..CELLS {
            if t.is_held(c) {
                let full = t.d[c];
                let d = fmax(full - drop, 0.0);
                t.d[c] = d;
                t.h[c] = t.g[c] + d;
                stood += full as f64;
                became += d as f64;
            }
        }
        t.held = [0; TILE];
        self.released += became * area;
        (t.lent, t.strain_s) = (0.0, 0.0);
        t.version += 1;
        t.mark_wet();
        t.count();
        (t.awake, t.still_s) = (true, 0.0);
        let key = t.key;
        self.rims_about(key);
        self.dirty = true;
        (stood - became) * area
    }

    /// The body `g` is taken whole: every held cell of every tile of it
    /// becomes a column, each lower by what the body has lent over all
    /// that is still held of it. (What its shallows cannot pay is the
    /// body's gain, written off.)
    fn take_whole(&mut self, g: u32) {
        let area = self.area();
        let body = self.groups[g as usize];
        if body.held == 0 {
            return;
        }
        let drop = (body.lent / (body.held as f64 * area)) as f32;
        let mut paid = 0f64;
        for i in 0..self.tiles.len() {
            if self.group[i] == g && self.tiles[i].held_n > 0 {
                paid += self.columns(i, drop);
            }
        }
        self.written_off += body.lent - paid;
    }

    /// The tile `i` is given back: what was taken of the world's body in
    /// it is held again, at the world's level.
    fn give_back(&mut self, i: usize) {
        let area = self.area();
        let t = &mut self.tiles[i];
        let (mut was, mut stands) = (0f64, 0f64);
        for c in 0..CELLS {
            if t.body[c] > NONE && !t.is_held(c) && !t.is_cut(c) {
                was += t.d[c] as f64 + t.carry[c] as f64;
                t.carry[c] = 0.0;
                t.held[c / TILE] |= 1 << (c % TILE);
                t.d[c] = t.body[c] - t.g[c];
                t.h[c] = t.body[c];
                stands += t.d[c] as f64;
            }
        }
        self.returned += was * area;
        self.written_off += (was - stands) * area;
        (t.lent, t.strain_s) = (0.0, 0.0);
        t.version += 1;
        t.mark_wet();
        t.count();
        self.flux[i].qx.fill(0.0);
        self.flux[i].qz.fill(0.0);
        let key = t.key;
        self.rims_about(key);
        self.dirty = true;
    }

    /// The films of a tile that is falling asleep are drunk by the
    /// ground, all that is left of them at once: columns thinner than
    /// `below` over ground the world gives no body on, with no deeper
    /// liquid beside them that stands over their ground. Returns the
    /// depth drunk, summed over cells.
    fn dry(t: &mut Tile, below: f32) -> f64 {
        let mut drunk = 0f64;
        for c in 0..CELLS {
            let v = t.d[c];
            if v <= 0.0 || v >= below || t.is_held(c) || t.body[c] > NONE {
                continue;
            }
            let (x, z) = (c % TILE, c / TILE);
            let deep = |n: usize| t.d[n] >= below && t.h[n] > t.g[c];
            if (x > 0 && deep(c - 1)) || (x + 1 < TILE && deep(c + 1)) || (z > 0 && deep(c - TILE)) || (z + 1 < TILE && deep(c + TILE)) {
                continue;
            }
            drunk += v as f64;
            t.d[c] = 0.0;
            t.h[c] = t.g[c];
        }
        if drunk > 0.0 {
            t.version += 1;
            t.mark_wet();
        }
        drunk
    }

    /// Does the tile `key` lie as the world gave it - asleep these
    /// [`SheetConfig::hold_after_s`], nothing wet in it but what was
    /// taken of the world's body, and that at the world's level? (It may
    /// be let go: the world has its water as it stands.)
    pub fn rests_as_given(&self, key: [i64; 2]) -> bool {
        let Some(t) = self.tile(key) else { return false };
        !t.awake && self.calm(t) && t.as_given(self.cfg.hold_dh_m, true)
    }

    /// (asleep for long enough to be held again, or let go)
    fn calm(&self, t: &Tile) -> bool {
        !t.awake && (self.steps.saturating_sub(t.slept)) as f32 * self.dt_last >= self.cfg.hold_after_s
    }

    /// The tile at `i` has come, or been moved there: who is beside it
    /// is found, and those beside it are told. (Who is beside whom used
    /// to be found again over all the tiles for each one that came or
    /// went - four lookups a tile there is, 59 us for each of 1,024
    /// armed by hand and as much for each let go: a lake's tiles given
    /// back and let go a hundred at once were some milliseconds of one
    /// step. `voxel --sheet-bench` says what it is now.)
    fn link(&mut self, i: usize) {
        let key = self.tiles[i].key;
        let mut beside = [NO; 4];
        for s in 0..4 {
            if let Some(&j) = self.index.get(&[key[0] + SIDES[s][0], key[1] + SIDES[s][1]]) {
                beside[s] = j as u32;
                self.beside[j][s ^ 1] = i as u32;
            }
        }
        self.beside[i] = beside;
        self.dirty = true;
    }

    /// (is who is beside whom as the tiles' places say? For a test.)
    pub fn beside_is_right(&self) -> bool {
        self.beside.len() == self.tiles.len()
            && self.tiles.iter().enumerate().all(|(i, t)| {
                self.index.get(&t.key) == Some(&i)
                    && (0..4).all(|s| self.beside[i][s] == self.index.get(&[t.key[0] + SIDES[s][0], t.key[1] + SIDES[s][1]]).map_or(NO, |&j| j as u32))
            })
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

    /// Take a tile away. What had been taken of the world's body in it is
    /// the world's again (counted as returned); what other sheet it had
    /// is lost.
    pub fn drop_tile(&mut self, key: [i64; 2]) {
        let Some(i) = self.index.remove(&key) else { return };
        let t = &self.tiles[i];
        // (not what lay where the body was dug into: the world has none there)
        let of_body = (0..CELLS).filter(|&c| t.body[c] > NONE && !t.is_cut(c)).map(|c| t.depth(c) as f64).sum::<f64>() * self.area();
        self.returned += of_body;
        self.lost += (0..CELLS).map(|c| t.depth(c) as f64).sum::<f64>() * self.area() - of_body;
        // (what its held cells had given goes with it: the body's gain)
        self.written_off += t.lent;
        for s in 0..4 {
            let j = self.beside[i][s];
            if j != NO {
                self.beside[j as usize][s ^ 1] = NO;
            }
        }
        self.tiles.swap_remove(i);
        self.flux.swap_remove(i);
        self.beside.swap_remove(i);
        if i < self.tiles.len() {
            // (the last tile has been moved into its place)
            self.index.insert(self.tiles[i].key, i);
            self.link(i);
        }
        self.dirty = true;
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

    /// Pour `volume_m3` onto the cell at a place (if its tile is armed):
    /// true if it was taken. Onto the world's body where it is held, it
    /// is the body's - and counted as lent to its tile, so that a spring
    /// over a lake has the lake taken there, and then fills it. (It used
    /// to be refused: a spring aimed at the lake, the first thing anyone
    /// does with one, did nothing.)
    pub fn pour(&mut self, x_m: f64, z_m: f64, volume_m3: f32) -> bool {
        let (key, c) = self.cell_of(x_m, z_m);
        let Some(&i) = self.index.get(&key) else { return false };
        let area = self.cfg.cell_m * self.cfg.cell_m;
        let t = &mut self.tiles[i];
        if t.g[c] >= 0.5 * WALL {
            return false;
        }
        if t.is_held(c) {
            t.lent -= volume_m3 as f64;
            self.poured += volume_m3 as f64;
            self.taken += volume_m3 as f64;
            if !t.awake || t.still_s > 0.0 {
                self.wake_about(key);
            }
            return true;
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

    /// A body has come to be in the sheet at a place, or more of it
    /// has, by `m3` cubic metres (less of it, if negative: it is coming
    /// out). So much is moved out of the cell under it into the cells
    /// beside it, in equal shares - it shoulders the liquid aside - or
    /// drawn in from them; and the step makes of that what it makes of
    /// any heap or hollow: a ring that goes out, and comes to rest.
    /// Returns what was moved (cubic metres, signed).
    ///
    /// Nothing is made or lost by it, and nothing is kept: the sheet
    /// does not know a body stands in it, and what was shouldered aside
    /// runs back under it - so a thing afloat lies as deep in the sheet
    /// as it did, and one written into the world where it sank is
    /// ground from then on, which lifts the liquid over it for good
    /// (`Sheets::arm`). No more is moved than the cell has over its
    /// film, nor into a cell whose ground stands over this one's
    /// surface, nor from or into the world's own body where it is held
    /// (that makes no wave).
    pub fn shoulder(&mut self, x_m: f64, z_m: f64, m3: f32) -> f32 {
        let (key, c) = self.cell_of(x_m, z_m);
        let Some(&i) = self.index.get(&key) else { return 0.0 };
        let area = self.cfg.cell_m * self.cfg.cell_m;
        let film = self.cfg.film_m;
        let t = &self.tiles[i];
        if t.g[c] >= 0.5 * WALL || t.is_held(c) {
            return 0.0;
        }
        // the cells beside it that may take liquid from it, or give it
        let (x, z, n) = ((c % TILE) as i64, (c / TILE) as i64, TILE as i64);
        let top = t.h[c] + t.base;
        let mut beside: [(usize, usize); 4] = [(usize::MAX, 0); 4];
        let mut any = 0;
        for s in 0..4 {
            let (nx, nz) = (x + SIDES[s][0], z + SIDES[s][1]);
            let (j, nc) = if nx < 0 || nz < 0 || nx >= n || nz >= n {
                if self.beside[i][s] == NO {
                    continue;
                }
                (self.beside[i][s] as usize, nx.rem_euclid(n) as usize + TILE * nz.rem_euclid(n) as usize)
            } else {
                (i, nx as usize + TILE * nz as usize)
            };
            let o = &self.tiles[j];
            let fits = if m3 > 0.0 { o.g[nc] + o.base < top } else { o.d[nc] > film };
            if o.g[nc] < 0.5 * WALL && !o.is_held(nc) && fits {
                beside[any] = (j, nc);
                any += 1;
            }
        }
        if any == 0 {
            return 0.0;
        }
        // (a depth each: what the cell gives, each of them takes - or
        // what the least of them has to give, each of them gives)
        let each = if m3 > 0.0 {
            fmin(m3, fmax(self.tiles[i].d[c] - film, 0.0) * area) / (any as f32 * area)
        } else {
            let least = beside[..any].iter().map(|&(j, nc)| self.tiles[j].d[nc] - film).fold(f32::MAX, fmin);
            -fmin(-m3 / (any as f32 * area), fmax(least, 0.0))
        };
        if each == 0.0 {
            return 0.0;
        }
        let put = |tiles: &mut Vec<Tile>, j: usize, at: usize, by: f32| {
            let t = &mut tiles[j];
            if t.d[at] <= 0.0 && by > 0.0 {
                t.wet += 1;
                t.wet8[at / TILE] |= 1 << ((at % TILE) / 8);
            }
            t.d[at] = fmax(t.d[at] + by, 0.0);
            t.h[at] = t.g[at] + t.d[at];
            t.version += 1;
        };
        for &(j, nc) in &beside[..any] {
            put(&mut self.tiles, j, nc, each);
        }
        // (the same depth, as many times as there are cells it went to)
        for _ in 0..any {
            put(&mut self.tiles, i, c, -each);
        }
        self.wake_about(key);
        self.shoulders += 1;
        each * any as f32 * area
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

    /// How the liquid at a place runs, m/s along x and z (nothing there,
    /// or at rest: 0).
    pub fn run(&self, x_m: f64, z_m: f64) -> [f32; 2] {
        let (key, c) = self.cell_of(x_m, z_m);
        self.index.get(&key).map_or([0.0; 2], |&i| self.run_at(i, c))
    }

    /// How the liquid over the cell `c` of the tile at `i` runs, m/s
    /// along x and z: what passes through the two faces it has each way,
    /// halved, over a cell's width and the liquid's depth.
    ///
    /// Worked out when it is asked for, of the cells a body is over, and
    /// not kept: a speed to every cell at every step would be two more
    /// numbers a cell for a million cells that nothing floats on.
    ///
    /// No faster than half as fast again as a wave runs on liquid so
    /// deep - which is what the faces themselves are held to
    /// ([`SheetConfig::froude`]): a film a centimetre deep, with what a
    /// deeper cell beside it sends through, has no such speed to carry
    /// a crate by. In a tile that is not stepped nothing runs, whatever
    /// its faces were left with.
    fn run_at(&self, i: usize, c: usize) -> [f32; 2] {
        let t = &self.tiles[i];
        let d = t.d[c];
        if !t.awake || d <= self.cfg.film_m {
            return [0.0; 2];
        }
        let f = &self.flux[i];
        let (x, z) = (c % TILE, c / TILE);
        // (the faces on a tile's near sides are its neighbours')
        let of = |side: usize| (self.beside[i][side] != NO).then(|| &self.flux[self.beside[i][side] as usize]);
        let west = if x > 0 { f.qx[c - 1] } else { of(WEST).map_or(0.0, |w| w.qx[c + TILE - 1]) };
        let south = if z > 0 { f.qz[c - TILE] } else { of(SOUTH).map_or(0.0, |s| s.qz[c + (TILE - 1) * TILE]) };
        let most = 1.5 * (self.cfg.gravity * d).sqrt();
        let per = 0.5 / (self.cfg.cell_m * d);
        [((west + f.qx[c]) * per).clamp(-most, most), ((south + f.qz[c]) * per).clamp(-most, most)]
    }

    /// Cubic metres of liquid in sheets (what the world's bodies hold is
    /// not counted: that is theirs).
    pub fn volume(&self) -> f64 {
        let mut sum = 0f64;
        for t in &self.tiles {
            for z in 0..TILE {
                // (with what the depths have yet to take: `Tile::carry`)
                let (row, carry) = (&t.d[z * TILE..(z + 1) * TILE], &t.carry[z * TILE..(z + 1) * TILE]);
                if t.held[z] == 0 {
                    sum += row.iter().zip(carry).map(|(&d, &c)| d as f64 + c as f64).sum::<f64>();
                } else {
                    sum += (0..TILE).filter(|&x| (t.held[z] >> x) & 1 == 0).map(|x| row[x] as f64 + carry[x] as f64).sum::<f64>();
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
    /// at 60 steps a second, 2.5 m at 10), and no face carries more than
    /// a quarter of what its cell has.
    ///
    /// **The world's bodies.** The face between a held cell and a column
    /// is open water ([`open_face`]), and a held tile keeps count of what
    /// its cells have given less what they have taken. Held cells become
    /// columns - are taken - in four ways:
    ///
    /// - *A pond*, a body of no more than [`SheetConfig::pond_cells`]
    ///   that lies wholly within armed tiles, whole when it is armed
    ///   ([`Sheets::ponds`]).
    /// - *By strain*, a tile: a column has stood
    ///   [`SheetConfig::release_m`] off the level of one of its held
    ///   cells for half a second, through a way a quarter of a metre
    ///   deep - a wave too large to leave by it, the lip of a breach.
    ///   So the taking goes as far as an inrush draws the surface down
    ///   by two centimetres, and no further.
    /// - *As one body*, all of it at once ([`Sheets::take_whole`]): a
    ///   body that lies wholly within [`SheetConfig::body_tiles`] armed
    ///   tiles, when what all its held tiles have given, with nothing
    ///   forgotten, comes to `release_m` over all its cells. Each held
    ///   cell is lowered by its share: nothing is made by the taking.
    ///   Until then it is a reservoir. To know it whole the rest of it
    ///   is asked for ([`StepNote::wants`]) once what is here of it has
    ///   given what the least such body would be taken for, and its
    ///   tiles are kept while it has that outstanding
    ///   ([`Sheets::keeps`]).
    /// - *Tile by tile*, in a sea - a body that goes on beyond
    ///   `body_tiles`, or for which no tile has come in
    ///   [`SheetConfig::measure_s`] (there are no more to be had): a
    ///   held tile when what it alone has given, forgetting it at the
    ///   rate of a trickle, comes to `release_m` over its own cells.
    ///
    /// A tile is taken only once the tiles beyond those of its edges the
    /// body reaches are armed (they are asked for), so that what is
    /// taken always has held cells or a shore round it; where no more
    /// tiles may be had it stays held, and gives and takes without end.
    /// What is left held of a body beside a tile just taken - a few
    /// cells with nothing of the world's beyond them - is taken with it
    /// ([`Sheets::remnants_about`]). A taken tile asleep at the world's
    /// level is held again ([`SheetConfig::hold_after_s`]); one at rest
    /// at another level stays taken, asleep.
    ///
    /// Why a body is judged as one. Tile by tile was the only rule, and
    /// what a crater draws passes through the tiles round it: each was
    /// taken for it in its turn, and refilled at a trickle a tile. On
    /// the test scene's lake (231 tiles; `voxel --lake-test <s> --dig
    /// <r>` at one shore), tiles of it taken at the most, and when
    /// nothing was stepped any more:
    ///
    /// | crater | tile by tile | as one body |
    /// |---|---|---|
    /// | 8 m, 1,300 m3 | 39, 190 s | 35, 190 s |
    /// | 12 m (the viewer's X), 4,100 m3 | 113, 420 s | 64, 270 s |
    /// | 16 m, 10,000 m3 | 161, 133 stepped still at 900 s | 94, 400 s |
    /// | 30 m, 7 cm of the lake | all 231; 196 stepped at 600 s and the last held cells giving for ever | all, at once when it had given 18,800 m3; 94 stepped at 900 s, none from 1,280 s on |
    ///
    /// (The tiles a crater's own inrush strains are most of what is
    /// still taken: a 12 m hole at a shore draws the lake down by 2 cm
    /// over some sixty tiles for a minute. And a lake leaking under a
    /// trickle, which tile by tile never fell, falls: the test of it has
    /// one of four tiles taken whole after 808 s at 0.4 m3/s.) The price
    /// is the asking: the lake's 235 tiles, 12 s of the threads that
    /// find ground, at the first crater over a few metres - and kept
    /// from then on, 112 KB each, not stepped.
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
            crit: if cfg.froude > 0.0 { cfg.froude * l * cfg.gravity.sqrt() } else { f32::MAX },
            wave: l * cfg.gravity.sqrt(),
            way: cfg.strain_way_m,
            release: cfg.release_m,
        };
        // a tile is stepped if it is awake, or a tile beside it is (liquid
        // may be on its way in)
        self.stepped.clear();
        for (i, t) in self.tiles.iter().enumerate() {
            let near = self.beside[i].iter().any(|&j| j != NO && self.tiles[j as usize].awake);
            self.stepped.push(t.awake || near);
        }
        // (with nothing to step, the tiles are not gone over at all:
        // handing a thousand sleeping tiles to the threads and back was
        // a tenth of a millisecond of a busy machine's step)
        // (And with liquid in a few tiles only, they are gone over here
        // and not handed to the threads: a tile is ten microseconds of
        // one thread, and waking sixteen to share out a pond is more
        // than that on a quiet machine and milliseconds on a busy one -
        // the dearest steps of a run by the clock were those.)
        let busy = (0..self.tiles.len()).filter(|&i| self.stepped[i] && (self.tiles[i].wet > 0 || self.tiles[i].rim8.iter().any(|&m| m != 0))).count();
        let (tiles, beside, stepped) = (&self.tiles, &self.beside, &self.stepped);
        if busy > 16 {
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
        } else if stepped.iter().any(|&s| s) {
            for (i, f) in self.flux.iter_mut().enumerate() {
                if stepped[i] {
                    faces(i, f, tiles, beside, stepped, &k);
                }
            }
            let flux = &self.flux;
            for (i, t) in self.tiles.iter_mut().enumerate() {
                if stepped[i] {
                    depths(i, t, flux, beside, stepped, &k);
                }
            }
        }

        let mut note = StepNote::default();
        self.steps += 1;
        self.dt_last = dt;
        // (a column standing off a held cell's level strains the tile the
        // held cell is in: this one, or the one to +x or +z)
        self.strained.clear();
        self.strained.resize(self.tiles.len(), false);
        for i in 0..self.tiles.len() {
            if self.stepped[i] {
                let strain = std::mem::take(&mut self.flux[i].strain);
                self.strained[i] |= strain[0];
                for (s, side) in [(1, EAST), (2, NORTH)] {
                    if strain[s] && self.beside[i][side] != NO {
                        self.strained[self.beside[i][side] as usize] = true;
                    }
                }
            }
        }
        let forgets = 1.0 - (dt / cfg.trickle_s.max(dt)) as f64;
        if self.dirty {
            self.regroup();
        }
        let mut asks: Vec<usize> = Vec::new();
        for i in 0..self.tiles.len() {
            if !self.stepped[i] {
                continue;
            }
            let t = &mut self.tiles[i];
            if t.held_n > 0 {
                // (a trickle is forgotten only in a sea: of a body judged
                // as one, all it has given counts)
                t.lent = t.lent * if t.sea { forgets } else { 1.0 } + (t.gave - t.took) * area as f64;
                t.strain_s = if self.strained[i] { t.strain_s + dt } else { fmax(t.strain_s - dt, 0.0) };
                // (as over no less than a quarter of a tile: a tile with a
                // corner of the lake in it passes what the lake beyond
                // gives, and would be taken for a bucketful)
                let over = t.held_n.max((CELLS / 4) as u32) as f64 * area as f64;
                if t.strain_s > cfg.strain_s || (t.sea && t.lent.abs() > cfg.release_m as f64 * over) {
                    asks.push(i);
                }
            }
            self.given += std::mem::take(&mut t.gave) * area as f64;
            self.taken += (std::mem::take(&mut t.took) + t.soaked) * area as f64;
            self.soaked += std::mem::take(&mut t.soaked) * area as f64;
            if t.moved || self.flux[i].stir {
                t.still_s = 0.0;
                t.awake = true;
            } else {
                t.still_s += dt;
                if t.still_s > cfg.rest_s && t.awake {
                    t.awake = false;
                    t.slept = self.steps;
                    if cfg.soak_m_s > 0.0 && t.wet > 0 {
                        let drunk = Self::dry(t, cfg.soak_below_m) * area as f64;
                        self.soaked += drunk;
                        self.taken += drunk;
                    }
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
        // Held tiles that are to be taken: once there is a tile beyond
        // each edge the body reaches (asked for, if not).
        for i in asks {
            let t = &self.tiles[i];
            let mut ringed = true;
            for s in 0..4 {
                if t.edge_body[s] && self.beside[i][s] == NO {
                    note.wants.push([t.key[0] + SIDES[s][0], t.key[1] + SIDES[s][1]]);
                    ringed = false;
                }
            }
            if ringed {
                self.take(i);
            }
        }
        // Bodies judged as one. (The tiles are as they were when the
        // bodies were last found: none comes or goes within a step.)
        self.sums();
        let measure_at = self.measure_at();
        let mut measured = Vec::new();
        for g in 0..self.groups.len() as u32 {
            let body = self.groups[g as usize];
            if body.sea || body.held == 0 {
                continue;
            }
            if body.closed {
                // all of it is here: taken when it has given, all told,
                // what would move all of it by `release_m`
                if body.lent.abs() > cfg.release_m as f64 * body.cells as f64 * area as f64 {
                    self.take_whole(g);
                }
            } else if body.lent.abs() > measure_at {
                // not all here, and what is here of it has given what
                // the least body that is no pond would be taken for: the
                // rest of it is asked for, until it is known whole - or
                // for a sea, if it goes on too far, or no tile comes for
                // it any more
                let of = |i: usize| self.group[i] == g;
                let first = (0..self.tiles.len()).filter(|&i| of(i)).map(|i| self.tiles[i].key).min().unwrap();
                let waited = match self.measured.iter().find(|m| m.0 == first) {
                    Some(m) if m.1 == body.tiles => m.2 + dt,
                    _ => 0.0,
                };
                if waited > cfg.measure_s {
                    for i in 0..self.tiles.len() {
                        if self.group[i] == g {
                            self.tiles[i].sea = true;
                        }
                    }
                    self.dirty = true;
                    continue;
                }
                measured.push((first, body.tiles, waited));
                for i in 0..self.tiles.len() {
                    let t = &self.tiles[i];
                    for s in 0..4 {
                        if self.group[i] == g && t.edge_body[s] && self.beside[i][s] == NO {
                            note.wants.push([t.key[0] + SIDES[s][0], t.key[1] + SIDES[s][1]]);
                        }
                    }
                }
            }
        }
        self.measured = measured;
        // Taken tiles that lie as the world gave them: held again.
        if self.steps % 32 == 0 {
            for i in 0..self.tiles.len() {
                let t = &self.tiles[i];
                if t.loose() && self.calm(t) && t.as_given(cfg.hold_dh_m, false) {
                    // None beside it awake - and none beside it, where
                    // the body goes on over their shared edge, taken and
                    // not itself lying as the world gave it. (Whether a
                    // tile lies so is not asked of its shallows, so one
                    // with nothing but a shelf always does: it was held
                    // again beside a lake standing 7 cm low, and one
                    // cell of shelf a centimetre and a half deep ran
                    // into the lake at 3 l/s through each of two faces
                    // for as long as anyone looked, four tiles stepped:
                    // `voxel --lake-test 2400 --dig 30`.)
                    let quiet = (0..4).all(|s| {
                        let j = self.beside[i][s];
                        j == NO || {
                            let n = &self.tiles[j as usize];
                            !n.awake && !(t.edge_body[s] && n.edge_body[s ^ 1] && n.loose() && !n.as_given(cfg.hold_dh_m, false))
                        }
                    });
                    if quiet {
                        self.give_back(i);
                    }
                }
            }
        }
        note.wants.append(&mut self.pond_wants);
        note.wants.retain(|k| !self.index.contains_key(k));
        note.wants.sort_unstable();
        note.wants.dedup();
        // (for whoever asks, before the next step, what is to be kept)
        if self.dirty {
            self.regroup();
        }
        note
    }

    /// What each body's tiles have given, and how much of it is held,
    /// added up again (the bodies themselves as they were last found).
    fn sums(&mut self) {
        if self.dirty || self.group.len() != self.tiles.len() {
            self.regroup();
            return;
        }
        for g in &mut self.groups {
            (g.lent, g.held, g.cells) = (0.0, 0, 0);
        }
        for (i, t) in self.tiles.iter().enumerate() {
            if self.group[i] != NO {
                let g = &mut self.groups[self.group[i] as usize];
                g.lent += t.lent;
                g.held += t.held_n as u64;
                g.cells += t.body_n as u64;
            }
        }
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
        // (the faces between the world's body and a column are open
        // water: few, and done again one by one)
        let held = t.held[z];
        let span = if n == TILE { u64::MAX } else { ((1u64 << n) - 1) << x0 };
        let beyond = east.map_or((held >> (TILE - 1)) & 1, |e| e.held[z] & 1);
        let mut edge = (held ^ ((held >> 1) | (beyond << (TILE - 1)))) & span;
        while edge != 0 {
            let x = edge.trailing_zeros() as usize;
            edge &= edge - 1;
            let a_held = (held >> x) & 1 != 0;
            let (q, strained) = open_face(hh[x], hh[x + 1], dd[x], dd[x + 1], a_held, k);
            f.qx[r + x] = q;
            f.strain[if a_held || x + 1 < TILE { 0 } else { 1 }] |= strained;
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
        let beyond = if z + 1 < TILE { t.held[z + 1] } else { north.map_or(held, |nn| nn.held[0]) };
        let mut edge = (held ^ beyond) & span;
        while edge != 0 {
            let x = edge.trailing_zeros() as usize;
            edge &= edge - 1;
            let a_held = (held >> x) & 1 != 0;
            let j = x - x0;
            let (q, strained) = open_face(ha[j], hb[j], da[j], db[j], a_held, k);
            f.qz[r + x] = q;
            f.strain[if a_held || z + 1 < TILE { 0 } else { 2 }] |= strained;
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
        let carry = &mut t.carry[r + x0..r + x1];
        let held = (t.held[z] >> x0) & (if n == TILE { u64::MAX } else { (1u64 << n) - 1 });
        let mut thin = 0u32;
        if held == 0 {
            for j in 0..n {
                let net = qa[j] - qb[j] + qs[j] - qn[j];
                // (with what the depth could not take the last time, and
                // what it cannot take of this kept for the next)
                let more = k.dta * net + carry[j];
                let nd = fmax(d[j] + more, 0.0);
                carry[j] = more - (nd - d[j]);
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
                let more = k.dta * net + carry[j];
                let nd = fmax(d[j] + more, 0.0);
                carry[j] = more - (nd - d[j]);
                d[j] = nd;
                h[j] = g[j] + nd;
                thin |= ((nd > 0.0) & (nd < k.soak_below)) as u32;
            }
        }
        if thin != 0 && k.soak > 0.0 {
            // What the ground drinks of a film. Not where the world
            // gives a body (a lake's bed drinks nothing: its shallows,
            // once they were columns, were drunk and filled again from
            // the lake for as long as anyone looked, and no tile of a
            // taken lake's shore ever lay still), nor beside liquid
            // that stands deeper - the edge of a pool is wet ground, and
            // the pool is not to be drunk through it.
            for x in x0..x1 {
                let c = r + x;
                let v = t.d[c];
                if (t.held[z] >> x) & 1 != 0 || v <= 0.0 || v >= k.soak_below || t.body[c] > NONE {
                    continue;
                }
                // (deeper, and standing over this cell's ground: a
                // splash left on the shore above a lake is drunk)
                let deep = |n: usize| t.d[n] >= k.soak_below && t.h[n] > t.g[c];
                if (x > 0 && deep(c - 1)) || (x + 1 < TILE && deep(c + 1)) || (z > 0 && deep(c - TILE)) || (z + 1 < TILE && deep(c + TILE)) {
                    continue;
                }
                let s = fmin(k.soak, v);
                t.d[c] = v - s;
                t.h[c] = t.g[c] + t.d[c];
                soaked += s as f64;
                // (A film being drunk is at rest all the same: what is
                // left of it when its tile falls asleep is drunk then,
                // `Sheets::dry`. While drinking kept a tile awake, a
                // shore a taken lake lapped at by a hair's breadth was
                // wetted and drunk by turns for ever, and the lake's
                // tiles beside it were never given back.)
            }
        }
        // which eights of the row have a column with liquid, and how many cells
        let d = &t.d[r + x0..r + x1];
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
use crate::voxels::{Grounds, WorldVoxels};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{mpsc, Arc};

/// The ground of some cells of a tile, come back from the thread that
/// asked the world for it.
struct Armed {
    key: [i64; 2],
    /// Which cells: from `lo` up to `hi` (x, z).
    lo: [usize; 2],
    hi: [usize; 2],
    ground: Vec<f32>,
    body: Vec<f32>,
    /// How high what the world still has of its body stands (`body`
    /// itself where nothing has been dug out of it).
    left: Vec<f32>,
    /// The step it was asked in, and how long the asking took.
    asked: u64,
    ms: f32,
    /// Asked only to learn whether the world has liquid there: of a tile
    /// that is not armed, where the world has changed.
    probe: bool,
}

impl Armed {
    fn whole(&self) -> bool {
        self.lo == [0, 0] && self.hi == [TILE, TILE]
    }
}

/// An asking for ground that is out: of which tile and which cells of
/// it (`lo` up to `hi`), made in what step, and whether only to learn
/// if the world has liquid there.
struct Asked {
    key: [i64; 2],
    step: u64,
    probe: bool,
    lo: [usize; 2],
    hi: [usize; 2],
}

/// Whose a place over the ground is, of liquid that could be a sheet's
/// or could be voxels of the world ([`Sheeted::place`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// No tile is there, and none is on its way.
    Unknown,
    /// The ground there is being found - a tile asked for, or cells of
    /// one asked for again since the world changed over them: not to
    /// be said until it has come.
    Coming,
    /// A cell nothing gets over (ground the tile has as a wall).
    Shut,
    /// A cell the world's own body is held over: its ground, and the
    /// level the body stands at, metres up.
    Held { ground: f32, level: f32 },
    /// A cell a sheet lies on or may: its ground, metres up. `body`:
    /// the world gives a body over it, which has been taken there or
    /// dug into - the world's own liquid over the cell is a column of
    /// the sheets'.
    Open { ground: f32, body: bool },
}

/// The sheets of a simulation's world: tiles armed from the world's own
/// voxels as liquid comes to them, stepped with the rest, and shown.
///
/// **A tile's ground is never found on the simulation's thread.** It is
/// some thousands of questions to the world - 15 to 25 ms a tile of the
/// test scene's hillside, more than a step has - and was asked for where
/// it was wanted, two tiles a step: a flood front opening tiles held
/// every body and every gas in the world to half speed. Now it is asked
/// for on threads of its own (few: the simulation's step wants the
/// machine's), ahead of the liquid ([`StepNote::wants`]), and what has
/// come is taken at the start of a step. Until a tile's ground has come
/// the liquid stops at its edge as at a wall, as it always did.
pub struct Sheeted {
    pub sheets: Sheets,
    /// A cell's edge in voxels (a multiple of 4).
    pub cell_vox: i64,
    /// What the sheets are of, to a body in them (its weight is what
    /// bears the body up): a material of the simulation's. 0: not said -
    /// as heavy as water.
    pub material: u8,
    /// No more tiles than this are kept: past it, a tile is armed only
    /// in place of a dry one - the furthest dry one from it - and with no
    /// dry one, a sheet that would run further stops at the last tile's
    /// edge, as at a wall.
    pub most_tiles: usize,
    /// Does a step wait for ground that is due and has not come? Not on
    /// the simulation's own thread, which runs by the clock
    /// ([`crate::runner::RealTime`]): there ground is taken when it has
    /// come. A run that is not by the clock - a test, a run of pictures
    /// with no window - takes it exactly [`Sheeted::arm_after`] steps
    /// after it was asked, waiting if it must: so such a run is the same
    /// every time, and sees its ground as late as a run by the clock
    /// would (three steps are 50 ms).
    pub waits: bool,
    pub arm_after: u64,
    armers: Arc<rayon::ThreadPool>,
    tx: mpsc::Sender<Armed>,
    rx: mpsc::Receiver<Armed>,
    /// Whole tiles asked for and not in yet, and the step each ask of
    /// any kind was made in.
    asking: BTreeMap<[i64; 2], u64>,
    /// (every ask that is out: of which tile, made in what step, and
    /// whether only to learn if the world has liquid there)
    out: Vec<Asked>,
    /// What has come and is not yet due, or waits on a whole tile asked
    /// before it.
    come: Vec<Armed>,
    /// Where the world was asked whether it has liquid and had none (a
    /// tile, and of it the eight-cell square a change lay about), and
    /// until what step that is taken for the answer: rubble comes to
    /// rest eight pieces a step, on the same few squares of a hillside
    /// - asked of each piece, the blast test was a tenth slower.
    dry: HashMap<([i64; 2], [usize; 2]), u64>,
    /// Tiles to be asked for, and between what heights (voxels) if no
    /// tile beside them says.
    wanted: VecDeque<([i64; 2], Option<(i64, i64)>)>,
    /// Boxes of the world's voxels changed from outside since the last step.
    disturbed: Vec<([i64; 3], [i64; 3])>,
    /// Springs: where liquid comes out of the ground (metres: x, y, z),
    /// how much of it a second, and what of it is yet to be poured (its
    /// tile's ground has not come).
    pub springs: Vec<([f64; 3], f32, f32)>,
    scene_springs: std::collections::BTreeMap<voxel_ecs::id::Id, ([f64; 3], f32, f32)>,
    /// Liquid to be poured once, when its tile is there.
    pours: Vec<([f64; 3], f32)>,
    shown: HashMap<[i64; 2], Shown>,
    /// What was last handed over, and what the tiles were then (how
    /// many, their counts of changes added up, how many awake): while
    /// that is the same and none is awake, nothing is looked at.
    listed: Vec<SheetShot>,
    stamp: (usize, u64, usize),
    /// How many shots have been made: each has its number for a version,
    /// so that none is ever taken for another, of whatever tile.
    shots_made: u64,
    pub stats: SheetStats,
    steps: u64,
}

/// A tile of liquid as it is to be drawn: what whoever draws the world
/// is handed, a tile at a time, of every tile that has anything for it.
///
/// **What is the world's and what is the simulation's.** Over a cell
/// marked in `held` the liquid is the world's own and is in the world as
/// the world draws it; `top` and `deep` say where it stands all the
/// same. Everything else with a `top` is the simulation's to draw. A
/// tile is `taken` when the world's own liquid over it is to be treated
/// as gone - the simulation has it, and it no longer stands where the
/// world would draw it. That is said later than the simulation takes a
/// tile, and unsaid sooner than it gives one back: a tile is taken for
/// two centimetres' worth of lending, and for as long as no cell of it
/// would be drawn a voxel off the world's level it is shown as held -
/// the world's own water, bent rays and all - so a splash that never
/// moves a voxel changes nothing in the picture, and the moment of
/// taking is not to be seen.
///
/// **When it changes.** `version` rises only when what would be drawn
/// has: some cell's surface an eighth of a voxel from where it was last
/// shown (or come, or gone), the depth under one half a voxel from it
/// (the ground dug away under a held cell: its surface is the body's
/// level still), or a bit of `held`, `film` or `taken` another. A tile
/// at rest is the same shot, the same slices, step after step - and
/// with every tile at rest nothing is looked at, and the list handed
/// over is the one that was ([`Sheeted::show`]).
///
/// **A tile with no surface at all** is handed over when it is `taken`:
/// what was taken of the world's body there has run out, and that the
/// world's water is to be treated as gone is all there is to say of it
/// (`span` is then [`NONE`] twice).
#[derive(Clone, Debug)]
pub struct SheetShot {
    pub key: [i64; 2],
    pub version: u64,
    /// A cell's edge (metres): the tile's low corner is at `key` times
    /// [`TILE`] of them.
    pub cell_m: f32,
    /// The lowest and the highest surface in it.
    pub span: [f32; 2],
    /// The surface over each cell, metres up (x within z, [`TILE`] a
    /// side); [`NONE`] where there is no liquid. Over a held cell: the
    /// body's level.
    pub top: Arc<[f32]>,
    /// How deep the liquid is under it (0: none).
    pub deep: Arc<[f32]>,
    /// A bit a cell (a word a row, bit x): its liquid is the world's own
    /// and still the world's to draw.
    pub held: Arc<[u64; TILE]>,
    /// A bit a cell: only wet - liquid under half a voxel deep, not to
    /// be drawn as a surface. (With an eighth of a voxel's play: a cell
    /// said to be a film is one until it is five eighths deep, and one
    /// said not to be until it is three - lying at the half, it would
    /// be a film and a surface by turns.)
    pub film: Arc<[u64; TILE]>,
    /// Every cell has liquid and all of it rounds to one voxel's level:
    /// that level (metres).
    pub level: Option<f32>,
    /// Its liquid moved within the last quarter of a second
    /// ([`Tile::runs`]): a river that stands where it stood is running
    /// all the same. (It used to say that what is drawn had changed,
    /// which a steady river's does not.) It changes without `version`
    /// changing: nothing that is drawn of the cells has.
    pub runs: bool,
    /// The world's own liquid over this tile is the simulation's now,
    /// and stands elsewhere than the world would draw it: the world's
    /// there is to be treated as gone.
    pub taken: bool,
}

/// What is kept of a tile between one showing and the next.
struct Shown {
    /// (None: there is nothing of it to hand over, as it was when it
    /// was last looked at - all its liquid is the world's, where the
    /// world has it. Kept so that it is not looked at again until
    /// something in it has changed: a lake's worth of tiles taken and
    /// lying at the world's level were looked at at every step.)
    shot: Option<SheetShot>,
    /// The tile's own count of changes when it was last looked at, and
    /// of the times its ground had been found when the shot was made.
    seen: u64,
    arms: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SheetStats {
    pub tiles: u32,
    pub awake: u32,
    pub wet_cells: u32,
    /// Milliseconds of the simulation's thread the last step's liquid
    /// took (taking in ground that had come, pouring, the step itself),
    /// and - where a step waits for ground ([`Sheeted::waits`]) - how
    /// long it waited.
    pub step_ms: f32,
    pub wait_ms: f32,
    /// ... and of `step_ms`, what taking in the ground that had come
    /// took (with the look for ponds each tile has), and the step of
    /// the liquid itself.
    pub in_ms: f32,
    pub run_ms: f32,
    /// The longest any asking for ground has taken, on its own threads
    /// (milliseconds), and all of them together.
    pub arm_ms: f32,
    pub arm_ms_all: f32,
    /// How many times ground has been asked for, of how many cells in
    /// all, and how many tiles have been armed and let go.
    pub asked: u64,
    pub asked_cells: u64,
    pub armed: u64,
    pub dropped: u64,
    /// Steps in which a tile was wanted, no more might be kept, and
    /// there was none to give up for it: liquid is standing at the
    /// edge of what there are tiles for.
    pub walled: u64,
}

impl Sheeted {
    pub fn new(cfg: SheetConfig) -> Self {
        let cell_vox = ((cfg.cell_m / crate::VOXEL_M / 4.0).round() as i64).max(1) * 4;
        let cfg = SheetConfig { cell_m: cell_vox as f32 * crate::VOXEL_M, ..cfg };
        let (tx, rx) = mpsc::channel();
        // (a quarter of the machine's threads, four at the most: ground
        // is asked for while the simulation steps, and the step's own
        // passes want the rest)
        // (LV_SHEET_ARMERS=n: another number of them, to measure by. A
        // tile of the test scene's hillside is 54 ms of one thread, 18 on
        // four, 12 on sixteen.)
        let threads = std::env::var("LV_SHEET_ARMERS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or((std::thread::available_parallelism().map_or(4, |n| n.get()) / 4).clamp(1, 4));
        let armers = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("sheet-ground-{i}"))
            .build()
            .expect("threads to ask for ground on");
        Self {
            sheets: Sheets::new(cfg),
            cell_vox,
            material: 0,
            most_tiles: 1024,
            waits: true,
            arm_after: 3,
            armers: Arc::new(armers),
            tx,
            rx,
            asking: BTreeMap::new(),
            out: Vec::new(),
            come: Vec::new(),
            dry: HashMap::new(),
            wanted: VecDeque::new(),
            disturbed: Vec::new(),
            springs: Vec::new(),
            scene_springs: Default::default(),
            pours: Vec::new(),
            shown: HashMap::new(),
            listed: Vec::new(),
            stamp: (0, 0, 0),
            shots_made: 0,
            stats: SheetStats::default(),
            steps: 0,
        }
    }

    fn tile_vox(&self) -> i64 {
        self.cell_vox * TILE as i64
    }

    /// Ask the world, on another thread, for the ground under the cells
    /// `lo..hi` of the tile `key`, looking between two heights (voxels).
    ///
    /// `probe`: only to learn whether the world has liquid there - and
    /// then three cells more all round are looked at, over the tile's
    /// edge if they lie so (a body that near may run in). They used to
    /// stop at the edge: a pit dug up to a tile's last column, with the
    /// lake beginning in the next tile's first, was found to have no
    /// liquid beside it, and stayed dry against the lake.
    fn ask(&mut self, grounds: &Grounds, key: [i64; 2], lo: [usize; 2], hi: [usize; 2], y_hi: i64, y_lo: i64, probe: bool) {
        let (tx, grounds, cell, t, asked) = (self.tx.clone(), grounds.clone(), self.cell_vox, self.tile_vox(), self.steps);
        self.out.push(Asked { key, step: asked, probe, lo, hi });
        let more = if probe { 3 } else { 0 };
        let n = [hi[0] - lo[0] + 2 * more, hi[1] - lo[1] + 2 * more];
        self.stats.asked += 1;
        self.stats.asked_cells += (n[0] * n[1]) as u64;
        self.armers.spawn(move || {
            let began = std::time::Instant::now();
            let (x0, z0) = (key[0] * t + (lo[0] as i64 - more as i64) * cell, key[1] * t + (lo[1] as i64 - more as i64) * cell);
            let (ground, body, left) = grounds.tops_left(x0, z0, n, cell, y_hi, y_lo);
            let _ = tx.send(Armed { key, lo, hi, ground, body, left, asked, ms: began.elapsed().as_secs_f32() * 1e3, probe });
        });
    }

    /// Take in the ground that has come (and is due). Returns how long
    /// was waited for any, milliseconds.
    fn take_in(&mut self) -> f32 {
        let mut waited = 0.0;
        let got = |this: &mut Self, a: Armed| {
            if let Some(i) = this.out.iter().position(|o| (o.key, o.step, o.probe, o.lo, o.hi) == (a.key, a.asked, a.probe, a.lo, a.hi)) {
                this.out.swap_remove(i);
            }
            this.come.push(a);
        };
        while let Ok(a) = self.rx.try_recv() {
            got(self, a);
        }
        let due = |this: &Self, asked: u64| !this.waits || asked + this.arm_after <= this.steps;
        if self.waits && self.out.iter().any(|o| due(self, o.step)) {
            let began = std::time::Instant::now();
            while self.out.iter().any(|o| due(self, o.step)) {
                let Ok(a) = self.rx.recv() else { break };
                got(self, a);
            }
            waited = began.elapsed().as_secs_f32() * 1e3;
        }
        // in the order they were asked: a whole tile before what was
        // asked of a part of it since
        self.come.sort_by_key(|a| (a.asked, !a.whole() || a.probe, a.key, a.lo));
        let mut i = 0;
        while i < self.come.len() {
            let a = &self.come[i];
            // (a part of a tile whose whole has been asked for and has
            // not come waits for it)
            let early = !a.whole() && !a.probe && self.asking.get(&a.key).is_some_and(|&s| s <= a.asked);
            // (... and so does whatever was asked of a tile after
            // something that is still out. Stepping by the clock, what
            // has come is taken in as it comes: a small part asked for
            // later came back before a larger one asked earlier, which
            // then laid its older ground over it - and that stayed
            // until something else was dug there.)
            let early = early || (!a.probe && self.out.iter().any(|o| !o.probe && o.key == a.key && o.step < a.asked));
            if !due(self, a.asked) || early {
                i += 1;
                continue;
            }
            let a = self.come.remove(i);
            self.stats.arm_ms = self.stats.arm_ms.max(a.ms);
            self.stats.arm_ms_all += a.ms;
            if a.probe {
                // (a body of the world's beside what changed: the tile is
                // wanted, for what may run out of it; none: none for the
                // next ten seconds either - the world's own liquid comes
                // from nowhere)
                if !a.body.iter().any(|&b| b > NONE) {
                    if self.dry.len() > 4096 {
                        self.dry.clear();
                    }
                    self.dry.insert((a.key, [(a.lo[0] + a.hi[0]) / 16, (a.lo[1] + a.hi[1]) / 16]), self.steps + 600);
                } else {
                    let (low, high) = a.ground.iter().filter(|g| **g < 0.5 * WALL).fold((f32::MAX, f32::MIN), |(l, h), &g| (l.min(g), h.max(g)));
                    let v = crate::VOXEL_M;
                    self.want(a.key, Some((((high + 16.0) / v) as i64, ((low - 48.0) / v) as i64)));
                }
                continue;
            }
            if a.whole() {
                self.asking.remove(&a.key);
                self.stats.armed += 1;
            } else if !self.sheets.has(a.key) {
                continue; // (let go since)
            }
            self.sheets.arm_cut(a.key, a.lo, a.hi, &a.ground, &a.body, &a.left);
        }
        waited
    }

    /// The heights between which the ground of a tile is to be looked
    /// for, by the tiles there are beside it: a little above the highest
    /// surface among them, well below their lowest ground. (Only where
    /// to begin: see [`Grounds::tops`].)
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
    /// second, from now on. Its tile is asked for if it is not there.
    pub fn spring(&mut self, at: [f64; 3], m3_s: f32) {
        self.want_at(at);
        self.springs.push((at, m3_s, 0.0));
    }

    /// Set or remove one authored spring. An edit to the rate at the same
    /// outlet keeps the volume still waiting for its ground.
    pub fn scene_spring(&mut self, id: voxel_ecs::id::Id, source: Option<([f64; 3], f32)>) {
        if let Some((at, rate)) = source {
            self.want_at(at);
            let owed = self.scene_springs.get(&id).filter(|s| s.0 == at).map_or(0.0, |s| s.2);
            self.scene_springs.insert(id, (at, rate, owed));
        } else {
            self.scene_springs.remove(&id);
        }
    }

    /// Pour so much at a place, once (when its tile is there).
    pub fn pour(&mut self, at: [f64; 3], m3: f32) {
        self.want_at(at);
        self.pours.push((at, m3));
    }

    /// Pour a ball of liquid `radius` metres across the half, let go with
    /// its middle at `centre` (metres): over each cell of ground under
    /// it as much as the ball has over that cell, once, when the ground
    /// is there - all of the ball, to the cubic centimetre. Returns how
    /// much that is, cubic metres.
    ///
    /// What a bucket, or a game, pours on the ground: it lies there as
    /// the ball's own heap for a step and runs off as a sheet. (It used
    /// to be put into the world as voxels and run a voxel at a time -
    /// `crate::fluid` - which is not what liquid in the open is any
    /// more.)
    pub fn pour_ball(&mut self, centre: [f64; 3], radius: f64) -> f64 {
        let cell = self.sheets.cfg.cell_m as f64;
        let (cx, cz) = ((centre[0] / cell).floor() as i64, (centre[2] / cell).floor() as i64);
        let reach = (radius / cell).ceil() as i64 + 1;
        // (how high the ball stands over each cell: at sixteen places of it)
        let mut over: Vec<([f64; 2], f64)> = Vec::new();
        for z in cz - reach..=cz + reach {
            for x in cx - reach..=cx + reach {
                let mut high = 0.0;
                for k in 0..16 {
                    let at = [(x as f64 + (0.125 + 0.25 * (k % 4) as f64)) * cell, (z as f64 + (0.125 + 0.25 * (k / 4) as f64)) * cell];
                    let d2 = (at[0] - centre[0]).powi(2) + (at[1] - centre[2]).powi(2);
                    high += 2.0 * (radius * radius - d2).max(0.0).sqrt() / 16.0;
                }
                if high > 0.0 {
                    over.push(([(x as f64 + 0.5) * cell, (z as f64 + 0.5) * cell], high));
                }
            }
        }
        // (a ball smaller than a cell may stand over none of those places)
        if over.is_empty() {
            over.push(([centre[0], centre[2]], 1.0));
        }
        let all = 4.0 / 3.0 * std::f64::consts::PI * radius.max(0.0).powi(3);
        let sum: f64 = over.iter().map(|o| o.1).sum();
        for (at, high) in over {
            self.pour([at[0], centre[1], at[1]], (all * high / sum) as f32);
        }
        all
    }

    /// Whose the ground under the voxel column `x`, `z` is, as the
    /// sheets have it now. For the liquid that runs a voxel at a time
    /// (`crate::fluid`) to ask before it puts a voxel anywhere, or
    /// moves one: over ground a sheet can lie on, liquid in the open is
    /// the sheets' and no one else's.
    ///
    /// [`Place::Coming`] while the ground there is on its way - and
    /// from the moment the sheets are told the world has changed there
    /// ([`disturbed`]), before they have so much as asked: between a
    /// dig and the ground under it being known again are some steps,
    /// and what is said of the place in them would be said of the
    /// ground as it was. (A crater's floor taken for "under the
    /// ground", for the three steps it takes to learn it is a crater:
    /// the lake let in there a voxel at a time, and the sheet after it.)
    pub fn place(&self, x: i64, z: i64) -> Place {
        let (m, n) = (self.cell_vox, TILE as i64);
        if self.disturbed.iter().any(|(lo, hi)| x >= lo[0] - m && x <= hi[0] + m && z >= lo[2] - m && z <= hi[2] + m) {
            return Place::Coming;
        }
        let (cx, cz) = (x.div_euclid(m), z.div_euclid(m));
        let key = [cx.div_euclid(n), cz.div_euclid(n)];
        let cell = [cx.rem_euclid(n) as usize, cz.rem_euclid(n) as usize];
        let within = |lo: &[usize; 2], hi: &[usize; 2]| cell[0] >= lo[0] && cell[0] < hi[0] && cell[1] >= lo[1] && cell[1] < hi[1];
        if self.out.iter().any(|o| !o.probe && o.key == key && within(&o.lo, &o.hi))
            || self.come.iter().any(|a| !a.probe && a.key == key && within(&a.lo, &a.hi))
        {
            return Place::Coming;
        }
        let Some(t) = self.sheets.tile(key) else {
            let coming = self.asking.contains_key(&key) || self.wanted.iter().any(|w| w.0 == key);
            return if coming { Place::Coming } else { Place::Unknown };
        };
        let c = cell[0] + TILE * cell[1];
        if t.g[c] >= 0.5 * WALL {
            Place::Shut
        } else if t.is_held(c) {
            Place::Held { ground: t.ground(c), level: t.body[c] + t.base }
        } else {
            Place::Open { ground: t.ground(c), body: t.body[c] > NONE }
        }
    }

    /// Have the tile the voxel `p` is over asked for, if it is not
    /// there (its ground looked for about that height).
    pub fn want_about(&mut self, p: [i64; 3]) {
        let t = self.tile_vox();
        self.want([p[0].div_euclid(t), p[2].div_euclid(t)], Some((p[1] + 256, p[1] - 768)));
    }

    fn want_at(&mut self, at: [f64; 3]) {
        let (key, _) = self.sheets.cell_of(at[0], at[2]);
        if !self.sheets.has(key) {
            let y = (at[1] / crate::VOXEL_M as f64) as i64;
            self.want(key, Some((y + 256, y - 768)));
        }
    }

    fn want(&mut self, key: [i64; 2], band: Option<(i64, i64)>) {
        if !self.sheets.has(key) && !self.asking.contains_key(&key) && !self.wanted.iter().any(|w| w.0 == key) {
            self.wanted.push_back((key, band));
        }
    }

    /// Is there a spring in a tile, or liquid waiting to be poured there?
    fn fed(&self, key: [i64; 2]) -> bool {
        let in_it = |at: &[f64; 3]| self.sheets.cell_of(at[0], at[2]).0 == key;
        self.springs.iter().chain(self.scene_springs.values()).any(|s| in_it(&s.0)) || self.pours.iter().any(|p| in_it(&p.0))
    }

    /// A tile that may be let go: nothing moves in it, nothing is poured
    /// into it, and nothing lies on it - or only what was taken of the
    /// world's body, lying as the world gave it (the world has its water
    /// as it stands: a pond armed because something was dug beside it,
    /// and never touched).
    ///
    /// Not a tile of a body that is being measured, or has given what
    /// it may yet be taken for ([`Sheets::keeps`]).
    fn idle(&self, t: &Tile) -> bool {
        self.spare(t) && !self.sheets.keeps(t.key)
    }

    /// (... idle but for that: what may be given up where no more tiles
    /// may be had - the body's count of what it has given goes with it)
    ///
    /// Not a tile some of the world's body has been taken in and is not
    /// there as the world gave it, though nothing lie on it at all: it
    /// is the only word there is that the world's water is gone from
    /// there. (Let go, the next touch arms it again from the world, the
    /// body full as the world has it - made again.)
    fn spare(&self, t: &Tile) -> bool {
        !t.is_awake() && !self.fed(t.key) && ((t.wet == 0 && !t.taken()) || self.sheets.rests_as_given(t.key))
    }

    /// The world has changed under or beside tiles: the ground of the
    /// cells that changed is asked for again, once a tile however many
    /// boxes of it changed (a blast's rubble settling is eight boxes a
    /// step, and each used to be a whole tile's ground found again).
    ///
    /// Where no tile is, one is wanted if liquid lies beside the change:
    /// a sheet in a tile beside it - or a body of the world's, a pit dug
    /// at a lake's shore. Whether the world has liquid there is asked on
    /// the other threads too, as the ground of the cells about the
    /// change ([`Armed::probe`]): a look at the world in blocks of 16 m
    /// (`WorldVoxels::liquid_about`) did not see a lake's shallows, and
    /// was 10 to 90 ms of the step it was made in.
    fn changed(&mut self, grounds: &Grounds) {
        if self.disturbed.is_empty() {
            return;
        }
        let (m, n) = (self.cell_vox, TILE as i64);
        // by tile: the cells changed (and one more all round), and
        // between what heights
        let mut folded: BTreeMap<[i64; 2], ([i64; 2], [i64; 2], i64, i64)> = BTreeMap::new();
        for (lo, hi) in std::mem::take(&mut self.disturbed) {
            let (c0, c1) = ([lo[0].div_euclid(m) - 1, lo[2].div_euclid(m) - 1], [hi[0].div_euclid(m) + 1, hi[2].div_euclid(m) + 1]);
            for kz in c0[1].div_euclid(n)..=c1[1].div_euclid(n) {
                for kx in c0[0].div_euclid(n)..=c1[0].div_euclid(n) {
                    let a = [(c0[0] - kx * n).max(0), (c0[1] - kz * n).max(0)];
                    let b = [(c1[0] - kx * n).min(n - 1), (c1[1] - kz * n).min(n - 1)];
                    let f = folded.entry([kx, kz]).or_insert((a, b, lo[1], hi[1]));
                    *f = ([f.0[0].min(a[0]), f.0[1].min(a[1])], [f.1[0].max(b[0]), f.1[1].max(b[1])], f.2.min(lo[1]), f.3.max(hi[1]));
                }
            }
        }
        for (key, (a, b, y0, y1)) in folded {
            let (lo, hi) = ([a[0] as usize, a[1] as usize], [b[0] as usize + 1, b[1] as usize + 1]);
            // (from over what stands there now, to under it)
            let band = self.sheets.tile(key).map(|t| {
                let (mut top, mut low) = (y1, y0);
                for z in lo[1]..hi[1] {
                    for x in lo[0]..hi[0] {
                        let c = x + TILE * z;
                        if t.ground(c) < 0.5 * WALL {
                            let v = crate::VOXEL_M;
                            top = top.max((t.surface(c).unwrap_or(t.ground(c)) / v) as i64);
                            low = low.min((t.ground(c) / v) as i64);
                        }
                    }
                }
                (top + 64, low - 64)
            });
            if let Some((top, low)) = band {
                self.ask(grounds, key, lo, hi, top, low, false);
            } else if self.asking.contains_key(&key) {
                // (its ground is on its way, and may have been read
                // before the change: these cells again, after it)
                self.ask(grounds, key, lo, hi, y1 + 256, y0 - 512, false);
            } else if SIDES.iter().any(|d| self.sheets.tile([key[0] + d[0], key[1] + d[1]]).is_some_and(|t| t.wet > 0)) {
                self.want(key, Some((y1 + 256, y0 - 512)));
            } else if !self.wanted.iter().any(|w| w.0 == key) {
                let square = (key, [(lo[0] + hi[0]) / 16, (lo[1] + hi[1]) / 16]);
                if self.dry.get(&square).is_none_or(|&until| until <= self.steps) {
                    // (and not asked again while this is out)
                    self.dry.insert(square, self.steps + 30);
                    self.ask(grounds, key, lo, hi, y1 + 256, y0 - 512, true);
                }
            }
        }
    }

    /// Ask for the tiles liquid has come near the edge of. Where no more
    /// may be kept, in place of a dry one: the furthest from the tile
    /// wanted.
    fn arm_wanted(&mut self, grounds: &Grounds) {
        // (no more asked for at once than a few steps' worth of threads)
        while self.asking.len() < 16 {
            let Some((key, band)) = self.wanted.pop_front() else { break };
            if self.sheets.has(key) || self.asking.contains_key(&key) {
                continue;
            }
            if self.sheets.tiles().len() + self.asking.len() >= self.most_tiles {
                // Not one that holds the world's body beside a tile it
                // has been taken in: that is the rim of what is taken.
                // (Any idle tile used to go, the furthest first: a held
                // tile asleep at the far side of a taken lake is idle,
                // and with it gone the lake had an edge with nothing
                // beyond - which it asked for again at its next step,
                // and another far tile went for that. Not "none that a
                // wet tile lies beside", which a review proposed: the
                // dry tiles a stream has left behind are just that, and
                // with three tiles to its name the stream of the test
                // stopped at the third.)
                let lone = |t: &Tile| {
                    t.held_cells() == 0 || !SIDES.iter().any(|d| self.sheets.tile([t.key[0] + d[0], t.key[1] + d[1]]).is_some_and(|n| n.taken()))
                };
                let furthest = |of: &dyn Fn(&Tile) -> bool| {
                    self.sheets
                        .tiles()
                        .iter()
                        .filter(|t| of(t) && lone(t))
                        .max_by_key(|t| ((t.key[0] - key[0]).pow(2) + (t.key[1] - key[1]).pow(2), t.key))
                        .map(|t| t.key)
                };
                // (an idle one; failing that, one kept only for what its
                // body has given)
                let far = furthest(&|t| self.idle(t)).or_else(|| furthest(&|t| self.spare(t)));
                let Some(far) = far else {
                    // (none to give up: asked again when there is)
                    self.stats.walled += 1;
                    self.wanted.push_front((key, band));
                    break;
                };
                self.let_go(far);
            }
            let Some((y_hi, y_lo)) = self.band_about(key).or(band) else { continue };
            self.asking.insert(key, self.steps);
            self.ask(grounds, key, [0, 0], [TILE, TILE], y_hi, y_lo, false);
        }
    }

    fn let_go(&mut self, key: [i64; 2]) {
        self.sheets.drop_tile(key);
        self.shown.remove(&key);
        self.stats.dropped += 1;
    }

    /// Tiles nothing lies on, nothing moves in and no liquid lies beside
    /// are let go: every tile a stream ever touched used to be kept, 112
    /// KB each, until at the most there may be the water stopped.
    fn let_dry_go(&mut self) {
        let mut idle: Vec<[i64; 2]> = self.sheets.tiles().iter().filter(|t| self.idle(t)).map(|t| t.key).collect();
        // (None goes that a wet tile which stays lies beside. A wet tile
        // may itself be going - what was taken of the world's body in
        // it lies as the world gave it - but not while one beside it
        // stays: let go while its neighbour was kept, a tile was asked
        // for again by that neighbour at its next step, and a lake's
        // worth of taken tiles had 4,000 armed and let go in ten minutes.)
        loop {
            let before = idle.len();
            let going: std::collections::HashSet<[i64; 2]> = idle.iter().copied().collect();
            idle.retain(|key| {
                !SIDES.iter().any(|d| {
                    let n = [key[0] + d[0], key[1] + d[1]];
                    self.sheets.tile(n).is_some_and(|n| n.wet > 0) && !going.contains(&n)
                })
            });
            if idle.len() == before {
                break;
            }
        }
        for key in idle {
            self.let_go(key);
        }
    }

    fn step(&mut self, voxels: &WorldVoxels, dt: f32) {
        let began = std::time::Instant::now();
        self.steps += 1;
        let waited = self.take_in();
        let in_ms = began.elapsed().as_secs_f32() * 1e3 - waited;
        if !self.disturbed.is_empty() || !self.wanted.is_empty() {
            let grounds = voxels.grounds();
            self.changed(&grounds);
            self.arm_wanted(&grounds);
        }
        // (A spring comes out of the ground over as much of it as its
        // water needs - a square some metres across for a river's worth:
        // all of it out of one cell stood there as a column twenty metres
        // high.)
        for spring in self.springs.iter_mut().chain(self.scene_springs.values_mut()) {
            let (at, rate, owed) = *spring;
            let owed = owed + rate * dt;
            if !self.sheets.has(self.sheets.cell_of(at[0], at[2]).0) {
                // (its ground has not come: what it gives meanwhile is kept for it)
                spring.2 = owed;
                continue;
            }
            let cell = self.sheets.cfg.cell_m as f64;
            let half = ((rate as f64).sqrt() * 0.5 / cell).floor().clamp(0.0, 24.0) as i64;
            let each = owed / ((2 * half + 1) * (2 * half + 1)) as f32;
            // (what finds no ground to be poured on - the square reaches
            // into a tile that is not there yet - is kept for the next step)
            let mut kept = 0.0;
            for dz in -half..=half {
                for dx in -half..=half {
                    if !self.sheets.pour(at[0] + dx as f64 * cell, at[2] + dz as f64 * cell, each) {
                        kept += each;
                    }
                }
            }
            spring.2 = kept;
        }
        let mut i = 0;
        while i < self.pours.len() {
            let (at, m3) = self.pours[i];
            if self.sheets.has(self.sheets.cell_of(at[0], at[2]).0) {
                self.sheets.pour(at[0], at[2], m3);
                self.pours.swap_remove(i);
            } else {
                i += 1;
            }
        }
        let run = std::time::Instant::now();
        let note = self.sheets.step(dt);
        let run_ms = run.elapsed().as_secs_f32() * 1e3;
        for key in note.wants {
            self.want(key, None);
        }
        if self.steps % 32 == 0 {
            self.let_dry_go();
        }
        self.stats = SheetStats {
            tiles: self.sheets.tiles().len() as u32,
            awake: self.sheets.awake() as u32,
            wet_cells: self.sheets.tiles().iter().map(|t| t.wet).sum(),
            step_ms: began.elapsed().as_secs_f32() * 1e3 - waited,
            wait_ms: waited,
            in_ms,
            run_ms,
            ..self.stats
        };
    }

    /// The tiles there is anything to draw of, as they are to be drawn
    /// ([`SheetShot`]): [`Sheeted::show`], and a copy of the list.
    pub fn shots(&mut self) -> Vec<SheetShot> {
        self.show();
        self.listed.clone()
    }

    /// The liquid lying about the voxels `base..=max` - a body's window
    /// of the world, whose corner `base` is - for the window to answer
    /// for ([`crate::voxels::Window::lay`]): of every cell of ground
    /// that box reaches and one more all round, where the surface
    /// stands. None where there is nothing to say: no tile, or tiles in
    /// which every drop is the world's own and where the world has it.
    ///
    /// What a cell says is what is handed over to be drawn of it
    /// ([`SheetShot::top`]): a column's surface; over a held cell the
    /// body's level, which is the world's to bear a body up by (its
    /// voxels are in the world) and is here only for the cells beside
    /// it; nothing where it is dry. And over a cell whose body has been
    /// taken, or dug into, that the world's own liquid there is gone:
    /// to a body there is no water in a lake that has run out, though
    /// the world's voxels have it still.
    ///
    /// Asked for each body that is looked at, in the step's own time: a
    /// lookup a tile, and some dozens of cells read where there is
    /// anything - nothing is made for a body with no sheet near it.
    pub fn over(&self, base: [i64; 3], max: [i64; 3]) -> Option<crate::voxels::Lying> {
        use crate::voxels::{Lie, Lying};
        if self.sheets.tiles.is_empty() {
            return None;
        }
        let (m, n) = (self.cell_vox, TILE as i64);
        let lo = [base[0].div_euclid(m) - 1, base[2].div_euclid(m) - 1];
        let hi = [max[0].div_euclid(m) + 1, max[2].div_euclid(m) + 1];
        let wide = [(hi[0] - lo[0] + 1) as usize, (hi[1] - lo[1] + 1) as usize];
        let v = crate::VOXEL_M as f64;
        let mut cols: Vec<Lie> = Vec::new();
        for kz in lo[1].div_euclid(n)..=hi[1].div_euclid(n) {
            for kx in lo[0].div_euclid(n)..=hi[0].div_euclid(n) {
                let Some(&i) = self.sheets.index.get(&[kx, kz]) else { continue };
                let t = &self.sheets.tiles[i];
                if t.wet == 0 && !t.taken() {
                    continue;
                }
                for cz in lo[1].max(kz * n)..=hi[1].min(kz * n + n - 1) {
                    for cx in lo[0].max(kx * n)..=hi[0].min(kx * n + n - 1) {
                        let c = (cx - kx * n) as usize + TILE * (cz - kz * n) as usize;
                        if t.g[c] >= 0.5 * WALL {
                            continue;
                        }
                        let (held, wet) = (t.is_held(c), t.d[c] > 0.0);
                        let gone = !held && t.body[c] > NONE;
                        if !held && !wet && !gone {
                            continue;
                        }
                        if cols.is_empty() {
                            cols = vec![Lie::NONE; wide[0] * wide[1]];
                        }
                        let up = |h: f32| (h as f64 / v - base[1] as f64) as f32;
                        cols[(cx - lo[0]) as usize + wide[0] * (cz - lo[1]) as usize] = Lie {
                            top: if held {
                                up(t.body[c] + t.base)
                            } else if wet {
                                up(t.ground(c) + t.d[c])
                            } else {
                                f32::NEG_INFINITY
                            },
                            bed: up(t.ground(c)) - m as f32,
                            run: self.sheets.run_at(i, c),
                            sheet: wet && !held,
                            gone,
                        };
                    }
                }
            }
        }
        (!cols.is_empty()).then(|| Lying {
            cell: m as i32,
            x0: (lo[0] * m - base[0]) as i32,
            z0: (lo[1] * m - base[2]) as i32,
            n: [wide[0] as i32, wide[1] as i32],
            mat: self.material,
            cols,
        })
    }

    /// What was last made ready to hand over ([`Sheeted::show`]).
    pub fn shown(&self) -> &[SheetShot] {
        &self.listed
    }

    /// Make ready what is to be handed over of the tiles as they now
    /// are; true if it is another list than it was (a shot made or
    /// gone, or a tile's `runs` another).
    ///
    /// Only tiles in which something has changed since they were last
    /// looked at are looked at again - side by side, a lake's worth of
    /// them is four million cells - and of those only the ones a cell of
    /// which has moved an eighth of a voxel from where it was shown are
    /// shown anew. And with no tile awake and none changed, come or
    /// gone, nothing is done at all: every shown shot used to be copied
    /// into a new list at every step, 0.17 ms of a busy machine's step
    /// for 1,024 tiles at rest. (`voxel --sheet-bench` says what it
    /// costs with every tile of 1,024 moving, and with all at rest.)
    pub fn show(&mut self) -> bool {
        let cell_m = self.sheets.cfg.cell_m;
        let tiles = self.sheets.tiles();
        let (mut versions, mut awake) = (0u64, 0usize);
        for t in tiles {
            versions = versions.wrapping_add(t.version);
            awake += t.is_awake() as usize;
        }
        let stamp = (tiles.len(), versions, awake);
        if stamp == self.stamp && awake == 0 {
            return false;
        }
        let mut changed = false;
        let shown = &self.shown;
        // (a tile some of the world's body is taken in is looked at
        // though nothing lie on it: see `picture`)
        let looked: Vec<(usize, Option<Option<SheetShot>>)> = (0..tiles.len())
            .into_par_iter()
            .filter(|&i| (tiles[i].wet > 0 || tiles[i].taken()) && shown.get(&tiles[i].key).is_none_or(|s| s.seen != tiles[i].version))
            .map(|i| {
                let was = shown.get(&tiles[i].key);
                (i, picture(&tiles[i], was.and_then(|s| s.shot.as_ref()), was.is_some_and(|s| s.arms == tiles[i].arms), cell_m))
            })
            .collect();
        for (i, new) in looked {
            let t = &tiles[i];
            match new {
                // (as it was shown: looked at, and no more)
                None => self.shown.get_mut(&t.key).unwrap().seen = t.version,
                // (nothing of it for anyone but the world to draw)
                Some(None) => {
                    let was = self.shown.insert(t.key, Shown { shot: None, seen: t.version, arms: t.arms });
                    changed |= was.is_some_and(|w| w.shot.is_some());
                }
                Some(Some(mut shot)) => {
                    self.shots_made += 1;
                    shot.version = self.shots_made;
                    self.shown.insert(t.key, Shown { shot: Some(shot), seen: t.version, arms: t.arms });
                    changed = true;
                }
            }
        }
        // (tiles gone, or dry and wholly the world's again: only looked
        // for when something has come, gone or changed)
        if stamp != self.stamp {
            let sheets = &self.sheets;
            self.shown.retain(|key, s| {
                let stays = sheets.tile(*key).is_some_and(|t| t.wet > 0 || t.taken());
                changed |= !stays && s.shot.is_some();
                stays
            });
        }
        // is its liquid moving? (said of a shot without making it anew)
        for t in tiles {
            if t.wet == 0 && !t.taken() {
                continue;
            }
            if let Some(Shown { shot: Some(shot), .. }) = self.shown.get_mut(&t.key) {
                if shot.runs != t.runs() {
                    shot.runs = t.runs();
                    changed = true;
                }
            }
        }
        self.stamp = stamp;
        if changed {
            self.listed.clear();
            for t in tiles {
                if let Some(Shown { shot: Some(shot), .. }) = self.shown.get(&t.key) {
                    self.listed.push(shot.clone());
                }
            }
        }
        changed
    }
}

/// A tile as it is to be drawn now, against how it was last shown
/// (`was`). `None`: as it was shown - nothing would be drawn otherwise.
/// `Some(None)`: there is nothing of it to draw (all its liquid is the
/// world's, where the world has it). `Some(Some(..))`: this, anew.
/// `grounded`: its ground is as it was when `was` was made.
fn picture(t: &Tile, was: Option<&SheetShot>, grounded: bool, cell_m: f32) -> Option<Option<SheetShot>> {
    let v = crate::VOXEL_M;
    let voxel = |h: f32| (h / v + 0.5).floor();
    // Has what was taken of the world's body left the world's level -
    // would any cell of it be drawn a voxel off, or dry? (Once it has,
    // it is the simulation's to show until all of it is back within an
    // eighth of a voxel: not on and off as a cell hovers at the half.)
    // (Not the cells dug into: the world has no water there to be
    // treated as gone, and what stands in them is drawn as any sheet.)
    let mut departed = false;
    if t.loose() {
        let slack = if was.is_some_and(|w| w.taken) { 0.125 * v } else { f32::MAX };
        for c in 0..CELLS {
            if let (Some(body), false) = (t.body(c), t.is_held(c) || t.is_cut(c)) {
                let d = t.d[c];
                if body - t.ground(c) >= 0.5 * v && (d <= 0.0 || voxel(t.ground(c) + d) != voxel(body) || (t.ground(c) + d - body).abs() > slack) {
                    departed = true;
                    break;
                }
            }
        }
    }
    // what is shown of a cell: its surface ([`NONE`]: nothing), the
    // depth under it, whether it is the world's own where the world has
    // it, and whether it is only a film (by what it was last said to
    // be, with an eighth of a voxel's play)
    let show = |c: usize| -> (f32, f32, bool, bool) {
        if let (Some(level), true) = (t.body(c), t.is_held(c) || (!departed && !t.is_cut(c))) {
            (level, level - t.ground(c), true, false)
        } else if t.d[c] > 0.0 {
            let thin = match was {
                Some(w) if w.top[c] > NONE => 0.5 + if (w.film[c / TILE] >> (c % TILE)) & 1 != 0 { 0.125 } else { -0.125 },
                _ => 0.5,
            };
            (t.ground(c) + t.d[c], t.d[c], false, t.d[c] < thin * v)
        } else {
            (NONE, 0.0, false, false)
        }
    };
    // Is there anything of it for the simulation to draw - and is it as
    // it was shown? (Looked at before anything is made: most tiles that
    // are looked at have moved, and not by an eighth of a voxel.)
    //
    // Most of those have no body of the world's over them, and were
    // shown before on the ground they have now: for them a look that
    // asks nothing of bodies and depths. (Looking at the film bits and
    // the depths the long way round, as below, was 5.2 ns a cell where
    // the look had been 3.4 before it looked at them: 22 ms of one
    // thread for four million cells all moving, from 14. With this, 8
    // to 10 - and 1.3 ms on sixteen threads, from 1.9: `voxel
    // --sheet-bench`, with RAYON_NUM_THREADS=1 for the first.)
    if let (true, true, Some(w)) = (t.body_n == 0, grounded, was) {
        if !w.taken && w.held.iter().all(|&m| m == 0) {
            let (near, mut same) = (0.125 * v, true);
            for z in 0..TILE {
                let film = w.film[z];
                for x in 0..TILE {
                    let c = z * TILE + x;
                    let (d, shown) = (t.d[c], w.top[c]);
                    if d > 0.0 {
                        let was_film = (film >> x) & 1 != 0;
                        let thin = d < if was_film { 0.625 * v } else { 0.375 * v };
                        same &= shown > NONE && (t.ground(c) + d - shown).abs() <= near && thin == was_film;
                    } else {
                        same &= !(shown > NONE);
                    }
                }
                if !same {
                    break;
                }
            }
            if same {
                return None;
            }
        }
    }
    let (mut any, mut same) = (false, was.is_some_and(|w| w.taken == departed));
    for c in 0..CELLS {
        let (top, deep, held, thin) = show(c);
        any |= top > NONE && !held;
        if let (true, Some(w)) = (same, was) {
            // (the surface and both bits - and, where the ground has
            // been found again since, the depth under the surface: a
            // dig under a held cell changes that by metres while the
            // surface is the body's level still)
            let bit = |m: &[u64; TILE]| (m[c / TILE] >> (c % TILE)) & 1 != 0;
            same = bit(&w.held) == held
                && bit(&w.film) == thin
                && (top == w.top[c] || (top - w.top[c]).abs() <= 0.125 * v)
                && (grounded || (deep - w.deep[c]).abs() <= 0.5 * v);
        } else if any {
            // (another shot is to be made, and there is something to
            // make it of: nothing more to learn here)
            break;
        }
    }
    // (Nothing of it to draw - unless what was taken of the world's
    // body has left it: then that it is taken is to be said, though no
    // cell of it have a surface. Not said, the world's water is drawn
    // over a bed that has run dry.)
    if !any && !departed {
        return Some(None);
    }
    if same {
        return None;
    }
    let mut top = vec![NONE; CELLS];
    let mut deep = vec![0f32; CELLS];
    let (mut held, mut film) = ([0u64; TILE], [0u64; TILE]);
    let (mut lo, mut hi, mut all) = (f32::MAX, f32::MIN, true);
    for c in 0..CELLS {
        let (z, bit) = (c / TILE, 1u64 << (c % TILE));
        let (h, d, of_world, thin) = show(c);
        if h == NONE {
            all = false;
            continue;
        }
        (top[c], deep[c]) = (h, d);
        if of_world {
            held[z] |= bit;
        }
        if thin {
            film[z] |= bit;
        }
        lo = lo.min(h);
        hi = hi.max(h);
    }
    let level = (all && voxel(lo) == voxel(hi)).then(|| voxel(lo) * v);
    Some(Some(SheetShot {
        key: t.key,
        version: 0, // (given by whoever keeps the shots: `Sheeted::show`)
        cell_m,
        span: if lo <= hi { [lo, hi] } else { [NONE, NONE] },
        top: top.into(),
        deep: deep.into(),
        held: Arc::new(held),
        film: Arc::new(film),
        level,
        runs: t.runs(),
        taken: departed,
    }))
}

/// Liquid that runs as a body, in a simulation.
pub struct SheetPlugin(pub SheetConfig);

impl Plugin for SheetPlugin {
    fn build(self, sim: &mut Sim) {
        // (added twice, every step was two of the sheets': once is enough)
        if sim.world.has_resource::<Sheeted>() {
            return;
        }
        let mut sheeted = Sheeted::new(self.0);
        // (What they are of: the liquid the simulation's materials have.
        // The scenes there are have one - water; one with two would have
        // to say which runs in sheets.)
        if sim.world.has_resource::<crate::physics::Matters>() {
            let matters = sim.world.resource::<crate::physics::Matters>();
            sheeted.material = (1..=255u8).find(|&m| matters.0[m as usize].phase == crate::voxels::Phase::Liquid).unwrap_or(0);
        }
        sim.world.insert_resource(sheeted);
        sim.on_step(StepSet::After, |world: &mut World| {
            let dt = world.resource::<Time>().dt;
            let by_the_clock = world.has_resource::<crate::runner::RealTime>();
            let mut sheeted = world.resource_mut::<Sheeted>();
            sheeted.waits &= !by_the_clock;
            let voxels = world.resource::<WorldVoxels>();
            sheeted.step(&voxels, dt);
        });
        // (the list that was is left where it lies while nothing of it
        // has changed)
        sim.on_extract(|world: &mut World| {
            let mut sheeted = world.resource_mut::<Sheeted>();
            if sheeted.show() {
                world.resource_mut::<SnapshotOut>().0.sheets = sheeted.shown().to_vec();
            }
        });
    }
}

/// The world's voxels `lo..=hi` have been changed from outside the
/// simulation - dug, built on, a piece of rubble become ground: the
/// ground under the sheets there is found again.
pub fn disturbed(world: &World, lo: [i64; 3], hi: [i64; 3]) {
    if world.has_resource::<Sheeted>() {
        world.resource_mut::<Sheeted>().disturbed.push((lo, hi));
    }
}
