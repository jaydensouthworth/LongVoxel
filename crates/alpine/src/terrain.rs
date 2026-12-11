//! Built-in test-scene content: procedural alpine terrain (Swiss-style
//! geology). This is *content*, not engine core — it exists so the engine has
//! a maximal stress scene, and doubles as the reference VoxelSource impl.

use voxel_engine::material::MaterialRegistry;
use crate::noise::{fbm_at, grad2, grad2_at, make_octaves, ridged_at, Cell, Octave};
use voxel_engine::source::{RegionClass, VoxelSource};
use voxel_engine::VOXEL_SIZE_M;

pub mod mat {
    pub const GRASS: u8 = 1;
    pub const DIRT: u8 = 2;
    pub const STONE: u8 = 3;
    pub const SNOW: u8 = 4;
    pub const SAND: u8 = 5;
    pub const WATER: u8 = 6;
    pub const ROCK: u8 = 7;
    pub const MEADOW: u8 = 8;
    pub const SCREE: u8 = 9;
    pub const BARK: u8 = 10;
    pub const LEAF: u8 = 11;
    pub const LEAF_DARK: u8 = 12;
    pub const LEAF_TIP: u8 = 13;
    pub const LARCH: u8 = 14;
    pub const LARCH_TIP: u8 = 15;
    pub const LITTER: u8 = 16;
    pub const MOSS: u8 = 17;
    pub const FLOWER_YELLOW: u8 = 18;
    pub const FLOWER_WHITE: u8 = 19;
    pub const FLOWER_VIOLET: u8 = 20;
    pub const GRASS_DRY: u8 = 21;
    pub const PINE: u8 = 22;
    pub const PINE_TIP: u8 = 23;
    pub const LAKEBED: u8 = 24;
    /// Grass and straw as blades standing on the ground (which is `GRASS`
    /// too, but does not move in the wind).
    pub const GRASS_BLADE: u8 = 25;
    pub const STRAW_BLADE: u8 = 26;
    /// Turf with what grows on it, as one colour: what a cell coarser
    /// than a voxel is given where there is grass (see `sample_block`).
    /// `BLOOM`: where flowers grow too.
    pub const GRASS_SWARD: u8 = 27;
    pub const GRASS_SWARD_BLOOM: u8 = 28;
    pub const MEADOW_SWARD: u8 = 29;
    pub const MEADOW_SWARD_BLOOM: u8 = 30;
    /// The forest's floor with what grows on it, as one colour: needle
    /// litter and moss under the same blades.
    pub const FLOOR_SWARD: u8 = 31;
}

/// The alpine scene's material table (linear albedo).
pub fn materials() -> MaterialRegistry {
    use voxel_engine::material::Material as M;
    let mut r = MaterialRegistry::new();
    r.set(mat::GRASS, "grass", M::foliage([0.105, 0.175, 0.045], 0.30, 0.35));
    r.set(mat::DIRT, "dirt", M::solid([0.160, 0.110, 0.070], 0.22, 0.20));
    r.set(mat::STONE, "stone", M::solid([0.220, 0.220, 0.230], 0.16, 0.20));
    r.set(mat::SNOW, "snow", M::solid([0.860, 0.890, 0.940], 0.03, 0.05));
    r.set(mat::SAND, "sand", M::solid([0.450, 0.400, 0.280], 0.12, 0.15));
    // A mountain lake: clear to a few metres, then the green-blue of its
    // own depth (what a metre takes from red, green and blue light). The
    // light that enters it goes steeply down - a look across the lake is
    // bent to forty degrees or more on the way in - so what is seen has
    // come through little more water than lies above it, and a metre has
    // to colour it as much as the long skimming paths of an unbent ray
    // once did.
    r.set(mat::WATER, "water", M::clear([0.026, 0.117, 0.124], [1.05, 0.21, 0.15], 0.02));
    r.set(mat::ROCK, "rock", M::solid([0.265, 0.250, 0.235], 0.22, 0.30));
    r.set(mat::MEADOW, "meadow", M::foliage([0.150, 0.200, 0.060], 0.28, 0.40));
    r.set(mat::SCREE, "scree", M::solid([0.330, 0.310, 0.290], 0.28, 0.25));
    r.set(mat::BARK, "bark", M::hard([0.130, 0.090, 0.060], 0.35, 0.10));
    r.set(mat::LEAF, "spruce", M::foliage([0.034, 0.082, 0.034], 0.40, 0.25));
    r.set(mat::LEAF_DARK, "spruce-inner", M::foliage([0.020, 0.050, 0.024], 0.40, 0.25));
    r.set(mat::LEAF_TIP, "spruce-tip", M::foliage([0.066, 0.140, 0.044], 0.35, 0.25));
    r.set(mat::LARCH, "larch", M::foliage([0.095, 0.160, 0.038], 0.35, 0.25));
    r.set(mat::LARCH_TIP, "larch-tip", M::foliage([0.170, 0.240, 0.050], 0.30, 0.25));
    r.set(mat::LITTER, "needle-litter", M::solid([0.185, 0.120, 0.062], 0.30, 0.25));
    r.set(mat::MOSS, "moss", M::foliage([0.085, 0.150, 0.036], 0.30, 0.20));
    r.set(mat::FLOWER_YELLOW, "flower-yellow", M::foliage([0.780, 0.560, 0.050], 0.10, 0.0).swaying());
    r.set(mat::FLOWER_WHITE, "flower-white", M::foliage([0.850, 0.850, 0.800], 0.08, 0.0).swaying());
    r.set(mat::FLOWER_VIOLET, "flower-violet", M::foliage([0.340, 0.150, 0.560], 0.12, 0.0).swaying());
    r.set(mat::GRASS_DRY, "grass-dry", M::foliage([0.290, 0.260, 0.105], 0.25, 0.20));
    r.set(mat::GRASS_BLADE, "grass-blade", M::foliage([0.105, 0.175, 0.045], 0.30, 0.35).swaying());
    r.set(mat::STRAW_BLADE, "straw-blade", M::foliage([0.290, 0.260, 0.105], 0.25, 0.20).swaying());
    r.set(mat::PINE, "arolla", M::foliage([0.028, 0.076, 0.048], 0.40, 0.25));
    r.set(mat::PINE_TIP, "arolla-tip", M::foliage([0.055, 0.125, 0.070], 0.35, 0.25));
    r.set(mat::LAKEBED, "lakebed", M::solid([0.210, 0.200, 0.165], 0.25, 0.25));
    // The sward from afar: a quarter of what is seen of it turf, the rest
    // blades - nine green to one of straw, and where flowers grow one
    // head (half of them yellow, the others white and violet) to forty
    // blades. (Three quarters, not the 0.62 of the ground that carries a
    // blade: seen aslant the blades hide more of the turf than they
    // cover.)
    r.set(mat::GRASS_SWARD, "grass-sward", M::foliage([0.1189, 0.1814, 0.0495], 0.30, 0.35));
    r.set(mat::GRASS_SWARD_BLOOM, "grass-sward-bloom", M::foliage([0.1285, 0.1873, 0.0521], 0.30, 0.35));
    r.set(mat::MEADOW_SWARD, "meadow-sward", M::foliage([0.1301, 0.1876, 0.0533], 0.28, 0.40));
    r.set(mat::MEADOW_SWARD_BLOOM, "meadow-sward-bloom", M::foliage([0.1397, 0.1936, 0.0556], 0.28, 0.40));
    // The forest's floor the same way: the blades stand on it as they do
    // on turf, and the quarter of it that shows between them is litter,
    // one part in six of it moss. (Left as litter, the ground between
    // trees a ring further out was brown where it is green close by.)
    r.set(mat::FLOOR_SWARD, "forest-floor-sward", M::foliage([0.1445, 0.1747, 0.0553], 0.30, 0.30));
    r
}

/// Trees never exceed this height above ground (classify margin).
const TREE_H_MAX: f64 = 24.0;
/// Jittered placement grid pitch in meters.
pub const TREE_GRID_M: f64 = 6.0;
/// Trees are only resolved as geometry at cells this fine or finer;
/// beyond that, forests tint the terrain surface instead.
const TREE_GEOM_MAX_CELL_M: f64 = 2.0;
/// Regions up to this size only ever sample trees as geometry
/// (cells <= TREE_GEOM_MAX_CELL_M), so classify can test tree instances.
const TREE_CLASSIFY_MAX_M: f64 = 8.0;
/// Widest a tree reaches from its axis (crown radius * lobe gain).
const TREE_PAD_M: f64 = 5.4;
/// Columns this wide or wider no longer enumerate trees for the far-field
/// canopy; they use the stand's statistics instead.
const CANOPY_STAT_CELL_M: f64 = 8.0;
/// Of the columns of a stand seen as canopy, where it is thick: the share
/// that are crown tips in the sun; those and crown; those and crown in
/// shade. The rest are litter - and where the stand is thin, in
/// proportion, the ground's own colour.
const CANOPY_MIX: [f64; 3] = [0.07, 0.19, 0.93];
/// Half the side of the square a crown is taken for when the ground it
/// covers is reckoned, against its widest reach: a conifer's crown is a
/// cone, widest at its foot, and is seen mostly from the side.
const CANOPY_CROWN: f64 = 0.75;
/// How thick a stand (`forest_at`) is when, at a low look, one tree
/// begins to hide the ground behind the next - and when none of it shows.
const CANOPY_CLOSES: [f64; 2] = [0.20, 0.36];

/// How much of a column of far forest shows as crown: what its crowns
/// cover of it from above (`plan`) or, where the stand has closed
/// (`CANOPY_CLOSES`), more - up to all of it.
///
/// (It was three times the stand's thickness, whatever the trees: right
/// for a valley's forest, and three times too much forest near the
/// treeline, where the trees are small and stand apart - seen from the
/// next ridge, the rock between them turned green a ring further out.)
fn canopy_cover(d: f64, plan: f64) -> f64 {
    let t = ((d - CANOPY_CLOSES[0]) / (CANOPY_CLOSES[1] - CANOPY_CLOSES[0])).clamp(0.0, 1.0);
    plan.max(t * t * (3.0 - 2.0 * t)).min(1.0)
}

/// What a stand's crowns cover of its ground from above, on average:
/// trees on the placement grid as often as `grid_roll` puts them there,
/// each crown the square `Canopy::over` takes it for, at the height a
/// tree of the stand has in the mean.
fn canopy_plan(d: f64, vigor: f64) -> f64 {
    let h = ((7.0 + 17.0 / 1.8) * vigor).max(2.5); // (the mean of u^0.8 is 1/1.8)
    let side = 2.0 * CANOPY_CROWN * ((0.95 + 0.118 * h) * 1.2 + 0.1);
    ((d * 1.35).min(1.0) * side * side / (TREE_GRID_M * TREE_GRID_M)).min(1.0)
}
/// Headroom above the terrain bound that any canopy representation can
/// reach (tallest tree plus the slope allowance of the canopy columns).
const VEG_TOP_M: f64 = TREE_H_MAX + 6.0;
/// Terrain is a watertight shell this many cells thick, not a solid mass:
/// nothing can see below it, and the buried cells were most of the tree.
const SHELL_CELLS: f64 = 3.0;
/// Conservative: forests only exist below this absolute altitude
/// (max snow line 2830 - 650 treeline offset + jitter headroom).
const FOREST_MAX_ALT_M: f64 = 2320.0;

fn hash2i(x: i64, z: i64, seed: u64) -> u64 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x165667B19E3779F9);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

