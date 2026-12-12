//! A finite grid of prefabs, generated on demand in world voxel coordinates.
//! The order of the models repeats along X. Each row starts with model zero.
use crate::{Build, Ground, Registry};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{ops::Range, sync::Arc};
use voxel_engine::{
    place::{Placement, Placements, RepeatedPlacements, Repetitions, Stand},
    source::Prefab,
};

/// Parameters for the engine's "core:array" placement rule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Array {
    /// Low corner of the first model, in world voxels.
    pub origin: [i64; 3],
    /// Number of columns along X and rows along Z.
    pub count: [u32; 2],
    /// Positive interval in voxels between successive X and Z origins.
    pub spacing: [i64; 2],
}

struct Grid {
    layout: Array,
    models: u32,
    reach: [i64; 2],
}

pub(crate) fn register(reg: &mut Registry) {
    let version = crate::key::of(&include_str!("array.rs"));
    reg.versioned_rule("core:array", Some(version), make);
}

fn make(
    spec: &Array,
    _: &Ground,
    models: &[Arc<dyn Prefab>],
    build: &Build,
) -> Result<Arc<dyn Placements>> {
    let mut grid = Grid::new(spec, models.len())?;
    for model in models {
        let extent = model.dims().map(|d| i64::from(d).checked_mul(build.block));
        for a in 0..3 {
            let width = extent[a].context("core:array model extent exceeds world coordinates")?;
            let mut last = spec.origin[a];
            if a != 1 {
                let i = a / 2;
                grid.reach[i] = grid.reach[i].max(width);
                last += i64::from(spec.count[i] - 1) * spec.spacing[i];
            }
            last.checked_add(width)
                .context("core:array model extends beyond world coordinates")?;
        }
    }
    Ok(Arc::new(grid))
}

impl Grid {
    fn new(spec: &Array, models: usize) -> Result<Self> {
        ensure!(models > 0, "core:array requires at least one model");
        for axis in 0..2 {
            let n = spec.count[axis];
            let step = spec.spacing[axis];
            ensure!(
                n > 0 && step > 0,
                "core:array requires positive counts and spacing"
            );
            i64::from(n - 1)
                .checked_mul(step)
                .and_then(|span| spec.origin[2 * axis].checked_add(span))
                .context("core:array extends beyond world coordinates")?;
        }
        Ok(Self {
            layout: spec.clone(),
            models: u32::try_from(models)?,
            reach: [1; 2],
        })
    }

    /// Find both half-open edges directly. Subtract in i128 so a query
    /// on the other side of the origin cannot overflow a signed distance.
    fn indices(&self, axis: usize, a: i64, b: i64) -> Range<u32> {
        let origin = i128::from(self.layout.origin[axis * 2]);
        let step = i128::from(self.layout.spacing[axis]);
        let edge = |p: i64| {
            (-(origin - i128::from(p)).div_euclid(step))
                .clamp(0, i128::from(self.layout.count[axis])) as u32
        };
        edge(a)..edge(b)
    }
}

impl RepeatedPlacements for Grid {
    fn copies(&self, model: u32, lo: [i64; 3], hi: [i64; 3]) -> Option<Repetitions> {
        let [x, y, z] = self.layout.origin;
        if model >= self.models || !(lo[1]..hi[1]).contains(&y) {
            return None;
        }
        let cols = self.indices(0, lo[0], hi[0]);
        let rows = self.indices(1, lo[2], hi[2]);
        let skip = (u64::from(model) + u64::from(self.models)
            - u64::from(cols.start % self.models))
            % u64::from(self.models);
        let first = cols.start.checked_add(skip as u32)?;
        if first >= cols.end || rows.is_empty() {
            return None;
        }
        let steps = (cols.end - 1 - first) / self.models;
        let [dx, dz] = self.layout.spacing;
        let at = |i: u32, j: u32| [x + i64::from(i) * dx, y, z + i64::from(j) * dz];
        Some(Repetitions {
            first: at(first, rows.start),
            last: at(first + steps * self.models, rows.end - 1),
            count: [steps + 1, rows.end - rows.start],
        })
    }
}

impl Placements for Grid {
    fn repeated(&self) -> Option<&dyn RepeatedPlacements> {
        Some(self)
    }

    fn within(&self, lo: [i64; 3], hi: [i64; 3], out: &mut Vec<Placement>) {
        let [x, y, z] = self.layout.origin;
        if !(lo[1]..hi[1]).contains(&y) {
            return;
        }
        let columns = self.indices(0, lo[0], hi[0]);
        if columns.is_empty() {
            return;
        }
        let rows = self.indices(1, lo[2], hi[2]);
        let [dx, dz] = self.layout.spacing;
        for j in rows {
            for i in columns.clone() {
                out.push(Placement {
                    model: i % self.models,
                    origin: [x + i64::from(i) * dx, y, z + i64::from(j) * dz],
                });
            }
        }
    }

