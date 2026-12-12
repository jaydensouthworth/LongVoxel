//! Fill enclosed depressions from known outlets, then route flow along the
//! steepest of eight neighbours. Flat areas use the priority flood's parent
//! tree, so even a perfectly flat map has no cycles.
use anyhow::{ensure, Result};
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, VecDeque},
};

#[derive(Clone, Copy, PartialEq)]
struct Rim(f32, u32);
impl Eq for Rim {}
impl PartialOrd for Rim {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        Some(self.cmp(rhs))
    }
}
impl Ord for Rim {
    fn cmp(&self, rhs: &Self) -> Ordering {
        rhs.0
            .partial_cmp(&self.0)
            .unwrap()
            .then_with(|| rhs.1.cmp(&self.1))
    }
}

/// Indices are row-major, increasing east then south. Edges drain only
/// where the caller specifies outlets. Elevations need not be positive.
pub struct Drainage {
    width: usize,
    /// Each sample's next downstream index. An outlet points to itself.
    next: Vec<u32>,
    /// Water level at overflow. Equal to the terrain outside a basin.
    filled: Vec<f32>,
    /// Number of upstream samples, including this one.
    area: Vec<u32>,
    /// Headwaters first, outlets last within each catchment.
    order: Vec<u32>,
}

fn neighbours(id: u32, w: u32, h: u32, mut visit: impl FnMut(u32, bool)) {
    let x = id % w;
    let y = id / w;
    for b in y.saturating_sub(1)..=(y + 1).min(h - 1) {
        for a in x.saturating_sub(1)..=(x + 1).min(w - 1) {
            if a != x || b != y {
                visit(b * w + a, a != x && b != y);
            }
        }
    }
}

impl Drainage {
    /// Priority flood uses a FIFO within each depression. The priority
    /// queue holds only the moving rim. Equal elevations use index order.
    pub fn solve(
        dims: [u32; 2],
        terrain: &[f32],
        outlets: impl IntoIterator<Item = u32>,
    ) -> Result<Self> {
        Self::route(dims, terrain, outlets, None)
    }

    /// Find a drainage surface with a positive upstream grade through
    /// depressions instead of filling them to a single spill elevation.
    /// `rise` is the local minimum gain per axial step, in elevation units.
    /// Each cell selects the path to an outlet requiring least fill.
    pub fn graded(
        dims: [u32; 2],
        terrain: &[f32],
        outlets: impl IntoIterator<Item = u32>,
        rise: &[f32],
    ) -> Result<Self> {
        ensure!(
            rise.len() == terrain.len() && rise.iter().all(|x| x.is_finite() && *x > 0.),
            "invalid drainage rise"
        );
        Self::route(dims, terrain, outlets, Some(rise))
    }