/// Smooth noise in [0,1] with features about 0.8 m across: where the
/// grass stands in tufts.
fn tuft_noise(x: f64, z: f64, seed: u64) -> f64 {
    let (gx, gz) = (x * 1.25, z * 1.25);
    let (ix, iz) = (gx.floor(), gz.floor());
    let (fx, fz) = (gx - ix, gz - iz);
    let (sx, sz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
    let (ix, iz) = (ix as i64, iz as i64);
    let at = |dx: i64, dz: i64| hashf(hash2i(ix + dx, iz + dz, seed ^ 0x7F17));
    let a = at(0, 0) + (at(1, 0) - at(0, 0)) * sx;
    let b = at(0, 1) + (at(1, 1) - at(0, 1)) * sx;
    a + (b - a) * sz
}

fn hashf(h: u64) -> f64 {
    (h >> 11) as f64 / (1u64 << 53) as f64
}

const SPRUCE: u8 = 0;
const LARCH_K: u8 = 1;
const AROLLA: u8 = 2;

/// A tree stands in a cell of a metre where it covers at least this many
/// of the sixteen quarter-metre columns of ground under that metre, seen
/// from above: half of it. (It stood in every metre it so much as
/// touched: a crown two metres across became three, and its area twice
/// what it is. Seen from a height, the meadow between a wood's trees
/// closed over where they went from quarter-metre cells to metre ones -
/// 20/255 darker, a ring a kilometre out. By how much of the metre's
/// volume the tree fills, instead, a spruce's crown - mostly air - is
/// gone and only its trunk stands.)
const TREE_METRE_MIN: u32 = 8;

/// A placed tree: where its axis stands, and which model it is.
#[derive(Clone, Copy)]
struct Tree {
    x: f64,
    z: f64,
    /// How far the crown reaches from the axis (for shading normals).
    crown_r: f64,
    /// Which model this tree is a placement of.
    model: u32,
    /// Voxel coordinates of the model's corner (multiples of an instance
    /// block: a placed tree is the model, moved by whole blocks).
    org: [i64; 3],
}

impl Tree {
    const NONE: Tree = Tree {
        x: 0.0,
        z: 0.0,
        crown_r: 0.0,
        model: 0,
        org: [0; 3],
    };

    /// Does the tree have anything in the cube `[o, o + size)^3` (voxels,
    /// `size` a multiple of an instance block)? Exact at block resolution.
    fn reaches(&self, o: [i64; 3], size: i64) -> bool {
        let m = &tree_models()[self.model as usize];
        let (mut lo, mut hi) = ([0i64; 3], [0i64; 3]);
        for a in 0..3 {
            lo[a] = ((o[a] - self.org[a]) >> 4).max(0);
            hi[a] = ((o[a] + size - 1 - self.org[a]) >> 4).min(m.dims[a] as i64 - 1);
            if lo[a] > hi[a] {
                return false;
            }
        }
        for bz in lo[2]..=hi[2] {
            for by in lo[1]..=hi[1] {
                for bx in lo[0]..=hi[0] {
                    if m.block([bx, by, bz]).is_some() {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The tree's material in the cell at voxel `o`, `cell_vox` (1, 4 or
    /// 16) wide: a voxel of the model, or what the model holds anywhere in
    /// a coarser cell.
    #[inline]
    fn cell(&self, o: [i64; 3], cell_vox: i64) -> Option<u8> {
        let l = [o[0] - self.org[0], o[1] - self.org[1], o[2] - self.org[2]];
        if l[0] < 0 || l[1] < 0 || l[2] < 0 {
            return None;
        }
        let blk = tree_models()[self.model as usize].block([l[0] >> 4, l[1] >> 4, l[2] >> 4])?;
        let (x, y, z) = ((l[0] & 15) as usize, (l[1] & 15) as usize, (l[2] & 15) as usize);
        match cell_vox {
            1 => {
                let v = blk.vox[x + 16 * (y + 16 * z)];
                (v != 0).then_some(v)
            }
            4 => {
                let bit = (x >> 2) + 4 * (y >> 2) + 16 * (z >> 2);
                (blk.mask25 >> bit & 1 == 1).then(|| blk.mat25[bit])
            }
            // (a metre: if it covers enough of it - see TREE_METRE_MIN)
            _ => (blk.shade25() >= TREE_METRE_MIN).then_some(blk.mat1),
        }
    }

    /// How much of the metre block at voxel `o` the tree takes up, in
    /// quarter-metre cells of its 64 (0: none of it is there), and what
    /// the block reads as.
    fn metre_fill(&self, o: [i64; 3]) -> (u32, u8) {
        let l = [o[0] - self.org[0], o[1] - self.org[1], o[2] - self.org[2]];
        if l[0] < 0 || l[1] < 0 || l[2] < 0 {
            return (0, 0);
        }
        match tree_models()[self.model as usize].block([l[0] >> 4, l[1] >> 4, l[2] >> 4]) {
            // (foliage before bare trunk - it is what shows from above -
            // then most ground covered, then most of the block filled)
            Some(blk) => (
                (blk.mat1 != mat::BARK) as u32 * 2048 + blk.shade25() * 65 + blk.mask25.count_ones(),
                blk.mat1,
            ),
            None => (0, 0),
        }
    }

}

/// Trees are placed as prefabs in blocks of this many voxels (1 m).
pub const INST_VOX: i64 = 16;
/// Tree heights come in classes this far apart, from the smallest up.
const H_CLASS_MIN: f64 = 2.5;
const H_CLASS_STEP: f64 = 1.5;
const H_CLASSES: usize = 15;
/// Shapes per species and height class.
const VARIANTS: usize = 4;
pub(crate) const TREE_MODEL_COUNT: usize = 3 * H_CLASSES * VARIANTS;

/// One instance block of a tree model.
struct ModelBlock {
    /// Voxel materials, x + 16 * (y + 16 * z); 0 = empty.
    vox: [u8; 4096],
    /// 25 cm cells holding any voxel, and what they read as.
    mask25: u64,
    mat25: [u8; 64],
    /// What the whole block reads as.
    mat1: u8,
}

impl ModelBlock {
    /// How much of the ground under the block it covers, seen from above:
    /// of its sixteen quarter-metre columns, those that hold anything.
    fn shade25(&self) -> u32 {
        let m = self.mask25;
        // (bit = x + 4y + 16z: fold the four layers of y onto one)
        let flat = (m | m >> 4 | m >> 8 | m >> 12) & 0x000F_000F_000F_000F;
        flat.count_ones()
    }
}

/// A tree, voxel for voxel: one of a fixed set of shapes (species x height
/// class x variant) that every tree in the world is a placement of. The
/// engine builds each once and links it wherever it stands, so a forest is
/// neither generated nor stored per tree; this side keeps the voxels for
/// the blocks that cannot be linked (a trunk in the ground, two crowns
/// meeting) and for the coarse cells a distant tree is sampled as.
pub struct TreeModel {
    dims: [u32; 3],
    blocks: Vec<Option<Box<ModelBlock>>>,
    /// The tree in model coordinates (meters, base at y = 0).
    tree: Tree,
}

/// A model being drawn: voxels by instance block, allocated on first use.
struct Canvas {
    dims: [u32; 3],
    blocks: Vec<Option<Box<ModelBlock>>>,
}

impl Canvas {
    fn new(dims: [u32; 3]) -> Self {
        let n = (dims[0] * dims[1] * dims[2]) as usize;
        Canvas {
            dims,
            blocks: (0..n).map(|_| None).collect(),
        }
    }

    /// Set a voxel (model voxel coordinates); `over` replaces what is
    /// there, otherwise only empty space is filled.
    fn set(&mut self, x: i32, y: i32, z: i32, m: u8, over: bool) {
        let d = self.dims;
        if x < 0 || y < 0 || z < 0 {
            return;
        }
        let (bx, by, bz) = ((x >> 4) as u32, (y >> 4) as u32, (z >> 4) as u32);
        if bx >= d[0] || by >= d[1] || bz >= d[2] {
            return;
        }
        let b = self.blocks[(bx + d[0] * (by + d[1] * bz)) as usize].get_or_insert_with(|| {
            Box::new(ModelBlock {
                vox: [0; 4096],
                mask25: 0,
                mat25: [0; 64],
                mat1: 0,
            })
        });
        let i = (x & 15) as usize + 16 * ((y & 15) as usize + 16 * (z & 15) as usize);
        if over || b.vox[i] == 0 {
            b.vox[i] = m;
        }
    }

    /// Work out what each block reads as at 25 cm and at 1 m, and wrap up.
    fn finish(mut self, tree: Tree, foliage: u8) -> TreeModel {
        for slot in self.blocks.iter_mut() {
            let Some(b) = slot else { continue };
            let mut leafy = [false; 64];
            let mut any_leaf = false;
            for z in 0..16usize {
                for y in 0..16usize {
                    for x in 0..16usize {
                        let m = b.vox[x + 16 * (y + 16 * z)];
                        if m != 0 {
                            let bit = (x >> 2) + 4 * (y >> 2) + 16 * (z >> 2);
                            b.mask25 |= 1u64 << bit;
                            if m != mat::BARK {
                                leafy[bit] = true;
                                any_leaf = true;
                            }
                        }
                    }
                }
            }
            if b.mask25 == 0 {
                *slot = None;
                continue;
            }
            // coarse cells take the species' middle tone, so a far tree
            // averages to the colour of a near one
            for bit in 0..64 {
                if b.mask25 >> bit & 1 == 1 {
                    b.mat25[bit] = if leafy[bit] { foliage } else { mat::BARK };
                }
            }
            b.mat1 = if any_leaf { foliage } else { mat::BARK };
        }
        TreeModel {
            dims: self.dims,
            blocks: self.blocks,
            tree,
        }
    }
}

impl TreeModel {
    /// Grow one tree: a tapered, slightly wandering trunk; whorls of
    /// branches up the crown, each carrying a bough of needles shaped by
    /// its species (spruce boughs droop and hang, larch is open and
    /// horizontal, arolla pine ascends and ends in dense tufts); a dark
    /// core around the trunk so the crown reads as deep, not hollow; dead
    /// stubs on the bare trunk below.
    fn build(kind: u8, hidx: usize, var: usize) -> TreeModel {
        let h = H_CLASS_MIN + H_CLASS_STEP * hidx as f64;
        let j = (var as f64 + 0.5) / VARIANTS as f64;
        let (crown_r, crown_base) = crown_shape(kind, h, j);
        let seed = hash2i(kind as i64 * 97 + hidx as i64, var as i64, 0x7EE0_5EED);
        let mut rs = seed;
        let mut rnd = move || {
            rs = rs.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = rs;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
        };
        let half = (crown_r * 1.3 + 0.7).ceil() as u32;
        let dims = [2 * half, (h + 0.6).ceil() as u32, 2 * half];
        let tree = Tree {
            x: half as f64,
            z: half as f64,
            crown_r,
            model: 0,
            org: [0; 3],
        };
        let (mid, inner, tip) = match kind {
            LARCH_K => (mat::LARCH, mat::LEAF, mat::LARCH_TIP),
            AROLLA => (mat::PINE, mat::LEAF_DARK, mat::PINE_TIP),
            _ => (mat::LEAF, mat::LEAF_DARK, mat::LEAF_TIP),
        };
        const V: f64 = 16.0; // voxels per meter
        let mut canvas = Canvas::new(dims);
        let vh = |x: i32, y: i32, z: i32, salt: u64| -> f64 {
            hashf(hash2i(
                x as i64 ^ ((y as i64) << 20),
                z as i64 ^ ((y as i64) << 9),
                seed ^ salt,
            ))
        };

        // the trunk's centre line: a slight lean and a slow wander
        let lean = ((rnd() - 0.5) * 0.03, (rnd() - 0.5) * 0.03);
        let (wa, wb) = (rnd() * 6.28, rnd() * 6.28);
        let wamp = 0.012 * h;
        let axis = |y: f64| -> (f64, f64) {
            let t = y / h;
            (
                half as f64 + lean.0 * y + wamp * (t * 5.0 + wa).sin() * t,
                half as f64 + lean.1 * y + wamp * (t * 4.3 + wb).sin() * t,
            )
        };
        let trunk_r = |y: f64| -> f64 {
            let base = 0.055 + 0.0125 * h;
            (base * (1.0 - 0.88 * (y / h).min(1.0)) * (1.0 + 0.5 * (-y / 0.6).exp())).max(0.03)
        };

        // the ground is 0.4 - 1.4 m above the model's base (see placement)
        let crown_lo = (crown_base + 0.9).min(h * 0.6);
        let crown_len = (h - crown_lo).max(0.5);
        // how far a branch reaches at height y, by species
        let reach = |y: f64| -> f64 {
            let t = ((y - crown_lo) / crown_len).clamp(0.0, 1.0);
            match kind {
                // a dome that holds its width, then rounds over
                AROLLA => crown_r * (1.0 - t.powf(2.4)).max(0.0).powf(0.55) * (0.55 + 0.45 * (t * 6.0).min(1.0)),
                // a narrow, open cone
                LARCH_K => crown_r * (1.0 - t).powf(0.8) * (0.6 + 0.4 * (t * 5.0).min(1.0)),
                // spruce: a long cone, widest just above its base
                _ => crown_r * (1.0 - t).powf(0.9) * (0.7 + 0.3 * (t * 8.0).min(1.0)),
            }
        };

        // --- boughs ---
        let (pitch, per_whorl, hang_k, width_k, density) = match kind {
            LARCH_K => (0.46 + 0.012 * h, 4.0, 0.45, 0.70, 0.80),
            AROLLA => (0.50 + 0.012 * h, 5.0, 0.55, 1.00, 0.93),
            _ => (0.34 + 0.010 * h, 5.0, 1.00, 0.85, 0.90),
        };
        let mut y = crown_lo;
        let mut turn = rnd() * 6.283;
        while y < h - 0.35 {
            let n = (per_whorl + (rnd() * 2.0).floor()) as usize;
            turn += 2.4 + rnd() * 0.6; // golden-angle-ish, never aligned
            let l0 = reach(y);
            for k in 0..n {
                let phi = turn + (k as f64 + (rnd() - 0.5) * 0.5) * 6.283 / n as f64;
                let len = l0 * (0.72 + 0.5 * rnd());
                if len < 0.18 {
                    continue;
                }
                let (dx, dz) = (phi.cos(), phi.sin());
                let y0 = y + (rnd() - 0.5) * pitch * 0.6;
                let t = ((y - crown_lo) / crown_len).clamp(0.0, 1.0);
                // the branch's sag: lower, longer spruce branches droop
                // and lift again at the tip; pine ascends; larch is level
                let (rise, droop, lift) = match kind {
                    AROLLA => (0.42, 0.10, 0.0),
                    LARCH_K => (0.10, 0.22 * (1.0 - t), 0.10),
                    _ => (0.18 * t, 0.50 * (1.0 - 0.6 * t), 0.16),
                };
                let steps = (len * V * 2.0).ceil() as i32;
                for i in 0..=steps {
                    let s = i as f64 / steps as f64;
                    let (ax, az) = axis(y0);
                    let r = s * len;
                    let by = y0 + len * (rise * s - droop * s * s + lift * s.powi(4));
                    let (bx, bz) = (ax + dx * r, az + dz * r);
                    // the limb itself, visible from below near the trunk
                    if s < 0.7 {
                        canvas.set((bx * V) as i32, (by * V) as i32, (bz * V) as i32, mat::BARK, true);
                    }
                    if s < 0.12 {
                        continue; // bare next to the trunk
                    }
                    // the bough's cross-section here: wide and flat on top,
                    // hanging below; pine carries its needles in tufts
                    let swell = (std::f64::consts::PI * s.powf(0.75)).sin().max(0.0);
                    let tuft = if kind == AROLLA {
                        0.55 + 0.45 * ((s * len * 3.2).sin().abs())
                    } else {
                        1.0
                    };
                    let w = (0.10 + 0.34 * swell * (len / 3.0).sqrt().min(1.2)) * width_k * tuft;
                    let top = 0.07 + 0.05 * swell;
                    let hang = (0.08 + 0.34 * swell * hang_k * (0.4 + 0.6 * (1.0 - t))) * tuft;
                    let (wv, tv, hv) = (w * V, top * V, hang * V);
                    let (cx, cy, cz) = (bx * V, by * V, bz * V);
                    let iu = wv.ceil() as i32;
                    for u in -iu..=iu {
                        let fu = u as f64 / wv;
                        if fu.abs() > 1.0 {
                            continue;
                        }
                        // thinner toward the sides
                        let edge = (1.0 - fu * fu).sqrt();
                        let (lo, hi) = (-(hv * edge) as i32, (tv * edge) as i32);
                        for v in lo..=hi {
                            let (x, yy, z) = (
                                (cx - dz * u as f64) as i32,
                                cy as i32 + v,
                                (cz + dx * u as f64) as i32,
                            );
                            let rv = vh(x, yy, z, 0x1EAF);
                            // ragged where it ends, solid within
                            let rim = fu.abs() > 0.78 || v == lo || s > 0.93;
                            if rv > if rim { density * 0.62 } else { density } {
                                continue;
                            }
                            let m = if (s > 0.74 && rv < 0.5) || (v == hi && rv < 0.32) {
                                tip // fresh growth at the ends and on top
                            } else if v < lo / 2 || s < 0.32 {
                                inner // shaded underside and inner bough
                            } else {
                                mid
                            };
                            canvas.set(x, yy, z, m, false);
                        }
                    }
                }
            }
            y += pitch * (0.8 + 0.4 * rnd());
        }

        // --- the dark core: needles and twigs crowding the trunk ---
        let y0v = (crown_lo * V) as i32 + 4;
        let y1v = ((h - 0.5) * V) as i32;
        for yv in y0v..y1v {
            let yy = yv as f64 / V;
            let rc = (reach(yy) * if kind == LARCH_K { 0.16 } else { 0.30 }).min(0.75);
            if rc < 0.12 {
                continue;
            }
            let (ax, az) = axis(yy);
            let ir = (rc * V).ceil() as i32;
            for dzv in -ir..=ir {
                for dxv in -ir..=ir {
                    let d = ((dxv * dxv + dzv * dzv) as f64).sqrt() / (rc * V);
                    if d > 1.0 {
                        continue;
                    }
                    let (x, z) = ((ax * V) as i32 + dxv, (az * V) as i32 + dzv);
                    if vh(x, yv, z, 0xC02E) < 0.80 - 0.45 * d {
                        canvas.set(x, yv, z, inner, false);
                    }
                }
            }
        }

        // --- the leader: a spire above the last whorl ---
        let spire = if kind == AROLLA { 0.5 } else { 1.0 };
        let top0 = ((h - 0.9 * spire).max(crown_lo) * V) as i32;
        let top1 = (h * V) as i32;
        for yv in top0..top1 {
            let f = (yv - top0) as f64 / (top1 - top0).max(1) as f64;
            let rr = (0.30 * (1.0 - f) + 0.03) * if kind == AROLLA { 1.6 } else { 1.0 };
            let (ax, az) = axis(yv as f64 / V);
            let ir = (rr * V).ceil() as i32;
            for dzv in -ir..=ir {
                for dxv in -ir..=ir {
                    if ((dxv * dxv + dzv * dzv) as f64).sqrt() > rr * V {
                        continue;
                    }
                    let (x, z) = ((ax * V) as i32 + dxv, (az * V) as i32 + dzv);
                    let rv = vh(x, yv, z, 0x70B5);
                    if rv < 0.85 {
                        canvas.set(x, yv, z, if rv < 0.4 { tip } else { mid }, false);
                    }
                }
            }
        }

        // --- dead stubs on the bare trunk ---
        let mut ys = 1.6 + rnd();
        while ys < crown_lo - 0.2 {
            let phi = rnd() * 6.283;
            let len = 0.25 + 0.55 * rnd();
            let (ax, az) = axis(ys);
            for i in 0..(len * V * 2.0) as i32 {
                let r = i as f64 / (V * 2.0);
                canvas.set(
                    ((ax + phi.cos() * r) * V) as i32,
                    ((ys - 0.25 * r) * V) as i32,
                    ((az + phi.sin() * r) * V) as i32,
                    mat::BARK,
                    true,
                );
            }
            ys += 0.5 + 0.9 * rnd();
        }

        // --- the trunk, over everything ---
        for yv in 0..((h - 0.2) * V) as i32 {
            let yy = yv as f64 / V;
            let (ax, az) = axis(yy);
            let r = trunk_r(yy) * V;
            let ir = r.ceil() as i32;
            let (cx, cz) = (ax * V, az * V);
            for dzv in -ir..=ir {
                for dxv in -ir..=ir {
                    let (x, z) = (cx as i32 + dxv, cz as i32 + dzv);
                    let (ddx, ddz) = (x as f64 + 0.5 - cx, z as f64 + 0.5 - cz);
                    if ddx * ddx + ddz * ddz <= r * r || (dxv == 0 && dzv == 0) {
                        canvas.set(x, yv, z, mat::BARK, true);
                    }
                }
            }
        }

        canvas.finish(tree, mid)
    }

    #[inline]
    fn block(&self, b: [i64; 3]) -> Option<&ModelBlock> {
        let d = self.dims;
        if b[0] < 0
            || b[1] < 0
            || b[2] < 0
            || b[0] >= d[0] as i64
            || b[1] >= d[1] as i64
            || b[2] >= d[2] as i64
        {
            return None;
        }
        self.blocks[(b[0] + d[0] as i64 * (b[1] + d[1] as i64 * b[2])) as usize].as_deref()
    }
}

impl voxel_engine::source::Prefab for TreeModel {
    fn dims(&self) -> [u32; 3] {
        self.dims
    }

    fn sample_block(
        &self,
        o: [i64; 3],
        cell_vox: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        debug_assert_eq!(cell_vox, 1);
        let Some(blk) = self.block([o[0] >> 4, o[1] >> 4, o[2] >> 4]) else {
            return 0;
        };
        let (x0, y0, z0) = ((o[0] & 15) as usize, (o[1] & 15) as usize, (o[2] & 15) as usize);
        let mut mask = 0u64;
        for z in 0..4 {
            for y in 0..4 {
                for x in 0..4 {
                    let m = blk.vox[x0 + x + 16 * (y0 + y + 16 * (z0 + z))];
                    if m != 0 {
                        let bit = x + 4 * y + 16 * z;
                        mask |= 1u64 << bit;
                        mats[bit] = m;
                    }
                }
            }
        }
        if mask != 0 {
            *normal = crown_normal(&self.tree, (o[0] + 2) as f64 / 16.0, (o[2] + 2) as f64 / 16.0);
        }
        mask
    }
}

/// Smooth shading normal for a block of crown: outward from the axis,
/// tilted up.
fn crown_normal(t: &Tree, x: f64, z: f64) -> [f32; 3] {
    let (nx, ny, nz) = (x - t.x, 0.55 * t.crown_r, z - t.z);
    let len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
    [(nx / len) as f32, (ny / len) as f32, (nz / len) as f32]
}

/// Crown radius and height of the crown's base for a tree `h` tall; `j`
/// in 0..1 varies where the crown starts.
fn crown_shape(kind: u8, h: f64, j: f64) -> (f64, f64) {
    match kind {
        LARCH_K => (0.75 + 0.088 * h, (0.24 + 0.12 * j) * h),
        AROLLA => (0.95 + 0.118 * h, (0.20 + 0.10 * j) * h),
        _ => (0.85 + 0.104 * h, (0.13 + 0.11 * j) * h),
    }
}

fn model_index(kind: u8, hidx: usize, var: usize) -> usize {
    (kind as usize * H_CLASSES + hidx) * VARIANTS + var
}

pub(crate) fn tree_model_name(i: usize) -> String {
    let species = ["spruce", "larch", "arolla"][i / (H_CLASSES * VARIANTS)];
    let height = i / VARIANTS % H_CLASSES;
    let variant = char::from(b'a' + (i % VARIANTS) as u8);
    format!("{species}/{height:02}/{variant}")
}

/// The forest's tree models, as the engine takes models.
pub fn tree_prefabs() -> Vec<std::sync::Arc<dyn voxel_engine::source::Prefab>> {
    tree_models().iter().map(|m| m.clone() as std::sync::Arc<dyn voxel_engine::source::Prefab>).collect()
}

/// Every tree model, built on first use (in parallel; a few seconds).
fn tree_models() -> &'static [std::sync::Arc<TreeModel>] {
    static MODELS: std::sync::OnceLock<Vec<std::sync::Arc<TreeModel>>> = std::sync::OnceLock::new();
    MODELS.get_or_init(|| {
        use rayon::prelude::*;
        let t0 = std::time::Instant::now();
        let models: Vec<_> = (0..TREE_MODEL_COUNT)
            .into_par_iter()
            .map(|i| {
                let (kind, rest) = (i / (H_CLASSES * VARIANTS), i % (H_CLASSES * VARIANTS));
                std::sync::Arc::new(TreeModel::build(kind as u8, rest / VARIANTS, rest % VARIANTS))
            })
            .collect();
        let blocks: usize = models.iter().map(|m| m.blocks.iter().flatten().count()).sum();
        log::info!(
            "{} tree models in {:.2}s: {} blocks, {:.0} MB of voxels",
            models.len(),
            t0.elapsed().as_secs_f32(),
            blocks,
            blocks as f64 * 4200.0 / 1e6
        );
        models
    })
}

// Thread-local direct-mapped memo tables. The 64-tree build re-visits the
// same columns at every y level and siblings share samples, with reuse
// distances of a few thousand entries - a small overwrite-on-collision
// table catches nearly all of it without hashing or allocation costs.
const HCACHE_BITS: u32 = 17;
const TCACHE_BITS: u32 = 15;

#[derive(Clone, Copy)]
struct HEntry {
    x: u64,
    z: u64,
    tag: u64,
    v: (f64, f64),
}

#[derive(Clone, Copy)]
struct TEntry {
    gx: i64,
    gz: i64,
    tag: u64,
    tree: Option<Tree>,
}

/// Forest over one block of far-field columns (see `canopy_for_block`).
struct Canopy {
    /// Height of a statistical canopy slab above the ground, 0 = none.
    slab: f64,
    coverage: f64,
    /// Individual trees as (x, z, reach, height) when columns are fine
    /// enough to tell them apart.
    trees: [(f64, f64, f64, f64); 40],
    n: usize,
}

impl Canopy {
    /// Canopy height above `base` for a column footprint, and its coverage.
    fn over(&self, x0: f64, z0: f64, x1: f64, z1: f64, slope: f64) -> (f64, f64) {
        if self.slab > 0.0 {
            return (self.slab + slope * TREE_PAD_M + 0.3, self.coverage);
        }
        let mut up: f64 = 0.0;
        // How much of the column the crowns over it cover, seen from
        // above - each crown as a square - or what the stand's thickness
        // makes of it, whichever is more. (Every column a crown so much
        // as reached into was taken for six tenths crown at the least. A
        // tree's widest reach touches nine columns of four metres and
        // its crown fills not one of them: where trees stand apart, near
        // the treeline, the stand-in had three times the forest the
        // trees themselves make a ring nearer - and grew it over the
        // bare rock between them.)
        let mut covered: f64 = 0.0;
        for &(tx, tz, rad, h) in &self.trees[..self.n] {
            let dx = (x0 - tx).max(tx - x1).max(0.0);
            let dz = (z0 - tz).max(tz - z1).max(0.0);
            if dx * dx + dz * dz <= rad * rad {
                up = up.max(h + slope * rad + 0.3);
                let a = rad * CANOPY_CROWN;
                let ox = ((tx + a).min(x1) - (tx - a).max(x0)).max(0.0);
                let oz = ((tz + a).min(z1) - (tz - a).max(z0)).max(0.0);
                covered += ox * oz;
            }
        }
        let cv = (covered / ((x1 - x0) * (z1 - z0))).min(1.0);
        (up, if up > 0.0 { cv.max(self.coverage) } else { 0.0 })
    }
}

#[derive(Clone, Copy)]
struct Roll {
    present: bool,
    h: f64,
    hsh: u64,
}

#[derive(Clone, Copy)]
struct REntry {
    gx: i64,
    gz: i64,
    tag: u64,
    roll: Roll,
}

const RCACHE_BITS: u32 = 15;

thread_local! {
    /// `steep_around`'s recent answers: (i, j, the lattice's id, the four).
    static LIE: std::cell::RefCell<Vec<(i64, i64, u64, [f32; 4])>> = const { std::cell::RefCell::new(Vec::new()) };
    static RCACHE: std::cell::RefCell<Vec<REntry>> = const { std::cell::RefCell::new(Vec::new()) };
    static HCACHE: std::cell::RefCell<Vec<HEntry>> = const { std::cell::RefCell::new(Vec::new()) };
    static LTILES: std::cell::RefCell<Vec<LEntry>> = const { std::cell::RefCell::new(Vec::new()) };
    static TCACHE: std::cell::RefCell<Vec<TEntry>> = const { std::cell::RefCell::new(Vec::new()) };
    // the noise cells the last height evaluated on this thread landed in,
    // one for each octave of each field (see noise::Cell)
    static GCELLS: std::cell::RefCell<Vec<Cell>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Catmull-Rom through p1 and p2 at parameter t.
#[inline]
fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
    let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c = -0.5 * p0 + 0.5 * p2;
    ((a * t + b) * t + c) * t + p1
}

fn mix3(a: u64, b: u64, c: u64) -> u64 {
    let mut k = a.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b.rotate_left(32).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ c;
    k ^= k >> 32;
    k = k.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    k ^ (k >> 32)
}

/// Spacing of the fine height lattice, meters: the centres of 4-voxel
/// cells. The terrain's shortest wavelength is about 1.5 m (the 2.56 m
/// detail octave under the strongest domain warp), so sampling it per
/// 6.25 cm voxel column evaluates ~28 noise octaves 256 times a square
/// meter for a surface that 16 samples describe to within a millimetre
/// (a voxel at worst, where the knife-edge crest of a ridged octave is
/// rounded). Below this spacing the terrain *is* the Catmull-Rom surface
/// through the lattice: exact at lattice points (so 25 cm cells and
/// voxels agree there), smooth between, and the same for every thread
/// that asks.
const LAT_M: f64 = 0.25;
/// Lattice points per tile side (a tile covers 8 m x 8 m).
const TILE: i64 = 32;
/// Stored span: one extra point before and two after, so any point inside
/// the tile interpolates without touching a neighbour.
const TILE_SPAN: usize = TILE as usize + 3;
/// Tiles kept per shard before the shard starts over (64 shards; a tile
/// is 4.9 KB, so this is at most ~150 MB of recomputable data).
const TILE_SHARD_CAP: usize = 480;

struct HTile {
    h: Box<[f32]>,
    /// Amplitude of the octaves too fine for this tile's spacing.
    skipped: f64,
}

/// Shared store of height tiles. Columns are revisited by every block
/// stacked above them and by every thread generating nearby blocks; the
/// tile is computed once.
struct HeightLattice {
    id: u64,
    shards: Vec<std::sync::Mutex<std::collections::HashMap<(u8, i64, i64), std::sync::Arc<HTile>>>>,
}

/// Lattices four times coarser each (1 m, 4 m, 16 m) hold the samples the
/// next LOD levels take at their cell centres: the same sharing, without
/// the interpolation. Coarser levels than these ask too rarely to matter.
const LAT_LEVELS: u8 = 4;

fn next_cache_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl HeightLattice {
    fn new() -> Self {
        Self {
            id: next_cache_id(),
            shards: (0..64).map(|_| Default::default()).collect(),
        }
    }
}

const LTILE_BITS: u32 = 8;

struct LEntry {
    id: u64,
    lvl: u8,
    tx: i64,
    tz: i64,
    tile: Option<std::sync::Arc<HTile>>,
}

pub struct AlpineSource {
    /// Identifies answers that depend on this grid or forest configuration.
    cache_id: u64,
    seed: u64,
    voxel_m: f64,
    /// Added to voxel-lattice positions to map them into world-sample
    /// coordinates (far tree is offset so both trees sample one world).
    off_m: (f64, f64),
    /// World-coordinate xz rectangle whose content this source skips
    /// (the near tree owns it): x0, z0, x1, z1.
    carve: Option<[f64; 4]>,
    /// Does this source put the forest's trees into what it answers -
    /// their voxels, and its own stand-ins for them at coarser sizes? Not
    /// when the trees are placed by the engine instead (`ground_only`).
    trees: bool,
    base_octs: Vec<Octave>,     // continental swell
    mountain_octs: Vec<Octave>, // ridged ranges
    detail_octs: Vec<Octave>,   // fine surface detail
    warp_octs: Vec<Octave>,     // domain warp field
    mask_wavelength: f64,
    lattice: std::sync::Arc<HeightLattice>,
    /// Altitude of the water table (metres): every hollow below it holds
    /// a lake. `f64::NEG_INFINITY` for a dry world.
    water_level: f64,
    /// `unresolved` for steps of 1, 2, 4, ... voxels: asked for once for
    /// every region the builder classifies - hundreds of millions of
    /// times in a build, for one of a dozen answers.
    unresolved_by_step: [f64; 32],
}

/// Where the test scene's water stands: low enough to leave the valleys
/// their forests, high enough to fill the hollows of the lowland. On a
/// multiple of 64 m, so that the tree's blocks do not straddle the
/// surface: a deep lake is then a few large blocks of one material from
/// the surface down, which a ray crosses a block at a stride, instead of
/// a pavement of metre cubes under every wave.
pub const LAKE_LEVEL_M: f64 = 1152.0;
/// How far above the highest the ground can be a region must begin to
/// count as water through and through.
const WATER_MARGIN_M: f64 = 0.05;

impl AlpineSource {
    pub fn new(seed: u64) -> Self {
        Self::with_voxel_size(seed, VOXEL_SIZE_M as f64)
    }

    /// Same terrain sampled on a coarser voxel lattice (far-field tree).
    pub fn with_voxel_size(seed: u64, voxel_m: f64) -> Self {
        if voxel_m < 0.1 {
            // Build the tree models now, on every core. Left to first use
            // they are built from inside a generation task, with the rest
            // of that thread pool parked behind the lock.
            tree_models();
        }
        let mut src = Self {
            cache_id: next_cache_id(),
            seed,
            voxel_m,
            off_m: (0.0, 0.0),
            carve: None,
            trees: true,
            base_octs: make_octaves(45_000.0, 520.0, 4, 2.1, 0.55),
            mountain_octs: make_octaves(12_000.0, 2250.0, 11, 2.05, 0.50),
            detail_octs: make_octaves(60.0, 5.0, 5, 2.2, 0.5),
            warp_octs: make_octaves(4_000.0, 450.0, 3, 2.0, 0.5),
            mask_wavelength: 30_000.0,
            lattice: std::sync::Arc::new(HeightLattice::new()),
            water_level: LAKE_LEVEL_M,
            unresolved_by_step: [0.0; 32],
        };
        for k in 0..32 {
            src.unresolved_by_step[k] = src.unresolved_of((1u64 << k) as f64 * voxel_m);
        }
        src
    }

    pub fn with_origin_offset(mut self, dx_m: f64, dz_m: f64) -> Self {
        self.cache_id = next_cache_id();
        self.off_m = (dx_m, dz_m);
        self
    }

    pub fn with_carve(mut self, aabb: [f64; 4]) -> Self {
        self.carve = Some(aabb);
        self
    }

    /// Fill every hollow below this altitude with water (`NEG_INFINITY`:
    /// none). Sources that sample one world must agree on it.
    pub fn with_water_level(mut self, level_m: f64) -> Self {
        self.cache_id = next_cache_id();
        self.water_level = level_m;
        self
    }

    /// The ground alone: no trees in what this source answers, at any
    /// size. Where they stand is still its to say (`tree_placement`,
    /// `forest_stand`) - for the engine's placement layer, which then
    /// makes everything of them itself (`alpine_place.rs`).
    pub fn ground_only(mut self) -> Self {
        self.cache_id = next_cache_id();
        self.trees = false;
        self
    }

    /// The tree in the plot `(gx, gz)` of the forest's grid
    /// (`TREE_GRID_M` across), if one stands there: which model (of
    /// `tree_prefabs`) and the voxel of its corner.
    pub fn tree_placement(&self, gx: i64, gz: i64) -> Option<(u32, [i64; 3])> {
        self.tree_in_grid_cell(gx, gz).map(|t| (t.model, t.org))
    }

    /// The forest at a point (metres): how likely a plot there is to
    /// hold a tree, the ground's height (m), and the three kinds of tree
    /// that stand there with their shares - each as a model of middling
    /// height for the place.
    pub fn forest_stand(&self, x: f64, z: f64) -> (f32, f64, [(u32, f32); 3]) {
        let g = self.height_m(x, z, 4.0).0;
        let density = self.forest_at(x, z, g);
        let chance = (density * 1.35).clamp(0.0, 1.0) as f32;
        let treeline = self.snow_line(x, z) - 520.0;
        let high = (1.0 - (treeline - g) / 450.0).clamp(0.0, 1.0);
        let (larch, arolla_to) = (0.10 + 0.32 * high, 0.16 + 0.55 * high);
        // (a tree's height is (7 + 17 u^0.8) of the place's vigour, u
        // even over 0..1: on average 16.4 of it)
        let h = (16.4 * self.vigor(x, z, g, density)).max(2.5);
        let hidx = (((h - H_CLASS_MIN) / H_CLASS_STEP).round() as i64).clamp(0, H_CLASSES as i64 - 1) as usize;
        let of = |kind: u8| model_index(kind, hidx, 0) as u32;
        (
            chance,
            g,
            [
                (of(LARCH_K), larch as f32),
                (of(AROLLA), (arolla_to - larch) as f32),
                (of(SPRUCE), (1.0 - arolla_to) as f32),
            ],
        )
    }

    /// Where a column of voxels is in the scene's metres (x, z).
    pub fn metres(&self, x_vox: f64, z_vox: f64) -> (f64, f64) {
        (x_vox * self.voxel_m + self.off_m.0, z_vox * self.voxel_m + self.off_m.1)
    }

    /// Edge of a voxel, metres.
    pub fn voxel_m(&self) -> f64 {
        self.voxel_m
    }

    pub fn water_level(&self) -> f64 {
        self.water_level
    }

    /// Terrain height in meters. `step_m` is the sampling resolution hint —
    /// octaves finer than it are skipped. Returns (height, skipped_amp).
    /// Thread-locally memoized on the exact sample point.
    pub fn height_m(&self, x: f64, z: f64, step_m: f64) -> (f64, f64) {
        if step_m <= LAT_M {
            // every octave is resolved at the lattice spacing
            return (self.height_fine(x, z), 0.0);
        }
        self.height_analytic(x, z, step_m)
    }

    /// The fine terrain surface: Catmull-Rom through the height lattice.
    fn height_fine(&self, x: f64, z: f64) -> f64 {
        let (u, w) = (x / LAT_M - 0.5, z / LAT_M - 0.5);
        let (fu, fw) = (u.floor(), w.floor());
        let (i, j) = (fu as i64, fw as i64);
        let (tx, tz) = (i.div_euclid(TILE), j.div_euclid(TILE));
        let (lx, lz) = ((i - tx * TILE) as usize, (j - tz * TILE) as usize);
        let (a, b) = ((u - fu) as f32, (w - fw) as f32);
        self.with_tile(0, tx, tz, |t, _| {
            // stored index 0 is lattice point -1 of the tile
            let row = |r: usize| -> f32 {
                let o = (lz + r) * TILE_SPAN + lx;
                if a == 0.0 {
                    t[o + 1]
                } else {
                    cubic(t[o], t[o + 1], t[o + 2], t[o + 3], a)
                }
            };
            if b == 0.0 {
                row(1) as f64
            } else {
                cubic(row(0), row(1), row(2), row(3), b) as f64
            }
        })
    }

    /// Run `f` on the height tile (tx, tz) of lattice level `lvl`,
    /// computing it if nobody has. (`f` must not ask for another tile.)
    fn with_tile<R>(&self, lvl: u8, tx: i64, tz: i64, f: impl FnOnce(&[f32], f64) -> R) -> R {
        let id = self.lattice.id;
        let slot =
            (mix3(tx as u64, tz as u64, id ^ ((lvl as u64) << 56)) >> (64 - LTILE_BITS)) as usize;
        LTILES.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_empty() {
                c.resize_with(1 << LTILE_BITS, || LEntry {
                    id: 0,
                    lvl: 0,
                    tx: 0,
                    tz: 0,
                    tile: None,
                });
            }
            // this thread's recent tiles: no lock, no reference counting
            let e = &mut c[slot];
            if !(e.id == id && e.lvl == lvl && e.tx == tx && e.tz == tz && e.tile.is_some()) {
                *e = LEntry {
                    id,
                    lvl,
                    tx,
                    tz,
                    tile: Some(self.shared_tile(lvl, tx, tz)),
                };
            }
            let t = e.tile.as_ref().unwrap();
            f(&t.h, t.skipped)
        })
    }

    fn shared_tile(&self, lvl: u8, tx: i64, tz: i64) -> std::sync::Arc<HTile> {
        let shard = &self.lattice.shards
            [(mix3(tz as u64, tx as u64, 7 + lvl as u64) >> 58) as usize];
        if let Some(t) = shard.lock().unwrap().get(&(lvl, tx, tz)) {
            return t.clone();
        }
        // computed outside the lock; if two threads race, both get the
        // same numbers
        let t = std::sync::Arc::new(self.compute_tile(lvl, tx, tz));
        let mut m = shard.lock().unwrap();
        if m.len() >= TILE_SHARD_CAP {
            m.clear();
        }
        m.entry((lvl, tx, tz)).or_insert(t).clone()
    }

    /// Lattice heights of level `lvl` at indices `[i0, i0 + n) x [j0, j0 +
    /// n)` into `out` (row-major, n * n): one or a few tile visits for a
    /// whole patch. Returns the level's skipped amplitude.
    fn lattice_patch(&self, lvl: u8, i0: i64, j0: i64, n: usize, out: &mut [f32]) -> f64 {
        let mut skipped = 0.0;
        let mut j = j0;
        while j < j0 + n as i64 {
            let tz = j.div_euclid(TILE);
            let rows = ((tz + 1) * TILE - j).min(j0 + n as i64 - j);
            let mut i = i0;
            while i < i0 + n as i64 {
                let tx = i.div_euclid(TILE);
                let cols = ((tx + 1) * TILE - i).min(i0 + n as i64 - i);
                skipped = self.with_tile(lvl, tx, tz, |t, sk| {
                    for r in 0..rows {
                        // stored index 0 is lattice point -1 of the tile
                        let src = ((j + r - tz * TILE + 1) * TILE_SPAN as i64 + (i - tx * TILE + 1))
                            as usize;
                        let dst = ((j + r - j0) * n as i64 + (i - i0)) as usize;
                        out[dst..dst + cols as usize].copy_from_slice(&t[src..src + cols as usize]);
                    }
                    sk
                });
                i += cols;
            }
            j += rows;
        }
        skipped
    }

    /// Is this source on the grid the height lattice is built for (true
    /// 6.25 cm voxels, no offset)? Then blocks line up with lattice cells
    /// and whole patches can be read at once.
    #[inline]
    /// True voxels are sampled exactly (see `sample_block`).
    fn exact(&self, cell_vox: i64) -> bool {
        cell_vox == 1 && self.voxel_m < 0.1
    }

    fn on_lattice(&self) -> bool {
        self.voxel_m == VOXEL_SIZE_M as f64 && self.off_m == (0.0, 0.0)
    }

    /// The 16 column heights `sample_block` and `region_bounds` take for a
    /// block at (ox, oz) with cells `cell_vox` wide. Returns the largest
    /// skipped amplitude.
    fn block_heights(&self, ox: i64, oz: i64, cell_vox: i64, h: &mut [f64; 16]) -> f64 {
        let v = self.voxel_m;
        if self.on_lattice() && cell_vox >= 4 && ox % cell_vox == 0 && oz % cell_vox == 0 {
            let lvl = (cell_vox.trailing_zeros() / 2 - 1) as u8;
            if lvl < LAT_LEVELS {
                // cell centres are lattice points of this level
                let mut p = [0f32; 16];
                let skipped = self.lattice_patch(lvl, ox / cell_vox, oz / cell_vox, 4, &mut p);
                for i in 0..16 {
                    h[i] = p[i] as f64;
                }
                return skipped;
            }
        }
        if self.on_lattice() && cell_vox == 1 && ox & 3 == 0 && oz & 3 == 0 {
            // voxel columns of one lattice cell: the same interpolation
            // `height_fine` does, from one 5x5 patch
            let (i0, j0) = ((ox >> 2) - 2, (oz >> 2) - 2);
            let mut p = [0f32; 25];
            self.lattice_patch(0, i0, j0, 5, &mut p);
            for cz in 0..4 {
                let w = (oz as f64 + cz as f64 + 0.5) * v / LAT_M - 0.5;
                let fw = w.floor();
                let (rj, b) = ((fw as i64 - j0) as usize, (w - fw) as f32);
                for cx in 0..4 {
                    let u = (ox as f64 + cx as f64 + 0.5) * v / LAT_M - 0.5;
                    let fu = u.floor();
                    let (ri, a) = ((fu as i64 - i0) as usize, (u - fu) as f32);
                    let row = |r: usize| -> f32 {
                        let o = (rj + r - 1) * 5 + ri - 1;
                        if a == 0.0 {
                            p[o + 1]
                        } else {
                            cubic(p[o], p[o + 1], p[o + 2], p[o + 3], a)
                        }
                    };
                    h[cz * 4 + cx] = if b == 0.0 {
                        row(1) as f64
                    } else {
                        cubic(row(0), row(1), row(2), row(3), b) as f64
                    };
                }
            }
            return 0.0;
        }
        let step = cell_vox as f64 * v;
        let mut skipped: f64 = 0.0;
        for cz in 0..4 {
            for cx in 0..4 {
                let x = (ox as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v + self.off_m.0;
                let z = (oz as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v + self.off_m.1;
                let (hh, sk) = self.height_m(x, z, step);
                h[cz * 4 + cx] = hh;
                skipped = skipped.max(sk);
            }
        }
        skipped
    }

    /// The lie of the land at the 16 columns of a block at (ox, oz) with
    /// cells `cell_vox` wide (on the lattice, cells of sixteen metres or
    /// less): how steep it is from one point of the sixteen-metre lattice
    /// to the next - the steepest of the four ways - taken between the
    /// lattice's points for columns that lie between them. The same
    /// number for the same place, whatever the block's cells.
    fn lie_of_land(&self, ox: i64, oz: i64, cell_vox: i64, out: &mut [f64; 16]) {
        const CELL: i64 = 256; // voxels to a point of that lattice
        let mut have: Option<(i64, i64, [f32; 4])> = None;
        for cz in 0..4 {
            let w = (oz as f64 + (cz as f64 + 0.5) * cell_vox as f64) / CELL as f64 - 0.5;
            let (fj, b) = (w.floor(), w - w.floor());
            for cx in 0..4 {
                let u = (ox as f64 + (cx as f64 + 0.5) * cell_vox as f64) / CELL as f64 - 0.5;
                let (fi, a) = (u.floor(), u - u.floor());
                let (i, j) = (fi as i64, fj as i64);
                // (the columns of a small block lie between the same four
                // points, or two such fours)
                let s = match have {
                    Some((hi, hj, s)) if hi == i && hj == j => s,
                    _ => {
                        let s = self.steep_around(i, j);
                        have = Some((i, j, s));
                        s
                    }
                };
                let (a, b) = (a as f32, b as f32);
                out[cz * 4 + cx] =
                    ((s[0] * (1.0 - a) + s[1] * a) * (1.0 - b) + (s[2] * (1.0 - a) + s[3] * a) * b) as f64;
            }
        }
    }

    /// How steep the sixteen-metre lattice is at its points (i, j),
    /// (i + 1, j), (i, j + 1) and (i + 1, j + 1): at each, the steepest
    /// of the four ways to the next point. This thread's recent ones are
    /// remembered: blocks come in runs of neighbours.
    fn steep_around(&self, i: i64, j: i64) -> [f32; 4] {
        const LVL: u8 = 3;
        let id = self.lattice.id;
        let slot = (mix3(i as u64, j as u64, id ^ 0x51EE) >> (64 - 8)) as usize;
        let hit = LIE.with(|c| {
            let c = c.borrow();
            match c.get(slot) {
                Some(&(ci, cj, cid, s)) if ci == i && cj == j && cid == id => Some(s),
                _ => None,
            }
        });
        if let Some(s) = hit {
            return s;
        }
        let mut p = [0f32; 16];
        self.lattice_patch(LVL, i - 1, j - 1, 4, &mut p);
        let step = (256.0 * self.voxel_m) as f32;
        let steep = |x: usize, y: usize| {
            let c = p[y * 4 + x];
            (c - p[y * 4 + x - 1])
                .abs()
                .max((c - p[y * 4 + x + 1]).abs())
                .max((c - p[(y - 1) * 4 + x]).abs())
                .max((c - p[(y + 1) * 4 + x]).abs())
                / step
        };
        let s = [steep(1, 1), steep(2, 1), steep(1, 2), steep(2, 2)];
        LIE.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_empty() {
                c.resize(256, (i64::MIN, i64::MIN, 0, [0.0; 4]));
            }
            c[slot] = (i, j, id, s);
        });
        s
    }

    fn compute_tile(&self, lvl: u8, tx: i64, tz: i64) -> HTile {
        let step = LAT_M * 4f64.powi(lvl as i32);
        let mut h = vec![0f32; TILE_SPAN * TILE_SPAN].into_boxed_slice();
        let mut skipped = 0.0;
        if lvl == 0 {
            // The finest lattice, a point every 25 cm, is ten points to
            // the shortest wave the terrain function has (2.56 m): every
            // other point is asked of the function, and the ones between
            // are Catmull-Rom through those - within three centimetres,
            // half a voxel, of what the function says there (its
            // shortest wave, 31 cm high, comes out a twentieth lower:
            // lattice_tests::fine_lattice), for 441 evaluations of its
            // 28 octaves a tile and not 1225. In a fast low flight the
            // finest lattice was three quarters of all the heights
            // worked out: 87 million of them in ten seconds, now 44.
            // (The lattice is the surface: every
            // tile takes the points between from the same neighbours,
            // whichever tile they lie in.)
            const N: usize = TILE_SPAN.div_ceil(2) + 3;
            let at = |k: usize, t: i64| ((t * TILE + 2 * k as i64 - 4) as f64 + 0.5) * step;
            let mut e = [0f32; N * N];
            for r in 0..N {
                for c in 0..N {
                    let (hh, sk) = self.height_uncached(at(c, tx), at(r, tz), step);
                    e[r * N + c] = hh as f32;
                    skipped = sk;
                }
            }
            // (stored index c is lattice point c - 1 of the tile: the
            // odd ones were evaluated, as e[(c + 3) / 2]; an even one
            // lies between e[k] and e[k + 1], k = (c + 2) / 2)
            let mid = |p0: f32, p1: f32, p2: f32, p3: f32| (9.0 * (p1 + p2) - (p0 + p3)) * (1.0 / 16.0);
            let mut rows = [0f32; N * TILE_SPAN];
            for r in 0..N {
                let e = &e[r * N..(r + 1) * N];
                for c in 0..TILE_SPAN {
                    let k = (c + 2) / 2;
                    rows[r * TILE_SPAN + c] =
                        if c % 2 == 1 { e[k + 1] } else { mid(e[k - 1], e[k], e[k + 1], e[k + 2]) };
                }
            }
            for r in 0..TILE_SPAN {
                let k = (r + 2) / 2;
                for c in 0..TILE_SPAN {
                    let at = |k: usize| rows[k * TILE_SPAN + c];
                    h[r * TILE_SPAN + c] =
                        if r % 2 == 1 { at(k + 1) } else { mid(at(k - 1), at(k), at(k + 1), at(k + 2)) };
                }
            }
            return HTile { h, skipped };
        }
        for r in 0..TILE_SPAN {
            let z = ((tz * TILE + r as i64 - 1) as f64 + 0.5) * step;
            for c in 0..TILE_SPAN {
                let x = ((tx * TILE + c as i64 - 1) as f64 + 0.5) * step;
                let (hh, sk) = self.height_uncached(x, z, step);
                h[r * TILE_SPAN + c] = hh as f32;
                skipped = sk;
            }
        }
        HTile { h, skipped }
    }

    /// The terrain function itself at one point, octaves finer than
    /// `step_m` skipped. Thread-locally memoized on the exact sample point.
    fn height_analytic(&self, x: f64, z: f64, step_m: f64) -> (f64, f64) {
        let (xb, zb) = (x.to_bits(), z.to_bits());
        let tag = step_m.to_bits() ^ self.seed.wrapping_mul(0x1656_67B1_9E37_79F9);
        let idx = (mix3(xb, zb, tag) >> (64 - HCACHE_BITS)) as usize;
        let hit = HCACHE.with(|c| {
            let c = c.borrow();
            match c.get(idx) {
                Some(e) if e.x == xb && e.z == zb && e.tag == tag => Some(e.v),
                _ => None,
            }
        });
        if let Some(v) = hit {
            return v;
        }
        let v = self.height_uncached(x, z, step_m);
        HCACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_empty() {
                // x = all-ones is a NaN pattern: never a real coordinate
                c.resize(
                    1 << HCACHE_BITS,
                    HEntry {
                        x: u64::MAX,
                        z: 0,
                        tag: 0,
                        v: (0.0, 0.0),
                    },
                );
            }
            c[idx] = HEntry {
                x: xb,
                z: zb,
                tag,
                v,
            };
        });
        v
    }

    fn height_uncached(&self, x: f64, z: f64, step_m: f64) -> (f64, f64) {
        #[cfg(target_arch = "x86_64")]
        if crate::noise::has_x8() {
            return self.height_x8(x, z, step_m);
        }
        GCELLS.with(|c| {
            let mut c = c.borrow_mut();
            let (nw, nb, nm, nd) = (
                self.warp_octs.len(),
                self.base_octs.len(),
                self.mountain_octs.len(),
                self.detail_octs.len(),
            );
            let need = 2 * nw + nb + nm + nd + 2;
            if c.len() != need {
                c.clear();
                c.resize(need, Cell::NONE);
            }
            self.height_with(x, z, step_m, &mut c)
        })
    }

    /// Heights are asked for in runs of neighbours - a tile of them, the
    /// columns of a block - and neighbours share the noise cells of all
    /// but the finest octaves: `cells` carries them from one call to the
    /// next (a third of the streamer's generation time was hashing the
    /// same cell corners again). The result does not depend on it.
    /// `height_with`, its octaves of noise taken eight at a time
    /// (`noise::grad2_x8`): two lots, what goes by (x, z) and what goes by
    /// the warped place. The same height, bit for bit - every sum is made
    /// in the order `height_with` makes it.
    #[cfg(target_arch = "x86_64")]
    fn height_x8(&self, x: f64, z: f64, step_m: f64) -> (f64, f64) {
        let s = self.seed;
        // (`fbm_at`, `ridged_at`: an octave too fine for the step is not
        // evaluated, and its amplitude reported)
        let active = |o: &Octave| !(1.0 / o.freq < 2.0 * step_m);
        let (mut bx, mut bz, mut bs) = ([0f64; 32], [0f64; 32], [0u64; 32]);
        let mut got = [0f64; 32];

        // the two warp fields and the detail
        let mut n = 0;
        for (i, o) in self.warp_octs.iter().enumerate() {
            if active(o) {
                (bx[n], bz[n], bs[n]) = (x * o.freq, z * o.freq, (s ^ 0xA1).wrapping_add(i as u64 * 1013));
                n += 1;
            }
        }
        let (x2, z2) = (x + 7777.0, z - 3333.0);
        for (i, o) in self.warp_octs.iter().enumerate() {
            if active(o) {
                (bx[n], bz[n], bs[n]) = (x2 * o.freq, z2 * o.freq, (s ^ 0xB2).wrapping_add(i as u64 * 1013));
                n += 1;
            }
        }
        for (i, o) in self.detail_octs.iter().enumerate() {
            if active(o) {
                (bx[n], bz[n], bs[n]) = (x * o.freq, z * o.freq, (s ^ 0xF6).wrapping_add(i as u64 * 1013));
                n += 1;
            }
        }
        // SAFETY: `height_uncached` comes here only where `has_x8()`.
        unsafe { crate::noise::grad2_many(&bx, &bz, &bs, n, &mut got) };
        let mut k = 0;
        let mut fbm = |octs: &[Octave], got: &[f64; 32]| -> (f64, f64) {
            let (mut v, mut skipped) = (0.0, 0.0);
            for o in octs {
                if !active(o) {
                    skipped += o.amp;
                    continue;
                }
                v += o.amp * got[k];
                k += 1;
            }
            (v, skipped)
        };
        let (wx, skw1) = fbm(&self.warp_octs, &got);
        let (wz, skw2) = fbm(&self.warp_octs, &got);
        let (detail, skd) = fbm(&self.detail_octs, &got);
        let (xw, zw) = (x + wx, z + wz);

        // at the warped place: the base, the ridges, where mountains are,
        // and the valleys
        let mut n = 0;
        for (i, o) in self.base_octs.iter().enumerate() {
            if active(o) {
                (bx[n], bz[n], bs[n]) = (xw * o.freq, zw * o.freq, (s ^ 0xD4).wrapping_add(i as u64 * 1013));
                n += 1;
            }
        }
        for (i, o) in self.mountain_octs.iter().enumerate() {
            if active(o) {
                (bx[n], bz[n], bs[n]) = (xw * o.freq, zw * o.freq, (s ^ 0xE5).wrapping_add(i as u64 * 2027));
                n += 1;
            }
        }
        (bx[n], bz[n], bs[n]) = (xw / self.mask_wavelength, zw / self.mask_wavelength, s ^ 0xC3);
        (bx[n + 1], bz[n + 1], bs[n + 1]) = (xw / 10_000.0, zw / 10_000.0, s ^ 0x3D);
        let (at_mask, at_valley) = (n, n + 1);
        // SAFETY: as above.
        unsafe { crate::noise::grad2_many(&bx, &bz, &bs, n + 2, &mut got) };
        let mut k = 0;
        let (mut base, mut skb) = (0.0, 0.0);
        for o in &self.base_octs {
            if !active(o) {
                skb += o.amp;
                continue;
            }
            base += o.amp * got[k];
            k += 1;
        }
        // (`ridged_at`: each octave weighted by the crest of the one before)
        let (mut ridge, mut skr, mut weight) = (0.0, 0.0, 1.0);
        for o in &self.mountain_octs {
            if !active(o) {
                skr += o.amp * weight;
                continue;
            }
            let r = 1.0 - got[k].abs();
            k += 1;
            let r = r * r;
            ridge += o.amp * r * weight;
            weight = (r * 0.9).clamp(0.0, 1.0);
        }
        let m = got[at_mask];
        let vc = got[at_valley];

        // (from here on as `height_with`)
        let mask = ((m + 0.55) * 1.1).clamp(0.0, 1.0);
        let mask = mask * mask * (3.0 - 2.0 * mask);
        let amp_total = 2250.0 * 1.96;
        let rn = (ridge / amp_total).clamp(0.0, 1.0);
        let ridge = ridge * (0.60 + 0.65 * rn);
        let mut h = 620.0 + base + ridge * mask + detail;
        let vw = 1.0 - (vc.abs() * 2.2).min(1.0);
        let vw = vw * vw * (3.0 - 2.0 * vw);
        let floor = 820.0 + base * 0.25;
        h -= (h - floor).max(0.0) * (0.72 * vw);
        if h < 450.0 {
            h = 450.0 - (450.0 - h) * 0.25;
        }
        let skipped = skb + skr * 1.0 + skd + (skw1 + skw2) * 0.6;
        (h, skipped)
    }

    fn height_with(&self, x: f64, z: f64, step_m: f64, cells: &mut [Cell]) -> (f64, f64) {
        let s = self.seed;
        let (nw, nb, nm, nd) = (
            self.warp_octs.len(),
            self.base_octs.len(),
            self.mountain_octs.len(),
            self.detail_octs.len(),
        );
        let (warp1, cells) = cells.split_at_mut(nw);
        let (warp2, cells) = cells.split_at_mut(nw);
        let (basec, cells) = cells.split_at_mut(nb);
        let (ridgec, cells) = cells.split_at_mut(nm);
        let (detailc, cells) = cells.split_at_mut(nd);
        let (maskc, valleyc) = cells.split_at_mut(1);
        // domain warp
        let (wx, skw1) = fbm_at(x, z, s ^ 0xA1, &self.warp_octs, step_m, warp1);
        let (wz, skw2) =
            fbm_at(x + 7777.0, z - 3333.0, s ^ 0xB2, &self.warp_octs, step_m, warp2);
        let (xw, zw) = (x + wx, z + wz);

        // where mountains are
        let m = grad2_at(
            xw / self.mask_wavelength,
            zw / self.mask_wavelength,
            s ^ 0xC3,
            &mut maskc[0],
        );
        let mask = ((m + 0.55) * 1.1).clamp(0.0, 1.0);
        let mask = mask * mask * (3.0 - 2.0 * mask);

        let (base, skb) = fbm_at(xw, zw, s ^ 0xD4, &self.base_octs, step_m, basec);
        let (ridge, skr) = ridged_at(xw, zw, s ^ 0xE5, &self.mountain_octs, step_m, ridgec);
        let (detail, skd) = fbm_at(x, z, s ^ 0xF6, &self.detail_octs, step_m, detailc);

        // sharpen crests: ridged noise amplified toward its peaks makes
        // Swiss-style steep upper walls while valleys stay broad
        let amp_total = 2250.0 * 1.96; // geometric sum of ridged octaves
        let rn = (ridge / amp_total).clamp(0.0, 1.0);
        let ridge = ridge * (0.60 + 0.65 * rn);
        let mut h = 620.0 + base + ridge * mask + detail;
        // U-shaped glacial valleys cut through the massif: smooth channels
        // in a long-wavelength field pull terrain toward a valley floor
        let vc = grad2_at(xw / 10_000.0, zw / 10_000.0, s ^ 0x3D, &mut valleyc[0]);
        let vw = 1.0 - (vc.abs() * 2.2).min(1.0);
        let vw = vw * vw * (3.0 - 2.0 * vw);
        let floor = 820.0 + base * 0.25;
        h -= (h - floor).max(0.0) * (0.72 * vw);
        if h < 450.0 {
            h = 450.0 - (450.0 - h) * 0.25; // soften low basins
        }
        let skipped = skb + skr * 1.0 + skd + (skw1 + skw2) * 0.6;
        (h, skipped)
    }

    /// What sampling every `step` meters can miss of the octaves it does
    /// evaluate: an octave with fewer than four samples a wavelength may
    /// hide a whole crest between samples, a longer one only its curvature.
    /// (Domain warp compresses wavelengths by up to 1.7x; ridged octaves
    /// are sharpened by up to 1.25x and kinked at their crests.)
    fn unresolved(&self, step: f64) -> f64 {
        // (a whole power of two of voxels, as a region's cells are: from
        // the table - the very number `unresolved_of` gives)
        let n = step / self.voxel_m;
        if n >= 1.0 && n <= (1u64 << 31) as f64 && n.fract() == 0.0 && (n as u64).is_power_of_two() {
            let k = (n as u64).trailing_zeros() as usize;
            if (1u64 << k) as f64 * self.voxel_m == step {
                return self.unresolved_by_step[k];
            }
        }
        self.unresolved_of(step)
    }

    fn unresolved_of(&self, step: f64) -> f64 {
        let mut a = 0.0;
        for (octs, gain, stretch) in [
            (&self.base_octs, 1.0, 1.7),
            (&self.mountain_octs, 1.25, 1.7),
            (&self.detail_octs, 1.0, 1.0),
        ] {
            for o in octs.iter() {
                let lambda = 1.0 / o.freq;
                if lambda < 2.0 * step {
                    continue; // not evaluated at all: reported as skipped
                }
                let r = step * stretch / lambda;
                a += o.amp
                    * gain
                    * if r > 0.25 {
                        1.0
                    } else {
                        (std::f64::consts::PI * r).powi(2)
                    };
            }
        }
        a
    }

    /// Terrain bounds over a region, measured at its 4x4 cell centres - the
    /// very samples `sample_block` takes if the region is cut here, so they
    /// are not wasted. Returns (min, max, steepest step between adjacent
    /// samples); min and max are widened by what the samples cannot show.
    fn region_bounds(&self, origin_vox: [i64; 3], size_vox: i64) -> (f64, f64, f64) {
        let v = self.voxel_m;
        let cell_vox = size_vox / 4;
        let step = cell_vox as f64 * v;
        // (the heights a block of these cells is sampled from, if it is:
        // looked up once for the asking and the sampling)
        let (hs, skipped) = if cell_vox >= 1 {
            COLUMNS.with(|cols| {
                let mut cols = cols.borrow_mut();
                let (col, _) = cols.at(self, origin_vox[0], origin_vox[2], cell_vox);
                (col.h, col.skipped)
            })
        } else {
            let mut hs = [0f64; 16];
            let skipped = self.block_heights(origin_vox[0], origin_vox[2], cell_vox, &mut hs);
            (hs, skipped)
        };
        Self::bounds_of(&hs, skipped + self.unresolved(step))
    }

    /// (min, max, steepest step) of 16 block samples, min and max widened
    /// by half a cell of slope, `unseen` and a quarter meter.
    fn bounds_of(hs: &[f64; 16], unseen: f64) -> (f64, f64, f64) {
        let (mut mn, mut mx, mut var) = (f64::MAX, f64::MIN, 0.0f64);
        for i in 0..16 {
            mn = mn.min(hs[i]);
            mx = mx.max(hs[i]);
            if i % 4 < 3 {
                var = var.max((hs[i] - hs[i + 1]).abs());
            }
            if i < 12 {
                var = var.max((hs[i] - hs[i + 4]).abs());
            }
        }
        // half a cell from the outer samples to the region's edge, plus
        // everything this sampling step under-resolves
        let m = 0.5 * var + unseen + 0.25;
        (mn - m, mx + m, var)
    }

    fn snow_line(&self, x: f64, z: f64) -> f64 {
        2550.0 + 280.0 * grad2(x / 9000.0, z / 9000.0, self.seed ^ 0x51)
    }

    /// Public probe of forest density (for tooling).
    pub fn forest_density(&self, x: f64, z: f64, ground: f64) -> f64 {
        self.forest_at(x, z, ground)
    }

    /// Forest density in [0,1] at a point with known ground height.
    fn forest_at(&self, x: f64, z: f64, ground: f64) -> f64 {
        let treeline = self.snow_line(x, z) - 520.0;
        if ground > treeline || ground < 460.0 || ground < self.water_level + 0.6 {
            return 0.0;
        }
        self.forest_from(self.forest_noise(x, z), treeline, ground)
    }

    /// The fields a stand's thickness is made of at (x, z): they vary over
    /// hundreds of metres, and one reading serves a block of columns that
    /// differ only in how high they stand (`forest_from`).
    fn forest_noise(&self, x: f64, z: f64) -> [f64; 3] {
        let s = self.seed;
        [
            grad2(x / 1100.0, z / 1100.0, s ^ 0x7A) * 0.5 + 0.5,
            grad2(x / 260.0, z / 260.0, s ^ 0x9C) * 0.5 + 0.5,
            grad2(x / 7000.0, z / 7000.0, s ^ 0x8B) * 0.5 + 0.5,
        ]
    }

    /// `forest_at`, from its fields, the treeline and the ground's height.
    fn forest_from(&self, [patch, rag, big]: [f64; 3], treeline: f64, ground: f64) -> f64 {
        if ground > treeline || ground < 460.0 || ground < self.water_level + 0.6 {
            return 0.0;
        }
        // ragged treeline edge, dense valley floors thinning with altitude
        let edge = ((treeline - ground) / (90.0 + 160.0 * rag)).clamp(0.0, 1.0);
        let lowland = ((2000.0 - ground) / 900.0).clamp(0.35, 1.0);
        ((big * 0.52 + patch * 0.72 + rag * 0.42 - 0.30) * lowland)
            .clamp(0.0, 1.0)
            * edge
    }

    /// How well trees grow here, 0..1: tall in dense valley stands, stunted
    /// toward the treeline and in sparse edges.
    fn vigor(&self, x: f64, z: f64, ground: f64, density: f64) -> f64 {
        let treeline = self.snow_line(x, z) - 520.0;
        let alt = ((treeline - ground) / 500.0).clamp(0.0, 1.0);
        (0.42 + 0.58 * alt) * (0.70 + 0.30 * density.min(1.0))
    }

    /// Presence and height of the tree in one placement cell, decided at
    /// the cell's centre so that every representation of the forest - tree
    /// geometry, canopy columns - agrees on which trees exist.
    fn grid_roll(&self, gx: i64, gz: i64) -> Roll {
        let tag = self.cache_id;
        let idx = (mix3(gx as u64, gz as u64, tag) >> (64 - RCACHE_BITS)) as usize;
        let hit = RCACHE.with(|c| {
            let c = c.borrow();
            match c.get(idx) {
                Some(e) if e.gx == gx && e.gz == gz && e.tag == tag => Some(e.roll),
                _ => None,
            }
        });
        if let Some(r) = hit {
            return r;
        }
        let hsh = hash2i(gx, gz, self.seed ^ 0x7EE5);
        let cx = (gx as f64 + 0.5) * TREE_GRID_M;
        let cz = (gz as f64 + 0.5) * TREE_GRID_M;
        let (g, _) = self.height_m(cx, cz, 4.0);
        let density = self.forest_at(cx, cz, g);
        let roll = if hashf(hsh.rotate_left(34)) > density * 1.35 {
            Roll {
                present: false,
                h: 0.0,
                hsh,
            }
        } else {
            let u = hashf(hsh.rotate_left(49));
            let h = (7.0 + 17.0 * u.powf(0.8)) * self.vigor(cx, cz, g, density);
            Roll {
                present: true,
                h: h.max(2.5),
                hsh,
            }
        };
        RCACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_empty() {
                c.resize(
                    1 << RCACHE_BITS,
                    REntry {
                        gx: i64::MIN,
                        gz: i64::MIN,
                        tag: 0,
                        roll,
                    },
                );
            }
            c[idx] = REntry { gx, gz, tag, roll };
        });
        roll
    }

    /// Where the tree of a placement cell stands (jittered inside the cell).
    fn tree_xz(gx: i64, gz: i64, hsh: u64) -> (f64, f64) {
        (
            (gx as f64 + 0.08 + 0.84 * hashf(hsh)) * TREE_GRID_M,
            (gz as f64 + 0.08 + 0.84 * hashf(hsh.rotate_left(17))) * TREE_GRID_M,
        )
    }

    /// Far-field forest over a block of columns, gathered once per block.
    ///
    /// The canopy a column gets from this is at least as high as any tree
    /// whose crown reaches into the column - coarse forest must contain the
    /// fine one - while `coverage` says how much of it is really foliage
    /// (columns are coloured accordingly, so a sparse stand keeps its meadow
    /// tone at a distance instead of turning into solid forest).
    fn canopy_for_block(&self, x0: f64, z0: f64, span: f64, ground: f64) -> Canopy {
        let cell_m = span / 4.0;
        let pad = TREE_PAD_M;
        if cell_m >= CANOPY_STAT_CELL_M {
            // too many placement cells per column: use the stand itself,
            // probed across the block and the crowns that overhang it
            let (x1, z1) = (x0 + span, z0 + span);
            let (xm, zm) = (x0 + span * 0.5, z0 + span * 0.5);
            let mut dmax: f64 = 0.0;
            let mut dmin: f64 = 1.0;
            let mut vmax: f64 = 0.0;
            for (px, pz) in [
                (xm, zm),
                (x0 - pad, z0 - pad),
                (x1 + pad, z0 - pad),
                (x0 - pad, z1 + pad),
                (x1 + pad, z1 + pad),
                (xm, z0 - pad),
                (xm, z1 + pad),
                (x0 - pad, zm),
                (x1 + pad, zm),
            ] {
                let d = self.forest_at(px, pz, ground);
                dmin = dmin.min(d);
                if d > 0.0 {
                    dmax = dmax.max(d);
                    vmax = vmax.max(self.vigor(px, pz, ground, d));
                }
            }
            return Canopy {
                slab: if dmax > 0.0 {
                    24.0 * (vmax * 1.08).min(1.0)
                } else {
                    0.0
                },
                // (thick all over the block: every column is canopy.
                // Otherwise each column asks for itself - `sample_block`)
                coverage: if dmin >= CANOPY_CLOSES[1] { 1.0 } else { -1.0 },
                trees: [(0.0, 0.0, 0.0, 0.0); 40],
                n: 0,
            };
        }
        let mut c = Canopy {
            slab: 0.0,
            // (The least of a column that a crown reaches into: what a
            // stand that has closed makes of it - `canopy_cover`. The
            // stand varies over hundreds of metres, and this block is
            // sixteen across: one value. What the crowns themselves
            // cover of a column is worked out column by column - `over`.)
            coverage: canopy_cover(self.forest_at(x0 + span * 0.5, z0 + span * 0.5, ground), 0.0),
            trees: [(0.0, 0.0, 0.0, 0.0); 40],
            n: 0,
        };
        let gx0 = ((x0 - pad) / TREE_GRID_M).floor() as i64;
        let gx1 = ((x0 + span + pad) / TREE_GRID_M).floor() as i64;
        let gz0 = ((z0 - pad) / TREE_GRID_M).floor() as i64;
        let gz1 = ((z0 + span + pad) / TREE_GRID_M).floor() as i64;
        for gz in gz0..=gz1 {
            for gx in gx0..=gx1 {
                let r = self.grid_roll(gx, gz);
                if r.present && c.n < c.trees.len() {
                    let (tx, tz) = Self::tree_xz(gx, gz, r.hsh);
                    // widest any species grows at this height, lobes included
                    c.trees[c.n] = (tx, tz, (0.95 + 0.118 * r.h) * 1.2 + 0.1, r.h);
                    c.n += 1;
                }
            }
        }
        c
    }

    /// Deterministic tree instance for one placement-grid cell, if any.
    fn tree_in_grid_cell(&self, gx: i64, gz: i64) -> Option<Tree> {
        let tag = self.cache_id;
        let idx = (mix3(gx as u64, gz as u64, tag) >> (64 - TCACHE_BITS)) as usize;
        let hit = TCACHE.with(|c| {
            let c = c.borrow();
            match c.get(idx) {
                Some(e) if e.gx == gx && e.gz == gz && e.tag == tag => Some(e.tree),
                _ => None,
            }
        });
        if let Some(t) = hit {
            return t;
        }
        let tree = self.tree_uncached(gx, gz);
        TCACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.is_empty() {
                c.resize(
                    1 << TCACHE_BITS,
                    TEntry {
                        gx: i64::MIN,
                        gz: i64::MIN,
                        tag: 0,
                        tree: None,
                    },
                );
            }
            c[idx] = TEntry { gx, gz, tag, tree };
        });
        tree
    }

    fn tree_uncached(&self, gx: i64, gz: i64) -> Option<Tree> {
        let roll = self.grid_roll(gx, gz);
        if !roll.present {
            return None;
        }
        let (hsh, h) = (roll.hsh, roll.h);
        let (x, z) = Self::tree_xz(gx, gz, hsh);
        // reject steep ground
        let (g4, _) = self.height_m(x, z, 4.0);
        let (hx, _) = self.height_m(x + 3.0, z, 4.0);
        let (hz, _) = self.height_m(x, z + 3.0, 4.0);
        if ((hx - g4).abs() + (hz - g4).abs()) / 3.0 > 0.9 {
            return None;
        }
        // (the terrain function itself, not the lattice surface: they
        // agree to a centimetre or two, and a tile per distant tree would
        // cost a thousand times the answer)
        let (ground, _) = self.height_analytic(x, z, LAT_M);
        // species mix shifts with altitude: spruce stands in the valleys,
        // larch and arolla pine toward the treeline
        let treeline = self.snow_line(x, z) - 520.0;
        let high = (1.0 - (treeline - g4) / 450.0).clamp(0.0, 1.0);
        let k = hashf(hsh.rotate_left(7));
        let kind = if k < 0.10 + 0.32 * high {
            LARCH_K
        } else if k < 0.16 + 0.55 * high {
            AROLLA
        } else {
            SPRUCE
        };
        // the tree is a placement of the nearest model: its height class,
        // one of a few shapes, moved by whole instance blocks. The trunk
        // starts 0.4 - 1.4 m under the surface, so it always meets it.
        let hidx = (((h - H_CLASS_MIN) / H_CLASS_STEP).round() as i64).clamp(0, H_CLASSES as i64 - 1)
            as usize;
        let var = (hsh.rotate_left(23) >> 40) as usize % VARIANTS;
        let model = model_index(kind, hidx, var);
        let m = &tree_models()[model];
        let v = self.voxel_m;
        let (ax, az) = (x.round(), z.round());
        let base = (ground - 0.9).round();
        let blocks_of = |meters: f64| (meters / (INST_VOX as f64 * v)).round() as i64;
        let org = [
            (blocks_of(ax - self.off_m.0) - m.dims[0] as i64 / 2) * INST_VOX,
            blocks_of(base) * INST_VOX,
            (blocks_of(az - self.off_m.1) - m.dims[2] as i64 / 2) * INST_VOX,
        ];
        Some(Tree {
            x: ax,
            z: az,
            model: model as u32,
            org,
            ..m.tree
        })
    }

    /// Visit every tree whose crown could reach into the xz rectangle (m).
    fn for_trees_near(&self, x0: f64, z0: f64, x1: f64, z1: f64, mut f: impl FnMut(&Tree)) {
        let pad = TREE_PAD_M;
        let gx0 = ((x0 - pad) / TREE_GRID_M).floor() as i64;
        let gx1 = ((x1 + pad) / TREE_GRID_M).floor() as i64;
        let gz0 = ((z0 - pad) / TREE_GRID_M).floor() as i64;
        let gz1 = ((z1 + pad) / TREE_GRID_M).floor() as i64;
        for gz in gz0..=gz1 {
            for gx in gx0..=gx1 {
                if let Some(t) = self.tree_in_grid_cell(gx, gz) {
                    f(&t);
                }
            }
        }
    }

    /// `shell`: thickness of the surface layer. It must cover every cell a
    /// viewer can see from outside: on a slope sampled with coarse cells
    /// the exposed risers reach `slope * cell` below the surface, and a
    /// fixed thin shell would paint them with subsoil.
    /// `slope`: of the ground as this block samples it. `lie`: of the
    /// land - its slope over sixteen metres (`lie_of_land`), which says
    /// what the surface is: rock, scree, turf, snow.
    fn material_for(&self, h: f64, cell_top_m: f64, slope: f64, lie: f64, snow: f64, shell: f64) -> u8 {
        let depth = h - cell_top_m;
        if depth > 9.5 + shell {
            return mat::STONE;
        }
        let treeline = snow - 650.0;
        if depth > shell {
            return if slope > 1.1 { mat::STONE } else { mat::DIRT };
        }
        let slope = lie;
        // surface shell
        if h < self.water_level + 0.45 && slope < 0.9 {
            // under the lake, silt; along it, a strand
            return if h < self.water_level - 0.2 { mat::LAKEBED } else { mat::SAND };
        }
        if h > snow && slope < 0.95 {
            return mat::SNOW;
        }
        if slope > 0.9 {
            return mat::ROCK;
        }
        if h > treeline {
            return if slope > 0.6 { mat::SCREE } else { mat::MEADOW };
        }
        if slope > 0.62 {
            return mat::ROCK;
        }
        mat::GRASS
    }
}

