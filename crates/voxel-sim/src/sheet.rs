//! Water that runs as a body.
//!
//! [`crate::fluid`] moves a liquid a voxel at a time: right for what is
//! poured from a bucket, and for a pit beside a lake. A shore blown out, a
//! river, a valley filling - those are millions of voxels a second, and no
//! one voxel of them matters. Here a liquid lying on the ground is a
//! **sheet**: over each cell of ground (a metre square, as set) a
//! column of it, so deep. What is kept of a column is its depth and how
//! much of it is leaving by each of its four sides; a step lets every
//! column push on its neighbours by how much higher its surface stands
//! than theirs (pipes between columns: Mei, Decaudin and Hu's, of
//! O'Brien and Hodgins'), and moves the liquid by what the pipes carry.
//! Nothing is lost or made by it; it finds its level, runs downhill,
//! pools, and goes round what stands in its way. It costs by the ground
//! it lies on, not by its depth: a square kilometre of it is four
//! million columns, a few milliseconds a step over a machine's threads.
//!
//! The ground is in **tiles** of [`TILE`] cells a side, there only where
//! liquid is or may come: a tile is *armed* - the height of the ground
//! under each of its cells found, from the world - when liquid reaches
//! its edge ([`StepNote::wants`]). A tile in which nothing moves is not
//! stepped.
//!
//! A **body the world gives** - a lake of the scene's source - is not a
//! sheet: it stands at its own height however much leaves it. Its cells
//! in an armed tile are *fixed* at that height; a sheet beside one is fed
//! by it, or runs back into it. (The lake itself does not fall: what has
//! run out of it is kept count of, [`Sheets::given`].)
//!
//! This module is the liquid alone - cells, heights, a step. Where the
//! ground's heights come from, and who draws the sheet and floats on it,
//! is others' to say.

use rayon::prelude::*;
use std::collections::HashMap;

/// Cells to a tile's edge.
pub const TILE: usize = 64;
const CELLS: usize = TILE * TILE;
/// The four sides a column gives liquid by: +x, -x, +z, -z.
const SIDES: [[i64; 2]; 4] = [[1, 0], [-1, 0], [0, 1], [0, -1]];
/// (the side of a neighbour that faces back)
const BACK: [usize; 4] = [1, 0, 3, 2];
/// No body of the world's here.
pub const NONE: f32 = f32::NEG_INFINITY;

/// How a sheet runs.
#[derive(Clone, Copy, Debug)]
pub struct SheetConfig {
    /// A cell's edge, metres.
    pub cell_m: f32,
    pub gravity: f32,
    /// The share of a flow lost a second whatever it is (a little: what
    /// stops a pond sloshing for ever).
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
        }
    }
}

/// A square of ground, [`TILE`] cells a side, and the liquid on it.
pub struct Tile {
    /// Which tile: its low corner is at this many tiles along x and z.
    pub key: [i64; 2],
    /// The top of the ground under each cell (metres up), x within z.
    pub ground: Box<[f32]>,
    /// The depth of the sheet over each cell (metres).
    pub depth: Box<[f32]>,
    /// Where the world gives a body, the height its surface stands at
    /// (metres up); [`NONE`] elsewhere.
    pub fixed: Box<[f32]>,
    /// What is leaving each cell by each side (cubic metres a second).
    flux: Box<[[f32; 4]]>,
    /// Counts up every time a depth in it changes by anything to speak of.
    pub version: u64,
    /// Seconds since anything in it moved.
    still_s: f32,
    awake: bool,
    /// How many of its cells have a sheet over them.
    pub wet: u32,
}

impl Tile {
    /// The height of the liquid's surface over a cell, if there is any
    /// (the world's body, or a sheet).
    #[inline]
    pub fn surface(&self, i: usize) -> Option<f32> {
        if self.fixed[i] > NONE {
            Some(self.fixed[i])
        } else if self.depth[i] > 0.0 {
            Some(self.ground[i] + self.depth[i])
        } else {
            None
        }
    }
}

