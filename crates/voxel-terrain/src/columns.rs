//! Solid terrain up to a surface voxel, then two optional vertical runs.
//! Efficient for relief models, mosaics, extruded plans and height fields.
//! A 4:1 pyramid keeps both conservative bounds and a representative sample.
//! The ordinary LongVoxel tree consumes this through VoxelSource, including
//! picking, editable layers and dynamic refinement.
use anyhow::{ensure, Result};
use rayon::prelude::*;
use voxel_engine::source::{RegionClass, VoxelSource};

/// Heights count voxels. A zero material in a run is an air gap. Base
/// zero omits the solid column. A blank column is empty at every level.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Column {
    pub base: u16,
    pub surface: u8,
    pub first: u8,
    pub first_height: u8,
    pub second: u8,
    pub second_height: u8,
    /// Coarsening selects a column of maximum priority nearest mean height.
    pub priority: u8,
}

impl Column {
    pub fn ground(height: u16, surface: u8) -> Self {
        Self {
            base: height,
            surface,
            ..Self::default()
        }
    }

    pub fn with(mut self, runs: [(u8, u8); 2]) -> Self {
        [
            (self.first_height, self.first),
            (self.second_height, self.second),
        ] = runs;
        self
    }

    #[inline]
    pub fn top(self) -> u32 {
        let base = u32::from(self.base);
        let first = u32::from(self.first_height);
        if self.second != 0 && self.second_height != 0 {
            base + first + u32::from(self.second_height)
        } else if self.first != 0 {
            base + first
        } else {
            base
        }
    }

    /// Material of the highest occupied run intersecting [y, y + step).
    /// Returns zero for air. The bed extends from 0 to base - 1.
    #[inline]
    pub fn sample(self, bed: u8, y: i64, step: i64) -> u8 {
        let lo = y.max(0);
        let hi = y + step;
        if hi <= 0 {
            return 0;
        }
        let base = i64::from(self.base);
        let split = base + i64::from(self.first_height);
        if lo >= split + i64::from(self.second_height) {
            return 0;
        }
        if self.second_height > 0 && hi > split && self.second != 0 {
            return self.second;
        }
        if self.first_height > 0 && lo < split && hi > base && self.first != 0 {
            return self.first;
        }
        if lo >= base {
            0
        } else if hi >= base {
            self.surface
        } else {
            bed
        }
    }
}

#[derive(Clone, Copy)]
struct Summary {
    low: u32,
    high: u32,
    representative: Column,
}

impl From<Column> for Summary {
    fn from(c: Column) -> Self {
        Self {
            low: u32::from(c.base.saturating_sub(1)),
            high: c.top(),
            representative: c,
        }
    }
}

impl Summary {
    fn merge(columns: [Self; 16]) -> Self {
        let mut low = u32::MAX;
        let mut high = 0;
        let mut total = 0;
        let mut priority = 0;
        for c in columns {
            low = low.min(c.low);
            high = high.max(c.high);
            total += c.representative.top();
            priority = priority.max(c.representative.priority);
        }
        // Closest to the mean surface height, restricted to features at
        // maximum priority. A path or a crest can survive reduction.
        let representative = columns
            .into_iter()
            .filter(|c| c.representative.priority == priority)
            .min_by_key(|c| (c.representative.top() * 16).abs_diff(total))
            .unwrap()
            .representative;
        Self {
            low,
            high,
            representative,
        }
    }
}

pub struct Columns {
    side: usize,
    bed: u8,
    base: Vec<Column>,
    levels: Vec<Vec<Summary>>,
}

impl Columns {
    /// Row-major XZ cells in [0,side)². Side must be a power of four
    /// matching the tree. Coordinates outside that square are empty.
    pub fn new(side: usize, bed: u8, base: Vec<Column>) -> Result<Self> {
        ensure!(
            side >= 4
                && side.is_power_of_two()
                && side.trailing_zeros() % 2 == 0
                && side.checked_mul(side) == Some(base.len()),
            "column grid must be square with power-of-four edge"
        );
        ensure!(
            bed != 0 && base.iter().all(|c| c.base == 0 || c.surface != 0),
            "terrain cannot use an empty bed or surface"
        );
        let mut result = Self {
            side,
            bed,
            base,
            levels: Vec::new(),
        };
        let mut size = side;
        while size >= 4 {
            let width = size / 4;
            let prev = result.levels.last();
            let mut level = vec![Column::default().into(); width * width];
            level
                .par_chunks_mut(width)
                .enumerate()
                .for_each(|(z, row)| {
                    for (x, v) in row.iter_mut().enumerate() {
                        let k = (z * size + x) * 4;
                        *v = Summary::merge(std::array::from_fn(|i| {
                            let j = k + i % 4 + i / 4 * size;
                            if let Some(previous) = prev {
                                previous[j]
                            } else {
                                result.base[j].into()
                            }
                        }));
                    }
                });
            result.levels.push(level);
            size = width;
        }
        Ok(result)
    }