/// The most trees near a column of blocks that are kept with it.
const NEAR_MOST: usize = 24;

/// What `sample_block` works out for a block that goes by where it stands
/// and not by how high: the same for every block of the column above and
/// below it. The builder asks for a block's sixty-four children one
/// after another, four high over each of sixteen places, and for every
/// place the heights were looked up, the forest probed, the trees near
/// found and the lie of the land surveyed four times over - and again
/// for the blocks that turn out to hold nothing. Each part is worked out
/// when it is first wanted (`stage`).
#[derive(Clone, Copy)]
struct Column {
    /// Whose it is: the source, the block's corner, its cells' size.
    key: (u64, i64, i64, i64),
    /// Bit 0: the forest's top is in `top`; 1: `near`; 2: `lie`, `snow`,
    /// `normal`.
    stage: u8,
    h: [f64; 16],
    h_min: f64,
    slopes: [f64; 16],
    /// fill height (>= any surface in the column)
    hf: [f64; 16],
    /// lowest the surface can be in the column
    hlo: [f64; 16],
    /// The lowest of the shell's floor under the block.
    floor_min: f64,
    /// highest filled point, canopy included
    top: [f64; 16],
    cover: [f64; 16],
    top_max: f64,
    /// How many trees stand near (kept beside the column, in `Columns`;
    /// more than `NEAR_MOST`: too many to have kept).
    n_near: u8,
    /// What `block_heights` said its sampling step leaves out.
    skipped: f64,
    lie: [f64; 16],
    snow: f64,
    normal: [f32; 3],
    /// The stand's thickness at the block's middle (NaN: not asked yet).
    density: f64,
}

