//! Clean authored chunks keep their spatial index while their decoded pages
//! come and go. A first write takes a private copy outside this cache.
use super::archive::{ChunkRecord, RegionKey, REGION_CHUNKS};
use super::*;
use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::Mutex;

/// An immutable 16 m archive block. Sources bind material names and the
/// file revision at open. An exact read may report an I/O or checksum error.
pub trait EditPage: Send + Sync {
    fn records(&self) -> Vec<ChunkRecord>;
    fn backing_bytes(&self) -> usize;
    fn try_records(&self) -> Result<Vec<ChunkRecord>> {
        Ok(self.records())
    }
    fn file_bytes(&self) -> usize {
        0
    }
    fn copied_file_bytes(&self) -> usize {
        0
    }
    /// Return a view of the same immutable revision under a new material table.
    /// A source without this capability can be exported through exact records.
    fn rebind(&self, _ids: &[Option<u8>; 256]) -> Option<Arc<dyn EditPage>> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkSummary {
    pub local: [u8; 3],
    pub bounds: ([u8; 3], [u8; 3]),
    pub first: u8,
    pub solid: u8,
    pub mixed: bool,
}

impl ChunkSummary {
    pub fn from_record(r: &ChunkRecord) -> Result<Self> {
        let count: usize = r.rows.iter().map(|row| row.count_ones() as usize).sum();
        ensure!(
            count > 0 && (r.materials.len() == 1 || r.materials.len() == count),
            "invalid edit chunk material count"
        );
        Ok(Self {
            local: r.local,
            bounds: EditChunk::bounds(&r.rows),
            first: r.materials[0],
            solid: r.materials.iter().copied().find(|&m| m != 0).unwrap_or(0),
            mixed: r.materials.len() > 1,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditResidency {
    /// Compressed payload retained in heap memory.
    pub packed_bytes: usize,
    /// Compressed payload available in immutable files.
    pub file_bytes: u64,
    /// Compressed payload duplicated into private snapshot files when linking was unavailable.
    pub copied_file_bytes: u64,
    /// Payload bytes read while copying snapshots, validating legacy regions and faulting pages.
    pub payload_read_bytes: u64,
    pub clean_bytes: usize,
    pub clean_budget: usize,
    pub page_loads: u64,
    pub writable_chunks: usize,
}

#[derive(Clone)]
struct ColdChunk {
    page: usize,
    index: usize,
    bounds: ([u8; 3], [u8; 3]),
    first: u8,
    solid: u8,
    mixed: bool,
}

struct Resident {
    chunks: Vec<Arc<EditChunk>>,
    used: u64,
    bytes: usize,
}

#[derive(Default)]
struct Cache {
    pages: HashMap<usize, Resident, Keyed>,
    recent: BTreeMap<u64, usize>,
    bytes: usize,
    loads: u64,
    clock: u64,
    payload_read_bytes: u64,
    failures: BTreeMap<usize, String>,
    // Adjacent queries into a page that cannot fit need only their own chunk.
    last_oversize: Option<usize>,
}

impl Cache {
    fn shrink(&mut self, limit: usize) {
        while self.bytes > limit {
            let (_, id) = self.recent.pop_first().unwrap();
            self.bytes -= self.pages.remove(&id).unwrap().bytes;
        }
    }

    fn get(&mut self, entry: &ColdChunk) -> Option<Arc<EditChunk>> {
        let page = self.pages.get_mut(&entry.page)?;
        if page.used != self.clock {
            self.recent.remove(&page.used);
            self.clock += 1;
            page.used = self.clock;
            self.recent.insert(self.clock, entry.page);
        }
        Some(page.chunks[entry.index].clone())
    }
}

pub(super) struct Archive {
    entries: HashMap<[i64; 3], ColdChunk, Keyed>,
    pages: Vec<Arc<dyn EditPage>>,
    packed: usize,
    file_bytes: u64,
    copied_file_bytes: u64,
    open_read_bytes: u64,
    generation: Option<u64>,
    changed: HashSet<RegionKey, Keyed>,
    budget: usize,
    cache: Mutex<Cache>,
}

pub(super) enum ReadChunk<'a> {
    Writable(&'a EditChunk),
    Clean(Arc<EditChunk>),
}

impl Deref for ReadChunk<'_> {
    type Target = EditChunk;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Writable(chunk) => chunk,
            Self::Clean(chunk) => chunk,
        }
    }
}

impl Archive {
    pub(super) fn visit_bounds(&self, mut visit: impl FnMut(&[i64; 3], ([u8; 3], [u8; 3]))) {
        for (k, c) in &self.entries {
            visit(k, c.bounds);
        }
    }

