//! Sparse edit regions. The header indexes independently deflated 16 m
//! sub-blocks. Every changed voxel carries a material name through the
//! palette, including air for an explicit removal.
use super::GroundStamp;
use crate::kinds::material_id;
use crate::place::{hash_more, hash_of};
use anyhow::{ensure, Context, Result};
use flate2::{bufread::ZlibDecoder, write::ZlibEncoder, Compression};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::Arc;
use voxel_engine::edit::archive::{ChunkRecord, RegionKey};
use voxel_engine::edit::EditPage;
use voxel_engine::material::MaterialRegistry;

const MAGIC: &[u8; 8] = b"LVREG\x01\r\n";
const MAX_BLOCK_BYTES: usize = 2 + 4096 * (3 + 512 + 4096);

#[derive(Serialize, Deserialize)]
struct Header {
    key: RegionKey,
    voxel_m: f64,
    over: GroundStamp,
    palette: BTreeMap<u8, String>,
    blocks: BTreeMap<[u8; 3], Entry>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Entry {
    offset: u64,
    bytes: u32,
    raw: u32,
    hash: u64,
}

struct Pack<'a> {
    header: Header,
    data: &'a [u8],
}

fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    ensure!(bytes.len() >= n, "truncated edit region");
    let (head, tail) = bytes.split_at(n);
    *bytes = tail;
    Ok(head)
}

impl Header {
    fn validate(&self, payload_bytes: u64) -> Result<()> {
        ensure!(
            self.voxel_m == voxel_engine::VOXEL_SIZE_M as f64,
            "unexpected region voxel size"
        );
        let mut end = 0u64;
        for (id, e) in &self.blocks {
            ensure!(
                id.iter().all(|&v| v < 16),
                "invalid edit sub-block coordinate"
            );
            ensure!(
                e.offset == end && (e.raw as usize) <= MAX_BLOCK_BYTES,
                "invalid edit sub-block directory"
            );
            end = end
                .checked_add(u64::from(e.bytes))
                .context("invalid sub-block size")?;
        }
        ensure!(end == payload_bytes, "invalid edit region length");
        Ok(())
    }
}

impl<'a> Pack<'a> {
    fn open(mut bytes: &'a [u8]) -> Result<Self> {
        ensure!(
            take(&mut bytes, MAGIC.len())? == MAGIC,
            "unrecognized edit region format"
        );
        let n = u32::from_le_bytes(take(&mut bytes, 4)?.try_into()?) as usize;
        let header: Header = ron::de::from_bytes(take(&mut bytes, n)?)?;
        header.validate(bytes.len() as u64)?;
        Ok(Self {
            header,
            data: bytes,
        })
    }

    fn compressed(&self, entry: &Entry) -> &[u8] {
        &self.data[entry.offset as usize..entry.offset as usize + entry.bytes as usize]
    }
}

fn encode_block(chunks: &[&ChunkRecord]) -> Vec<u8> {
    let mut raw = (chunks.len() as u16).to_le_bytes().to_vec();
    for chunk in chunks {
        let [x, y, z] = chunk.local.map(|c| u16::from(c % 16));
        raw.extend((x | y << 4 | z << 8).to_le_bytes());
        let full = chunk.rows.iter().all(|&row| row == u16::MAX);
        let uniform = chunk.materials.len() == 1;
        raw.push(u8::from(full) | (u8::from(uniform) << 1));
        if !full {
            for &row in chunk.rows.iter() {
                raw.extend(row.to_le_bytes());
            }
        }
        raw.extend(&chunk.materials);
    }
    raw
}

