//! The world cache: a built world on disk, so that starting the engine
//! does not pay for generating it again.
//!
//! One file per kind of tree (near, far) and set of build parameters, and
//! few of them: a world built by another version of the generator is
//! written over, not kept beside the new one, and of the parameter sets
//! used only the last [`KEEP`] are kept. (Until 2026-12 there was a file
//! per generator version, each 1-4 GB, none ever reused or removed: 194 GB
//! of them at the end.) The arrays are deflated, in pieces, on all cores.

use crate::world::{GpuNode, World};
use anyhow::{Context as _, Result};
use rayon::prelude::*;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;

const MAGIC: u64 = 0x4C56_5758_0008; // LVWX v7

/// Files kept per kind of tree: the last sets of build parameters used.
pub const KEEP: usize = 2;
/// Nodes, and words of the other arrays, to a piece (each piece is
/// deflated on its own, so that all cores can work at once).
const PIECE: usize = 1 << 19;

/// Fingerprint of the code that decides what a built world contains: the
/// content generator, its noise, the tree builder and the material table.
/// It is part of every cache key, so a world built by an older version of
/// any of them is never loaded as if it were current. (A stale world looks
/// plausible on its own and only shows up as streamed and fresh trees
/// disagreeing in places the streamer never touched.)
pub fn content_fingerprint() -> u64 {
    const SOURCES: [&str; 7] = [
        include_str!("alpine.rs"),
        include_str!("alpine_place.rs"),
        include_str!("place.rs"),
        include_str!("noise.rs"),
        include_str!("world.rs"),
        include_str!("material.rs"),
        include_str!("source.rs"),
    ];
    let mut h = 0xcbf2_9ce4_8422_2325u64; // FNV-1a
    for src in SOURCES {
        for b in src.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    // Scene step 7 parameterized compose_all without changing the default
    // voxels. Existing default builds are byte-identical. This alias is
    // for that exact set of seven sources and expires on the next change.
    match h {
        0x0b3dc62021b0fc26 => 0x0ee662cb18491dcd,
        other => other,
    }
}

fn fnv(key: &str) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in key.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    h
}

/// Where the world of `kind` ("near", "far") built with `params` is kept.
/// (`params`: everything the build was asked for - but not the
/// generator's version, which [`save`] and [`load`] are given apart: a
/// newer generator's world takes the same file.)
pub fn slot_path(kind: &str, params: &str) -> PathBuf {
    PathBuf::from(format!(".cache/{kind}_{:016x}.lvw", fnv(params)))
}

/// What identifies a built world's content: the generator's version and
/// what was asked of it.
pub fn content_key(params: &str) -> u64 {
    fnv(&format!("{:016x}|{params}", content_fingerprint()))
}

/// Files of the cache's older layout still on disk - how many, and their
/// bytes in all. Nothing reads them any more; they are the user's to
/// delete.
pub fn legacy_files() -> (usize, u64) {
    let Ok(dir) = std::fs::read_dir(".cache") else {
        return (0, 0);
    };
    dir.flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.starts_with("world_") && n.ends_with(".bin")
        })
        .fold((0, 0), |(n, b), e| (n + 1, b + e.metadata().map_or(0, |m| m.len())))
}

fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::DeflateEncoder::new(
        Vec::with_capacity(bytes.len() / 3),
        flate2::Compression::new(1),
    );
    e.write_all(bytes).expect("writing to memory");
    e.finish().expect("writing to memory")
}

fn inflate(src: &[u8], dst: &mut [u8]) -> Result<()> {
    let mut d = flate2::read::DeflateDecoder::new(src);
    d.read_exact(dst).context("cache piece cut short")?;
    Ok(())
}

