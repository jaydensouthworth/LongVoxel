//! Mutable, entity-ordered placements over a procedural source.

use super::*;
use std::collections::BTreeMap;
use std::sync::RwLock;

mod far;
pub use far::{FarLayer, FarListLayer};

/// Inclusive world-voxel bounds accepted by the streamer's changed-box API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelBox {
    pub lo: [i64; 3],
    pub hi: [i64; 3],
}

impl VoxelBox {
    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            lo: [0, 1, 2].map(|i| self.lo[i].min(other.lo[i])),
            hi: [0, 1, 2].map(|i| self.hi[i].max(other.hi[i])),
        }
    }
}

const BIN: i64 = 1024; // 64 metres

fn bin(p: Placement) -> [i64; 2] {
    [p.origin[0].div_euclid(BIN), p.origin[2].div_euclid(BIN)]
}

#[derive(Default)]
struct Index {
    by_id: BTreeMap<u64, Placement>,
    users: HashMap<u32, usize>,
    // Dimensions of loaded slots. Removing an outlier should shrink future
    // near and far placement queries without a scan of the other models.
    extents: [BTreeMap<i64, usize>; 3],
    // Ordered axes support ranges spanning many empty kilometres.
    columns: BTreeMap<i64, BTreeMap<i64, BTreeMap<u64, Placement>>>,
}

impl Index {
    fn resize_slot(&mut self, sampler: &mut Composed, slot: usize, size: [i64; 3]) {
        let old = sampler.sizes.get(slot).copied().unwrap_or_default();
        for (a, counts) in self.extents.iter_mut().enumerate() {
            if old[a] == size[a] { continue; }
            if old[a] != 0 {
                let count = counts.get_mut(&old[a]).expect("loaded model size");
                *count -= 1;
                if *count == 0 { counts.remove(&old[a]); }
            }
            if size[a] != 0 {
                *counts.entry(size[a]).or_default() += 1;
            }
            sampler.layers[0].reach[a] = counts.last_key_value().map_or(0, |(&n, _)| n);
        }
    }

    fn visit(&self, min: [i64; 3], max: [i64; 3], mut f: impl FnMut(u64, Placement)) {
        if (0..3).any(|a| min[a] >= max[a]) { return; }
        let range = |a: usize| min[a].div_euclid(BIN)..=(max[a] - 1).div_euclid(BIN);
        for (_, column) in self.columns.range(range(0)) {
            for (_, entries) in column.range(range(2)) {
                for (&id, &p) in entries {
                    if (0..3).all(|a| (min[a]..max[a]).contains(&p.origin[a])) {
                        f(id, p);
                    }
                }
            }
        }
    }

    fn insert(&mut self, id: u64, p: Placement) {
        let [x, z] = bin(p);
        self.columns.entry(x).or_default().entry(z).or_default().insert(id, p);
        self.by_id.insert(id, p);
        *self.users.entry(p.model).or_default() += 1;
    }

    fn remove(&mut self, id: u64) -> Option<Placement> {
        let p = self.by_id.remove(&id)?;
        let count = self.users.get_mut(&p.model).unwrap();
        *count -= 1;
        if *count == 0 { self.users.remove(&p.model); }
        let [x, z] = bin(p);
        let column = self.columns.get_mut(&x).unwrap();
        let entries = column.get_mut(&z).unwrap();
        entries.remove(&id);
        if entries.is_empty() {
            column.remove(&z);
        }
        if column.is_empty() {
            self.columns.remove(&x);
        }
        Some(p)
    }
}

impl Placements for RwLock<Index> {
    fn within(&self, min: [i64; 3], max: [i64; 3], out: &mut Vec<Placement>) {
        let index = self.read().unwrap();
        let mut found = Vec::new();
        index.visit(min, max, |id, p| found.push((id, p)));
        found.sort_unstable_by_key(|&(id, _)| id);
        out.extend(found.into_iter().map(|(_, p)| p));
    }
}

/// The editable list owns its model slots. Only prefab links belonging to the
/// underlying procedural source can enter a world built from this layer.
pub struct ListLayer {
    base: Arc<dyn VoxelSource + Send + Sync>,
    sampler: RwLock<Composed>,
    index: Arc<RwLock<Index>>,
    count: AtomicUsize,
    vacant: OnceLock<Arc<DenseCoverage>>,
}

