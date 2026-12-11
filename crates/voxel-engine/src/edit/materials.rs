//! Material storage for one edited metre. The separate written mask decides
//! whether a value is visible, so air (zero) is an ordinary palette entry.

#[derive(Clone)]
pub(super) enum Materials {
    Uniform(u8),
    Exception { base: u8, index: u16, value: u8 },
    Pair { ids: [u8; 2], bits: Box<[u16; 256]> },
    Indexed(Box<Palette>),
    Dense(Box<[u8; 4096]>),
}

#[derive(Clone)]
pub(super) struct Palette {
    ids: [u8; 16],
    len: u8,
    indices: [u8; 2048],
}

impl Materials {
    /// The archive already has the whole block in written-cell order. Choose
    /// its representation once, avoiding per-voxel promotion and palette search.
    /// The caller checks the masks and the number of values before decoding.
    pub fn decode(rows: &[u16; 256], values: &[u8]) -> Self {
        let base = values[0];
        let Some(second) = values.iter().position(|&m| m != base) else {
            return Self::Uniform(base);
        };
        let other = values[second];
        let rest = &values[second + 1..];
        // The exception can also be the first written voxel in archive order.
        let first_is_exception = second == 1 && rest.iter().all(|&m| m == other);
        if first_is_exception || rest.iter().all(|&m| m == base) {
            let (mut left, base, value) = if first_is_exception {
                (0, other, base)
            } else {
                (second, base, other)
            };
            for (row, &set) in rows.iter().enumerate() {
                let n = set.count_ones() as usize;
                if left < n {
                    let mut bits = set;
                    for _ in 0..left {
                        bits &= bits - 1;
                    }
                    let index = row as u16 * 16 + bits.trailing_zeros() as u16;
                    return Self::Exception { base, index, value };
                }
                left -= n;
            }
            unreachable!("validated material count");
        }
        if let Some(bits) = pair_bits(rows, values, base, other) {
            return Self::Pair {
                ids: [base, other],
                bits,
            };
        }

        let mut ids = [0; 16];
        let mut lookup = [u8::MAX; 256];
        let mut len = 0;
        for &id in values {
            if lookup[id as usize] == u8::MAX {
                if len == ids.len() {
                    let mut dense = Box::new([0; 4096]);
                    scatter(rows, values, |i, m| dense[i] = m);
                    return Self::Dense(dense);
                }
                lookup[id as usize] = len as u8;
                ids[len] = id;
                len += 1;
            }
        }
        let mut palette = Box::new(Palette {
            ids,
            len: len as u8,
            indices: [0; 2048],
        });
        scatter(rows, values, |i, m| palette.write(i, lookup[m as usize]));
        Self::Indexed(palette)
    }

