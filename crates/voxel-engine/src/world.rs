//! CPU-side sparse voxel 64-tree builder.
//!
//! Tree layout (matches shaders/trace.comp):
//! - Every node covers `4^(depth_total - depth)` voxels per axis; children split by 4.
//! - `GpuNode { mask: u64, base: u32, meta: u32 }`, 16 bytes.
//!   - Interior: `base` = index of first child in the node pool; children of one
//!     node are contiguous, ordered by ascending set-bit index of `mask`
//!     (bit = x + y*4 + z*16).
//!   - Leaf (covers 4³ voxels): `mask` = voxel occupancy, `base` = index of the
//!     first material byte in the brick pool (compacted by popcount).
//!   - Homogeneous solid: flag in `meta`, no children at all.
//! - `meta` bits: [31] leaf, [30] homogeneous, [29:24] material id,
//!   [23:0] average color RGB888 (r in low byte).

use crate::VOXEL_SIZE_M;
use bytemuck::{Pod, Zeroable};
use fastnoise_lite::{FastNoiseLite, FractalType, NoiseType};

pub const META_LEAF: u32 = 1 << 31;
pub const META_HOMOG: u32 = 1 << 30;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct GpuNode {
    pub mask: [u32; 2],
    pub base: u32,
    pub meta: u32,
}

/// Material palette. Must match PALETTE in trace.comp.
pub const PALETTE: [[f32; 3]; 7] = [
    [0.0, 0.0, 0.0],    // 0 air
    [0.27, 0.52, 0.21], // 1 grass
    [0.42, 0.31, 0.22], // 2 dirt
    [0.52, 0.52, 0.53], // 3 stone
    [0.93, 0.94, 0.97], // 4 snow
    [0.78, 0.72, 0.52], // 5 sand
    [0.20, 0.42, 0.65], // 6 water
];

pub struct World {
    pub nodes: Vec<GpuNode>,
    /// Material bytes packed 4 per u32 (little-endian order).
    pub materials_packed: Vec<u32>,
    pub root_size_vox: u32,
    pub material_count: usize,
    pub heightfield: Heightfield,
}

enum BNode {
    Leaf { mask: u64, mats: Vec<u8>, avg: [u8; 3] },
    Homog { material: u8, avg: [u8; 3] },
    Inner { mask: u64, children: Vec<BNode>, avg: [u8; 3] },
}

impl BNode {
    fn avg(&self) -> [u8; 3] {
        match self {
            BNode::Leaf { avg, .. } | BNode::Homog { avg, .. } | BNode::Inner { avg, .. } => *avg,
        }
    }
}

fn color_u8(mat: u8) -> [u8; 3] {
    let c = PALETTE[mat as usize];
    [
        (c[0] * 255.0) as u8,
        (c[1] * 255.0) as u8,
        (c[2] * 255.0) as u8,
    ]
}

/// Heightmap with a min/max pyramid for fast region classification.
pub struct Heightfield {
    pub size: usize,          // voxels per axis (x,z)
    pub heights: Vec<u16>,    // terrain height in voxels; solid where y < h
    /// pyramid[k]: min/max over 4^(k+1)-sized cells
    pyramid: Vec<Vec<(u16, u16)>>,
}

impl Heightfield {
    pub fn generate(size: usize, seed: i32) -> Self {
        let mut base = FastNoiseLite::with_seed(seed);
        base.set_noise_type(Some(NoiseType::OpenSimplex2));
        base.set_fractal_type(Some(FractalType::FBm));
        base.set_fractal_octaves(Some(6));
        base.set_frequency(Some(0.0008)); // per-voxel frequency
        base.set_fractal_lacunarity(Some(2.02));
        base.set_fractal_gain(Some(0.5));

        let mut ridge = FastNoiseLite::with_seed(seed.wrapping_add(7));
        ridge.set_noise_type(Some(NoiseType::OpenSimplex2));
        ridge.set_fractal_type(Some(FractalType::Ridged));
        ridge.set_fractal_octaves(Some(5));
        ridge.set_frequency(Some(0.0003));

        let base_h = size as f32 * 0.22;
        let amp = size as f32 * 0.16;
        let mut heights = vec![0u16; size * size];
        // parallelize across rows with scoped threads
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8);
        let rows_per = size.div_ceil(threads);
        std::thread::scope(|s| {
            for (ti, chunk) in heights.chunks_mut(rows_per * size).enumerate() {
                let base = &base;
                let ridge = &ridge;
                s.spawn(move || {
                    let z0 = ti * rows_per;
                    for (dz, row) in chunk.chunks_mut(size).enumerate() {
                        let z = (z0 + dz) as f32;
                        for (x, h) in row.iter_mut().enumerate() {
                            let b = base.get_noise_2d(x as f32, z);
                            let r = ridge.get_noise_2d(x as f32, z);
                            let v = base_h + amp * (0.55 * b + 0.65 * r * r * 2.0 - 0.3);
                            *h = v.clamp(1.0, (size - 1) as f32) as u16;
                        }
                    }
                });
            }
        });

