//! Convert a local model asset to a named-palette LVM for a scene.
mod batch;
pub use batch::{BatchImport, ImportedBatch, PreparedBatch};
mod dependencies;
mod managed;
mod media;
mod obj;
mod watch;
pub use watch::{ImportCatalog, ImportCheck, ImportFile, ImportScanner};
pub use dependencies::{ImportInput, ImportSource, ModelUsers};
pub use managed::{ImportedModel, ModelImport, PreparedImport};
pub use media::{ImportedMedia, MediaImport, MediaKind, PreparedMedia};
use crate::{Registry, Stack};
use anyhow::{anyhow, ensure, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use voxel_engine::material::MaterialRegistry;
use voxel_engine::place::VoxelModel;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    #[serde(rename = "format")]
    _format: u32,
    #[serde(rename = "source")]
    _source: PathBuf,
    /// Zero-based XYZI model index in file order. Required for multiple grids.
    model: Option<u32>,
    palette: BTreeMap<u8, String>,
    /// Pivot in source-grid edge coordinates (a voxel's centre is x + 0.5).
    pivot: Option<[f64; 3]>,
}

#[derive(Deserialize)]
struct Source {
    format: u32,
    source: PathBuf,
}

/// Compatibility entry point for MagicaVoxel recipes.
pub fn vox(recipe_path: &Path, stack: &Stack, registry: &Registry) -> Result<PathBuf> {
    model(recipe_path, stack, registry)
}

/// Write the sibling `.lvm` using the palette and instance block of the
/// receiving scene. This can run before the scene's placed model file exists.
pub fn model(recipe_path: &Path, stack: &Stack, registry: &Registry) -> Result<PathBuf> {
    let stem = recipe_path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".import.ron"))
        .filter(|n| !n.is_empty())
        .context("the recipe must be named <model>.import.ron")?;
    let stage = stack.compose(registry)?;
    let palette = stage.materials(stack.built.materials.as_ref())?;
    let model = from_recipe(recipe_path, &palette, stage.world()?.block)?;
    let mut bytes = Vec::new();
    model.write_lvm(&palette, &mut bytes)?;
    let out = recipe_path.with_file_name(format!("{stem}.lvm"));
    crate::write::write_bytes(&out, &bytes)?;
    Ok(out)
}

/// Convert a raw source or a fully mapped import recipe into a palette-resolved voxel model.
/// Raw OBJ units are metres; matching material names take precedence over
/// the supplied fallback. One VOX source cell occupies one scene voxel.
pub fn source_model(
    path: &Path,
    palette: &MaterialRegistry,
    block: i64,
    voxel_m: f64,
    fallback: &str,
) -> Result<VoxelModel> {
    if dependencies::is_recipe(path) {
        return from_recipe(path, palette, block);
    }
    let id = palette
        .id(fallback)
        .filter(|&n| n != 0)
        .context("choose a non-air scene material")?;
    let model = match path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "vox" => {
            let recipe = Recipe {
                _format: 1,
                _source: path.into(),
                model: None,
                palette: BTreeMap::new(),
                pivot: None,
            };
            read_vox(
                BufReader::new(File::open(path)?),
                &recipe,
                palette,
                block,
                Some(id),
            )?
        }
        "obj" => obj::raw(path, palette, block, voxel_m, id)?,
        _ => anyhow::bail!("choose a .vox, .obj, or .import.ron source"),
    };
    Ok(model)
}

fn from_recipe(recipe_path: &Path, palette: &MaterialRegistry, block: i64) -> Result<VoxelModel> {
    let text = std::fs::read_to_string(recipe_path)
        .with_context(|| format!("reading {}", recipe_path.display()))?;
    let recipe: Source =
        ron::from_str(&text).with_context(|| format!("reading {}", recipe_path.display()))?;
    ensure!(
        recipe.format == 1,
        "{}: unsupported import recipe format {}",
        recipe_path.display(),
        recipe.format
    );
    let source = recipe_path
        .parent()
        .unwrap_or(Path::new(""))
        .join(&recipe.source);
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let imported = || -> Result<VoxelModel> {
        match ext.as_str() {
            "vox" => {
                let recipe: Recipe = ron::from_str(&text)?;
                let file = File::open(&source)?;
                read_vox(BufReader::new(file), &recipe, palette, block, None)
            }
            "obj" => obj::load(&source, ron::from_str(&text)?, palette, block, None),
            _ => anyhow::bail!("unsupported model source extension {ext:?}"),
        }
    };
    let model = imported().with_context(|| {
        format!(
            "importing {} using {}",
            source.display(),
            recipe_path.display()
        )
    })?;
    Ok(model)
}

fn word(r: &mut impl Read) -> Result<u32> {
    let mut bytes = [0; 4];
    r.read_exact(&mut bytes).context("truncated VOX integer")?;
    Ok(u32::from_le_bytes(bytes))
}

struct Chunk {
    id: [u8; 4],
    content: u64,
    children: u64,
}

impl Chunk {
    fn read(r: &mut impl Read) -> Result<Self> {
        let mut id = [0; 4];
        r.read_exact(&mut id)
            .context("truncated VOX chunk header")?;
        Ok(Self {
            id,
            content: word(r)?.into(),
            children: word(r)?.into(),
        })
    }

    fn leaf(&self, length: u64) -> Result<()> {
        ensure!(self.content == length && self.children == 0,
            "invalid {} chunk size: {} content bytes and {} child bytes, expected {length} content bytes",
            String::from_utf8_lossy(&self.id), self.content, self.children);
        Ok(())
    }
}

