//! The world's GPU buffers, with room to grow, and the uploader that keeps
//! them in step with the streamer.

use crate::gpu::{Buffer, Gpu};
use crate::stream::{Target, Write};
use crate::world::World;
use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;
use std::collections::BTreeMap;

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
        let mat_cap = mat_cap.max(world.materials_packed.len() as u32 * 4).div_ceil(4) * 4;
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

    /// Record the copies that apply `writes`, in order, ahead of this
    /// frame's rendering. `segment` (0 or 1) must not be in use by a frame
    /// still in flight. The writes must total at most [`UPLOAD_SEGMENT`].
    pub fn record_writes(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        segment: usize,
        writes: &[Write],
    ) -> Result<()> {
        if writes.is_empty() {
            return Ok(());
        }
        let seg_base = segment as u64 * UPLOAD_SEGMENT;
        let staging_raw = self.staging.raw;
        let staging = self
            .staging
            .mapped_slice_mut()
            .context("world staging not mapped")?;
        // Regions of one copy command must not overlap in the destination,
        // but later writes do overwrite earlier ones (a block, then one
        // node of it). Commands run in order, so start a new command for a
        // target whenever a write overlaps what its current one holds.
        struct Pending {
            regions: Vec<vk::BufferCopy>,
            spans: BTreeMap<u64, u64>, // dst offset -> end
        }
        let mut pending: [Pending; 3] = std::array::from_fn(|_| Pending {
            regions: Vec::new(),
            spans: BTreeMap::new(),
        });
        let raw = [self.nodes.raw, self.mats.raw, self.normals.raw];
        let flush = |p: &mut Pending, dst: vk::Buffer| {
            if !p.regions.is_empty() {
                unsafe { d.cmd_copy_buffer(cb, staging_raw, dst, &p.regions) };
                p.regions.clear();
                p.spans.clear();
            }
        };
        let mut cursor = 0u64;
        for w in writes {
            let len = w.data.len() as u64;
            anyhow::ensure!(cursor + len <= UPLOAD_SEGMENT, "world upload exceeds its segment");
            let s = (seg_base + cursor) as usize;
            staging[s..s + w.data.len()].copy_from_slice(&w.data);
            let t = match w.target {
                Target::Nodes => 0,
                Target::Mats => 1,
                Target::Normals => 2,
            };
            let (lo, hi) = (w.offset, w.offset + len);
            let p = &mut pending[t];
            let overlaps = p
                .spans
                .range(..hi)
                .next_back()
                .is_some_and(|(_, &end)| end > lo);
            if overlaps {
                flush(p, raw[t]);
            }
            p.regions.push(vk::BufferCopy {
                src_offset: seg_base + cursor,
                dst_offset: w.offset,
                size: len,
            });
            p.spans.insert(lo, hi);
            cursor += len;
        }
        for (t, p) in pending.iter_mut().enumerate() {
            flush(p, raw[t]);
        }
        Ok(())
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        for b in [self.nodes, self.mats, self.normals, self.staging] {
            gpu.destroy_buffer(b);
        }
    }
}
