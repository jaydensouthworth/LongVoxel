//! Conservative culling for sampled terrain, buildings and caves. A tile
//! describes the vertical interval that needs inspection. Samples remain
//! the generator's responsibility, independent of the resolution of the bounds.
use anyhow::{ensure, Result};
use std::sync::OnceLock;

/// In voxel coordinates. Below `low` the generator guarantees a uniform
/// bed. At or above `high` it guarantees air. Both are exclusive cuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeightRange {
    pub low: i32,
    pub high: i32,
}

impl HeightRange {
    pub fn expand(&mut self, low: i32, high: i32) {
        self.low = self.low.min(low);
        self.high = self.high.max(high);
    }
}

pub struct HeightBounds {
    width: usize,
    shift: u32,
    extent: i64,
    base: Vec<HeightRange>,
    parents: OnceLock<Vec<Vec<HeightRange>>>,
}

impl HeightBounds {
    /// `width` by `width` tiles in row-major XZ order, each `tile`
    /// voxels wide. The origin of the measured square is (0,0).
    pub fn new(width: usize, tile: i64, base: Vec<HeightRange>) -> Result<Self> {
        ensure!(
            width.is_power_of_two()
                && width.trailing_zeros() % 2 == 0
                && width.checked_mul(width) == Some(base.len())
                && tile > 0
                && (tile as u64).is_power_of_two()
                && tile.checked_mul(width as i64).is_some(),
            "expected a power-of-four square of power-of-two tiles"
        );
        ensure!(
            base.iter().all(|b| b.low <= b.high),
            "inverted height range"
        );
        Ok(Self {
            width,
            shift: tile.trailing_zeros(),
            extent: width as i64 * tile,
            base,
            parents: OnceLock::new(),
        })
    }

    pub fn tiles(&self) -> &[HeightRange] {
        &self.base
    }
    /// Extend the ground bounds before placing something on or under it.
    /// A subsequent large query rebuilds the coarser summaries once.
    pub fn tiles_mut(&mut self) -> &mut [HeightRange] {
        self.parents.take();
        &mut self.base
    }
    fn coarser(&self) -> &[Vec<HeightRange>] {
        self.parents.get_or_init(|| {
            let mut n = self.width;
            let mut levels: Vec<Vec<HeightRange>> = Vec::new();
            while n > 1 {
                let src = levels.last().unwrap_or(&self.base);
                let mut bins = vec![
                    HeightRange {
                        low: i32::MAX,
                        high: i32::MIN
                    };
                    n * n / 16
                ];
                for (i, r) in src.iter().enumerate() {
                    bins[i / n / 4 * (n / 4) + i % n / 4].expand(r.low, r.high);
                }
                levels.push(bins);
                n /= 4;
            }
            levels
        })
    }

    /// Optionally do all work ahead of the first frame.
    pub fn prepare(&self) {
        self.coarser();
    }

    /// Bounds for the smallest tile or common ancestor containing the
    /// ENTIRE square, including unaligned requests crossing a town edge.
    #[inline]
    pub fn range(&self, x: i64, z: i64, size: i64) -> Option<HeightRange> {
        if size <= 0 || x < 0 || z < 0 || x.max(z) > self.extent - size {
            return None;
        }
        let spread = ((x ^ (x + size - 1)) | (z ^ (z + size - 1))) as u64;
        let bits = u64::BITS - spread.leading_zeros();
        let (r, level) = if bits <= self.shift {
            (&self.base, 0)
        } else {
            let l = (bits - self.shift).div_ceil(2);
            (&self.coarser()[l as usize - 1], l)
        };
        let sh = self.shift + level * 2;
        Some(r[(z >> sh) as usize * (self.width >> (2 * level)) + (x >> sh) as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shifted_footprints_conservatively_bound_both_sides() {
        let mut grid = HeightBounds::new(
            16,
            8,
            (0..256)
                .map(|i| HeightRange {
                    low: i - 10,
                    high: i + 7,
                })
                .collect(),
        )
        .unwrap();
        grid.prepare();
        assert_eq!(grid.range(8, 0, 8), Some(HeightRange { low: -9, high: 8 }));
        grid.tiles_mut()[3].expand(-98, 872);
        assert_eq!(
            grid.range(31, 2, 2),
            Some(HeightRange {
                low: -98,
                high: 872
            })
        );
        for x in 0..128 {
            for z in 0..128 {
                for w in [1, 4, 9, 16, 31, 64, 128] {
                    let r = grid.range(x, z, w);
                    assert_eq!(r.is_some(), x.max(z) + w <= 128);
                    if let Some(r) = r {
                        for j in z / 8..=(z + w - 1) / 8 {
                            for i in x / 8..=(x + w - 1) / 8 {
                                let t = grid.tiles()[(j * 16 + i) as usize];
                                assert!(r.low <= t.low && r.high >= t.high);
                            }
                        }
                    }
                }
            }
        }
        for p in [
            (-1, 0, 1),
            (1, 1, 0),
            (1, 1, -1),
            (i64::MAX, 0, 7),
            (0, 0, i64::MAX),
        ] {
            assert_eq!(grid.range(p.0, p.1, p.2), None);
        }
    }

    #[test]
    fn invalid_or_inverted_grid() {
        let r = HeightRange { low: -1, high: 2 };
        assert!(HeightBounds::new(0, 4, vec![]).is_err());
        assert!(HeightBounds::new(1, 3, vec![r]).is_err());
        assert!(HeightBounds::new(4, 4, vec![r]).is_err());
        assert!(HeightBounds::new(2, 4, vec![r; 4]).is_err());
        assert!(HeightBounds::new(1, 8, vec![HeightRange { low: 2, high: 1 }]).is_err());
        let one = HeightBounds::new(1, 4, vec![r]).unwrap();
        assert_eq!(one.range(1, 3, 1), Some(r));
    }
}