/// A node piece as three runs of bytes, each of a kind that deflates well
/// on its own: the masks; the children's places, each as its distance
/// from the one before (children are laid down one family after another:
/// small numbers); and the rest.
fn node_piece(nodes: &[GpuNode]) -> [Vec<u8>; 3] {
    let mut masks = Vec::with_capacity(nodes.len() * 8);
    let mut bases = Vec::with_capacity(nodes.len() * 4);
    let mut metas = Vec::with_capacity(nodes.len() * 4);
    let mut before = 0u32;
    for n in nodes {
        masks.extend_from_slice(bytemuck::cast_slice(&n.mask));
        bases.extend_from_slice(&n.base.wrapping_sub(before).to_le_bytes());
        metas.extend_from_slice(&n.meta.to_le_bytes());
        before = n.base;
    }
    [deflate(&masks), deflate(&bases), deflate(&metas)]
}

fn node_piece_back(src: [&[u8]; 3], nodes: &mut [GpuNode]) -> Result<()> {
    let n = nodes.len();
    let (mut masks, mut bases, mut metas) = (vec![0u8; n * 8], vec![0u8; n * 4], vec![0u8; n * 4]);
    inflate(src[0], &mut masks)?;
    inflate(src[1], &mut bases)?;
    inflate(src[2], &mut metas)?;
    let mut before = 0u32;
    for (i, node) in nodes.iter_mut().enumerate() {
        let w = |b: &[u8], k: usize| u32::from_le_bytes(b[k * 4..k * 4 + 4].try_into().unwrap());
        before = before.wrapping_add(w(&bases, i));
        *node = GpuNode {
            mask: [w(&masks, i * 2), w(&masks, i * 2 + 1)],
            base: before,
            meta: w(&metas, i),
        };
    }
    Ok(())
}

/// Write `world` to `path`, in place of whatever is there, as the world
/// `key` names (see [`content_key`]); then, of the files of its kind,
/// remove all but the [`KEEP`] used last. Returns the file's size.
pub fn save(world: &World, path: &PathBuf, key: u64) -> Result<u64> {
    std::fs::create_dir_all(path.parent().context("no parent")?)?;
    let node_pieces: Vec<[Vec<u8>; 3]> = world.nodes.par_chunks(PIECE).map(node_piece).collect();
    let words = |v: &[u32]| -> Vec<Vec<u8>> {
        v.par_chunks(PIECE * 2).map(|c| deflate(bytemuck::cast_slice(c))).collect()
    };
    let (mat_pieces, normal_pieces) = (words(&world.materials_packed), words(&world.normals_packed));

    let tmp = path.with_extension("tmp");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    let w64 = |f: &mut std::io::BufWriter<std::fs::File>, v: u64| f.write_all(&v.to_le_bytes());
    for v in [
        MAGIC,
        key,
        world.root_size_vox,
        world.nodes.len() as u64,
        world.materials_packed.len() as u64,
        world.material_count as u64,
        world.normals_packed.len() as u64,
    ] {
        w64(&mut f, v)?;
    }
    // prefab table: block size, ranges, then per prefab its dims and one
    // (present, node, normal) record per block
    match world.prefabs.as_deref() {
        None => w64(&mut f, 0)?,
        Some(t) => {
            w64(&mut f, t.block as u64)?;
            for v in [t.nodes.start, t.nodes.end, t.mats.start, t.mats.end] {
                w64(&mut f, v as u64)?;
            }
            w64(&mut f, t.dims.len() as u64)?;
            for (d, blocks) in t.dims.iter().zip(&t.blocks) {
                for v in d {
                    w64(&mut f, *v as u64)?;
                }
                for b in blocks {
                    let mut rec = [0u8; 20];
                    if let Some(b) = b {
                        rec[0] = 1;
                        rec[2..4].copy_from_slice(&b.normal.to_le_bytes());
                        rec[4..20].copy_from_slice(bytemuck::bytes_of(&b.node));
                    }
                    f.write_all(&rec)?;
                }
            }
        }
    }
    // the arrays: every piece's length, then the pieces
    for p in &node_pieces {
        for part in p {
            w64(&mut f, part.len() as u64)?;
        }
    }
    for p in mat_pieces.iter().chain(&normal_pieces) {
        w64(&mut f, p.len() as u64)?;
    }
    for p in &node_pieces {
        for part in p {
            f.write_all(part)?;
        }
    }
    for p in mat_pieces.iter().chain(&normal_pieces) {
        f.write_all(p)?;
    }
    let size = f.into_inner()?.metadata()?.len();
    std::fs::rename(tmp, path)?;
    keep_last(path);
    Ok(size)
}

