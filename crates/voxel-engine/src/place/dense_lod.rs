//! Exact 4- and 16-voxel cells for dense, 16-voxel instance blocks.
use super::*;
use rayon::prelude::*;

const EDGE: usize = 16;

struct Block {
    fine: [LodCell; 64],
    coarse: LodCell,
    // Seen along X, Y and Z. One bit per line of voxels.
    projection: [[u16; EDGE]; 3],
}

impl Block {
    fn empty() -> Self {
        Self {
            fine: [LodCell::default(); 64],
            coarse: LodCell::default(),
            projection: [[0; EDGE]; 3],
        }
    }

    fn uniform(material: u8) -> Self {
        if material == 0 {
            return Self::empty();
        }
        let surface = LodCell {
            cover: [255; 3],
            mats: [material, 0, 0],
            share: [255, 0, 0],
        };
        Self {
            fine: std::array::from_fn(|i| {
                // An interior four-voxel cube has coverage in all directions
                // but contributes no exposed material to the histogram.
                let xyz = [i % 4, i / 4 % 4, i / 16];
                if xyz.iter().any(|&p| p == 0 || p == 3) {
                    surface
                } else {
                    LodCell {
                        cover: [255; 3],
                        ..Default::default()
                    }
                }
            }),
            coarse: surface,
            projection: [[u16::MAX; EDGE]; 3],
        }
    }
}

fn block(data: &[u8], size: [usize; 3], origin: [usize; 3]) -> Block {
    let len = std::array::from_fn::<_, 3, _>(|a| EDGE.min(size[a] - origin[a]));
    let source = |y, z| origin[0] + size[0] * (origin[1] + y + size[1] * (origin[2] + z));
    if len == [EDGE; 3] {
        let material = data[source(0, 0)];
        let row = [material; EDGE];
        let uniform = (0..EDGE).all(|z| {
            (0..EDGE).all(|y| {
                let start = source(y, z);
                data[start..start + EDGE] == row
            })
        });
        if uniform {
            return Block::uniform(material);
        }
    }
    let mut vox = [0u8; EDGE * EDGE * EDGE];
    // One word per X row, with a zero halo on Y and Z for the surface test.
    let mut rows = [[0u16; EDGE + 2]; EDGE + 2];
    let mut out = Block::empty();
    let mut any = false;
    for z in 0..len[2] {
        for y in 0..len[1] {
            let src = source(y, z);
            let dst = EDGE * (y + EDGE * z);
            let row = &mut vox[dst..dst + EDGE];
            row[..len[0]].copy_from_slice(&data[src..src + len[0]]);
            let bits = row
                .iter()
                .enumerate()
                .fold(0u16, |bits, (x, &m)| bits | (u16::from(m != 0) << x));
            rows[z + 1][y + 1] = bits;
            if bits != 0 {
                any = true;
                out.projection[0][z] |= 1 << y;
                out.projection[1][z] |= bits;
                out.projection[2][y] |= bits;
            }
        }
    }
    if !any {
        return out;
    }

    let mut block_hist = [0f32; 256];
    for cz in 0..4 {
        for cy in 0..4 {
            // Occupied lines through each of this strip's four cells.
            let mut along_x = [0u32; 4];
            let mut along_y = [0u16; 4];
            let mut along_z = [0u16; 4];
            let mut hist = [[0f32; 256]; 4];
            let mut first = [0u8; 4];
            let mut mixed = [false; 4];
            for dz in 0..4 {
                let z = cz * 4 + dz;
                for dy in 0..4 {
                    let y = cy * 4 + dy;
                    let bits = rows[z + 1][y + 1];
                    if bits == 0 {
                        continue;
                    }
                    along_y[dz] |= bits;
                    along_z[dy] |= bits;
                    for (cx, count) in along_x.iter_mut().enumerate() {
                        *count += u32::from((bits >> (cx * 4)) & 15 != 0);
                    }
                    // Exactly the voxels with an open face inside this block.
                    let interior = (bits << 1)
                        & (bits >> 1)
                        & rows[z][y + 1]
                        & rows[z + 2][y + 1]
                        & rows[z + 1][y]
                        & rows[z + 1][y + 2];
                    let mut surface = bits & !interior;
                    while surface != 0 {
                        let x = surface.trailing_zeros() as usize;
                        surface &= surface - 1;
                        let m = vox[x + EDGE * (y + EDGE * z)];
                        let cx = x / 4;
                        mixed[cx] |= first[cx] != 0 && first[cx] != m;
                        first[cx] = m;
                        hist[cx][usize::from(m)] += 1.;
                        block_hist[usize::from(m)] += 1.;
                    }
                }
            }
            for cx in 0..4 {
                if along_x[cx] == 0 {
                    continue;
                }
                let count = |rows: [u16; 4]| {
                    rows.iter()
                        .map(|r| ((r >> (cx * 4)) & 15).count_ones())
                        .sum()
                };
                let (mats, share) = if mixed[cx] {
                    shares(&hist[cx])
                } else {
                    (
                        [first[cx], 0, 0],
                        [if first[cx] == 0 { 0 } else { 255 }, 0, 0],
                    )
                };
                out.fine[cx + 4 * (cy + 4 * cz)] = LodCell {
                    cover: [along_x[cx], count(along_y), count(along_z)]
                        .map(|n| (n as f32 / 16. * 255.).round() as u8),
                    mats,
                    share,
                };
            }
        }
    }
    let (mats, share) = shares(&block_hist);
    out.coarse = LodCell {
        cover: out.projection.each_ref().map(|lines| {
            let count: u32 = lines.iter().map(|r| r.count_ones()).sum();
            ((count as f32 / 256. * 255.).round() as u8).max(1)
        }),
        mats,
        share,
    };
    out
}

