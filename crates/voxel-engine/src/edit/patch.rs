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
            let Some((mask, _)) = brush.mask_in(origin) else {
                continue;
            };
            let source = self.try_chunk(&key)?.expect("indexed edit chunk");
            let mut rows = Vec::new();
            for (row, (&bits, mask)) in source.set.iter().zip(mask).enumerate() {
                let keep = bits & mask;
                if keep != 0 {
                    rows.push((row as u8, keep));
                }
            }
            if rows.is_empty() {
                continue;
            }
            let mut materials = Vec::new();
            if let Some(id) = source.mats.uniform() {
                materials.push(id);
            } else {
                for &(row, mut bits) in &rows {
                    while bits != 0 {
                        materials.push(
                            source.mat(16 * usize::from(row) + bits.trailing_zeros() as usize),
                        );
                        bits &= bits - 1;
                    }
                }
                if materials.iter().all(|m| *m == materials[0]) {
                    materials = vec![materials[0]];
                }
            }
            chunks.push(PatchChunk {
                origin,
                rows,
                materials,
            });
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

    fn clear_captured(&mut self, before: &EditPatch) -> Result<()> {
        // The inverse already identifies every displaced cell. Reuse it so
        // a round trip does not evaluate a sphere once per written voxel.
        for chunk in &before.chunks {
            let key = chunk.origin.map(|n| n.div_euclid(CHUNK));
            if before
                .brush
                .cover(chunk.origin, chunk.origin.map(|x| x + (CHUNK - 1)))
                == Cover::All
            {
                if self.remove_chunk(&key) {
                    self.put_crossed(key, false);
                }
                self.unindex_chunk(key);
                continue;
            }
            if !self.promote(&key) {
                self.archive_status()?;
            }
            let current = self.chunks.get_mut(&key).expect("captured chunk");
            let had = current.put != 0;
            let mut count = 0;
            for &(row, bits) in &chunk.rows {
                current.set[usize::from(row)] &= !bits;
                count += bits.count_ones() as u16;
            }
            current.put -= match chunk.materials.as_slice() {
                [0] => 0,
                [_] => count,
                values => values.iter().filter(|&&m| m != 0).count() as u16,
            };
            let (lost, empty) = (had && current.put == 0, !current.any());
            if lost {
                self.put_crossed(key, false);
            }
            if empty {
                self.chunks.remove(&key);
                self.unindex_chunk(key);
            }
        }
        Ok(())
    }

    fn write_chunks(&mut self, chunks: &[PatchChunk]) -> Result<()> {
        for chunk in chunks {
            let key = chunk.origin.map(|n| n.div_euclid(CHUNK));
            let mut set = [0; 256];
            let mut count = 0;
            for &(row, bits) in &chunk.rows {
                set[usize::from(row)] = bits;
                count += bits.count_ones() as u16;
            }
            if let [mat] = chunk.materials.as_slice() {
                self.paint_rows(key, set, count, *mat);
                continue;
            }
            if !self.promote(&key) {
                self.archive_status()?;
            }
            let Some(current) = self.chunks.get_mut(&key) else {
                let put = chunk.materials.iter().filter(|&&m| m != 0).count() as u16;
                let mats = super::Materials::decode(&set, &chunk.materials);
                self.chunks
                    .insert(key, Box::new(super::EditChunk { set, mats, put }));
                self.index_chunk(key, put != 0);
                continue;
            };
            let had = current.put != 0;
            let mut values = chunk.materials.iter();
            for &(row, mut bits) in &chunk.rows {
                while bits != 0 {
                    let x = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    current.write(usize::from(row), x, *values.next().unwrap());
                }
            }
            let has = current.put != 0;
            if had != has {
                self.put_crossed(key, has);
            }
        }
        self.archive_status()
    }

    /// Paste an x-fastest grid of fine voxel materials as one edit.
    /// Omit zeroes to stamp a silhouette, or include them to carve voids.
    /// Capture the whole target box for exact, in-order undo. Touch the
    /// spatial index once per chunk, including for multi-material rows.
    pub fn paste(
        &mut self,
        lo: [i64; 3],
        size: [u32; 3],
        cells: &[u8],
        include_air: bool,
    ) -> Result<EditPatch> {
        let [w, h, d] = size.map(|s| s as usize);
        ensure!(
            !size.contains(&0)
                && w.checked_mul(h).and_then(|n| n.checked_mul(d)) == Some(cells.len()),
            "stamp dimensions do not match material data"
        );
        let hi = std::array::from_fn(|a| lo[a].saturating_add(i64::from(size[a]) - 1));
        let shape = Shape::Box { lo, hi };
        shape.validate()?;
        self.archive_status()?;
        let before = self.capture(shape)?;
        let start = lo.map(|v| v.div_euclid(CHUNK) * CHUNK);
        let mut chunk = PatchChunk {
            origin: start,
            rows: Vec::with_capacity(256),
            materials: Vec::with_capacity(4096),
        };
        for z in (start[2]..=hi[2]).step_by(CHUNK as usize) {
            for y in (start[1]..=hi[1]).step_by(CHUNK as usize) {
                for x in (start[0]..=hi[0]).step_by(CHUNK as usize) {
                    chunk.origin = [x, y, z];
                    chunk.rows.clear();
                    chunk.materials.clear();
                    let first = lo[0].max(x);
                    let n = (hi[0].min(x + CHUNK - 1) - first + 1) as usize;
                    for k in lo[2].max(z)..=hi[2].min(z + CHUNK - 1) {
                        for j in lo[1].max(y)..=hi[1].min(y + CHUNK - 1) {
                            let index = (first - lo[0]) as usize
                                + w * ((j - lo[1]) as usize + h * (k - lo[2]) as usize);
                            let row = &cells[index..index + n];
                            let bits = if include_air {
                                chunk.materials.extend_from_slice(row);
                                u16::MAX >> (16 - n)
                            } else {
                                let mut bits = 0u16;
                                for (i, &m) in row.iter().enumerate() {
                                    if m != 0 {
                                        bits |= 1 << i;
                                        chunk.materials.push(m);
                                    }
                                }
                                bits
                            };
                            if bits != 0 {
                                let row = ((k - z) * CHUNK + (j - y)) as u8;
                                chunk.rows.push((row, bits << (first - x)));
                            }
                        }
                    }
                    if let Some(&m) = chunk.materials.first() {
                        if chunk.materials.iter().all(|&v| v == m) {
                            chunk.materials.truncate(1);
                        }
                        self.write_chunks(std::slice::from_ref(&chunk))?;
                    }
                }
            }
        }
        Ok(before)
    }

    /// Restore sparse overrides and the original sequence of any shapes
    /// they had covered. Adjacent writes, even in the same chunk, survive.
    pub fn restore(&mut self, patch: &EditPatch) -> EditPatch {
        self.try_restore(patch)
            .expect("restoring authored voxel patch")
    }

    pub fn try_restore(&mut self, patch: &EditPatch) -> Result<EditPatch> {
        let before = self.capture(patch.brush)?;
        self.clear_captured(&before)?;
        self.write_chunks(&patch.chunks)?;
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
    fn mixed_paste_matches_individual_writes_and_preserves_prior_shapes() -> Result<()> {
        let lo = [-33, -2, 15];
        let size = [51, 29, 19];
        let cells = (0..size.iter().product::<u32>())
            .map(|i| if i % 5 < 2 { 0 } else { 1 + (i % 255) as u8 })
            .collect::<Vec<_>>();
        for include_air in [false, true] {
            let mut original = EditLayer::default();
            original.fill(
                Shape::Box {
                    lo: [-100, -50, -200],
                    hi: [210, 30, 310],
                },
                5,
            );
            original.set([-32, 0, 24], 0);
            original.set([-34, -2, 15], 119);
            for i in -31..20 {
                original.set([i, 4, 16], (40 + i) as u8);
            }
            let copy =
                || EditLayer::from_records(&original.stored_shapes(), &original.stored_regions());
            let mut layer = copy()?;
            let mut expected = copy()?;
            let undo = layer.paste(lo, size, &cells, include_air)?;
            for (i, &m) in cells.iter().enumerate() {
                if include_air || m != 0 {
                    let i = i as i64;
                    expected.set(
                        [lo[0] + i % 51, lo[1] + i / 51 % 29, lo[2] + i / (51 * 29)],
                        m,
                    );
                }
            }
            assert_eq!(layer.stored_regions(), expected.stored_regions());
            assert_eq!(layer.stored_shapes(), expected.stored_shapes());
            let redo = layer.try_restore(&undo)?;
            assert_eq!(layer.stored_regions(), original.stored_regions());
            assert_eq!(layer.stored_shapes(), original.stored_shapes());
            layer.try_restore(&redo)?;
            assert_eq!(layer.stored_regions(), expected.stored_regions());
            assert!(layer.paste([i64::MAX; 3], size, &cells, false).is_err());
            assert!(layer.paste(lo, size, &cells[1..], false).is_err());
            assert_eq!(layer.stored_regions(), expected.stored_regions());
        }
        Ok(())
    }

    #[test]
    fn mixed_strokes_restore_exact_sparse_rows_and_leave_neighbours_alone() {
        let mut original = EditLayer::default();
        // Both signs, including air and more than sixteen materials per chunk.
        for z in -3i64..=5 {
            for y in -5i64..=4 {
                for x in -20i64..=20 {
                    if (x + y + z) % 4 != 1 {
                        original.set([x, y, z], (x + 7 * y + 13 * z).rem_euclid(21) as u8);
                    }
                }
            }
        }
        for brush in [
            Shape::Box {
                lo: [-16, -1, -2],
                hi: [17, 3, 5],
            },
            Shape::Ball {
                c: [-2.5, 1.5, 0.5],
                r: 12.,
            },
        ] {
            let mut layer = EditLayer::from_records(&[], &original.stored_regions()).unwrap();
            let undo = layer.capture(brush).unwrap();
            layer.fill(brush, 0);
            let outside = [19, 2, 4];
            layer.set(outside, 255);
            let later = layer.stored_regions();
            let redo = layer.try_restore(&undo).unwrap();
            let mut expected = EditLayer::from_records(&[], &original.stored_regions()).unwrap();
            expected.set(outside, 255);
            assert_eq!(layer.stored_regions(), expected.stored_regions());
            assert_eq!(layer.put, expected.put);
            assert_eq!(layer.try_restore(&redo).unwrap(), undo);
            assert_eq!(layer.stored_regions(), later);
        }
    }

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
