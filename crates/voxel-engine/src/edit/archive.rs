//! Lossless records for authored edits. Spatial indexes and coarse cells
//! are derived from these records when a region becomes resident.
use super::*;
use anyhow::{ensure, Result};
use std::collections::BTreeMap;

pub type RegionKey = [i64; 3];
/// A 256 m region contains 256 one-metre chunks along each axis.
pub const REGION_CHUNKS: i64 = 256;

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeRecord {
    pub seq: u64,
    pub shape: Shape,
    pub material: u8,
    pub top: i64,
}

/// Values follow the set bits in increasing x, y, z order (x fastest).
/// A uniform chunk stores one byte, including a chunk dug entirely to air.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkRecord {
    pub local: [u8; 3],
    pub rows: Box<[u16; 256]>,
    pub materials: Vec<u8>,
}

impl EditLayer {
    pub fn stored_shapes(&self) -> Vec<ShapeRecord> {
        self.ops
            .iter()
            .filter(|op| !op.dead)
            .map(|op| ShapeRecord {
                seq: op.seq,
                shape: op.shape,
                material: op.mat,
                top: op.top,
            })
            .collect()
    }

    /// Pack only written voxels. Natural history and hash-table order do
    /// not influence the byte representation of a chunk.
    pub fn stored_regions(&self) -> BTreeMap<RegionKey, Vec<ChunkRecord>> {
        let mut regions = BTreeMap::<_, Vec<_>>::new();
        for (key, chunk) in &self.chunks {
            if !chunk.any() {
                continue;
            }
            let region = key.map(|c| c.div_euclid(REGION_CHUNKS));
            let local = key.map(|c| c.rem_euclid(REGION_CHUNKS) as u8);
            let mut materials = vec![chunk.one];
            if chunk.mats.is_some() {
                materials.clear();
                for (row, &set) in chunk.set.iter().enumerate() {
                    let mut bits = set;
                    while bits != 0 {
                        materials.push(chunk.mat(16 * row + bits.trailing_zeros() as usize));
                        bits &= bits - 1;
                    }
                }
                if materials.iter().all(|&m| m == materials[0]) {
                    materials.truncate(1);
                }
            }
            regions.entry(region).or_default().push(ChunkRecord {
                local,
                rows: Box::new(chunk.set),
                materials,
            });
        }
        for chunks in regions.values_mut() {
            chunks.sort_unstable_by_key(|chunk| chunk.local);
        }
        regions
    }

    /// Reconstruct live shape order and rising-water handles before
    /// inserting sparse overrides. Validate a complete replacement off to
    /// the side, so a broken pack cannot partially change a running scene.
    pub fn from_records(
        shapes: &[ShapeRecord],
        regions: &BTreeMap<RegionKey, Vec<ChunkRecord>>,
    ) -> Result<Self> {
        let mut layer = Self::default();
        for record in shapes {
            ensure!(
                record.seq >= layer.next_seq && record.seq < usize::MAX as u64,
                "invalid shape sequence {}",
                record.seq
            );
            match record.shape {
                Shape::Ball { c, r } => ensure!(
                    c.iter().all(|v| v.is_finite()) && r.is_finite() && r >= 0.0,
                    "invalid edit sphere"
                ),
                Shape::Box { lo, hi } => {
                    ensure!((0..3).all(|a| lo[a] <= hi[a]), "reversed edit box")
                }
            }
            let (lo, hi) = record.shape.bounds();
            // The spatial index works in signed fine voxels, including a
            // one-cell halo and a signed difference between the two edges.
            ensure!(
                (0..3).all(|a| lo[a] > i64::MIN / 2 && hi[a] < i64::MAX / 2),
                "edit shape outside coordinate range"
            );
            ensure!(
                record.top == i64::MAX || (lo[1] - 1..=hi[1]).contains(&record.top),
                "invalid fill height"
            );
            layer.keep_at(record.seq, record.shape, record.material, record.top);
        }
        for (&region, records) in regions {
            let origin = region.map(|k| k.checked_mul(REGION_CHUNKS));
            ensure!(
                origin.iter().all(Option::is_some),
                "edit region outside coordinate range"
            );
            for record in records {
                let key = [0, 1, 2].map(|a| origin[a].unwrap() + i64::from(record.local[a]));
                ensure!(
                    key.iter()
                        .all(|&k| k > i64::MIN / CHUNK + 1 && k < i64::MAX / CHUNK - 1),
                    "edit chunk outside coordinate range"
                );
                ensure!(
                    !layer.chunks.contains_key(&key),
                    "duplicate edit chunk {key:?}"
                );
                let count: usize = record.rows.iter().map(|r| r.count_ones() as usize).sum();
                ensure!(
                    count > 0 && (record.materials.len() == 1 || record.materials.len() == count),
                    "invalid edit chunk material count"
                );
                let one = record.materials[0];
                let mut chunk = EditChunk {
                    set: *record.rows,
                    one,
                    mats: None,
                    put: 0,
                };
                if record.materials.len() == 1 {
                    chunk.put = if one == 0 { 0 } else { count as u16 };
                } else {
                    let mut data = Box::new([0; 4096]);
                    let mut values = record.materials.iter();
                    for (row, &set) in chunk.set.iter().enumerate() {
                        let mut bits = set;
                        while bits != 0 {
                            let mat = *values.next().unwrap();
                            data[16 * row + bits.trailing_zeros() as usize] = mat;
                            chunk.put += u16::from(mat != 0);
                            bits &= bits - 1;
                        }
                    }
                    chunk.mats = Some(data);
                }
                if chunk.put > 0 {
                    layer.put_crossed(key, true);
                }
                let mut k = key;
                for level in &mut layer.index {
                    if !level.insert(k) {
                        break;
                    }
                    k = k.map(|c| c.div_euclid(4));
                }
                layer.chunks.insert(key, Box::new(chunk));
            }
        }
        Ok(layer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_records_restore_signed_chunks_capped_shapes_and_handle_sequence() {
        let mut layer = EditLayer::default();
        layer.fill(
            Shape::Box {
                lo: [-90; 3],
                hi: [90; 3],
            },
            1,
        );
        layer.fill(
            Shape::Box {
                lo: [-91; 3],
                hi: [91; 3],
            },
            5,
        );
        let ball = Shape::Ball {
            c: [-3_276_800.125, 120.5, 2.25],
            r: 107.25,
        };
        let lake = layer.fill_from_below(ball, 7);
        layer.raise(lake, 102);
        for sign in [-1, 1] {
            let x = sign * 3_276_800;
            for (p, m) in [([x, 100, 0], 0), ([x + 1, 100, 0], 4), ([x, 500, 0], 2)] {
                layer.set(p, m);
            }
        }
        let shapes = layer.stored_shapes();
        assert_eq!(shapes.iter().map(|s| s.seq).collect::<Vec<_>>(), [1, 2]);
        let regions = layer.stored_regions();
        let mut back = EditLayer::from_records(&shapes, &regions).unwrap();
        assert_eq!(back.stored_shapes(), shapes);
        assert_eq!(back.stored_regions(), regions);
        for sign in [-1, 1] {
            let x = sign * 3_276_800;
            assert_eq!(back.get([x, 100, 0]), Some(0));
            assert_eq!(back.get([x + 1, 100, 0]), Some(4));
            let o = [x, 500, 0].map(|v| v.div_euclid(256) * 256);
            assert_eq!(back.put_in(o, 256), Some(2));
        }
        assert_eq!(back.raise(lake, 117), layer.raise(lake, 117));
        assert_eq!(back.stored_shapes(), layer.stored_shapes());
    }
}
