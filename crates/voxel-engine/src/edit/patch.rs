//! The part of one authored layer displaced by a brush stroke.
use super::{archive::ShapeRecord, Cover, EditLayer, Shape, CHUNK};
use anyhow::{ensure, Result};

/// Written voxels within the brush only, including explicit air. Keeping
/// material overrides distinct from the shapes below lets undo reveal
/// the original surface even when the procedural scene later changes.
#[derive(Clone, Debug, PartialEq)]
pub struct EditPatch {
    brush: Shape,
    chunks: Vec<PatchChunk>,
    shapes: Vec<ShapeRecord>,
}

#[derive(Clone, Debug, PartialEq)]
struct PatchChunk {
    origin: [i64; 3],
    rows: Vec<(u8, u16)>,
    materials: Vec<u8>,
}

impl Shape {
    pub fn validate(&self) -> Result<()> {
        match *self {
            Shape::Ball { c, r } => ensure!(
                c.iter().all(|v| v.is_finite()) && r.is_finite() && r >= 0.,
                "invalid edit sphere"
            ),
            Shape::Box { lo, hi } => ensure!((0..3).all(|i| lo[i] <= hi[i]), "reversed edit box"),
        }
        let (lo, hi) = self.bounds();
        ensure!(
            (0..3).all(|i| lo[i] > i64::MIN / 2 && hi[i] < i64::MAX / 2),
            "edit outside the signed voxel grid"
        );
        Ok(())
    }
}

impl EditPatch {
    pub fn brush(&self) -> Shape {
        self.brush
    }

    /// Visit only stored material values, once per uniform chunk.
    pub fn materials_mut(&mut self) -> impl Iterator<Item = &mut u8> {
        self.shapes.iter_mut().map(|op| &mut op.material).chain(
            self.chunks
                .iter_mut()
                .flat_map(|chunk| chunk.materials.iter_mut()),
        )
    }
}

impl EditLayer {
    /// Capture prior sparse writes and shapes that a fill can displace.
    pub fn capture(&self, brush: Shape) -> Result<EditPatch> {
        brush.validate()?;
        let mut chunks = Vec::new();
        for key in self.chunk_keys_in(brush) {
            let origin = key.map(|k| k * CHUNK);
            let cover = brush.cover(origin, origin.map(|x| x + CHUNK - 1));
            if cover == Cover::None {
                continue;
            }
            let source = self.try_chunk(&key)?.expect("indexed edit chunk");
            let mut chunk = PatchChunk {
                origin,
                rows: Vec::new(),
                materials: Vec::new(),
            };
            for (row, &bits) in source.set.iter().enumerate() {
                let mut keep = 0;
                let mut remaining = bits;
                while remaining != 0 {
                    let x = remaining.trailing_zeros() as usize;
                    remaining &= remaining - 1;
                    let p = [
                        origin[0] + x as i64,
                        origin[1] + (row % 16) as i64,
                        origin[2] + (row / 16) as i64,
                    ];
                    if cover == Cover::All || brush.holds(p) {
                        keep |= 1 << x;
                        chunk.materials.push(source.mat(16 * row + x));
                    }
                }
                if keep != 0 {
                    chunk.rows.push((row as u8, keep));
                }
            }
            if !chunk.rows.is_empty() {
                if chunk.materials.iter().all(|m| *m == chunk.materials[0]) {
                    chunk.materials.truncate(1);
                }
                chunks.push(chunk);
            }
        }
        chunks.sort_unstable_by_key(|c| c.origin);
        let (lo, hi) = brush.bounds();
        let mut ops = Vec::new();
        self.ops_in(lo, hi, &mut ops);
        let shapes = ops
            .into_iter()
            .map(|i| &self.ops[i as usize])
            .filter(|op| brush.holds_all(&op.shape))
            .map(|op| ShapeRecord {
                seq: op.seq,
                shape: op.shape,
                material: op.mat,
                top: op.top,
            })
            .collect();
        Ok(EditPatch {
            brush,
            chunks,
            shapes,
        })
    }

    /// Restore sparse overrides and the original sequence of any shapes
    /// they had covered. Adjacent writes, even in the same chunk, survive.
    pub fn restore(&mut self, patch: &EditPatch) -> EditPatch {
        self.try_restore(patch)
            .expect("restoring authored voxel patch")
    }

    pub fn try_restore(&mut self, patch: &EditPatch) -> Result<EditPatch> {
        let before = self.capture(patch.brush)?;
        self.clear_overrides(patch.brush);
        for chunk in &patch.chunks {
            let mut index = 0;
            for &(row, mut bits) in &chunk.rows {
                while bits != 0 {
                    let x = bits.trailing_zeros() as i64;
                    bits &= bits - 1;
                    let [ox, oy, oz] = chunk.origin;
                    let mat = chunk.materials[if chunk.materials.len() == 1 { 0 } else { index }];
                    self.set(
                        [ox + x, oy + i64::from(row % 16), oz + i64::from(row / 16)],
                        mat,
                    );
                    index += 1;
                }
            }
        }
        if patch.shapes != before.shapes {
            let next_seq = self.next_seq;
            let mut shapes = self.stored_shapes();
            shapes.retain(|op| !patch.brush.holds_all(&op.shape));
            shapes.extend_from_slice(&patch.shapes);
            shapes.sort_unstable_by_key(|op| op.seq);
            self.ops.clear();
            self.fills.clear();
            self.op_bounds = None;
            self.oversized.clear();
            self.op_blocks.iter_mut().for_each(|m| m.clear());
            self.op_level.iter_mut().for_each(|v| v.clear());
            for op in shapes {
                self.keep_at(op.seq, op.shape, op.material, op.top);
            }
            self.next_seq = self.next_seq.max(next_seq);
        }
        Ok(before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_only_the_stroke_even_across_chunk_edges_and_a_capped_shape() {
        let mut layer = EditLayer::default();
        let handle = layer.fill_from_below(
            Shape::Box {
                lo: [-2, 0, 0],
                hi: [2, 12, 2],
            },
            4,
        );
        layer.raise(handle, 2);
        layer.set([-1, 0, 0], 0);
        layer.set([2, 0, 2], 3);
        let before = layer.stored_shapes();
        let brush = Shape::Ball { c: [0.; 3], r: 66. };
        let undo = layer.capture(brush).unwrap();
        layer.fill(brush, 5);
        layer.set([60, 50, 60], 7);
        let redo = layer.restore(&undo);
        assert_eq!(layer.get([-1, 0, 0]), Some(0));
        assert_eq!(layer.get([2, 0, 2]), Some(3));
        assert_eq!(layer.get([0, 6, 0]), None);
        assert_eq!(layer.get([60, 50, 60]), Some(7));
        assert_eq!(layer.stored_shapes(), before);
        let again = layer.restore(&redo);
        assert_eq!(again, undo);
        assert_eq!(layer.get([0, 6, 0]), Some(5));
        layer.restore(&again);
        assert!(layer.raise(handle, 8).is_some());
        assert_eq!(layer.get([0, 6, 0]), Some(4));

        let brush = Shape::Box {
            lo: [62, 0, 0],
            hi: [65, 0, 0],
        };
        let undo = layer.capture(brush).unwrap();
        layer.fill(brush, 1);
        layer.set([66, 0, 0], 2);
        layer.restore(&undo);
        assert_eq!(layer.get([64, 0, 0]), None);
        assert_eq!(layer.get([66, 0, 0]), Some(2));
    }
}
