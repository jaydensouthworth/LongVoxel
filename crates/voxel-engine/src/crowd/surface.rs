//! Merge coplanar exposed faces of one material into rectangles.
//! Each vertex keeps the joint index. All instances share these buffers.
use super::{Part, Vertex};
use anyhow::{ensure, Result};
use glam::Vec3;

// Count the filled quadrants just outside this face, and give more
// distant occluders less weight. Adjacent rectangles meet at vertices
// with identical values even when they have different materials.
// All samples are in the same rigid part, so this follows every pose.
fn occlusion(
    p: [usize; 3],
    a: usize,
    positive: bool,
    dims: [usize; 3],
    stride: [usize; 3],
    cells: &[u8],
) -> u32 {
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    let mut value = 0;
    for (layer, weight) in [(0, 7), (1, 2), (2, 1)] {
        let z = if positive {
            p[a] + layer
        } else {
            p[a].wrapping_sub(layer + 1)
        };
        if z >= dims[a] {
            break;
        }
        for x in [p[u].wrapping_sub(layer + 1), p[u] + layer] {
            if x >= dims[u] {
                continue;
            }
            for y in [p[v].wrapping_sub(layer + 1), p[v] + layer] {
                if y >= dims[v] {
                    continue;
                }
                let index = stride[a] * z + stride[u] * x + stride[v] * y;
                value += u32::from(cells[index] != 0) * weight;
            }
        }
    }
    value.min(31)
}

pub(super) fn extract(
    part: u32,
    piece: Part<'_>,
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) -> Result<()> {
    extract_split(part, piece, [&[]; 3], vertices, indices)
}

// Break planes make sure a change of slope in a shaped grid is
// represented on both sides of a greedy edge.
pub(super) fn extract_split(
    part: u32,
    piece: Part<'_>,
    breaks: [&[u32]; 3],
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) -> Result<()> {
    let Part {
        dims,
        cells,
        voxel_size_m,
    } = piece;
    ensure!(
        voxel_size_m.is_finite() && voxel_size_m > 0.,
        "invalid crowd voxel size"
    );
    let dim = dims.map(|d| d as usize);
    let volume = dim.iter().try_fold(1usize, |n, &size| n.checked_mul(size));
    ensure!(
        !dim.contains(&0) && volume == Some(cells.len()),
        "invalid crowd piece grid"
    );
    let stride = [1, dim[0], dim[0] * dim[1]];
    let mut mask = Vec::new();
    for a in 0..3 {
        let (u, v) = ((a + 1) % 3, (a + 2) % 3);
        let (width, height) = (dim[u], dim[v]);
        mask.resize(width * height, 0u16);
        for plane in 0..=dim[a] {
            for row in 0..height {
                let mut at = row * stride[v];
                for cell in &mut mask[row * width..(row + 1) * width] {
                    let left = if plane > 0 {
                        cells[at + (plane - 1) * stride[a]]
                    } else {
                        0
                    };
                    let right = if plane < dim[a] {
                        cells[at + plane * stride[a]]
                    } else {
                        0
                    };
                    *cell = match (left, right) {
                        (0, r) => u16::from(r),
                        (l, 0) => u16::from(l) | 256,
                        _ => 0,
                    };
                    at += stride[u];
                }
            }
            for y in 0..height {
                let mut x = 0;
                while x < width {
                    let start = y * width + x;
                    let face = mask[start];
                    if face == 0 {
                        x += 1;
                        continue;
                    }
                    let mut w = 1;
                    while x + w < width
                        && mask[start + w] == face
                        && !breaks[u].contains(&((x + w) as u32))
                    {
                        w += 1;
                    }
                    let mut h = 1;
                    while y + h < height && !breaks[v].contains(&((y + h) as u32)) {
                        let s = start + h * width;
                        if mask[s..s + w].iter().any(|&k| k != face) {
                            break;
                        }
                        h += 1;
                    }
                    ensure!(
                        vertices.len() < 4 * 65_536,
                        "crowd model exceeds 65,536 surface rectangles"
                    );
                    for line in 0..h {
                        let s = start + line * width;
                        mask[s..s + w].fill(0);
                    }
                    let mut corner = Vec3::ZERO;
                    corner[a] = plane as f32;
                    corner[u] = x as f32;
                    corner[v] = y as f32;
                    let mut du = Vec3::ZERO;
                    let mut dv = Vec3::ZERO;
                    du[u] = w as f32;
                    dv[v] = h as f32;
                    if face & 256 == 0 {
                        std::mem::swap(&mut du, &mut dv);
                    }
                    let base = vertices.len() as u32;
                    for point in [corner, corner + du, corner + du + dv, corner + dv] {
                        let p = point.to_array().map(|v| v as usize);
                        let shade = occlusion(p, a, face & 256 != 0, dim, stride, cells);
                        vertices.push(Vertex {
                            position: (point * voxel_size_m).to_array(),
                            face: u32::from(face) | (a as u32) << 9 | shade << 11 | part << 16,
                        });
                    }
                    indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
                    x += w;
                }
            }
        }
    }
    Ok(())
}

