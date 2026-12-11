//! A tree is a window on the world: content, seen from a corner.
//!
//! The builder and the streamer think in a tree's own coordinates, the
//! root's corner at zero, and ask a source about regions of those. A
//! world has no edge (docs/design/scene-and-entities.md, "The world has
//! no edge"): its trees are windows of a fixed size that the streamer
//! moves with the camera, in whole *shift cells* - a sixteenth of the
//! root a side - and what a tree asks its content must then be asked at
//! the place the window has come to. [`Windowed`] is that and nothing
//! else: a source that adds the window's corner to every place it is
//! asked about and hands the question on. Nothing in `world.rs` knows
//! there is a window, and a generator never does.
//!
//! The corner is in the tree's own units and is a whole number of shift
//! cells, so every grid a source keeps to in the world - its prefabs'
//! instance blocks, the cells it samples in - falls on the same lines
//! in the window as in the world: a tree's cells are no larger than a
//! shift cell below its second level, and a shift cell is a whole number
//! of every one of them.

use crate::source::{InstanceRef, Prefab, RegionClass, VoxelSource};
use std::sync::Arc;

/// `inner`, asked `corner` further on: the content of a tree whose root
/// has its corner at `corner` of the content's own coordinates.
pub struct Windowed {
    pub inner: Arc<dyn VoxelSource + Send + Sync>,
    /// Where the window's corner is, in `inner`'s coordinates (the
    /// tree's units).
    pub corner: [i64; 3],
}

impl Windowed {
    pub fn new(inner: Arc<dyn VoxelSource + Send + Sync>, corner: [i64; 3]) -> Self {
        Self { inner, corner }
    }

    /// A place of the window, in the content's coordinates.
    fn at(&self, p: [i64; 3]) -> [i64; 3] {
        [p[0] + self.corner[0], p[1] + self.corner[1], p[2] + self.corner[2]]
    }
}

/// Every method of the trait is handed on, those it has a default for
/// with the rest: a default answers for a source that knows nothing, and
/// a window that gave it for a source that does know would be a wrong
/// world with nothing to say so (no prefabs placed, nothing kept out of
/// coarse cells, everything ground). `every_method_is_handed_on` below
/// reads the trait's text for its methods and fails when one is added
/// there and not here.
impl VoxelSource for Windowed {
    fn allows_dominant_material(&self, o: [i64; 3], size: i64) -> bool {
        self.inner.allows_dominant_material(self.at(o), size)
    }

    fn instance_block(&self) -> i64 {
        self.inner.instance_block()
    }

    fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
        // (a prefab's coordinates are its own: no window is in them)
        self.inner.prefabs()
    }

    fn instance_at(&self, origin_vox: [i64; 3]) -> Option<InstanceRef> {
        self.inner.instance_at(self.at(origin_vox))
    }

    fn classify(&self, origin_vox: [i64; 3], size_vox: i64) -> RegionClass {
        self.inner.classify(self.at(origin_vox), size_vox)
    }

    fn kept_empty(&self, origin_vox: [i64; 3], size_vox: i64) -> bool {
        self.inner.kept_empty(self.at(origin_vox), size_vox)
    }

    fn keeps_from(&self) -> i64 {
        self.inner.keeps_from()
    }

    fn keeps_to(&self) -> i64 {
        self.inner.keeps_to()
    }

    fn kept_slots(&self, origin_vox: [i64; 3], size_vox: i64) -> u64 {
        self.inner.kept_slots(self.at(origin_vox), size_vox)
    }

    fn buried(&self, origin_vox: [i64; 3], cell_vox: i64, mats: &mut [u8; 64]) -> u64 {
        self.inner.buried(self.at(origin_vox), cell_vox, mats)
    }

    fn grounded(&self, origin_vox: [i64; 3]) -> u64 {
        self.inner.grounded(self.at(origin_vox))
    }

    fn child_mask(&self, origin_vox: [i64; 3], size_vox: i64) -> u64 {
        self.inner.child_mask(self.at(origin_vox), size_vox)
    }

    fn sample_block(
        &self,
        origin_vox: [i64; 3],
        cell_vox: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        self.inner.sample_block(self.at(origin_vox), cell_vox, mats, normal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mix(p: [i64; 3], salt: u64) -> u64 {
        let mut h = salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for v in p {
            h = (h ^ v as u64).wrapping_mul(0xff51_afd7_ed55_8ccd);
            h ^= h >> 29;
        }
        h
    }

    struct Block;
    impl Prefab for Block {
        fn dims(&self) -> [u32; 3] {
            [1, 2, 3]
        }
        fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            1
        }
    }

    /// A source that answers every question of the trait with something
    /// of its own, made of the place it is asked about - and for the
    /// questions without a place, something no default gives.
    struct Telling;
    impl VoxelSource for Telling {
        fn allows_dominant_material(&self, o: [i64; 3], size: i64) -> bool {
            (o[0] + o[2]).div_euclid(size).rem_euclid(3) == 1
        }

        fn instance_block(&self) -> i64 {
            64
        }
        fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
            vec![Arc::new(Block), Arc::new(Block), Arc::new(Block)]
        }
        fn instance_at(&self, o: [i64; 3]) -> Option<InstanceRef> {
            let h = mix(o, 1);
            (h & 1 == 1).then_some(InstanceRef { prefab: (h >> 8) as u32 % 3, block: [(h >> 16) as u32 & 7, 0, 1] })
        }
        fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
            match mix(o, 2 + s as u64) % 3 {
                0 => RegionClass::Empty,
                1 => RegionClass::Solid((mix(o, 3) >> 8) as u8),
                _ => RegionClass::Mixed,
            }
        }
        fn kept_empty(&self, o: [i64; 3], s: i64) -> bool {
            mix(o, 4 + s as u64) & 1 == 1
        }
        fn keeps_from(&self) -> i64 {
            16
        }
        fn keeps_to(&self) -> i64 {
            1024
        }
        fn kept_slots(&self, o: [i64; 3], s: i64) -> u64 {
            // (not what the default would make of `kept_empty`)
            mix(o, 5 + s as u64)
        }
        fn buried(&self, o: [i64; 3], c: i64, mats: &mut [u8; 64]) -> u64 {
            let h = mix(o, 6 + c as u64);
            mats[0] = h as u8;
            mats[63] = (h >> 8) as u8;
            h
        }
        fn grounded(&self, o: [i64; 3]) -> u64 {
            // (not what the default would make of the two it asks)
            mix(o, 7)
        }
        fn child_mask(&self, o: [i64; 3], s: i64) -> u64 {
            mix(o, 8 + s as u64)
        }
        fn sample_block(&self, o: [i64; 3], c: i64, mats: &mut [u8; 64], normal: &mut [f32; 3]) -> u64 {
            let h = mix(o, 9 + c as u64);
            for (i, m) in mats.iter_mut().enumerate() {
                *m = (h >> (i % 56)) as u8;
            }
            *normal = [(h & 0xFF) as f32, ((h >> 8) & 0xFF) as f32, ((h >> 16) & 0xFF) as f32];
            h
        }
    }

    /// The names of the methods of `pub trait VoxelSource`, read from
    /// the trait's own text.
    fn trait_methods() -> Vec<String> {
        let text = include_str!("source.rs");
        let body = &text[text.find("pub trait VoxelSource").expect("the trait")..];
        let mut names = Vec::new();
        for line in body.lines() {
            // (a method of the trait is declared at one indent)
            if let Some(rest) = line.strip_prefix("    fn ") {
                names.push(rest[..rest.find('(').expect("a name")].to_string());
            }
        }
        names
    }

    #[test]
    fn every_method_is_handed_on() {
        // by the text: each method the trait declares is written out in
        // the window's `impl`, and hands on to `self.inner`
        let own = include_str!("window.rs");
        let own = &own[own.find("impl VoxelSource for Windowed").unwrap()..own.find("#[cfg(test)]").unwrap()];
        let methods = trait_methods();
        assert!(methods.len() >= 12, "the trait's methods were not found: {methods:?}");
        for name in &methods {
            let at = own.find(&format!("    fn {name}(")).unwrap_or_else(|| {
                panic!("VoxelSource::{name} is not handed on by Windowed: a window would answer it with the trait's default")
            });
            let body = &own[at..];
            let body = &body[..body.find("\n    }").unwrap()];
            assert!(body.contains(&format!("self.inner.{name}(")), "Windowed::{name} does not ask its inner source");
        }
        // ... and by what it answers: as the inner source does at the
        // shifted place, for each of them. (This list is checked against
        // the trait's too: a method added there is to be tested here.)
        let tested = [
            "allows_dominant_material", "instance_block", "prefabs", "instance_at", "classify", "kept_empty", "keeps_from", "keeps_to",
            "kept_slots", "buried", "grounded", "child_mask", "sample_block",
        ];
        for name in &methods {
            assert!(tested.contains(&name.as_str()), "VoxelSource::{name} is not tested here");
        }
        let inner: Arc<dyn VoxelSource + Send + Sync> = Arc::new(Telling);
        // (whether an answer moved with the corner at all: a source that
        // said the same everywhere would pass whatever the window did)
        let mut moved = [false; 8];
        for (k, corner) in [[0i64, 0, 0], [65536, 0, 0], [0, -65536, 0], [-131072, 65536, 1_048_576 * 3000], [64, 128, -256]]
            .into_iter()
            .enumerate()
        {
            let w = Windowed::new(inner.clone(), corner);
            assert_eq!(w.instance_block(), 64);
            assert_eq!(w.prefabs().len(), 3);
            assert_eq!(w.prefabs()[1].dims(), [1, 2, 3]);
            assert_eq!((w.keeps_from(), w.keeps_to()), (16, 1024));
            for i in 0..200i64 {
                let o = [i * 64 - 3200, (i % 7) * 256 - 512, (i % 13) * 1024];
                let there = [o[0] + corner[0], o[1] + corner[1], o[2] + corner[2]];
                let size = 4i64.pow(1 + (i % 5) as u32);
                assert_eq!(w.instance_at(o), inner.instance_at(there));
                assert_eq!(w.allows_dominant_material(o, size), inner.allows_dominant_material(there, size));
                assert_eq!(w.classify(o, size), inner.classify(there, size));
                assert_eq!(w.kept_empty(o, size), inner.kept_empty(there, size));
                assert_eq!(w.kept_slots(o, size), inner.kept_slots(there, size));
                assert_eq!(w.grounded(o), inner.grounded(there));
                assert_eq!(w.child_mask(o, size), inner.child_mask(there, size));
                let (mut ma, mut mb) = ([0u8; 64], [0u8; 64]);
                assert_eq!(w.buried(o, size / 4, &mut ma), inner.buried(there, size / 4, &mut mb));
                assert_eq!(ma, mb);
                let (mut ma, mut mb, mut na, mut nb) = ([0u8; 64], [0u8; 64], [0f32; 3], [0f32; 3]);
                assert_eq!(w.sample_block(o, size / 4, &mut ma, &mut na), inner.sample_block(there, size / 4, &mut mb, &mut nb));
                assert_eq!((ma, na), (mb, nb));
                if k > 0 {
                    moved[0] |= w.instance_at(o) != inner.instance_at(o);
                    moved[1] |= w.classify(o, size) != inner.classify(o, size);
                    moved[2] |= w.kept_empty(o, size) != inner.kept_empty(o, size);
                    moved[3] |= w.kept_slots(o, size) != inner.kept_slots(o, size);
                    moved[4] |= w.grounded(o) != inner.grounded(o);
                    moved[5] |= w.child_mask(o, size) != inner.child_mask(o, size);
                    moved[6] |= w.buried(o, size / 4, &mut ma) != inner.buried(o, size / 4, &mut mb);
                    moved[7] |= w.sample_block(o, size / 4, &mut ma, &mut na) != inner.sample_block(o, size / 4, &mut mb, &mut nb);
                }
            }
        }
        assert_eq!(moved, [true; 8], "an answer that does not move with the corner tests nothing");
    }
}
