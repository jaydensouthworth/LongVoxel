//! Bake a second, cheaper surface for moving rigid voxel pieces.
//! Map the entire boundary chain to a coarser lattice per joint,
//! cancelling opposite faces. Splitting after the mapping closes the
//! T-junctions from greedy meshing. Keep each lattice corner at the
//! least-squares fit of its *original* supporting planes.
//!
//! Unlike sampling a coarser volume at cell centres, this preserves
//! long subcell-width attachments. Each joint gets at least one cell
//! across its own occupied bounds, regardless of its neighbours.
use super::*;

#[derive(Default, Clone, Copy)]
struct Corner {
    normal: Vec3,
    moment: Vec3,
    weight: Vec3,
}
impl Corner {
    fn vertex(self, grid: Vec3, axis: usize, sign: f32) -> (Vec3, Vec3) {
        let total = self.weight.element_sum();
        // For axis-aligned source faces the normal equations are diagonal.
        // Pull towards the lattice in poorly constrained directions and
        // keep distinct rows ordered even at paper-thin folds.
        let regular = Vec3::splat(total * 0.13 + 1e-12);
        let fit = (self.moment + regular * grid) / (self.weight + regular);
        let point = fit.clamp(grid - Vec3::splat(0.41), grid + Vec3::splat(0.41));
        let face = Vec3::AXES[axis] * sign;
        let average = self.normal.normalize_or(face);
        let normal = if average.dot(face) < -0.15 {
            face
        } else {
            average.lerp(face, 0.28).normalize_or(face)
        };
        (point, normal)
    }
}

#[derive(Default, Clone, Copy)]
struct Tile {
    count: i32,
    area: f32,
    face: u32,
}

// A closed boundary alone is insufficient. Both sides of a thin sheet
// can land on the same plane and cancel, leaving only its thickest area.
// Check all three projected surface areas as well as the occupied span.
fn projected(vertices: &[Vertex]) -> Vec3 {
    let mut area = Vec3::ZERO;
    for q in vertices.chunks_exact(4) {
        let p = |i: usize| Vec3::from(q[i].position);
        area += ((p(2) - p(0)).cross(p(3) - p(1))).abs();
    }
    area
}
fn size(vertices: &[Vertex]) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = -lo;
    for p in vertices {
        let pos = Vec3::from(p.position);
        lo = lo.min(pos);
        hi = hi.max(pos);
    }
    (lo, hi - lo)
}

fn reduce(source: &[Vertex], pitch: f32, output: &mut Vec<Vertex>) {
    let start = output.len();
    let (lo, span) = size(source);
    let divisions = (span / pitch).round().clamp(Vec3::ONE, Vec3::splat(96.));
    if source.len() > 48 && span.min_element() > 0. {
        let area = projected(source);
        // Orthographic projected surface area counts overlapping layers.
        // Allow more simplification on the minor axes (edge-on).
        let fraction = area / area.max_element();
        let minimum = area * (0.32 + 0.40 * fraction);
        let extent = (span - pitch * 0.42).max(span * 0.66);
        // Refining the collapsed dimension of a sheet can recover its
        // sides without spending more vertices on either broad axis.
        let fits = |mesh: &[Vertex]| {
            if mesh.is_empty() || mesh.len() >= source.len() {
                return false;
            }
            let current = projected(mesh);
            current.cmpge(minimum).all()
                && current.cmple(area * 1.44).all()
                && size(mesh).1.cmpge(extent).all()
        };
        lattice(source, lo, span, divisions, output);
        if fits(&output[start..]) {
            return;
        }
        output.truncate(start);
        let cell = source
            .chunks_exact(4)
            .map(|q| {
                let p = Vec3::from(q[0].position);
                let edge = |i: usize| (Vec3::from(q[i].position) - p).abs().max_element();
                edge(1).min(edge(3))
            })
            .fold(pitch, f32::min);
        let refined = (span / cell).round().min(Vec3::splat(96.));
        let mut candidate = Vec::new();
        for spacing in [divisions + 1., divisions + 2., divisions + 4., refined] {
            let mut consider = |trial: Vec3| {
                if trial == divisions {
                    return;
                }
                candidate.clear();
                lattice(source, lo, span, trial, &mut candidate);
                if (output.len() == start || candidate.len() < output.len() - start)
                    && fits(&candidate)
                {
                    output.truncate(start);
                    output.extend_from_slice(&candidate);
                }
            };
            let denser = spacing.min(refined);
            for axis in 0..3 {
                let mut trial = divisions;
                trial[axis] = denser[axis];
                consider(trial);
            }
            // Several thin directions, e.g. a loop of leather.
            if denser != refined {
                consider(denser);
            }
        }
        if output.len() > start {
            return;
        }
    }
    output.extend_from_slice(source);
}

