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
    #[inline]
    pub fn top(&self) -> Option<i32> {
        (self.spans.len() > self.start).then(|| self.spans.last().unwrap().hi)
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

    /// Read four layers of cells. Within each vertical interval the
    /// uppermost occupied voxel wins. Fine surfaces over voids survive
    /// coarsening. Material slots with a clear bit remain unspecified.
    #[inline]
    pub fn sample(&self, y: i64, step: i64, mats: &mut [u8; 64], normal: &mut [f32; 3]) -> u64 {
        debug_assert!(step > 0);
        if y >= self.high as i64 || y + 4 * step <= self.low as i64 {
            return 0;
        }
        *normal = self.normal;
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
