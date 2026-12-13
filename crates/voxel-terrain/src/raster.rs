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
    cells: Dense,
    queue: Frontier,
}
#[derive(Default)]
struct Dense {
    score: Vec<u64>,
    via: Vec<u32>,
}

#[derive(Default)]
struct Frontier {
    touched: Vec<u32>,
    open: BinaryHeap<Entry>,
    limited: bool,
}

trait Distances {
    fn at(&mut self, i: u32) -> (&mut u64, &mut u32);
}

impl Distances for Dense {
    #[inline]
    fn at(&mut self, i: u32) -> (&mut u64, &mut u32) {
        (&mut self.score[i as usize], &mut self.via[i as usize])
    }
}
#[derive(Clone, Copy)]
struct Distance {
    score: u64,
    via: u32,
}
impl Default for Distance {
    fn default() -> Self {
        Self {
            score: u64::MAX,
            via: 0,
        }
    }
}
impl Distances for crate::RasterTiles<Distance> {
    #[inline]
    fn at(&mut self, i: u32) -> (&mut u64, &mut u32) {
        let d = self.cell(i);
        (&mut d.score, &mut d.via)
    }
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
        size: [u32; 2],
        start: u32,
        end: u32,
        min_cost: u32,
        price: impl FnMut(u32, u32) -> Option<u32>,
    ) -> Result<Option<Vec<u32>>> {
        let n = check(size, start, end)?;
        self.queue.reset(&mut self.cells);
        self.cells.score.resize(n, u64::MAX);
        self.cells.via.resize(n, 0);
        self.queue.search(
            &mut self.cells,
            Request {
                size,
                start,
                end,
                min_cost,
                estimate: min_cost,
                budget: usize::MAX,
            },
            price,
        )
    }
    pub fn visited(&self) -> usize {
        self.queue.touched.len()
    }
}

