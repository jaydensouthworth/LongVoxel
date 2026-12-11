//! Optional, reproducible index for the unchanged v1 region file. Hashes bind
//! the summaries to a revision and its exact region header. The page hashes
//! verify compressed bytes when an exact read first brings them in.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 8] = b"LVIDX\x01\r\n";
const RECORD_BYTES: usize = 8;
type Blocks = BTreeMap<[u8; 3], (u64, Vec<ChunkSummary>)>;

pub(super) fn pack_summary(r: &ChunkSummary) -> [u8; 8] {
    let [x, y, z] = r.local.map(|c| u16::from(c % 16));
    let [a, b] = (x | y << 4 | z << 8).to_le_bytes();
    let extent = |i: usize| r.bounds.0[i] | (r.bounds.1[i] << 4);
    [
        a,
        b,
        extent(0),
        extent(1),
        extent(2),
        r.first,
        r.solid,
        u8::from(r.mixed),
    ]
}

pub(super) fn unpack_summary(block: [u8; 3], bytes: &[u8; 8]) -> Result<ChunkSummary> {
    let k = u16::from_le_bytes([bytes[0], bytes[1]]);
    ensure!(k < 4096 && bytes[7] <= 1, "invalid edit index chunk");
    let local = [0, 1, 2].map(|a| block[a] * 16 + ((k >> (4 * a)) & 15) as u8);
    let lo = [0, 1, 2].map(|a| bytes[2 + a] & 15);
    let hi = [0, 1, 2].map(|a| bytes[2 + a] >> 4);
    ensure!((0..3).all(|a| lo[a] <= hi[a]), "invalid edit index bounds");
    Ok(ChunkSummary {
        local,
        bounds: (lo, hi),
        first: bytes[5],
        solid: bytes[6],
        mixed: bytes[7] != 0,
    })
}

pub(super) fn encode(revision: u64, header: u64, blocks: &Blocks) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend(revision.to_le_bytes());
    out.extend(header.to_le_bytes());
    for (block, (hash, records)) in blocks {
        out.extend(hash.to_le_bytes());
        out.extend((records.len() as u16).to_le_bytes());
        for r in records {
            debug_assert_eq!(r.local.map(|c| c / 16), *block);
            out.extend(pack_summary(r));
        }
    }
    out.extend(hash_of(&out).to_le_bytes());
    out
}

pub(super) fn load(
    path: &Path,
    revision: u64,
    header_hash: u64,
    header: &Header,
) -> Result<Blocks> {
    let mut file = File::open(path)?;
    let len = usize::try_from(file.metadata()?.len())?;
    let max = 32 + header.blocks.len() * (10 + RECORD_BYTES * 4096);
    ensure!((32..=max).contains(&len), "invalid edit index length");
    let mut data = Vec::with_capacity(len);
    (&mut file).take(len as u64 + 1).read_to_end(&mut data)?;
    ensure!(data.len() == len, "changed edit index length");
    let (mut body, digest) = data.split_at(len - 8);
    ensure!(hash_of(body).to_le_bytes() == digest, "damaged edit index");
    ensure!(
        take(&mut body, 8)? == MAGIC
            && take(&mut body, 8)? == revision.to_le_bytes()
            && take(&mut body, 8)? == header_hash.to_le_bytes(),
        "stale edit index"
    );
    let mut blocks = Blocks::new();
    for block in header.blocks.keys() {
        let hash = u64::from_le_bytes(take(&mut body, 8)?.try_into()?);
        let n = usize::from(u16::from_le_bytes(take(&mut body, 2)?.try_into()?));
        ensure!((1..=4096).contains(&n), "invalid edit index chunk count");
        let mut records = Vec::with_capacity(n);
        for bytes in take(&mut body, RECORD_BYTES * n)?.chunks_exact(RECORD_BYTES) {
            let summary = unpack_summary(*block, bytes.try_into()?)?;
            ensure!(
                records
                    .last()
                    .is_none_or(|r: &ChunkSummary| r.local < summary.local),
                "unordered edit index chunks"
            );
            records.push(summary);
        }
        blocks.insert(*block, (hash, records));
    }
    ensure!(body.is_empty(), "trailing edit index bytes");
    Ok(blocks)
}

// Readers may upgrade a legacy store concurrently. Publish only whole indexes;
// inability to cache one (including a read-only project) leaves the layer usable.
pub(super) fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut temporary;
    let mut file = loop {
        temporary = path.with_extension(format!(
            "lvi.{}.{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match File::create_new(&temporary) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            result => break result?,
        }
    };
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result?;
    Ok(())
}
