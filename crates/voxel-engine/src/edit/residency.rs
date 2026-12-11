//! Clean authored chunks keep their spatial index while their decoded pages
//! come and go. A first write takes a private copy outside this cache.
use super::archive::{ChunkRecord, RegionKey, REGION_CHUNKS};
use super::*;
use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::Mutex;

/// An immutable, already validated 16 m archive block. Reopening must return
/// the same records, in the same order, including their resolved material IDs.
pub trait EditPage: Send + Sync {
    fn records(&self) -> Vec<ChunkRecord>;
    fn backing_bytes(&self) -> usize;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditResidency {
    pub packed_bytes: usize,
    pub clean_bytes: usize,
    pub clean_budget: usize,
    pub page_loads: u64,
    pub writable_chunks: usize,
}

struct ColdChunk {
    page: usize,
    index: usize,
    bounds: ([u8; 3], [u8; 3]),
    first: u8,
    solid: u8,
    mixed: bool,
}

struct Page {
    source: Arc<dyn EditPage>,
    decoded_bytes: usize,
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
    pages: Vec<Page>,
    packed: usize,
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
            generation: None,
            changed: HashSet::default(),
            budget,
            cache: Mutex::default(),
        }
    }

    fn read(&self, entry: &ColdChunk) -> Arc<EditChunk> {
        let mut cache = self.cache.lock().unwrap();
        if let Some(chunk) = cache.get(entry) {
            return chunk;
        }
        let page = &self.pages[entry.page];
        cache.loads += 1;
        if page.decoded_bytes > self.budget {
            let records = page.source.records();
            return Arc::new(
                EditChunk::from_record(&records[entry.index]).expect("validated edit page"),
            );
        }
        cache.shrink(self.budget - page.decoded_bytes);
        let chunks: Vec<_> = page
            .source
            .records()
            .iter()
            .map(|r| Arc::new(EditChunk::from_record(r).expect("validated edit page")))
            .collect();
        let result = chunks[entry.index].clone();
        cache.clock += 1;
        let used = cache.clock;
        cache.bytes += page.decoded_bytes;
        cache.recent.insert(used, entry.page);
        cache.pages.insert(
            entry.page,
            Resident {
                chunks,
                used,
                bytes: page.decoded_bytes,
            },
        );
        result
    }
}

impl EditLayer {
    /// Maximum retained decoded bytes for immutable authored pages. Dirty
    /// chunks are private to the edit layer and survive clean-page eviction.
    pub fn set_clean_budget(&mut self, bytes: usize) {
        let archive = self
            .archive
            .get_or_insert_with(|| Box::new(Archive::new(bytes)));
        archive.budget = bytes;
        let cache = archive.cache.get_mut().unwrap();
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
        let a = self.archive.as_ref()?;
        (a.generation == Some(generation)).then(|| self.region_records(Some(&a.changed)))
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
        for (index, record) in records.iter().enumerate() {
            let key = Self::archive_key(region, record.local)?;
            ensure!(
                !self.index[0].contains(&key),
                "duplicate edit chunk {key:?}"
            );
            let count: usize = record.rows.iter().map(|r| r.count_ones() as usize).sum();
            ensure!(
                count > 0 && (record.materials.len() == 1 || record.materials.len() == count),
                "invalid edit chunk material count"
            );
            let first = record.materials[0];
            let solid = record
                .materials
                .iter()
                .copied()
                .find(|m| *m != 0)
                .unwrap_or(0);
            let bounds = EditChunk::bounds(&record.rows);
            entries.push((
                key,
                ColdChunk {
                    page: page_id,
                    index,
                    bounds,
                    first,
                    solid,
                    mixed: record.materials.len() > 1,
                },
            ));
        }
        for (key, chunk) in &entries {
            self.index_chunk(*key, chunk.solid != 0);
        }
        let archive = self.archive.as_mut().unwrap();
        archive.entries.extend(entries);
        archive.packed += page.backing_bytes();
        let decoded_bytes = records.len()
            * (std::mem::size_of::<EditChunk>() + 3 * std::mem::size_of::<usize>())
            + records.iter().filter(|r| r.materials.len() > 1).count() * 4096
            + std::mem::size_of::<Resident>();
        archive.pages.push(Page {
            source: page,
            decoded_bytes,
        });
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

    pub(super) fn chunk(&self, key: &[i64; 3]) -> Option<ReadChunk<'_>> {
        if let Some(chunk) = self.chunks.get(key) {
            return Some(ReadChunk::Writable(chunk));
        }
        let archive = self.archive.as_ref()?;
        Some(ReadChunk::Clean(archive.read(archive.entries.get(key)?)))
    }

    pub(super) fn promote(&mut self, key: &[i64; 3]) {
        if let Some(archive) = &mut self.archive {
            archive
                .changed
                .insert(key.map(|k| k.div_euclid(REGION_CHUNKS)));
            if let Some(entry) = archive.entries.remove(key) {
                self.chunks
                    .insert(*key, Box::new((*archive.read(&entry)).clone()));
            }
        }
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