impl ListLayer {
    pub fn new(base: Arc<dyn VoxelSource + Send + Sync>, block: i64, seed: u64) -> Self {
        let index = Arc::new(RwLock::new(Index::default()));
        Self { base: base.clone(), sampler: RwLock::new(Composed::new(base, Vec::new(), index.clone(), block, seed)), index, count: AtomicUsize::new(0), vacant: OnceLock::new() }
    }

    /// Empty lists are transparent to procedural readers. No sampler or index lock
    /// is needed until the first entity publishes its occupied bounds.
    fn sample<R>(&self, f: impl FnOnce(&dyn VoxelSource) -> R) -> R {
        if self.count.load(Ordering::Acquire) == 0 {
            f(self.base.as_ref())
        } else {
            f(&*self.sampler.read().unwrap())
        }
    }

    /// The highest-ID entity contributing a true voxel at this position.
    pub fn entity_at(&self, voxel: [i64; 3]) -> Option<(u64, u8)> {
        if self.count.load(Ordering::Acquire) == 0 { return None; }
        let sampler = self.sampler.read().unwrap();
        let reach = sampler.layers[0].reach;
        let lo = [0, 1, 2].map(|a| voxel[a].saturating_sub(reach[a] - 1));
        let mut found = None;
        self.index.read().unwrap().visit(lo, voxel.map(|v| v.saturating_add(1)), |id, p| {
            let mat = sampler.hand_models[p.model as usize].model.at([0, 1, 2].map(|a| voxel[a] - p.origin[a]));
            if mat != 0 && found.is_none_or(|(other, _)| id > other) { found = Some((id, mat)); }
        });
        found
    }

    /// Add an asset or a transformed copy. Other slots keep their indices.
    pub fn add_model(&self, model: Arc<VoxelModel>) -> Result<u32> {
        let mut sampler = self.sampler.write().unwrap();
        let slot = u32::try_from(sampler.models.len()).context("too many list models")?;
        self.store(&mut sampler, slot, model)?;
        Ok(slot)
    }

    /// Does any authored entity in this layer still use this model slot?
    pub fn uses_model(&self, slot: u32) -> bool {
        self.index.read().unwrap().users.contains_key(&slot)
    }

    /// Reuse a slot released by all its placements, for example when a tool
    /// previews a succession of nearby rotations of a single object.
    pub fn replace_unused_model(&self, slot: u32, model: Arc<VoxelModel>) -> Result<()> {
        let mut sampler = self.sampler.write().unwrap();
        ensure!((slot as usize) < sampler.models.len(), "unknown list model slot {slot}");
        ensure!(!self.index.read().unwrap().users.contains_key(&slot), "list model slot {slot} is still placed");
        self.store(&mut sampler, slot, model)
    }

    /// Drop a grid and its coarse levels when the last placement goes away.
    /// Keep the slot number for replace_unused_model. An empty slot cannot
    /// be placed again until it has been filled.
    pub fn release_unused_model(&self, slot: u32) -> Result<bool> {
        let mut sampler = self.sampler.write().unwrap();
        let i = slot as usize;
        ensure!(i < sampler.models.len(), "unknown list model slot {slot}");
        let mut index = self.index.write().unwrap();
        if index.users.contains_key(&slot) || sampler.sizes[i] == [0; 3] {
            return Ok(false);
        }
        let vacant = self.vacant.get_or_init(|| Arc::new(DenseCoverage {
            id: fresh_id(),
            model: Arc::new(VoxelModel::from_fn([1; 3], sampler.block, |_, _, _| 0)),
        }));
        index.resize_slot(&mut sampler, i, [0; 3]);
        sampler.sizes[i] = [0; 3];
        sampler.lods[i] = vacant.model.lod.clone();
        sampler.hand_models[i] = vacant.clone();
        sampler.models[i] = vacant.model.clone();
        Ok(true)
    }

    fn store(&self, sampler: &mut Composed, slot: u32, model: Arc<VoxelModel>) -> Result<()> {
        ensure!(model.block == sampler.block, "list model uses {}-voxel blocks, expected {}", model.block, sampler.block);
        let coverage = Arc::new(DenseCoverage { id: fresh_id(), model: model.clone() });
        let i = slot as usize;
        self.index.write().unwrap().resize_slot(sampler, i, model.size);
        if i == sampler.models.len() {
            sampler.sizes.push(model.size);
            sampler.lods.push(model.lod.clone());
            sampler.hand_models.push(coverage);
            sampler.models.push(model);
        } else {
            sampler.sizes[i] = model.size;
            sampler.lods[i] = model.lod.clone();
            sampler.hand_models[i] = coverage;
            sampler.models[i] = model;
        }
        Ok(())
    }

