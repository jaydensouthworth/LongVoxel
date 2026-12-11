//! LVM version one. Integers and pivot bits are little endian. The header
//! stores the grid, then a palette of (byte, UTF-8 name), followed by a
//! zlib stream of (material byte, u32 run length) in x-fast order.

use super::*;
use crate::material::MaterialRegistry;
use flate2::{bufread::ZlibDecoder, write::ZlibEncoder, Compression};
use std::io::{BufRead, BufReader, Read, Write};

const MAGIC: &[u8; 4] = b"LVM\x01";

fn bytes<const N: usize>(reader: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

impl VoxelModel {
    pub fn write_lvm(&self, palette: &MaterialRegistry, mut writer: impl Write) -> Result<()> {
        let mut used = [false; 256];
        for &mat in &self.vox {
            used[mat as usize] = true;
        }
        used[0] = false;
        let mut names = Vec::new();
        for (id, &used) in used.iter().enumerate() {
            if !used {
                continue;
            }
            let name = palette.name(id as u8).as_bytes();
            ensure!(!name.is_empty(), "unnamed material byte {id} in model");
            names.push((id as u8, u16::try_from(name.len()).context("material name too long")?, name));
        }
        writer.write_all(MAGIC)?;
        for n in self.grid().size {
            writer.write_all(&n.to_le_bytes())?;
        }
        writer.write_all(&self.block.to_le_bytes())?;
        for v in self.pivot {
            writer.write_all(&v.to_le_bytes())?;
        }
        writer.write_all(&(names.len() as u16).to_le_bytes())?;
        for (id, len, name) in names {
            writer.write_all(&[id])?;
            writer.write_all(&len.to_le_bytes())?;
            writer.write_all(name)?;
        }
        let mut stream = ZlibEncoder::new(writer, Compression::default());
        let mut rest = self.vox.as_slice();
        while let Some(&mat) = rest.first() {
            let limit = rest.len().min(u32::MAX as usize);
            let count = rest[..limit].iter().position(|&m| m != mat).unwrap_or(limit);
            stream.write_all(&[mat])?;
            stream.write_all(&(count as u32).to_le_bytes())?;
            rest = &rest[count..];
        }
        stream.finish()?.write_all(b"END1")?;
        Ok(())
    }

    /// Resolve file material names against the scene palette. The caller's
    /// voxel budget bounds decoded memory before any run is expanded.
    pub fn read_lvm(reader: impl Read, palette: &MaterialRegistry, voxel_budget: usize) -> Result<Self> {
        let (grid, vox) = Self::decode_lvm(reader, palette, voxel_budget, true)?;
        Self::from_voxels(grid.size, grid.block, vox)?.with_pivot(grid.pivot)
    }

    /// Validate the same palette, voxel runs and end marker as a placement,
    /// returning just the bounds needed by the editor's placement preview.
    pub fn read_lvm_grid(reader: impl Read, palette: &MaterialRegistry, voxel_budget: usize, block: i64) -> Result<PrefabGrid> {
        let (grid, _) = Self::decode_lvm(reader, palette, voxel_budget, false)?;
        grid_len(grid.size, block)?;
        Ok(PrefabGrid { block, ..grid })
    }

    /// Read bounds and named material dependencies without inflating any
    /// voxel runs. Full asset validation still uses read_lvm or read_lvm_grid.
    pub fn lvm_header(mut reader: impl Read) -> Result<(PrefabGrid, Vec<(u8, String)>)> {
        let mut names = Vec::new();
        let (grid, _) = Self::header(&mut reader, usize::MAX, |byte, name| {
            names.push((byte, name));
            Ok(())
        })?;
        Ok((grid, names))
    }

    fn header(mut input: impl Read, voxel_budget: usize, mut material: impl FnMut(u8, String) -> Result<()>) -> Result<(PrefabGrid, usize)> {
        ensure!(&bytes::<4>(&mut input)? == MAGIC, "unsupported LVM header or version");
        let mut size = [0; 3];
        for n in &mut size {
            *n = u32::from_le_bytes(bytes(&mut input)?);
        }
        let block = i64::from_le_bytes(bytes(&mut input)?);
        let len = grid_len(size, block)?;
        ensure!(len <= voxel_budget, "model requires {len} voxels, budget is {voxel_budget}");
        let mut pivot = [0.; 3];
        for v in &mut pivot {
            *v = f64::from_le_bytes(bytes(&mut input)?);
        }
        ensure!(pivot.iter().all(|v| v.is_finite()), "non-finite LVM pivot");
        let count = u16::from_le_bytes(bytes(&mut input)?);
        ensure!(count <= 255, "too many LVM palette entries");
        let mut used = [false; 256];
        used[0] = true;
        for _ in 0..count {
            let [from] = bytes(&mut input)?;
            ensure!(!used[from as usize], "repeated or reserved LVM palette byte {from}");
            used[from as usize] = true;
            let len = u16::from_le_bytes(bytes(&mut input)?);
            let mut name = vec![0; len as usize];
            input.read_exact(&mut name)?;
            material(from, String::from_utf8(name)?)?;
        }
        Ok((PrefabGrid {size, block, pivot}, len))
    }

    fn decode_lvm(reader: impl Read, palette: &MaterialRegistry, voxel_budget: usize, expand: bool) -> Result<(PrefabGrid, Vec<u8>)> {
        let mut input = BufReader::new(reader);
        let mut remap = [None; 256];
        remap[0] = Some(0);
        let mut seen = [false; 256];
        let (grid, len) = Self::header(&mut input, voxel_budget, |from, name| {
            let to = palette.id(&name).filter(|&m| m != 0).with_context(|| format!("unknown LVM material {name:?}"))?;
            ensure!(!seen[to as usize], "repeated LVM material {name:?}");
            seen[to as usize] = true;
            remap[from as usize] = Some(to);
            Ok(())
        })?;
        let mut stream = ZlibDecoder::new(input);
        let mut vox = Vec::new();
        if expand { vox.try_reserve_exact(len).context("allocating voxel model")?; }
        let mut remaining = len;
        // Detailed assets can have one run per voxel. Inflate a batch and
        // keep any partial five-byte record for the next read.
        let mut runs = [0; 5 * 2048];
        let mut pending = 0;
        loop {
            let count = match stream.read(&mut runs[pending..]) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if count == 0 { break; }
            let filled = pending + count;
            let (records, tail) = runs[..filled].as_chunks::<5>();
            for &[id, a, b, c, d] in records {
                let mat = remap[id as usize].with_context(|| format!("unmapped LVM palette byte {id}"))?;
                let run = u32::from_le_bytes([a, b, c, d]) as usize;
                ensure!(run > 0 && run <= remaining, "LVM run exceeds model dimensions");
                if expand {
                    if run == 1 { vox.push(mat); }
                    else { vox.resize(vox.len() + run, mat); }
                }
                remaining -= run;
            }
            pending = tail.len();
            runs.copy_within(filled-pending..filled, 0);
        }
        ensure!(remaining == 0 && pending == 0, "incomplete LVM voxel runs");
        let mut input = stream.into_inner();
        ensure!(&bytes::<4>(&mut input)? == b"END1", "missing LVM end marker");
        ensure!(input.fill_buf()?.is_empty(), "trailing bytes after LVM stream");
        Ok((grid, vox))
    }

    /// The same dense grid in a world with a different instance block size.
    pub fn with_block(mut self, block: i64) -> Result<Self> {
        grid_len(self.grid().size, block)?;
        self.block = block;
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::Material;

    fn palette(rock: u8) -> MaterialRegistry {
        let mut m = MaterialRegistry::new();
        m.set(rock, "rock", Material::hard([0.3; 3], 0., 0.));
        m
    }

    #[test]
    fn lvm_remaps_names_and_round_trips_dimensions_pivot_and_holes() {
        let m = VoxelModel::from_voxels([3, 1, 2], 16, vec![0, 7, 7, 0, 7, 0]).unwrap().with_pivot([2.5, 1., -0.25]).unwrap();
        let mut bytes = Vec::new();
        m.write_lvm(&palette(7), &mut bytes).unwrap();
        let decoded = VoxelModel::read_lvm(&bytes[..], &palette(202), 6).unwrap();
        assert_eq!(decoded.grid(), m.grid());
        assert_eq!(decoded.voxels(), &[0, 202, 202, 0, 202, 0]);
        assert!(VoxelModel::read_lvm(&bytes[..], &palette(7), 5).is_err());
        assert!(VoxelModel::read_lvm(&bytes[..], &MaterialRegistry::new(), 6).is_err());
        let grid = VoxelModel::read_lvm_grid(&bytes[..], &palette(202), 6, 64).unwrap();
        assert_eq!(grid, PrefabGrid { block: 64, ..m.grid() });
        assert!(VoxelModel::read_lvm_grid(&bytes[..], &palette(202), 5, 16).is_err());
        assert!(VoxelModel::read_lvm_grid(&bytes[..], &MaterialRegistry::new(), 6, 16).is_err());
        let mut again = Vec::new();
        VoxelModel::read_lvm(&bytes[..], &palette(7), 6).unwrap().write_lvm(&palette(7), &mut again).unwrap();
        assert_eq!(bytes, again);
        assert!(VoxelModel::read_lvm(&bytes[..bytes.len() - 1], &palette(7), 6).is_err());
        bytes.extend_from_slice(b"extra");
        assert!(VoxelModel::read_lvm(&bytes[..], &palette(7), 6).is_err());
        assert!(VoxelModel::read_lvm_grid(&bytes[..], &palette(7), 6, 16).is_err());
    }

    #[test]
    fn both_readers_validate_runs_across_short_reads_and_reject_partial_records() {
        struct Short<'a>(&'a [u8]);
        impl Read for Short<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let take = buf.len().min(7);
                self.0.read(&mut buf[..take])
            }
        }
        let palette = palette(7);
        let grid = VoxelModel::from_fn([65, 17, 23], 16, |x, y, z| if (x+y+z)%2 == 0 { 7 } else { 0 });
        let mut file = Vec::new();
        grid.write_lvm(&palette, &mut file).unwrap();
        let size = grid.voxels().len();
        let read = VoxelModel::read_lvm(Short(&file), &palette, size).unwrap();
        assert_eq!(read.voxels(), grid.voxels());
        assert_eq!(VoxelModel::read_lvm_grid(Short(&file), &palette, size, 16).unwrap(), grid.grid());
        // Replace the compressed payload, keeping the original single four-byte palette name.
        let header = 4 + 12 + 8 + 24 + 2 + 1 + 2 + 4;
        let mut source = file.as_slice();
        assert_eq!(VoxelModel::lvm_header(&mut source).unwrap(), (grid.grid(), vec![(7, "rock".into())]));
        assert_eq!(source, &file[header..]);
        assert!(VoxelModel::lvm_header(&file[..header - 1]).is_err());
        for bad in [vec![7, 0, 0, 0, 0], vec![7, 1, 0], vec![7, 1, 0, 0, 0], vec![3, 1, 0, 0, 0], vec![7, 255, 255, 255, 255]] {
            let mut writer = ZlibEncoder::new(file[..header].to_vec(), Compression::default());
            writer.write_all(&bad).unwrap();
            let mut damaged = writer.finish().unwrap();
            damaged.extend_from_slice(b"END1");
            assert!(VoxelModel::read_lvm(&damaged[..], &palette, size).is_err());
            assert!(VoxelModel::read_lvm_grid(&damaged[..], &palette, size, 16).is_err());
        }
    }
}
