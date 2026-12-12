//! Travel-time Voronoi regions and the paths to their centres. One
//! multi-source pass also finds the cheapest crossing between neighbouring
//! regions, useful for laying out roads or coarsening a navigation grid.
use anyhow::{ensure, Result};
use std::collections::HashMap;

const NONE: u32 = u32::MAX;
#[derive(Clone, Copy)]
struct Cell {
    distance: u64,
    centre: u32,
    parent: u32,
}
impl Cell {
    const EMPTY: Self = Self {
        distance: u64::MAX,
        centre: NONE,
        parent: NONE,
    };
}

pub struct Catchments {
    dims: [u32; 2],
    cells: Vec<Cell>,
}

/// Bridge between two regions. Indices in `centres` refer to the input
/// list. The corresponding raster cells share an edge or open diagonal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Join {
    pub centres: [u32; 2],
    pub cost: u64,
    pub cells: [u32; 2],
}

// Monotone integer priority queue. Each node moves to a strictly lower
// bucket on redistribution. Draining a plateau of equal cost is O(n).
struct Queue {
    low: u64,
    bins: [Vec<(u64, u32)>; 65],
}
impl Queue {
    fn push(&mut self, score: u64, at: u32) {
        debug_assert!(score >= self.low);
        let bin = 64 - (self.low ^ score).leading_zeros() as usize;
        self.bins[bin].push((score, at));
    }
    fn pop(&mut self) -> Option<(u64, u32)> {
        if self.bins[0].is_empty() {
            let bin = (1..65).find(|&i| !self.bins[i].is_empty())?;
            let mut items = std::mem::take(&mut self.bins[bin]);
            self.low = items.iter().map(|e| e.0).min().unwrap();
            for (score, at) in items.drain(..) {
                self.push(score, at);
            }
            self.bins[bin] = items;
        }
        self.bins[0].pop()
    }
}

fn steps([w, h]: [u32; 2], i: u32, prices: &[u16], mut step: impl FnMut(u32, u64)) {
    let (x, y) = (i % w, i / w);
    let a = u64::from(prices[i as usize]);
    for r in y.saturating_sub(1)..=(y + 1).min(h - 1) {
        for c in x.saturating_sub(1)..=(x + 1).min(w - 1) {
            let j = r * w + c;
            let b = u64::from(prices[j as usize]);
            if j == i || b == 0 {
                continue;
            }
            let diagonal = x != c && y != r;
            if diagonal && (prices[(r * w + x) as usize] == 0 || prices[(y * w + c) as usize] == 0)
            {
                continue;
            }
            // Charge the mean of the endpoint costs. As with RasterSearch,
            // a straight step costs 10 units, a diagonal 14.
            step(j, (a + b) * if diagonal { 7 } else { 5 });
        }
    }
}