    pub fn uniform(&self) -> Option<u8> {
        if let Self::Uniform(m) = self {
            Some(*m)
        } else {
            None
        }
    }

    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Uniform(_) | Self::Exception { .. } => 0,
            Self::Pair { bits, .. } => size_of_val(bits.as_ref()),
            Self::Indexed(palette) => size_of_val(palette.as_ref()),
            Self::Dense(values) => values.len(),
        }
    }

    #[inline]
    pub fn get(&self, i: usize) -> u8 {
        match self {
            Self::Uniform(m) => *m,
            Self::Exception { base, index, value } => {
                if i == usize::from(*index) {
                    *value
                } else {
                    *base
                }
            }
            Self::Pair { ids, bits } => ids[usize::from((bits[i / 16] >> (i % 16)) & 1)],
            Self::Indexed(palette) => palette.get(i),
            Self::Dense(values) => values[i],
        }
    }

    #[inline]
    pub fn set(&mut self, i: usize, m: u8) {
        match self {
            Self::Uniform(base) if m == *base => return,
            Self::Exception { base, index, value } => {
                if i == *index as usize {
                    if m == *base {
                        *self = Self::Uniform(m);
                    } else {
                        *value = m;
                    }
                    return;
                }
                if m == *base {
                    return;
                }
            }
            Self::Pair { ids, bits } => {
                if m == ids[0] {
                    bits[i / 16] &= !(1 << (i % 16));
                    return;
                }
                if m == ids[1] {
                    bits[i / 16] |= 1 << (i % 16);
                    return;
                }
            }
            Self::Indexed(palette) => {
                if let Some(id) = palette.find(m) {
                    palette.write(i, id as u8);
                    return;
                }
            }
            Self::Dense(values) => {
                values[i] = m;
                return;
            }
            Self::Uniform(_) => {}
        }
        self.grow(i, m);
    }

    // Keep allocations and whole-block conversions out of repeated writes.
    #[inline(never)]
    fn grow(&mut self, i: usize, m: u8) {
        match self {
            Self::Uniform(base) => {
                *self = Self::Exception {
                    base: *base,
                    index: i as u16,
                    value: m,
                };
            }
            Self::Exception { base, index, value } => {
                let first = usize::from(*index);
                if m == *value {
                    let mut bits = Box::new([0; 256]);
                    bits[first / 16] = 1 << (first % 16);
                    bits[i / 16] |= 1 << (i % 16);
                    *self = Self::Pair {
                        ids: [*base, *value],
                        bits,
                    };
                } else {
                    let mut palette = Palette::three(*base, *value, m);
                    palette.write(first, 1);
                    palette.write(i, 2);
                    *self = Self::Indexed(palette);
                }
            }
            Self::Pair { ids, bits } => {
                let mut palette = Palette::three(ids[0], ids[1], m);
                for (row, &mask) in bits.iter().enumerate() {
                    let mut occupied = mask;
                    while occupied != 0 {
                        let x = occupied.trailing_zeros() as usize;
                        palette.write(16 * row + x, 1);
                        occupied &= occupied - 1;
                    }
                }
                palette.write(i, 2);
                *self = Self::Indexed(palette);
            }
            Self::Indexed(palette) => {
                let len = usize::from(palette.len);
                if len < palette.ids.len() {
                    palette.ids[len] = m;
                    palette.len += 1;
                    palette.write(i, len as u8);
                } else {
                    // A brush can exhaust the palette after only 17 edits.
                    // The rest of the block still maps to the base material.
                    let mut values = Box::new([palette.ids[0]; 4096]);
                    for (row, indices) in palette.indices.chunks_exact(8).enumerate() {
                        if indices != [0; 8] {
                            for (x, &pair) in indices.iter().enumerate() {
                                let at = row * 16 + x * 2;
                                values[at] = palette.ids[(pair & 15) as usize];
                                values[at + 1] = palette.ids[(pair >> 4) as usize];
                            }
                        }
                    }
                    values[i] = m;
                    *self = Self::Dense(values);
                }
            }
            Self::Dense(_) => unreachable!("all material IDs fit"),
        }
    }
}

impl Palette {
    fn find(&self, m: u8) -> Option<usize> {
        let len = usize::from(self.len);
        #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
        // SAFETY: the target guarantees SSE2. The conversion is by value.
        unsafe {
            use std::arch::x86_64::*;
            let matched = _mm_cmpeq_epi8(bytemuck::cast(self.ids), _mm_set1_epi8(m as i8));
            let i = _mm_movemask_epi8(matched).trailing_zeros() as usize;
            (i < len).then_some(i)
        }
        #[cfg(not(all(target_arch = "x86_64", target_feature = "sse2")))]
        self.ids[..len].iter().position(|&v| v == m)
    }

    fn three(a: u8, b: u8, c: u8) -> Box<Self> {
        let mut palette = Box::new(Self {
            ids: [0; 16],
            len: 3,
            indices: [0; 2048],
        });
        palette.ids[..3].copy_from_slice(&[a, b, c]);
        palette
    }

    #[inline]
    fn get(&self, i: usize) -> u8 {
        let index = (self.indices[i / 2] >> (4 * (i % 2))) & 15;
        self.ids[usize::from(index)]
    }

    fn write(&mut self, i: usize, index: u8) {
        let shift = 4 * (i % 2);
        let byte = &mut self.indices[i / 2];
        *byte = (*byte & !(15 << shift)) | (index << shift);
    }
}

// Compare sixteen consecutive material IDs, then deposit as many bits as
// this row has writes. Reading ahead into the next row is safe because the
// entire block must use the same two IDs. Pad only the final short reads.
#[cfg(all(
    target_arch = "x86_64",
    target_feature = "bmi2",
    target_feature = "sse2"
))]
fn pair_bits(rows: &[u16; 256], mut values: &[u8], a: u8, b: u8) -> Option<Box<[u16; 256]>> {
    use std::arch::x86_64::*;
    let mut bits = [0; 256];
    for (word, &row) in bits.iter_mut().zip(rows) {
        if row == 0 {
            continue;
        }
        let bytes = if let Some(&chunk) = values.first_chunk::<16>() {
            chunk
        } else {
            let mut tail = [a; 16];
            tail[..values.len()].copy_from_slice(values);
            tail
        };
        // SAFETY: this implementation is compiled only with SSE2 and BMI2.
        // All intrinsics operate on values, including the padded tail.
        unsafe {
            let v = bytemuck::cast(bytes);
            let first = _mm_cmpeq_epi8(v, _mm_set1_epi8(a as i8));
            let second = _mm_cmpeq_epi8(v, _mm_set1_epi8(b as i8));
            if _mm_movemask_epi8(_mm_or_si128(first, second)) != 0xffff {
                return None;
            }
            *word = _pdep_u32(_mm_movemask_epi8(second) as u32, row as u32) as u16;
        }
        values = &values[row.count_ones() as usize..];
    }
    Some(Box::new(bits))
}

