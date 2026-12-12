//! Project horizontal repetitions without expanding them into a list.
//! A bounding query visits one group per model. Only the final 4³ block
//! needs individual silhouettes, evaluated in each intersected cell.
use super::*;

#[derive(Clone)]
pub struct FarLayer(pub(super) Source);

#[derive(Clone)]
pub(super) enum Source {
    List(Arc<ListLayer>),
    Repeated(Arc<Composed>),
}

impl FarLayer {
    pub fn list(list: Arc<ListLayer>) -> Self {
        Self(Source::List(list))
    }

    pub fn procedural(&self) -> bool {
        matches!(&self.0, Source::Repeated(_))
    }

    pub(super) fn empty(&self) -> bool {
        matches!(&self.0, Source::List(list) if list.count.load(Ordering::Acquire) == 0)
    }
}

impl Composed {
    /// A rule may offer a bounded representation in an independent tree.
    /// The near sampler owns the original model and its coarse tables.
    pub fn far_layer(&self, index: usize) -> Result<Option<FarLayer>> {
        let layer = self
            .layers
            .get(index)
            .context("missing rule for far projection")?;
        if layer.placed.repeated().is_none() {
            return Ok(None);
        }
        let mut view = self.layer_on(index, self.base.clone());
        for (i, model) in view.models.iter().enumerate() {
            let model = match model.clone().shared_model() {
                Some(model) if model.block == self.block => model,
                _ => Arc::new(VoxelModel::bake(model.as_ref(), self.block)?),
            };
            view.sizes[i] = model.size;
            view.hand_models.push(Arc::new(DenseCoverage {
                id: fresh_id(),
                model,
            }));
        }
        Ok(Some(FarLayer(Source::Repeated(Arc::new(view)))))
    }
}

/// Small groups preserve every copy's sample. A dense cell keeps the
/// boundary origins and four evenly spaced interior samples per axis.
/// The weights sum to the exact count even on a partial last interval.
fn axis(first: i64, last: i64, n: u32) -> impl Iterator<Item = (i64, u64)> {
    let n = u64::from(n);
    let step = if n > 1 {
        (last - first) / (n - 1) as i64
    } else {
        0
    };
    let bins = if n <= 16 { n } else { 6 };
    let edge = move |i| {
        if n <= 16 || i == 0 {
            i
        } else if i == bins {
            n
        } else {
            1 + (n - 2) * (i - 1) / (bins - 2)
        }
    };
    (0..bins).map(move |i| {
        let (lo, end) = (edge(i), edge(i + 1));
        (first + ((lo + end - 1) / 2) as i64 * step, end - lo)
    })
}

impl FarListLayer {
    pub(super) fn rows(
        &self,
        sampler: &Composed,
        o: [i64; 3],
        size: i64,
        sample: bool,
        mut visit: impl FnMut(&Composed, Placement, VoxelBox, u64),
    ) {
        let rule = sampler.layers[0].placed.repeated().unwrap();
        for (i, &dims) in sampler.sizes.iter().enumerate() {
            let model = i as u32;
            let copies = |at, side| {
                let (lo, hi) = self.grid.fine_box(at, side);
                let min = [0, 1, 2].map(|a| lo[a].saturating_sub(dims[a] - 1));
                rule.copies(model, min, hi.map(|v| v.saturating_add(1)))
            };
            let Some(group) = copies(o, size) else {
                continue;
            };
            let last = [0, 1, 2].map(|a| group.last[a] + dims[a] - 1);
            let (lo, hi) = self.grid.tree_box(group.first, last);
            let bounds = VoxelBox { lo, hi };
            if !sample || group.count == [1, 1] {
                visit(
                    sampler,
                    Placement {
                        model,
                        origin: group.first,
                    },
                    bounds,
                    1,
                );
                continue;
            }
            let cell = size / 4;
            Self::block_cells(o, cell, bounds, |_, at| {
                let Some(part) = copies(at, cell) else { return };
                let single = VoxelBox { lo: at, hi: at };
                for (z, nz) in axis(part.first[2], part.last[2], part.count[1]) {
                    for (x, nx) in axis(part.first[0], part.last[0], part.count[0]) {
                        let p = Placement {
                            model,
                            origin: [x, part.first[1], z],
                        };
                        visit(sampler, p, single, nx * nz);
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interior_weights_partition_even_a_continent_in_a_bounded_query() {
        for n in (1..=100).chain([1024, 1_000_001, u32::MAX]) {
            let last = -10_000 + i64::from(n - 1) * 19;
            let group: Vec<_> = axis(-10_000, last, n).collect();
            assert!(group.len() <= 16);
            assert_eq!(group.first().unwrap().0, -10_000);
            assert_eq!(group.last().unwrap().0, last);
            assert!(group.windows(2).all(|p| p[0].0 < p[1].0));
            assert_eq!(group.iter().map(|v| v.1).sum::<u64>(), u64::from(n));
        }
    }
}