fn lattice(source: &[Vertex], lo: Vec3, size: Vec3, divisions: Vec3, output: &mut Vec<Vertex>) {
    let cell = size / divisions;
    let [nx, ny, nz] = divisions.to_array().map(|v| v as usize + 1);
    let n = nx * ny * nz;
    if n > 131072 {
        return;
    }
    let strides = [1, nx, nx * ny];
    let mut corners = vec![Corner::default(); n];
    let mut faces = vec![[Tile::default(); 3]; n];
    for quad in source.chunks_exact(4) {
        let code = quad[0].face;
        let a = ((code >> 9) & 3) as usize;
        let sign = if code & 256 == 0 { -1 } else { 1 };
        let (u, v) = ((a + 1) % 3, (a + 2) % 3);
        let p = (Vec3::from(quad[0].position) - lo) / cell;
        let q = (Vec3::from(quad[2].position) - lo) / cell;
        let low = p.min(q).clamp(Vec3::ZERO, divisions);
        let high = p.max(q).clamp(Vec3::ZERO, divisions);
        let d = low.round().to_array().map(|x| x as usize);
        let e = high.round().to_array().map(|x| x as usize);
        let area = cell[u] * cell[v];
        for j in d[v]..=e[v] {
            for i in d[u]..=e[u] {
                let k = d[a] * strides[a] + i * strides[u] + j * strides[v];
                let covered = |axis: usize, x: usize, offset: f32| {
                    let x = x as f32 - offset;
                    (high[axis].min(x + 1.) - low[axis].max(x)).max(0.)
                };
                // Integrate each patch that meets this vertex's Voronoi
                // cell, including patches that collapsed to an edge.
                let w = area * covered(u, i, 0.5) * covered(v, j, 0.5);
                let c = &mut corners[k];
                c.normal[a] += w * sign as f32;
                c.moment[a] += p[a] * w;
                c.weight[a] += w;
                if i < e[u] && j < e[v] {
                    let f = &mut faces[k][a];
                    f.count += sign;
                    let coverage = area * covered(u, i, 0.) * covered(v, j, 0.);
                    if coverage > f.area {
                        f.area = coverage;
                        f.face = code;
                    }
                }
            }
        }
    }
    for (k, tile) in faces.iter().enumerate() {
        for (a, f) in tile.iter().enumerate() {
            if f.count == 0 {
                continue;
            }
            let mut du = strides[(a + 1) % 3];
            let mut dv = strides[(a + 2) % 3];
            if f.count < 0 {
                std::mem::swap(&mut du, &mut dv);
            }
            for slot in [k, k + du, k + du + dv, k + dv] {
                let grid = Vec3::new(
                    (slot % nx) as f32,
                    (slot / nx % ny) as f32,
                    (slot / (nx * ny)) as f32,
                );
                let (p, n) = corners[slot].vertex(grid, a, f.count.signum() as f32);
                output.push(Vertex {
                    position: (lo + p * cell).to_array(),
                    face: fine::orient(f.face, n),
                });
            }
        }
    }
}

impl Model {
    /// Configure the span that should still show individual joints at
    /// the mesh-to-image transition. This is independent of the swept
    /// bounds used for frustum and occlusion tests. Useful for figures
    /// with a narrow object that can sweep far out to either side.
    pub fn detail_span(&mut self, metres: f32) -> Result<()> {
        ensure!(metres.is_finite() && metres > 0., "invalid detail span");
        self.span = metres;
        Ok(())
    }

    /// Delay the start of the switch to directional images until even
    /// `metres` of pose error would move a point by less than a pixel.
    /// Use this for live transforms with no representative image.
    /// A larger previously requested detail span is respected.
    pub fn limit_view_error(&mut self, metres: f32) -> Result<()> {
        ensure!(metres.is_finite() && metres > 0., "invalid view error");
        let required = metres * super::detail_px() * super::TIER_BAND[1];
        self.detail_span(self.span.max(required))
    }

