//! An embedded edit pack. The checkpoint protects this directory and palette
//! with its manifest checksum. Its compressed 16 m blocks use the authored codec.
use super::super::SavedShape;
use super::*;
use std::sync::Mutex;

/// Marks an I/O or checksum failure from a saved Play voxel page.
#[derive(Debug)]
pub struct SessionVoxelRead;
impl std::fmt::Display for SessionVoxelRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("reading saved Play voxel page")
    }
}
impl std::error::Error for SessionVoxelRead {}

#[derive(Clone)]
enum Bytes {
    Spill {
        file: Arc<snapshot::SnapshotFile>,
        at: u64,
    },
    Packed(Arc<[u8]>),
    File {
        file: Arc<Mutex<File>>,
        at: u64,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Block {
    region: RegionKey,
    block: [u8; 3],
    compressed: u32,
    raw: u32,
    hash: u64,
    packed_hash: u64,
    chunks: Vec<[u8; 8]>,
    materials: Vec<u8>,
    #[serde(skip)]
    data: Option<Bytes>,
}

impl Block {
    fn bytes(&self) -> Result<Arc<[u8]>> {
        let payload = match self
            .data
            .as_ref()
            .context("unbound session voxel payload")?
        {
            Bytes::Packed(data) => data.clone(),
            Bytes::Spill { file, at } => {
                let mut file = file.open()?;
                file.seek(SeekFrom::Start(*at))?;
                let mut out = vec![0; self.compressed as usize];
                file.read_exact(&mut out)?;
                out.into()
            }
            Bytes::File { file, at } => {
                let mut f = file.lock().unwrap();
                f.seek(SeekFrom::Start(*at))?;
                let mut out = vec![0; self.compressed as usize];
                f.read_exact(&mut out)?;
                out.into()
            }
        };
        ensure!(
            hash_of(&payload) == self.packed_hash,
            "session voxel checksum mismatch in region {:?} block {:?}",
            self.region,
            self.block
        );
        Ok(payload)
    }
}

struct Page {
    block: Block,
    ids: Arc<[Option<u8>; 256]>,
}

impl EditPage for Page {
    fn records(&self) -> Vec<ChunkRecord> {
        self.try_records().expect("reading game voxel page")
    }
    fn try_records(&self) -> Result<Vec<ChunkRecord>> {
        let b = &self.block;
        let entry = Entry {
            offset: 0,
            bytes: b.compressed,
            raw: b.raw,
            hash: b.hash,
        };
        decode(b.block, entry, &self.ids, &b.bytes()?)
    }
    fn backing_bytes(&self) -> usize {
        if matches!(self.block.data, Some(Bytes::Packed(_))) {
            self.block.compressed as usize
        } else {
            0
        }
    }
    fn file_bytes(&self) -> usize {
        if matches!(
            self.block.data,
            Some(Bytes::File { .. } | Bytes::Spill { .. })
        ) {
            self.block.compressed as usize
        } else {
            0
        }
    }
}

/// Exact mutable Play-layer state, separate from the authored scene. The
/// serialized directory is accompanied by its compressed bytes in a slot.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionEdits {
    shapes: Vec<SavedShape>,
    palette: BTreeMap<u8, String>,
    blocks: Vec<Block>,
}

impl SessionEdits {
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty() && self.blocks.is_empty()
    }

    /// Attach a stable, open file without reading any compressed payload.
    pub fn bind(&mut self, file: File, start: u64) -> Result<()> {
        let end = file.metadata()?.len();
        let file = Arc::new(Mutex::new(file));
        let mut at = start;
        let mut last = None;
        for block in &mut self.blocks {
            ensure!(
                last.is_none_or(|key| key < (block.region, block.block))
                    && block.block.iter().all(|&c| c < 16)
                    && (2..=MAX_BLOCK_BYTES).contains(&(block.raw as usize))
                    && (1..=MAX_BLOCK_BYTES + MAX_BLOCK_BYTES / 100 + 1024)
                        .contains(&(block.compressed as usize))
                    && (1..=4096).contains(&block.chunks.len()),
                "invalid session voxel block directory"
            );
            last = Some((block.region, block.block));
            block.data = Some(Bytes::File {
                file: file.clone(),
                at,
            });
            at = at
                .checked_add(u64::from(block.compressed))
                .context("session voxel archive too large")?;
        }
        ensure!(at == end, "truncated or extended session voxel payload");
        Ok(())
    }

    pub fn write_payload(&self, to: &mut dyn Write) -> Result<()> {
        for block in &self.blocks {
            to.write_all(&block.bytes().context(SessionVoxelRead)?)?;
        }
        Ok(())
    }

    fn spill(&mut self) -> Result<()> {
        if !self
            .blocks
            .iter()
            .any(|b| matches!(b.data, Some(Bytes::Packed(_))))
        {
            return Ok(());
        }
        let (backing, mut out) = snapshot::SnapshotDir::spill()?;
        let backing = Arc::new(backing);
        let mut at = 0u64;
        for b in &mut self.blocks {
            let Some(Bytes::Packed(bytes)) = &b.data else {
                continue;
            };
            out.write_all(bytes)?;
            b.data = Some(Bytes::Spill {
                file: backing.clone(),
                at,
            });
            at += u64::from(b.compressed);
        }
        Ok(())
    }

    fn generation(&self) -> Result<u64> {
        Ok(hash_of(ron::to_string(self)?.as_bytes()))
    }

