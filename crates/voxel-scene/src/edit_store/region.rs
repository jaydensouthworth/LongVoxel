//! Sparse edit regions. The header indexes independently deflated 16 m
//! sub-blocks. Every changed voxel carries a material name through the
//! palette, including air for an explicit removal.
mod outline;
mod walking;
pub use walking::{SessionEdits, SessionVoxelRead};
mod snapshot;
use super::GroundStamp;
use crate::kinds::material_id;
use crate::place::{hash_more, hash_of};
use anyhow::{ensure, Context, Result};
use flate2::{bufread::ZlibDecoder, write::ZlibEncoder, Compression};
use serde::{Deserialize, Serialize};
pub(super) use snapshot::SnapshotDir;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use voxel_engine::edit::archive::{ChunkRecord, RegionKey};
use voxel_engine::edit::{ChunkSummary, EditLayer, EditPage};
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
                e.offset == end
                    && (2..=MAX_BLOCK_BYTES).contains(&(e.raw as usize))
                    && (1..=MAX_BLOCK_BYTES + MAX_BLOCK_BYTES / 100 + 1024)
                        .contains(&(e.bytes as usize)),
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

pub(super) fn write_outline(
    path: &Path,
    bytes: &[u8],
    records: &[ChunkRecord],
    revision: u64,
) -> Result<()> {
    let pack = Pack::open(bytes)?;
    let mut blocks = BTreeMap::new();
    for r in records {
        let key = r.local.map(|c| c / 16);
        blocks
            .entry(key)
            .or_insert_with(|| {
                (
                    hash_of(pack.compressed(&pack.header.blocks[&key])),
                    Vec::new(),
                )
            })
            .1
            .push(ChunkSummary::from_record(r)?);
    }
    let header_hash = hash_of(&bytes[..bytes.len() - pack.data.len()]);
    for (_, summaries) in blocks.values_mut() {
        summaries.sort_unstable_by_key(|r| r.local);
    }
    outline::publish(
        &path.with_extension("lvi"),
        &outline::encode(revision, header_hash, &blocks),
    )
}