// Estimate the surface direction across up to two cells about the
// vertex. Store only its two tangent components. The original face
// supplies the third component's sign. Codes zero and zero give a flat
// quad exactly. This doesn't round the actual voxel silhouette.
//
// The codes are sevenths, so a face can be given a direction that
// lies in its own plane. In eighths the most was 61 degrees: the
// tread of each step up a flaring skirt still looked a quarter of the
// way to the sky, and in sunlight every one of them was a white fleck
// on the cloth.
pub(super) fn sculpt(piece: Part<'_>, vertices: &mut [Vertex], amount: f32) {
    let [w, h, d] = piece.dims.map(|x| x as i32);
    let weights = [0.31, 1., 1., 0.31];
    for v in vertices {
        let p = (Vec3::from(v.position) / piece.voxel_size_m)
            .round()
            .as_ivec3();
        let mut gradient = Vec3::ZERO;
        let mut solid = 0.;
        for k in -2..=1 {
            let z = p.z + k;
            if z < 0 || z >= d {
                continue;
            }
            for j in -2..=1 {
                let y = p.y + j;
                if y < 0 || y >= h {
                    continue;
                }
                let weight = weights[(k + 2) as usize] * weights[(j + 2) as usize];
                for i in -2..=1 {
                    let x = p.x + i;
                    if x < 0 || x >= w {
                        continue;
                    }
                    if piece.cells[(x + (y + z * h) * w) as usize] != 0 {
                        let delta = Vec3::new(i as f32 + 0.5, j as f32 + 0.5, k as f32 + 0.5);
                        let w = weight * weights[(i + 2) as usize];
                        gradient -= delta * w;
                        solid += w;
                    }
                }
            }
        }
        // A staircase approximating a convex curve has recesses
        // along every tread. Counting them on the face planes gives
        // dark parallel stripes. In the rounded limit only count the
        // local volume in excess of a flat half-space. This estimate
        // is identical for all faces meeting at the vertex.
        let half = 0.5 * (2_f32 + 2. * weights[0]).powi(3);
        // A 45-degree digital plane also has an extra half row of
        // occupied cells along its inner edge, e.g. x + y == -1.
        let extra = (1. + weights[0] * weights[0]) / (2. * (1. + weights[0]).powi(2));
        let recess = ((solid / half - 1. - extra) / (1. - extra)).clamp(0., 1.) * 31.;
        let old = ((v.face >> 11) & 31) as f32;
        let shade = (old + amount * (recess - old)).round() as u32;
        v.face = (v.face & !(31 << 11)) | (shade << 11);

        let a = ((v.face >> 9) & 3) as usize;
        let mut n = Vec3::ZERO;
        n[a] = if v.face & 256 != 0 { 1. } else { -1. };
        // (Tried and taken out on 16 December 2026: the plane through
        // the cells about a vertex, for cloth one or two cells thick
        // whose steps this leaves as steps, and flat faces for
        // figures near enough to show them. Both went in with two
        // other changes and the figures came out with marks nobody
        // could put a cause to. The flecks on gowns are still there.)
        if gradient.dot(n) <= 0.01 {
            continue;
        }
        let towards = gradient.normalize();
        let blended = n.lerp(towards, amount).normalize();
        let component =
            |k: usize| ((7. * blended[(a + k) % 3]).round() as i32).clamp(-7, 7) as u32 & 15;
        v.face |= component(1usize) << 24 | component(2usize) << 28;
    }
}

