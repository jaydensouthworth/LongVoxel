//! The far generator has its own terrain representation. Only writes in
//! the detailed world's coordinate system are projected onto that terrain.
use super::*;

/// Mapping between absolute detailed voxel edges and a coarser tree's
/// source coordinates. Window movement changes neither coordinate system.
#[derive(Clone, Copy)]
pub struct EditGrid {
    pub fine_per_cell: f64,
    /// Coordinates of detailed-world zero in this tree.
    pub offset: [f64; 3],
}

impl EditGrid {
    /// Fine voxels intersecting the half-open tree cube.
    pub(crate) fn fine_box(self, o: [i64; 3], size: i64) -> Bounds {
        let edge = |a: usize, p: i64| (p as f64 - self.offset[a]) * self.fine_per_cell;
        (
            [0, 1, 2].map(|a| edge(a, o[a]).floor() as i64),
            [0, 1, 2].map(|a| (edge(a, o[a] + size).ceil() as i64).saturating_sub(1)),
        )
    }

    /// Tree cells intersecting an inclusive detailed-world edit.
    pub fn tree_box(self, lo: [i64; 3], hi: [i64; 3]) -> Bounds {
        let edge = |a: usize, p: i64| p as f64 / self.fine_per_cell + self.offset[a];
        (
            [0, 1, 2].map(|a| edge(a, lo[a]).floor() as i64),
            [0, 1, 2].map(|a| (edge(a, hi[a].saturating_add(1)).ceil() as i64).saturating_sub(1)),
        )
    }
}

type Bounds = ([i64; 3], [i64; 3]);

impl EditLayer {
    fn uniform_write(&self, (lo, hi): Bounds) -> Option<u8> {
        let volume = (0..3).fold(1u128, |n, a| {
            n.saturating_mul(1 + u128::from(hi[a].abs_diff(lo[a])))
        });
        if volume > self.index[0].len() as u128 * 4096 {
            return None;
        }
        let kl = lo.map(|v| v.div_euclid(CHUNK));
        let kh = hi.map(|v| v.div_euclid(CHUNK));
        let mut written = None;
        for z in kl[2]..=kh[2] {
            for y in kl[1]..=kh[1] {
                for x in kl[0]..=kh[0] {
                    let key = [x, y, z];
                    let chunk = self.chunk(&key)?;
                    let first = [0, 1, 2].map(|a| (lo[a] - key[a] * CHUNK).max(0) as usize);
                    let last = [0, 1, 2].map(|a| (hi[a] - key[a] * CHUNK).min(15) as usize);
                    let xs = (u16::MAX << first[0]) & (u16::MAX >> (15 - last[0]));
                    for z in first[2]..=last[2] {
                        for y in first[1]..=last[1] {
                            let row = y + 16 * z;
                            if chunk.set[row] & xs != xs {
                                return None;
                            }
                            let m = chunk.mat(first[0] + 16 * row);
                            if written.is_some_and(|w| w != m) {
                                return None;
                            }
                            if chunk.mats.uniform().is_none()
                                && (first[0] + 1..=last[0]).any(|x| chunk.mat(x + 16 * row) != m)
                            {
                                return None;
                            }
                            written = Some(m);
                        }
                    }
                }
            }
        }
        written
    }

    fn far_touch(&self, bounds @ (lo, hi): Bounds) -> Touch {
        if self.first_write(bounds, false).is_some() {
            return Touch::Some;
        }
        let mut ops = Vec::new();
        self.ops_in(lo, hi, &mut ops);
        for i in ops.into_iter().rev() {
            let op = &self.ops[i as usize];
            match op.cover(lo, hi) {
                Cover::All => return Touch::All(op.mat),
                Cover::Some => return Touch::Some,
                Cover::None => {}
            }
        }
        Touch::None
    }

