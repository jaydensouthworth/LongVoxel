//! Editable and repeated models in a second voxel grid, over its own terrain.
use super::*;
use crate::edit::EditGrid;
mod faces;
use faces::Footprint;
mod rows;
pub use rows::FarLayer;
use rows::Source;

/// Projects just the model rows of each list. The lists retain ownership
/// of their assets and mutations. Later lists cover earlier ones.
pub struct FarListLayer {
    base: Arc<dyn VoxelSource + Send + Sync>,
    layers: Vec<FarLayer>,
    grid: EditGrid,
}

impl FarListLayer {
    pub fn new(
        base: Arc<dyn VoxelSource + Send + Sync>,
        lists: Vec<Arc<ListLayer>>,
        grid: EditGrid,
    ) -> Self {
        Self::with_layers(base, lists.into_iter().map(FarLayer::list).collect(), grid)
    }

    /// Project procedural and editable layers in their authored order.
    pub fn with_layers(
        base: Arc<dyn VoxelSource + Send + Sync>,
        layers: Vec<FarLayer>,
        grid: EditGrid,
    ) -> Self {
        Self { base, layers, grid }
    }

    /// Take one stable snapshot of a list for a whole source query. The
    /// same sparse index and stable entity order are used by the near view.
    fn placements(
        &self,
        layer: &FarLayer,
        o: [i64; 3],
        size: i64,
        sample: bool,
        mut visit: impl FnMut(&Composed, Placement, VoxelBox, u64),
    ) {
        if layer.empty() {
            return;
        }
        let (lo, hi) = self.grid.fine_box(o, size);
        let side = (0..3).map(|a| hi[a] - lo[a] + 1).max().unwrap();
        let guard;
        let sampler: &Composed = match &layer.0 {
            Source::List(list) => {
                guard = list.sampler.read().unwrap();
                &guard
            }
            Source::Repeated(rule) => {
                if rule.stand_of(&rule.layers[0], lo, side).is_some() {
                    self.rows(rule, o, size, sample, visit);
                    return;
                }
                rule
            }
        };
        sampler.over(lo, side, |rows| {
            for &p in rows {
                let dims = sampler.sizes[p.model as usize];
                let last = [0, 1, 2].map(|a| p.origin[a] + dims[a] - 1);
                if (0..3).all(|a| p.origin[a] <= hi[a] && lo[a] <= last[a]) {
                    let (lo, hi) = self.grid.tree_box(p.origin, last);
                    visit(sampler, p, VoxelBox { lo, hi }, 1);
                }
            }
        });
    }

    fn overlaps(&self, o: [i64; 3], size: i64) -> bool {
        self.layers.iter().any(|layer| {
            let mut found = false;
            self.placements(layer, o, size, false, |_, _, _, _| found = true);
            found
        })
    }

    fn block_cells(
        o: [i64; 3],
        cell: i64,
        bounds: VoxelBox,
        mut visit: impl FnMut(usize, [i64; 3]),
    ) {
        let relative = |p: [i64; 3]| [0, 1, 2].map(|a| (p[a] - o[a]).div_euclid(cell).clamp(0, 3));
        let lo = relative(bounds.lo);
        let hi = relative(bounds.hi);
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    let at = [o[0] + x * cell, o[1] + y * cell, o[2] + z * cell];
                    visit((x + 4 * y + 16 * z) as usize, at);
                }
            }
        }
    }
}

impl VoxelSource for FarListLayer {
    fn allows_dominant_material(&self, o: [i64; 3], size: i64) -> bool {
        self.base.allows_dominant_material(o, size) && !self.overlaps(o, size)
    }

    fn classify(&self, o: [i64; 3], size: i64) -> RegionClass {
        let base = self.base.classify(o, size);
        if base != RegionClass::Mixed && self.overlaps(o, size) {
            RegionClass::Mixed
        } else {
            base
        }
    }

    fn child_mask(&self, o: [i64; 3], size: i64) -> u64 {
        let mut mask = self.base.child_mask(o, size);
        for layer in &self.layers {
            if mask == u64::MAX {
                break;
            }
            self.placements(layer, o, size, false, |_, _, bounds, _| {
                Self::block_cells(o, size / 4, bounds, |bit, _| mask |= 1u64 << bit);
            });
        }
        mask
    }