    fn bounds(sampler: &Composed, placement: Placement) -> Result<VoxelBox> {
        let size = sampler.sizes.get(placement.model as usize).context("unknown list model slot")?;
        ensure!(size[0] > 0, "empty list model slot {}", placement.model);
        let mut hi = placement.origin;
        for (corner, &size) in hi.iter_mut().zip(size) {
            *corner = corner.checked_add(size).context("list placement exceeds voxel coordinate range")? - 1;
        }
        Ok(VoxelBox { lo: placement.origin, hi })
    }

    /// Insert a new stable entity ID. A higher ID wins an overlapping voxel.
    pub fn insert(&self, id: u64, placement: Placement) -> Result<VoxelBox> {
        let sampler = self.sampler.write().unwrap();
        let bounds = Self::bounds(&sampler, placement)?;
        let mut index = self.index.write().unwrap();
        ensure!(!index.by_id.contains_key(&id), "list entity {id} already exists");
        index.insert(id, placement);
        self.count.store(index.by_id.len(), Ordering::Release);
        sampler.bump();
        Ok(bounds)
    }

    /// Set an existing entity's corner and model, including a newly rotated slot.
    pub fn move_to(&self, id: u64, placement: Placement) -> Result<(VoxelBox, VoxelBox)> {
        let sampler = self.sampler.write().unwrap();
        let bounds = Self::bounds(&sampler, placement)?;
        let mut index = self.index.write().unwrap();
        let old = *index.by_id.get(&id).with_context(|| format!("unknown list entity {id}"))?;
        let before = Self::bounds(&sampler, old)?;
        if old != placement {
            index.remove(id);
            index.insert(id, placement);
            sampler.bump();
        }
        Ok((before, bounds))
    }

    pub fn remove(&self, id: u64) -> Result<VoxelBox> {
        let sampler = self.sampler.write().unwrap();
        let mut index = self.index.write().unwrap();
        let old = index.remove(id).with_context(|| format!("unknown list entity {id}"))?;
        self.count.store(index.by_id.len(), Ordering::Release);
        sampler.bump();
        Self::bounds(&sampler, old)
    }
}

impl VoxelSource for ListLayer {
    fn allows_dominant_material(&self, o: [i64; 3], size: i64) -> bool {
        self.sample(|source| source.allows_dominant_material(o, size))
    }

    fn instance_block(&self) -> i64 {
        self.base.instance_block()
    }
    fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
        self.base.prefabs()
    }

    fn instance_at(&self, origin: [i64; 3]) -> Option<InstanceRef> {
        if self.count.load(Ordering::Acquire) == 0 { return self.base.instance_at(origin); }
        let sampler = self.sampler.read().unwrap();
        if sampler.over(origin, sampler.block, |list| list.iter().any(|p| sampler.reaches(p, origin, sampler.block))) {
            return None;
        }
        sampler.base.instance_at(origin)
    }

    fn classify(&self, o: [i64; 3], size: i64) -> RegionClass {
        self.sample(|source| source.classify(o, size))
    }
    fn child_mask(&self, o: [i64; 3], size: i64) -> u64 {
        self.sample(|source| source.child_mask(o, size))
    }
    fn kept_empty(&self, o: [i64; 3], size: i64) -> bool {
        self.sample(|source| source.kept_empty(o, size))
    }
    fn keeps_from(&self) -> i64 {
        self.sample(|source| source.keeps_from())
    }
    fn keeps_to(&self) -> i64 {
        self.sample(|source| source.keeps_to())
    }
    fn kept_slots(&self, o: [i64; 3], size: i64) -> u64 {
        self.sample(|source| source.kept_slots(o, size))
    }
    fn buried(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64]) -> u64 {
        self.sample(|source| source.buried(o, cell, mats))
    }
    fn grounded(&self, o: [i64; 3]) -> u64 {
        self.sample(|source| source.grounded(o))
    }
    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], n: &mut [f32; 3]) -> u64 {
        self.sample(|source| source.sample_block(o, cell, mats, n))
    }
}

pub(super) struct DenseCoverage {
    id: usize,
    model: Arc<VoxelModel>,
}