pub(super) fn encode(
    key: RegionKey,
    chunks: &[ChunkRecord],
    stamp: &GroundStamp,
    materials: &MaterialRegistry,
    previous: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    let mut palette = BTreeMap::new();
    for chunk in chunks {
        groups
            .entry(chunk.local.map(|c| c / 16))
            .or_default()
            .push(chunk);
        for &m in &chunk.materials {
            let name = materials.name(m);
            ensure!(!name.is_empty(), "no material name for voxel id {m}");
            palette.entry(m).or_insert_with(|| name.to_string());
        }
    }
    let prior = previous.map(Pack::open).transpose()?;
    let mut header = Header {
        key,
        voxel_m: voxel_engine::VOXEL_SIZE_M as f64,
        over: stamp.clone(),
        palette,
        blocks: BTreeMap::new(),
    };
    let mut payload = Vec::new();
    for (id, mut group) in groups {
        group.sort_unstable_by_key(|c| c.local);
        let raw = encode_block(&group);
        let hash = hash_of(&raw);
        let at = payload.len();
        let retained = prior.as_ref().and_then(|old| {
            let e = old.header.blocks.get(&id)?;
            (e.hash == hash && e.raw as usize == raw.len()).then(|| old.compressed(e))
        });
        if let Some(bytes) = retained {
            payload.extend_from_slice(bytes);
        } else {
            let mut zip = ZlibEncoder::new(&mut payload, Compression::fast());
            zip.write_all(&raw)?;
            zip.finish()?;
        }
        header.blocks.insert(
            id,
            Entry {
                offset: at.try_into()?,
                bytes: (payload.len() - at).try_into()?,
                raw: raw.len().try_into()?,
                hash,
            },
        );
    }
    let header = ron::to_string(&header)?;
    let mut out = Vec::with_capacity(12 + header.len() + payload.len());
    out.extend(MAGIC);
    out.extend(u32::try_from(header.len())?.to_le_bytes());
    out.extend(header.as_bytes());
    out.extend(payload);
    Ok(out)
}

pub(super) fn decode_blocks(
    mut reader: impl Read,
    length: u64,
    expected: RegionKey,
    stamp: &GroundStamp,
    materials: &MaterialRegistry,
    mut restore: impl FnMut(&[ChunkRecord], Arc<dyn EditPage>) -> Result<()>,
) -> Result<u64> {
    let mut prefix = [0; 12];
    reader.read_exact(&mut prefix)?;
    ensure!(&prefix[..8] == MAGIC, "unrecognized edit region format");
    let n = u32::from_le_bytes(prefix[8..].try_into()?) as usize;
    let payload = length
        .checked_sub(12 + n as u64)
        .context("truncated edit region header")?;
    let mut header_bytes = vec![0; n];
    reader.read_exact(&mut header_bytes)?;
    let mut digest = hash_more(hash_of(&prefix), &header_bytes);
    let header: Header = ron::de::from_bytes(&header_bytes)?;
    header.validate(payload)?;
    ensure!(
        header.key == expected && header.over == *stamp,
        "edit region does not match its index"
    );
    let mut ids = [None; 256];
    for (&old, name) in &header.palette {
        ids[old as usize] = Some(if old == 0 {
            ensure!(name == "air", "material zero must be air");
            0
        } else {
            material_id(materials, name)
                .with_context(|| format!("missing edit material {name:?}"))?
        });
    }
    let ids = Arc::new(ids);
    for (&block, &entry) in &header.blocks {
        let mut compressed = vec![0; entry.bytes as usize];
        reader.read_exact(&mut compressed)?;
        digest = hash_more(digest, &compressed);
        let page = ValidatedPage {
            block,
            entry,
            ids: ids.clone(),
            compressed: compressed.into_boxed_slice(),
        };
        let records = page.decode()?;
        restore(&records, Arc::new(page))?;
    }
    Ok(digest)
}

struct ValidatedPage {
    block: [u8; 3],
    entry: Entry,
    ids: Arc<[Option<u8>; 256]>,
    compressed: Box<[u8]>,
}

impl EditPage for ValidatedPage {
    fn backing_bytes(&self) -> usize {
        self.compressed.len()
    }

    fn records(&self) -> Vec<ChunkRecord> {
        self.decode()
            .expect("immutable edit page validated on open")
    }
}