    fn route(
        [width, height]: [u32; 2],
        terrain: &[f32],
        outlets: impl IntoIterator<Item = u32>,
        rises: Option<&[f32]>,
    ) -> Result<Self> {
        let n = terrain.len();
        ensure!(
            width
                .checked_mul(height)
                .is_some_and(|k| k > 0 && k < u32::MAX && k as usize == n),
            "drainage dimensions do not match the height samples"
        );
        ensure!(
            terrain.iter().all(|h| h.is_finite()),
            "terrain contains non-finite elevations"
        );
        let mut next = vec![u32::MAX; n];
        let mut filled = terrain.to_vec();
        let mut sources = Vec::new();
        for i in outlets {
            ensure!((i as usize) < n, "outlet outside the height grid");
            if next[i as usize] == i {
                continue;
            }
            next[i as usize] = i;
            sources.push(i);
        }
        ensure!(!sources.is_empty(), "a catchment needs at least one outlet");
        // An outlet surrounded by other outlets cannot expand the flood.
        // On island maps this excludes millions of open-ocean cells from
        // the heap without changing any coastline's height or tie order.
        let mut rim: BinaryHeap<_> = sources
            .into_iter()
            .filter_map(|i| {
                let mut active = false;
                neighbours(i, width, height, |j, _| {
                    active |= next[j as usize] == u32::MAX
                });
                active.then(|| Rim(terrain[i as usize], i))
            })
            .collect();
        if let Some(rises) = rises {
            // A diagonal from the first discovered neighbour may cost
            // more than an axial step from a later neighbour.
            while let Some(Rim(level, i)) = rim.pop() {
                if level != filled[i as usize] {
                    continue;
                }
                neighbours(i, width, height, |j, diag| {
                    let k = j as usize;
                    if next[k] == j || (next[k] != u32::MAX && filled[k] <= level) {
                        return;
                    }
                    let candidate = terrain[k]
                        .max(level + rises[k] * if diag { std::f32::consts::SQRT_2 } else { 1. });
                    if next[k] == u32::MAX || candidate < filled[k] {
                        next[k] = i;
                        filled[k] = candidate;
                        rim.push(Rim(candidate, j));
                    }
                });
            }
            ensure!(
                filled.iter().all(|v| v.is_finite()),
                "drainage surface overflow"
            );
        } else {
            let mut pit = VecDeque::new();
            while let Some(Rim(level, i)) = pit.pop_front().or_else(|| rim.pop()) {
                neighbours(i, width, height, |j, _| {
                    let k = j as usize;
                    if next[k] != u32::MAX {
                        return;
                    }
                    next[k] = i;
                    if filled[k] <= level {
                        filled[k] = level;
                        pit.push_back(Rim(level, j));
                    } else {
                        rim.push(Rim(filled[k], j));
                    }
                });
            }
        }
        let mut incoming = vec![0u8; n];
        for i in 0..n {
            if next[i] == i as u32 {
                continue;
            }
            let mut best = 0.;
            neighbours(i as u32, width, height, |j, diagonal| {
                let d = filled[i] - filled[j as usize];
                let grade = if diagonal {
                    d * std::f32::consts::FRAC_1_SQRT_2
                } else {
                    d
                };
                if grade > best {
                    next[i] = j;
                    best = grade;
                }
            });
            incoming[next[i] as usize] += 1;
        }
        let mut area = vec![1u32; n];
        let mut order = Vec::with_capacity(n);
        order.extend((0..n as u32).filter(|&i| incoming[i as usize] == 0));
        let mut step = 0;
        while step < order.len() {
            let i = order[step] as usize;
            let j = next[i] as usize;
            step += 1;
            if j != i {
                area[j] += area[i];
                incoming[j] -= 1;
                if incoming[j] == 0 {
                    order.push(j as u32);
                }
            }
        }
        ensure!(order.len() == n, "cyclic drainage");
        Ok(Self {
            width: width as usize,
            next,
            filled,
            area,
            order,
        })
    }

    pub fn next(&self, i: usize) -> Option<usize> {
        let j = self.next[i] as usize;
        (j != i).then_some(j)
    }
    pub fn area(&self, i: usize) -> u32 {
        self.area[i]
    }
    pub fn level(&self, i: usize) -> f32 {
        self.filled[i]
    }
    pub fn order(&self) -> &[u32] {
        &self.order
    }

    /// Incise a filled height field with one implicit, slope-linear
    /// stream power step. The local coefficient is erosion rate times
    /// elapsed time divided by grid spacing. Scale it with catchment area
    /// to widen the height difference between rivers and minor tributaries.
    /// Outlets stay fixed. No receiver ends up above its source.
    pub fn incise(&self, mut strength: impl FnMut(usize, u32) -> f32) -> Result<Vec<f32>> {
        let mut result = self.filled.clone();
        for &i in self.order.iter().rev() {
            let k = i as usize;
            let Some(j) = self.next(k) else {
                continue;
            };
            let mut f = strength(k, self.area[k]);
            ensure!(f >= 0. && f.is_finite(), "invalid erosion strength");
            let width = self.width;
            if k / width != j / width && k % width != j % width {
                f *= std::f32::consts::FRAC_1_SQRT_2;
            }
            if f > 0. {
                let down = result[j];
                let h = result[k];
                result[k] = (down + (h - down) / (1. + f)).clamp(down, h);
            }
        }
        Ok(result)
    }