#[cfg(any(
    test,
    not(all(
        target_arch = "x86_64",
        target_feature = "bmi2",
        target_feature = "sse2"
    ))
))]
fn pair_bits_scalar(rows: &[u16; 256], values: &[u8], a: u8, b: u8) -> Option<Box<[u16; 256]>> {
    if !values.iter().all(|&m| m == a || m == b) {
        return None;
    }
    let mut bits = Box::new([0; 256]);
    scatter(rows, values, |i, m| {
        bits[i / 16] |= u16::from(m == b) << (i % 16)
    });
    Some(bits)
}

#[cfg(not(all(
    target_arch = "x86_64",
    target_feature = "bmi2",
    target_feature = "sse2"
)))]
use pair_bits_scalar as pair_bits;

fn scatter(rows: &[u16; 256], values: &[u8], mut write: impl FnMut(usize, u8)) {
    let mut values = values.iter();
    for (row, &set) in rows.iter().enumerate() {
        let mut bits = set;
        while bits != 0 {
            write(
                16 * row + bits.trailing_zeros() as usize,
                *values.next().unwrap(),
            );
            bits &= bits - 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{archive::ChunkRecord, EditLayer, EditPage};
    use std::sync::Arc;

    #[test]
    fn pair_unpack_matches_scalar_for_every_tail_and_rejects_a_third_id() {
        for width in 0..=16 {
            let mut rows = [0; 256];
            rows[1] = 0x5001;
            rows[5] = 0xfcc3;
            rows[153] = 0xffff;
            rows[255] = ((1u32 << width) - 1) as u16;
            let count: usize = rows.iter().map(|r| r.count_ones() as usize).sum();
            let mut ids: Vec<_> = (0..count)
                .map(|i| if i % 3 == 0 { 0 } else { 251 })
                .collect();
            assert_eq!(
                pair_bits(&rows, &ids, 0, 251),
                pair_bits_scalar(&rows, &ids, 0, 251)
            );
            for i in 0..count {
                let old = std::mem::replace(&mut ids[i], 73);
                assert!(pair_bits(&rows, &ids, 0, 251).is_none());
                ids[i] = old;
            }
        }
    }

    #[test]
    fn decode_obeys_sparse_row_order_at_each_palette_size() {
        let rows = std::array::from_fn(|i| ((i as u16).wrapping_mul(49157)) ^ 0x1130);
        let written: Vec<usize> = (0..4096)
            .filter(|&i| rows[i / 16] & (1 << (i % 16)) != 0)
            .collect();
        for colors in [1, 2, 3, 16, 17, 256] {
            let mut values: Vec<u8> = (0..written.len())
                .map(|v| ((v % colors) * 255) as u8)
                .collect();
            let decoded = Materials::decode(&rows, &values);
            for (&i, &value) in written.iter().zip(&values) {
                assert_eq!(decoded.get(i), value, "cell {i} with {colors} materials");
            }
            if colors == 1 {
                *values.last_mut().unwrap() = 255;
                let single = Materials::decode(&rows, &values);
                assert_eq!(single.heap_bytes(), 0);
                for (&i, &value) in written.iter().zip(&values) {
                    assert_eq!(single.get(i), value);
                }
                values.reverse();
                let first = Materials::decode(&rows, &values);
                assert_eq!(first.heap_bytes(), 0);
                for (&i, &value) in written.iter().zip(&values) {
                    assert_eq!(first.get(i), value);
                }
            }
        }
    }

    #[test]
    fn a_third_id_replaces_the_second_even_at_an_existing_bit() {
        let mut values = Materials::Uniform(7);
        for i in [0, 1, 9, 33, 4095] {
            values.set(i, 0);
        }
        values.set(1, 255);
        for i in 0..4096 {
            let expected = match i {
                0 | 9 | 33 | 4095 => 0,
                1 => 255,
                _ => 7,
            };
            assert_eq!(values.get(i), expected);
        }
    }

    #[test]
    fn promotion_preserves_all_4096_cells_including_air_and_high_ids() {
        let mut values = Materials::Uniform(253);
        let mut expected = [253; 4096];
        for (i, m, bytes) in [(4095, 0, 0), (4095, 253, 0), (17, 0, 0), (32, 0, 512)] {
            values.set(i, m);
            expected[i] = m;
            assert_eq!(values.heap_bytes(), bytes);
            assert_eq!(values.get(i), m);
        }
        for colors in [2, 3, 16, 17, 256] {
            for i in 0..4096 {
                let at = (i * 401) % 4096;
                let id = match i % colors {
                    0 => 253,
                    1 => 0,
                    x => x as u8,
                };
                values.set(at, id);
                expected[at] = id;
            }
            let bytes = match colors {
                2 => 512,
                3..=16 => size_of::<Palette>(),
                _ => 4096,
            };
            assert_eq!(values.heap_bytes(), bytes);
            for (i, &m) in expected.iter().enumerate() {
                assert_eq!(values.get(i), m, "cell {i} with {colors} materials");
            }
        }
    }

    struct Page(ChunkRecord);

    impl EditPage for Page {
        fn records(&self) -> Vec<ChunkRecord> {
            vec![self.0.clone()]
        }
        fn backing_bytes(&self) -> usize {
            0
        }
        fn rebind(&self, ids: &[Option<u8>; 256]) -> Option<Arc<dyn EditPage>> {
            let mut record = self.0.clone();
            for m in &mut record.materials {
                *m = ids[*m as usize]?;
            }
            Some(Arc::new(Page(record)))
        }
    }

    #[test]
    fn rebind_ignores_displaced_ids_in_writable_palettes() {
        let record = ChunkRecord {
            local: [0; 3],
            rows: Box::new([u16::MAX; 256]),
            materials: vec![253],
        };
        let mut layer = EditLayer::default();
        layer.set_clean_budget(0);
        layer
            .restore_page(
                [0; 3],
                std::slice::from_ref(&record),
                Arc::new(Page(record.clone())),
            )
            .unwrap();
        for (x, m) in [(16, 77), (17, 0), (18, 55), (16, 253)] {
            layer.set([x, 0, 0], m);
        }
        let mut ids = [None; 256];
        ids[0] = Some(0);
        ids[253] = Some(99);
        assert!(layer.rebind_pages(&[], &ids).is_err());
        ids[55] = Some(42);
        let mapped = layer.rebind_pages(&[], &ids).unwrap().unwrap();
        assert_eq!(mapped.residency().page_loads, 0);
        assert_eq!(mapped.get([0; 3]), Some(99));
        assert_eq!(mapped.residency().clean_bytes, 0);
        assert_eq!(mapped.get([16, 0, 0]), Some(99));
        assert_eq!(mapped.get([17, 0, 0]), Some(0));
        assert_eq!(mapped.get([18, 0, 0]), Some(42));
        assert_eq!(mapped.get([19, 0, 0]), None);
    }

    #[test]
    fn clean_budget_charges_compact_materials_and_writes_survive_eviction() {
        let record = ChunkRecord {
            local: [0; 3],
            rows: Box::new([u16::MAX; 256]),
            materials: (0..4096).map(|i| [0, 255][i % 2]).collect(),
        };
        let mut layer = EditLayer::default();
        layer.set_clean_budget(900);
        layer
            .restore_page(
                [-1, 0, 0],
                std::slice::from_ref(&record),
                Arc::new(Page(record.clone())),
            )
            .unwrap();
        assert_eq!(layer.get([-4096, 0, 0]), Some(0));
        assert_eq!(layer.get([-4081, 15, 15]), Some(255));
        assert_eq!(layer.residency().clean_bytes, 0);
        assert_eq!(layer.residency().page_loads, 2);
        layer.set_clean_budget(1200);
        assert_eq!(layer.get([-4096, 0, 0]), Some(0));
        assert_eq!(layer.get([-4081, 15, 15]), Some(255));
        let stats = layer.residency();
        assert!((1024..=1200).contains(&stats.clean_bytes));
        assert_eq!(stats.page_loads, 3);
        assert_eq!(layer.stored_regions()[&[-1, 0, 0]], [record]);
        layer.set([-4095, 0, 0], 13);
        layer.set_clean_budget(0);
        assert_eq!(layer.residency().clean_bytes, 0);
        for x in 0..16 {
            let expected = if x == 1 {
                13
            } else if x % 2 == 0 {
                0
            } else {
                255
            };
            assert_eq!(layer.get([-4096 + x, 0, 0]), Some(expected));
        }
        let saved = layer.stored_regions();
        let loaded = EditLayer::from_records(&[], &saved).unwrap();
        assert_eq!(loaded.stored_regions(), saved);
    }
}