    fn sample_block(
        &self,
        o: [i64; 3],
        cell: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        let mut mask = self.base.sample_block(o, cell, mats, normal);
        let width = self.grid.fine_per_cell * cell as f64;
        if self.layers.iter().all(FarLayer::empty) {
            return mask;
        }
        faces::SCRATCH.with_borrow_mut(|scratch| {
            let mut fallback = None;
            for layer in &self.layers {
                let mut likeliest = (0f32, 0, 0);
                let mut landed = 0u64;
                self.placements(layer, o, 4 * cell, true, |sampler, p, bounds, count| {
                    let model = &sampler.hand_models[p.model as usize];
                    let salt = sampler.seed ^ mix(hash3(p.origin, 0x51AB));
                    Self::block_cells(o, cell, bounds, |bit, at| {
                        let edge = [0, 1, 2].map(|a| {
                            (at[a] as f64 - self.grid.offset[a]) * self.grid.fine_per_cell
                        });
                        let local = [0, 1, 2].map(|a| edge[a] - p.origin[a] as f64);
                        let key = edge.map(|v| v.floor() as i64);
                        let whole = width.fract() == 0. && edge.iter().all(|v| v.fract() == 0.);
                        if whole && width == 1. {
                            let mat = model.model.at(local.map(|v| v as i64));
                            if mat != 0 {
                                mask |= 1u64 << bit;
                                mats[bit] = mat;
                            }
                            return;
                        }
                        let size = width as i64;
                        let lod = sampler.lod(p.model);
                        let (chance, palette, full_faces) = if whole
                            && size.is_positive()
                            && size.count_ones() == 1
                            && size.trailing_zeros() % 2 == 0
                        {
                            model.coarse(local.map(|v| v as i64), size, lod)
                        } else {
                            model.fractional(local, width)
                        };
                        if chance == 0. || palette.mats[0] == 0 {
                            return;
                        }
                        // Probability of at least one hit among equivalent
                        // copies. Use log1p so a single tiny coverage does
                        // not round to zero before multiplying by the count.
                        let chance = if count == 1 || chance >= 1. {
                            chance
                        } else {
                            -((-chance).ln_1p() * count as f32).exp_m1()
                        };
                        let scale = if whole { size as u64 } else { width.to_bits() };
                        let roll = hash3(key, salt ^ scale);
                        let mat = palette.pick(unit(mix(roll)));
                        let mut occupied = unit(roll) < chance;
                        if !occupied {
                            if chance > likeliest.0 {
                                likeliest = (chance, bit, mat);
                            }
                            if width > model.model.block as f64
                                && full_faces != 0
                                && landed & (1u64 << bit) == 0
                            {
                                occupied = scratch.add(
                                    bit,
                                    Footprint {
                                        mat,
                                        full_faces,
                                        lo: local.map(|v| (-v).clamp(0., width)),
                                        hi: [0, 1, 2].map(|a| {
                                            (model.model.size[a] as f64 - local[a]).clamp(0., width)
                                        }),
                                    },
                                    width,
                                );
                            }
                        }
                        if occupied {
                            // A later placement list can cover this material again.
                            scratch.clear(bit);
                            mask |= 1u64 << bit;
                            mats[bit] = mat;
                            landed |= 1u64 << bit;
                        }
                    });
                });
                if fallback.is_none() && likeliest.0 > 0. {
                    fallback = Some((likeliest.1, likeliest.2));
                }
            }
            scratch.fill(width, &mut mask, mats);
            // Retain a representative for fine geometry that missed every
            // coarse sample. A completely empty block would never be refined.
            if mask == 0 {
                if let Some((bit, mat)) = fallback {
                    mask = 1u64 << bit;
                    mats[bit] = mat;
                }
            }
        });
        mask
    }

    fn instance_block(&self) -> i64 {
        self.base.instance_block()
    }
    fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
        self.base.prefabs()
    }
    fn instance_at(&self, o: [i64; 3]) -> Option<InstanceRef> {
        let size = self.base.instance_block();
        if size <= 0 || self.overlaps(o, size) {
            None
        } else {
            self.base.instance_at(o)
        }
    }
    fn kept_empty(&self, o: [i64; 3], size: i64) -> bool {
        self.base.kept_empty(o, size)
    }
    fn kept_slots(&self, o: [i64; 3], size: i64) -> u64 {
        self.base.kept_slots(o, size)
    }
    fn keeps_from(&self) -> i64 {
        self.base.keeps_from()
    }
    fn keeps_to(&self) -> i64 {
        self.base.keeps_to()
    }
    fn grounded(&self, o: [i64; 3]) -> u64 {
        self.base.grounded(o)
    }
    fn buried(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64]) -> u64 {
        self.base.buried(o, cell, mats)
    }
}

