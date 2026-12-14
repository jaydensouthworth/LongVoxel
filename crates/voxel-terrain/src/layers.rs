//! Variable-depth voxel columns for procedural geometry. Keep spans in
//! height order so a sample of a roof, wall, bridge or cave can be reused
//! for every block above the same four-by-four patch.
use glam::vec3;

#[derive(Clone, Copy, Debug)]
struct Span {
    lo: i32,
    hi: i32,
    mat: u8,
}

/// Reusable scratch space for querying one column of a procedural
/// generator without sampling a whole horizontal patch.
#[derive(Default)]
pub struct ColumnProbe {
    spans: Vec<Span>,
}

impl ColumnProbe {
    /// Begin an empty column, retaining the previous allocation.
    pub fn begin(&mut self) -> Pillar<'_> {
        self.spans.clear();
        Pillar {
            spans: &mut self.spans,
            start: 0,
        }
    }
}

/// Editor for one vertical line. All heights are signed voxel coordinates.
/// Air (material zero) cuts through earlier material.
pub struct Pillar<'a> {
    spans: &'a mut Vec<Span>,
    start: usize,
}
impl Pillar<'_> {
    /// Occupied half-open intervals, in increasing height order.
    pub fn runs(&self) -> impl ExactSizeIterator<Item = (i32, i32, u8)> + '_ {
        self.spans[self.start..].iter().map(|s| (s.lo, s.hi, s.mat))
    }

    #[inline]
    pub fn top(&self) -> Option<i32> {
        (self.spans.len() > self.start).then(|| self.spans.last().unwrap().hi)
    }

    /// End of the uninterrupted run containing `start`, even across
    /// changes of material. Returns `start` if the first cell is empty.
    /// In particular, an overhang cannot hide a cavity below it.
    #[inline]
    pub fn filled_to(&self, start: i32) -> i32 {
        let mut end = start;
        for span in &self.spans[self.start..] {
            if span.lo > end {
                break;
            }
            end = end.max(span.hi);
        }
        end
    }

    /// Highest exposed solid top in the inclusive range `lo..=hi`
    /// with at least `clearance` empty cells above it. Returns the first
    /// air coordinate and the supporting material. Does not count seams
    /// between two touching solids as surfaces.
    pub fn support(&self, lo: i32, hi: i32, clearance: u32) -> Option<(i32, u8)> {
        let v = &self.spans[self.start..];
        let end = v.partition_point(|s| s.hi <= hi);
        for i in (0..end).rev() {
            let s = v[i];
            if s.hi < lo {
                break;
            }
            if v.get(i + 1)
                .is_none_or(|next| next.lo > s.hi && next.lo.abs_diff(s.hi) >= clearance)
            {
                return Some((s.hi, s.mat));
            }
        }
        None
    }

    /// Paint [lo, hi), preserving everything outside. Ascending,
    /// non-overlapping writes append without scanning previous layers.
    #[inline]
    pub fn fill(&mut self, lo: i32, hi: i32, mat: u8) {
        if lo >= hi {
            return;
        }
        if self.spans.len() != self.start {
            let last = self.spans.last_mut().unwrap();
            if last.hi > lo {
                self.replace(lo, hi, mat);
                return;
            }
            if last.hi == lo && last.mat == mat {
                last.hi = hi;
                return;
            }
        }
        if mat != 0 {
            self.spans.push(Span { lo, hi, mat });
        }
    }
    fn replace(&mut self, lo: i32, hi: i32, mat: u8) {
        let a = self.start + self.spans[self.start..].partition_point(|v| v.hi <= lo);
        let b = a + self.spans[a..].partition_point(|v| v.lo < hi);
        let left = (a < b && self.spans[a].lo < lo).then(|| Span {
            hi: lo,
            ..self.spans[a]
        });
        let right = (a < b && self.spans[b - 1].hi > hi).then(|| Span {
            lo: hi,
            ..self.spans[b - 1]
        });
        let center = (mat != 0).then_some(Span { lo, hi, mat });
        let n = usize::from(left.is_some())
            + usize::from(right.is_some())
            + usize::from(center.is_some());
        let len = self.spans.len();
        if n > b - a {
            self.spans.resize(len + n - (b - a), Span { lo, hi, mat });
        }
        if n != b - a {
            self.spans.copy_within(b..len, a + n);
            self.spans.truncate(len + n - (b - a));
        }
        for (v, t) in self.spans[a..]
            .iter_mut()
            .zip([left, center, right].into_iter().flatten())
        {
            *v = t;
        }
    }
}