/// The columns last asked about, by thread: one for each of the sixteen
/// places under a parent block, for each of four sizes of cell (a parent's
/// children are asked for together; blocks of other sizes come between).
struct Columns(Vec<Column>, Vec<[Tree; NEAR_MOST]>);

thread_local! {
    static COLUMNS: std::cell::RefCell<Columns> = const { std::cell::RefCell::new(Columns(Vec::new(), Vec::new())) };
}

impl Columns {
    /// The column of the block at (ox, oz) with cells `cell_vox` wide, its
    /// heights and the shell's floor worked out.
    fn at(
        &mut self,
        src: &AlpineSource,
        ox: i64,
        oz: i64,
        cell_vox: i64,
    ) -> (&mut Column, &mut [Tree; NEAR_MOST]) {
        if self.0.is_empty() {
            self.0 = vec![Column::NONE; 64];
            self.1 = vec![[Tree::NONE; NEAR_MOST]; 64];
        }
        let block = 4 * cell_vox;
        let slot = ((ox.div_euclid(block) & 3)
            | (oz.div_euclid(block) & 3) << 2
            | ((cell_vox.trailing_zeros() as i64 / 2) & 3) << 4) as usize;
        let key = (src.cache_id, ox, oz, cell_vox);
        let col = &mut self.0[slot];
        if col.key != key {
            *col = Column::NONE;
            col.key = key;
            col.heights(src, ox, oz, cell_vox, src.exact(cell_vox));
        }
        (col, &mut self.1[slot])
    }
}

