//! Fixed-size opaque pages, so the binary ground truth is independent of
//! both shader implementations. Brick indexing follows the 64-tree layout.
use anyhow::{ensure, Context, Result};
use std::path::Path;
use voxel_engine::{
    cache,
    source::{RegionClass, VoxelSource},
    world::{World, META_HOMOG, META_LEAF},
};

pub const N: usize = 256;
pub const BRICKS: u32 = (N / 4).pow(3) as u32;

pub struct Page(Vec<u64>);

fn brick(x: usize, y: usize, z: usize) -> usize {
    x / 4 + (N / 4) * (y / 4 + (N / 4) * (z / 4))
}

fn bit(x: usize, y: usize, z: usize) -> usize {
    (x & 3) + 4 * (y & 3) + 16 * (z & 3)
}

fn hash(mut i: u32) -> u32 {
    i ^= i >> 16;
    i = i.wrapping_mul(0x7feb352d);
    i ^= i >> 15;
    i.wrapping_mul(0x846ca68b)
}

impl Page {
    pub fn generate(name: &str) -> Self {
        let mut data = vec![0; BRICKS as usize];
        for z in 0..N {
            for x in 0..N {
                let hill = (30. + 12. * (x as f32 * 0.052).sin() + 10. * (z as f32 * 0.075).cos())
                    as usize;
                let block = hash((x / 48 + 7 * (z / 52)) as u32);
                let wall = (6..42).contains(&(x % 48)) && (5..47).contains(&(z % 52));
                let dx = (x % 32) as i32 - 16;
                let dz = (z % 32) as i32 - 16;
                let d2 = dx * dx + dz * dz;
                let crown = hill as i32 + 36 + (block % 28) as i32;
                for y in 0..160 {
                    let solid = match name {
                        "hills" => y < hill,
                        "streets" => {
                            y < 28
                                || (wall
                                    && y < 54 + (block % 100) as usize
                                    && ((x % 48 > 8 && x % 48 < 39 && z % 52 > 7 && z % 52 < 44)
                                        || x % 7 < 4 && z % 7 < 4
                                        || y % 13 < 8))
                        }
                        "forest" => {
                            y < hill
                                || (d2 < 5 && (y as i32) < crown)
                                || (d2 + ((y as i32 - crown) / 2).pow(2) < 222
                                    && hash((x + N * (y + N * z)) as u32) % 8 < 3)
                        }
                        "canopy" => y < 90 || (y == 95 && (x + z) % 13 != 0),
                        _ => panic!("unknown fixture {name}"),
                    };
                    if solid {
                        data[brick(x, y, z)] |= 1 << bit(x, y, z);
                    }
                }
            }
        }
        Self(data)
    }

    // Input is a *copy* of a local .lvw. Decode one page as binary
    // occupancy, including stored coarse cells. No material inference.
    pub fn cached(path: &Path, low: [usize; 3]) -> Result<Self> {
        let hex = path
            .file_stem()
            .and_then(|v| v.to_str())
            .and_then(|s| s.rsplit_once('_'))
            .context("expected near_<key>.lvw")?
            .1;
        let world = cache::load(path, u64::from_str_radix(hex, 16)?)?;
        ensure!(
            low.iter()
                .all(|v| v % 4 == 0 && v.saturating_add(N) <= world.root_size_vox as usize),
            "unaligned or out of range page"
        );
        let mut page = vec![0; BRICKS as usize];
        for z in (0..N).step_by(4) {
            for y in (0..N).step_by(4) {
                for x in (0..N).step_by(4) {
                    page[brick(x, y, z)] =
                        Self::extract(&world, [low[0] + x, low[1] + y, low[2] + z]);
                }
            }
        }
        Ok(Self(page))
    }

    fn extract(world: &World, p: [usize; 3]) -> u64 {
        let mut idx = 0;
        let mut size = world.root_size_vox as usize;
        loop {
            let node = world.nodes[idx];
            let mask = node.mask[0] as u64 | (node.mask[1] as u64) << 32;
            if size == 4 {
                return mask;
            }
            size /= 4;
            let b = 1u64 << bit(p[0] / size, p[1] / size, p[2] / size);
            if mask & b == 0 {
                return 0;
            }
            if node.meta & (META_HOMOG | META_LEAF) != 0 {
                return !0;
            }
            idx = node.base as usize + (mask & (b - 1)).count_ones() as usize;
        }
    }

    pub fn occupied(&self, [x, y, z]: [usize; 3]) -> bool {
        self.0[brick(x, y, z)] & (1 << bit(x, y, z)) != 0
    }

    pub fn masks(&self) -> &[u64] {
        &self.0
    }

