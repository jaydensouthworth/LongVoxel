//! Entity queries in absolute metres. A game can maintain its own index
//! for simulation objects, or query the authored index via Scene::spatial.
mod frustum;
mod moving;
mod query;
mod scene;
mod tree;

use crate::{Bounds, Id};
use anyhow::{ensure, Result};
pub use frustum::SelectionFrustum;
pub use moving::MovingIndex;
use glam::DVec3;
pub use query::{BoxHit, Selection};
use std::collections::HashMap;

const NONE: usize = usize::MAX;

#[derive(Clone, Copy)]
enum Kind {
    Leaf(Id),
    Branch([usize; 2]),
}

#[derive(Clone, Copy)]
struct Node {
    bounds: Bounds,
    parent: usize,
    height: u32,
    kind: Kind,
}

impl Node {
    fn leaf(id: Id, bounds: Bounds) -> Self {
        Self {
            bounds,
            parent: NONE,
            height: 0,
            kind: Kind::Leaf(id),
        }
    }
    fn children(self) -> [usize; 2] {
        match self.kind {
            Kind::Branch(kids) => kids,
            Kind::Leaf(_) => unreachable!("a leaf has no children"),
        }
    }
}

/// A height-balanced tree of world-space boxes. Leaves use stable IDs
/// so moving rows in the hierarchy does not invalidate selections.
/// Queries do not depend on resident terrain or camera-relative floats.
#[derive(Clone)]
pub struct SpatialIndex {
    root: usize,
    nodes: Vec<Node>,
    free: Vec<usize>,
    leaves: HashMap<Id, usize>,
}

impl Default for SpatialIndex {
    fn default() -> Self {
        Self {
            root: NONE,
            nodes: vec![],
            free: vec![],
            leaves: HashMap::new(),
        }
    }
}

fn valid(bounds: Bounds) -> bool {
    let lo = DVec3::from(bounds.lo);
    let hi = DVec3::from(bounds.hi);
    lo.is_finite() && hi.is_finite() && lo.cmple(hi).all()
}

impl SpatialIndex {
    /// Build in bulk by partitioning around the median along the
    /// widest axis. The input may include points and flat boxes.
    pub fn build(mut objects: Vec<(Id, Bounds)>) -> Result<Self> {
        let mut index = Self::default();
        if !objects.is_empty() {
            for &(id, b) in &objects {
                ensure!(valid(b), "invalid bounds for {id:?}");
            }
            index.nodes.reserve(objects.len() * 2 - 1);
            index.leaves.reserve(objects.len());
            index.root = index.build_part(&mut objects)?;
        }
        Ok(index)
    }

    pub fn len(&self) -> usize {
        self.leaves.len()
    }
    pub fn is_empty(&self) -> bool {
        self.root == NONE
    }
    pub fn bounds(&self, id: Id) -> Option<Bounds> {
        self.leaves.get(&id).map(|&i| self.nodes[i].bounds)
    }

    /// Insert or move a leaf. Invalid input leaves the old box intact.
    /// Returns the previous box, if any.
    pub fn set(&mut self, id: Id, bounds: Bounds) -> Result<Option<Bounds>> {
        ensure!(valid(bounds), "invalid bounds for {id:?}");
        if let Some(&i) = self.leaves.get(&id) {
            let old = self.nodes[i].bounds;
            if old != bounds {
                self.move_leaf(i, bounds);
            }
            Ok(Some(old))
        } else {
            let i = self.allocate(Node::leaf(id, bounds));
            self.leaves.insert(id, i);
            self.attach(i);
            Ok(None)
        }
    }

    pub fn remove(&mut self, id: Id) -> Option<Bounds> {
        let i = self.leaves.remove(&id)?;
        self.detach(i);
        self.free.push(i);
        Some(self.nodes[i].bounds)
    }
}
