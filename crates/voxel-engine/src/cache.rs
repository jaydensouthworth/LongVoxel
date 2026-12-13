//! Compressed procedural worlds, retained per scene and tree kind.
mod files;
pub use files::slot_path;

use crate::world::{GpuNode, World};
use anyhow::{Context as _, Result};
use rayon::prelude::*;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

const INLINE_FORMAT: u64 = 0x4C56_5758_0009;
const PAIR_FORMAT: u64 = 0x4C56_5758_000A;
/// Compatible reader for v10 pair leaves. A v11 compact world may also
/// contain four-material leaves and packed leaves with a wind mask.
pub const FORMAT: u64 = 0x4C56_5758_000B;

pub fn storage_format(material_pairs: bool) -> u64 {
    if material_pairs { FORMAT } else { INLINE_FORMAT }
}

// v8 uses packed material leaves and v9 also supports inline single materials.
// The header, node words and compressed pieces of both versions remain readable.
fn can_read(format: u64) -> bool {
    matches!(format, 0x4C56_5758_0008 | INLINE_FORMAT | PAIR_FORMAT | FORMAT)
}

/// Files kept per kind of tree: the last sets of build parameters used.
pub const KEEP: usize = 2;
/// Nodes, and words of the other arrays, to a piece (each piece is
/// deflated on its own, so that all cores can work at once).
const PIECE: usize = 1 << 19;