    pub(super) fn mixed(&self) -> usize {
        self.entries.values().filter(|c| c.mixed).count()
    }

    fn new(budget: usize) -> Self {
        Self {
            entries: HashMap::default(),
            pages: Vec::new(),
            packed: 0,
            file_bytes: 0,
            copied_file_bytes: 0,
            open_read_bytes: 0,
            generation: None,
            changed: HashSet::default(),
            budget,
            cache: Mutex::default(),
        }
    }

    fn read(&self, entry: &ColdChunk) -> Result<Arc<EditChunk>> {
        let mut cache = self.cache.lock().unwrap();
        if let Some(chunk) = cache.get(entry) {
            return Ok(chunk);
        }
        if let Some(error) = cache.failures.get(&entry.page) {
            anyhow::bail!("{error}");
        }
        self.load(entry, &mut cache).inspect_err(|e| {
            log::error!("authored voxel page unavailable: {e:#}");
            cache.failures.insert(entry.page, format!("{e:#}"));
        })
    }

    fn load(&self, entry: &ColdChunk, cache: &mut Cache) -> Result<Arc<EditChunk>> {
        let page = &self.pages[entry.page];
        cache.loads += 1;
        cache.payload_read_bytes += page.file_bytes() as u64;
        let records = page.try_records()?;
        ensure!(entry.index < records.len(), "missing indexed edit chunk");
        // The index knows whether a page is mixed, but its palette sizes are
        // only known on decode. Charge the retained arrays and Arc overhead.
        let mut bytes = std::mem::size_of::<Resident>()
            + records.len() * (std::mem::size_of::<EditChunk>() + 3 * std::mem::size_of::<usize>());
        let requested = || EditChunk::from_record(&records[entry.index]).map(Arc::new);
        if bytes > self.budget || cache.last_oversize == Some(entry.page) {
            return requested();
        }
        let mut chunks = Vec::with_capacity(records.len());
        for record in &records {
            let chunk = EditChunk::from_record(record)?;
            bytes += chunk.mats.heap_bytes();
            chunks.push(Arc::new(chunk));
            if bytes > self.budget {
                cache.last_oversize = Some(entry.page);
                return match chunks.get(entry.index) {
                    Some(ready) => Ok(ready.clone()),
                    None => requested(),
                };
            }
        }
        cache.shrink(self.budget - bytes);
        let result = chunks[entry.index].clone();
        cache.clock += 1;
        let used = cache.clock;
        cache.bytes += bytes;
        cache.recent.insert(used, entry.page);
        cache.pages.insert(
            entry.page,
            Resident {
                chunks,
                used,
                bytes,
            },
        );
        Ok(result)
    }
}

impl EditLayer {
    /// Preserve file-backed geometry, dirty overrides and the clean-page limit
    /// in a snapshot with a different material table. No payload is read.
    pub fn rebind_pages(
        &self,
        shapes: &[archive::ShapeRecord],
        ids: &[Option<u8>; 256],
    ) -> Result<Option<Self>> {
        self.archive_status()?;
        ensure!(
            ids[0] == Some(0) && !ids[1..].contains(&Some(0)),
            "material mapping must preserve air"
        );
        let Some(old) = &self.archive else {
            return Ok(None);
        };
        if old.pages.is_empty() {
            return Ok(None);
        }
        let mut archive = Archive::new(old.budget);
        let id = |m: u8| ids[m as usize].context("missing authored material");
        for page in &old.pages {
            // A deleted material may have survived only in a removed chunk.
            // Full export can then check the exact set of live materials.
            let Some(source) = page.rebind(ids) else {
                return Ok(None);
            };
            archive.pages.push(source);
        }
        archive.entries = old.entries.clone();
        for entry in archive.entries.values_mut() {
            entry.first = id(entry.first)?;
            entry.solid = id(entry.solid)?;
        }
        archive.file_bytes = old.file_bytes;
        archive.copied_file_bytes = old.copied_file_bytes;
        archive.packed = old.packed;
        archive.generation = old.generation;
        archive.changed = old.changed.clone();
        let mut result = Self::from_records(shapes, &BTreeMap::new())?;
        result.index = self.index.clone();
        result.put = self.put.clone();
        for (key, old_chunk) in &self.chunks {
            let mats = if let Some(one) = old_chunk.mats.uniform() {
                Materials::Uniform(id(one)?)
            } else {
                // Only written cells require a mapping. A brush can remove
                // the last use of a material while its palette entry remains.
                let mut next = None;
                for (row, mask) in old_chunk.set.iter().enumerate() {
                    let mut bits = *mask;
                    while bits != 0 {
                        let i = row * 16 + bits.trailing_zeros() as usize;
                        let mapped = id(old_chunk.mat(i))?;
                        next.get_or_insert(Materials::Uniform(mapped))
                            .set(i, mapped);
                        bits &= bits - 1;
                    }
                }
                next.context("empty writable chunk")?
            };
            result.chunks.insert(
                *key,
                Box::new(EditChunk {
                    set: old_chunk.set,
                    mats,
                    put: old_chunk.put,
                }),
            );
        }
        result.archive = Some(Box::new(archive));
        Ok(Some(result))
    }