        // min/max pyramid, levels of cell size 4, 16, 64, ...
        let mut pyramid = Vec::new();
        let mut prev_min_max: Vec<(u16, u16)> = heights.iter().map(|&h| (h, h)).collect();
        let mut prev_size = size;
        while prev_size > 1 {
            let cur_size = prev_size / 4;
            let mut cur = vec![(u16::MAX, 0u16); cur_size * cur_size];
            for cz in 0..cur_size {
                for cx in 0..cur_size {
                    let mut mn = u16::MAX;
                    let mut mx = 0u16;
                    for dz in 0..4 {
                        for dx in 0..4 {
                            let (a, b) = prev_min_max[(cz * 4 + dz) * prev_size + cx * 4 + dx];
                            mn = mn.min(a);
                            mx = mx.max(b);
                        }
                    }
                    cur[cz * cur_size + cx] = (mn, mx);
                }
            }
            pyramid.push(cur.clone());
            prev_min_max = cur;
            prev_size = cur_size;
        }
        Self {
            size,
            heights,
            pyramid,
        }
    }

    #[inline]
    pub fn height(&self, x: usize, z: usize) -> u16 {
        self.heights[z * self.size + x]
    }

    /// min/max height over region [x0, x0+s) x [z0, z0+s); s is a power of 4 >= 4.
    fn region_min_max(&self, x0: usize, z0: usize, s: usize) -> (u16, u16) {
        let level = (s.trailing_zeros() / 2 - 1) as usize; // s=4 -> 0, s=16 -> 1, ...
        let grid = self.size >> ((level + 1) * 2);
        let (cx, cz) = (x0 / s, z0 / s);
        self.pyramid[level][cz * grid + cx]
    }
}

pub struct TerrainParams {
    pub snow_line: u16, // voxel height above which exposed surface is snow
    pub sand_line: u16, // below this, surface is sand
}

struct Builder<'a> {
    hf: &'a Heightfield,
    p: TerrainParams,
}

impl Builder<'_> {
    #[inline]
    fn material(&self, x: usize, y: usize, z: usize) -> u8 {
        let h = self.hf.height(x, z) as usize;
        debug_assert!(y < h);
        let depth = h - 1 - y;
        if depth == 0 {
            if y + 1 >= self.p.snow_line as usize {
                4 // snow
            } else if y < self.p.sand_line as usize {
                5 // sand
            } else {
                1 // grass
            }
        } else if depth < 48 {
            2 // dirt
        } else {
            3 // stone
        }
    }

    /// Build the subtree covering [x0,x0+s)² starting at height y0; s = size in voxels.
    /// Returns None when the region is entirely empty.
    fn build(&self, x0: usize, y0: usize, z0: usize, s: usize) -> Option<BNode> {
        let (mn, mx) = self.hf.region_min_max(x0, z0, s);
        if y0 >= mx as usize {
            return None; // fully air
        }
        if y0 + s <= mn as usize {
            // fully solid; near-surface solid regions read as dirt, deep ones as stone
            let depth_below = mn as usize - (y0 + s);
            let mat = if depth_below < 48 { 2u8 } else { 3u8 };
            return Some(BNode::Homog {
                material: mat,
                avg: color_u8(mat),
            });
        }
        if s == 4 {
            let mut mask = 0u64;
            let mut mats = Vec::new();
            let mut acc = [0u32; 3];
            for z in 0..4usize {
                for y in 0..4usize {
                    for x in 0..4usize {
                        let (wx, wy, wz) = (x0 + x, y0 + y, z0 + z);
                        if wy < self.hf.height(wx, wz) as usize {
                            mask |= 1u64 << (x + y * 4 + z * 16);
                            let m = self.material(wx, wy, wz);
                            let c = color_u8(m);
                            acc[0] += c[0] as u32;
                            acc[1] += c[1] as u32;
                            acc[2] += c[2] as u32;
                            mats.push(m);
                        }
                    }
                }
            }
            if mask == 0 {
                return None;
            }
            let n = mats.len() as u32;
            let avg = [
                (acc[0] / n) as u8,
                (acc[1] / n) as u8,
                (acc[2] / n) as u8,
            ];
            return Some(BNode::Leaf { mask, mats, avg });
        }
        // interior: recurse into 64 children
        let cs = s / 4;
        let mut mask = 0u64;
        let mut children = Vec::new();
        let mut acc = [0u32; 3];
        for cz in 0..4usize {
            for cy in 0..4usize {
                for cx in 0..4usize {
                    if let Some(child) =
                        self.build(x0 + cx * cs, y0 + cy * cs, z0 + cz * cs, cs)
                    {
                        mask |= 1u64 << (cx + cy * 4 + cz * 16);
                        let a = child.avg();
                        acc[0] += a[0] as u32;
                        acc[1] += a[1] as u32;
                        acc[2] += a[2] as u32;
                        children.push(child);
                    }
                }
            }
        }
        if children.is_empty() {
            return None;
        }
        let n = children.len() as u32;
        let avg = [
            (acc[0] / n) as u8,
            (acc[1] / n) as u8,
            (acc[2] / n) as u8,
        ];
        // all 64 children homogeneous same material -> collapse
        if children.len() == 64 {
            let all_same = children.iter().all(|c| match (c, &children[0]) {
                (BNode::Homog { material: a, .. }, BNode::Homog { material: b, .. }) => a == b,
                _ => false,
            });
            if all_same {
                if let BNode::Homog { material, .. } = children[0] {
                    return Some(BNode::Homog {
                        material,
                        avg: color_u8(material),
                    });
                }
            }
        }
        Some(BNode::Inner {
            mask,
            children,
            avg,
        })
    }
}

