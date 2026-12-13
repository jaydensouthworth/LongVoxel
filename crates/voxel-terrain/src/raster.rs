//! Reusable least-cost search over an implicit eight-way height grid.
//! The grid's storage, travel restrictions and costs belong to the caller.
use anyhow::{ensure, Result};
use std::collections::BinaryHeap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    // Larger scores sort first, so invert the total estimate. Ties prefer
    // the cell farther along the journey, then a stable row-major index.
    inverse: u64,
    accrued: u64,
    at: u32,
}

#[derive(Default)]
pub struct RasterSearch {
    score: Vec<u64>,
    via: Vec<u32>,
    touched: Vec<u32>,
    open: BinaryHeap<Entry>,
}

impl RasterSearch {
    /// Row-major indices. Provide an integer price per horizontal or
    /// vertical step, bounded below by min_cost. The search charges 10
    /// of those units for a full straight step and 14 for a diagonal.
    /// Return None to bar travel. A diagonal requires both side steps
    /// to be possible, preventing diagonal passage through a closed corner.
    /// The price function may lazily populate an elevation or clearance
    /// cache, but the cost of an edge must be stable within one search.
    /// No data from a previous route constrains re-use of the scratch.
    pub fn find(
        &mut self,
        [w, h]: [u32; 2],
        start: u32,
        end: u32,
        min_cost: u32,
        mut price: impl FnMut(u32, u32) -> Option<u32>,
    ) -> Result<Option<Vec<u32>>> {
        let n = w.checked_mul(h);
        ensure!(
            n.is_some_and(|n| n > start && n > end),
            "route endpoints outside raster"
        );
        let n = n.unwrap() as usize;
        for id in self.touched.drain(..) {
            self.score[id as usize] = u64::MAX;
        }
        self.open.clear();
        self.score.resize(n, u64::MAX);
        self.via.resize(n, 0);
        let estimate = |i: u32| {
            let dx = (i % w).abs_diff(end % w);
            let dz = (i / w).abs_diff(end / w);
            (u64::from(dx.max(dz)) * 10 + u64::from(dx.min(dz)) * 4)
                .saturating_mul(u64::from(min_cost))
        };
        self.score[start as usize] = 0;
        self.touched.push(start);
        self.open.push(Entry {
            inverse: u64::MAX - estimate(start),
            accrued: 0,
            at: start,
        });
        while let Some(Entry { accrued, at, .. }) = self.open.pop() {
            if at == end {
                let mut path = vec![at];
                let mut i = at;
                while i != start {
                    i = self.via[i as usize];
                    path.push(i);
                }
                path.reverse();
                return Ok(Some(path));
            }
            if self.score[at as usize] != accrued {
                continue;
            }
            let x = at % w;
            let y = at / w;
            for b in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for a in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let next = b * w + a;
                    if next == at {
                        continue;
                    }
                    let k = next as usize;
                    if self.score[k] <= accrued {
                        continue;
                    }
                    let diagonal = x != a && y != b;
                    let Some(cost) = price(at, next) else {
                        continue;
                    };
                    ensure!(cost >= min_cost, "step cost below routing heuristic");
                    if diagonal
                        && (price(at, b * w + x).is_none() || price(at, y * w + a).is_none())
                    {
                        continue;
                    }
                    let score =
                        accrued.saturating_add(u64::from(cost) * if diagonal { 14 } else { 10 });
                    if score >= self.score[k] {
                        continue;
                    }
                    if self.score[k] == u64::MAX {
                        self.touched.push(next);
                    }
                    self.score[k] = score;
                    self.via[k] = at;
                    let inverse = u64::MAX - score.saturating_add(estimate(next));
                    self.open.push(Entry {
                        inverse,
                        accrued: score,
                        at: next,
                    });
                }
            }
        }
        Ok(None)
    }
    pub fn visited(&self) -> usize {
        self.touched.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_with_a_different_obstacle_field() -> Result<()> {
        let mut r = RasterSearch::default();
        let around = r
            .find([3, 2], 0, 2, 1, |_, dest| (dest != 1).then_some(1))?
            .unwrap();
        assert_eq!(around, [0, 3, 4, 5, 2]);
        assert!(r
            .find([3, 2], 0, 2, 1, |_, dest| (dest != 1 && dest != 4)
                .then_some(1))?
            .is_none());
        assert_eq!(
            r.find([3, 1], 0, 2, 1, |_, _| Some(1))?,
            Some(vec![0, 1, 2])
        );
        assert_eq!(r.find([1, 1], 0, 0, 1, |_, _| None)?, Some(vec![0]));
        Ok(())
    }
    #[test]
    fn price_can_cache_expensive_exposure_tests() -> Result<()> {
        let mut r = RasterSearch::default();
        let mut samples = [None; 200];
        let mut evaluated = 0;
        let path = r
            .find([20, 10], 0, 3, 1, |_, i| {
                *samples[i as usize].get_or_insert_with(|| {
                    evaluated += 1;
                    (i != 1).then_some(1)
                })
            })?
            .unwrap();
        assert_eq!(path, [0, 20, 21, 22, 3]);
        assert_eq!(evaluated, samples.iter().flatten().count());
        assert!(evaluated < 40);
        Ok(())
    }
    #[test]
    fn account_for_cost_on_a_sloped_route() -> Result<()> {
        let mut r = RasterSearch::default();
        assert_eq!(
            r.find([4, 2], 0, 3, 1, |_, i| Some(if i == 1 || i == 2 {
                8
            } else {
                1
            }))?,
            Some(vec![0, 5, 6, 3])
        );
        assert!(r.find([1, 1], 0, 7, 0, |_, _| None).is_err());
        assert!(r.find([2, 1], 0, 1, 2, |_, _| Some(1)).is_err());
        Ok(())
    }
}