impl Column {
    const NONE: Column = Column {
        key: (0, i64::MIN, i64::MIN, 0),
        stage: 0,
        h: [0.0; 16],
        h_min: 0.0,
        slopes: [0.0; 16],
        hf: [0.0; 16],
        hlo: [0.0; 16],
        floor_min: 0.0,
        top: [0.0; 16],
        cover: [0.0; 16],
        top_max: 0.0,
        n_near: 0,
        skipped: 0.0,
        lie: [0.0; 16],
        snow: 0.0,
        normal: [0.0, 1.0, 0.0],
        density: f64::NAN,
    };

    /// Each column against its four neighbours; a neighbour outside the
    /// block is extrapolated from the one opposite it.
    fn nb(h: &[f64; 16], i: usize) -> [f64; 4] {
        let (cx, cz) = (i % 4, i / 4);
        let c = h[i];
        let w = if cx > 0 { h[i - 1] } else { 2.0 * c - h[i + 1] };
        let e = if cx < 3 { h[i + 1] } else { 2.0 * c - h[i - 1] };
        let n = if cz > 0 { h[i - 4] } else { 2.0 * c - h[i + 4] };
        let s2 = if cz < 3 { h[i + 4] } else { 2.0 * c - h[i - 4] };
        [w, e, n, s2]
    }