fn meta_of(avg: [u8; 3], flags: u32, material: u8) -> u32 {
    flags
        | ((material as u32 & 0x3f) << 24)
        | ((avg[2] as u32) << 16)
        | ((avg[1] as u32) << 8)
        | (avg[0] as u32)
}

fn flatten(root: BNode) -> (Vec<GpuNode>, Vec<u8>) {
    let mut nodes = vec![GpuNode::zeroed()];
    let mut mats: Vec<u8> = Vec::new();
    let mut stack: Vec<(usize, BNode)> = vec![(0, root)];
    while let Some((idx, node)) = stack.pop() {
        match node {
            BNode::Leaf { mask, mats: m, avg } => {
                nodes[idx] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: mats.len() as u32,
                    meta: meta_of(avg, META_LEAF, 0),
                };
                mats.extend_from_slice(&m);
            }
            BNode::Homog { material, avg } => {
                nodes[idx] = GpuNode {
                    mask: [u32::MAX, u32::MAX],
                    base: 0,
                    meta: meta_of(avg, META_HOMOG, material),
                };
            }
            BNode::Inner {
                mask,
                children,
                avg,
            } => {
                let base = nodes.len();
                nodes.resize(base + children.len(), GpuNode::zeroed());
                nodes[idx] = GpuNode {
                    mask: [mask as u32, (mask >> 32) as u32],
                    base: base as u32,
                    meta: meta_of(avg, 0, 0),
                };
                for (i, child) in children.into_iter().enumerate() {
                    stack.push((base + i, child));
                }
            }
        }
    }
    (nodes, mats)
}

impl World {
    /// Generate a terrain world. `depth` levels => root covers 4^depth voxels/axis.
    pub fn terrain(depth: u32, seed: i32) -> Self {
        let size = 4usize.pow(depth);
        let t0 = std::time::Instant::now();
        let hf = Heightfield::generate(size, seed);
        log::info!(
            "heightfield {}x{} generated in {:.2}s",
            size,
            size,
            t0.elapsed().as_secs_f32()
        );
        let t0 = std::time::Instant::now();
        let b = Builder {
            hf: &hf,
            p: TerrainParams {
                snow_line: (size as f32 * 0.33) as u16,
                sand_line: (size as f32 * 0.18) as u16,
            },
        };
        let root = b
            .build(0, 0, 0, size)
            .expect("world is entirely empty");
        let (nodes, mats) = flatten(root);
        log::info!(
            "tree built in {:.2}s: {} nodes ({:.1} MB), {} leaf materials ({:.1} MB), world {:.0} m",
            t0.elapsed().as_secs_f32(),
            nodes.len(),
            (nodes.len() * 16) as f64 / 1e6,
            mats.len(),
            mats.len() as f64 / 1e6,
            size as f32 * VOXEL_SIZE_M,
        );
        let material_count = mats.len();
        let mut materials_packed = vec![0u32; mats.len().div_ceil(4).max(1)];
        for (i, &m) in mats.iter().enumerate() {
            materials_packed[i / 4] |= (m as u32) << ((i % 4) * 8);
        }
        Self {
            nodes,
            materials_packed,
            root_size_vox: size as u32,
            material_count,
            heightfield: hf,
        }
    }

    /// Terrain surface height (meters) at world position (meters) — for camera placement.
    pub fn surface_height_m(&self, x: f32, z: f32) -> f32 {
        let vx = ((x / VOXEL_SIZE_M) as usize).min(self.heightfield.size - 1);
        let vz = ((z / VOXEL_SIZE_M) as usize).min(self.heightfield.size - 1);
        self.heightfield.height(vx, vz) as f32 * VOXEL_SIZE_M
    }
}