type FractionKey = (usize, [u64; 3], [u64; 3]);
#[derive(Default)]
struct FractionalCoverage {
    seen: Vec<bool>,
    entries: Vec<(FractionKey, f64, LodCell, u8)>,
}
thread_local! { static FRACTIONAL: RefCell<FractionalCoverage> = RefCell::default(); }

impl DenseCoverage {
    /// Exact projected area of the intersecting fine voxels, weighting the
    /// fractional first and last columns on each of the three silhouettes.
    fn fractional(&self, local: [f64; 3], width: f64) -> (f32, LodCell, u8) {
        let low = local.map(|v| v.max(0.));
        let high = [0, 1, 2].map(|a| (local[a] + width).min(self.model.size[a] as f64));
        if (0..3).any(|a| low[a] >= high[a]) {
            return (0., LodCell::default(), 0);
        }
        let key = (self.id, low.map(f64::to_bits), high.map(f64::to_bits));
        let (area, palette, faces) = FRACTIONAL.with(|memo| {
            let mut memo = memo.borrow_mut();
            if memo.entries.is_empty() {
                memo.entries.resize(256, Default::default());
            }
            let bits = |a: [u64; 3]| a.map(|v| v as i64);
            let slot = hash3(bits(key.1), hash3(bits(key.2), self.id as u64)) as usize
                % memo.entries.len();
            let (old, area, palette, faces) = memo.entries[slot];
            if old == key {
                return (area, palette, faces);
            }
            let lo = low.map(|v| v.floor() as i64);
            let hi = high.map(|v| v.ceil() as i64);
            let projection = self.measure(lo, hi, &mut memo.seen);
            let weight =
                |axis: usize, v: i64| high[axis].min(v as f64 + 1.) - low[axis].max(v as f64);
            let mut area = 0.;
            let mut i = 0;
            for [u, v] in [[0, 1], [1, 2], [0, 2]] {
                for y in lo[v]..hi[v] {
                    for x in lo[u]..hi[u] {
                        if memo.seen[i] {
                            area += weight(u, x) * weight(v, y);
                        }
                        i += 1;
                    }
                }
            }
            memo.entries[slot] = (key, area, projection.palette, projection.full_faces);
            (area, projection.palette, projection.full_faces)
        });
        ((area / (3. * width * width)).min(1.) as f32, palette, faces)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Air;
    impl VoxelSource for Air {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            RegionClass::Empty
        }
        fn child_mask(&self, _: [i64; 3], _: i64) -> u64 {
            0
        }
        fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            0
        }
    }

    struct FarGround;
    impl VoxelSource for FarGround {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            RegionClass::Mixed
        }
        fn sample_block(&self, _: [i64; 3], _: i64, mats: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            mats[63] = 12;
            1 << 63
        }
    }

    fn tile(src: &dyn VoxelSource, o: [i64; 3], cell: i64) -> (u64, [u8; 64]) {
        let mut mats = [0; 64];
        let mask = src.sample_block(o, cell, &mut mats, &mut [0.; 3]);
        (mask, mats)
    }

    #[test]
    fn signed_landmarks_match_near_model_lod_and_follow_rotation_and_moves() {
        let list = Arc::new(ListLayer::new(Arc::new(Air), 16, 71));
        let asset = VoxelModel::from_fn([25, 17, 12], 16, |x, y, z| {
            if x < 8 {
                3
            } else if z < 5 || y == 16 {
                7
            } else {
                0
            }
        })
        .with_pivot([18., 2., -3.])
        .unwrap();
        let turned = asset
            .rotated(AxisRotation::from_axes([3, 2, -1]).unwrap())
            .unwrap();
        let pivot = turned.grid().pivot.map(|v| v as i64);
        let slot = list.add_model(Arc::new(turned)).unwrap();
        let grid = EditGrid {
            fine_per_cell: 4.,
            offset: [-31., 9., 27.],
        };
        let far = FarListLayer::new(Arc::new(Air), vec![list.clone()], grid);
        for (id, sign) in [(49, -1), (7, 1)] {
            let anchor = [sign * 204_800 * 16 + 3, 515, -204_803 * 16 + 1];
            let p = Placement {
                model: slot,
                origin: [0, 1, 2].map(|a| anchor[a] - pivot[a]),
            };
            list.insert(id, p).unwrap();
            let (near, _) = grid.tree_box(p.origin, p.origin);
            let far_origin = near.map(|v| v.div_euclid(4) * 4);
            let mut used = [false; 256];
            for z in -1..=2 {
                for y in -1..=2 {
                    for x in -1..=2 {
                        let o = [
                            far_origin[0] + 4 * x,
                            far_origin[1] + 4 * y,
                            far_origin[2] + 4 * z,
                        ];
                        let (fine, _) = grid.fine_box(o, 4);
                        let sampled = tile(&far, o, 1);
                        assert_eq!(
                            sampled,
                            tile(list.as_ref(), fine, 4),
                            "signed position {anchor:?}, block {o:?}"
                        );
                        for m in sampled.1 {
                            used[m as usize] = true;
                        }
                        if sampled.0 != 0 {
                            assert_ne!(far.classify(o, 4), RegionClass::Empty);
                            assert_eq!(far.child_mask(o, 4) & sampled.0, sampled.0);
                        }
                    }
                }
            }
            assert!(used[3] && used[7]);
            list.move_to(
                id,
                Placement {
                    origin: p.origin.map(|v| v + 4096),
                    ..p
                },
            )
            .unwrap();
            assert_eq!(tile(&far, far_origin, 4).0, 0);
            list.remove(id).unwrap();
        }
    }

    #[test]
    fn adjoining_panels_cover_a_far_cell_face_for_every_sample_seed() {
        let grid = EditGrid {
            fine_per_cell: 64.,
            offset: [0.; 3],
        };
        let panel = Arc::new(VoxelModel::from_fn([1, 16, 16], 16, |_, _, _| 7));
        for seed in 0..16 {
            let lists = [seed, seed + 16].map(|s| Arc::new(ListLayer::new(Arc::new(Air), 16, s)));
            let slots = lists
                .each_ref()
                .map(|list| list.add_model(panel.clone()).unwrap());
            for (side, x) in [-6_553_600, 6_553_600].into_iter().enumerate() {
                for y in 0..4 {
                    for z in 0..4 {
                        let id = (side * 16) as u64 + (4 * y + z) as u64;
                        // Adjacent pieces may live on different authored layers.
                        let layer = (z % 2) as usize;
                        lists[layer]
                            .insert(
                                id,
                                Placement {
                                    model: slots[layer],
                                    origin: [x, y * 16, z * 16],
                                },
                            )
                            .unwrap();
                    }
                }
            }
            // The ground occupies a different cell, so even the old fallback
            // that keeps one cell in an empty block cannot supply the facade.
            let far = FarListLayer::new(Arc::new(FarGround), Vec::from(lists), grid);
            for x in [-102_400, 102_400] {
                let (mask, materials) = tile(&far, [x, 0, 0], 1);
                assert_eq!(mask, 1u64 | (1 << 63), "seed {seed}, signed far cell {x}");
                assert_eq!(materials[0], 7);
                assert_eq!(materials[63], 12);
            }
        }
    }

    #[test]
    fn fractional_grid_clips_silhouettes_and_never_imports_the_near_ground() {
        let model = Arc::new(VoxelModel::from_fn([5, 4, 2], 16, |x, _, _| {
            if x < 2 {
                11
            } else {
                0
            }
        }));
        let coverage = DenseCoverage {
            id: fresh_id(),
            model: model.clone(),
        };
        // This cube intersects a 0.5 × 2 × 1.5 piece of solid. Its three
        // orthogonal silhouettes are 1, 3 and 0.75 fine square voxels.
        let (chance, palette, _) = coverage.fractional([1.5, 0., 0.5], 2.);
        assert_eq!(chance, 4.75 / 12.);
        assert_eq!(palette.mats[0], 11);
        let list = Arc::new(ListLayer::new(Arc::new(FarGround), 16, 5));
        let slot = list.add_model(model).unwrap();
        let grid = EditGrid {
            fine_per_cell: 2.5,
            offset: [-0.5, 0.25, -3.25],
        };
        let empty = FarListLayer::new(Arc::new(Air), vec![list.clone()], grid);
        let with_ground = FarListLayer::new(Arc::new(FarGround), vec![list.clone()], grid);
        let p = Placement {
            model: slot,
            origin: [-3_276_803, 18, -8],
        };
        let (at, _) = grid.tree_box(p.origin, p.origin);
        assert_eq!(tile(&empty, at, 1).0, 0);
        let before = tile(&with_ground, at, 1);
        list.insert(5, p).unwrap();
        let after = tile(&empty, at, 1);
        assert_ne!(after.0, 0);
        assert!(after.1.iter().all(|&m| m == 0 || m == 11));
        let composite = tile(&with_ground, at, 1);
        assert_eq!(composite.0 & before.0, before.0);
        assert_eq!(composite.1[63], 12);
        list.remove(5).unwrap();
        assert_eq!(tile(&with_ground, at, 1), before);
    }
}
