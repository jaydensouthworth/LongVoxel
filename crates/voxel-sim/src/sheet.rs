//! Water that runs as a body.
//!
//! [`crate::fluid`] moves a liquid a voxel at a time: right for what is
//! poured from a bucket, and for a pit beside a lake. A shore blown out, a
//! river, a valley filling - those are millions of voxels a second, and no
//! one voxel of them matters. Here a liquid lying on the ground is a
//! **sheet**: over each cell of ground (half a metre square, as set) a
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
    /// The share of a flow the ground takes of it a second.
    pub drag: f32,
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
            cell_m: 0.5,
            gravity: 9.81,
            drag: 0.5,
            film_m: 0.002,
            soak_m_s: 0.002,
            soak_below_m: 0.02,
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
    /// second for half-metre cells under twenty metres of liquid).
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
                            f[s] = (t.flux[c][s] * (1.0 - cfg.drag * dt).max(0.0) + dt * cfg.gravity * l * dh).max(0.0);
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
                        if d > 0.0 && d < cfg.soak_below_m && came <= 0.0 {
                            let soaked = (cfg.soak_m_s * dt).min(d);
                            d -= soaked;
                            taken += (soaked * area) as f64;
                        }
                        depth[c] = d;
                        wet += (d > 0.0) as u32;
                        changed |= (d - was).abs() > 2e-4;
                        moving |= (d - was).abs() > 2e-5 || out > 1e-5;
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
