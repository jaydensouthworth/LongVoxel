//! Conservative triangle / unit-box intersection and exterior-connected fill.
use super::Triangle;
use anyhow::{ensure, Context, Result};
use glam::DVec3;
use std::collections::VecDeque;
use voxel_engine::place::VoxelModel;

fn span(lo: f64, hi: f64, cells: usize, eps: f64) -> std::ops::RangeInclusive<usize> {
    // Closed bounds include both cells touched by a face on an internal grid line.
    ((lo - eps).ceil() - 1.).max(0.) as usize..=((hi + eps).floor() as usize).min(cells - 1)
}

fn surface(points: [DVec3; 3], material: u8, dims: [usize; 3], eps: f64, voxels: &mut [u8]) {
    let [p, q, r] = points;
    let edges = [q - p, r - q, p - r];
    let normal = edges[0].cross(r - p);
    let w = normal.abs().max_position();
    let (u, v) = ((w + 1) % 3, (w + 2) % 3);
    let lo = p.min(q).min(r);
    let hi = p.max(q).max(r);
    // The box axes are covered by the clipped loop ranges. The remaining
    // separating axes are the triangle normal and each edge × box axis.
    let mut tests = Vec::with_capacity(10);
    let edge_axes = edges
        .into_iter()
        .flat_map(|e| DVec3::AXES.map(move |a| e.cross(a)));
    for axis in std::iter::once(normal).chain(edge_axes) {
        if axis == DVec3::ZERO {
            continue;
        }
        let a = axis.dot(q - p);
        let b = axis.dot(r - p);
        let half = (0.5 + eps) * axis.abs().element_sum();
        tests.push((axis, 0f64.min(a).min(b) - half, 0f64.max(a).max(b) + half));
    }
    let half_slope = (normal[u].abs() + normal[v].abs()) / (2. * normal[w].abs());
    for j in span(lo[v], hi[v], dims[v], eps) {
        for i in span(lo[u], hi[u], dims[u], eps) {
            let h = p[w]
                - ((i as f64 + 0.5 - p[u]) * normal[u] + (j as f64 + 0.5 - p[v]) * normal[v])
                    / normal[w];
            let bottom = lo[w].max(h - half_slope);
            let top = hi[w].min(h + half_slope);
            if bottom > top + eps {
                continue;
            }
            for k in span(bottom, top, dims[w], eps) {
                let mut cell = [0; 3];
                cell[u] = i;
                cell[v] = j;
                cell[w] = k;
                let centre = DVec3::from_array(cell.map(|n| n as f64 + 0.5)) - p;
                if tests.iter().all(|(axis, min, max)| {
                    let t = axis.dot(centre);
                    *min <= t && t <= *max
                }) {
                    let [x, y, z] = cell;
                    voxels[x + dims[0] * (y + dims[1] * z)] = material;
                }
            }
        }
    }
}

fn fill_enclosed(dims: [usize; 3], voxels: &mut [u8], mat: u8) {
    let mut outside = vec![0u64; voxels.len().div_ceil(64)];
    let mut queue = VecDeque::new();
    let enqueue = |at: usize, queue: &mut VecDeque<usize>, outside: &mut [u64]| {
        let mask = 1u64 << (at % 64);
        if voxels[at] == 0 && outside[at / 64] & mask == 0 {
            outside[at / 64] |= mask;
            queue.push_back(at);
        }
    };
    let [nx, ny, _] = dims;
    let nxy = nx * ny;
    for axis in 0..3 {
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut p = [0; 3];
        for i in 0..dims[a] {
            p[a] = i;
            for j in 0..dims[b] {
                p[b] = j;
                for k in [0, dims[axis] - 1] {
                    p[axis] = k;
                    enqueue(p[0] + nx * (p[1] + ny * p[2]), &mut queue, &mut outside);
                }
            }
        }
    }
    while let Some(at) = queue.pop_front() {
        let p = [at % nx, at / nx % ny, at / nxy];
        for (axis, stride) in [1, nx, nxy].into_iter().enumerate() {
            if p[axis] > 0 {
                enqueue(at - stride, &mut queue, &mut outside);
            }
            if p[axis] + 1 < dims[axis] {
                enqueue(at + stride, &mut queue, &mut outside);
            }
        }
    }
    for (i, v) in voxels.iter_mut().enumerate() {
        if *v == 0 && outside[i / 64] & (1u64 << (i % 64)) == 0 {
            *v = mat;
        }
    }
}

pub(super) fn voxelize(
    triangles: Vec<Triangle>,
    size: f64,
    pivot: Option<[f64; 3]>,
    fill: Option<u8>,
    block: i64,
) -> Result<VoxelModel> {
    ensure!(!triangles.is_empty(), "OBJ contains no polygon faces");
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for t in &triangles {
        for p in t.points {
            lo = lo.min(p);
            hi = hi.max(p);
        }
    }
    let extent = ((hi - lo) / size).ceil().max(DVec3::ONE);
    ensure!(
        extent.is_finite() && extent.max_element() <= u32::MAX as f64,
        "OBJ grid exceeds model dimensions"
    );
    let dims = extent.to_array().map(|d| d as usize);
    let count = dims
        .into_iter()
        .try_fold(1usize, |n, x| n.checked_mul(x))
        .context("OBJ grid size overflow")?;
    let budget = voxel_engine::world::memory_left()
        .map(|(free, _)| free)
        .unwrap_or(isize::MAX as u64);
    // Include the dense model, and the outside mask and worst-case flood queue for a solid.
    ensure!(
        (count as u128) * if fill.is_some() { 10 } else { 1 } <= u128::from(budget),
        "OBJ grid {dims:?} exceeds available memory; increase voxel_size"
    );
    let mut voxels = Vec::new();
    voxels
        .try_reserve_exact(count)
        .context("allocating OBJ voxel grid")?;
    voxels.resize(count, 0);
    let eps = 16. * f64::EPSILON * extent.max_element();
    for t in triangles {
        surface(
            t.points.map(|p| (p - lo) / size),
            t.material,
            dims,
            eps,
            &mut voxels,
        );
    }
    if let Some(mat) = fill {
        fill_enclosed(dims, &mut voxels, mat);
    }
    let model = VoxelModel::from_voxels(dims.map(|v| v as u32), block, voxels)?;
    match pivot {
        None => Ok(model),
        Some(p) => model.with_pivot(((DVec3::from_array(p) - lo) / size).to_array()),
    }
}