pub(super) fn build(model: &dyn Prefab, edge: i64, parallel: bool) -> Option<ModelLod> {
    if edge != EDGE as i64 || ASLANT_WEIGHT != 0. {
        return None;
    }
    let data = model.dense_voxels()?;
    let grid = model.voxel_grid()?;
    let size = grid.size.map(|s| s as usize);
    let dims = model.dims().map(|n| n as usize);
    if grid.block != edge
        || size.contains(&0)
        || dims != size.map(|v| v.div_ceil(EDGE))
        || size.into_iter().try_fold(1usize, usize::checked_mul) != Some(data.len())
    {
        return None;
    }
    let [nx, ny, nz] = dims;
    let total = nx * ny * nz;
    let make = |i| {
        block(
            data,
            size,
            [i % nx, i / nx % ny, i / (nx * ny)].map(|v| v * EDGE),
        )
    };
    let mut fine = vec![LodCell::default(); total * 64];
    let mut coarse = Vec::with_capacity(total);
    let mut solid = Vec::with_capacity(total);
    let mut above = Vec::with_capacity(total * 4);
    let mut seen = [
        vec![0u16; ny * nz * EDGE],
        vec![0u16; nx * nz * EDGE],
        vec![0u16; nx * ny * EDGE],
    ];
    // Bound intermediate storage independently of model size. Each block's
    // reduced cells and projection masks are copied into the final pyramid.
    const BATCH: usize = 256;
    for start in (0..total).step_by(BATCH) {
        let range = start..(start + BATCH).min(total);
        let blocks: Vec<_> = if parallel && data.len() >= 256 * 1024 {
            range.into_par_iter().map(make).collect()
        } else {
            range.map(make).collect()
        };
        for (i, b) in (start..).zip(blocks) {
            let (bx, by, bz) = (i % nx, i / nx % ny, i / (nx * ny));
            let occupied = b.coarse.cover[0] != 0;
            coarse.push(b.coarse);
            solid.push(occupied);
            for four in b.projection[1].chunks_exact(4) {
                above.push(
                    u64::from(four[0])
                        | u64::from(four[1]) << 16
                        | u64::from(four[2]) << 32
                        | u64::from(four[3]) << 48,
                );
            }
            if !occupied {
                continue;
            }
            for (axis, offset) in [by + ny * bz, bx + nx * bz, bx + nx * by]
                .into_iter()
                .enumerate()
            {
                for (dst, bits) in seen[axis][offset * EDGE..][..EDGE]
                    .iter_mut()
                    .zip(b.projection[axis])
                {
                    *dst |= bits;
                }
            }
            for z in 0..4 {
                for y in 0..4 {
                    let dst = bx * 4 + nx * 4 * (by * 4 + y + ny * 4 * (bz * 4 + z));
                    let src = 4 * (y + 4 * z);
                    fine[dst..dst + 4].copy_from_slice(&b.fine[src..src + 4]);
                }
            }
        }
    }
    let outline = seen.map(|lines| {
        lines
            .iter()
            .map(|line| u64::from(line.count_ones()))
            .sum::<u64>() as f64
    });
    let aslant = Aslant {
        met: 0,
        cells: vec![Vec::new(), Vec::new()],
    };
    Some(ModelLod::from_levels(
        dims.map(|n| n as i64),
        EDGE as i64,
        &[4, 16],
        vec![fine, coarse],
        solid,
        &above,
        outline,
        &aslant,
    ))
}