impl ValidatedPage {
    fn decode(&self) -> Result<Vec<ChunkRecord>> {
        let e = &self.entry;
        let mut chunks = Vec::new();
        let mut decoder = ZlibDecoder::new(&*self.compressed);
        let mut raw = Vec::new();
        decoder
            .by_ref()
            .take(u64::from(e.raw) + 1)
            .read_to_end(&mut raw)?;
        ensure!(
            raw.len() == e.raw as usize
                && decoder.total_in() == u64::from(e.bytes)
                && hash_of(&raw) == e.hash,
            "damaged edit sub-block"
        );
        let mut bytes = raw.as_slice();
        let n = u16::from_le_bytes(take(&mut bytes, 2)?.try_into()?);
        ensure!((1..=4096).contains(&n), "invalid chunk count");
        for _ in 0..n {
            let key = u16::from_le_bytes(take(&mut bytes, 2)?.try_into()?);
            let flags = take(&mut bytes, 1)?[0];
            ensure!(key < 4096 && flags <= 3, "invalid edit chunk header");
            let local = [0, 1, 2].map(|a| self.block[a] * 16 + ((key >> (4 * a)) & 15) as u8);
            let mut rows = Box::new([u16::MAX; 256]);
            if flags & 1 == 0 {
                for row in rows.iter_mut() {
                    *row = u16::from_le_bytes(take(&mut bytes, 2)?.try_into()?);
                }
            }
            let count = rows.iter().map(|r| r.count_ones() as usize).sum::<usize>();
            ensure!(count > 0, "empty edit chunk");
            let len = if flags & 2 != 0 { 1 } else { count };
            let materials = take(&mut bytes, len)?
                .iter()
                .map(|&m| self.ids[m as usize].context("unknown edit palette index"))
                .collect::<Result<_>>()?;
            chunks.push(ChunkRecord {
                local,
                rows,
                materials,
            });
        }
        ensure!(bytes.is_empty(), "unexpected trailing chunk bytes");
        chunks.sort_unstable_by_key(|chunk| chunk.local);
        ensure!(
            chunks.windows(2).all(|w| w[0].local != w[1].local),
            "duplicate edit chunk"
        );
        Ok(chunks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_engine::{edit::EditLayer, material::Material};

    #[test]
    fn unchanged_subblocks_reuse_their_compressed_data_and_damage_fails_loading() {
        let mut materials = MaterialRegistry::new();
        materials.set(4, "stone", Material::solid([0.3; 3], 0., 0.));
        let stamp = GroundStamp {
            generator: "core:flat".into(),
            version: 1,
            probe: 5,
            basis: super::super::ProbeBasis::Ground,
        };
        let key = [-1, 0, 0];
        let mut edits = EditLayer::default();
        for x in [-4000, -2000] {
            for z in 0..64 {
                edits.set([x, 0, z], 4);
            }
        }
        let make = |edits: &EditLayer, old: Option<&[u8]>| {
            encode(key, &edits.stored_regions()[&key], &stamp, &materials, old).unwrap()
        };
        let first = make(&edits, None);
        edits.set([-2000, 2, 4], 0);
        let second = make(&edits, Some(&first));
        assert_ne!(first, second);
        let a = Pack::open(&first).unwrap();
        let b = Pack::open(&second).unwrap();
        let mut same = 0;
        for (block, e) in &a.header.blocks {
            if a.compressed(e) == b.compressed(&b.header.blocks[block]) {
                same += 1;
            }
        }
        assert_eq!(same, 1);
        assert_eq!(make(&edits, None), second);
        let mut corrupt = second.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(decode_blocks(
            &corrupt[..],
            corrupt.len() as u64,
            key,
            &stamp,
            &materials,
            |_, _| Ok(())
        )
        .is_err());
        assert!(decode_blocks(
            &second[..second.len() - 1],
            (second.len() - 1) as u64,
            key,
            &stamp,
            &materials,
            |_, _| Ok(())
        )
        .is_err());
    }
}