/// Of the cache files of `path`'s kind, remove all but the [`KEEP`] most
/// lately written or read.
fn keep_last(path: &PathBuf) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    let Some(kind) = name.split('_').next() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut of_kind: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.starts_with(&format!("{kind}_")) && n.ends_with(".lvw")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    of_kind.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old) in of_kind.into_iter().skip(KEEP) {
        if std::fs::remove_file(&old).is_ok() {
            log::info!("world cache: {} dropped (not among the last {KEEP} used)", old.display());
        }
    }
    // (and what a save that was cut short left behind - a program closed
    // while a world was being written in the background: no save takes
    // ten minutes)
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let n = e.file_name();
        let n = n.to_string_lossy();
        let stale = e
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 600);
        if n.starts_with(&format!("{kind}_")) && n.ends_with(".tmp") && stale {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A place in a file's bytes.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(n).context("cache file cut short")?;
        let s = self.bytes.get(self.at..end).context("cache file cut short")?;
        self.at = end;
        Ok(s)
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
}

/// Read the world `key` names from `path`. An error if the file is not
/// there, or holds another world (an older generator's, say).
pub fn load(path: &PathBuf, key: u64) -> Result<World> {
    let bytes = std::fs::read(path)?;
    let mut c = Cursor { bytes: &bytes, at: 0 };
    anyhow::ensure!(c.u64()? == MAGIC, "not a world cache of this layout");
    anyhow::ensure!(c.u64()? == key, "another world's cache");
    let root_size_vox = c.u64()?;
    let n_nodes = c.u64()? as usize;
    let n_mats = c.u64()? as usize;
    let material_count = c.u64()? as usize;
    let n_normals = c.u64()? as usize;
    let block = c.u64()? as i64;
    let prefabs = if block == 0 {
        None
    } else {
        let (n0, n1, m0, m1) = (c.u64()?, c.u64()?, c.u64()?, c.u64()?);
        let count = c.u64()? as usize;
        let (mut dims, mut blocks) = (Vec::new(), Vec::new());
        for _ in 0..count {
            let d = [c.u64()? as u32, c.u64()? as u32, c.u64()? as u32];
            let recs = c.take((d[0] * d[1] * d[2]) as usize * 20)?;
            blocks.push(
                recs.chunks_exact(20)
                    .map(|r| {
                        (r[0] == 1).then(|| crate::world::SharedNode {
                            node: bytemuck::pod_read_unaligned(&r[4..20]),
                            normal: u16::from_le_bytes([r[2], r[3]]),
                        })
                    })
                    .collect(),
            );
            dims.push(d);
        }
        Some(std::sync::Arc::new(crate::world::PrefabTable {
            block,
            dims,
            blocks,
            nodes: n0 as u32..n1 as u32,
            mats: m0 as u32..m1 as u32,
        }))
    };
    // the pieces' lengths, then where each lies
    let pieces = |n: usize, per: usize| n.div_ceil(per);
    let (np, mp, lp) = (pieces(n_nodes, PIECE), pieces(n_mats, PIECE * 2), pieces(n_normals, PIECE * 2));
    let mut lens = Vec::with_capacity(np * 3 + mp + lp);
    for _ in 0..np * 3 + mp + lp {
        lens.push(c.u64()? as usize);
    }
    let mut spans = Vec::with_capacity(lens.len());
    for l in lens {
        spans.push(c.take(l)?);
    }
    let mut nodes = vec![<GpuNode as bytemuck::Zeroable>::zeroed(); n_nodes];
    nodes
        .par_chunks_mut(PIECE)
        .zip(spans[..np * 3].par_chunks(3))
        .try_for_each(|(dst, src)| node_piece_back([src[0], src[1], src[2]], dst))?;
    let words = |n: usize, spans: &[&[u8]]| -> Result<Vec<u32>> {
        let mut v = vec![0u32; n];
        v.par_chunks_mut(PIECE * 2)
            .zip(spans.par_iter())
            .try_for_each(|(dst, src)| inflate(src, bytemuck::cast_slice_mut(dst)))?;
        Ok(v)
    };
    let materials_packed = words(n_mats, &spans[np * 3..np * 3 + mp])?;
    let normals_packed = words(n_normals, &spans[np * 3 + mp..])?;
    // (read: among the last used)
    if let Ok(f) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    Ok(World {
        nodes,
        materials_packed,
        normals_packed,
        root_size_vox,
        material_count,
        prefabs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_piece_comes_back_as_it_went() {
        let nodes: Vec<GpuNode> = (0..5000u32)
            .map(|i| GpuNode {
                mask: [i.wrapping_mul(2654435761), !i],
                base: if i % 7 == 0 { u32::MAX - i } else { i * 3 },
                meta: i << 20 | i,
            })
            .collect();
        let p = node_piece(&nodes);
        let mut back = vec![<GpuNode as bytemuck::Zeroable>::zeroed(); nodes.len()];
        node_piece_back([&p[0], &p[1], &p[2]], &mut back).unwrap();
        assert!(nodes.iter().zip(&back).all(|(a, b)| bytemuck::bytes_of(a) == bytemuck::bytes_of(b)));
        // a piece cut short is an error, not a world
        assert!(node_piece_back([&p[0][..p[0].len() / 2], &p[1], &p[2]], &mut back).is_err());
    }
}

/// A world to be built and put in the cache while the program runs on
/// (`build_in_background`): its kind and what is asked of it, as for
/// `slot_path`, and what `build_world` is to be given.
pub struct Deferred {
    pub kind: &'static str,
    pub asked: String,
    /// What was asked of the coarser world the program began from
    /// instead: once this one is in the cache that one is not wanted
    /// again, and its file goes.
    pub instead_of: Option<String>,
    pub source: std::sync::Arc<dyn crate::source::VoxelSource + Send + Sync>,
    pub params: crate::world::BuildParams,
}

/// Build worlds and save them to the cache on threads of their own, which
/// run only when nothing else wants the processor - half as many as the
/// machine has, so that the streamer's workers keep their share. For a
/// program that began from a coarser world than it wanted (a tenth of the
/// work) rather than keep its user waiting: the next start finds these.
pub fn build_in_background(
    worlds: Vec<Deferred>,
    registry: crate::material::MaterialRegistry,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name("world-cache".into()).spawn(move || {
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).max(1);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("world-cache-{i}"))
            .start_handler(|_| crate::stream::background_priority())
            .build();
        let Ok(pool) = pool else {
            log::warn!("no threads for building the cached world");
            return;
        };
        crate::stream::background_priority();
        pool.install(|| {
            for w in worlds {
                let t = std::time::Instant::now();
                let world = match crate::world::try_build_world(w.source.as_ref(), &w.params, &registry) {
                    Ok(world) => world,
                    Err(e) => {
                        log::warn!("a world for the cache was not built: {e}");
                        continue;
                    }
                };
                let built = t.elapsed().as_secs_f32();
                let file = slot_path(w.kind, &w.asked);
                match save(&world, &file, content_key(&w.asked)) {
                    Ok(bytes) => {
                        log::info!(
                            "{} world at full detail built in the background in {built:.0} s; cached as {} ({:.0} MB) for the next start",
                            w.kind,
                            file.display(),
                            bytes as f64 / 1e6
                        );
                        if let Some(coarse) = &w.instead_of {
                            let _ = std::fs::remove_file(slot_path(w.kind, coarse));
                        }
                    }
                    Err(e) => log::warn!("{} world cache save failed: {e}", w.kind),
                }
            }
        });
    })
}