/// Bounded A* for routes that use just a fraction of a large terrain.
/// Search records are allocated on first contact with each tile.
pub struct TiledSearch {
    cells: crate::RasterTiles<Distance>,
    queue: Frontier,
}
impl TiledSearch {
    pub fn new(size: [u32; 2]) -> Result<Self> {
        Ok(Self {
            cells: crate::RasterTiles::new(size)?,
            queue: Frontier::default(),
        })
    }
    /// Same step rules as [RasterSearch::find]. A lower bound for
    /// `estimate` gives a least-cost route. A higher estimate allows
    /// faster, potentially suboptimal routes. Return None if no route
    /// exists or if the expansion budget runs out (see [Self::limited]).
    /// The budget counts distinct expanded cells, including when using
    /// an estimate above the minimum step cost.
    pub fn find(
        &mut self,
        start: u32,
        end: u32,
        estimate: u32,
        budget: usize,
        price: impl FnMut(u32, u32) -> Option<u32>,
    ) -> Result<Option<Vec<u32>>> {
        let size = self.cells.size();
        check(size, start, end)?;
        self.queue.reset(&mut self.cells);
        self.queue.search(
            &mut self.cells,
            Request {
                size,
                start,
                end,
                min_cost: 0,
                estimate,
                budget,
            },
            price,
        )
    }
    pub fn limited(&self) -> bool {
        self.queue.limited
    }
    pub fn visited(&self) -> usize {
        self.queue.touched.len()
    }
}
fn check([w, h]: [u32; 2], start: u32, end: u32) -> Result<usize> {
    let n = w.checked_mul(h);
    ensure!(
        n.is_some_and(|n| n > start && n > end),
        "route endpoints outside raster"
    );
    Ok(n.unwrap() as usize)
}
struct Request {
    size: [u32; 2],
    start: u32,
    end: u32,
    min_cost: u32,
    estimate: u32,
    budget: usize,
}
impl Frontier {
    fn reset(&mut self, cells: &mut impl Distances) {
        for id in self.touched.drain(..) {
            *cells.at(id).0 = u64::MAX;
        }
        self.open.clear();
        self.limited = false;
    }
    fn search(
        &mut self,
        cells: &mut impl Distances,
        req: Request,
        mut price: impl FnMut(u32, u32) -> Option<u32>,
    ) -> Result<Option<Vec<u32>>> {
        let Request {
            size: [w, h],
            start,
            end,
            min_cost,
            estimate: unit,
            mut budget,
        } = req;
        let estimate = |i: u32| {
            let dx = (i % w).abs_diff(end % w);
            let dz = (i / w).abs_diff(end / w);
            (u64::from(dx.max(dz)) * 10 + u64::from(dx.min(dz)) * 4).saturating_mul(u64::from(unit))
        };
        *cells.at(start).0 = 0;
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
                    i = *cells.at(i).1;
                    path.push(i);
                }
                path.reverse();
                return Ok(Some(path));
            }
            let (best, _) = cells.at(at);
            if *best != accrued {
                continue;
            }
            if budget == 0 {
                self.limited = true;
                return Ok(None);
            }
            budget -= 1;
            // Finalise each cell once. An admissible step estimate is
            // consistent here. A weighted estimate can otherwise reopen
            // the same cul-de-sac until it consumes the whole budget.
            // Zero is a permanent lower bound on all non-negative costs,
            // so it closes the cell without another tile or flag. The
            // predecessor stays intact until the search is reset.
            *best = 0;
            let x = at % w;
            let y = at / w;
            for b in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for a in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let next = b * w + a;
                    if next == at {
                        continue;
                    }
                    let (previous, via) = cells.at(next);
                    if *previous <= accrued {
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
                    if score >= *previous {
                        continue;
                    }
                    if *previous == u64::MAX {
                        self.touched.push(next);
                    }
                    *previous = score;
                    *via = at;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_search_reuses_partial_pages_and_the_same_turn_rules() -> Result<()> {
        let mut tiles = TiledSearch::new([30100, 30100])?;
        assert_eq!(tiles.find(0, 127, 5, 10, |_, _| Some(3))?, None);
        assert!(tiles.limited());
        assert!(tiles.visited() < 48);
        assert!(tiles.cells.allocated_tiles() <= 2);
        assert_eq!(tiles.find(0, 0, 3, 0, |_, _| None)?, Some(vec![0]));
        assert!(!tiles.limited());
        assert_eq!(
            tiles.find(0, 2, 3, 60, |_, i| (i != 1).then_some(3))?,
            Some(vec![0, 30100, 30101, 30102, 2])
        );
        assert!(!tiles.limited());
        assert_eq!(
            tiles.find(0, 2, 3, 60, |_, i| (i != 1 && i != 30100).then_some(3))?,
            None
        );
        assert!(!tiles.limited());
        let mut dense = RasterSearch::default();
        let size = [61, 73];
        let mut tiles = TiledSearch::new(size)?;
        for i in 0..21 {
            let cost =
                |a: u32, b: u32| ((b * 17 + b / 61 + i) % 19 > 1).then_some(3 + (a ^ b ^ i) % 5);
            let start = i * 61;
            let end = 61 * 50 + i;
            assert_eq!(
                tiles.find(start, end, 3, 100_000, cost)?,
                dense.find(size, start, end, 3, cost)?
            );
            assert_eq!(tiles.visited(), dense.visited());
        }
        Ok(())
    }
    #[test]
    fn weighted_search_can_detour_away_from_the_goal_on_a_finite_budget() -> Result<()> {
        // A long wall, with one passage at the far south end. A greedy
        // estimate first sends many steps towards a blocked section.
        let (w, h) = (79u32, 61u32);
        let mut search = TiledSearch::new([w, h])?;
        let start = 26 * w + 4;
        let end = 26 * w + 72;
        let gate = (h - 1) * w + 50;
        let pass = |_, j| (j % w != 50 || j == gate).then_some(10 + (j * 47 % 307) % 5);
        let path = search.find(start, end, 16, (w * h) as usize, pass)?;
        assert!(
            !search.limited(),
            "budget lost after touching {} cells",
            search.visited()
        );
        let path = path.unwrap();
        assert!(path.contains(&gate));
        assert_eq!(path.first(), Some(&start));
        assert_eq!(path.last(), Some(&end));
        Ok(())
    }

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
