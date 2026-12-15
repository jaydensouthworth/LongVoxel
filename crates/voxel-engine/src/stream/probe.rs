//! Empty slots that a source can fill at other resolutions. Cache the
//! exact decisions of an earlier probe to avoid rebuilding a full subtree
//! every time the camera moves a ring through a large empty volume.

use super::{
    aabb_dist, build_node, BNode, BuildParams, Key, KeyHasher, Kind, MaterialRegistry, Task, VoxelSource,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The source's answer to `VoxelSource::kept_slots` and the resolutions
/// already tried in each of those empty slots. A moving boundary can
/// cross the same node over many planning passes.
#[derive(Clone, Copy, Default)]
pub(super) struct Slots {
    pub(super) kept: u64,
    // Uniform cuts, one mask per cell size. Mixed cuts are recorded
    // separately: a slot can gain a branch as a ring moves within it.
    pub(super) empty: [u64; 4],
}

impl Slots {
    fn levels(&self, bit: u64) -> u32 {
        self.empty.iter().enumerate().fold(0, |mask, (level, empty)| {
            mask | (u32::from(empty & bit != 0) << level)
        })
    }

    fn uniform(&self, bit: u64) -> Option<ProbeCut> {
        let level = self.empty.iter().position(|bits| bits & bit != 0)?;
        Some(ProbeCut::Uniform((1 << (2 * level)) as f64))
    }

    /// On the return trip both sides of a moving boundary may already
    /// have been sampled across the *whole* slot. A cell of size s is
    /// possible only if its parent can split (near <= 4s) and its own
    /// block can stop (far > s, or s is a true voxel).
    fn covered(&self, bit: u64, near: f64, far: f64, slot_cell: f64) -> bool {
        if near > slot_cell {
            return false;
        }
        let mut cell = 1.;
        for empty in self.empty {
            if cell >= slot_cell || (cell > 1. && cell >= far) {
                return true;
            }
            if near <= 4. * cell && empty & bit == 0 {
                return false;
            }
            cell *= 4.;
        }
        // A larger level is outside these masks.
        cell >= slot_cell || cell >= far
    }
}

/// Level of a subtree in which *all* leaves would be sampled with
/// the same cell size. A true voxel is the smallest possible cell.
pub(super) fn uniform_cut(near: f64, far: f64, slot_cell: f64) -> Option<usize> {
    for (i, cell) in [1., 4., 16., 64.].into_iter().enumerate() {
        if cell >= slot_cell {
            break;
        }
        // For a single split the parent alone chooses to subdivide,
        // from its nearest point. Every child then stops (at size 4,
        // or because even the nearest child is too far to split).
        // Deeper cuts must guarantee that *all* parents subdivide.
        let split = if 4. * cell == slot_cell { near } else { far };
        if (i == 0 || cell < near) && split <= 4. * cell {
            return Some(i);
        }
    }
    None
}

type KeyPart<T> = Mutex<HashMap<Key, T, std::hash::BuildHasherDefault<KeyHasher>>>;
const PARTS: usize = 64;

struct KeyCache<T> {
    parts: [KeyPart<T>; PARTS],
}

impl<T> KeyCache<T> {
    fn new() -> Self {
        Self { parts: std::array::from_fn(|_| Default::default()) }
    }

    fn part(&self, key: Key) -> &KeyPart<T> {
        use std::hash::{Hash, Hasher};
        let mut h = KeyHasher::default();
        key.hash(&mut h);
        &self.parts[(h.finish() >> 20) as usize % PARTS]
    }
}

/// Where a complete probe came back empty. For a mixed cut the
/// position matters. A uniform cut is specified by the size of its cells.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum ProbeCut {
    At { anchor: [f64; 3], angle: f64 },
    // Continuity checks can be sent to a particular level, even
    // where the distance rule would resolve to smaller cells.
    Limited { anchor: [f64; 3], angle: f64, floor: i64 },
    Uniform(f64),
}

impl ProbeCut {
    pub(super) fn floor(task: &Task) -> i64 {
        // Levels count subdivisions below the root. The cell size of
        // the root itself is size/4. An unlimited task can reach voxels.
        let shift = 2 * (task.levels.min(30) + 1);
        (task.key.size >> shift).max(1)
    }