    #[inline]
    pub fn get(&self, x: i64, z: i64) -> Option<Column> {
        ((x as usize) < self.side && (z as usize) < self.side)
            .then(|| self.base[z as usize * self.side + x as usize])
    }

    /// Exact material at one fine voxel, including the bed below the
    /// surface. Returns None for air, gaps and coordinates off the grid.
    #[inline]
    pub fn material(&self, [x, y, z]: [i64; 3]) -> Option<u8> {
        if !(0..i64::from(u16::MAX) + 2 * i64::from(u8::MAX)).contains(&y) {
            return None;
        }
        let m = self.get(x, z)?.sample(self.bed, y, 1);
        (m != 0).then_some(m)
    }

    pub fn side(&self) -> usize {
        self.side
    }
    pub fn bytes(&self) -> usize {
        self.side * self.side * std::mem::size_of::<Column>()
            + self
                .levels
                .iter()
                .map(|l| std::mem::size_of_val(l.as_slice()))
                .sum::<usize>()
    }

    #[inline]
    fn summary(&self, x: i64, z: i64, d: i64) -> Summary {
        if x as usize >= self.side || z as usize >= self.side {
            return Column::default().into();
        }
        if d == 1 {
            return self.base[z as usize * self.side + x as usize].into();
        }
        let bits = d.trailing_zeros();
        let level = (bits / 2) as usize;
        if level >= self.levels.len() {
            return self.levels.last().unwrap()[0];
        }
        let width = self.side >> bits;
        self.levels[level - 1][(z as usize >> bits) * width + (x as usize >> bits)]
    }

    #[inline]
    fn bounds(&self, [x, y, z]: [i64; 3], size: i64) -> RegionClass {
        if y + size <= 0
            || x >= self.side as i64
            || z >= self.side as i64
            || x + size <= 0
            || z + size <= 0
        {
            return RegionClass::Empty;
        }
        if x < 0
            || z < 0
            || x + size > self.side as i64
            || z + size > self.side as i64
            || !size.is_positive()
            || x.rem_euclid(size) != 0
            || z.rem_euclid(size) != 0
            || !(size as u64).is_power_of_two()
            || size.trailing_zeros() % 2 != 0
        {
            return RegionClass::Mixed;
        }
        let summary = self.summary(x, z, size);
        if y >= i64::from(summary.high) {
            RegionClass::Empty
        } else if y >= 0 && y + size <= i64::from(summary.low) {
            RegionClass::Solid(self.bed)
        } else {
            RegionClass::Mixed
        }
    }
}

impl VoxelSource for Columns {
    fn classify(&self, origin: [i64; 3], size: i64) -> RegionClass {
        self.bounds(origin, size)
    }
    fn keeps_from(&self) -> i64 {
        4
    }
    fn kept_empty(&self, origin: [i64; 3], size: i64) -> bool {
        self.bounds(origin, size) != RegionClass::Empty
    }

    fn sample_block(
        &self,
        [x, y, z]: [i64; 3],
        cell: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        sample_columns([x, y, z], cell, self.bed, mats, normal, |i, k| {
            self.summary(i, k, cell).representative
        })
    }
}