    /// The heights at the 16 xz cell centres, how far the surface can
    /// stray from them, and the floor of the shell under them.
    fn heights(&mut self, src: &AlpineSource, ox: i64, oz: i64, cell_vox: i64, exact: bool) {
        let cell_m = cell_vox as f64 * src.voxel_m;
        let mut h = [0f64; 16];
        let skipped = src.block_heights(ox, oz, cell_vox, &mut h);
        let nb = |i: usize| Self::nb(&h, i);
        let mut hf = [0f64; 16]; // fill height (>= any surface in the column)
        let mut hlo = [0f64; 16]; // lowest the surface can be in the column
        let mut top = [0f64; 16]; // highest filled point, canopy included
        let mut slopes = [0f64; 16];
        for i in 0..16 {
            let c = h[i];
            let [w, e, n, s2] = nb(i);
            slopes[i] = (c - w)
                .abs()
                .max((c - e).abs())
                .max((c - n).abs())
                .max((c - s2).abs())
                / cell_m;
            // how far the surface strays from the centre sample inside the
            // footprint: half a cell of slope each way; what the slope
            // itself changes by across a cell (ground that steepens
            // towards a corner stands higher there than a straight line
            // from the centre says - at a cliff's edge, metres higher);
            // and the detail this sampling step cannot see
            let stray = if exact {
                0.0
            } else {
                let (kx, kz) = ((i % 4).clamp(1, 2), (i / 4).clamp(1, 2));
                let (rx, rz) = ((i / 4) * 4 + kx, kz * 4 + i % 4);
                let bend = (h[rx - 1] + h[rx + 1] - 2.0 * h[rx]).abs()
                    + (h[rz - 4] + h[rz + 4] - 2.0 * h[rz]).abs();
                0.25 * ((e - w).abs() + (s2 - n).abs()) + 0.25 * bend + skipped
            };
            hf[i] = c + stray;
            hlo[i] = c - stray;
            top[i] = hf[i];
        }
        // The terrain is a watertight shell, hollow underneath: a block
        // lying wholly below every column's shell floor is dropped. The
        // floor is a few cells under the lowest the surface can be in the
        // column and its neighbours, so the side of every step is closed
        // and a coarse shell always contains the finer ones. Canopy is
        // deliberately not part of this: up close there are gaps between
        // trees, and the ground must be there to show through them.
        // (Whole blocks only: a half-hollow block would cost more than a
        // solid one.)
        let mut floor_min = f64::MAX;
        for i in 0..16 {
            let (cx, cz) = (i % 4, i / 4);
            let c = hlo[i];
            let w = if cx > 0 { hlo[i - 1] } else { 2.0 * c - hlo[i + 1] };
            let e = if cx < 3 { hlo[i + 1] } else { 2.0 * c - hlo[i - 1] };
            let n = if cz > 0 { hlo[i - 4] } else { 2.0 * c - hlo[i + 4] };
            let s2 = if cz < 3 { hlo[i + 4] } else { 2.0 * c - hlo[i - 4] };
            let low = w.min(e).min(n).min(s2);
            let f = if exact {
                (c - SHELL_CELLS * cell_m).min(low - cell_m)
            } else {
                (c - (SHELL_CELLS + 0.5) * cell_m).min(low - 1.5 * cell_m)
            };
            floor_min = floor_min.min(f);
        }

        self.h = h;
        self.skipped = skipped;
        self.h_min = h.iter().cloned().fold(f64::MAX, f64::min);
        self.slopes = slopes;
        self.hf = hf;
        self.hlo = hlo;
        self.top = top;
        self.top_max = top.iter().cloned().fold(f64::MIN, f64::max);
        self.floor_min = floor_min;
    }

    /// The far forest standing on the block, if its cells are ones that
    /// trees are not told apart in: `top`, `cover`, `top_max` with it.
    fn with_canopy(&mut self, src: &AlpineSource, bx0: f64, bz0: f64, cell_m: f64, far_forest: bool) {
        if self.stage & 1 != 0 {
            return;
        }
        self.stage |= 1;
        let (h, hf, slopes) = (self.h, self.hf, self.slopes);
        let h_min = self.h_min;
        let forest_alt = h_min < FOREST_MAX_ALT_M;
        let span = 4.0 * cell_m;
        let mut top = self.top;
        let mut cover = self.cover;
        let this = src;
        let canopy = if far_forest && forest_alt {
            Some(this.canopy_for_block(bx0, bz0, span, h_min))
        } else {
            None
        };
        let mut stand: Option<([f64; 3], f64)> = None;
        let mut top_max = f64::MIN;
        for i in 0..16 {
            let c = h[i];
            if let Some(cn) = &canopy {
                if c < FOREST_MAX_ALT_M {
                    let x = bx0 + ((i % 4) as f64 + 0.5) * cell_m;
                    let z = bz0 + ((i / 4) as f64 + 0.5) * cell_m;
                    let half = cell_m * 0.5;
                    let (up, cv) = cn.over(x - half, z - half, x + half, z + half, slopes[i]);
                    if up > 0.0 {
                        top[i] = hf[i] + 0.23 + up;
                        // (coloured by how thick the stand is at the
                        // column, where it is not thick all over the
                        // block: its clearings stay)
                        cover[i] = if cv < 0.0 {
                            // (up to a block of 64 m, from one reading
                            // of the stand's fields at its middle)
                            // (the stand's thickness there, and how
                            // well its trees grow: `vigor`)
                            let (d, line) = if span <= 64.0 {
                                let (n, line) = *stand.get_or_insert_with(|| {
                                    let (mx, mz) = (bx0 + span * 0.5, bz0 + span * 0.5);
                                    (this.forest_noise(mx, mz), this.snow_line(mx, mz) - 520.0)
                                });
                                (this.forest_from(n, line, c), line)
                            } else {
                                (this.forest_at(x, z, c), this.snow_line(x, z) - 520.0)
                            };
                            let grown = (0.42 + 0.58 * ((line - c) / 500.0).clamp(0.0, 1.0))
                                * (0.70 + 0.30 * d.min(1.0));
                            canopy_cover(d, canopy_plan(d, grown))
                        } else {
                            cv
                        };
                    }
                }
            }
            top_max = top_max.max(top[i]);
        }
        self.top = top;
        self.cover = cover;
        self.top_max = top_max;
    }

    /// The trees that stand near the block (whichever of them reach a
    /// given block of the column is for that block to ask).
    fn with_trees(&mut self, src: &AlpineSource, near: &mut [Tree; NEAR_MOST], bx0: f64, bz0: f64, span: f64) {
        if self.stage & 2 != 0 {
            return;
        }
        self.stage |= 2;
        let mut n = 0usize;
        src.for_trees_near(bx0, bz0, bx0 + span, bz0 + span, |t| {
            if n < NEAR_MOST {
                near[n] = *t;
            }
            n += 1;
        });
        self.n_near = n.min(255) as u8;
    }

    /// The lie of the land under the block, the snow line over it, and
    /// which way its surface faces.
    #[allow(clippy::too_many_arguments)]
    fn with_lie(&mut self, src: &AlpineSource, ox: i64, oz: i64, cell_vox: i64, bx0: f64, bz0: f64, cell_m: f64) {
        if self.stage & 4 != 0 {
            return;
        }
        self.stage |= 4;
        let h = self.h;
        let nb = |i: usize| Self::nb(&h, i);
        let span = 4.0 * cell_m;
        let this = src;
        // What the surface is - rock, scree, turf - goes by the lie of the
        // land, not by the slope between this block's own samples: that
        // is steeper the finer it is measured, and a hillside was a third
        // rock in cells of a metre, three quarters rock in voxels, and
        // changed colour as it came near. (For cells of sixteen metres
        // and up - and for a tree off the lattice - their own samples
        // are the lie of the land.)
        let mut lie = [0f64; 16];
        if this.on_lattice() && cell_vox <= 256 {
            this.lie_of_land(ox, oz, cell_vox, &mut lie);
        } else {
            for i in 0..16 {
                let c = h[i];
                let [w, e, n, s2] = nb(i);
                lie[i] = (c - w).abs().max((c - e).abs()).max((c - n).abs()).max((c - s2).abs()) / cell_m;
            }
        }

        self.lie = lie;
        let normal = &mut self.normal;
        // block-average surface normal from the height gradient
        {
            // mean of right half minus left half; centroids are 2*cell apart
            let gx = ((h[2] + h[3] + h[6] + h[7] + h[10] + h[11] + h[14] + h[15])
                - (h[0] + h[1] + h[4] + h[5] + h[8] + h[9] + h[12] + h[13]))
                / (8.0 * 2.0 * cell_m);
            let gz = ((h[8] + h[9] + h[10] + h[11] + h[12] + h[13] + h[14] + h[15])
                - (h[0] + h[1] + h[2] + h[3] + h[4] + h[5] + h[6] + h[7]))
                / (8.0 * 2.0 * cell_m);
            let len = (gx * gx + 1.0 + gz * gz).sqrt();
            *normal = [(-gx / len) as f32, (1.0 / len) as f32, (-gz / len) as f32];
        }

        self.snow = src.snow_line(bx0 + span * 0.5, bz0 + span * 0.5);
    }
}

impl VoxelSource for AlpineSource {
    fn allows_dominant_material(&self, _o: [i64; 3], _size: i64) -> bool {
        true
    }