/// The sixteen columns of an engine sampling block. Reuse one per
/// horizontal patch and sampling resolution. Storage grows on demand.
#[derive(Clone, Default)]
pub struct Layers {
    spans: Vec<Span>,
    offsets: [usize; 17],
    low: i32,
    high: i32,
    normal: [f32; 3],
    terrain: Option<(i64, [f32; 3])>,
}
impl Layers {
    /// Visit columns in Z major, X minor order. Positions passed to the
    /// closure denote the low corner of the cell in world voxels.
    pub fn build(
        &mut self,
        x: i64,
        z: i64,
        step: i64,
        mut paint: impl FnMut(i64, i64, &mut Pillar<'_>),
    ) {
        assert!(step > 0);
        self.spans.clear();
        self.terrain = None;
        self.low = i32::MAX;
        self.high = i32::MIN;
        let mut grad = vec3(0., 20. * step as f32, 0.);
        let mut reference = None;
        for i in 0..16 {
            let u = (i % 4) as i64;
            let v = (i / 4) as i64;
            let start = self.spans.len();
            paint(
                x + u * step,
                z + v * step,
                &mut Pillar {
                    start,
                    spans: &mut self.spans,
                },
            );
            self.offsets[i + 1] = self.spans.len();
            if start != self.spans.len() {
                let lo = self.spans[start].lo;
                let hi = self.spans.last().unwrap().hi;
                self.low = self.low.min(lo);
                self.high = self.high.max(hi);
                let delta = (i64::from(hi) - i64::from(*reference.get_or_insert(hi))) as f32;
                grad.x += (1.5 - u as f32) * delta;
                grad.z += (1.5 - v as f32) * delta;
            }
        }
        self.normal = grad.normalize().to_array();
    }

    /// Paint columns as for [Self::build], and return a lower cut for
    /// rendering whole blocks of continuous terrain. The callback supplies
    /// each column's lowest exposed elevation, including adjoining cliffs
    /// or transparent material. A cavity below it lowers the cut too. Allow
    /// for changes of grade and at least two layers below the surface.
    ///
    /// Calls to [Self::sample] are unaffected. Return zero for blocks
    /// ending at or below the cut in [voxel_engine::source::VoxelSource::sample_block],
    /// and keep reporting their contents in [voxel_engine::source::VoxelSource::buried]
    /// so digging and physics still see solid ground.
    pub fn build_shell(
        &mut self,
        x: i64,
        z: i64,
        step: i64,
        base: i32,
        mut paint: impl FnMut(i64, i64, &mut Pillar<'_>) -> i32,
    ) -> i64 {
        let mut low = i32::MAX;
        let mut high = i32::MIN;
        self.build(x, z, step, |x, z, c| {
            let top = paint(x, z, c).min(c.filled_to(base));
            low = low.min(top);
            high = high.max(top);
        });
        let grade = i64::from(high) - i64::from(low);
        i64::from(low) - (step * 2).max(grade + step)
    }

    /// Paint a shell with an independent shading surface. The callback
    /// returns both the conservative cut used by [Self::build_shell] and
    /// the continuous ground elevation in voxel units, before rounding.
    /// Higher blocks retain the canopy or roof normal. Neither the
    /// shell cut nor occupancy depends on the shading information.
    pub fn build_relief(
        &mut self,
        x: i64,
        z: i64,
        step: i64,
        base: i32,
        mut paint: impl FnMut(i64, i64, &mut Pillar<'_>) -> (i32, f64),
    ) -> i64 {
        let mut highest = f64::NEG_INFINITY;
        let mut datum = 0.;
        let mut grad = vec3(0., 20. * step as f32, 0.);
        let mut i = 0;
        let cut = self.build_shell(x, z, step, base, |a, b, c| {
            let (bottom, elevation) = paint(a, b, c);
            if i == 0 {
                datum = elevation;
            }
            let delta = (elevation - datum) as f32;
            grad.x += (1.5 - (i % 4) as f32) * delta;
            grad.z += (1.5 - (i / 4) as f32) * delta;
            highest = highest.max(elevation);
            i += 1;
            bottom
        });
        if let Some(n) = grad.try_normalize() {
            // Include the first cell above the ground (fine surface
            // cover). A separate block of foliage keeps its own slope.
            let end = (highest.ceil() as i64).saturating_add(step);
            self.terrain = Some((end, n.to_array()));
        }
        cut
    }

    /// Exclusive upper bound of the ground shading interval established
    /// by [Self::build_relief]. Use this when a second surface hangs above
    /// the ground and starts a different normal at the same location.
    #[inline]
    pub fn relief_end(&self) -> Option<i64> {
        self.terrain.map(|(end, _)| end)
    }

    /// Which of 64 consecutive vertical bands contain material in any
    /// column. Band i starts at `y + i * edge`. Exclude whole bands
    /// ending at or below the display cut, as in [Self::child_mask_y].
    /// A slice of ground, a bridge and a canopy can share this summary
    /// without treating the air gaps as occupied or storing their cells.
    pub fn occupied_y(&self, y: i64, edge: i64, cut: i64) -> u64 {
        assert!(edge > 0);
        let band = |at: i64| at.saturating_sub(y).div_euclid(edge);
        let first = band(cut).max(0);
        let mut bits = 0;
        for span in &self.spans {
            let lo = band(i64::from(span.lo)).max(first);
            let hi = band(i64::from(span.hi) - 1).min(63);
            if lo <= hi {
                bits |= (u64::MAX << lo) & (u64::MAX >> (63 - hi));
            }
        }
        bits
    }

    /// Conservative Y bits of a [voxel_engine::source::VoxelSource::child_mask]
    /// for one column of four child blocks. Shift by `x + 16*z` to place
    /// these bits. `edge` is a child block's side in voxels. Use the cut
    /// from [Self::build_shell] or `i64::MIN` for filled volumes.
    pub fn child_mask_y(&self, y: i64, edge: i64, cut: i64) -> u64 {
        debug_assert!(edge > 0);
        let low = i64::from(self.low).max(cut);
        let high = i64::from(self.high);
        if y >= high || y + edge * 4 <= low || low >= high {
            return 0;
        }
        let mut mask = 0;
        for i in 0..4 {
            let bottom = y + i * edge;
            if bottom < high && bottom + edge > low {
                mask |= 1u64 << (i * 4);
            }
        }
        mask
    }

    /// Read four layers of cells. Within each vertical interval the
    /// uppermost occupied voxel wins. Fine surfaces over voids survive
    /// coarsening. Material slots with a clear bit remain unspecified.
    #[inline]
    pub fn sample(&self, y: i64, step: i64, mats: &mut [u8; 64], normal: &mut [f32; 3]) -> u64 {
        debug_assert!(step > 0);
        if y >= self.high as i64 || y + 4 * step <= self.low as i64 {
            return 0;
        }
        *normal = match self.terrain {
            Some((end, slope)) if y < end => slope,
            _ => self.normal,
        };
        let mut bits = 0;
        let shift = step.trailing_zeros();
        let index = |v: i64| {
            if step & (step - 1) == 0 {
                v >> shift
            } else {
                v / step
            }
        };
        for k in 0..16 {
            let col = &self.spans[self.offsets[k]..self.offsets[k + 1]];
            if col.is_empty() || col.last().unwrap().hi as i64 <= y {
                continue;
            }
            let first = if col.len() > 12 {
                col.partition_point(|s| s.hi as i64 <= y)
            } else {
                0
            };
            let base = (k & 3) + 4 * (k & 12);
            for s in &col[first..] {
                if s.lo as i64 >= y + 4 * step {
                    break;
                }
                if s.hi as i64 <= y {
                    continue;
                }
                let lo = index((s.lo as i64 - y).max(0)) as usize;
                let hi = index(s.hi as i64 - 1 - y).min(3) as usize;
                for j in lo..=hi {
                    let b = base + 4 * j;
                    mats[b] = s.mat;
                    bits |= 1u64 << b;
                }
            }
        }
        bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subvoxel_slope_below_a_canopy_leaves_geometry_unchanged() {
        let mut l = Layers::default();
        let paint = |x: i64, z: i64, c: &mut Pillar<'_>| {
            c.fill(0, 24, 3);
            c.fill(60, 64 - x as i32, 9);
            (24, 24.0 + 0.09375 * x as f64 - 0.0625 * z as f64)
        };
        let cut = l.build_relief(0, 0, 1, 0, paint);
        assert_eq!(l.relief_end(), Some(26));
        let mut normal = [0.; 3];
        let mut mats = [0; 64];
        let ground = l.sample(20, 1, &mut mats, &mut normal);
        let slope = vec3(-0.09375, 1., 0.0625).normalize();
        assert!(slope.abs_diff_eq(normal.into(), 1e-6));
        let leaves = l.sample(60, 1, &mut mats, &mut normal);
        let top = vec3(1., 1., 0.).normalize();
        assert!(top.abs_diff_eq(normal.into(), 1e-6));
        let old = l.build_shell(0, 0, 1, 0, |x, z, c| paint(x, z, c).0);
        assert_eq!(l.relief_end(), None);
        assert_eq!(cut, old);
        assert_eq!(ground, l.sample(20, 1, &mut mats, &mut normal));
        assert!(top.abs_diff_eq(normal.into(), 1e-6));
        assert_eq!(leaves, l.sample(60, 1, &mut mats, &mut normal));
    }

    #[test]
    fn occupied_bands_match_detailed_samples_even_across_zero() {
        let mut l = Layers::default();
        l.build(0, 0, 1, |x, z, column| {
            column.fill(-57, 1, 1);
            column.fill(11, 20, 4);
            if x == z {
                column.fill(272, 301, 2);
            }
        });
        for edge in [1, 4, 16, 64] {
            for cut in [i64::MIN, -16, -9, 0, 19, 300, 400] {
                let y = -127;
                let bands = l.occupied_y(y, edge, cut);
                for i in 0..64 {
                    let lo = y + i * edge;
                    let full = lo + edge > cut
                        && (lo..lo + edge).any(|a| {
                            l.sample(a, 1, &mut [0; 64], &mut [0.; 3]) & 0x000f_000f_000f_000f != 0
                        });
                    assert_eq!(bands >> i & 1 != 0, full, "{lo} edge {edge} cut {cut}");
                }
            }
        }
    }

    #[test]
    fn render_cut_keeps_cellars_and_physics() {
        let mut layers = Layers::default();
        let low = layers.build_shell(0, 0, 1, 0, |x, z, c| {
            c.fill(0, 48, 1);
            c.fill(48, 51, 2);
            if x == 1 && z == 2 {
                c.fill(32, 44, 0);
            }
            c.fill(180, 220, 4);
            51
        });
        assert!(low > 0 && low < 32);
        assert_eq!(layers.child_mask_y(-4, 4, i64::MIN), 0x1110);
        assert_eq!(layers.child_mask_y(low - 8, 4, low), 0x1100);
        assert_eq!(layers.child_mask_y(216, 4, low), 0x0001);
        assert_eq!(layers.child_mask_y(220, 4, low), 0);
        let mut m = [0; 64];
        let mut n = [0.; 3];
        assert_eq!(layers.sample(0, 1, &mut m, &mut n), u64::MAX);
        assert_eq!(m, [1; 64]);
        assert_eq!(layers.sample(36, 1, &mut m, &mut n).count_ones(), 60);
        assert_eq!(
            layers.build_shell(0, 0, 4, 0, |_, _, c| {
                c.fill(0, 40, 1);
                c.fill(40, 51, 3);
                c.fill(51, 62, 4);
                51
            }),
            43
        );
        assert!(layers.build_shell(0, 0, 1, 0, |_, _, _| 99) <= 0);
    }

    #[test]
    fn clearance_between_layers_and_across_queries() {
        let mut probe = ColumnProbe::default();
        let mut p = probe.begin();
        p.fill(-44, -37, 2);
        p.fill(-37, -36, 3);
        p.fill(-8, 42, 9);
        p.fill(0, 29, 0);
        assert_eq!(p.support(-42, -37, 0), None);
        assert_eq!(p.support(-36, -36, 28), Some((-36, 3)));
        assert_eq!(p.support(-36, -36, 29), None);
        assert_eq!(p.support(-36, 40, 29), Some((0, 9)));
        assert_eq!(p.support(-36, 42, 50), Some((42, 9)));
        assert_eq!(p.support(-1, -2, 1), None);
        assert!(probe.begin().support(-50, 60, 1).is_none());

        // Previously painted neighbours share a buffer but are not in this column.
        Layers::default().build(0, 0, 1, |x, _, c| {
            assert_eq!(c.support(0, 4, 1), None);
            c.fill(-2, 1 + x as i32, 4);
            assert_eq!(c.support(0, 4, 1), Some((1 + x as i32, 4)));
        });
    }

    #[test]
    fn compare_subtraction_and_overhangs_against_dense_cells() {
        let mut data = Layers::default();
        let mut cells = [[0; 96]; 16];
        let mut r = 1579_u32;
        let mut next = || {
            r = r.wrapping_mul(1103515245).wrapping_add(12345);
            (r >> 9) as usize
        };
        for count in [300, 3, 0, 40] {
            data.build(-1, 4, 1, |x, z, c| {
                let row = &mut cells[(x + 1 + 4 * (z - 4)) as usize];
                row.fill(0);
                for _ in 0..count {
                    let lo = next() % 96;
                    let hi = (lo + next() % 23).min(96);
                    let m = (next() % 7) as u8;
                    c.fill(lo as i32 - 48, hi as i32 - 48, m);
                    row[lo..hi].fill(m);
                }
                assert_eq!(
                    c.top(),
                    row.iter().rposition(|&v| v != 0).map(|i| i as i32 - 47)
                );
            });
            for step in [1, 3, 4, 16, 64] {
                for y in (-67..60).step_by(2) {
                    let mut out = [0; 64];
                    let bits = data.sample(y, step, &mut out, &mut [0.; 3]);
                    for (bit, &byte) in out.iter().enumerate() {
                        let a = y + step * ((bit >> 2) & 3) as i64 + 48;
                        let row = &cells[(bit & 3) + 4 * (bit >> 4)];
                        let m = row[a.clamp(0, 96) as usize..(a + step).clamp(0, 96) as usize]
                            .iter()
                            .rev()
                            .find(|&&m| m != 0)
                            .copied()
                            .unwrap_or(0);
                        assert_eq!((bits >> bit) & 1, u64::from(m != 0));
                        if m != 0 {
                            assert_eq!(m, byte);
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn material_and_grade_cross_vertical_blocks() {
        let mut data = Layers::default();
        data.build(1000, -20, 4, |x, z, c| {
            let h = (x + z) * 2;
            c.fill(-100, h as i32, 1);
            c.fill(h as i32 - 3, h as i32, 2);
            c.fill(h as i32 + 20, h as i32 + 21, 3);
        });
        let mut n = [0.; 3];
        let mut out = [0; 64];
        assert_eq!(data.sample(1920, 4, &mut out, &mut n), u64::MAX);
        assert_eq!(out, [1; 64]);
        assert!((glam::Vec3::from(n) - vec3(-2., 1., -2.).normalize()).length() < 1e-6);
        assert_ne!(data.sample(1980, 4, &mut out, &mut n) & 1, 0);
        assert_eq!(out[0], 3);
    }
}