#[derive(Clone, Copy, Default)]
struct Projection {
    // Sum of the counts of occupied lines along each of the three axes.
    lines: usize,
    // Each bit certifies every fine line across the clipped footprint on that axis.
    full_faces: u8,
    palette: LodCell,
}

#[derive(Default)]
struct Projections {
    entries: Vec<(usize, [i64; 3], [i64; 3], Projection)>,
    seen: Vec<bool>,
}

thread_local! {
    static PROJECTIONS: RefCell<Projections> = RefCell::new(Projections::default());
}

impl DenseCoverage {
    fn clipped(&self, at: [i64; 3], cell: i64) -> ([i64; 3], [i64; 3]) {
        (at.map(|v| v.max(0)), [0, 1, 2].map(|a| (at[a] + cell).min(self.model.size[a])))
    }

    pub(super) fn reaches(&self, at: [i64; 3], cell: i64) -> bool {
        let (lo, hi) = self.clipped(at, cell);
        // Coarse masks may conservatively include the model's box. Near a
        // potential prefab link, check the actual voxels touching its block.
        if (0..3).any(|a| lo[a] >= hi[a]) {
            return false;
        }
        if cell > self.model.block {
            return true;
        }
        (lo[2]..hi[2]).any(|z| {
            (lo[1]..hi[1]).any(|y| {
                let start = (lo[0] + self.model.size[0] * (y + self.model.size[1] * z)) as usize;
                self.model.vox[start..start + (hi[0] - lo[0]) as usize].iter().any(|&m| m != 0)
            })
        })
    }