    /// Maximum retained decoded bytes for immutable authored pages. Dirty
    /// chunks are private to the edit layer and survive clean-page eviction.
    pub fn set_clean_budget(&mut self, bytes: usize) {
        let archive = self
            .archive
            .get_or_insert_with(|| Box::new(Archive::new(bytes)));
        archive.budget = bytes;
        let cache = archive.cache.get_mut().unwrap();
        cache.last_oversize = None;
        cache.shrink(bytes);
    }

    /// Bind a clean snapshot to the immutable manifest used by the caller.
    pub fn mark_archive_saved(&mut self, generation: u64) {
        if let Some(a) = &mut self.archive {
            a.generation = Some(generation);
            a.changed.clear();
        }
    }

    pub fn stored_changes(
        &self,
        generation: u64,
    ) -> Option<std::collections::BTreeMap<RegionKey, Vec<ChunkRecord>>> {
        self.try_stored_changes(generation)
            .expect("reading changed edit regions")
    }

    pub fn try_stored_changes(
        &self,
        generation: u64,
    ) -> Result<Option<BTreeMap<RegionKey, Vec<ChunkRecord>>>> {
        self.archive_status()?;
        let Some(a) = &self.archive else {
            return Ok(None);
        };
        (a.generation == Some(generation))
            .then(|| self.region_records(Some(&a.changed)))
            .transpose()
    }

    pub fn residency(&self) -> EditResidency {
        let mut stats = EditResidency {
            writable_chunks: self.chunks.len(),
            ..Default::default()
        };
        if let Some(archive) = &self.archive {
            let cache = archive.cache.lock().unwrap();
            stats.clean_bytes = cache.bytes;
            stats.page_loads = cache.loads;
            stats.packed_bytes = archive.packed;
            stats.file_bytes = archive.file_bytes;
            stats.copied_file_bytes = archive.copied_file_bytes;
            stats.payload_read_bytes = archive.open_read_bytes + cache.payload_read_bytes;
            stats.clean_budget = archive.budget;
        }
        stats
    }

    /// Register one validated page of chunks in strictly increasing local
    /// coordinate order. All addresses and summaries are checked before
    /// publishing the page to the layer.
    pub fn restore_page(
        &mut self,
        region: RegionKey,
        records: &[ChunkRecord],
        page: Arc<dyn EditPage>,
    ) -> Result<()> {
        let summary = records
            .iter()
            .map(ChunkSummary::from_record)
            .collect::<Result<Vec<_>>>()?;
        self.restore_page_index(region, &summary, page, 0)
    }

    pub fn restore_page_index(
        &mut self,
        region: RegionKey,
        records: &[ChunkSummary],
        page: Arc<dyn EditPage>,
        open_read_bytes: u64,
    ) -> Result<()> {
        let page_id = self
            .archive
            .as_ref()
            .context("missing decoded edit budget")?
            .pages
            .len();
        ensure!(
            (1..=4096).contains(&records.len()),
            "invalid edit page chunk count"
        );
        ensure!(
            records.windows(2).all(|w| w[0].local < w[1].local),
            "unsorted or duplicate edit page chunk"
        );
        let mut entries = Vec::with_capacity(records.len());
        for (index, r) in records.iter().enumerate() {
            let key = Self::archive_key(region, r.local)?;
            ensure!(
                !self.index[0].contains(&key),
                "duplicate edit chunk {key:?}"
            );
            ensure!(
                (0..3).all(|a| r.bounds.0[a] <= r.bounds.1[a] && r.bounds.1[a] < 16),
                "invalid edit chunk bounds"
            );
            entries.push((
                key,
                ColdChunk {
                    page: page_id,
                    index,
                    bounds: r.bounds,
                    first: r.first,
                    solid: r.solid,
                    mixed: r.mixed,
                },
            ));
        }
        for (key, chunk) in &entries {
            self.index_chunk(*key, chunk.solid != 0);
        }
        let archive = self.archive.as_mut().unwrap();
        archive.entries.extend(entries);
        archive.packed += page.backing_bytes();
        archive.file_bytes += page.file_bytes() as u64;
        archive.copied_file_bytes += page.copied_file_bytes() as u64;
        archive.open_read_bytes += open_read_bytes;
        archive.pages.push(page);
        Ok(())
    }