    fn layer(&self, materials: &MaterialRegistry, budget: usize) -> Result<EditLayer> {
        let shapes = self
            .shapes
            .iter()
            .map(|s| s.record(materials))
            .collect::<Result<Vec<_>>>()?;
        let mut layer = EditLayer::from_records(&shapes, &BTreeMap::new())?;
        layer.set_clean_budget(budget);
        let mut ids = [None; 256];
        for (&id, name) in &self.palette {
            ids[id as usize] = Some(
                materials
                    .id(name)
                    .with_context(|| format!("missing session voxel material {name:?}"))?,
            );
        }
        let ids = Arc::new(ids);
        for block in &self.blocks {
            let mut chunks = block
                .chunks
                .iter()
                .map(|c| outline::unpack_summary(block.block, c))
                .collect::<Result<Vec<_>>>()?;
            for chunk in &mut chunks {
                chunk.first =
                    ids[chunk.first as usize].context("unknown session voxel material")?;
                if chunk.solid != 0 {
                    chunk.solid =
                        ids[chunk.solid as usize].context("unknown solid session material")?;
                }
            }
            layer.restore_page_index(
                block.region,
                &chunks,
                Arc::new(Page {
                    block: block.clone(),
                    ids: ids.clone(),
                }),
                0,
            )?;
        }
        layer.mark_archive_saved(self.generation()?);
        Ok(layer)
    }

    fn capture(
        layer: &EditLayer,
        materials: &MaterialRegistry,
        old: Option<&Self>,
    ) -> Result<Self> {
        let shapes = layer
            .stored_shapes()
            .into_iter()
            .map(|s| SavedShape::capture(s, materials))
            .collect::<Result<_>>()?;
        // A change of material IDs requires re-encoding old blocks. The
        // common case copies their immutable compressed ranges on publication.
        let old = old.filter(|old| {
            old.palette
                .iter()
                .all(|(&id, name)| materials.name(id) == name)
        });
        let changed = old
            .map(|old| {
                layer
                    .try_stored_changes(old.generation()?)
                    .context(SessionVoxelRead)
            })
            .transpose()?
            .flatten();
        let mut result = Self {
            shapes,
            ..Self::default()
        };
        let records = match changed {
            Some(records) => {
                let old = old.unwrap();
                result.palette = old.palette.clone();
                result.blocks.extend(
                    old.blocks
                        .iter()
                        .filter(|b| !records.contains_key(&b.region))
                        .cloned(),
                );
                records
            }
            None => layer.try_stored_regions().context(SessionVoxelRead)?,
        };
        for (region, records) in records {
            let mut groups = BTreeMap::<_, Vec<_>>::new();
            for record in &records {
                for &id in &record.materials {
                    let name = materials.name(id);
                    ensure!(!name.is_empty(), "unknown session voxel material {id}");
                    result.palette.entry(id).or_insert_with(|| name.to_owned());
                }
                groups
                    .entry(record.local.map(|c| c / 16))
                    .or_default()
                    .push(record);
            }
            for (block, mut group) in groups {
                group.sort_by_key(|r| r.local);
                let raw = encode_block(&group);
                let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
                zip.write_all(&raw)?;
                let bytes = zip.finish()?;
                let used: std::collections::BTreeSet<_> = group
                    .iter()
                    .flat_map(|r| r.materials.iter().copied())
                    .collect();
                result.blocks.push(Block {
                    materials: used.into_iter().collect(),
                    region,
                    block,
                    raw: raw.len().try_into()?,
                    compressed: bytes.len().try_into()?,
                    hash: hash_of(&raw),
                    packed_hash: hash_of(&bytes),
                    chunks: group
                        .into_iter()
                        .map(|r| Ok(outline::pack_summary(&ChunkSummary::from_record(r)?)))
                        .collect::<Result<_>>()?,
                    data: Some(Bytes::Packed(bytes.into())),
                });
            }
        }
        let used: std::collections::BTreeSet<_> = result
            .blocks
            .iter()
            .flat_map(|b| b.materials.iter().copied())
            .collect();
        result.palette.retain(|id, _| used.contains(id));
        result.blocks.sort_by_key(|b| (b.region, b.block));
        Ok(result)
    }
}

impl crate::Scene {
    pub fn capture_session_edits(&self, base: Option<&SessionEdits>) -> Result<SessionEdits> {
        ensure!(self.playing(), "a runtime voxel checkpoint requires Play");
        self.voxels()?
            .read(|l| SessionEdits::capture(l, self.materials(), base))
    }

    /// Put dirty Play chunks on private disk before travelling away. A
    /// replacement is installed only while the captured revision is current.
    pub fn spill_session_edits(&self, base: &SessionEdits) -> Result<SessionEdits> {
        ensure!(self.playing(), "spilling runtime voxels requires Play");
        let source = self.voxels()?;
        let (mut pack, revision) = source.read(|live| -> Result<_> {
            Ok((
                SessionEdits::capture(live, self.materials(), Some(base))?,
                source.revision(),
            ))
        })?;
        pack.spill()?;
        let layer = pack.layer(self.materials(), self.session_edit_page_budget())?;
        source.edit(|live| -> Result<()> {
            ensure!(
                source.revision() == revision,
                "Play voxel edits changed during spill"
            );
            *live = layer;
            Ok(())
        })?;
        Ok(pack)
    }

    /// Install into a fresh Play session before advancing its simulation.
    pub fn restore_session_edits(&self, pack: &SessionEdits) -> Result<()> {
        ensure!(self.playing(), "restoring runtime voxels requires Play");
        let layer = pack.layer(self.materials(), self.session_edit_page_budget())?;
        let source = self.voxels()?;
        source.edit(|live| {
            ensure!(live.is_empty(), "restore into an empty Play voxel layer");
            *live = layer;
            Ok(())
        })
    }
}
