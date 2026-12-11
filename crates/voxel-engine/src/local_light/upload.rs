//! Dirty nodes accumulated independently until each frame slot is free to write.
use super::LightTree;

#[derive(Default)]
pub(crate) struct LightWrites {
    suffix: Option<usize>,
    rows: Vec<usize>,
}

impl LightWrites {
    pub fn is_empty(&self) -> bool {
        self.suffix.is_none() && self.rows.is_empty()
    }

    /// Structural edits move the suffix. Ancestors ahead of the splice can change bounds
    /// or skip indices while the intervening subtrees retain every encoded byte.
    pub fn mark_suffix(&mut self, first: usize) {
        if self.suffix.is_some_and(|s| s <= first) {
            return;
        }
        self.suffix = Some(first);
        self.rows
            .truncate(self.rows.partition_point(|&r| r < first));
    }

    pub(super) fn mark_node(&mut self, row: usize) {
        if self.suffix.is_some_and(|s| s <= row) {
            return;
        }
        if let Err(at) = self.rows.binary_search(&row) {
            // A frame slot may miss many changes. Bound bookkeeping until it is drawn.
            if self.rows.len() == 128 {
                self.mark_suffix(self.rows[0].min(row));
            } else {
                self.rows.insert(at, row);
            }
        }
    }

    pub(super) fn mark_ancestors(&mut self, path: &[usize]) {
        for &row in path {
            self.mark_node(row);
        }
    }

    pub fn merge(&mut self, changes: &Self) {
        if let Some(first) = changes.suffix {
            self.mark_suffix(first);
        }
        self.mark_ancestors(&changes.rows);
    }

    pub fn upload(&mut self, tree: &LightTree, origin: [f64; 3], dst: &mut [u8]) {
        for i in self.rows.drain(..) {
            tree.write_range(origin, dst, i..i + 1);
        }
        if let Some(first) = self.suffix.take() {
            // A pending addition can be removed again before this slot is drawn.
            if first == 0 {
                tree.write(origin, dst);
            } else {
                tree.write_range(origin, dst, first.min(tree.len())..tree.len());
            }
        }
    }
}