    fn stand(&self, lo: [i64; 2], hi: [i64; 2]) -> Option<Stand> {
        // Base the switch on the query, including origins just outside
        // that can still contribute. A distant isolated row remains exact.
        let [cols, rows] =
            [0, 1].map(|a| self.indices(a, lo[a].saturating_sub(self.reach[a] - 1), hi[a]));
        if u64::from(cols.end.saturating_sub(cols.start))
            * u64::from(rows.end.saturating_sub(rows.start))
            <= 4096
        {
            return None;
        }
        let count = cols.end - cols.start;
        let copies = count / self.models;
        let extra = count % self.models;
        let first = cols.start % self.models;
        let models = (0..self.models.min(count))
            .map(|slot| {
                let id = ((u64::from(first) + u64::from(slot)) % u64::from(self.models)) as u32;
                (id, (copies + u32::from(slot < extra)) as f32 / count as f32)
            })
            .collect();
        let area = (i128::from(hi[0]) - i128::from(lo[0])) as f64
            * (i128::from(hi[1]) - i128::from(lo[1])) as f64;
        Some(Stand {
            per_area: (f64::from(count) * f64::from(rows.end - rows.start) / area) as f32,
            models,
            ground: [self.layout.origin[1] as f64; 2],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossed_edges_keep_the_cycle_at_signed_world_positions() -> Result<()> {
        let spec = Array {
            origin: [-32_000_031, 17, 32_000_019],
            count: [10, 7],
            spacing: [13, 19],
        };
        let grid = Grid::new(&spec, 3)?;
        let mut got = Vec::new();
        for x in 0..=10i64 {
            let ox = spec.origin[0] + x * 13;
            grid.within(
                [ox, 17, spec.origin[2] + 1],
                [ox + 13, 18, spec.origin[2] + 38],
                &mut got,
            );
        }
        assert_eq!(got.len(), 10);
        for (i, p) in got.iter().enumerate() {
            assert_eq!(
                p.origin,
                [spec.origin[0] + 13 * i as i64, 17, spec.origin[2] + 19]
            );
            assert_eq!(p.model, i as u32 % 3);
        }
        grid.within([i64::MIN; 3], [0, 17, i64::MAX], &mut got);
        assert_eq!(got.len(), 10);
        assert!(grid.stand([i64::MIN; 2], [i64::MAX; 2]).is_none());
        assert!(Grid::new(
            &Array {
                spacing: [0, 7],
                ..spec.clone()
            },
            1
        )
        .is_err());
        assert!(Grid::new(
            &Array {
                spacing: [i64::MAX, 7],
                ..spec
            },
            1
        )
        .is_err());
        Ok(())
    }

    #[test]
    fn continental_rows_keep_both_tree_queries_bounded_and_above_the_void() -> Result<()> {
        use voxel_engine::edit::EditGrid;
        use voxel_engine::place::{Composed, FarListLayer, VoxelModel};
        use voxel_engine::source::{RegionClass, VoxelSource};
        struct Void;
        impl VoxelSource for Void {
            fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
                RegionClass::Empty
            }
            fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                0
            }
        }
        let rows = Array {
            origin: [-4_194_304, 32, 0],
            count: [u32::MAX; 2],
            spacing: [16, 16],
        };
        let grid = Grid::new(&rows, 1)?;
        let model = Arc::new(VoxelModel::from_fn([16; 3], 16, |_, _, _| 9));
        let near = Composed::new(Arc::new(Void), vec![model], Arc::new(grid), 16, 5);
        let far = FarListLayer::with_layers(
            Arc::new(Void),
            vec![near.far_layer(0)?.unwrap()],
            EditGrid {
                fine_per_cell: 256.,
                offset: [0.; 3],
            },
        );
        let query = |source: &dyn VoxelSource, at, cell| {
            let mut mats = [0; 64];
            let mask = source.sample_block(at, cell, &mut mats, &mut [0.; 3]);
            assert!(mats.iter().all(|&v| v == 0 || v == 9));
            assert_eq!(source.child_mask(at, 4 * cell) & mask, mask);
            mask
        };
        let full = 0x000f_000f_000f_000fu64;
        assert_eq!(query(&near, [-4_194_304, 0, 0], 1_048_576), full);
        let mask = query(&far, [-16384, 0, 0], 4096);
        assert_ne!(mask, 0);
        assert_eq!(mask & !full, 0);
        assert_eq!(query(&near, [-4_194_304, 0, -4_194_304], 1_048_576), 0);
        assert_eq!(query(&far, [-16384, 0, -16384], 4096), 0);
        Ok(())
    }

    #[test]
    fn very_large_grid_reports_partial_rows_without_expanding_them() -> Result<()> {
        let g = Grid::new(
            &Array {
                origin: [-1, 61, 10],
                count: [u32::MAX; 2],
                spacing: [3, 5],
            },
            3,
        )?;
        assert!(g.stand([2, 10], [17, 20]).is_none());
        let s = g.stand([2, 10], [17, 5010]).unwrap();
        assert_eq!(s.ground, [61.; 2]);
        assert_eq!(s.models, vec![(1, 0.4), (2, 0.4), (0, 0.2)]);
        assert!((s.per_area - 1. / 15.).abs() < 1e-7);
        assert!(g.stand([i64::MIN; 2], [-1, 11]).is_none());
        let copies = g.copies(2, [2, 61, 10], [17, 80, 20]).unwrap();
        assert_eq!(copies.first, [5, 61, 10]);
        assert_eq!(copies.last, [14, 61, 15]);
        assert_eq!(copies.count, [2, 2]);
        assert_eq!(
            g.copies(0, [i64::MIN; 3], [i64::MAX; 3]).unwrap().count,
            [u32::MAX / 3, u32::MAX]
        );
        Ok(())
    }
}