impl Catchments {
    /// Prices and centre positions use row-major raster indices.
    /// A zero price is an obstacle. Equal distances favour the earliest
    /// centre in the input. Centres must be distinct and traversable.
    /// Set `connect` to also return the least-cost joins ordered by centre.
    pub fn build(
        dims: [u32; 2],
        prices: &[u16],
        centres: &[u32],
        connect: bool,
    ) -> Result<(Self, Vec<Join>)> {
        let [w, h] = dims;
        ensure!(
            w != 0 && h != 0 && w.checked_mul(h).is_some_and(|n| n as usize == prices.len()),
            "invalid catchment grid"
        );
        let mut cells = vec![Cell::EMPTY; prices.len()];
        let mut queue = Queue {
            low: 0,
            bins: std::array::from_fn(|_| Vec::new()),
        };
        for (centre, &c) in centres.iter().enumerate() {
            let i = c as usize;
            ensure!(
                i < prices.len() && prices[i] != 0,
                "centre off traversable grid"
            );
            ensure!(cells[i].centre == NONE, "duplicate centre");
            cells[i] = Cell {
                distance: 0,
                centre: centre as u32,
                parent: c,
            };
            queue.push(0, c);
        }
        let mut edges = HashMap::<[u32; 2], Join>::new();
        while let Some((cost, i)) = queue.pop() {
            let a = cells[i as usize];
            if a.distance != cost {
                continue;
            }
            steps(dims, i, prices, |j, step| {
                let b = &mut cells[j as usize];
                // A cheapest simple path is shorter than 2^32 steps,
                // each below 2^20 units. All sums fit in u64.
                let d = cost + step;
                if d < b.distance {
                    *b = Cell {
                        distance: d,
                        centre: a.centre,
                        parent: i,
                    };
                    queue.push(d, j);
                } else if d == b.distance {
                    // Positive edge costs mean all tied offers arrive before
                    // the destination is popped. Never requeue a tie.
                    if (a.centre, i) < (b.centre, b.parent) {
                        b.centre = a.centre;
                        b.parent = i;
                    }
                } else if connect && a.centre != b.centre && (b.distance, j) < (cost, i) {
                    let (centres, cells) = if a.centre < b.centre {
                        ([a.centre, b.centre], [i, j])
                    } else {
                        ([b.centre, a.centre], [j, i])
                    };
                    let join = Join {
                        centres,
                        cost: d + b.distance,
                        cells,
                    };
                    let best = edges.entry(centres).or_insert(join);
                    if join < *best {
                        *best = join;
                    }
                }
            });
        }
        let mut joins: Vec<_> = edges.into_values().collect();
        joins.sort_unstable();
        Ok((Self { dims, cells }, joins))
    }
    pub fn dims(&self) -> [u32; 2] {
        self.dims
    }
    pub fn centre(&self, i: u32) -> Option<u32> {
        let c = self.cells.get(i as usize)?.centre;
        (c != NONE).then_some(c)
    }
    pub fn cost(&self, i: u32) -> Option<u64> {
        let d = self.cells.get(i as usize)?.distance;
        (d != u64::MAX).then_some(d)
    }
    /// Includes both endpoints or yields nothing for inaccessible cells.
    pub fn to_centre(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors(self.centre(i).map(|_| i), |&k| {
            let p = self.cells[k as usize].parent;
            (p != k).then_some(p)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ties_and_corners() {
        let (grid, edges) = Catchments::build(
            [5, 3],
            &[2, 2, 2, 2, 2, 0, 0, 2, 0, 0, 2, 2, 0, 2, 2],
            &[4, 0],
            true,
        )
        .unwrap();
        assert_eq!(grid.centre(2), Some(0));
        assert_eq!(grid.cost(7), Some(60));
        assert_eq!(grid.to_centre(7).collect::<Vec<_>>(), [7, 2, 3, 4]);
        assert_eq!(grid.to_centre(11).count(), 0);
        assert_eq!(grid.centre(6), None);
        assert_eq!(grid.centre(16), None);
        assert_eq!(
            edges,
            [Join {
                centres: [0, 1],
                cost: 80,
                cells: [2, 1]
            }]
        );
        assert!(Catchments::build([2, 1], &[1, 1], &[0, 0], false).is_err());
        assert!(Catchments::build([2, 1], &[0, 1], &[0], false).is_err());
    }
    #[test]
    fn cheapest_routes_agree_with_independent_search() {
        const W: u32 = 15;
        const H: u32 = 11;
        let prices: Vec<_> = (0..W * H)
            .map(|i| (i * 13 + i * i + 9) % 17)
            .map(|k| 2 * k as u16)
            .collect();
        let sources = [0, 10, W * H - 1, 102];
        let (g, links) = Catchments::build([W, H], &prices, &sources, true).unwrap();
        let price = |a: u32, b: u32| {
            let (x, y) = (prices[a as usize], prices[b as usize]);
            (x != 0 && y != 0).then_some((u32::from(x) + u32::from(y)) / 2)
        };
        let cost = |v: &[u32]| {
            v.windows(2)
                .map(|p| {
                    u64::from(price(p[0], p[1]).unwrap())
                        * if p[0] % W == p[1] % W || p[0] / W == p[1] / W {
                            10
                        } else {
                            14
                        }
                })
                .sum::<u64>()
        };
        let mut a = crate::RasterSearch::default();
        for i in (0..W * H).filter(|&i| prices[i as usize] != 0) {
            let best = sources
                .iter()
                .enumerate()
                .filter_map(|(n, &s)| {
                    a.find([W, H], i, s, 2, price)
                        .unwrap()
                        .map(|p| (cost(&p), n as u32))
                })
                .min();
            assert_eq!(g.cost(i).zip(g.centre(i)), best);
            if let Some((c, _)) = best {
                assert_eq!(cost(&g.to_centre(i).collect::<Vec<_>>()), c);
            }
        }
        for edge in links {
            let [i, j] = edge.cells;
            let mut path: Vec<_> = g.to_centre(i).collect();
            path.reverse();
            path.extend(g.to_centre(j));
            assert_eq!(cost(&path), edge.cost);
            assert_eq!(
                [path[0], *path.last().unwrap()],
                edge.centres.map(|s| sources[s as usize])
            );
        }
    }
}