    fn new(anchor: [f64; 3], angle: f64, floor: i64) -> Self {
        if floor > 1 {
            Self::Limited { anchor, angle, floor }
        } else {
            Self::At { anchor, angle }
        }
    }

    /// Return a level only if every possible sample has that cell size.
    /// The nearest descendant decides the finest possible level. For a
    /// uniform cut, even the farthest parent of a block at this level
    /// must split. Each of its axes is farthest at one of the two ends.
    /// Use the same AABB metric and strict inequality as world::lod_cut.
    fn level(self, o: [i64; 3], size: i64) -> Option<u32> {
        let near = self.near(o, size);
        let mut block = size;
        while block > 4 && near <= (block / 4) as f64 {
            block /= 4;
        }
        if block < size / 4 {
            let parent = block * 4;
            if let Self::At { anchor, .. } | Self::Limited { anchor, .. } = self {
                let farthest = [0, 1, 2].map(|i| {
                    if anchor[i] <= (o[i] + size / 2) as f64 { o[i] + size - parent } else { o[i] }
                });
                if self.near(farthest, parent) > block as f64 {
                    return None;
                }
            }
        }
        Some(block.trailing_zeros() / 2 - 1)
    }

    fn near(self, o: [i64; 3], size: i64) -> f64 {
        match self {
            Self::At { anchor, angle } => aabb_dist(&anchor, o, size) * angle,
            Self::Limited { anchor, angle, floor } => {
                // floor < 2*floor <= 4*floor: stop at the floor,
                // without changing an ancestor's split decision.
                (aabb_dist(&anchor, o, size) * angle).max(2. * floor as f64)
            }
            // A constant footprint inside (cell, 4 * cell] stops at
            // exactly that cell throughout the entire subtree.
            Self::Uniform(cell) => 2. * cell,
        }
    }

    fn span(self, size: i64) -> f64 {
        match self {
            Self::At { angle, .. } | Self::Limited { angle, .. } => 3f64.sqrt() * size as f64 * angle,
            Self::Uniform(_) => 0.,
        }
    }
}

impl KeyCache<ProbeCut> {
    fn get(&self, key: Key) -> Option<ProbeCut> {
        self.part(key).lock().unwrap().get(&key).copied()
    }

    fn remember(&self, key: Key, cut: ProbeCut) {
        let mut part = self.part(key).lock().unwrap();
        // Only the slots currently straddling a ring need an anchor.
        // Bound these independently from the per-parent masks.
        if part.len() >= 1024 {
            part.clear();
        }
        part.insert(key, cut);
    }
}

/// A missing region was empty at one or more known cuts.
/// If both builds split a node, each of its children was empty too.
/// Omit a child only when the complete cut inside it is unchanged.
/// A node sampled directly last time gives no proof about its children.
/// This adapter is local to one build at `now`. Its filtered mask is
/// valid only for that exact cut.
struct Reprobe<'a> {
    source: &'a dyn VoxelSource,
    then: ProbeCut,
    now: ProbeCut,
    // Whole-slot proofs survive an intervening mixed cut.
    levels: u32,
}

impl VoxelSource for Reprobe<'_> {
    fn child_mask(&self, o: [i64; 3], size: i64) -> u64 {
        let mut mask = self.source.child_mask(o, size);
        if size < 64 || mask == 0 {
            return mask;
        }
        let edge = size / 4;
        // A previous direct sample says nothing about its children.
        // If an ancestor stopped, this node would have stopped too.
        let split = self.then.near(o, size) <= edge as f64;
        if !split && self.levels == 0 {
            return mask;
        }
        let mut bits = mask;
        while bits != 0 {
            let bit = bits.trailing_zeros();
            bits &= bits - 1;
            let at = [0, 1, 2].map(|i| o[i] + ((bit >> (2 * i)) & 3) as i64 * edge);
            let Some(level) = self.now.level(at, edge) else { continue };
            if self.levels & (1 << level) != 0 || (split && self.then.level(at, edge) == Some(level)) {
                mask &= !(1 << bit);
            }
        }
        mask
    }

    fn classify(&self, o: [i64; 3], s: i64) -> crate::source::RegionClass {
        self.source.classify(o, s)
    }

    fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], normal: &mut [f32; 3]) -> u64 {
        self.source.sample_block(o, cell, mats, normal)
    }

    fn allows_dominant_material(&self, o: [i64; 3], s: i64) -> bool {
        self.source.allows_dominant_material(o, s)
    }

    fn instance_at(&self, o: [i64; 3]) -> Option<crate::source::InstanceRef> {
        self.source.instance_at(o)
    }
}

