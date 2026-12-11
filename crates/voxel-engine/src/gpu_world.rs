//! The world's GPU buffers, with room to grow, and the uploader that keeps
//! them in step with the streamer.

use crate::gpu::{Buffer, Gpu};
use crate::stream::Packet;
use crate::world::World;
use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;

/// Bytes of staged writes one frame can carry.
pub const UPLOAD_SEGMENT: u64 = 8 << 20;

pub struct GpuWorld {
    pub nodes: Buffer,
    pub mats: Buffer,
    pub normals: Buffer,
    /// Capacity in nodes / material bytes.
    pub node_cap: u32,
    pub mat_cap: u32,
    /// Two segments, one per frame in flight.
    staging: Buffer,
}

impl GpuWorld {
    /// Create the buffers at the given capacities and upload `world`.
    pub fn new(gpu: &mut Gpu, world: &World, node_cap: u32, mat_cap: u32) -> Result<Self> {
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST;
        let node_cap = node_cap.max(world.nodes.len() as u32);
        let mat_cap = mat_cap.max(4).max(world.materials_packed.len() as u32 * 4).div_ceil(4) * 4;
        let nodes = gpu.create_buffer("nodes", node_cap as u64 * 16, usage, MemoryLocation::GpuOnly)?;
        let mats = gpu.create_buffer("materials", mat_cap as u64, usage, MemoryLocation::GpuOnly)?;
        let normals = gpu.create_buffer(
            "normals",
            (node_cap as u64 * 2).div_ceil(4) * 4,
            usage,
            MemoryLocation::GpuOnly,
        )?;
        gpu.upload_to_buffer(&nodes, 0, bytemuck::cast_slice(&world.nodes))?;
        gpu.upload_to_buffer(&mats, 0, bytemuck::cast_slice(&world.materials_packed))?;
        gpu.upload_to_buffer(&normals, 0, bytemuck::cast_slice(&world.normals_packed))?;
        let staging = gpu.create_buffer(
            "world-staging",
            UPLOAD_SEGMENT * 2,
            vk::BufferUsageFlags::TRANSFER_SRC,
            MemoryLocation::CpuToGpu,
        )?;
        Ok(Self {
            nodes,
            mats,
            normals,
            node_cap,
            mat_cap,
            staging,
        })
    }

    pub fn bytes(&self) -> u64 {
        self.nodes.size + self.mats.size + self.normals.size
    }

    /// Record the copies that apply `packets`, in order, ahead of this
    /// frame's rendering. `segment` (0 or 1) must not be in use by a frame
    /// still in flight. The packets must total at most [`UPLOAD_SEGMENT`].
    pub fn record_packets(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        segment: usize,
        packets: &[Packet],
    ) -> Result<()> {
        if packets.is_empty() {
            return Ok(());
        }
        let seg_base = segment as u64 * UPLOAD_SEGMENT;
        let staging_raw = self.staging.raw;
        let staging = self
            .staging
            .mapped_slice_mut()
            .context("world staging not mapped")?;
        let raw = [self.nodes.raw, self.mats.raw, self.normals.raw];
        let mut cursor = 0u64;
        let mut regions: Vec<vk::BufferCopy> = Vec::new();
        // (where the regions of the command being gathered write: start -> end)
        let mut written: std::collections::BTreeMap<u64, u64> = std::collections::BTreeMap::new();
        for p in packets {
            let len = p.blob.len() as u64;
            anyhow::ensure!(cursor + len <= UPLOAD_SEGMENT, "world upload exceeds its segment");
            let base = seg_base + cursor;
            staging[base as usize..(base + len) as usize].copy_from_slice(&p.blob);
            // One command per target - and another wherever a region
            // writes where one before it in the packet wrote: within a
            // command the order of two writes to one place is not said,
            // and the later is the one meant. (A packet's regions were
            // taken not to overlap. A crater blown at a lake's shore -
            // the dig, the lumps it left hanging and the liquid let into
            // it, all built again in one pass of the streamer - sent
            // packets that wrote some nodes twice: said by the
            // validation layer, VUID-vkCmdCopyBuffer-pRegions-12482, not
            // seen as a wrong picture.)
            for (t, list) in p.regions.iter().enumerate() {
                if list.is_empty() {
                    continue;
                }
                regions.clear();
                written.clear();
                for &(src, dst, size) in list {
                    let end = dst + size as u64;
                    let over = written.range(..end).next_back().is_some_and(|(_, &e)| e > dst);
                    if over {
                        unsafe { d.cmd_copy_buffer(cb, staging_raw, raw[t], &regions) };
                        regions.clear();
                        written.clear();
                    }
                    written.insert(dst, end);
                    regions.push(vk::BufferCopy { src_offset: base + src as u64, dst_offset: dst, size: size as u64 });
                }
                unsafe { d.cmd_copy_buffer(cb, staging_raw, raw[t], &regions) };
            }
            cursor += len;
        }
        Ok(())
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        for b in [self.nodes, self.mats, self.normals, self.staging] {
            gpu.destroy_buffer(b);
        }
    }
}
