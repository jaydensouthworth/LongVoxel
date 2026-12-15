//! Immutable material records shared by leaves in a streamed world.
//!
//! Keep the GPU format and the cache format unchanged. The initial upload
//! has a word-aligned dictionary at the front of the ordinary byte pool.
//! Only the suffix belongs to the allocator. Every reference into the
//! prefix is read-only, including new leaves installed during streaming.
use crate::world::{GpuNode, Palette, World, META_LEAF, META_MATERIAL_PAIR};
use rayon::prelude::*;

const EMPTY: u32 = u32::MAX;
const CANDIDATE: u32 = 1 << 31;
const PAGE: usize = 64 * 1024;

/// A bounded directory of common leaf payloads. The table is CPU-only.
/// The GPU accesses the original bytes directly through the leaf base.
#[derive(Default)]
#[must_use = "a compacted world must retain its dictionary for Streamer::from_shared"]
pub struct SharedMaterials {
    index: Vec<u32>,
    bytes: Vec<u8>,
}

#[inline]
fn payload(node: &GpuNode) -> bool {
    node.meta & META_LEAF != 0 && !node.has_direct_material() && node.mask != [0, 0]
}

#[inline]
fn hash(bytes: &[u8]) -> usize {
    // Whole words, including one overlapping tail for odd lengths. This
    // only selects a candidate. Every lookup verifies all the bytes.
    const K: u64 = 0x9e3779b97f4a7c15;
    let mut h = (bytes.len() as u64).wrapping_mul(K);
    let (words, tail) = bytes.as_chunks::<8>();
    for &word in words {
        h = (h ^ u64::from_le_bytes(word)).wrapping_mul(K);
    }
    if !tail.is_empty() {
        let v = if words.is_empty() {
            let mut padded = [0u8; 8];
            padded[..tail.len()].copy_from_slice(tail);
            u64::from_le_bytes(padded)
        } else {
            u64::from_le_bytes(bytes[bytes.len() - 8..].try_into().unwrap())
        };
        h = (h ^ v).wrapping_mul(K);
    }
    (h ^ (h >> 32)) as usize
}

impl SharedMaterials {
    /// Intern exact duplicates in an unmodified generated world, after
    /// joining its roots and before reserving or uploading GPU buffers.
    /// Prefab tables can hold external addresses into the original pool.
    pub fn compact(world: &mut World, trees: &[super::TreeDesc]) -> Self {
        if world.material_count < 16 << 20
            || world.prefabs.is_some()
            || trees.iter().any(|t| t.prefabs.is_some())
            || world.material_count >= CANDIDATE as usize
            || world.nodes.len() >= CANDIDATE as usize
        {
            return Self::default();
        }
        let slots = (world.material_count / 128)
            .next_power_of_two()
            .min(1 << 22);
        Self::pack(world, slots, 3)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.bytes.len()
    }

    pub(super) fn pack(world: &mut World, slots: usize, stride: usize) -> Self {
        let started = std::time::Instant::now();
        let src = bytemuck::cast_slice::<_, u8>(&world.materials_packed);
        let mut pool = Self {
            index: vec![EMPTY; slots],
            bytes: Vec::new(),
        };
        // Two observations in the sample earn a permanent entry. Unused
        // candidates contain the upper bit and can never be byte indices.
        for node in world.nodes.iter().step_by(stride).filter(|n| payload(n)) {
            let data = node.leaf_payload(src);
            let h = hash(data);
            let entry = &mut pool.index[h & (slots - 1)];
            if *entry & CANDIDATE == 0 {
                continue;
            }
            let tag = CANDIDATE | ((h >> 24) as u32 & 0x7fff_fffe);
            if *entry == tag {
                let at = pool.bytes.len();
                pool.bytes.extend_from_slice(data);
                pool.bytes.resize(pool.bytes.len().next_multiple_of(4), 0);
                *entry = at as u32;
                if pool.bytes.len() >= src.len() / 8 {
                    break;
                }
            } else {
                *entry = tag;
            }
        }
        if pool.bytes.is_empty() {
            return Self::default();
        }

        // Plan independently in pages, then prefix-sum their byte sizes.
        // Include the base when aligning a palette. Page boundaries introduce
        // no slack that the allocator could mistake for living leaves.
        // Keep all private allocation lengths (including palette padding)
        // unchanged. No leaf is rebased before we know the result fits.
        let pages: Vec<_> = world
            .nodes
            .par_chunks(PAGE)
            .map(|nodes| {
                let mut size = 0;
                // Keep one offset only for leaves that own bytes. The
                // write pass walks the same subset in the same order.
                let mut offsets = Vec::with_capacity(nodes.len());
                for node in nodes.iter().filter(|n| payload(n)) {
                    let data = node.leaf_payload(src);
                    offsets.push(pool.find(data).unwrap_or_else(|| {
                        size += data.len() + padding(node);
                        EMPTY
                    }));
                }
                (offsets.into_boxed_slice(), size)
            })
            .collect();
        let start = pool.bytes.len();
        let total = start + pages.iter().map(|p| p.1).sum::<usize>();
        if total >= world.material_count {
            return Self::default();
        }

        let mut packed = vec![0u32; total.div_ceil(4)];
        let (dictionary, mut rest) = bytemuck::cast_slice_mut(&mut packed).split_at_mut(start);
        dictionary.copy_from_slice(&pool.bytes);
        let mut at = start;
        let jobs: Vec<_> = pages
            .into_iter()
            .map(|(offsets, size)| {
                let (dst, next) = std::mem::take(&mut rest).split_at_mut(size);
                rest = next;
                at += size;
                (offsets, at - size, dst)
            })
            .collect();
        world
            .nodes
            .par_chunks_mut(PAGE)
            .zip(jobs)
            .for_each(|(nodes, (offsets, base, dst))| {
                let mut cursor = 0usize;
                let leaves = nodes.iter_mut().filter(|n| payload(n));
                for (node, &off) in leaves.zip(offsets.iter()) {
                    if off != EMPTY {
                        node.base = off;
                    } else {
                        let data = node.leaf_payload(src);
                        let pad = padding(node);
                        let pos = if pad > 0 {
                            (base + cursor).next_multiple_of(4) - base
                        } else {
                            cursor
                        };
                        dst[pos..pos + data.len()].copy_from_slice(data);
                        node.base = (base + cursor) as u32;
                        cursor += data.len() + pad;
                    }
                }
            });
        log::info!(
            "shared material pool: {:.1} MB to {:.1} MB, {:.1} MB shared in {:.2}s",
            world.material_count as f64 / 1e6,
            total as f64 / 1e6,
            start as f64 / 1e6,
            started.elapsed().as_secs_f32()
        );
        world.materials_packed = packed;
        world.material_count = total;
        pool
    }