#[derive(Clone)]
pub(super) struct SlotCache {
    records: Arc<KeyCache<Slots>>,
    splits: Arc<KeyCache<ProbeCut>>,
}

impl SlotCache {
    pub(super) fn new() -> Self {
        Self { records: Arc::new(KeyCache::new()), splits: Arc::new(KeyCache::new()) }
    }

    /// In a 16-unit slot all 64 children are already voxels. A
    /// split there is always uniform, so only larger slots use this.
    pub(super) fn mixed(&self, key: Key, anchor: [f64; 3], angle: f64) {
        if key.size >= 64 {
            self.splits.remember(key, ProbeCut::At { anchor, angle });
        }
    }

    /// Called only for an empty probe, after rejecting stale results
    /// from before an edit. A continuity check may precede the planner's
    /// first visit to the parent, so a mask need not exist yet.
    pub(super) fn remember_empty(&self, key: Key, anchor: [f64; 3], angle: f64, floor: i64) {
        let cut = ProbeCut::new(anchor, angle, floor);
        if let Some(level) = cut.level(key.origin, key.size) {
            let cell = 1i64 << (2 * level);
            if cell < key.size / 4 && level < 4 {
                let (parent, bit) = key.parent_slot();
                if self.record(parent, bit, level as usize) {
                    return;
                }
            }
            // Do not evict mixed proofs for small direct samples.
            if key.size >= 1024 {
                self.splits.remember(key, ProbeCut::Uniform(cell as f64));
            }
        } else if key.size >= 64 {
            self.splits.remember(key, cut);
        }
    }

    /// Size of the largest cell over which a probe might disagree
    /// with earlier samples. This value affects only the priority.
    /// A large empty slot often reaches a ring near one corner only.
    /// Treating its full extent as the error starves visible refinements.
    pub(super) fn needed(
        &self,
        key: Key,
        parent: &Slots,
        bit: u64,
        now: ProbeCut,
        near: f64,
        far: f64,
    ) -> Option<f64> {
        let cell = (key.size / 4) as f64;
        if parent.covered(bit, near, far, cell) {
            return None;
        }
        if key.size >= 64 {
            if let Some(then) = self.splits.get(key).or_else(|| parent.uniform(bit)) {
                if then == now {
                    return None;
                }
                let upper = (then.near(key.origin, key.size) + then.span(key.size)).max(far);
                let mut largest = 4.;
                while 4. * largest < upper && largest < cell {
                    largest *= 4.;
                }
                return Some(largest);
            }
        }
        Some(cell)
    }

    /// Edits always rebuild from the source. For a probe, compare
    /// the actual cut, including any depth limit on either build.
    pub(super) fn build(
        &self,
        task: &Task,
        source: &dyn VoxelSource,
        params: &BuildParams,
        reg: &MaterialRegistry,
    ) -> Option<BNode> {
        let k = task.key;
        if k.size >= 64 && task.kind == Kind::Probe {
            if let Some((then, levels)) = self.previous(k) {
                let now = ProbeCut::new(params.anchor_vox, params.gen_angle, ProbeCut::floor(task));
                if then == now {
                    return None;
                }
                if let Some(level) = now.level(k.origin, k.size) {
                    if levels & (1 << level) != 0 || then.level(k.origin, k.size) == Some(level) {
                        return None;
                    }
                }
                let diff = Reprobe { source, then, now, levels };
                return build_node(&diff, params, reg, k.origin, k.size, task.levels, None);
            }
        }
        build_node(source, params, reg, k.origin, k.size, task.levels, None)
    }