    fn classify(&self, origin_vox: [i64; 3], size_vox: i64) -> RegionClass {
        let v = self.voxel_m;
        let x0 = origin_vox[0] as f64 * v + self.off_m.0;
        let z0 = origin_vox[2] as f64 * v + self.off_m.1;
        let y0 = origin_vox[1] as f64 * v;
        let size_m = size_vox as f64 * v;
        let y1 = y0 + size_m;
        if let Some(c) = self.carve {
            let (x1, z1) = (x0 + size_m, z0 + size_m);
            if x0 >= c[0] && z0 >= c[1] && x1 <= c[2] && z1 <= c[3] {
                return RegionClass::Empty; // fully owned by another tree
            }
        }
        let (mn, mx, var) = self.region_bounds(origin_vox, size_vox);
        // (`mx` is already widened by all the surface can stray; nothing
        // grows under water to need the vegetation's margin as well)
        if y0 >= mx + WATER_MARGIN_M && y0 < self.water_level {
            // Above the ground and below the water table: water, all of
            // it if the surface is higher still (and none of it is
            // another tree's to hold).
            let (x1, z1) = (x0 + size_m, z0 + size_m);
            let shared = self
                .carve
                .is_some_and(|c| x1 > c[0] && z1 > c[1] && x0 < c[2] && z0 < c[3]);
            return if y1 <= self.water_level && !shared {
                RegionClass::Solid(mat::WATER)
            } else {
                RegionClass::Mixed
            };
        }
        if y0 >= mx + 0.7 {
            // Above the terrain (0.7 m: grass blades + slack): only
            // vegetation can reach in here.
            if !self.trees || y0 >= mx + VEG_TOP_M + 0.7 || mn >= FOREST_MAX_ALT_M {
                return RegionClass::Empty;
            }
            if size_m > TREE_CLASSIFY_MAX_M {
                // may be sampled as canopy columns: stay conservative
                return RegionClass::Mixed;
            }
            // Small enough that only geometric trees matter: test the
            // actual instances. Air between and above crowns is the bulk
            // of a forest's volume - culling it here keeps generation
            // proportional to tree surface, not to the air around it.
            let (x1, z1) = (x0 + size_m, z0 + size_m);
            let mut any = false;
            self.for_trees_near(x0, z0, x1, z1, |t| {
                any = any || t.reaches(origin_vox, size_vox);
            });
            return if any {
                RegionClass::Mixed
            } else {
                RegionClass::Empty
            };
        }
        // Under the surface the terrain is a shell, hollow below. A column's
        // shell floor is a few cells under the lowest of the column and its
        // neighbours, at whatever cell size this region ends up sampled.
        if y1 <= mn - (SHELL_CELLS + 2.0) * (size_m / 4.0) - 1.5 * var {
            return RegionClass::Empty;
        }
        RegionClass::Mixed
    }

    /// The ground is drawn as a shell (see `classify`); under it there
    /// is earth, and stone under that, as deep as anyone digs.
    fn buried(&self, origin_vox: [i64; 3], cell_vox: i64, mats: &mut [u8; 64]) -> u64 {
        let v = self.voxel_m;
        COLUMNS.with(|cols| {
            let mut cols = cols.borrow_mut();
            let (col, _) = cols.at(self, origin_vox[0], origin_vox[2], cell_vox);
            let mut mask = 0u64;
            for at in 0..16usize {
                let hc = col.h[at];
                for cy in 0..4usize {
                    let top = (origin_vox[1] as f64 + (cy as f64 + 1.0) * cell_vox as f64) * v;
                    let mid = top - 0.5 * cell_vox as f64 * v;
                    if mid < hc {
                        let bit = (at & 3) + 4 * cy + 16 * (at >> 2);
                        mask |= 1u64 << bit;
                        mats[bit] = if hc - top > 9.5 { mat::STONE } else { mat::DIRT };
                    }
                }
            }
            mask
        })
    }