/// Rasterize a 4×4×4 block from a procedural or cached height field.
/// The callback receives the global XZ origin of each cell, in voxels.
/// At coarser levels it should choose a representative for that footprint.
/// Returns the occupancy mask in VoxelSource order and an averaged normal.
#[inline]
pub fn sample_columns(
    [x, y, z]: [i64; 3],
    cell: i64,
    bed: u8,
    mats: &mut [u8; 64],
    normal: &mut [f32; 3],
    mut column: impl FnMut(i64, i64) -> Column,
) -> u64 {
    let mut mask = 0;
    let mut gradient = [0f32; 2];
    for k in 0..4 {
        for i in 0..4 {
            let c = column(x + i * cell, z + k * cell);
            let h = c.top() as f32;
            gradient[0] += (1.5 - i as f32) * h;
            gradient[1] += (1.5 - k as f32) * h;
            for j in 0..4 {
                let material = c.sample(bed, y + j * cell, cell);
                if material != 0 {
                    let bit = i + 4 * j + 16 * k;
                    mats[bit as usize] = material;
                    mask |= 1 << bit;
                }
            }
        }
    }
    let n = glam::vec3(gradient[0], 20. * cell as f32, gradient[1]).normalize();
    *normal = n.to_array();
    mask
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spans_include_overhangs_and_exact_contacts() -> Result<()> {
        let tree = Column::ground(6, 2).with([(3, 0), (2, 3)]);
        let mut cells = vec![Column::ground(6, 2); 256];
        cells[0] = tree;
        let map = Columns::new(16, 1, cells)?;
        assert_eq!(map.classify([0, 0, 0], 4), RegionClass::Solid(1));
        assert_eq!(map.classify([0, 8, 0], 4), RegionClass::Mixed);
        assert_eq!(map.classify([4, 8, 0], 4), RegionClass::Empty);
        assert_eq!(map.classify([-4, 0, -4], 4), RegionClass::Empty);
        let mut m = [0; 64];
        let occ = map.sample_block([0, 8, 0], 1, &mut m, &mut [0.; 3]);
        assert_eq!(occ, 1 << 4 | 1 << 8);
        assert_eq!(m[4], 3);
        for (y, mat) in [(0, 1), (5, 2), (6, 0), (8, 0), (9, 3), (10, 3), (11, 0)] {
            assert_eq!(map.material([0, y, 0]).unwrap_or(0), mat);
        }
        assert!(map.material([-1, 1, 0]).is_none());
        assert!(map.material([0, i64::MAX, 0]).is_none());
        assert_eq!(tree.sample(1, 6, 3), 0);
        assert_eq!(tree.sample(1, 7, 3), 3);
        assert_eq!(tree.sample(1, 0, 6), 2);
        let from = glam::dvec3(0.5, 15.5, 0.5);
        let hit =
            voxel_engine::ray::cast_surface(&map, from, glam::DVec3::NEG_Y, 15., 1.)?.unwrap();
        assert_eq!(hit.voxel, [0, 10, 0]);
        assert_eq!(hit.distance_m, 4.5);
        Ok(())
    }
    #[test]
    fn procedural_sampler_visits_world_coordinates_once() {
        let mut count = 0;
        let mut mats = [0; 64];
        let mut normal = [0.; 3];
        let mask = sample_columns([-8, 4, 24], 4, 2, &mut mats, &mut normal, |x, z| {
            assert_eq!([x, z], [-8 + count % 4 * 4, 24 + count / 4 * 4]);
            count += 1;
            Column::ground((12 + x) as u16, 3).with([(1, 4), (0, 0)])
        });
        assert_eq!(count, 16);
        assert_eq!(mask.count_ones(), 40);
        assert_eq!(mats[0], 4);
        assert_eq!(mats[1], 3);
        assert_eq!(mats[2], 2);
        assert!(normal[0] < -0.7 && normal[1] > 0.7 && normal[2].abs() < 0.001);
    }
    #[test]
    fn every_cut_is_conservative_and_a_priority_detail_survives() -> Result<()> {
        let mut base = vec![Column::ground(2, 4); 256];
        base[227] = Column {
            priority: 7,
            ..Column::ground(10, 2)
        };
        let map = Columns::new(16, 1, base)?;
        let mut materials = [0; 64];
        map.sample_block([0, 0, 0], 4, &mut materials, &mut [0.; 3]);
        assert!(materials.contains(&2));
        assert_eq!(map.classify([0, 0, 0], 16), RegionClass::Mixed);
        for x in 0..16 {
            for z in 0..16 {
                for y in 0..16 {
                    let m = map.get(x, z).unwrap().sample(1, y, 1);
                    for size in [1, 4, 16] {
                        let origin = [x / size * size, y / size * size, z / size * size];
                        match map.classify(origin, size) {
                            RegionClass::Solid(v) => assert_eq!(m, v),
                            RegionClass::Empty => assert_eq!(m, 0),
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