    pub(super) fn coarse(&self, at: [i64; 3], cell: i64, lod: &ModelLod) -> (f32, LodCell, u8) {
        // Whole-model silhouette calibration is for partially covered cells.
        // A ray along every axis meets matter in a fully covered cell.
        // Thinning these cells introduced holes in solid masonry.
        let coverage = |chance: f32| if chance >= 1. { 1. } else { (chance * lod.gain(cell)).min(1.) };
        if cell <= self.model.block && at.iter().all(|v| v.rem_euclid(cell) == 0) {
            let aligned = lod.cell(at, cell);
            if aligned.mats[0] != 0 || aligned.cover == [0; 3] {
                return (coverage(aligned.chance()), aligned, 0);
            }
        }
        // A translated cell can straddle several of the model's aligned cells.
        // Measure only the part actually inside the model. Repeated copies and
        // arbitrarily distant coarse cells reuse the same clipped projection.
        let (lo, hi) = self.clipped(at, cell);
        if (0..3).any(|a| lo[a] >= hi[a]) {
            return (0., LodCell::default(), 0);
        }
        let projection = PROJECTIONS.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.entries.is_empty() {
                cache.entries.resize(256, Default::default());
            }
            let slot = hash3(lo, hash3(hi, self.id as u64)) as usize % cache.entries.len();
            let (id, low, high, value) = cache.entries[slot];
            if id == self.id && lo == low && hi == high {
                return value;
            }
            let value = self.measure(lo, hi, &mut cache.seen);
            cache.entries[slot] = (self.id, lo, hi, value);
            value
        });
        let area = cell as f32 * cell as f32;
        let chance = projection.lines as f32 / (3. * area);
        (coverage(chance), projection.palette, projection.full_faces)
    }

    fn measure(&self, lo: [i64; 3], hi: [i64; 3], seen: &mut Vec<bool>) -> Projection {
        let [dx, dy, dz] = [0, 1, 2].map(|a| (hi[a] - lo[a]) as usize);
        let (xy, yz) = (dx * dy, dy * dz);
        seen.clear();
        seen.resize(xy + yz + dx * dz, false);
        let mut hist = [0f32; 256];
        let mut inside = [0f32; 256];
        for z in 0..dz {
            for y in 0..dy {
                for x in 0..dx {
                    let p = [lo[0] + x as i64, lo[1] + y as i64, lo[2] + z as i64];
                    let m = self.model.at(p);
                    if m == 0 {
                        continue;
                    }
                    seen[x + dx * y] = true;
                    seen[xy + y + dy * z] = true;
                    seen[xy + yz + x + dx * z] = true;
                    inside[m as usize] += 1.;
                    if (0..3).any(|a| {
                        [-1, 1].iter().any(|step| {
                            let mut n = p;
                            n[a] += step;
                            self.model.at(n) == 0
                        })
                    }) {
                        hist[m as usize] += 1.;
                    }
                }
            }
        }
        let counts = [&seen[xy..xy + yz], &seen[xy + yz..], &seen[..xy]]
            .map(|face| face.iter().filter(|&&hit| hit).count());
        let areas = [yz, dx * dz, xy];
        let full_faces = (0..3).fold(0, |mask, axis| mask | (u8::from(counts[axis] == areas[axis]) << axis));
        let lines = counts.iter().sum();
        let (mats, share) = shares(if hist.iter().any(|&n| n > 0.) { &hist } else { &inside });
        Projection { lines, full_faces, palette: LodCell { cover: [0; 3], mats, share } }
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

    fn solid(size: [u32; 3], mat: u8) -> Arc<VoxelModel> {
        Arc::new(VoxelModel::from_fn(size, 16, |_, _, _| mat))
    }

    #[test]
    fn releasing_a_slot_drops_its_grid_and_coarse_levels_and_shrinks_query_reach() {
        let layer = ListLayer::new(Arc::new(Air), 16, 0);
        let reach = || layer.sampler.read().unwrap().layers[0].reach;
        let a = layer.add_model(solid([4, 9, 3], 3)).unwrap();
        let grid = solid([128, 7, 9], 8);
        grid.prepare_lod();
        let model = Arc::downgrade(&grid);
        let lod = Arc::downgrade(&grid.lod);
        let b = layer.add_model(grid).unwrap();
        let c = layer.add_model(solid([128, 7, 6], 11)).unwrap();
        let p = Placement { model: b, origin: [-70, 0, 0] };
        let q = Placement { model: a, origin: [100, 0, 0] };
        layer.insert(1, p).unwrap();
        layer.insert(2, q).unwrap();
        assert!(!layer.release_unused_model(b).unwrap());
        assert_eq!(layer.entity_at([57, 6, 8]), Some((1, 8)));
        assert_eq!(reach(), [128, 9, 9]);
        layer.remove(1).unwrap();
        assert!(layer.release_unused_model(b).unwrap());
        assert_eq!(reach(), [128, 9, 6]);
        assert!(model.upgrade().is_none() && lod.upgrade().is_none());
        assert!(!layer.release_unused_model(b).unwrap());
        assert!(layer.release_unused_model(99).is_err());
        assert!(layer.insert(1, p).is_err());
        assert!(layer.move_to(2, p).is_err());
        layer.replace_unused_model(c, solid([2; 3], 1)).unwrap();
        assert_eq!(reach(), [4, 9, 3]);
        assert_eq!(layer.entity_at([103, 8, 2]), Some((2, 3)));
        layer.replace_unused_model(b, solid([5, 3, 4], 7)).unwrap();
        layer.insert(1, p).unwrap();
        assert_eq!(reach(), [5, 9, 4]);
        assert_eq!(layer.entity_at([-66, 2, 3]), Some((1, 7)));
    }

    #[test]
    fn a_prepared_grid_keeps_its_coarse_levels_across_slot_reuse() {
        let layer = ListLayer::new(Arc::new(Air), 16, 0);
        let first = solid([32, 16, 32], 7);
        let second = solid([32, 16, 32], 9);
        first.prepare_lod();
        let original = first.lod.get().unwrap();
        let slot = layer.add_model(first.clone()).unwrap();
        assert!(std::ptr::eq(layer.sampler.read().unwrap().lod(slot), original));
        layer.replace_unused_model(slot, second).unwrap();
        assert!(!std::ptr::eq(layer.sampler.read().unwrap().lod(slot), original));
        layer.replace_unused_model(slot, first.clone()).unwrap();
        assert!(std::ptr::eq(layer.sampler.read().unwrap().lod(slot), original));
    }

    fn tile(source: &dyn VoxelSource, at: [i64; 3], cell: i64) -> (u64, [u8; 64]) {
        let mut mats = [0; 64];
        let mask = source.sample_block(at, cell, &mut mats, &mut [0.; 3]);
        (mask, mats)
    }

    #[test]
    fn live_edits_affect_exact_bounds_and_keep_procedural_links_and_slots() {
        let base = Composed::new(
            Arc::new(Air),
            vec![solid([16; 3], 4)],
            Arc::new(PlacementList::new([Placement { model: 0, origin: [0; 3] }])),
            16,
            13,
        );
        let layer = ListLayer::new(Arc::new(base), 16, 13);
        let underlying = layer.prefabs().pop().unwrap();
        let link = Some(InstanceRef { prefab: 0, block: [0; 3] });
        let full = solid([5, 2, 3], 9);
        let turned = full.rotated(AxisRotation::from_axes([3, 2, -1]).unwrap()).unwrap();
        let first = layer.add_model(full).unwrap();
        let second = layer.add_model(Arc::new(turned)).unwrap();
        let pos = Placement { model: first, origin: [0; 3] };
        let far = Placement { model: second, origin: [-800_001, 3, 800_000] };
        let here = VoxelBox { lo: [0; 3], hi: [4, 1, 2] };
        let there = VoxelBox { lo: far.origin, hi: [-799_999, 4, 800_004] };
        assert_eq!(layer.instance_at([0; 3]), link);
        assert_eq!(layer.insert(32, pos).unwrap(), here);
        assert!(layer.insert(32, far).is_err());
        assert!(layer.move_to(32, Placement { model: 777, ..far }).is_err());
        assert!(layer.move_to(32, Placement { origin: [i64::MAX; 3], ..far }).is_err());
        assert_eq!(layer.instance_at([0; 3]), None);
        assert_eq!(tile(&layer, [0; 3], 1).1[0], 9);
        assert_eq!(layer.move_to(32, far).unwrap(), (here, there));
        assert_eq!(layer.instance_at([0; 3]), link);
        assert_eq!(tile(&layer, [0; 3], 1).1[0], 4);
        assert_eq!(tile(&layer, [-800_004, 0, 800_000], 1).1[15], 9);
        assert_eq!(layer.remove(32).unwrap(), there);
        assert_eq!(tile(&layer, [-800_004, 0, 800_000], 1).0, 0);
        assert!(layer.remove(32).is_err());
        let table = layer.prefabs();
        assert_eq!(table.len(), 1);
        assert!(Arc::ptr_eq(&underlying, &table[0]));
        assert_eq!(layer.instance_block(), 16);
    }

    #[test]
    fn occupied_slots_cannot_be_replaced_and_free_slots_evict_old_geometry() {
        let list = ListLayer::new(Arc::new(Air), 16, 3);
        let slot = list.add_model(solid([1; 3], 7)).unwrap();
        let p = Placement { model: slot, origin: [3; 3] };
        list.insert(5, p).unwrap();
        list.insert(6, p).unwrap();
        list.remove(5).unwrap();
        assert!(list.replace_unused_model(slot, solid([4; 3], 22)).is_err());
        assert_eq!(list.entity_at([3; 3]), Some((6, 7)));
        list.remove(6).unwrap();
        list.replace_unused_model(slot, solid([4; 3], 22)).unwrap();
        list.insert(5, p).unwrap();
        assert_eq!(list.entity_at([6; 3]), Some((5, 22)));
        let (mask, mats) = tile(&list, [0; 3], 4);
        assert_ne!(mask, 0);
        assert_eq!(mats[mask.trailing_zeros() as usize], 22);
    }

    #[test]
    fn stable_ids_decide_overlap_across_spatial_bins_even_after_reinsertion() {
        let list = ListLayer::new(Arc::new(Air), 16, 7);
        let early = Placement { model: list.add_model(solid([4; 3], 8)).unwrap(), origin: [0; 3] };
        let late = Placement { model: list.add_model(solid([4; 3], 17)).unwrap(), origin: [-1, 0, 0] };
        list.insert(30, late).unwrap();
        list.insert(10, early).unwrap();
        let original = tile(&list, [0; 3], 1);
        assert_eq!(&original.1[..4], &[17, 17, 17, 8]);
        list.remove(10).unwrap();
        list.insert(10, early).unwrap();
        assert_eq!(tile(&list, [0; 3], 1), original);
        let mut found = Vec::new();
        list.index.within([-1, 0, 0], [4, 1, 1], &mut found);
        assert_eq!(found, vec![early, late]);
    }

    #[test]
    fn off_grid_sparse_model_remains_visible_at_each_resolution_and_uses_only_its_material() {
        // Its only occupied voxel is the final world voxel in every block. The
        // beginning of every coarse cell lies before the model's corner.
        let layer = ListLayer::new(Arc::new(Air), 16, 8);
        let slot = layer.add_model(solid([1; 3], 211)).unwrap();
        for cell in [1, 4, 16, 64, 256, 1024, 4096] {
            let size = 4 * cell;
            let corner = [size - 1; 3];
            let p = Placement { model: slot, origin: corner };
            layer.insert(12, p).unwrap();
            let (mask, mats) = tile(&layer, [0; 3], cell);
            assert_eq!(mask, 1u64 << 63, "cell {cell}");
            assert_eq!(mats[63], 211);
            assert_ne!(layer.child_mask([0; 3], size) & (1u64 << 63), 0);
            assert_eq!(layer.classify([0; 3], size), RegionClass::Mixed);
            layer.remove(12).unwrap();
        }
    }

    #[test]
    fn building_a_thousand_placements_in_reverse_and_undoing_a_move_restore_every_tree_byte() {
        use crate::material::{Material, MaterialRegistry};
        use crate::world::{build_world, BuildParams};
        let mut materials = MaterialRegistry::new();
        materials.set(1, "stone", Material::solid([0.5; 3], 0., 0.));
        materials.set(2, "wood", Material::solid([0.1; 3], 0., 0.));
        let build = |layer: &ListLayer| {
            let p = BuildParams { depth: 3, anchor_vox: [0.; 3], gen_angle: 0.15, prefabs: None };
            let world = build_world(layer, &p, &materials);
            assert!(world.prefabs.is_none());
            let nodes = bytemuck::cast_slice::<_, u8>(&world.nodes).to_vec();
            (nodes, world.materials_packed, world.normals_packed)
        };
        let make = || {
            let layer = ListLayer::new(Arc::new(Air), 16, 1);
            layer.add_model(solid([3, 5, 2], 1)).unwrap();
            layer.add_model(solid([4, 2, 5], 2)).unwrap();
            layer
        };
        let placement = |id: u64| {
            let h = mix(id);
            Placement { model: (id % 2) as u32, origin: [h & 31, (h >> 12) & 31, (h >> 24) & 31].map(|v| v as i64) }
        };
        let (first, reverse) = (make(), make());
        for id in 0..1000 {
            first.insert(id, placement(id)).unwrap();
            reverse.insert(999 - id, placement(999 - id)).unwrap();
        }
        let baseline = build(&first);
        assert_eq!(baseline, build(&reverse));
        let old = placement(999);
        first.move_to(999, Placement { origin: [53; 3], ..old }).unwrap();
        assert_ne!(baseline, build(&first));
        first.move_to(999, old).unwrap();
        assert_eq!(baseline, build(&first));
    }

    #[test]
    #[ignore = "CPU timing for the authored placement index"]
    fn time_scattered_insertion() {
        for count in [1_000, 100_000] {
            let layer = ListLayer::new(Arc::new(Air), 16, 4);
            let model = layer.add_model(solid([2, 7, 4], 5)).unwrap();
            let start = std::time::Instant::now();
            for id in 0..count {
                let h = mix(id);
                let origin = [(h & 0xffff) as i64 - 32768, 0, ((h >> 16) & 0xffff) as i64 - 32768];
                layer.insert(id, Placement { model, origin }).unwrap();
            }
            eprintln!("{count} indexed placements in {:.3} ms", start.elapsed().as_secs_f64() * 1000.);
        }
    }

    #[test]
    fn query_crossing_a_memo_square_includes_both_sides() {
        let layer = ListLayer::new(Arc::new(Air), 16, 5);
        let model = layer.add_model(solid([1; 3], 23)).unwrap();
        for (id, x) in [63, 64, -1, 0].into_iter().enumerate() {
            layer.insert(id as u64, Placement { model, origin: [x, 0, 1] }).unwrap();
        }
        for x in [62, -2] {
            let (mask, _) = tile(&layer, [x, 0, 1], 1);
            assert_eq!(mask, 0b110);
        }
    }

    #[test]
    fn clipped_projection_counts_each_occupied_ray_once_and_preserves_material_shares() {
        let model = Arc::new(VoxelModel::from_fn([5, 4, 4], 16, |x, _, _| if x == 4 { 7 } else { 3 }));
        let coverage = DenseCoverage { id: fresh_id(), model };
        let projection = coverage.measure([3, 0, 0], [5, 4, 4], &mut Vec::new());
        assert_eq!(projection.lines, 16 + 8 + 8);
        assert_eq!(projection.palette.mats, [7, 3, 0]);
        assert_ne!(projection.palette.share[1], 0);
    }
}
