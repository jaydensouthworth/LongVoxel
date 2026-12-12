use super::{Bounds, Id, Kind, Node, SpatialIndex, NONE};
use anyhow::{ensure, Result};
use glam::DVec3;

// The sum of extents distinguishes even line-shaped and flat objects.
// Prefer the sibling that enlarges its box least.
fn size(b: Bounds) -> f64 {
    (DVec3::from(b.hi) - DVec3::from(b.lo)).element_sum()
}

impl SpatialIndex {
    pub(super) fn allocate(&mut self, node: Node) -> usize {
        if let Some(i) = self.free.pop() {
            self.nodes[i] = node;
            i
        } else {
            let i = self.nodes.len();
            self.nodes.push(node);
            i
        }
    }

    pub(super) fn build_part(&mut self, items: &mut [(Id, Bounds)]) -> Result<usize> {
        if let [(id, b)] = items {
            let i = self.allocate(Node::leaf(*id, *b));
            ensure!(
                self.leaves.insert(*id, i).is_none(),
                "duplicate spatial entity {id:?}"
            );
            return Ok(i);
        }
        let (low, high) = items.iter().fold(
            (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)),
            |(low, high), (_, b)| {
                let mid = DVec3::from(b.lo) * 0.5 + DVec3::from(b.hi) * 0.5;
                (low.min(mid), high.max(mid))
            },
        );
        let axis = (high - low).max_position();
        let center = |b: Bounds| b.lo[axis] * 0.5 + b.hi[axis] * 0.5;
        let n = items.len() / 2;
        items.select_nth_unstable_by(n, |(i, a), (j, b)| {
            center(*a).total_cmp(&center(*b)).then_with(|| i.cmp(j))
        });
        let branch = self.allocate(Node::leaf(items[0].0, items[0].1));
        let (left, right) = items.split_at_mut(n);
        let a = self.build_part(left)?;
        let b = self.build_part(right)?;
        self.join(branch, a, b);
        Ok(branch)
    }

    fn join(&mut self, i: usize, a: usize, b: usize) {
        self.nodes[a].parent = i;
        self.nodes[b].parent = i;
        self.nodes[i].kind = Kind::Branch([a, b]);
        self.refit(i);
    }

    fn refit(&mut self, i: usize) {
        let [a, b] = self.nodes[i].children();
        self.nodes[i].bounds = self.nodes[a].bounds.with(self.nodes[b].bounds);
        self.nodes[i].height = 1 + self.nodes[a].height.max(self.nodes[b].height);
    }

    // Replace old in its parent, leaving old available for reuse.
    fn replace(&mut self, old: usize, new: usize) {
        let parent = self.nodes[old].parent;
        self.nodes[new].parent = parent;
        if parent == NONE {
            self.root = new;
        } else {
            let mut children = self.nodes[parent].children();
            children[usize::from(children[1] == old)] = new;
            self.nodes[parent].kind = Kind::Branch(children);
        }
    }

    /// Children have no required key order. When one side grows two
    /// levels taller, promote it and transfer its shorter child.
    fn repair(&mut self, mut i: usize) {
        while i != NONE {
            let [mut a, mut b] = self.nodes[i].children();
            if self.nodes[a].height > self.nodes[b].height {
                std::mem::swap(&mut a, &mut b);
            }
            if self.nodes[b].height > self.nodes[a].height + 1 {
                let [mut small, mut big] = self.nodes[b].children();
                let sa = self.nodes[a].bounds;
                let h = self.nodes[small].height.cmp(&self.nodes[big].height);
                if h.is_gt()
                    || (h.is_eq()
                        && size(sa.with(self.nodes[small].bounds))
                            > size(sa.with(self.nodes[big].bounds)))
                {
                    std::mem::swap(&mut small, &mut big);
                }
                self.replace(i, b);
                self.join(i, a, small);
                self.join(b, i, big);
                i = self.nodes[b].parent;
            } else {
                self.refit(i);
                i = self.nodes[i].parent;
            }
        }
    }

    pub(super) fn detach(&mut self, i: usize) {
        let parent = self.nodes[i].parent;
        if parent == NONE {
            self.root = NONE;
            return;
        }
        let [a, b] = self.nodes[parent].children();
        self.replace(parent, if a == i { b } else { a });
        self.free.push(parent);
        self.nodes[i].parent = NONE;
        self.repair(self.nodes[parent].parent);
    }

    pub(super) fn attach(&mut self, i: usize) {
        if self.root == NONE {
            self.root = i;
            return;
        }
        let bounds = self.nodes[i].bounds;
        let mut sibling = self.root;
        while let Kind::Branch([a, b]) = self.nodes[sibling].kind {
            let cost = |child: usize| {
                let old = self.nodes[child].bounds;
                let union = size(bounds.with(old));
                (union - size(old), union, self.nodes[child].height)
            };
            sibling = if cost(a) <= cost(b) { a } else { b };
        }
        let parent = self.allocate(self.nodes[i]);
        self.replace(sibling, parent);
        self.join(parent, sibling, i);
        self.repair(self.nodes[parent].parent);
    }

    pub(super) fn move_leaf(&mut self, i: usize, bounds: Bounds) {
        let parent = self.nodes[i].parent;
        // A local adjustment needs only a refit. Teleports and changes
        // large enough to leave the neighbouring group seek a new sibling.
        if parent != NONE {
            let old = self.nodes[parent].bounds;
            if size(old.with(bounds)) > 1.25 * size(old) {
                self.detach(i);
                self.nodes[i].bounds = bounds;
                self.attach(i);
                return;
            }
        }
        self.nodes[i].bounds = bounds;
        let mut p = parent;
        while p != NONE {
            let old = self.nodes[p].bounds;
            self.refit(p);
            if old == self.nodes[p].bounds {
                break;
            }
            p = self.nodes[p].parent;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn check(index: &SpatialIndex) {
        fn walk(index: &SpatialIndex, i: usize, parent: usize, seen: &mut HashSet<usize>) -> u32 {
            assert!(seen.insert(i));
            let n = &index.nodes[i];
            assert_eq!(n.parent, parent);
            let height = match n.kind {
                Kind::Leaf(id) => {
                    assert_eq!(Some(&i), index.leaves.get(&id));
                    0
                }
                Kind::Branch([a, b]) => {
                    let left = walk(index, a, i, seen);
                    let right = walk(index, b, i, seen);
                    assert!(left.abs_diff(right) <= 1, "{left} vs {right}");
                    assert_eq!(n.bounds, index.nodes[a].bounds.with(index.nodes[b].bounds));
                    1 + left.max(right)
                }
            };
            assert_eq!(height, n.height);
            height
        }
        let mut seen = HashSet::new();
        assert_eq!(index.is_empty(), index.leaves.is_empty());
        if !index.is_empty() {
            walk(index, index.root, NONE, &mut seen);
            assert_eq!(seen.len(), index.len() * 2 - 1);
        }
        assert!(index
            .free
            .iter()
            .all(|&i| i < index.nodes.len() && seen.insert(i)));
        assert_eq!(seen.len(), index.nodes.len());
    }

    #[test]
    fn rotations_refits_removals_and_free_list_stay_consistent() {
        let mut tree = SpatialIndex::default();
        let grid = |i: u64| Bounds::about([i as f64, 0., 0.], 0., 0., 0.);
        for i in 0..4096 {
            tree.set(Id(i), grid(i)).unwrap();
            if i % 251 == 0 {
                check(&tree);
            }
        }
        check(&tree);
        let longest = tree.nodes.len();
        let mut state = 0x51f4_u64;
        let mut draw = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            state >> 32
        };
        for i in 0..20_000 {
            let id = Id(draw() % 4096);
            match draw() % 4 {
                0 => {
                    tree.remove(id);
                }
                1 => {
                    tree.set(id, grid(id.0)).unwrap();
                }
                2 => {
                    tree.set(id, grid(0)).unwrap();
                }
                _ => {
                    tree.set(id, Bounds::about([draw() as f64, 1., -2.], 2., 1., 3.))
                        .unwrap();
                }
            }
            if i % 439 == 0 {
                check(&tree);
            }
        }
        for i in 0..4096 {
            tree.remove(Id(i));
        }
        check(&tree);
        for i in 0..4096 {
            tree.set(Id(i), grid(0)).unwrap();
        }
        assert_eq!(tree.nodes.len(), longest);
        check(&tree);
        let bulk = SpatialIndex::build((0..4097).map(|i| (Id(i), grid(i))).collect()).unwrap();
        check(&bulk);
    }
}