    fn sample_block(
        &self,
        origin_vox: [i64; 3],
        cell_vox: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        let v = self.voxel_m;
        let cell_m = cell_vox as f64 * v;
        // True voxels are sampled exactly. Coarser cells are conservative:
        // filled if anything inside them may be, so content that is absent
        // at a distance is absent up close - the engine never has to
        // revisit a region it found empty.
        let exact = self.exact(cell_vox);

        let y_lo = origin_vox[1] as f64 * v;
        let y_hi = (origin_vox[1] + 4 * cell_vox) as f64 * v;
        let far_forest = cell_m > TREE_GEOM_MAX_CELL_M;
        let bx0 = origin_vox[0] as f64 * v + self.off_m.0;
        let bz0 = origin_vox[2] as f64 * v + self.off_m.1;
        let span = 4.0 * cell_m;
        // Everything about the block that goes by where it stands and not
        // by how high - the heights under it, the shell's floor, the forest
        // over it, the trees near it, the lie of the land - is the same
        // for the blocks above and below it, and three in five of the
        // blocks asked for come just after one of those: it is kept (see
        // `Column`), and each part worked out when first wanted.
        let mut trees = [Tree::NONE; 16];
        let mut n_trees = 0usize;
        let found = COLUMNS.with(|cols| {
            let mut cols = cols.borrow_mut();
            let (col, near) = cols.at(self, origin_vox[0], origin_vox[2], cell_vox);
            // Wholly under the shell's floor: nothing. (Said before the
            // forest and the lie of the land are asked about: two blocks
            // in five that are sampled turn out empty, most of them these
            // - the few layers `classify` cannot rule out from the bounds
            // it goes by. No tree reaches down here.)
            if y_hi <= col.floor_min {
                return None;
            }
            col.with_canopy(self, bx0, bz0, cell_m, far_forest && self.trees);
            let forest_alt = col.h_min < FOREST_MAX_ALT_M;
            // trees that can actually reach this block (geometry mode only)
            if self.trees && !far_forest && forest_alt && y_lo < col.top_max + TREE_H_MAX {
                col.with_trees(self, near, bx0, bz0, span);
                if col.n_near as usize > NEAR_MOST {
                    // (too many to have kept: asked for again)
                    self.for_trees_near(bx0, bz0, bx0 + span, bz0 + span, |t| {
                        if n_trees < 16 && t.reaches(origin_vox, 4 * cell_vox) {
                            trees[n_trees] = *t;
                            n_trees += 1;
                        }
                    });
                } else {
                    for t in &near[..col.n_near as usize] {
                        if n_trees < 16 && t.reaches(origin_vox, 4 * cell_vox) {
                            trees[n_trees] = *t;
                            n_trees += 1;
                        }
                    }
                }
            }
            // (where the ground lies under the water table, the water is
            // the top of what the block can hold)
            let mut top_max = col.top_max;
            if col.h_min < self.water_level {
                top_max = top_max.max(self.water_level - 0.25);
            }
            // entirely above anything this block could hold
            if n_trees == 0 && y_lo >= top_max + 0.25 {
                return None;
            }
            col.with_lie(self, origin_vox[0], origin_vox[2], cell_vox, bx0, bz0, cell_m);
            Some(*col)
        });
        let Some(col) = found else {
            return 0;
        };
        let trees = &trees[..n_trees];
        let Column { h, hf, top, cover, slopes, lie, .. } = col;
        *normal = col.normal;
        let block_snow = col.snow;
        let mut block_density = col.density;
        let mut mask = 0u64;
        let mut tree_cells = 0u32;
        let mut terrain_cells = 0u32;
        let mut hit_tree: Option<Tree> = None;
        for cz in 0..4usize {
            for cx in 0..4usize {
                let col = cz * 4 + cx;
                let hc = h[col];
                let x = (origin_vox[0] as f64 + (cx as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.0;
                let z = (origin_vox[2] as f64 + (cz as f64 + 0.5) * cell_vox as f64) * v
                    + self.off_m.1;
                if let Some(c) = self.carve {
                    if x >= c[0] && z >= c[1] && x < c[2] && z < c[3] {
                        continue; // column owned by another tree
                    }
                }
                let slope = slopes[col];
                let forestable = hc < FOREST_MAX_ALT_M && slope < 1.0;
                // surface shell thickness grows with cell size and slope so
                // coarse-LOD risers show the surface material, not subsoil
                let shell = 2.5 + cell_m * (1.0 + 1.5 * slope);
                let snow = if span < 64.0 {
                    block_snow // varies ~3 cm per metre: one value serves
                } else {
                    self.snow_line(x, z)
                };
                // (the line between rock and turf is ragged: a column's
                // own tenth either way)
                let lie = lie[col]
                    + 0.2
                        * (hashf(hash2i(
                            (x / cell_m.max(0.25)).floor() as i64,
                            (z / cell_m.max(0.25)).floor() as i64,
                            self.seed ^ 0x11E,
                        )) - 0.5);
                let surface = self.material_for(hc, hc, slope, lie, snow, shell);
                let grassy = surface == mat::GRASS || surface == mat::MEADOW;
                // Coarse cells stand in for the grass blades above them too:
                // wherever a blade can stand in them, which is any ground
                // not under water - not only where this cell's centre
                // happens to be turf. (Where it was litter or rock with
                // blades at its edge, the cell above read empty at 25 cm,
                // the engine dropped the block, and the blades in it were
                // never asked for again.) The blades themselves stand on
                // turf: on rock they made it green at arm's length and
                // grey from across the valley.
                let fill = if !exact && hf[col] >= self.water_level {
                    hf[col] + 0.23
                } else {
                    hf[col]
                };
                // forest floor (needle litter) under resolved trees: lazily
                // evaluated, only surface-shell cells ask
                let mut density = f64::NAN;
                // far field: forests are canopy columns over the terrain;
                // each reads as foliage or as the ground beneath it, in
                // proportion to the stand's coverage
                let canopy_top = top[col].max(fill);
                let canopy_mat = if canopy_top > fill {
                    let ch = hash2i(
                        (x / cell_m).floor() as i64,
                        (z / cell_m).floor() as i64,
                        self.seed ^ 0xCA90,
                    );
                    // A stand as a sheet of columns, each lit by the open
                    // sky: what it stands for is crowns in the sun, crowns
                    // and ground in each other's shade, litter between.
                    // All of one leaf where a crown reached (four-metre
                    // columns: nearly everywhere), it was a tenth greener
                    // and brighter than the same forest a ring nearer,
                    // where every tree shades the next, and smooth - the
                    // line across a hillside where trees became forest.
                    // So the shade is in the mix.
                    let r = hashf(ch);
                    let c = cover[col];
                    if r < CANOPY_MIX[0] * c {
                        mat::LEAF_TIP
                    } else if r < CANOPY_MIX[1] * c {
                        mat::LEAF
                    } else if r < CANOPY_MIX[2] * c {
                        mat::LEAF_DARK
                    } else if r < c {
                        mat::LITTER
                    } else {
                        surface
                    }
                } else {
                    surface
                };
                // grass blades: tiny columns above the surface at voxel scale
                // (none in the water: a blade rooted under it would leave
                // its tip afloat)
                let blade_h = if exact && grassy && y_hi > hc && y_lo < hc + 0.25 && hc >= self.water_level {
                    let hv = hash2i(
                        (x / v).floor() as i64,
                        (z / v).floor() as i64,
                        self.seed ^ 0x6A55,
                    );
                    // A turf, not a field of pegs: more than half the
                    // ground carries a blade, most of them one voxel
                    // high, in tufts the best part of a metre across
                    // where they stand thicker and taller. (Sparse tall
                    // blades leave the ground between them in a well of
                    // shadow, and the meadow reads as black with green
                    // dots on it.)
                    let tuft = tuft_noise(x, z, self.seed);
                    if hashf(hv) < 0.42 + 0.40 * tuft {
                        let r = hashf(hv.rotate_left(23));
                        let tall = 0.10 + 0.22 * tuft; // share over one voxel
                        if r < 1.0 - tall {
                            0.06
                        } else if r < 1.0 - tall * 0.35 {
                            0.12
                        } else if r < 1.0 - tall * 0.08 {
                            0.18
                        } else {
                            0.23
                        }
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                for cy in 0..4usize {
                    let y_bot = (origin_vox[1] as f64 + cy as f64 * cell_vox as f64) * v;
                    let y_mid =
                        (origin_vox[1] as f64 + (cy as f64 + 0.5) * cell_vox as f64) * v;
                    let y_top = (origin_vox[1] as f64 + (cy as f64 + 1.0) * cell_vox as f64) * v;
                    let bit = cx + cy * 4 + cz * 16;
                    let in_terrain = if exact { y_mid < hc } else { y_bot < fill };
                    if in_terrain {
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        let mut m = self.material_for(hc, y_top.min(hc), slope, lie, snow, shell);
                        // (the forest's floor: under trees this source
                        // draws, only where they are drawn as trees - a
                        // stand seen from afar is its canopy. Under trees
                        // placed by the engine, at every size: what shows
                        // of the ground between them is its litter.)
                        if (!far_forest || !self.trees) && forestable && (m == mat::GRASS || m == mat::MEADOW) {
                            if density.is_nan() {
                                // the stand varies over hundreds of
                                // meters: one value serves a small block
                                density = if span <= 4.0 {
                                    if block_density.is_nan() {
                                        block_density = self.forest_at(
                                            bx0 + span * 0.5,
                                            bz0 + span * 0.5,
                                            h[5],
                                        );
                                    }
                                    block_density
                                } else {
                                    self.forest_at(x, z, hc)
                                };
                            }
                            // dithered edge: litter thins out into meadow
                            // instead of ending on a noise contour
                            let dh = hash2i(
                                (x * 4.0).floor() as i64,
                                (z * 4.0).floor() as i64,
                                self.seed ^ 0xD127,
                            );
                            if density > 0.34 + 0.24 * hashf(dh) {
                                m = if !exact && hc >= self.water_level {
                                    // (a coarse cell stands for the
                                    // blades on it too, as on turf)
                                    mat::FLOOR_SWARD
                                } else if hashf(dh.rotate_left(29)) < 0.16 {
                                    mat::MOSS
                                } else {
                                    mat::LITTER
                                };
                            }
                        }
                        // A coarse cell of turf stands for what grows on
                        // it as well: its colour is that of the sward as
                        // it is seen at full detail - turf, green blades,
                        // one in ten of straw, the odd flower head - and
                        // not of the turf alone. (Left as turf, a meadow a
                        // ring further out was a sixth less red: darker
                        // and greener, and the line where it became itself
                        // crossed every hillside and ran ahead of a fast
                        // camera. Tried first: each coarse cell given what
                        // stands at its middle - blade, straw, flower - so
                        // that the kinds are there in their shares. The
                        // colour is then right over any stretch, but a
                        // cell waiting to be refined is a square of straw
                        // or of yellow four pixels wide where there will
                        // be specks.)
                        if !exact && (m == mat::GRASS || m == mat::MEADOW) && hc >= self.water_level {
                            m = match (m == mat::GRASS, hc < snow - 150.0) {
                                (true, false) => mat::GRASS_SWARD,
                                (true, true) => mat::GRASS_SWARD_BLOOM,
                                (false, false) => mat::MEADOW_SWARD,
                                (false, true) => mat::MEADOW_SWARD_BLOOM,
                            };
                        }
                        mats[bit] = m;
                    } else if y_bot < canopy_top {
                        // far-field canopy column
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        mats[bit] = canopy_mat;
                    } else if (if exact { y_mid } else { y_bot }) < self.water_level {
                        // above the ground, below the water table
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        mats[bit] = mat::WATER;
                    } else if blade_h > 0.0 && y_mid < hc + blade_h {
                        mask |= 1u64 << bit;
                        terrain_cells += 1;
                        // mostly green blades, some straw, and in open
                        // ground the odd flower head on the top voxel
                        let bh = hash2i(
                            (x / v).floor() as i64,
                            (z / v).floor() as i64,
                            self.seed ^ 0xB1AD,
                        );
                        let r = hashf(bh);
                        let top = y_mid + v >= hc + blade_h;
                        mats[bit] = if top && r < 0.022 && hc < snow - 150.0 {
                            match bh >> 61 {
                                0..=3 => mat::FLOWER_YELLOW,
                                4 | 5 => mat::FLOWER_WHITE,
                                _ => mat::FLOWER_VIOLET,
                            }
                        } else if r > 0.90 {
                            mat::STRAW_BLADE
                        } else {
                            mat::GRASS_BLADE
                        };
                    } else {
                        let o = [
                            origin_vox[0] + cx as i64 * cell_vox,
                            origin_vox[1] + cy as i64 * cell_vox,
                            origin_vox[2] + cz as i64 * cell_vox,
                        ];
                        for t in trees {
                            if let Some(m) = t.cell(o, cell_vox) {
                                mask |= 1u64 << bit;
                                tree_cells += 1;
                                mats[bit] = m;
                                hit_tree = Some(*t);
                                break;
                            }
                        }
                    }
                }
            }
        }
        // A block a tree reaches into holds something, whatever its cells
        // were found too slight to show: one that comes back empty is never
        // looked into again, and the tree's part in it would be gone at
        // every finer level. The fullest of its metres stands for it.
        if mask == 0 && cell_vox == 16 && !trees.is_empty() {
            let mut best = (0u32, 0u8, 0usize, Tree::NONE);
            for bit in 0..64usize {
                let o = [
                    origin_vox[0] + (bit & 3) as i64 * 16,
                    origin_vox[1] + ((bit >> 2) & 3) as i64 * 16,
                    origin_vox[2] + (bit >> 4) as i64 * 16,
                ];
                for t in trees {
                    let (n, m) = t.metre_fill(o);
                    if n > best.0 {
                        best = (n, m, bit, *t);
                    }
                }
            }
            if best.0 > 0 {
                mask = 1u64 << best.2;
                mats[best.2] = best.1;
                tree_cells += 1;
                hit_tree = Some(best.3);
            }
        }
        // blocks dominated by canopy get a radial crown normal
        if tree_cells > terrain_cells {
            if let Some(t) = hit_tree {
                let bx = (origin_vox[0] + 2 * cell_vox) as f64 * v + self.off_m.0;
                let bz = (origin_vox[2] + 2 * cell_vox) as f64 * v + self.off_m.1;
                *normal = crown_normal(&t, bx, bz);
            }
        }
        mask
    }

    fn child_mask(&self, origin_vox: [i64; 3], size_vox: i64) -> u64 {
        if !self.on_lattice() || origin_vox[0] & 15 != 0 || origin_vox[2] & 15 != 0 {
            return u64::MAX;
        }
        let v = self.voxel_m;
        let y0 = origin_vox[1] as f64 * v;
        let (li, lj) = (origin_vox[0] >> 2, origin_vox[2] >> 2);
        let mut mask = 0u64;
        // trees standing in or over this block
        let mut trees = [Tree::NONE; 24];
        let mut n_trees = 0;
        let span = size_vox as f64 * v;
        let (x0, z0) = (origin_vox[0] as f64 * v, origin_vox[2] as f64 * v);
        match size_vox {
            // children are blocks of true voxels: one lattice point under
            // each column of them
            16 => {
                let mut p = [0f32; 36];
                self.lattice_patch(0, li - 1, lj - 1, 6, &mut p);
                for cz in 0..4usize {
                    for cx in 0..4usize {
                        let at = |dx: usize, dz: usize| p[(cz + dz) * 6 + cx + dx] as f64;
                        let (c, w, e, n, s2) = (at(1, 1), at(0, 1), at(2, 1), at(1, 0), at(1, 2));
                        // the surface over this quarter-meter: the sample,
                        // half a cell of slope, and what the spline can
                        // add to that where the ground curves
                        let stray = 0.25 * ((e - w).abs() + (s2 - n).abs())
                            + 0.25 * ((e - 2.0 * c + w).abs() + (n - 2.0 * c + s2).abs())
                            + 0.02;
                        let (lo, hi) = (c - stray, c + stray);
                        // sample_block keeps a voxel block between the
                        // shell floor and the grass tips
                        let floor = lo - (3.0 * v).max(hi - lo + v);
                        // ... or the water over it
                        let top = if lo < self.water_level {
                            (hi + 0.25).max(self.water_level)
                        } else {
                            hi + 0.25
                        };
                        for cy in 0..4usize {
                            let (yl, yh) = (y0 + cy as f64 * 0.25, y0 + (cy as f64 + 1.0) * 0.25);
                            if yl < top && yh > floor {
                                mask |= 1u64 << (cx + cy * 4 + cz * 16);
                            }
                        }
                    }
                }
                if self.trees {
                    self.for_trees_near(x0, z0, x0 + span, z0 + span, |t| {
                        let l = [0, 1, 2].map(|a| (origin_vox[a] - t.org[a]) >> 4);
                        if let Some(b) = tree_models()[t.model as usize].block(l) {
                            mask |= b.mask25;
                        }
                    });
                }
                mask
            }
            // children are instance-sized blocks: exactly what `classify`
            // would say of each, from one patch instead of 64 x 16 lookups
            64 => {
                let mut p = [0f32; 256];
                self.lattice_patch(0, li, lj, 16, &mut p);
                if self.trees {
                    self.for_trees_near(x0, z0, x0 + span, z0 + span, |t| {
                        if n_trees < trees.len() && t.reaches(origin_vox, size_vox) {
                            trees[n_trees] = *t;
                            n_trees += 1;
                        }
                    });
                }
                let full = n_trees == trees.len(); // too many to list: assume any
                let unseen = self.unresolved(LAT_M);
                for cz in 0..4usize {
                    for cx in 0..4usize {
                        let mut hs = [0f64; 16];
                        for r in 0..4 {
                            for q in 0..4 {
                                hs[r * 4 + q] = p[(cz * 4 + r) * 16 + cx * 4 + q] as f64;
                            }
                        }
                        let (mn, mx, var) = Self::bounds_of(&hs, unseen);
                        for cy in 0..4usize {
                            let bit = 1u64 << (cx + cy * 4 + cz * 16);
                            let (yl, yh) = (y0 + cy as f64, y0 + cy as f64 + 1.0);
                            if yl >= mx + WATER_MARGIN_M && yl < self.water_level {
                                mask |= bit; // water
                            } else if yl >= mx + 0.7 {
                                // above the terrain: only a tree can be here
                                if !self.trees || yl >= mx + VEG_TOP_M + 0.7 || mn >= FOREST_MAX_ALT_M {
                                    continue;
                                }
                                let o = [
                                    origin_vox[0] + cx as i64 * 16,
                                    origin_vox[1] + cy as i64 * 16,
                                    origin_vox[2] + cz as i64 * 16,
                                ];
                                if full || trees[..n_trees].iter().any(|t| t.reaches(o, 16)) {
                                    mask |= bit;
                                }
                            } else if yh > mn - (SHELL_CELLS + 2.0) * 0.25 - 1.5 * var {
                                mask |= bit;
                            }
                        }
                    }
                }
                mask
            }
            _ => u64::MAX,
        }
    }

    fn instance_block(&self) -> i64 {
        if self.voxel_m < 0.1 && self.trees {
            INST_VOX
        } else {
            0 // the far field has no tree geometry
        }
    }

    fn prefabs(&self) -> Vec<std::sync::Arc<dyn voxel_engine::source::Prefab>> {
        if self.voxel_m >= 0.1 || !self.trees {
            return Vec::new();
        }
        tree_models()
            .iter()
            .map(|m| m.clone() as std::sync::Arc<dyn voxel_engine::source::Prefab>)
            .collect()
    }

    fn instance_at(&self, origin_vox: [i64; 3]) -> Option<voxel_engine::source::InstanceRef> {
        if !self.trees {
            return None;
        }
        // clear of the terrain and everything growing on it (the same test
        // `classify` uses), and inside exactly one tree
        let (mn, mx, _) = self.region_bounds(origin_vox, INST_VOX);
        let v = self.voxel_m;
        let y0 = origin_vox[1] as f64 * v;
        if y0 < mx + 0.7 || mn >= FOREST_MAX_ALT_M {
            return None;
        }
        let x0 = origin_vox[0] as f64 * v + self.off_m.0;
        let z0 = origin_vox[2] as f64 * v + self.off_m.1;
        let span = INST_VOX as f64 * v;
        let mut found: Option<voxel_engine::source::InstanceRef> = None;
        let mut count = 0;
        self.for_trees_near(x0, z0, x0 + span, z0 + span, |t| {
            if t.reaches(origin_vox, INST_VOX) {
                count += 1;
                found = Some(voxel_engine::source::InstanceRef {
                    prefab: t.model,
                    block: [0, 1, 2].map(|a| ((origin_vox[a] - t.org[a]) >> 4) as u32),
                });
            }
        });
        if count == 1 {
            found
        } else {
            None
        }
    }
}

#[cfg(test)]
mod lattice_tests {
    use super::*;

    #[test]
    fn tree_cache_respects_voxel_grid_origin_and_water_level() {
        let near = AlpineSource::new(1337);
        let far = AlpineSource::with_voxel_size(1337, 1.0).with_origin_offset(-512.0, 512.0);
        let (gx, gz, near_tree) = (30000 / TREE_GRID_M as i64..30900 / TREE_GRID_M as i64).find_map(|gz| {
            (29800 / TREE_GRID_M as i64..30600 / TREE_GRID_M as i64).find_map(|gx| near.tree_uncached(gx, gz).map(|tree| (gx, gz, tree)))
        }).expect("a tree in the spawn valley");
        let far_tree = far.tree_uncached(gx, gz).expect("same tree on the other grid");
        assert_ne!(near_tree.org, far_tree.org);
        for src in [&near, &far, &near] {
            let expected = src.tree_uncached(gx, gz).unwrap();
            assert_eq!(src.tree_placement(gx, gz), Some((expected.model, expected.org)));
        }
        let flooded = near.with_water_level(f64::MAX);
        assert!(!flooded.grid_roll(gx, gz).present);
        assert!(flooded.tree_placement(gx, gz).is_none());
    }

    /// The finest height lattice is the terrain function at every other
    /// point and Catmull-Rom between: how far that is from the function
    /// itself, and that neighbouring tiles agree where they overlap.
    #[test]
    fn fine_lattice() {
        let src = AlpineSource::new(1);
        let mut worst = 0.0f64;
        // (around the spawn valley, on the massif, in the lowland)
        for (tx, tz) in [(3766i64, 3848i64), (3900, 4100), (1200, 900), (-40, 77)] {
            let a = src.compute_tile(0, tx, tz);
            let b = src.compute_tile(0, tx + 1, tz);
            let c = src.compute_tile(0, tx, tz + 1);
            for r in 0..TILE_SPAN {
                for k in 0..3 {
                    assert_eq!(
                        a.h[r * TILE_SPAN + TILE as usize + k].to_bits(),
                        b.h[r * TILE_SPAN + k].to_bits()
                    );
                    assert_eq!(
                        a.h[(TILE as usize + k) * TILE_SPAN + r].to_bits(),
                        c.h[k * TILE_SPAN + r].to_bits()
                    );
                }
            }
            for r in 0..TILE_SPAN {
                let z = ((tz * TILE + r as i64 - 1) as f64 + 0.5) * LAT_M;
                for col in 0..TILE_SPAN {
                    let x = ((tx * TILE + col as i64 - 1) as f64 + 0.5) * LAT_M;
                    let exact = src.height_uncached(x, z, LAT_M).0;
                    let got = a.h[r * TILE_SPAN + col] as f64;
                    if r % 2 == 1 && col % 2 == 1 {
                        assert!((got - exact).abs() < 1e-3, "{got} {exact}");
                    }
                    worst = worst.max((got - exact).abs());
                }
            }
        }
        eprintln!("fine lattice: at most {:.1} mm from the terrain function", worst * 1e3);
        assert!(worst < 0.04, "{worst}");
    }

    /// `child_mask` may only clear children that really are empty: every
    /// cleared child is sampled the slow way and must come back with
    /// nothing. Columns of blocks from under the ground to above the
    /// treetops, in forest all over the world.
    /// A block sampled empty at any resolution holds no voxel and no
    /// prefab. The engine relies on it: a child that comes back empty when
    /// its parent is refined is dropped, and nothing looks there again.
    /// (Single cells may differ between resolutions - a block that exists
    /// is sampled afresh, all of it, when it is refined.)
    #[test]
    fn empty_blocks_are_empty() {
        // any voxel, or a prefab block, in the cube of `size` at `o`? (What.)
        fn holds(src: &AlpineSource, o: [i64; 3], size: i64) -> Option<String> {
            if size == 16 && src.instance_at(o).is_some() {
                return Some(format!("a prefab block at {o:?}"));
            }
            if size == 4 {
                let (mut m, mut n) = ([0u8; 64], [0f32; 3]);
                let mask = src.sample_block(o, 1, &mut m, &mut n);
                return (mask != 0).then(|| {
                    format!(
                        "voxels at {o:?} ({mask:016x}, material {}), ground there {:.2} m",
                        m[mask.trailing_zeros() as usize],
                        src.height_m((o[0] + 2) as f64 / 16.0, (o[2] + 2) as f64 / 16.0, 0.0625).0
                    )
                });
            }
            if src.classify(o, size) == RegionClass::Empty {
                return None;
            }
            let sub = size / 4;
            let maybe = src.child_mask(o, size);
            (0..64i64).find_map(|b| {
                (maybe >> b & 1 == 1)
                    .then(|| holds(src, [o[0] + (b & 3) * sub, o[1] + ((b >> 2) & 3) * sub, o[2] + (b >> 4) * sub], sub))
                    .flatten()
            })
        }
        let src = AlpineSource::new(1);
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let (mut blocks, mut empty, mut spots) = (0u64, 0u64, 0);
        let mut bad: Vec<String> = Vec::new();
        while spots < 1500 {
            let (x, z) = (4000.0 + rnd() * 56000.0, 4000.0 + rnd() * 56000.0);
            let g = src.height_m(x, z, 1.0).0;
            if src.forest_density(x, z, g) < 0.3 && spots % 3 != 0 {
                continue; // mostly forest, some open ground
            }
            spots += 1;
            for (cell, layers) in [(4i64, 40), (16, 12), (64, 4)] {
                let size = cell * 4;
                let ox = ((x * 16.0) as i64).div_euclid(size) * size;
                let oz = ((z * 16.0) as i64).div_euclid(size) * size;
                let y_lo = (((g - 2.0) * 16.0) as i64).div_euclid(size) * size;
                for k in 0..layers {
                    let o = [ox, y_lo + k * size, oz];
                    blocks += 1;
                    if size == 16 && src.instance_at(o).is_some() {
                        continue; // linked, not sampled
                    }
                    let (mut m, mut n) = ([0u8; 64], [0f32; 3]);
                    if src.sample_block(o, cell, &mut m, &mut n) != 0 {
                        continue;
                    }
                    empty += 1;
                    if let Some(what) = holds(&src, o, size) {
                        if bad.len() < 12 {
                            let mut hs = [0f64; 16];
                            let skipped = src.block_heights(o[0], o[2], cell, &mut hs);
                            bad.push(format!(
                                "block {o:?} of {cell}-voxel cells (from {:.2} m up) is sampled empty but holds {what}; its columns stand at {:.2}..{:.2} m, unseen {skipped:.2}",
                                o[1] as f64 / 16.0,
                                hs.iter().cloned().fold(f64::MAX, f64::min),
                                hs.iter().cloned().fold(f64::MIN, f64::max),
                            ));
                        }
                    }
                }
            }
        }
        println!("empty blocks: {blocks} sampled, {empty} empty and searched voxel by voxel");
        assert!(bad.is_empty(), "blocks sampled empty hold content:\n{}", bad.join("\n"));
    }

    #[test]
    fn child_mask_is_conservative() {
        let src = AlpineSource::new(1);
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let (mut cleared, mut kept, mut kept_empty, mut spots) = (0u64, 0u64, 0u64, 0);
        while spots < 300 {
            let (x, z) = (4000.0 + rnd() * 56000.0, 4000.0 + rnd() * 56000.0);
            let g = src.height_m(x, z, 1.0).0;
            if src.forest_density(x, z, g) < 0.3 && spots % 3 != 0 {
                continue; // mostly forest, some open ground
            }
            spots += 1;
            for size in [16i64, 64] {
                let ox = ((x * 16.0) as i64).div_euclid(size) * size;
                let oz = ((z * 16.0) as i64).div_euclid(size) * size;
                let y_lo = (((g - 3.0) * 16.0) as i64).div_euclid(size) * size;
                let layers = if size == 16 { 30 } else { 8 };
                for k in 0..layers {
                    let o = [ox, y_lo + k * size, oz];
                    let mask = src.child_mask(o, size);
                    let cell = size / 4;
                    for bit in 0..64i64 {
                        let co = [o[0] + (bit & 3) * cell, o[1] + ((bit >> 2) & 3) * cell, o[2] + (bit >> 4) * cell];
                        let empty = if cell == 4 {
                            let (mut m, mut n) = ([0u8; 64], [0f32; 3]);
                            src.sample_block(co, 1, &mut m, &mut n) == 0
                        } else {
                            src.instance_at(co).is_none() && src.classify(co, cell) == RegionClass::Empty
                        };
                        if mask >> bit & 1 == 0 {
                            cleared += 1;
                            assert!(empty, "child {co:?} of block {o:?} size {size} was cleared but holds content");
                        } else {
                            kept += 1;
                            kept_empty += empty as u64;
                        }
                    }
                }
            }
        }
        println!("child_mask: {cleared} children cleared, {kept} kept of which {kept_empty} turned out empty");
        assert!(cleared > kept, "the mask should clear most children");
    }

    /// How far the lattice surface strays from the terrain function, and
    /// that it is exact at lattice points.
    #[test]
    fn lattice_error() {
        let src = AlpineSource::new(1);
        let mut worst: f64 = 0.0;
        let mut sum = 0.0;
        let mut n = 0u32;
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut rnd = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for patch in 0..400 {
            // patches all over the world, a few meters each
            let (px, pz) = (2000.0 + rnd() * 60000.0, 2000.0 + rnd() * 60000.0);
            for _ in 0..500 {
                let (x, z) = (px + rnd() * 6.0, pz + rnd() * 6.0);
                let fine = src.height_m(x, z, VOXEL_SIZE_M as f64).0;
                let exact = src.height_uncached(x, z, LAT_M).0;
                let e = (fine - exact).abs();
                worst = worst.max(e);
                sum += e;
                n += 1;
            }
            // at the lattice points that are asked of the function
            // (every other one: `compute_tile`) the two are the same
            // number (to f32)
            let x = (2.0 * (px / (2.0 * LAT_M)).floor() + 0.5) * LAT_M;
            let z = (2.0 * (pz / (2.0 * LAT_M)).floor() + 0.5) * LAT_M;
            let d = (src.height_m(x, z, LAT_M).0 - src.height_uncached(x, z, LAT_M).0).abs();
            assert!(d < 1e-3, "patch {patch}: lattice point off by {d}");
        }
        println!("lattice error: worst {:.4} m, mean {:.5} m over {n} samples", worst, sum / n as f64);
        // two millimetres on open ground; up to two and a half voxels
        // where a ridged octave's knife-edge crest is rounded over the
        // half metre between two points asked of the function (0.064 m
        // and 0.6 mm when every lattice point was)
        assert!(sum / (n as f64) < 0.003, "lattice surface is off by {} m on average", sum / n as f64);
        assert!(worst < 0.20, "lattice surface strays {worst} m from the terrain function");
    }
}