pub(super) fn open(
    path: &Path,
    snapshot: &Arc<SnapshotDir>,
    expected: RegionKey,
    revision: u64,
    stamp: &GroundStamp,
    materials: &MaterialRegistry,
    layer: &mut EditLayer,
) -> Result<()> {
    let pinned = snapshot.pin(path, revision)?;
    let copied = pinned.copied;
    let mut file = pinned.open()?;
    let length = file.metadata()?.len();
    let mut prefix = [0; 12];
    file.read_exact(&mut prefix)?;
    ensure!(&prefix[..8] == MAGIC, "unrecognized edit region format");
    let n = u32::from_le_bytes(prefix[8..].try_into()?) as usize;
    let base = 12 + n as u64;
    let payload = length
        .checked_sub(base)
        .context("truncated edit region header")?;
    let mut header_bytes = vec![0; n];
    file.read_exact(&mut header_bytes)?;
    drop(file);
    let header_hash = hash_more(hash_of(&prefix), &header_bytes);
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
    let backing = Arc::new(Backing {
        file: pinned,
        path: path.to_owned(),
        base,
    });
    let index_path = path.with_extension("lvi");
    let mut blocks = outline::load(&index_path, revision, header_hash, &header).ok();
    let legacy = blocks.is_none();
    let identity =
        std::array::from_fn(|i| header.palette.contains_key(&(i as u8)).then_some(i as u8));
    let mut digest = header_hash;
    let mut generated = BTreeMap::new();
    for (&block, &entry) in &header.blocks {
        let (packed_hash, summaries) = if let Some(index) = &mut blocks {
            index.remove(&block).context("missing edit index block")?
        } else {
            let compressed = backing.read(&entry)?;
            digest = hash_more(digest, &compressed);
            let records = decode(block, entry, &identity, &compressed)?;
            let summaries = records
                .iter()
                .map(ChunkSummary::from_record)
                .collect::<Result<Vec<_>>>()?;
            let hash = hash_of(&compressed);
            generated.insert(block, (hash, summaries.clone()));
            (hash, summaries)
        };
        let resolved = summaries
            .iter()
            .map(|r| {
                let id = |m: u8| ids[m as usize].context("unknown edit index palette ID");
                Ok(ChunkSummary {
                    first: id(r.first)?,
                    solid: if r.solid == 0 { 0 } else { id(r.solid)? },
                    ..*r
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let page = FilePage {
            block,
            entry,
            ids: ids.clone(),
            backing: backing.clone(),
            packed_hash,
        };
        layer.restore_page_index(
            expected,
            &resolved,
            Arc::new(page),
            u64::from(entry.bytes) * (u64::from(legacy) + u64::from(copied)),
        )?;
    }
    if legacy {
        ensure!(digest == revision, "damaged edit region");
        let bytes = outline::encode(revision, header_hash, &generated);
        if let Err(e) = outline::publish(&index_path, &bytes) {
            log::debug!("could not cache {}: {e:#}", index_path.display());
        }
    }
    Ok(())
}

struct Backing {
    file: snapshot::SnapshotFile,
    path: PathBuf,
    base: u64,
}

impl Backing {
    fn read(&self, entry: &Entry) -> Result<Vec<u8>> {
        let mut file = self.file.open()?;
        file.seek(SeekFrom::Start(self.base + entry.offset))?;
        let mut compressed = vec![0; entry.bytes as usize];
        file.read_exact(&mut compressed)?;
        Ok(compressed)
    }
}

#[derive(Clone)]
struct FilePage {
    block: [u8; 3],
    entry: Entry,
    ids: Arc<[Option<u8>; 256]>,
    backing: Arc<Backing>,
    packed_hash: u64,
}

impl EditPage for FilePage {
    fn backing_bytes(&self) -> usize {
        0
    }
    fn file_bytes(&self) -> usize {
        self.entry.bytes as usize
    }
    fn copied_file_bytes(&self) -> usize {
        if self.backing.file.copied {
            self.file_bytes()
        } else {
            0
        }
    }
    fn rebind(&self, mapping: &[Option<u8>; 256]) -> Option<Arc<dyn EditPage>> {
        let mut ids = *self.ids;
        for current in ids.iter_mut().flatten() {
            *current = mapping[*current as usize]?;
        }
        let ids = if ids == *self.ids {
            self.ids.clone()
        } else {
            Arc::new(ids)
        };
        Some(Arc::new(FilePage {
            ids,
            ..self.clone()
        }))
    }
    fn records(&self) -> Vec<ChunkRecord> {
        self.try_records().expect("reading authored edit page")
    }
    fn try_records(&self) -> Result<Vec<ChunkRecord>> {
        let read = || {
            let compressed = self.backing.read(&self.entry)?;
            ensure!(
                hash_of(&compressed) == self.packed_hash,
                "damaged compressed edit sub-block"
            );
            decode(self.block, self.entry, &self.ids, &compressed)
        };
        read().with_context(|| {
            format!(
                "reading {} block {:?}",
                self.backing.path.display(),
                self.block
            )
        })
    }
}

fn decode(
    block: [u8; 3],
    e: Entry,
    ids: &[Option<u8>; 256],
    compressed: &[u8],
) -> Result<Vec<ChunkRecord>> {
    let mut chunks = Vec::new();
    let mut decoder = ZlibDecoder::new(compressed);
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
        let local = [0, 1, 2].map(|a| block[a] * 16 + ((key >> (4 * a)) & 15) as u8);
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
            .map(|&m| ids[m as usize].context("unknown edit palette index"))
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
        let dir = std::env::temp_dir().join(format!("lv-corrupt-edit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("broken.lvr");
        for bytes in [corrupt.as_slice(), &second[..second.len() - 1]] {
            std::fs::write(&path, bytes).unwrap();
            let mut layer = EditLayer::default();
            layer.set_clean_budget(1000);
            assert!(open(
                &path,
                &SnapshotDir::new().unwrap(),
                key,
                hash_of(&second),
                &stamp,
                &materials,
                &mut layer
            )
            .is_err());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