    fn previous(&self, key: Key) -> Option<(ProbeCut, u32)> {
        let (parent, bit) = key.parent_slot();
        let slots = self.records.part(parent).lock().unwrap().get(&parent).copied().unwrap_or_default();
        let then = self.splits.get(key).or_else(|| slots.uniform(bit))?;
        Some((then, slots.levels(bit)))
    }

    pub(super) fn get(&self, key: Key, ask: impl FnOnce() -> Slots) -> Slots {
        let part = self.records.part(key);
        if let Some(&m) = part.lock().unwrap().get(&key) {
            return m;
        }
        let slots = ask();
        let mut part = part.lock().unwrap();
        if part.len() >= 1 << 15 {
            part.clear();
        }
        part.insert(key, slots);
        slots
    }

    pub(super) fn record(&self, parent: Key, bit: u64, level: usize) -> bool {
        if let Some(slots) = self.records.part(parent).lock().unwrap().get_mut(&parent) {
            slots.empty[level] |= bit;
            true
        } else {
            false
        }
    }

    // Keys are in window coordinates. A shift drops the cache. For
    // edits invalidate the intersecting entries (including ancestors),
    // bounding the work for world-sized operations.
    pub(super) fn invalidate(&mut self, tree: u8, edge: i64, lo: [i64; 3], hi: [i64; 3]) {
        let mut size = 64;
        let mut budget = 1024;
        let min = lo.map(|x| x.max(0));
        let max = hi.map(|x| x.min(edge - 1));
        if (0..3).any(|i| min[i] > max[i]) {
            return;
        }
        while size <= edge {
            for z in min[2] / size..=max[2] / size {
                for y in min[1] / size..=max[1] / size {
                    for x in min[0] / size..=max[0] / size {
                        if budget == 0 {
                            *self = Self::new();
                            return;
                        }
                        let key = Key { tree, size, origin: [x * size, y * size, z * size] };
                        self.records.part(key).lock().unwrap().remove(&key);
                        self.splits.part(key).lock().unwrap().remove(&key);
                        budget -= 1;
                    }
                }
            }
            size *= 4;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn uniform_and_split_proofs_expire_on_intersecting_edits() {
        assert_eq!(uniform_cut(0., 4., 4.), Some(0));
        assert_eq!(uniform_cut(4., 4.2, 4.), Some(0));
        assert_eq!(uniform_cut(16., 16.2, 16.), Some(1));
        assert_eq!(uniform_cut(16., 16.2, 64.), None);
        assert_eq!(uniform_cut(3.9, 4.001, 16.), None);
        assert_eq!(uniform_cut(4., 5., 16.), None);
        assert_eq!(uniform_cut(4.1, 7., 16.), Some(1));
        assert_eq!(uniform_cut(4.1, 7., 4.), None);
        assert_eq!(uniform_cut(65., 255., 256.), Some(3));
        assert_eq!(uniform_cut(257., 300., 1024.), None);

        let mut cache = SlotCache::new();
        let child = Key { tree: 1, origin: [128, 64, 0], size: 64 };
        let parent = Key { tree: 1, origin: [0; 3], size: 256 };
        let other = Key { tree: 0, ..child };
        let next = Key { origin: [192, 64, 0], ..child };
        let proof = ProbeCut::At { anchor: [12., 3., 9.], angle: 0.01 };
        for k in [child, parent, other, next] {
            cache.splits.remember(k, proof);
            cache.get(k, || Slots { kept: 15, ..Default::default() });
            cache.record(k, 8, 0);
            cache.record(k, 4, 2);
            assert_eq!(cache.get(k, || unreachable!()).empty, [8, 0, 4, 0]);
        }
        cache.invalidate(1, 1024, [128, 60, -1], [191, 66, 2]);
        for k in [child, parent] {
            assert_eq!(cache.splits.get(k), None);
            assert_eq!(cache.get(k, || Slots { kept: 2, ..Default::default() }).kept, 2);
            assert_eq!(cache.get(k, || unreachable!()).empty, [0; 4]);
        }
        for k in [other, next] {
            assert_eq!(cache.splits.get(k), Some(proof));
            assert_eq!(cache.get(k, || unreachable!()).empty, [8, 0, 4, 0]);
        }
        cache.invalidate(1, 4096, [0; 3], [4095; 3]);
        assert_eq!(cache.previous(next), None);
    }

    #[test]
    fn mixed_cuts_are_ranked_by_the_cell_that_can_change() {
        let cache = SlotCache::new();
        let slot = Key { tree: 0, origin: [0; 3], size: 1024 };
        let (parent, bit) = slot.parent_slot();
        let here = ProbeCut::At { anchor: [-4000., 0., 0.], angle: 0.001 };
        let masks = cache.get(parent, Slots::default);
        assert_eq!(cache.needed(slot, &masks, bit, here, 4., 5.8), Some(256.));
        cache.mixed(slot, [-3999., 0., 0.], 0.001);
        assert_eq!(cache.needed(slot, &masks, bit, here, 4., 5.8), Some(4.));
        cache.mixed(slot, [-4000., 0., 0.], 0.001);
        assert_eq!(cache.needed(slot, &masks, bit, here, 4., 5.8), None);
    }

    #[test]
    fn a_mixed_cut_needs_all_the_levels_it_can_reach() {
        let masks = Slots { kept: 7, empty: [1, 3, 7, 7] };
        assert!(masks.covered(1, 2., 6., 16.));
        assert!(!masks.covered(2, 4., 6., 16.));
        assert!(masks.covered(2, 4.01, 18., 64.));
        assert!(!masks.covered(4, 16., 18., 64.));
        assert!(masks.covered(4, 16.01, 65., 256.));
        assert!(!masks.covered(4, 16.01, 65., 16.));
        assert!(masks.covered(1, 0., 256., 1024.));
        assert!(!masks.covered(1, 0., 256.01, 1024.));
        assert!(!Slots::default().covered(1, 0., 0., 4.));
    }

    #[test]
    fn a_moving_cut_revisits_only_changed_children_of_an_empty_slot() {
        use crate::source::RegionClass;
        struct Speck {
            samples: AtomicUsize,
            at: [i64; 3],
            cell: i64,
        }
        impl VoxelSource for Speck {
            fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
                RegionClass::Mixed
            }
            fn sample_block(&self, o: [i64; 3], s: i64, m: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                self.samples.fetch_add(1, Ordering::Relaxed);
                m[0] = 1;
                u64::from(o == self.at && s == self.cell)
            }
        }
        let mut reg = MaterialRegistry::new();
        reg.set(1, "speck", crate::material::Material::solid([0.5; 3], 0., 0.));
        let cut = |x| ProbeCut::At { anchor: [x, 0., 0.], angle: 1. / 64. };
        let build = |src: &dyn VoxelSource, c: ProbeCut| {
            let ProbeCut::At { anchor, angle } = c else { unreachable!() };
            let p = BuildParams { depth: 3, anchor_vox: anchor, gen_angle: angle, prefabs: None };
            build_node(src, &p, &reg, [0; 3], 64, u32::MAX, None)
        };
        // From x=-240 the near corner of just one more child is
        // exactly 256 units off. Its 4-unit cells now divide.
        for (from, then, to, at, cell, expected) in [
            (-241., cut(-241.), -240., 16, 1, 64),
            (-240., cut(-240.), -241., 16, 4, 1),
            (-260., ProbeCut::Uniform(4.), -240., 16, 1, 17 * 64),
            (-128., ProbeCut::Uniform(1.), -240., 48, 4, 47),
            // Previously the root itself stopped. No child was sampled.
            (-1025., cut(-1025.), -240., 48, 4, 17 * 64 + 47),
        ] {
            let source = Speck { samples: AtomicUsize::new(0), at: [at, 0, 0], cell };
            let now = cut(to);
            assert!(build(&source, cut(from)).is_none());
            let diff = Reprobe { source: &source, then, now, levels: 0 };
            source.samples.store(0, Ordering::Relaxed);
            let Some(BNode::Inner { mask, .. }) = build(&diff, now) else { panic!("missed {cell} at {at}") };
            assert_eq!(mask, 1 << (at / 16));
            assert_eq!(source.samples.load(Ordering::Relaxed), expected);
        }
    }

    use std::collections::HashSet;
    use crate::source::RegionClass;

    #[derive(Default)]
    struct Air(Mutex<HashSet<([i64; 3], i64)>>);
    impl VoxelSource for Air {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            RegionClass::Mixed
        }
        fn sample_block(&self, o: [i64; 3], s: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            self.0.lock().unwrap().insert((o, s));
            0
        }
    }