    #[inline]
    fn find(&self, data: &[u8]) -> Option<u32> {
        let off = self.index[hash(data) & (self.index.len() - 1)];
        if off & CANDIDATE != 0 {
            return None;
        }
        let at = off as usize;
        (self.bytes.get(at..at + data.len()) == Some(data)).then_some(off)
    }

    #[inline]
    pub(super) fn lookup(&self, mats: &[u8], palette: Palette) -> Option<u32> {
        if self.index.is_empty() || mats.is_empty() {
            return None;
        }
        // BNode holds the three alignment bytes at the end, before
        // align_leaf_payload rotates the data to its final location.
        self.find(if palette == Palette::Raw {
            mats
        } else {
            &mats[..mats.len() - 3]
        })
    }

    #[inline]
    pub(super) fn contains(&self, base: u32) -> bool {
        (base as usize) < self.bytes.len()
    }
}

#[inline]
fn padding(node: &GpuNode) -> usize {
    if node.meta & META_MATERIAL_PAIR != 0 {
        3
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{
        align_leaf_payload, leaf_bytes, META_HOMOG, META_INLINE_MATERIAL, META_MATERIAL_QUAD,
        META_SWAY,
    };

    #[test]
    fn mixed_records_cross_pages_without_padding_leaks_or_overwrites() {
        let mut nodes = Vec::new();
        let mut bytes = Vec::<u8>::new();
        // Vary material count, word alignment, mask, and wind data.
        // The common record goes at 0. Deliberately force collisions by
        // giving the directory just a single slot for this first run.
        for i in 0..PAGE + 1025 {
            let base = bytes.len() as u32;
            let mut node = GpuNode {
                meta: META_LEAF,
                base,
                mask: [u32::MAX; 2],
            };
            if i % 9 < 3 {
                bytes.extend(0..64u8);
            } else if i % 9 == 3 {
                node.meta |= META_INLINE_MATERIAL;
                node.base = 25;
            } else if i % 9 == 4 {
                node.meta = META_HOMOG;
                node.base = 12;
            } else if i % 9 == 5 {
                node.mask = [0, 0];
            } else {
                let mask = u64::MAX >> ((i / 9) % 64);
                node.mask = [mask as u32, (mask >> 32) as u32];
                node.meta |= [0, META_MATERIAL_PAIR, META_MATERIAL_QUAD][i % 9 - 6];
                if i % 2 != 0 {
                    node.meta |= META_SWAY;
                }
                let len = leaf_bytes(mask, node.meta);
                let pad = padding(&node);
                bytes.extend((0..len - pad).map(|j| (17 * i + 31 * j) as u8));
                bytes.resize(bytes.len() + pad, 0);
                align_leaf_payload(&mut bytes[base as usize..], base, pad != 0);
            }
            nodes.push(node);
        }
        let len = bytes.len();
        bytes.resize(len.next_multiple_of(4), 0);
        for slots in [1, 4096] {
            let mut w = World {
                material_pairs: true,
                nodes: nodes.clone(),
                materials_packed: bytes
                    .chunks_exact(4)
                    .map(|v| u32::from_ne_bytes(v.try_into().unwrap()))
                    .collect(),
                material_count: len,
                normals_packed: vec![],
                root_size_vox: 256,
                prefabs: None,
            };
            let dictionary = SharedMaterials::pack(&mut w, slots, 1);
            assert!(w.material_count < len);
            let packed = bytemuck::cast_slice(&w.materials_packed);
            assert_eq!(dictionary.bytes, packed[..dictionary.len()]);
            assert_eq!(dictionary.lookup(&bytes[..64], Palette::Raw), Some(0));
            assert_eq!(dictionary.lookup(&[250; 64], Palette::Raw), None);
            let mut end = dictionary.len();
            for (a, b) in nodes.iter().zip(&w.nodes) {
                assert_eq!(a.meta, b.meta);
                assert_eq!(a.mask, b.mask);
                if !payload(a) {
                    assert_eq!(a.base, b.base);
                    continue;
                }
                let raw = a.leaf_payload(&bytes);
                assert_eq!(raw, b.leaf_payload(packed));
                if dictionary.contains(b.base) {
                    let palette = if padding(a) == 0 {
                        Palette::Raw
                    } else if a.meta & META_MATERIAL_QUAD == META_MATERIAL_QUAD {
                        Palette::Quad
                    } else {
                        Palette::Pair
                    };
                    let mut data = raw.to_owned();
                    data.resize(data.len() + padding(a), 0);
                    assert_eq!(dictionary.lookup(&data, palette), Some(b.base));
                } else {
                    assert_eq!(b.base as usize, end);
                    end += raw.len() + padding(a);
                }
            }
            assert_eq!(w.material_count, end);
        }
    }
}
