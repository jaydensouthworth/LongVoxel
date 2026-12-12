//! The world's GPU buffers, with room to grow, and the uploader that keeps
//! them in step with the streamer.

use crate::gpu::{Buffer, Buffers, Gpu};
use crate::stream::Packet;
use crate::world::World;
use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;

mod jobs;
pub(crate) use jobs::Jobs;
mod upload;
pub use upload::WorldUpload;

/// Bytes of staged writes one frame can carry.
pub const UPLOAD_SEGMENT: u64 = 8 << 20;

pub struct GpuWorld {
    /// Includes the layouts the streamer may introduce after the first upload.
    pub material_pairs: bool,
    pub nodes: Buffer,
    pub mats: Buffer,
    pub normals: Buffer,
    /// Capacity in nodes / material bytes.
    pub node_cap: u32,
    pub mat_cap: u32,
    /// Two segments, one per frame in flight.
    staging: Buffer,
}

// Ownership transfers to GpuWorld only after all allocations and uploads succeed.
struct Pending<'a> {
    gpu: &'a Buffers,
    buffers: Vec<Buffer>,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        for buffer in self.buffers.drain(..).rev() {
            self.gpu.destroy_buffer(buffer);
        }
    }
}

impl GpuWorld {
    /// Create the buffers at the given capacities and upload `world`.
    pub fn new(gpu: &mut Gpu, world: &World, node_cap: u32, mat_cap: u32) -> Result<Self> {
        let target = Self::allocate(gpu.buffers(), world, node_cap, mat_cap)
            .with_context(|| format!("creating GPU world, available device-local memory: {}", gpu.device_memory_left()))?;
        let buffers = [&target.nodes, &target.mats, &target.normals];
        let result = ["nodes", "materials", "normals"].into_iter().zip(buffers)
            .zip(upload::data(world)).try_for_each(|((name, buf), data)| {
                gpu.upload_to_buffer(buf, 0, data)
                    .with_context(|| format!("uploading {} bytes of world {name}", data.len()))
            });
        if let Err(error) = result {
            target.destroy(gpu);
            return Err(error);
        }
        Ok(target)
    }

    fn allocate(gpu: &Buffers, world: &World, node_cap: u32, mat_cap: u32) -> Result<Self> {
        let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST;
        #[cfg(test)]
        let usage = usage | vk::BufferUsageFlags::TRANSFER_SRC; // verify byte-for-byte readback
        let node_cap = node_cap.max(u32::try_from(world.nodes.len()).context("world exceeds the node index range")?).max(1);
        let material_bytes = world.materials_packed.len() as u64 * 4;
        let mat_cap = u32::try_from(u64::from(mat_cap.max(4)).max(material_bytes).div_ceil(4) * 4)
            .context("world exceeds the material index range")?;
        let nodes = u64::from(node_cap) * 16;
        let materials = u64::from(mat_cap);
        let normals = (u64::from(node_cap) * 2).div_ceil(4) * 4;
        let staging = UPLOAD_SEGMENT * 2;
        let buffers = (|| -> Result<_> {
            let mut pending = Pending { gpu, buffers: Vec::with_capacity(4) };
            for (name, bytes) in [("nodes", nodes), ("materials", materials), ("normals", normals)] {
                let buffer = pending.gpu.create_buffer(name, bytes, usage, MemoryLocation::GpuOnly)
                    .with_context(|| format!("creating buffer {name:?} ({bytes} bytes)"))?;
                pending.buffers.push(buffer);
            }
            let buffer = pending.gpu.create_buffer("world-staging", staging,
                vk::BufferUsageFlags::TRANSFER_SRC, MemoryLocation::CpuToGpu)?;
            pending.buffers.push(buffer);
            Ok(std::mem::take(&mut pending.buffers))
        })().with_context(|| {
            format!("creating GPU world (nodes {nodes}, materials {materials}, normals {normals}, staging {staging} bytes)")
        })?;
        let [nodes, mats, normals, staging] = buffers.try_into().unwrap_or_else(|_| unreachable!());
        log::debug!(
            "GPU world buffers: {} node records, {} material bytes, {} normal bytes; {} node slots, {} material bytes reserved",
            world.nodes.len(), material_bytes, world.normals_packed.len() * 4, node_cap, mat_cap
        );
        let material_pairs = world.material_pairs || crate::world::material_pairs_enabled();
        Ok(Self { nodes, mats, normals, staging, node_cap, mat_cap, material_pairs })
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
        // A later packet can replace bytes written by an earlier one. The
        // first transfer must also wait for preceding frames' world reads.
        let order_copies = |before: vk::PipelineStageFlags2, access: vk::AccessFlags2| {
            let barrier = vk::MemoryBarrier2::default()
                .src_stage_mask(before)
                .src_access_mask(access)
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE);
            unsafe {
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&barrier)));
            }
        };
        let copy = vk::PipelineStageFlags2::COPY;
        let writes = vk::AccessFlags2::TRANSFER_WRITE;
        let readers = vk::PipelineStageFlags2::COMPUTE_SHADER
            | vk::PipelineStageFlags2::VERTEX_SHADER
            | vk::PipelineStageFlags2::FRAGMENT_SHADER;
        for (i, p) in packets.iter().enumerate() {
            let len = p.blob.len() as u64;
            anyhow::ensure!(cursor + len <= UPLOAD_SEGMENT, "world upload exceeds its segment");
            let base = seg_base + cursor;
            staging[base as usize..(base + len) as usize].copy_from_slice(&p.blob);
            if i == 0 {
                order_copies(copy | readers, writes | vk::AccessFlags2::SHADER_STORAGE_READ);
            } else {
                order_copies(copy, writes);
            }
            // The streamer sorts and coalesces destinations on its packing
            // thread. Preserve write order if another caller supplies a
            // list that goes backwards or overwrites an earlier region.
            for (t, list) in p.regions.iter().enumerate() {
                regions.clear();
                let mut end = 0;
                for &(src, dst, size) in list {
                    if dst < end {
                        unsafe { d.cmd_copy_buffer(cb, staging_raw, raw[t], &regions) };
                        order_copies(copy, writes);
                        regions.clear();
                    }
                    regions.push(vk::BufferCopy { src_offset: base + src as u64, dst_offset: dst, size: size as u64 });
                    end = dst + size as u64;
                }
                if !regions.is_empty() {
                    unsafe { d.cmd_copy_buffer(cb, staging_raw, raw[t], &regions) };
                }
            }
            cursor += len;
        }
        // Both the ray passes and the rasterized bodies look into the world.
        let ready = vk::MemoryBarrier2::default()
            .src_stage_mask(copy)
            .src_access_mask(writes)
            .dst_stage_mask(readers)
            .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ);
        unsafe {
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&ready)));
        }
        Ok(())
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        self.release(gpu.buffers())
    }

    fn release(self, gpu: &Buffers) {
        for b in [self.nodes, self.mats, self.normals, self.staging] {
            gpu.destroy_buffer(b);
        }
    }
}