    #[test]
    fn no_branch_of_a_changed_cut_is_skipped() {
        let air = Air::default();
        let reg = MaterialRegistry::new();
        let build = |source: &dyn VoxelSource, cut: ProbeCut| {
            let ProbeCut::At { anchor, angle } = cut else { unreachable!() };
            let p = BuildParams { depth: 4, anchor_vox: anchor, gen_angle: angle, prefabs: None };
            assert!(build_node(source, &p, &reg, [0; 3], 256, u32::MAX, None).is_none());
            std::mem::take(&mut *air.0.lock().unwrap())
        };
        let cuts = [
            ProbeCut::At { anchor: [-107., 0., 64.], angle: 0.04 },
            ProbeCut::At { anchor: [-78., 7., 92.], angle: 0.04 },
            ProbeCut::At { anchor: [-78., 7., 92.], angle: 0.02 },
            ProbeCut::At { anchor: [35., 281., 302.], angle: 0.03 },
        ];
        for &[then, now] in cuts.array_windows::<2>() {
            let before = build(&air, then);
            let after = build(&air, now);
            let partial = build(&Reprobe { source: &air, then, now, levels: 0 }, now);
            assert!(partial.is_subset(&after));
            assert!(after.difference(&before).all(|sample| partial.contains(sample)));
        }
    }

