//! Feed a replacement world into the same queue that draws the current one.
//! Its three buffers stay private until the last copy has been recorded.
use super::*;
use anyhow::ensure;

#[must_use = "finish the upload or discard its buffers with cancel"]
pub struct WorldUpload {
    pub(super) target: GpuWorld,
    source: World,
    copied: u64,
    total: u64,
}

pub(super) fn data(world: &World) -> [&[u8]; 3] {
    [
        bytemuck::cast_slice(&world.nodes),
        bytemuck::cast_slice(&world.materials_packed),
        bytemuck::cast_slice(&world.normals_packed),
    ]
}

impl WorldUpload {
    pub fn new(gpu: &mut Gpu, world: World, node_cap: u32, mat_cap: u32) -> Result<Self> {
        Self::allocate(gpu.buffers(), world, node_cap, mat_cap)
    }
    pub(super) fn allocate(
        gpu: &Buffers,
        world: World,
        node_cap: u32,
        mat_cap: u32,
    ) -> Result<Self> {
        let target = GpuWorld::allocate(gpu, &world, node_cap, mat_cap)?;
        Self::into_buffers(gpu, world, target)
    }

    pub(super) fn into_buffers(gpu: &Buffers, world: World, mut target: GpuWorld) -> Result<Self> {
        let total = data(&world).iter().map(|bytes| bytes.len() as u64).sum();
        target.material_pairs = world.material_pairs || crate::world::material_pairs_enabled();
        let sizes = [target.nodes.size, target.mats.size, target.normals.size];
        if sizes
            .into_iter()
            .zip(data(&world))
            .any(|(limit, data)| data.len() as u64 > limit)
        {
            target.release(gpu);
            anyhow::bail!("world payload exceeds upload capacity");
        }
        Ok(Self {
            target,
            source: world,
            copied: 0,
            total,
        })
    }

    /// Bytes recorded on this queue and total upload size.
    pub fn progress(&self) -> (u64, u64) {
        (self.copied, self.total)
    }

    pub fn ready(&self) -> bool {
        self.copied == self.total
    }

    /// Record at most one segment. The host has already waited on the
    /// frame fence for this segment. Other frames can read the old world.
    /// Submit all calls on one queue in the order they were recorded.
    pub fn record(
        &mut self,
        device: &ash::Device,
        cb: vk::CommandBuffer,
        segment: usize,
        budget: u64,
    ) -> Result<u64> {
        ensure!(segment < 2, "invalid upload segment");
        ensure!(budget >= 4, "a world transfer requires at least four bytes");
        if self.ready() {
            return Ok(0);
        }
        let base = segment as u64 * UPLOAD_SEGMENT;
        let length = (budget.min(UPLOAD_SEGMENT) & !3).min(self.total - self.copied);
        let raw = self.target.staging.raw;
        let dst = [
            self.target.nodes.raw,
            self.target.mats.raw,
            self.target.normals.raw,
        ];
        let staging = self
            .target
            .staging
            .mapped_slice_mut()
            .context("world staging not mapped")?;
        let mut offset = 0;
        for (bytes, buffer) in data(&self.source).into_iter().zip(dst) {
            let end = offset + bytes.len() as u64;
            // Intersect this payload with the part of the concatenated
            // three arrays that belongs to this upload.
            let begin = self.copied.max(offset);
            let stop = (self.copied + length).min(end);
            if stop > begin {
                let src = base + begin - self.copied;
                let at = begin - offset;
                let size = stop - begin;
                staging[src as usize..(src + size) as usize]
                    .copy_from_slice(&bytes[at as usize..(at + size) as usize]);
                let region = vk::BufferCopy {
                    src_offset: src,
                    dst_offset: at,
                    size,
                };
                unsafe {
                    device.cmd_copy_buffer(cb, raw, buffer, &[region]);
                }
            }
            offset = end;
        }
        self.copied += length;
        if self.ready() {
            // Covers all the earlier submits in this queue too. Copies in
            // different frames have disjoint destinations.
            let barrier = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(
                    vk::PipelineStageFlags2::COMPUTE_SHADER
                        | vk::PipelineStageFlags2::VERTEX_SHADER
                        | vk::PipelineStageFlags2::FRAGMENT_SHADER,
                )
                .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ);
            unsafe {
                device.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(&[barrier]),
                );
            }
        }
        Ok(length)
    }

    /// Wait for the last frame fence before reusing the staging segments.
    pub fn finish(self) -> std::result::Result<(GpuWorld, World), Self> {
        if self.ready() {
            Ok((self.target, self.source))
        } else {
            Err(self)
        }
    }

    /// No submitted frame may still use these buffers.
    pub fn cancel(self, gpu: &mut Gpu) {
        self.target.destroy(gpu);
    }
}