    pub(super) fn archive_key(region: RegionKey, local: [u8; 3]) -> Result<[i64; 3]> {
        let mut k = [0i64; 3];
        for a in 0..3 {
            k[a] = region[a]
                .checked_mul(REGION_CHUNKS)
                .and_then(|v| v.checked_add(i64::from(local[a])))
                .context("edit region outside coordinate range")?;
            ensure!(
                k[a] > i64::MIN / CHUNK + 1 && k[a] < i64::MAX / CHUNK - 1,
                "edit chunk outside coordinate range"
            );
        }
        Ok(k)
    }

    pub(super) fn index_chunk(&mut self, mut k: [i64; 3], solid: bool) {
        if solid {
            self.put_crossed(k, true);
        }
        for level in &mut self.index {
            if !level.insert(k) {
                break;
            }
            k = k.map(|c| c.div_euclid(4));
        }
    }

    /// Report the first fault observed by a streaming or exact reader.
    pub fn archive_status(&self) -> Result<()> {
        if let Some(archive) = &self.archive {
            if let Some(error) = archive.cache.lock().unwrap().failures.values().next() {
                anyhow::bail!("{error}");
            }
        }
        Ok(())
    }

    pub(super) fn try_chunk(&self, key: &[i64; 3]) -> Result<Option<ReadChunk<'_>>> {
        if let Some(chunk) = self.chunks.get(key) {
            return Ok(Some(ReadChunk::Writable(chunk)));
        }
        let Some(archive) = &self.archive else {
            return Ok(None);
        };
        archive
            .entries
            .get(key)
            .map(|e| archive.read(e).map(ReadChunk::Clean))
            .transpose()
    }

    pub(super) fn chunk(&self, key: &[i64; 3]) -> Option<ReadChunk<'_>> {
        self.try_chunk(key).ok().flatten()
    }

    pub(super) fn promote(&mut self, key: &[i64; 3]) -> bool {
        if let Some(archive) = &mut self.archive {
            if let Some(entry) = archive.entries.get(key) {
                let Ok(chunk) = archive.read(entry) else {
                    return false;
                };
                self.chunks.insert(*key, Box::new((*chunk).clone()));
                archive.entries.remove(key);
            }
            archive
                .changed
                .insert(key.map(|k| k.div_euclid(REGION_CHUNKS)));
        }
        true
    }

    pub(super) fn remove_chunk(&mut self, key: &[i64; 3]) -> bool {
        if let Some(archive) = &mut self.archive {
            archive
                .changed
                .insert(key.map(|k| k.div_euclid(REGION_CHUNKS)));
        }
        self.chunks
            .remove(key)
            .map(|c| c.put > 0)
            .or_else(|| {
                self.archive
                    .as_mut()?
                    .entries
                    .remove(key)
                    .map(|c| c.solid != 0)
            })
            .unwrap_or(false)
    }

    pub(super) fn clean_first(&self, key: &[i64; 3], solids: bool) -> Option<Option<u8>> {
        let c = self.archive.as_ref()?.entries.get(key)?;
        Some(if solids {
            (c.solid != 0).then_some(c.solid)
        } else {
            Some(c.first)
        })
    }
}

impl EditChunk {
    pub(super) fn bounds(rows: &[u16; 256]) -> ([u8; 3], [u8; 3]) {
        let (mut lo, mut hi) = ([15; 3], [0; 3]);
        for (i, &r) in rows.iter().enumerate().filter(|(_, r)| **r != 0) {
            let (y, z) = ((i % 16) as u8, (i / 16) as u8);
            lo = [
                lo[0].min(r.trailing_zeros() as u8),
                lo[1].min(y),
                lo[2].min(z),
            ];
            hi = [
                hi[0].max(15 - r.leading_zeros() as u8),
                hi[1].max(y),
                hi[2].max(z),
            ];
        }
        (lo, hi)
    }
}