    /// Trace a watercourse until an outlet or the first join to a more
    /// strongly flowing stream. At a confluence the largest branch retains
    /// the identity of the river. Every edge above the threshold occurs once.
    pub fn channels(&self, min_area: u32) -> Vec<Vec<u32>> {
        let mut main = vec![None; self.next.len()];
        for &i in &self.order {
            if self.area(i as usize) < min_area {
                continue;
            }
            if let Some(j) = self.next(i as usize) {
                if main[j].is_none_or(|p| self.area(p as usize) < self.area(i as usize)) {
                    main[j] = Some(i);
                }
            }
        }
        let mut channels = vec![];
        for &i in &self.order {
            if self.area(i as usize) < min_area || main[i as usize].is_some() {
                continue;
            }
            let mut line = vec![i];
            let mut k = i;
            while let Some(j) = self.next(k as usize) {
                line.push(j as u32);
                if main[j] != Some(k) {
                    break;
                }
                k = j as u32;
            }
            if line.len() > 1 {
                channels.push(line);
            }
        }
        channels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basin_drains_over_the_lowest_sill() -> Result<()> {
        let d = Drainage::solve(
            [5, 4],
            &[
                8., 9., 9., 9., 6., 0., 5., 1., 3., 2., 6., 7., 1., 4., 6., 8., 8., 9., 8., 7.,
            ],
            [5, 9, 9],
        )?;
        assert_eq!(d.level(12), 3.);
        assert_eq!(d.level(7), 3.);
        assert_eq!(d.next(7), Some(8));
        assert_eq!(d.next(8), Some(9));
        assert_eq!(d.area(5) + d.area(9), 20);
        Ok(())
    }

    #[test]
    fn flat_deltas_are_acyclic_and_channel_edges_are_unique() -> Result<()> {
        let n = 10000;
        let d = Drainage::solve([100, 100], &vec![2.; n], [0])?;
        assert_eq!(d.area(0), n as u32);
        let mut edges = std::collections::BTreeSet::new();
        for river in d.channels(7) {
            for pair in river.windows(2) {
                assert!(edges.insert(pair[0]));
                assert_eq!(d.next(pair[0] as usize), Some(pair[1] as usize));
            }
        }
        for i in 1..n {
            assert_eq!(edges.contains(&(i as u32)), d.area(i) >= 7);
        }
        Ok(())
    }

    #[test]
    fn submerged_outlets_and_implicit_erosion() -> Result<()> {
        let flat = Drainage::solve([16, 16], &[0.; 256], 0..256)?;
        assert!(flat
            .order()
            .iter()
            .all(|&i| flat.next(i as usize).is_none()));
        let slope = Drainage::solve([5, 1], &[-1., 0., 0., 4., 10.], [0, 1, 2])?;
        assert_eq!(slope.incise(|_, _| 1.)?, [-1., 0., 0., 2., 6.]);
        assert_eq!(slope.area(2), 3);
        assert!(slope.incise(|_, _| f32::NAN).is_err());
        let d = Drainage::solve([2, 2], &[0., 10., 10., 4.], [0])?;
        let h = d.incise(|_, _| std::f32::consts::SQRT_2)?;
        assert!((h[3] - 2.).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn graded_surface_tilts_a_flat_basin_toward_the_cheapest_outlet() -> Result<()> {
        let d = Drainage::graded(
            [3, 2],
            &[0., 0., 1., 0., 0., 0.],
            [0, 2],
            &[1., 3., 1., 1., 1., 1.],
        )?;
        assert_eq!(d.level(3), 1.);
        assert!((d.level(4) - std::f32::consts::SQRT_2).abs() < 1e-5);
        assert_eq!(d.level(5), 2.);
        assert_eq!(d.next(5), Some(2));
        for i in 0..6 {
            if let Some(j) = d.next(i) {
                assert!(d.level(i) > d.level(j));
            }
        }
        assert!(Drainage::graded([1, 2], &[1., 2.], [0], &[0.01, -0.01]).is_err());
        Ok(())
    }
    #[test]
    fn validate_before_build() {
        assert!(Drainage::solve([4, 1], &[0.; 4], []).is_err());
        assert!(Drainage::solve([1, 1], &[f32::NAN], [0]).is_err());
        assert!(Drainage::solve([u32::MAX, 2], &[], [0]).is_err());
        assert!(Drainage::solve([1, 1], &[0.], [1]).is_err());
    }
}