fn read_vox(
    mut r: impl Read + Seek,
    recipe: &Recipe,
    palette: &MaterialRegistry,
    block: i64,
    fallback: Option<u8>,
) -> Result<VoxelModel> {
    let end = r.seek(SeekFrom::End(0))?;
    r.rewind()?;
    let mut magic = [0; 4];
    r.read_exact(&mut magic).context("missing VOX header")?;
    ensure!(&magic == b"VOX ", "expected VOX magic");
    let version = word(&mut r)?;
    ensure!(
        matches!(version, 150 | 200),
        "unsupported VOX version {version}"
    );
    let main = Chunk::read(&mut r)?;
    ensure!(
        &main.id == b"MAIN" && main.content == 0 && main.children == end.saturating_sub(20),
        "expected a MAIN chunk covering the file"
    );

    let mut mapping = [fallback; 256];
    mapping[0] = None;
    for (&index, name) in &recipe.palette {
        ensure!(index != 0, "VOX palette index 0 is reserved");
        let id = palette.id(name).with_context(|| {
            format!("palette index {index} names unknown scene material {name:?}")
        })?;
        ensure!(
            id != 0,
            "palette index {index} names the reserved empty material"
        );
        mapping[index as usize] = Some(id);
    }

    let selected = recipe.model.unwrap_or(0);
    let (mut pack, mut size, mut result) = (None, None, None);
    let mut count = 0;
    let mut at = 20;
    while at < end {
        ensure!(end - at >= 12, "truncated VOX chunk header at byte {at}");
        let chunk = Chunk::read(&mut r)?;
        let next = at + 12 + chunk.content + chunk.children;
        ensure!(
            next <= end,
            "{} chunk at byte {at} extends beyond MAIN",
            String::from_utf8_lossy(&chunk.id)
        );
        match &chunk.id {
            b"PACK" => {
                chunk.leaf(4)?;
                let n = word(&mut r)?;
                ensure!(
                    n > 0 && pack.replace(n).is_none(),
                    "invalid or duplicate PACK chunk"
                );
            }
            b"SIZE" => {
                chunk.leaf(12)?;
                let dims = [word(&mut r)?, word(&mut r)?, word(&mut r)?];
                ensure!(
                    dims.iter().all(|n| (1..=256).contains(n)),
                    "model {count}: invalid VOX dimensions {dims:?}"
                );
                ensure!(
                    size.replace(dims).is_none(),
                    "model {count}: a second SIZE precedes XYZI"
                );
            }
            b"XYZI" => {
                let dims = size
                    .take()
                    .with_context(|| format!("model {count}: XYZI has no preceding SIZE"))?;
                ensure!(chunk.content >= 4, "model {count}: truncated XYZI chunk");
                let occupied = word(&mut r)?;
                chunk.leaf(4 + u64::from(occupied) * 4)?;
                ensure!(
                    occupied <= dims.iter().product(),
                    "model {count} has more occupied cells than its dimensions"
                );
                if count == selected {
                    result = Some((at + 16, dims, occupied));
                }
                count += 1;
            }
            b"RGBA" => chunk.leaf(1024)?,
            _ => {} // Scene graph transforms and frames belong to the .vox scene, outside this local grid.
        }
        // Skip opaque extension chunks, and skip voxel payloads of unselected models.
        r.seek(SeekFrom::Start(next))?;
        at = next;
    }
    ensure!(size.is_none(), "a final SIZE has no XYZI");
    if let Some(n) = pack {
        ensure!(n == count, "PACK declares {n} models, found {count}");
    }
    ensure!(count != 0, "VOX file contains no model grids");
    ensure!(
        count == 1 || recipe.model.is_some(),
        "VOX file contains {count} models; select a zero-based model in the recipe"
    );
    let (offset, dims, occupied) = result.ok_or_else(|| {
        anyhow!("selected model {selected} is outside the {count} grids in this file")
    })?;
    r.seek(SeekFrom::Start(offset))?;
    grid(&mut r, dims, occupied, &mapping, recipe.pivot, block)
        .with_context(|| format!("model {selected}"))
}

fn grid(
    r: &mut impl Read,
    [sx, sy, sz]: [u32; 3],
    count: u32,
    mapping: &[Option<u8>; 256],
    pivot: Option<[f64; 3]>,
    block: i64,
) -> Result<VoxelModel> {
    let mut voxels = vec![0; (sx * sy * sz) as usize];
    for _ in 0..count {
        let mut record = [0; 4];
        r.read_exact(&mut record).context("truncated XYZI voxel")?;
        let [x, y, z, index] = record.map(u32::from);
        ensure!(
            x < sx && y < sy && z < sz,
            "voxel ({x}, {y}, {z}) outside size ({sx}, {sy}, {sz})"
        );
        let id = mapping[index as usize]
            .with_context(|| format!("unmapped palette index {index} at ({x}, {y}, {z})"))?;
        // Rotate +Z up to +Y up, preserving handedness and the model-local box.
        let dest = (x + sx * (z + sz * (sy - 1 - y))) as usize;
        ensure!(
            voxels[dest] == 0,
            "duplicate occupied voxel at ({x}, {y}, {z})"
        );
        voxels[dest] = id;
    }
    let model = VoxelModel::from_voxels([sx, sz, sy], block, voxels)?;
    match pivot {
        Some([x, y, z]) => model.with_pivot([x, z, sy as f64 - y]),
        None => Ok(model),
    }
}

#[cfg(test)]
mod tests;
