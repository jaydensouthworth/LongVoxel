//! A small brush still writes exact sparse voxels. Pay for the archive,
//! chunk lookup and ancestor updates once per touched metre.

use super::{cells_in, Cover, EditChunk, EditLayer, Materials, Shape, CHUNK};

impl Shape {
    /// Exact X masks, in the same row order as the chunk's written mask.
    pub(super) fn mask_in(&self, o: [i64; 3]) -> Option<([u16; 256], u16)> {
        let (lo, hi) = self.bounds();
        if (0..3).any(|a| hi[a] < o[a] || lo[a] > o[a] + (CHUNK - 1)) {
            return None;
        }
        let l = [0, 1, 2].map(|a| lo[a].max(o[a]));
        let h = [0, 1, 2].map(|a| hi[a].min(o[a] + (CHUNK - 1)));
        let cover = self.cover(l, h);
        if cover == Cover::None {
            return None;
        }
        if l == o && h == o.map(|v| v + (CHUNK - 1)) && cover == Cover::All {
            return Some(([u16::MAX; 256], 4096));
        }
        let span = (u16::MAX << (l[0] - o[0])) & (u16::MAX >> (15 - (h[0] - o[0])));
        let mut rows = [0; 256];
        let mut count = 0;
        let sphere = match (*self, cover) {
            (Shape::Ball { c, r }, Cover::Some) => {
                // Keep the sum in the same order as Shape::holds. Factoring
                // out Y and Z must not move a voxel on the sphere boundary.
                let dx: [f64; 16] = std::array::from_fn(|x| {
                    let d = (o[0] + x as i64) as f64 + 0.5 - c[0];
                    d * d
                });
                Some((dx, c, r * r))
            }
            _ => None,
        };
        for z in l[2]..=h[2] {
            for y in l[1]..=h[1] {
                let mut mask = span;
                if let Some((dx, c, radius_sq)) = &sphere {
                    let dy = y as f64 + 0.5 - c[1];
                    let dz = z as f64 + 0.5 - c[2];
                    let mut inside = 0;
                    for (x, d) in dx.iter().enumerate() {
                        inside |= u16::from(d + dy * dy + dz * dz <= *radius_sq) << x;
                    }
                    mask &= inside;
                }
                rows[((z - o[2]) * CHUNK + (y - o[1])) as usize] = mask;
                count += mask.count_ones() as u16;
            }
        }
        (count != 0).then_some((rows, count))
    }
}

impl EditLayer {
    pub(super) fn paint(&mut self, shape: Shape, lo: [i64; 3], hi: [i64; 3], mat: u8) {
        if (0..3).any(|a| lo[a] > hi[a]) {
            return;
        }
        if lo == hi {
            if shape.holds(lo) {
                self.set(lo, mat);
            }
            return;
        }
        for key in cells_in(lo, hi, CHUNK) {
            let o = key.map(|n| n * CHUNK);
            if let Some((rows, count)) = shape.mask_in(o) {
                self.paint_rows(key, rows, count, mat);
            }
        }
    }

    pub(super) fn paint_rows(&mut self, key: [i64; 3], rows: [u16; 256], count: u16, mat: u8) {
        if !self.promote(&key) {
            return;
        }
        let Some(chunk) = self.chunks.get_mut(&key) else {
            self.insert_paint(key, rows, count, mat);
            return;
        };
        let had = chunk.put != 0;
        chunk.paint(&rows, count, mat);
        let has = chunk.put != 0;
        if had != has {
            self.put_crossed(key, has);
        }
    }

    // Promotion preserves the existing index. Only a new chunk needs this.
    pub(super) fn insert_paint(&mut self, key: [i64; 3], set: [u16; 256], count: u16, mat: u8) {
        let put = if mat == 0 { 0 } else { count };
        self.chunks.insert(
            key,
            Box::new(EditChunk {
                set,
                mats: Materials::Uniform(mat),
                put,
            }),
        );
        self.index_chunk(key, mat != 0);
    }
}

impl EditChunk {
    #[inline]
    pub(super) fn write(&mut self, row: usize, x: usize, mat: u8) {
        let bit = 1 << x;
        let at = x + 16 * row;
        let was_solid = self.set[row] & bit != 0 && self.mat(at) != 0;
        self.set[row] |= bit;
        self.mats.set(at, mat);
        self.put = self.put + u16::from(mat != 0) - u16::from(was_solid);
    }

    fn paint(&mut self, rows: &[u16; 256], count: u16, mat: u8) {
        if self.set.iter().zip(rows).all(|(old, new)| old & !new == 0) {
            self.set = *rows;
            self.mats = Materials::Uniform(mat);
            self.put = if mat == 0 { 0 } else { count };
            return;
        }
        if let Materials::Uniform(base) = self.mats {
            if base == mat {
                for (written, &mask) in self.set.iter_mut().zip(rows) {
                    if mat != 0 {
                        self.put += (mask & !*written).count_ones() as u16;
                    }
                    *written |= mask;
                }
                return;
            }
            if count > 1 {
                self.mats = Materials::Pair {
                    ids: [base, mat],
                    bits: Box::new([0; 256]),
                };
            }
        }
        if let Materials::Pair { ids, bits } = &mut self.mats {
            if ids.contains(&mat) {
                // Only already-written cells can lose a solid here.
                let mut removed = 0u16;
                for ((written, word), &mask) in self.set.iter_mut().zip(bits.iter_mut()).zip(rows) {
                    let solid = if ids[0] == 0 {
                        *word
                    } else if ids[1] == 0 {
                        !*word
                    } else {
                        u16::MAX
                    };
                    removed += (*written & mask & solid).count_ones() as u16;
                    if mat == ids[1] {
                        *word |= mask;
                    } else {
                        *word &= !mask;
                    }
                    *written |= mask;
                }
                self.put = self.put - removed + if mat == 0 { 0 } else { count };
                return;
            }
        }
        for (row, &mask) in rows.iter().enumerate() {
            let mut mask = mask;
            while mask != 0 {
                self.write(row, mask.trailing_zeros() as usize, mat);
                mask &= mask - 1;
            }
        }
    }
}

#[test]
fn block_brush_agrees_with_writing_every_voxel() {
    let mut paint = EditLayer::default();
    let mut single = EditLayer::default();
    for step in 0..50i64 {
        let shape = match step % 5 {
            0 => Shape::Box {
                lo: [-14, -3, -9],
                hi: [19, 16, 12],
            },
            1 => Shape::Ball {
                c: [step as f64 / 4., -0.5, 1.25],
                r: 14.25,
            },
            2 => Shape::Box {
                lo: [-33, 1, 2],
                hi: [24, 1, 2],
            },
            3 => Shape::Ball {
                c: [-15.5, 1.5, 0.5],
                r: 0.0,
            },
            _ => Shape::Ball {
                c: [-1.0, 2.0, 3.0],
                r: 0.4,
            },
        };
        let mat = if step % 3 == 0 { 0 } else { 255 - step as u8 };
        let (lo, hi) = paint.fill(shape, mat);
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    if shape.holds([x, y, z]) {
                        single.set([x, y, z], mat);
                    }
                }
            }
        }
        assert_eq!(paint.index, single.index);
        assert_eq!(paint.put, single.put);
        assert_eq!(
            paint.stored_regions(),
            single.stored_regions(),
            "step {step}"
        );
        for (key, chunk) in &paint.chunks {
            assert_eq!(chunk.put, single.chunks[key].put);
        }
    }
}
