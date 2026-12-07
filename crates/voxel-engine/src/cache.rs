//! Dumb-fast binary world cache: raw node/material arrays with a params hash.
//! Exists so shader/render iteration doesn't pay the generation cost.

use crate::world::{GpuNode, World};
use anyhow::{Context as _, Result};
use std::io::{Read as _, Write as _};
use std::path::PathBuf;

const MAGIC: u64 = 0x4C56_5758_0006; // LVWX v6

/// Fingerprint of the code that decides what a built world contains: the
/// content generator, its noise, the tree builder and the material table.
/// It is part of every cache key, so a world built by an older version of
/// any of them is never loaded as if it were current. (A stale world looks
/// plausible on its own and only shows up as streamed and fresh trees
/// disagreeing in places the streamer never touched.)
pub fn content_fingerprint() -> u64 {
    const SOURCES: [&str; 5] = [
        include_str!("alpine.rs"),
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
    h
}

pub fn cache_path(key: &str) -> PathBuf {
    let mut h = 0xcbf29ce484222325u64;
    for b in key.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    PathBuf::from(format!(".cache/world_{h:016x}.bin"))
}

pub fn save(world: &World, path: &PathBuf) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("no parent")?)?;
    let tmp = path.with_extension("tmp");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    f.write_all(&MAGIC.to_le_bytes())?;
    f.write_all(&world.root_size_vox.to_le_bytes())?;
    f.write_all(&(world.nodes.len() as u64).to_le_bytes())?;
    f.write_all(&(world.materials_packed.len() as u64).to_le_bytes())?;
    f.write_all(&(world.material_count as u64).to_le_bytes())?;
    f.write_all(&(world.normals_packed.len() as u64).to_le_bytes())?;
    f.write_all(bytemuck::cast_slice(&world.nodes))?;
    f.write_all(bytemuck::cast_slice(&world.materials_packed))?;
    f.write_all(bytemuck::cast_slice(&world.normals_packed))?;
    f.into_inner()?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

pub fn load(path: &PathBuf) -> Result<World> {
    let mut f = std::io::BufReader::new(std::fs::File::open(path)?);
    let mut u64buf = [0u8; 8];
    let mut rd = |f: &mut std::io::BufReader<std::fs::File>| -> Result<u64> {
        f.read_exact(&mut u64buf)?;
        Ok(u64::from_le_bytes(u64buf))
    };
    anyhow::ensure!(rd(&mut f)? == MAGIC, "bad cache magic/version");
    let root_size_vox = rd(&mut f)?;
    let n_nodes = rd(&mut f)? as usize;
    let n_mats = rd(&mut f)? as usize;
    let material_count = rd(&mut f)? as usize;
    let n_normals = rd(&mut f)? as usize;
    let mut nodes = vec![<GpuNode as bytemuck::Zeroable>::zeroed(); n_nodes];
    f.read_exact(bytemuck::cast_slice_mut(&mut nodes))?;
    let mut materials_packed = vec![0u32; n_mats];
    f.read_exact(bytemuck::cast_slice_mut(&mut materials_packed))?;
    let mut normals_packed = vec![0u32; n_normals];
    f.read_exact(bytemuck::cast_slice_mut(&mut normals_packed))?;
    Ok(World {
        nodes,
        materials_packed,
        normals_packed,
        root_size_vox,
        material_count,
    })
}