#[test]
#[ignore = "requires a Vulkan device"]
fn chunked_copy_matches_all_three_source_arrays() -> Result<()> {
    use crate::world::GpuNode;
    let mut gpu = Gpu::new(false)?;
    let count = 534_317;
    let make = |n: usize| -> World {
        World {
            material_pairs: false,
            nodes: (0..n as u32)
                .map(|i| GpuNode {
                    mask: [i, !i],
                    base: i.wrapping_mul(311),
                    meta: i.reverse_bits(),
                })
                .collect(),
            materials_packed: (0..n as u32 + 1).map(|i| i.rotate_left(7)).collect(),
            normals_packed: (0..n.div_ceil(2) as u32)
                .map(|i| !i.rotate_left(17))
                .collect(),
            root_size_vox: 4,
            material_count: n * 4 + 3,
            prefabs: None,
        }
    };
    let mut aborted = WorldUpload::new(&mut gpu, make(11), 0, 0)?;
    gpu.one_shot(|d, cb| {
        assert!(aborted.record(d, cb, 2, 4).is_err());
        assert!(aborted.record(d, cb, 0, 2).is_err());
        assert_eq!(aborted.record(d, cb, 0, 7).unwrap(), 4);
    })?;
    assert!(!aborted.ready());
    aborted.cancel(&mut gpu);
    for size in [128, count, 7] {
        WorldUpload::request(&mut gpu, make(size), 0, 0)?;
        assert!(WorldUpload::request(&mut gpu, make(42), 0, 0).is_err());
        WorldUpload::cancel_request(&mut gpu);
        assert!(WorldUpload::poll(&mut gpu).is_err());
    }
    // The next scene has different packing and a smaller payload. A
    // retained tree must be completely overwritten, metadata included.
    let mut first = make(count + 25);
    first.material_pairs = true;
    let initial = GpuWorld::new(&mut gpu, &first, 0, 0)?;
    let original = initial.nodes.raw;
    let retained = gpu.memory_available().is_some_and(|b| b >= 1 << 30);
    initial.recycle(&mut gpu);
    WorldUpload::request(&mut gpu, make(count), 0, 0)?;
    let mut pending = loop {
        if let Some(upload) = WorldUpload::poll(&mut gpu)? {
            break upload;
        }
        std::thread::yield_now();
    };
    assert_eq!(
        pending.target.material_pairs,
        crate::world::material_pairs_enabled()
    );
    if retained && pending.target.node_cap == count as u32 + 25 {
        assert_eq!(pending.target.nodes.raw, original);
    }
    let mut frame = 0;
    while !pending.ready() {
        let budget = [3_000_001, 4, 1_111_110, UPLOAD_SEGMENT * 2][frame % 4];
        let (before, _) = pending.progress();
        gpu.one_shot(|d, cb| {
            let copied = pending.record(d, cb, frame % 2, budget).unwrap();
            assert!(copied > 0 && copied <= budget.min(UPLOAD_SEGMENT));
            assert_eq!(pending.progress().0, before + copied);
        })?;
        frame += 1;
    }
    let (target, world) = pending.finish().ok().unwrap();
    let result = (|| -> Result<()> {
        for (expected, buf) in
            data(&world)
                .into_iter()
                .zip([&target.nodes, &target.mats, &target.normals])
        {
            let size = expected.len() as u64;
            let output = gpu.create_buffer(
                "staged-read",
                size,
                vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuToCpu,
            )?;
            let copy = gpu.one_shot(|d, cb| unsafe {
                let barrier = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COPY)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_READ);
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(&[barrier]),
                );
                d.cmd_copy_buffer(
                    cb,
                    buf.raw,
                    output.raw,
                    &[vk::BufferCopy {
                        src_offset: 0,
                        dst_offset: 0,
                        size,
                    }],
                );
            });
            let same = output
                .mapped_slice()
                .is_some_and(|s| s.get(..expected.len()) == Some(expected));
            gpu.destroy_buffer(output);
            copy?;
            ensure!(same, "mismatched {size} bytes");
        }
        Ok(())
    })();
    target.recycle(&mut gpu);
    // Refuse a cached allocation that would truncate future stream edits.
    WorldUpload::request(&mut gpu, make(100), count as u32 + 200, 0)?;
    let larger = loop {
        if let Some(upload) = WorldUpload::poll(&mut gpu)? {
            break upload;
        }
        std::thread::yield_now();
    };
    assert!(larger.target.node_cap >= count as u32 + 200);
    larger.target.retire(&mut gpu);
    // Dropping the GPU must drain both a retired world and an
    // unclaimed reservation before it destroys the allocator.
    WorldUpload::request(&mut gpu, make(1023), 0, 0)?;
    result
}