    /// Build an intermediate surface for a rigid, multi-part model.
    /// `pitch` sets the desired cluster spacing in metres. Choose
    /// `error_m` as for [Model::refine]. The original is retained
    /// for close views and all directional depth images.
    pub fn reduce_parts(&mut self, pitch: f32, error_m: f32) -> Result<()> {
        ensure!(
            pitch.is_finite() && pitch > 0. && error_m.is_finite() && error_m > 0.,
            "invalid part spacing"
        );
        ensure!(
            self.sections.is_empty() && self.fine.is_none(),
            "reduce an unrefined voxel model"
        );
        let mut mesh = Vec::new();
        // The atlas omits retained joints. Keep their original quads
        // at the front, even when reducing the rest of the mesh.
        let mut kept = [false; MAX_PARTS];
        let part = |v: Vertex| ((v.face >> 16) & 255) as usize;
        for tri in self.indices[..self.retained as usize].chunks_exact(3) {
            kept[part(self.vertices[tri[0] as usize])] = true;
        }
        if self.retained != 0 {
            mesh.extend(self.vertices.iter().copied().filter(|&v| kept[part(v)]));
            debug_assert_eq!(mesh.len() / 4 * 6, self.retained as usize);
        }
        for joint in self.vertices.chunk_by(|a, b| part(*a) == part(*b)) {
            if !kept[part(joint[0])] {
                reduce(joint, pitch, &mut mesh);
            }
        }
        if mesh.len() >= self.vertices.len() {
            return Ok(());
        }
        let mut indices = Vec::with_capacity(self.indices.len() + mesh.len() / 4 * 6);
        for i in (0..mesh.len() as u32).step_by(4) {
            indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
        }
        self.fine = Some(fine::Level {
            start: indices.len() as u32,
            error_m,
            radius: self.radius,
        });
        let base = mesh.len() as u32;
        indices.extend(self.indices.iter().map(|i| base + i));
        mesh.append(&mut self.vertices);
        self.vertices = mesh;
        self.indices = indices;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn simplified(
        dims: [u32; 3],
        filled: impl Fn(i32, i32, i32) -> bool,
    ) -> (Vec<Vertex>, Vec<Vertex>) {
        let mut grid = Vec::new();
        for z in 0..dims[2] as i32 {
            for y in 0..dims[1] as i32 {
                for x in 0..dims[0] as i32 {
                    grid.push(if filled(x, y, z) {
                        1 + ((x + 3 * y + 7 * z) % 5) as u8
                    } else {
                        0
                    });
                }
            }
        }
        let mut original = Vec::new();
        surface::extract(
            4,
            Part {
                dims,
                cells: &grid,
                voxel_size_m: 0.02,
            },
            &mut original,
            &mut vec![],
        )
        .unwrap();
        let mut reduced = Vec::new();
        reduce(&original, 0.10, &mut reduced);
        (original, reduced)
    }

    #[test]
    fn thin_panel_survives_when_the_central_support_is_thicker() {
        let (source, base) = simplified([11, 24, 24], |x, y, z| {
            let r = (2 * y - 23).pow(2) + (2 * z - 23).pow(2);
            x == 6 && r < 560 || r < 20
        });
        assert!(base.len() * 2 < source.len());
        assert!(projected(&base).x > projected(&source).x * 0.88);
        assert!(size(&base).1.cmpge(size(&source).1 * 0.90).all());
        assert!(base.iter().all(|v| (v.face >> 16) & 255 == 4));
    }

    #[test]
    fn a_long_thin_stem_is_kept_with_its_wide_head() {
        let (source, base) = simplified([11, 105, 2], |x, y, _| (4..6).contains(&x) || y > 98);
        assert!(size(&base).1.y > 2.);
        assert!(projected(&base).z > projected(&source).z * 0.82);
    }

    #[test]
    fn reduction_keeps_the_atlas_and_the_closed_boundary() -> Result<()> {
        let mut grid = vec![0; 24 * 8 * 8];
        for z in 0..8 {
            for y in 0..8 {
                for x in 0..24 {
                    if ((y as f32 - 3.5).powi(2) + (z as f32 - 3.5).powi(2)) < 15. || x == 7 {
                        grid[x + 24 * y + 192 * z] = 1 + (x % 3) as u8;
                    }
                }
            }
        }
        let parts = [Part {
            dims: [24, 8, 8],
            cells: &grid,
            voxel_size_m: 0.01,
        }];
        let poses = [Pose {
            rotation: Quat::IDENTITY,
            translation: Vec3::ZERO,
        }; SAMPLES];
        let mut model = Model::bake_parts(&parts, &poses)?;
        let original = model.base_triangles();
        let atlas = model.atlas.clone();
        assert!(model.reduce_parts(0., 0.01).is_err());
        model.reduce_parts(0.047, 0.01)?;
        assert_eq!(model.triangle_count(), original);
        assert_eq!(model.atlas, atlas);
        assert!(model.base_triangles() * 2 < original);
        let mut edges = BTreeMap::new();
        for tri in model.indices[..model.fine_start() as usize].chunks_exact(3) {
            for i in 0..3 {
                let key = |idx: u32| model.vertices[idx as usize].position.map(f32::to_bits);
                let a = key(tri[i]);
                let b = key(tri[(i + 1) % 3]);
                assert_ne!(a, b);
                *edges.entry((a.min(b), a.max(b))).or_insert(0i32) += if a < b { 1 } else { -1 };
            }
        }
        assert!(edges.values().all(|n| *n == 0));
        Ok(())
    }
}