    #[test]
    fn finite_probes_reuse_only_previous_samples_and_expire_on_edit() {
        let mut cache = SlotCache::new();
        let air = Air::default();
        let reg = MaterialRegistry::new();
        let key = Key { tree: 0, origin: [0; 3], size: 256 };
        cache.get(key.parent_slot().0, Slots::default);
        let mut proven = HashSet::new();
        // A depth cap can prevent the last split at the exact threshold.
        // Revisit coarser levels after mixed cuts and a change of angle.
        for (levels, anchor, angle) in [
            (0, [-240., 0., 0.], 1. / 64.),
            (2, [-240., 0., 0.], 1. / 64.),
            (u32::MAX, [-240., 0., 0.], 1. / 64.),
            (1, [-112., 0., 0.], 1. / 64.),
            (2, [-112., 0., 0.], 1. / 64.),
            (u32::MAX, [128., 128., 128.], 1. / 48.),
            (2, [128., 128., 128.], 1. / 48.),
            (u32::MAX, [90., 72., 84.], 1. / 32.),
        ] {
            let task = Task { key, kind: Kind::Probe, levels, kids: 0, probes: 0, prio: 0., cell: 0. };
            let p = BuildParams { depth: 5, anchor_vox: anchor, gen_angle: angle, prefabs: None };
            let build = |task| {
                assert!(cache.build(&task, &air, &p, &reg).is_none());
                std::mem::take(&mut *air.0.lock().unwrap())
            };
            let expected = build(Task { kind: Kind::Rebuild, ..task });
            let partial = build(task);
            assert!(partial.is_subset(&expected));
            assert!(expected.difference(&proven).all(|sample| partial.contains(sample)));
            proven.extend(expected);
            cache.remember_empty(key, anchor, angle, ProbeCut::floor(&task));
            if levels != 0 {
                assert!(build(task).is_empty());
            }
        }

        // A continuity check can arrive ahead of the first parent visit.
        let key = Key { tree: 0, origin: [1024, 0, 0], size: 1024 };
        let task = Task { key, kind: Kind::Probe, levels: 2, kids: 0, probes: 0, prio: 0., cell: 0. };
        let p = BuildParams { depth: 6, anchor_vox: [1024., 0., 0.], gen_angle: 0.01, prefabs: None };
        let count = |cache: &SlotCache| {
            assert!(cache.build(&task, &air, &p, &reg).is_none());
            std::mem::take(&mut *air.0.lock().unwrap()).len()
        };
        assert_eq!(count(&cache), 4096);
        cache.remember_empty(key, p.anchor_vox, p.gen_angle, ProbeCut::floor(&task));
        cache.invalidate(1, 4096, key.origin, key.origin);
        assert_eq!(count(&cache), 0);
        cache.invalidate(0, 4096, key.origin, key.origin);
        assert_eq!(count(&cache), 4096);
    }