/// Engine code that decides the bytes in a built voxel tree.
pub fn engine_fingerprint() -> u64 {
    const SOURCES: &[&str] = &[
        include_str!("place.rs"),
        include_str!("place/dense_lod.rs"),
        include_str!("place/list.rs"),
        include_str!("place/list/far.rs"),
        include_str!("place/list/far/faces.rs"),
        include_str!("place/list/far/rows.rs"),
        include_str!("world.rs"),
        include_str!("material.rs"),
        include_str!("source.rs"),
    ];
    static FINGERPRINT: std::sync::LazyLock<u64> = std::sync::LazyLock::new(|| {
        SOURCES.iter().flat_map(|source| source.bytes())
            .fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
    });
    *FINGERPRINT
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
/// `key` names. Of the files of its kind,
/// remove all but the [`KEEP`] used last. Returns the file's size.
pub fn save(world: &World, path: &Path, key: u64) -> Result<u64> {
    std::fs::create_dir_all(path.parent().context("no parent")?)?;
    let node_pieces: Vec<[Vec<u8>; 3]> = world.nodes.par_chunks(PIECE).map(node_piece).collect();
    let words = |v: &[u32]| -> Vec<Vec<u8>> {
        v.par_chunks(PIECE * 2).map(|c| deflate(bytemuck::cast_slice(c))).collect()
    };
    let (mat_pieces, normal_pieces) = (words(&world.materials_packed), words(&world.normals_packed));

    let (tmp, file) = files::Pending::new(path)?;
    let mut f = std::io::BufWriter::new(file);
    let w64 = |f: &mut std::io::BufWriter<std::fs::File>, v: u64| f.write_all(&v.to_le_bytes());
    for v in [
        storage_format(world.material_pairs),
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
    tmp.publish(f.into_inner()?, path)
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

/// Node count (rounded for joining trees) and packed material bytes in a
/// cached tree. A startup budget can inspect the fixed header without
/// allocating or inflating the world. Full validation remains in `load`.
pub fn geometry_shape(path: &Path, key: u64) -> Result<[u64; 2]> {
    let mut header = [0; 56];
    std::fs::File::open(path)?.read_exact(&mut header)?;
    let mut c = Cursor { bytes: &header, at: 0 };
    anyhow::ensure!(can_read(c.u64()?) && c.u64()? == key, "another world or cache layout");
    let _root = c.u64()?;
    let nodes = c.u64()?;
    let material_words = c.u64()?;
    let material_count = c.u64()?;
    let normal_words = c.u64()?;
    anyhow::ensure!(nodes > 0 && nodes <= u32::MAX as u64 && normal_words == nodes.div_ceil(2)
        && material_count <= u32::MAX as u64 && material_words == material_count.div_ceil(4).max(1),
        "invalid cached geometry counts");
    Ok([normal_words * 2, material_words * 4])
}

/// Read the world `key` names from `path`. An error if the file is not
/// there, or holds another world (an older generator's, say).
pub fn load(path: &Path, key: u64) -> Result<World> {
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(file.metadata()?.len() as usize);
    file.read_to_end(&mut bytes)?;
    let mut c = Cursor { bytes: &bytes, at: 0 };
    let format = c.u64()?;
    anyhow::ensure!(can_read(format), "not a world cache of this layout");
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
    let _ = file.set_modified(std::time::SystemTime::now());
    Ok(World {
        material_pairs: matches!(format, PAIR_FORMAT | FORMAT),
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
    fn explicit_load_preserves_the_stored_material_layout() {
        let directory = std::env::temp_dir().join(format!("lv-cache-pair-leaf-{}", std::process::id()));
        let file = directory.join("near_2.lvw");
        let mut world = World {
            material_pairs: true,
            nodes: vec![GpuNode {
                mask: [255, 0], base: 1,
                meta: crate::world::META_LEAF | crate::world::META_MATERIAL_PAIR,
            }],
            materials_packed: vec![0, u32::from_le_bytes([241, 9, 0b0101_0101, 0])],
            normals_packed: vec![0], material_count: 8, root_size_vox: 4, prefabs: None,
        };
        save(&world, &file, 2).unwrap();
        let loaded = load(&file, 2).unwrap();
        assert!(loaded.material_pairs);
        let bytes = bytemuck::cast_slice(&loaded.materials_packed);
        assert_eq!(loaded.nodes[0].leaf_material(bytes, 0), 9);
        assert_eq!(loaded.nodes[0].leaf_material(bytes, 7), 241);
        // A v10 pair still decodes when the new writer can also emit
        // quads. Its header must request the compact shader variant.
        let mut old = std::fs::read(&file).unwrap();
        old[..8].copy_from_slice(&PAIR_FORMAT.to_le_bytes());
        std::fs::write(&file, old).unwrap();
        let legacy = load(&file, 2).unwrap();
        assert!(legacy.material_pairs);
        let bytes = bytemuck::cast_slice(&legacy.materials_packed);
        assert_eq!(legacy.nodes[0].leaf_material(bytes, 6), 9);
        world.nodes[0].meta = crate::world::META_LEAF;
        world.nodes[0].base = 0;
        world.material_pairs = false;
        save(&world, &file, 3).unwrap();
        assert!(!load(&file, 3).unwrap().material_pairs);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn reads_a_v8_packed_leaf_by_its_original_key() {
        let directory = std::env::temp_dir().join(format!("lv-cache-v8-leaf-{}", std::process::id()));
        let file = directory.join("near_1.lvw");
        let world = World {
            material_pairs: false,
            nodes: vec![GpuNode { mask: [3, 0], base: 0, meta: crate::world::META_LEAF }],
            materials_packed: vec![0x0000_ba22], normals_packed: vec![0],
            material_count: 2, root_size_vox: 4, prefabs: None,
        };
        save(&world, &file, 1).unwrap();
        let mut bytes = std::fs::read(&file).unwrap();
        bytes[..8].copy_from_slice(&0x4C56_5758_0008u64.to_le_bytes());
        std::fs::write(&file, bytes).unwrap();
        assert_eq!(geometry_shape(&file, 1).unwrap(), [2, 4]);
        let old = load(&file, 1).unwrap();
        assert!(!old.nodes[0].has_direct_material());
        assert_eq!(old.materials_packed, world.materials_packed);
        assert!(load(&file, 2).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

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

/// A cache location and the value verified in its file header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub file: PathBuf,
    pub key: u64,
}

/// Full procedural world to build after opening its coarse counterpart.
pub struct Deferred {
    pub kind: &'static str,
    pub slot: Slot,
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
                let file = &w.slot.file;
                match save(&world, file, w.slot.key) {
                    Ok(bytes) => {
                        log::info!(
                            "{} world at full detail built in the background in {built:.0} s; cached as {} ({:.0} MB) for the next start",
                            w.kind,
                            file.display(),
                            bytes as f64 / 1e6
                        );
                    }
                    Err(e) => log::warn!("{} world cache save failed: {e}", w.kind),
                }
            }
        });
    })
}
