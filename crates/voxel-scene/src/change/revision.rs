//! An undo can restore a previously written state. Each inverse carries a
//! directed edge between two content identities, independent of the monotone
//! revision numbers that invalidate caches. Only follow an edge if it starts
//! at the current identity. A stale edit, another document or a diverging
//! history always becomes a fresh, unsaved state.
use std::sync::atomic::{AtomicU64, Ordering};

fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Edge {
    from: u64,
    to: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Versions {
    current: u64,
    saved: u64,
}

impl Default for Versions {
    fn default() -> Self {
        let current = fresh();
        Self {
            current,
            saved: current,
        }
    }
}

impl Versions {
    pub fn write(&mut self) {
        self.saved = self.current;
    }

    pub fn changed(&self) -> bool {
        self.current != self.saved
    }

    pub fn apply(&mut self, edge: Edge) -> Edge {
        let previous = self.current;
        self.current = if edge.from == previous {
            edge.to
        } else {
            fresh()
        };
        Edge {
            from: self.current,
            to: previous,
        }
    }

    pub fn invalidate(&mut self) {
        self.current = fresh();
    }
}