    fn far_block(
        &self,
        grid: EditGrid,
        origin: [i64; 3],
        cell: i64,
        mask: &mut u64,
        mats: &mut [u8; 64],
    ) {
        let bounds = grid.fine_box(origin, 4 * cell);
        let indexed = self.indexed_box(bounds, false);
        let mut ops = Vec::new();
        self.ops_in(bounds.0, bounds.1, &mut ops);
        if ops.is_empty() && !indexed {
            return;
        }
        for bit in 0..64 {
            let far = [0, 1, 2].map(|a| origin[a] + ((bit >> (2 * a)) & 3) as i64 * cell);
            let bounds = grid.fine_box(far, cell);
            let mut m = if *mask & (1 << bit) != 0 {
                mats[bit]
            } else {
                0
            };
            for &i in &ops {
                let op = &self.ops[i as usize];
                match op.cover(bounds.0, bounds.1) {
                    Cover::All => m = op.mat,
                    Cover::Some if m == 0 => m = op.mat,
                    _ => {}
                }
            }
            if indexed && self.indexed_box(bounds, false) {
                if m == 0 {
                    m = self.added_in(bounds).unwrap_or(0);
                } else if let Some(written) = self.uniform_write(bounds) {
                    m = written;
                }
            }
            if m == 0 {
                *mask &= !(1 << bit);
            } else {
                *mask |= 1 << bit;
                mats[bit] = m;
            }
        }
    }
}

/// The far source retains its own generated geometry. Authored and play
/// edits have the same conservative occupancy rule as the detailed tree.
pub struct FarEdits {
    pub terrain: Arc<dyn VoxelSource + Send + Sync>,
    pub edits: Arc<SessionVoxels>,
    pub grid: EditGrid,
}

impl FarEdits {
    fn layers<T>(&self, value: T, mut apply: impl FnMut(&EditLayer, T) -> T) -> T {
        let mut value = value;
        for source in self.edits.authored_layers() {
            if source.any.load(Ordering::Acquire) {
                value = source.read(|l| apply(l, value));
            }
        }
        if self.edits.active.load(Ordering::Acquire) & 1 == 0 {
            return value;
        }
        let slot = self.edits.session.read().unwrap();
        match &*slot {
            Some(s) => s.read(|l| apply(l, value)),
            None => value,
        }
    }

    fn touch(&self, o: [i64; 3], size: i64) -> Touch {
        if !self.edits.has_edits() {
            return Touch::None;
        }
        let bounds = self.grid.fine_box(o, size);
        self.layers(Touch::None, |l, state| match l.far_touch(bounds) {
            Touch::None => state,
            hit => hit,
        })
    }

    /// The far terrain can omit buried rock. Expose it along the surface
    /// of an excavation, as the detailed tree does.
    fn beside_edit(&self, o: [i64; 3], size: i64) -> bool {
        self.touch(o.map(|v| v - 1), size + 2) != Touch::None
    }
}

impl VoxelSource for FarEdits {
    fn allows_dominant_material(&self, o: [i64; 3], size: i64) -> bool {
        self.terrain.allows_dominant_material(o, size) && self.touch(o, size) == Touch::None
    }

    fn classify(&self, o: [i64; 3], size: i64) -> RegionClass {
        match self.touch(o, size) {
            Touch::None => match self.terrain.classify(o, size) {
                RegionClass::Empty if self.beside_edit(o, size) => RegionClass::Mixed,
                class => class,
            },
            Touch::All(0) => RegionClass::Empty,
            Touch::All(m) => RegionClass::Solid(m),
            Touch::Some => RegionClass::Mixed,
        }
    }

    fn child_mask(&self, o: [i64; 3], size: i64) -> u64 {
        let mut candidates = self.terrain.child_mask(o, size);
        if !self.edits.has_edits() || !self.beside_edit(o, size) {
            return candidates;
        }
        // Reopening every child of a touched parent can expose terrain
        // outside the notified region. Only add children beside a write.
        let child = size / 4;
        if child == 0 { return candidates; }
        let mut missing = !candidates;
        while missing != 0 {
            let bit = missing.trailing_zeros();
            missing &= missing - 1;
            let at = [0, 1, 2].map(|a| o[a] + i64::from((bit >> (2 * a)) & 3) * child);
            if self.beside_edit(at, child) { candidates |= 1 << bit; }
        }
        candidates
    }

