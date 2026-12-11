//! Change one light in the packed spatial tree.
use super::*;

/// A validated change. The renderer checks and reserves GPU capacity before publishing it.
pub(crate) enum LightUpdate {
    Rebuild(LightTree),
    Splice {
        row: usize,
        old: Option<PointLight>,
        new: Option<PointLight>,
        nodes: usize,
    },
}

impl LightUpdate {
    pub fn node_count(&self) -> usize {
        match self {
            Self::Rebuild(tree) => tree.len(),
            Self::Splice { nodes, .. } => *nodes,
        }
    }
}

impl LightTree {
    /// Compare authored order once. A replacement, insertion or removal can then
    /// update its spatial branch; a bulk edit still receives a fresh balanced tree.
    pub fn prepare(&self, lights: &[PointLight]) -> Result<LightUpdate> {
        let old = &self.authored;
        if old.len().abs_diff(lights.len()) > 1 {
            return Self::build(lights).map(LightUpdate::Rebuild);
        }
        let row = old
            .iter()
            .zip(lights)
            .position(|(a, b)| a != b)
            .unwrap_or(old.len().min(lights.len()));
        let remove = old.len() >= lights.len() && row < old.len();
        let insert = lights.len() >= old.len() && row < lights.len();
        if old[row + usize::from(remove)..] != lights[row + usize::from(insert)..] {
            return Self::build(lights).map(LightUpdate::Rebuild);
        }
        let old = remove.then(|| old[row]);
        let new = insert.then(|| lights[row]);
        if let Some(l) = new {
            l.validate()?;
        }
        let leaves = self.len().div_ceil(2) - usize::from(old.as_ref().is_some_and(emits))
            + usize::from(new.as_ref().is_some_and(emits));
        ensure!(
            leaves <= (u32::MAX / 2) as usize,
            "light tree exceeds GPU indexing"
        );
        Ok(LightUpdate::Splice {
            row,
            old,
            new,
            nodes: (2 * leaves).saturating_sub(1),
        })
    }

    pub fn apply(&mut self, update: LightUpdate) -> LightWrites {
        let mut writes = LightWrites::default();
        let (row, old, new) = match update {
            LightUpdate::Rebuild(tree) => {
                *self = tree;
                writes.mark_suffix(0);
                return writes;
            }
            LightUpdate::Splice { row, old, new, .. } => (row, old, new),
        };
        match (old, new) {
            (Some(_), Some(l)) => self.authored[row] = l,
            (None, Some(l)) => self.authored.insert(row, l),
            (Some(_), None) => {
                self.authored.remove(row);
            }
            (None, None) => return writes,
        }
        let new = new.filter(emits);
        let mut path = Vec::new();
        if let Some(old) = old.filter(emits) {
            let leaf = self
                .find_leaf(0, old, &mut path)
                .expect("an authored emitting light is indexed");
            if let Some(l) = new.filter(|l| l.position == old.position) {
                self.nodes[leaf] = Node::Light(l);
                writes.mark_node(leaf);
                if l.radius_m != old.radius_m {
                    self.refit(&path);
                    writes.mark_ancestors(&path);
                }
                return writes;
            }
            writes.mark_suffix(path.last().copied().unwrap_or(0));
            self.remove_leaf(leaf, &mut path);
            writes.mark_ancestors(&path);
            path.clear();
        }
        if let Some(l) = new {
            writes.mark_suffix(self.insert_leaf(l, &mut path));
            writes.mark_ancestors(&path);
        }
        writes
    }

    fn find_leaf(&self, at: usize, light: PointLight, path: &mut Vec<usize>) -> Option<usize> {
        match self.nodes[at] {
            Node::Light(here) => (here == light).then_some(at),
            Node::Branch { lo, hi, .. } => {
                if (0..3).any(|i| light.position[i] < lo[i] || light.position[i] > hi[i]) {
                    return None;
                }
                path.push(at);
                let left = at + 1;
                let right = left + self.nodes[left].span();
                let found = self
                    .find_leaf(left, light, path)
                    .or_else(|| self.find_leaf(right, light, path));
                if found.is_none() {
                    path.pop();
                }
                found
            }
        }
    }

    fn refit(&mut self, path: &[usize]) {
        for &parent in path.iter().rev() {
            let left = parent + 1;
            self.nodes[parent] =
                Node::parent(self.nodes[left], self.nodes[left + self.nodes[left].span()]);
        }
    }

    fn remove_leaf(&mut self, leaf: usize, path: &mut Vec<usize>) {
        let Some(parent) = path.pop() else {
            self.nodes.clear();
            return;
        };
        // Keep the sibling subtree intact and in preorder when its parent collapses.
        // Relative subtree spans let the suffix move without fixing any of its jumps.
        if leaf == parent + 1 {
            self.nodes.drain(parent..parent + 2);
        } else {
            self.nodes.copy_within(parent + 1..leaf, parent);
            self.nodes.drain(leaf - 1..=leaf);
        }
        self.refit(path);
    }

    fn insert_leaf(&mut self, light: PointLight, path: &mut Vec<usize>) -> usize {
        let leaf = Node::Light(light);
        if self.nodes.is_empty() {
            self.nodes.push(leaf);
            return 0;
        }
        let (lo, hi) = leaf.bounds();
        let growth = |node: Node| -> f64 {
            let (a, b) = node.bounds();
            (0..3)
                .map(|k| (a[k] - lo[k]).max(0.) + (hi[k] - b[k]).max(0.))
                .sum()
        };
        let mut at = 0;
        while matches!(self.nodes[at], Node::Branch { .. }) {
            path.push(at);
            let left = at + 1;
            let right = left + self.nodes[left].span();
            let (a, b) = (self.nodes[left], self.nodes[right]);
            // Prefer the least spatial growth. Cap weight imbalance for long
            // sequences of coincident lights or additions beyond the existing bounds.
            let (na, nb) = (a.span(), b.span());
            let go_left = if na > nb.saturating_mul(2) {
                false
            } else if nb > na.saturating_mul(2) {
                true
            } else {
                growth(a).total_cmp(&growth(b)).then(na.cmp(&nb)).is_le()
            };
            at = if go_left { left } else { right };
        }
        let previous = self.nodes[at];
        self.nodes
            .splice(at..=at, [Node::parent(previous, leaf), previous, leaf]);
        self.refit(path);
        at
    }
}
