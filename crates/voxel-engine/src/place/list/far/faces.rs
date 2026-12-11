//! Preserve fully covered coarse faces assembled from several model projections.
use std::cell::RefCell;
use std::ops::Range;

pub(super) struct Footprint {
    pub mat: u8,
    pub full_faces: u8,
    pub lo: [f64; 3],
    pub hi: [f64; 3],
}

const AXES: [[usize; 2]; 3] = [[1, 2], [0, 2], [0, 1]];

pub(super) struct FaceScratch {
    cells: [Vec<Footprint>; 64],
    pending: u64,
    sweep: Sweep,
}

thread_local! {
    pub(super) static SCRATCH: RefCell<FaceScratch> = RefCell::new(FaceScratch {
        cells: std::array::from_fn(|_| Vec::new()),
        pending: 0,
        sweep: Sweep::default(),
    });
}

impl FaceScratch {
    /// Accept a complete projection immediately. Keep the rest in placement
    /// order until all parts of this coarse cell have been visited.
    pub fn add(&mut self, bit: usize, patch: Footprint, width: f64) -> bool {
        for (axis, [u, v]) in AXES.into_iter().enumerate() {
            if patch.full_faces & (1 << axis) != 0
                && patch.lo[u] == 0.
                && patch.lo[v] == 0.
                && patch.hi[u] == width
                && patch.hi[v] == width
            {
                return true;
            }
        }
        self.cells[bit].push(patch);
        self.pending |= 1 << bit;
        false
    }

    pub fn clear(&mut self, bit: usize) {
        if self.pending & (1 << bit) != 0 {
            self.cells[bit].clear();
            self.pending &= !(1 << bit);
        }
    }

    pub fn fill(&mut self, width: f64, mask: &mut u64, mats: &mut [u8; 64]) {
        while self.pending != 0 {
            let bit = self.pending.trailing_zeros() as usize;
            self.pending &= self.pending - 1;
            let patches = &mut self.cells[bit];
            if patches.len() > 1 {
                for (axis, [u, v]) in AXES.into_iter().enumerate() {
                    if let Some(m) = self.sweep.tiled_face(patches, axis, u, v, width) {
                        *mask |= 1 << bit;
                        mats[bit] = m;
                        break;
                    }
                }
            }
            patches.clear();
        }
    }
}

#[derive(Default)]
struct Sweep {
    edges: Vec<(u64, [u64; 2], i64)>,
    ys: Vec<u64>,
    strips: Vec<Coverage>,
}

impl Sweep {
    fn tiled_face(
        &mut self,
        faces: &[Footprint],
        axis: usize,
        u: usize,
        v: usize,
        width: f64,
    ) -> Option<u8> {
        let patches = faces.iter().filter(|f| f.full_faces & (1 << axis) != 0);
        // A complete tiling needs material in all four corners. Most partial cells
        // can be rejected before allocating the rectangle coverage map.
        let mut corners = 0;
        let mut largest = (0., 0u8);
        for f in patches.clone() {
            let x = [f.lo[u] == 0., f.hi[u] == width];
            let y = [f.lo[v] == 0., f.hi[v] == width];
            for j in 0..2 {
                for i in 0..2 {
                    if x[i] && y[j] {
                        corners |= 1 << (2 * j + i);
                    }
                }
            }
            let area = (f.hi[u] - f.lo[u]) * (f.hi[v] - f.lo[v]);
            if area >= largest.0 {
                largest = (area, f.mat);
            }
        }
        if corners != 15 {
            return None;
        }
        // Sweep the rectangle edges. Between two X edges the face is covered
        // exactly when every Y interval is covered. Overlapping pieces count
        // independently, so adding a second layer never opens a hole.
        let Sweep { edges, ys, strips } = self;
        edges.clear();
        ys.clear();
        for f in patches {
            let y = [f.lo[v], f.hi[v]].map(coord);
            ys.extend(y);
            edges.push((coord(f.lo[u]), y, 1));
            edges.push((coord(f.hi[u]), y, -1));
        }
        ys.sort_unstable();
        ys.dedup();
        edges.sort_unstable_by_key(|e| e.0);
        strips.clear();
        strips.resize(4 * (ys.len() - 1), Coverage::default());
        let mut prev = 0;
        for &(x, y, change) in edges.iter() {
            if x > prev && strips[0].minimum == 0 {
                return None;
            }
            let range = ys.binary_search(&y[0]).unwrap()..ys.binary_search(&y[1]).unwrap();
            update(strips, 0, 0..ys.len() - 1, &range, change);
            prev = x;
        }
        Some(largest.1)
    }
}

// Clipped coordinates are nonnegative. Their bit patterns sort in numeric
// order once both possible signs of zero are represented the same way.
fn coord(v: f64) -> u64 {
    if v == 0. {
        0
    } else {
        v.to_bits()
    }
}

#[derive(Clone, Copy, Default)]
struct Coverage {
    whole: i64,
    minimum: i64,
}

fn update(
    tree: &mut [Coverage],
    node: usize,
    span: Range<usize>,
    range: &Range<usize>,
    change: i64,
) {
    if range.start <= span.start && span.end <= range.end {
        tree[node].whole += change;
        tree[node].minimum += change;
        return;
    }
    let mid = span.start + (span.end - span.start) / 2;
    let left = node * 2 + 1;
    if range.start < mid {
        update(tree, left, span.start..mid, range, change);
    }
    if range.end > mid {
        update(tree, left + 1, mid..span.end, range, change);
    }
    tree[node].minimum = tree[node].whole + tree[left].minimum.min(tree[left + 1].minimum);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_faces_survive_fractional_seams_and_overlaps_while_gaps_stay_open() {
        let patch = |x0, x1, y0, y1| Footprint {
            mat: 4,
            full_faces: 4,
            lo: [x0, y0, 3.],
            hi: [x1, y1, 4.],
        };
        let mut faces = vec![
            patch(0., 3.5, 0., 8.),
            patch(3.5, 8., 0., 2.),
            patch(3.5, 8., 2., 8.),
        ];
        let mut sweep = Sweep::default();
        assert_eq!(sweep.tiled_face(&faces, 2, 0, 1, 8.), Some(4));
        assert_eq!(sweep.tiled_face(&faces, 0, 1, 2, 8.), None);
        faces[0].hi[0] = 5.;
        assert_eq!(sweep.tiled_face(&faces, 2, 0, 1, 8.), Some(4));
        faces[0].hi[0] = 3.;
        faces[1].hi[1] = 2.5;
        assert_eq!(sweep.tiled_face(&faces, 2, 0, 1, 8.), None);
    }
}