    fn sample_block(
        &self,
        o: [i64; 3],
        cell: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        let mut mask = self.terrain.sample_block(o, cell, mats, normal);
        if !self.edits.has_edits() {
            return mask;
        }
        if self.beside_edit(o, 4 * cell) {
            let mut under = [0; 64];
            let mut exposed = self.terrain.buried(o, cell, &mut under) & !mask;
            while exposed != 0 {
                let bit = exposed.trailing_zeros() as usize;
                exposed &= exposed - 1;
                let at = [0, 1, 2].map(|a| o[a] + ((bit >> (2 * a)) & 3) as i64 * cell);
                if self.beside_edit(at, cell) {
                    mask |= 1 << bit;
                    mats[bit] = under[bit];
                }
            }
        }
        self.layers(mask, |layer, mut mask| {
            layer.far_block(self.grid, o, cell, &mut mask, mats);
            mask
        })
    }

    fn instance_block(&self) -> i64 {
        self.terrain.instance_block()
    }
    fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
        self.terrain.prefabs()
    }
    fn instance_at(&self, o: [i64; 3]) -> Option<InstanceRef> {
        let block = self.instance_block();
        if block <= 0 || self.touch(o, block) != Touch::None {
            return None;
        }
        self.terrain.instance_at(o)
    }
    fn kept_empty(&self, o: [i64; 3], size: i64) -> bool {
        self.terrain.kept_empty(o, size)
    }
    fn kept_slots(&self, o: [i64; 3], size: i64) -> u64 {
        self.terrain.kept_slots(o, size)
    }
    fn keeps_from(&self) -> i64 {
        self.terrain.keeps_from()
    }
    fn keeps_to(&self) -> i64 {
        self.terrain.keeps_to()
    }
    fn grounded(&self, o: [i64; 3]) -> u64 {
        let ground = self.terrain.grounded(o);
        if ground == 0 || !self.edits.has_edits() {
            return ground;
        }
        self.layers(ground, |layer, mut mask| {
            let mut bits = mask;
            while bits != 0 {
                let bit = bits.trailing_zeros();
                bits &= bits - 1;
                let p = [0, 1, 2].map(|a| o[a] + ((bit >> (2 * a)) & 3) as i64);
                if let Touch::All(_) = layer.far_touch(self.grid.fine_box(p, 1)) {
                    mask &= !(1 << bit);
                }
            }
            mask
        })
    }
    fn buried(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64]) -> u64 {
        let mask = self.terrain.buried(o, cell, mats);
        if mask == 0 || !self.edits.has_edits() {
            return mask;
        }
        self.layers(mask, |layer, mut mask| {
            layer.far_block(self.grid, o, cell, &mut mask, mats);
            mask
        }) & mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Constant(u8);
    impl VoxelSource for Constant {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            if self.0 == 0 {
                RegionClass::Empty
            } else {
                RegionClass::Solid(self.0)
            }
        }
        fn sample_block(&self, _: [i64; 3], _: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            *mats = [self.0; 64];
            if self.0 == 0 {
                0
            } else {
                u64::MAX
            }
        }
    }

    fn material(far: &FarEdits, o: [i64; 3], cell: i64) -> u8 {
        let mut mats = [0; 64];
        if far.sample_block(o, cell, &mut mats, &mut [0.0; 3]) & 1 == 0 {
            0
        } else {
            mats[0]
        }
    }

    #[test]
    fn far_terrain_and_both_edit_layers_are_sampled_at_signed_world_positions() {
        let grid = EditGrid {
            fine_per_cell: 256.0,
            offset: [1000.25, 0.0, 1000.25],
        };
        let edits = Arc::new(SessionVoxels::new(Arc::new(Constant(9))));
        let far = FarEdits {
            terrain: Arc::new(Constant(0)),
            grid,
            edits: edits.clone(),
        };
        for x in [-200_000, 200_000] {
            let pos = [x, 34, -31];
            let (lo, hi) = grid.fine_box(pos, 1);
            assert_eq!(grid.tree_box(lo, hi), (pos, pos));
            let top = Shape::Box {
                lo,
                hi: [hi[0], hi[1] + 1024, hi[2]],
            };
            edits.edits().edit(|l| l.fill(top, 5));
            assert_eq!(far.classify(pos, 1), RegionClass::Solid(5));
            assert_eq!(material(&far, pos, 1), 5);
            assert_eq!(material(&far, [x + 1, 34, -31], 1), 0);
            edits.begin();
            let retired = edits.edits();
            retired.edit(|l| l.fill(top, 0));
            assert_eq!(material(&far, pos, 1), 0);
            edits.end();
            retired.edit(|l| l.fill(top, 7));
            assert_eq!(material(&far, pos, 1), 5);
        }
    }

    #[test]
    fn only_the_one_cell_boundary_of_an_edit_reveals_buried_far_terrain() {
        struct Buried;
        impl VoxelSource for Buried {
            fn classify(&self, _: [i64; 3], _: i64) -> RegionClass { RegionClass::Empty }
            fn child_mask(&self, _: [i64; 3], _: i64) -> u64 { 0 }
            fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 { 0 }
            fn buried(&self, _: [i64; 3], _: i64, mats: &mut [u8; 64]) -> u64 { *mats = [2; 64]; u64::MAX }
        }
        let edits = Arc::new(SessionVoxels::new(Arc::new(Constant(0))));
        edits.edits().edit(|l| l.set([1,1,1], 0));
        let far = FarEdits {
            terrain: Arc::new(Buried), edits,
            grid: EditGrid { fine_per_cell: 256.0, offset: [0.;3] },
        };
        let mask = far.sample_block([0;3], 1, &mut [0;64], &mut [0.;3]);
        let mut expected = 0;
        for z in 0..=1 {
            for y in 0..=1 {
                for x in 0..=1 { expected |= 1 << (x+4*y+16*z); }
            }
        }
        assert_eq!(mask, expected);
        assert_eq!(far.child_mask([0;3], 4), expected);
        assert_eq!(far.classify([2,0,0], 16), RegionClass::Empty);
    }

    #[test]
    fn fractional_far_cells_conserve_sparse_additions_and_complete_repaints() {
        let grid = EditGrid {
            fine_per_cell: 3.25,
            offset: [0.5, 0.0, -0.5],
        };
        let edits = Arc::new(SessionVoxels::new(Arc::new(Constant(0))));
        let far = FarEdits {
            terrain: Arc::new(Constant(0)),
            grid,
            edits: edits.clone(),
        };
        let cell = [-5, 11, 3];
        let (lo, hi) = grid.fine_box(cell, 1);
        let painted = FarEdits {
            terrain: Arc::new(Constant(2)),
            grid,
            edits: edits.clone(),
        };
        edits.edits().edit(|l| l.set(hi, 7));
        assert_eq!(material(&far, cell, 1), 7);
        assert_eq!(material(&far, [cell[0] - 1, cell[1], cell[2]], 1), 0);
        assert_eq!(material(&painted, cell, 1), 2);
        for m in [8, 0] {
            edits.edits().edit(|l| {
                for z in lo[2]..=hi[2] {
                    for y in lo[1]..=hi[1] {
                        for x in lo[0]..=hi[0] {
                            l.set([x, y, z], m);
                        }
                    }
                }
            });
            assert_eq!(material(&painted, cell, 1), m);
        }
    }
}