/// What a step found, for whoever keeps the tiles.
#[derive(Default, Debug)]
pub struct StepNote {
    /// Tiles that are not there and that liquid has come to the edge of.
    pub wants: Vec<[i64; 2]>,
    /// Tiles in which a depth changed.
    pub changed: Vec<[i64; 2]>,
}

/// The sheets of a world.
pub struct Sheets {
    pub cfg: SheetConfig,
    tiles: Vec<Tile>,
    index: HashMap<[i64; 2], usize>,
    /// Cubic metres the world's bodies have let out into sheets, and what
    /// has gone back into them or into the ground.
    pub given: f64,
    pub taken: f64,
}

/// A cell and those beside it, as a step reads them.
#[derive(Clone, Copy)]
struct Seen {
    ground: f32,
    depth: f32,
    fixed: f32,
}

impl Sheets {
    pub fn new(cfg: SheetConfig) -> Self {
        Self { cfg, tiles: Vec::new(), index: HashMap::new(), given: 0.0, taken: 0.0 }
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

    /// Arm a tile: the ground under its cells, and where the world gives a
    /// body its surface ([`NONE`] elsewhere). A tile armed again (the
    /// ground has changed) keeps its sheet, as deep over each cell as it
    /// was - dug under, it falls in; built up under, it is lifted and
    /// runs off - but where a body of the world's now stands (that is
    /// counted as taken).
    pub fn arm(&mut self, key: [i64; 2], ground: Vec<f32>, fixed: Vec<f32>) {
        assert!(ground.len() == CELLS && fixed.len() == CELLS);
        let area = (self.cfg.cell_m * self.cfg.cell_m) as f64;
        match self.index.get(&key) {
            Some(&i) => {
                let t = &mut self.tiles[i];
                for c in 0..CELLS {
                    if fixed[c] > NONE && t.depth[c] > 0.0 {
                        self.taken += t.depth[c] as f64 * area;
                        t.depth[c] = 0.0;
                    }
                }
                t.ground = ground.into_boxed_slice();
                t.fixed = fixed.into_boxed_slice();
                t.version += 1;
            }
            None => {
                self.index.insert(key, self.tiles.len());
                self.tiles.push(Tile {
                    key,
                    ground: ground.into_boxed_slice(),
                    depth: vec![0.0; CELLS].into_boxed_slice(),
                    fixed: fixed.into_boxed_slice(),
                    flux: vec![[0.0; 4]; CELLS].into_boxed_slice(),
                    version: 0,
                    still_s: 0.0,
                    awake: true,
                    wet: 0,
                });
            }
        }
        self.wake_about(key);
    }

    /// Take a tile away (what sheet it had is counted as taken).
    pub fn drop_tile(&mut self, key: [i64; 2]) {
        let Some(i) = self.index.remove(&key) else { return };
        let area = (self.cfg.cell_m * self.cfg.cell_m) as f64;
        self.taken += self.tiles[i].depth.iter().map(|&d| d as f64).sum::<f64>() * area;
        self.tiles.swap_remove(i);
        if i < self.tiles.len() {
            self.index.insert(self.tiles[i].key, i);
        }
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
        if self.tiles[i].fixed[c] > NONE {
            return false;
        }
        self.tiles[i].depth[c] += volume_m3 / (self.cfg.cell_m * self.cfg.cell_m);
        self.tiles[i].version += 1;
        self.wake_about(key);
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
        self.tile(key).map_or(0.0, |t| t.depth[c])
    }

    /// Cubic metres of liquid in sheets.
    pub fn volume(&self) -> f64 {
        let area = (self.cfg.cell_m * self.cfg.cell_m) as f64;
        self.tiles.iter().map(|t| t.depth.iter().map(|&d| d as f64).sum::<f64>()).sum::<f64>() * area
    }

    /// How many tiles are being stepped.
    pub fn awake(&self) -> usize {
        self.tiles.iter().filter(|t| t.awake).count()
    }

    /// Let the sheets run for `dt` seconds (no more than a cell's edge
    /// over the speed of a wave on the deepest of them: a sixtieth of a
    /// second for metre cells under a hundred metres of liquid).
    pub fn step(&mut self, dt: f32) -> StepNote {
        let cfg = self.cfg;
        let (l, area) = (cfg.cell_m, cfg.cell_m * cfg.cell_m);
        // who is beside whom
        let beside: Vec<[Option<usize>; 4]> = self
            .tiles
            .iter()
            .map(|t| [0, 1, 2, 3].map(|s| self.index.get(&[t.key[0] + SIDES[s][0], t.key[1] + SIDES[s][1]]).copied()))
            .collect();
        let tiles = &self.tiles;
        // a tile is stepped if it is awake, or a tile beside it is (liquid
        // may be on its way in)
        let stepped: Vec<bool> = tiles
            .iter()
            .enumerate()
            .map(|(i, t)| t.awake || beside[i].iter().any(|b| b.is_some_and(|j| tiles[j].awake)))
            .collect();
        let see = |t: usize, x: i64, z: i64| -> Option<Seen> {
            let n = TILE as i64;
            let (t, x, z) = if x < 0 {
                (beside[t][1]?, x + n, z)
            } else if x >= n {
                (beside[t][0]?, x - n, z)
            } else if z < 0 {
                (beside[t][3]?, x, z + n)
            } else if z >= n {
                (beside[t][2]?, x, z - n)
            } else {
                (t, x, z)
            };
            let c = x as usize + TILE * z as usize;
            let tile = &tiles[t];
            Some(Seen { ground: tile.ground[c], depth: tile.depth[c], fixed: tile.fixed[c] })
        };
        let surface = |s: Seen| if s.fixed > NONE { s.fixed } else { s.ground + s.depth };

        // What leaves each cell by each side: more, the higher its surface
        // stands over its neighbour's; no more than it has.
        let fluxes: Vec<Option<(Box<[[f32; 4]]>, [bool; 4])>> = (0..tiles.len())
            .into_par_iter()
            .map(|ti| {
                if !stepped[ti] {
                    return None;
                }
                let t = &tiles[ti];
                let mut out = vec![[0.0f32; 4]; CELLS].into_boxed_slice();
                let mut wants = [false; 4];
                for z in 0..TILE as i64 {
                    for x in 0..TILE as i64 {
                        let c = x as usize + TILE * z as usize;
                        let me = Seen { ground: t.ground[c], depth: t.depth[c], fixed: t.fixed[c] };
                        let lake = me.fixed > NONE;
                        if !lake && me.depth <= cfg.film_m {
                            continue;
                        }
                        let h = surface(me);
                        let mut f = [0.0f32; 4];
                        for s in 0..4 {
                            let Some(n) = see(ti, x + SIDES[s][0], z + SIDES[s][1]) else {
                                // (nothing known of what lies that way: a
                                // sheet at such an edge asks for it)
                                wants[s] |= !lake;
                                continue;
                            };
                            // (a body of the world's does not run into
                            // itself)
                            if lake && n.fixed > NONE {
                                continue;
                            }
                            let dh = h - surface(n);
                            // How deep it runs over the sill between the
                            // two - the higher of their grounds: that
                            // deep is the pipe (and a cell wide), and so
                            // much slower is a film than a stream. What
                            // the ground takes of it is by how fast it
                            // already runs there, and how shallow.
                            let deep = (h - me.ground.max(n.ground)).max(0.0);
                            if dh <= 0.0 || deep <= 0.0 {
                                continue;
                            }
                            let was = t.flux[c][s];
                            let speed = was / (l * deep.max(cfg.film_m));
                            let takes = cfg.drag + cfg.gravity * cfg.rough * cfg.rough * speed / deep.max(cfg.film_m).powf(4.0 / 3.0);
                            f[s] = ((was + dt * cfg.gravity * deep * dh) / (1.0 + dt * takes)).max(0.0);
                        }
                        if !lake {
                            let leaving = (f[0] + f[1] + f[2] + f[3]) * dt;
                            let has = me.depth * area;
                            if leaving > has {
                                let k = has / leaving;
                                f = f.map(|v| v * k);
                            }
                        }
                        out[c] = f;
                    }
                }
                Some((out, wants))
            })
            .collect();

        // (what a cell beside one gives it: read from the new fluxes, or -
        // of a tile not stepped - none)
        let given_by = |t: usize, x: i64, z: i64, side: usize| -> f32 {
            let n = TILE as i64;
            let (t, x, z) = if x < 0 {
                match beside[t][1] {
                    Some(b) => (b, x + n, z),
                    None => return 0.0,
                }
            } else if x >= n {
                match beside[t][0] {
                    Some(b) => (b, x - n, z),
                    None => return 0.0,
                }
            } else if z < 0 {
                match beside[t][3] {
                    Some(b) => (b, x, z + n),
                    None => return 0.0,
                }
            } else if z >= n {
                match beside[t][2] {
                    Some(b) => (b, x, z - n),
                    None => return 0.0,
                }
            } else {
                (t, x, z)
            };
            fluxes[t].as_ref().map_or(0.0, |(f, _)| f[x as usize + TILE * z as usize][side])
        };

        // What that makes of each depth.
        struct Moved {
            depth: Box<[f32]>,
            wet: u32,
            changed: bool,
            moving: bool,
            given: f64,
            taken: f64,
        }
        let moved: Vec<Option<Moved>> = (0..tiles.len())
            .into_par_iter()
            .map(|ti| {
                let (mine, _) = fluxes[ti].as_ref()?;
                let t = &tiles[ti];
                let mut depth = t.depth.clone();
                let (mut wet, mut changed, mut moving) = (0u32, false, false);
                let (mut given, mut taken) = (0f64, 0f64);
                for z in 0..TILE as i64 {
                    for x in 0..TILE as i64 {
                        let c = x as usize + TILE * z as usize;
                        let out = mine[c][0] + mine[c][1] + mine[c][2] + mine[c][3];
                        let mut came = 0.0f32;
                        let mut from_lake = 0.0f32;
                        for s in 0..4 {
                            let f = given_by(ti, x + SIDES[s][0], z + SIDES[s][1], BACK[s]);
                            came += f;
                            if f > 0.0 && see(ti, x + SIDES[s][0], z + SIDES[s][1]).is_some_and(|n| n.fixed > NONE) {
                                from_lake += f;
                            }
                        }
                        if t.fixed[c] > NONE {
                            // (what runs into a body of the world's is gone)
                            taken += (came * dt) as f64;
                            continue;
                        }
                        given += (from_lake * dt) as f64;
                        let was = depth[c];
                        let mut d = (was + dt * (came - out) / area).max(0.0);
                        if d > 0.0 && d < cfg.soak_below_m {
                            let soaked = (cfg.soak_m_s * dt).min(d);
                            d -= soaked;
                            taken += (soaked * area) as f64;
                            // (a film being drunk is not at rest)
                            moving |= soaked > 0.0;
                        }
                        depth[c] = d;
                        wet += (d > 0.0) as u32;
                        changed |= (d - was).abs() > 2e-4;
                        // (a depth changing by a millimetre a second, or
                        // a litre a second leaving the cell: a river in
                        // steady flow is moving though no depth changes)
                        moving |= (d - was).abs() > 2e-5 || out > 1e-3;
                    }
                }
                Some(Moved { depth, wet, changed, moving, given, taken })
            })
            .collect();

        let mut note = StepNote::default();
        for (ti, (f, m)) in fluxes.into_iter().zip(moved).enumerate() {
            let (Some((flux, wants)), Some(m)) = (f, m) else { continue };
            let t = &mut self.tiles[ti];
            t.flux = flux;
            t.depth = m.depth;
            t.wet = m.wet;
            self.given += m.given;
            self.taken += m.taken;
            if m.changed {
                t.version += 1;
                note.changed.push(t.key);
            }
            if m.moving {
                t.still_s = 0.0;
                t.awake = true;
            } else {
                t.still_s += dt;
                if t.still_s > cfg.rest_s {
                    t.awake = false;
                }
            }
            for s in 0..4 {
                if wants[s] {
                    let key = [t.key[0] + SIDES[s][0], t.key[1] + SIDES[s][1]];
                    if !note.wants.contains(&key) {
                        note.wants.push(key);
                    }
                }
            }
        }
        note
    }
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
    shown: HashMap<[i64; 2], Shown>,
    pub stats: SheetStats,
}

/// A tile of a sheet, as it is shown: what whoever draws it is handed
/// (`voxel_engine::sheet::SheetTile` is this, field for field, and says
/// what each kind of cell holds).
#[derive(Clone, Debug)]
pub struct SheetShot {
    pub key: [i64; 2],
    /// Rises only when what would be drawn of the tile has changed.
    pub version: u64,
    /// A cell's edge (metres): the tile's low corner is at `key` times
    /// [`TILE`] of them.
    pub cell_m: f32,
    /// The lowest and the highest surface in it.
    pub span: [f32; 2],
    /// The surface over each cell, metres up (x within z, [`TILE`] a
    /// side); [`NONE`] where there is none. Over a cell where the world
    /// gives a body: that body's level. Over a dry cell beside liquid,
    /// its ground at about that liquid's level or higher - a bank: the
    /// level beside it.
    pub top: Arc<[f32]>,
    /// How deep the liquid is under it, metres (0: none - a bank).
    pub deep: Arc<[f32]>,
    /// A bit a cell (row z, bit x): its liquid is the world's own.
    pub held: Arc<[u64; 64]>,
    /// A bit a cell: only wet - too thin to draw as a surface.
    pub film: Arc<[u64; 64]>,
    /// Every cell has liquid and all round to one voxel's level: that
    /// level.
    pub level: Option<f32>,
    /// Its liquid changed within the last quarter second.
    pub runs: bool,
    /// (For when a body of the world's is let go to the sheets: the
    /// world's own liquid over this tile is no longer there. Not yet.)
    pub taken: bool,
}

/// A tile as it was last shown, and what that was made of.
struct Shown {
    shot: SheetShot,
    /// The versions of the tile and of those about it then, as one number.
    seen: u64,
    /// The step what is shown of it last changed in.
    changed: u64,
}

/// What is shown of a cell is held until the liquid has moved this far
/// from it (metres: a quarter of a voxel). What is drawn of a surface is
/// the nearest voxel to it, and one that stood at the middle between two
/// would be drawn a voxel up and a voxel down by turns, as a millimetre
/// of slosh took it. (An eighth of a voxel, and five sixteenths: the
/// picture of a stream finding its way down a meadow flickered the same
/// at each. What changes in that is the stream.)
const SHOWN_HOLD_M: f32 = 0.25 * crate::VOXEL_M;
/// Liquid running down a slope thinner than this is not drawn as a
/// surface (metres: a voxel and a quarter): a film, the ground under it
/// wet. (`voxel_engine`'s sheet.glsl has the same, and why.)
const FILM_M: f32 = 1.25 * crate::VOXEL_M;
/// A dry cell beside liquid is a bank - shown the liquid's level, for its
/// own voxels to cut the shore by - if its ground stands no lower under
/// that level than this (metres). Lower, and it is a place the liquid is
/// about to run into, or falls past: its surface ends there.
const BANK_M: f32 = 1.5 * crate::VOXEL_M;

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
                for c in 0..TILE * TILE {
                    lo = lo.min(t.ground[c]);
                    hi = hi.max(t.surface(c).unwrap_or(t.ground[c]));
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

    /// The tiles with a sheet on them, as they are to be shown - and a
    /// tile beside one of those that holds a body of the world's, so that
    /// a sheet comes down to that body's level where it meets it, and not
    /// to a wall. `step`, `dt`: the simulation's clock.
    ///
    /// What is shown of a tile changes only when what would be drawn of
    /// it does: a cell keeps the surface and the depth it was last shown
    /// with until the liquid has moved [`SHOWN_HOLD_M`] clear of them. (A
    /// tile was shown afresh whenever a depth in it had changed by a fifth
    /// of a millimetre: sixty times a second while anything ran in it,
    /// every cell of it sent to the renderer again, and the picture of a
    /// stream in steady flow never the same two steps running.)
    fn shots(&mut self, step: u64, dt: f32) -> Vec<SheetShot> {
        let cell_m = self.sheets.cfg.cell_m;
        let n = TILE as i64;
        let sheets = &self.sheets;
        let shown = &mut self.shown;
        shown.retain(|key, _| sheets.has(*key));
        let mut out = Vec::new();
        for t in sheets.tiles() {
            // (the tile and the eight about it)
            let mut about: [Option<&Tile>; 9] = [None; 9];
            for (i, b) in about.iter_mut().enumerate() {
                *b = sheets.tile([t.key[0] + i as i64 % 3 - 1, t.key[1] + i as i64 / 3 - 1]);
            }
            if t.wet == 0 && !(about.iter().flatten().any(|b| b.wet > 0) && t.fixed.iter().any(|&f| f > NONE)) {
                shown.remove(&t.key);
                continue;
            }
            // Looked at again only when it or a tile about it has changed
            // (a bank's level is its neighbours') ...
            let seen = about.iter().fold(0u64, |h, b| h.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(b.map_or(0, |b| b.version + 1)));
            let look = match shown.get(&t.key) {
                None => true,
                Some(s) if s.seen == seen => false,
                Some(s) => {
                    // ... and made again only if a cell of it has moved
                    // clear of what is shown, or has liquid where it is
                    // shown with none, or a tile about it was made again
                    // a step ago. (Asked first, of every cell and nothing
                    // more: a tile in steady flow changes by less than is
                    // shown at every step.)
                    let (top, deep) = (&s.shot.top, &s.shot.deep);
                    let own = (0..CELLS).any(|c| {
                        let (now, was) = (t.depth[c], deep[c]);
                        if t.fixed[c] > NONE {
                            (t.fixed[c] - top[c]).abs() > SHOWN_HOLD_M
                        } else {
                            (now > 0.0) != (was > 0.0)
                                || (now > 0.0 && ((now - was).abs() > SHOWN_HOLD_M || (t.ground[c] + now - top[c]).abs() > SHOWN_HOLD_M))
                        }
                    });
                    own || about.iter().flatten().any(|b| b.key != t.key && shown.get(&b.key).is_some_and(|o| o.changed + 1 >= step))
                }
            };
            if look {
                // a cell of this tile or of one beside it: its ground, and
                // its liquid's surface if it has any
                let cell = |x: i64, z: i64| -> Option<(f32, Option<f32>)> {
                    let b = about[((x.div_euclid(n) + 1) + 3 * (z.div_euclid(n) + 1)) as usize]?;
                    let c = x.rem_euclid(n) as usize + TILE * z.rem_euclid(n) as usize;
                    Some((b.ground[c], b.surface(c)))
                };
                let mut top = vec![NONE; CELLS];
                let mut deep = vec![0f32; CELLS];
                let mut held = [0u64; 64];
                let mut wet = [0u64; 64];
                for c in 0..CELLS {
                    if t.fixed[c] > NONE {
                        top[c] = t.fixed[c];
                        deep[c] = (t.fixed[c] - t.ground[c]).max(0.0);
                        held[c / TILE] |= 1 << (c % TILE);
                        wet[c / TILE] |= 1 << (c % TILE);
                    } else if t.depth[c] > 0.0 {
                        top[c] = t.ground[c] + t.depth[c];
                        deep[c] = t.depth[c];
                        wet[c / TILE] |= 1 << (c % TILE);
                    }
                }
                // Banks: a dry cell beside liquid, whose ground is not
                // well under that liquid's surface, is shown its level -
                // the mean of those beside it, by its sides before its
                // corners. (Looked for only beside liquid: by the rows'
                // bits, and at the tile's edge, where what lies beside is
                // another tile's, cell by cell.)
                for z in 0..TILE {
                    let spread = |r: u64| r | r << 1 | r >> 1;
                    let mut maybe = if z == 0 || z + 1 == TILE {
                        !0
                    } else {
                        spread(wet[z - 1]) | spread(wet[z]) | spread(wet[z + 1]) | 1 | 1 << 63
                    };
                    maybe &= !wet[z];
                    while maybe != 0 {
                        let x = maybe.trailing_zeros() as usize;
                        maybe &= maybe - 1;
                        let c = x + TILE * z;
                        let (mut sides, mut corners) = ((0f32, 0u32), (0f32, 0u32));
                        for (i, (dx, dz)) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)].into_iter().enumerate() {
                            let Some((_, Some(s))) = cell(x as i64 + dx, z as i64 + dz) else { continue };
                            if t.ground[c] + BANK_M >= s {
                                let to = if i < 4 { &mut sides } else { &mut corners };
                                *to = (to.0 + s, to.1 + 1);
                            }
                        }
                        if sides.1 > 0 {
                            top[c] = sides.0 / sides.1 as f32;
                        } else if corners.1 > 0 {
                            top[c] = corners.0 / corners.1 as f32;
                        }
                    }
                }
                // What was shown of a cell stands, if this is within a
                // hair of it.
                let was = shown.get(&t.key).map(|s| &s.shot);
                let mut moved = was.is_none_or(|w| *w.held != held);
                if let Some(w) = was {
                    for c in 0..CELLS {
                        if (top[c] - w.top[c]).abs() <= SHOWN_HOLD_M {
                            top[c] = w.top[c];
                        } else {
                            // (one of them none, too: the difference is
                            // then no number, or no small one)
                            moved |= top[c] != w.top[c];
                        }
                        if (deep[c] > 0.0) == (w.deep[c] > 0.0) && (deep[c] - w.deep[c]).abs() <= SHOWN_HOLD_M {
                            deep[c] = w.deep[c];
                        } else {
                            moved = true;
                        }
                    }
                }
                if moved {
                    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                    let mut film = [0u64; 64];
                    // (every cell has liquid, and all of it stands at the
                    // voxel `at` - until one does not)
                    let mut level = Some(i64::MIN);
                    for c in 0..CELLS {
                        let (x, z) = (c % TILE, c / TILE);
                        let own = deep[c] > 0.0 && held[z] >> x & 1 == 0;
                        if top[c] > NONE {
                            lo = lo.min(top[c]);
                            hi = hi.max(top[c]);
                        }
                        let at = (top[c] / crate::VOXEL_M + 0.5).floor() as i64;
                        level = match level {
                            Some(l) if top[c] > NONE && (own || held[z] >> x & 1 == 1) && (l == i64::MIN || l == at) => Some(at),
                            _ => None,
                        };
                        if own && deep[c] < FILM_M {
                            // a film, if it lies along a slope: its
                            // surface over the cells beside it stands
                            // higher or lower by half a voxel and more
                            let beside = [(x > 0).then(|| c - 1), (x + 1 < TILE).then(|| c + 1), (z > 0).then(|| c - TILE), (z + 1 < TILE).then(|| c + TILE)];
                            if beside.into_iter().flatten().any(|b| top[b] > NONE && (top[b] - top[c]).abs() >= 0.5 * crate::VOXEL_M) {
                                film[z] |= 1 << x;
                            }
                        }
                    }
                    let version = was.map_or(0, |w| w.version + 1);
                    shown.insert(
                        t.key,
                        Shown {
                            shot: SheetShot {
                                key: t.key,
                                version,
                                cell_m,
                                span: [lo, hi],
                                top: top.into(),
                                deep: deep.into(),
                                held: Arc::new(held),
                                film: Arc::new(film),
                                level: level.filter(|&l| l != i64::MIN).map(|l| l as f32 * crate::VOXEL_M),
                                runs: true,
                                taken: false,
                            },
                            seen,
                            changed: step,
                        },
                    );
                }
            }
            let s = shown.get_mut(&t.key).unwrap();
            s.seen = seen;
            // (changed within the last quarter second: said, and unsaid
            // again - which is a change to what is shown too)
            let runs = step.saturating_sub(s.changed) as f32 * dt < 0.25;
            if runs != s.shot.runs {
                s.shot.runs = runs;
                s.shot.version += 1;
            }
            out.push(s.shot.clone());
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
            let (step, dt) = {
                let time = world.resource::<Time>();
                (time.step, time.dt)
            };
            let shots = world.resource_mut::<Sheeted>().shots(step, dt);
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