pub(super) fn normal(face: u32) -> Vec3 {
    let a = ((face >> 9) & 3) as usize;
    let mut n = Vec3::ZERO;
    let u = ((face << 4) as i32 >> 28) as f32 / 7.;
    let v = (face as i32 >> 28) as f32 / 7.;
    n[(a + 1) % 3] = u;
    n[(a + 2) % 3] = v;
    n[a] = (1. - u * u - v * v).max(0.).sqrt() * if face & 256 != 0 { 1. } else { -1. };
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(dims: [u32; 3], cells: &[u8]) -> Part<'_> {
        Part {
            dims,
            cells,
            voxel_size_m: crate::VOXEL_SIZE_M as f32,
        }
    }

    #[test]
    fn box_has_six_faces_with_correct_winding() -> Result<()> {
        let (mut vertices, mut indices) = (vec![], vec![]);
        extract(31, grid([3, 7, 4], &[9; 84]), &mut vertices, &mut indices)?;
        assert_eq!((vertices.len(), indices.len()), (24, 36));
        for face in vertices.chunks_exact(4) {
            let id = face[0].face;
            assert_eq!(id >> 16, 31);
            assert_eq!(id & 255, 9);
            assert!(face.iter().all(|v| (v.face >> 11) & 31 == 0));
            let p = |i: usize| Vec3::from(face[i].position);
            let n = (p(1) - p(0)).cross(p(2) - p(0)).normalize();
            let axis = ((id >> 9) & 3) as usize;
            assert!((n[axis] - if id & 256 == 0 { -1. } else { 1. }).abs() < 1e-5);
        }
        Ok(())
    }

    #[test]
    fn recess_faces_are_darker_at_the_shared_edge() -> Result<()> {
        // L in the XY plane. The top of the lower ledge meets a step.
        for row in [[1, 1, 1, 0], [1, 0, 1, 1]] {
            let mut vertices = Vec::new();
            extract(17, grid([2, 2, 1], &row), &mut vertices, &mut vec![])?;
            let upward = row[1] != 0;
            let ledge = vertices
                .iter()
                .filter(|v| {
                    v.position[1] == crate::VOXEL_SIZE_M as f32
                        && (v.face >> 9) & 3 == 1
                        && (v.face & 256 != 0) == upward
                })
                .collect::<Vec<_>>();
            assert_eq!(ledge.len(), 4);
            for v in ledge {
                let shadow = (v.face >> 11) & 31;
                assert_eq!(v.face >> 16, 17);
                assert_eq!(shadow > 0, v.position[0] == crate::VOXEL_SIZE_M as f32);
            }
        }
        Ok(())
    }

    #[test]
    fn sculpted_diagonal_loses_stripes_but_keeps_the_corner() -> Result<()> {
        for diagonal in [false, true] {
            let cells: Vec<u8> = (0..64)
                .map(|i| {
                    let (x, y) = (i % 4, (i / 4) % 4);
                    let pigment = if i / 16 < 2 { 1 } else { 2 };
                    pigment
                        * if diagonal {
                            u8::from(x + y <= 3)
                        } else {
                            u8::from(x < 2 || y < 2)
                        }
                })
                .collect();
            let part = grid([4; 3], &cells);
            let mut v = Vec::new();
            extract(1, part, &mut v, &mut vec![])?;
            // A material seam supplies vertices halfway along this edge.
            let point = [2. * part.voxel_size_m; 3];
            v.retain(|a| a.position == point && (a.face >> 9) & 3 != 2);
            assert!(v.len() >= 2);
            sculpt(part, &mut v, 1.);
            for a in v {
                let ao = (a.face >> 11) & 31;
                assert_eq!(ao == 0, diagonal, "{ao}");
            }
        }
        Ok(())
    }

    #[test]
    fn every_exposed_voxel_face_contributes_once_even_across_holes() -> Result<()> {
        let input = [1, 2, 1, 3, 0, 2, 0, 3, 0, 0, 0, 2, 1, 1, 1, 0, 2, 2];
        let mut sum = [0; 4];
        for (i, &mat) in input.iter().enumerate() {
            if mat == 0 {
                continue;
            }
            for (stride, d) in [(1, 3), (3, 3), (9, 2)] {
                let coord = (i / stride) % d;
                if coord == 0 || input[i - stride] == 0 {
                    sum[mat as usize] += 1;
                }
                if coord + 1 == d || input[i + stride] == 0 {
                    sum[mat as usize] += 1;
                }
            }
        }
        let mut faces = Vec::new();
        extract(0, grid([3, 3, 2], &input), &mut faces, &mut vec![])?;
        for f in faces.chunks_exact(4) {
            let edge = |i: usize| {
                (Vec3::from(f[i].position) - Vec3::from(f[0].position)).length()
                    / crate::VOXEL_SIZE_M as f32
            };
            sum[(f[0].face & 255) as usize] -= (edge(1) * edge(3)).round() as i32;
        }
        assert_eq!(sum, [0; 4]);
        assert!(extract(0, grid([u32::MAX; 3], &input), &mut vec![], &mut vec![]).is_err());
        Ok(())
    }
}
