//! Dense tile directory, compact variable-length buckets. Construct once
//! before streaming and query without locks or temporary allocation.
use anyhow::{ensure, Result};
use glam::{DVec2, IVec2};

#[derive(Clone, Copy)]
pub struct Cover {
    pub low: DVec2,
    pub high: DVec2,
}

impl Cover {
    pub fn new(a: DVec2, b: DVec2) -> Self {
        Self {
            low: a.min(b),
            high: a.max(b),
        }
    }
    pub fn expanded(self, r: f64) -> Self {
        Self {
            low: self.low - r,
            high: self.high + r,
        }
    }
}

#[derive(Default)]
pub struct Index {
    inv: f64,
    min: IVec2,
    dims: IVec2,
    offsets: Vec<u32>,
    indices: Vec<u32>,
}

impl Index {
    /// Build a broad phase for closed bounds. Returns insertion indices,
    /// preserving the order of overlapping features. Limit construction to
    /// the actual working region, e.g. one district per high-resolution index.
    pub fn build(step: f64, items: impl IntoIterator<Item = Cover>) -> Result<Self> {
        ensure!(step > 0. && step.is_finite(), "invalid terrain tile size");
        let inv = step.recip();
        let coord = |p: DVec2| (p * inv).floor().as_ivec2();
        let mut bounds = Vec::new();
        let mut min = IVec2::MAX;
        let mut max = IVec2::MIN;
        let mut total = 0u64;
        for b in items {
            ensure!(
                b.low.cmple(b.high).all()
                    && (b.low.abs().max(b.high.abs()) * inv).max_element() < 1e9,
                "tile bounds outside supported range"
            );
            let lo = coord(b.low);
            let hi = coord(b.high);
            min = min.min(lo);
            max = max.max(hi);
            let size = hi - lo + IVec2::ONE;
            total += size.x as u64 * size.y as u64;
            ensure!(
                total <= u32::MAX as u64,
                "too many terrain entries in this region"
            );
            bounds.push((lo, hi));
        }
        if bounds.is_empty() {
            return Ok(Self::default());
        }
        let dims = max - min + IVec2::ONE;
        let count = dims.x as usize * dims.y as usize;
        ensure!(
            count <= 1 << 26,
            "index spans too many tiles, split the region or increase the tile step"
        );
        let mut offsets = vec![0u32; count + 1];
        let visit = |lo: IVec2, hi: IVec2, f: &mut dyn FnMut(usize)| {
            for z in lo.y..=hi.y {
                let base = (z - min.y) as usize * dims.x as usize;
                for x in lo.x..=hi.x {
                    f(base + (x - min.x) as usize);
                }
            }
        };
        for &(a, b) in &bounds {
            visit(a, b, &mut |k| offsets[k + 1] += 1);
        }
        for i in 1..=count {
            offsets[i] += offsets[i - 1];
        }
        let mut indices = vec![0u32; total as usize];
        for (i, (a, b)) in bounds.into_iter().enumerate().rev() {
            visit(a, b, &mut |k| {
                offsets[k + 1] -= 1;
                indices[offsets[k + 1] as usize] = i as u32;
            });
        }
        offsets.copy_within(1.., 0);
        offsets[count] = indices.len() as u32;
        Ok(Self {
            inv,
            min,
            dims,
            offsets,
            indices,
        })
    }

    #[inline]
    pub fn get(&self, p: DVec2) -> &[u32] {
        let q = (p * self.inv).floor().as_ivec2();
        if q.x < self.min.x
            || q.y < self.min.y
            || q.x >= self.min.x + self.dims.x
            || q.y >= self.min.y + self.dims.y
        {
            return &[];
        }
        let at = q - self.min;
        let j = (at.y * self.dims.x + at.x) as usize;
        &self.indices[self.offsets[j] as usize..self.offsets[j + 1] as usize]
    }

    pub fn bytes(&self) -> usize {
        4 * (self.offsets.len() + self.indices.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec2;
    #[test]
    fn query_signed_overlapping_boxes_in_order() -> Result<()> {
        let b = Index::build(
            1.,
            [
                Cover::new(dvec2(-2., -3.), dvec2(1., 2.)),
                Cover::new(dvec2(0.1, -0.1), dvec2(0.2, 0.1)),
                Cover::new(dvec2(-2., -0.1), dvec2(3., 0.5)),
            ],
        )?;
        assert_eq!(b.get(dvec2(0., -0.2)), [0, 1, 2]);
        assert_eq!(b.get(dvec2(-0.01, 0.)), [0, 2]);
        assert_eq!(b.get(dvec2(1., 2.)), [0]);
        assert!(b.get(dvec2(-2.1, 0.)).is_empty());
        assert_eq!(b.get(dvec2(3., 0.)), [2]);
        assert!(Index::default().get(dvec2(-0.1, 2.)).is_empty());
        Ok(())
    }
}