    pub fn boundaries() -> Vec<[u32; 4]> {
        // Include lattice corners, half steps, and one Q10 unit either
        // side of a grid plane. Exercise the low and high edges as well.
        (0..8192)
            .map(|i: u32| {
                let mut p = [0u32; 4];
                let h = hash(i);
                for (k, coordinate) in p[..3].iter_mut().enumerate() {
                    let ix = (i >> (3 * k)) & 7;
                    let whole = match i / 512 {
                        0 => 0,
                        1 => 255,
                        _ => (h >> (8 * k)) & 255,
                    };
                    *coordinate =
                        whole * 1024 + [0, 1, 255, 256, 512, 768, 1022, 1023][ix as usize];
                }
                p
            })
            .collect()
    }

    // Mix first ground surface with roofs. Four displaced views have
    // independent subvoxel phases. The 8x4 packets remain spatially local.
    pub fn receivers(
        &self,
        width: usize,
        height: usize,
        phase: u32,
        ground_only: bool,
    ) -> Vec<[u32; 4]> {
        let mut levels = vec![[0; 2]; N * N];
        for z in 0..N {
            for x in 0..N {
                let mut first = None;
                let mut last = 0;
                for y in 1..N {
                    if self.occupied([x, y - 1, z]) && !self.occupied([x, y, z]) {
                        first.get_or_insert(y);
                        last = y;
                    }
                }
                levels[x + N * z] = [first.unwrap_or(0), last];
            }
        }
        (0..width * height)
            .map(|i| {
                let tile = i / 32;
                let u = 8 * (tile % (width / 8)) + i % 8;
                let v = 4 * (tile / (width / 8)) + (i / 8) % 4;
                let h = hash(i as u32 ^ phase.wrapping_mul(0x9e3779b9));
                let coord = |a: usize, n: usize, j: u32, delta: u32| {
                    let q = (a * 1024 + (j as usize & 1023)) * 255 / n;
                    (q as u32 + delta * 256) | 1
                };
                let x = coord(u, width, h, phase);
                let z = coord(v, height, h >> 10, 3 - phase);
                let roof = usize::from(!ground_only && (u / 32 + v / 32).is_multiple_of(2));
                let y = levels[(x as usize >> 10) + N * (z as usize >> 10)][roof];
                [x, (y as u32) * 1024 + 257, z, 0]
            })
            .collect()
    }

    // Exact independent grid walk. Q10 origins, positive integer direction,
    // crossing times in units of 1/(1024 * product(direction)).
    pub fn visible(&self, origin: [u32; 4], dir: [u32; 3]) -> u32 {
        let mut p = [origin[0] >> 10, origin[1] >> 10, origin[2] >> 10];
        let step = dir.map(|a| dir.iter().product::<u32>() / a);
        let mut clock = std::array::from_fn::<_, 3, _>(|k| (1024 - (origin[k] & 1023)) * step[k]);
        loop {
            if p.iter().any(|&v| v >= N as u32) {
                return 1;
            }
            if self.occupied(p.map(|v| v as usize)) {
                return 0;
            }
            let t = *clock.iter().min().unwrap();
            for k in 0..3 {
                if clock[k] == t {
                    p[k] += 1;
                    clock[k] += 1024 * step[k];
                }
            }
        }
    }
}

impl VoxelSource for Page {
    fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
        RegionClass::Mixed
    }

    fn sample_block(&self, at: [i64; 3], cell: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
        assert_eq!(cell, 1);
        let [x, y, z] = at.map(|v| v as usize);
        mats.fill(1);
        self.0[brick(x, y, z)]
    }
}

#[test]
fn crossings_skip_cells_touched_only_at_a_corner() {
    let mut page = Page(vec![0; BRICKS as usize]);
    // Before (3,3,3) the ray is in (2,2,2). It exits all axes together.
    for i in 1..7 {
        let [x, y, z] = [2 + (i & 1), 2 + ((i >> 1) & 1), 2 + (i >> 2)];
        page.0[brick(x, y, z)] |= 1 << bit(x, y, z);
    }
    let r = [2 * 1024 + 768, 2 * 1024 + 768, 2 * 1024 + 512, 0];
    assert_eq!(page.visible(r, [1, 1, 2]), 1);
    page.0[0] |= 1 << bit(3, 3, 3);
    assert_eq!(page.visible(r, [1, 1, 2]), 0);
    assert_eq!(
        page.visible([4 * 1024, 3 * 1024, 3 * 1024, 0], [2, 3, 4]),
        1
    );
}

#[test]
fn empty_octant_exit_with_a_simultaneous_internal_crossing() {
    let page = Page::generate("hills");
    assert!(!page.occupied([137, 48, 168]));
    assert!(page.occupied([138, 48, 168]));
    assert!(!page.occupied([138, 49, 168]));
    assert_eq!(page.visible([140545, 49409, 171061, 0], [1, 1, 2]), 1);
}
