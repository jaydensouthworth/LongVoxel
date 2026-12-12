//! Watch collision changes without pinning decoded voxel chunks. A tile
//! owns one strong reference and the searches that depend on it hold weak
//! references. Forgetting the tile invalidates every old reference at once.
//! A newly occupied tile at the same coordinates has a different identity.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Weak};
use voxel_engine::edit::Keyed;

type Cell = [i64; 3];
type Tiles = HashMap<Cell, Option<Arc<()>>, Keyed>;

#[derive(Clone, Debug)]
pub(super) struct Watch {
    version: (u64, u64),
    tiles: Arc<[Weak<()>]>,
}

impl Watch {
    pub(super) fn current(&self, version: (u64, u64)) -> bool {
        self.version.0 == version.0
            && (self.version.1 == version.1 || self.tiles.iter().all(|t| t.strong_count() > 0))
    }
}

#[derive(Default)]
pub(crate) struct Changes {
    levels: Vec<Tiles>,
    // One entry per indexed tile. Reclaim abandoned interests in small
    // slices on registration, including on journeys through new regions.
    sweep: VecDeque<(usize, Cell)>,
}

fn cells(lo: Cell, hi: Cell) -> impl Iterator<Item = Cell> {
    (lo[2]..=hi[2]).flat_map(move |z| {
        (lo[1]..=hi[1]).flat_map(move |y| (lo[0]..=hi[0]).map(move |x| [x, y, z]))
    })
}

fn volume(lo: Cell, hi: Cell) -> u128 {
    (0..3).fold(1u128, |v, i| {
        v.saturating_mul((i128::from(hi[i]) - i128::from(lo[i]) + 1).max(0) as u128)
    })
}

impl Changes {
    pub(super) fn watch(&mut self, version: (u64, u64), lo: Cell, hi: Cell) -> Watch {
        // At most three tiles per axis, even for a very large radius.
        // Level zero uses one metre, the collision cache's granularity.
        let mut level = 0;
        let mut side = 16i64;
        while (0..3).any(|i| hi[i].abs_diff(lo[i]) / 2 >= side as u64) && level < 58 {
            side *= 2;
            level += 1;
        }
        let first = lo.map(|c| c.div_euclid(side));
        let last = hi.map(|c| c.div_euclid(side));
        let count = volume(first, last) as usize;
        for _ in 0..(2 * count).min(self.sweep.len()) {
            let (l, key) = self.sweep.pop_front().unwrap();
            let tiles = &mut self.levels[l];
            if tiles[&key].as_ref().is_some_and(|a| Arc::weak_count(a) > 0) {
                self.sweep.push_back((l, key));
            } else {
                tiles.remove(&key);
            }
        }
        if self.levels.len() <= level {
            self.levels.resize_with(level + 1, Tiles::default);
        }
        let tiles = &mut self.levels[level];
        let mut refs = Vec::with_capacity(count);
        for key in cells(first, last) {
            let slot = tiles.entry(key).or_insert_with(|| {
                self.sweep.push_back((level, key));
                None
            });
            refs.push(Arc::downgrade(slot.get_or_insert_with(|| Arc::new(()))));
        }
        Watch {
            version,
            tiles: refs.into(),
        }
    }

    pub(crate) fn forget(&mut self, lo: Cell, hi: Cell) {
        if self.sweep.is_empty() || (0..3).any(|i| hi[i] < lo[i]) {
            return;
        }
        for (level, tiles) in self.levels.iter_mut().enumerate() {
            if tiles.is_empty() {
                continue;
            }
            let side = 16i64 << level;
            let first = lo.map(|c| c.div_euclid(side));
            let last = hi.map(|c| c.div_euclid(side));
            // Never walk a brush spanning the whole world to invalidate a
            // handful of routes. A one-voxel patch only needs a lookup.
            if volume(first, last) > tiles.len() as u128 {
                for (key, tile) in tiles {
                    if (0..3).all(|a| key[a] >= first[a] && key[a] <= last[a]) {
                        *tile = None;
                    }
                }
            } else {
                for key in cells(first, last) {
                    if let Some(tile) = tiles.get_mut(&key) {
                        *tile = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_tile_boundaries_and_reset_do_not_revive_stale_watches() {
        let mut c = Changes::default();
        let old = c.watch((7, 0), [-17, -1, -2], [-1, 0, 0]);
        let near = c.watch((7, 0), [0; 3], [15; 3]);
        let distant = c.watch((7, 0), [32_000_000; 3], [32_000_020; 3]);
        c.forget([-50; 3], [-17, -1, -2]);
        assert!(!old.current((7, 1)));
        assert!(near.current((7, 1)) && distant.current((7, 1)));
        assert!(!distant.current((8, 1)));
        let replacement = c.watch((7, 1), [-17, -1, -2], [-1, 0, 0]);
        assert!(!old.current((7, 2)) && replacement.current((7, 2)));
        c.forget([i64::MIN; 3], [i64::MAX; 3]);
        assert!(!near.current((7, 3)) && !replacement.current((7, 3)));
        assert!(!distant.current((7, 3)));
    }

    #[test]
    fn idle_regions_are_recycled_while_an_old_watch_remains_alive() {
        let mut c = Changes::default();
        let fixed = c.watch((1, 0), [-257; 3], [257; 3]);
        for i in 1..=100_000 {
            let start = i * 10_000;
            let width = 1 << (i % 17);
            let moving = c.watch((1, i as u64), [start; 3], [start + width; 3]);
            assert!(moving.tiles.len() <= 27);
            c.forget([start; 3], [start; 3]);
            assert!(!moving.current((1, i as u64 + 1)));
        }
        assert!(fixed.current((1, 100_001)));
        let indexed: usize = c.levels.iter().map(|m| m.len()).sum();
        assert_eq!(indexed, c.sweep.len());
        assert!(indexed < 128, "{indexed} tiles retained after moving");
    }
}