    #[test]
    fn quick_start_reaches_the_full_cut_and_an_edit_replaces_it() {
        use super::super::{mask_of, StreamInit, Streamer, TreeDesc};
        use crate::source::RegionClass;
        use crate::world::{build_world, compare_trees};
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        // A solid sibling keeps the root open. Only the full cut sees
        // the speck, right on the four-voxel threshold of one child.
        struct Source(AtomicBool);
        impl VoxelSource for Source {
            fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
                if s == 64 && o == [64, 0, 0] {
                    RegionClass::Solid(1)
                } else if self.kept_empty(o, s) {
                    RegionClass::Mixed
                } else {
                    RegionClass::Empty
                }
            }

            fn keeps_from(&self) -> i64 {
                4
            }

            fn kept_empty(&self, o: [i64; 3], s: i64) -> bool {
                o[0] <= 16 && o[0] + s > 16 && o[1] == 0 && o[2] == 0
            }

            fn sample_block(&self, o: [i64; 3], c: i64, m: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                m[0] = 1;
                u64::from(c == 1 && o == [16, 0, 0] && self.0.load(Ordering::Relaxed))
            }
        }

        let source = Arc::new(Source(AtomicBool::new(true)));
        let mut registry = MaterialRegistry::new();
        registry.set(1, "stone", crate::material::Material::solid([0.5; 3], 0., 0.));
        let camera = [-240., 0., 0.];
        let angle = 1. / 64.;
        let quick = angle * 1.02;
        let params = |gen_angle| BuildParams { depth: 4, anchor_vox: camera, gen_angle, prefabs: None };
        let world = build_world(&*source, &params(quick), &registry);
        assert_eq!(mask_of(&world.nodes[0]), 2);
        let stream = Streamer::from_generated(
            StreamInit {
                nodes: world.nodes,
                normals: bytemuck::cast_slice(&world.normals_packed).to_vec(),
                mats_used: world.material_count as u32,
                node_cap: 4096,
                mat_cap: 1 << 16,
                trees: vec![TreeDesc {
                    root: 0,
                    depth: 4,
                    source: source.clone(),
                    corner: [0; 3],
                    units_per_m: 1.,
                    offset: [0.; 3],
                    prefabs: None,
                }],
                registry: registry.clone(),
                gen_angle: angle,
                built_for: camera,
                hysteresis: Some(1.),
            },
            vec![quick],
        );
        let check = |mask, angle| {
            let start = Instant::now();
            stream.set_camera(camera);
            while !stream.settled() {
                stream.drain(usize::MAX);
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(2));
            }
            let expected = build_world(&*source, &params(angle), &registry);
            stream.with_nodes(|nodes| {
                assert_eq!(mask_of(&nodes[0]), mask);
                compare_trees(nodes, 0, None, &expected.nodes, 0, None, 256, &mut |_, _| false).unwrap();
            });
        };
        check(3, angle);
        // A resize can move this same boundary through the speck with
        // no camera motion. Both cuts have cached empty siblings.
        stream.set_generation_angle(quick);
        check(2, quick);
        stream.set_generation_angle(angle);
        check(3, angle);
        for live in [false, true] {
            source.0.store(live, Ordering::Relaxed);
            stream.rebuild(0, [16, 0, 0], [16, 0, 0]);
            check(if live { 3 } else { 2 }, angle);
        }
    }
}
