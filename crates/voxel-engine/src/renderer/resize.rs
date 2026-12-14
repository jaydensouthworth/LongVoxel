//! Frame-sized storage. Keep the active viewport and its external views
//! valid until every replacement succeeds.
use super::{recovery, Buffer, Gpu, Image, TraceRenderer, COLOR_SUBRANGE, HOLE_CAP, PYR_LEVELS};
use anyhow::{ensure, Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;

// A tile holds 1024 rays, dispatched 64 at a time. Leave room for the
// entire recovery queue, as in frame.glsl.
const SINGLE: u32 = (65_535 - HOLE_CAP / 64) / 16;
const RAY_BYTES: u32 = 16;

pub(super) fn split_dispatch(tiles: u32) -> bool {
    tiles > SINGLE
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    width: u32,
    height: u32,
    gbuf: recovery::Storage,
    ray_offset: u64,
    ray_bytes: u64,
    mirror_bytes: u64,
    pyramid_bytes: u64,
}

impl Layout {
    fn new(width: u32, height: u32, limits: &vk::PhysicalDeviceLimits) -> Result<Self> {
        // MirrorRay dedicates 14 bits to each coordinate. This also
        // bounds all products in the shaders' 32-bit address arithmetic.
        let limit = limits.max_image_dimension2_d.min(1 << 14);
        ensure!(
            (1..=limit).contains(&width) && (1..=limit).contains(&height),
            "render size {width}x{height} exceeds the supported range of 1..={limit} per axis"
        );
        let tiles = width.div_ceil(32) * height.div_ceil(32);
        // One RayEntry per pixel, including recovery. The high bit of
        // the packed coordinate chooses the trace pass (frame.glsl).
        let ray_bytes = u64::from(tiles * 1024 + HOLE_CAP) * u64::from(RAY_BYTES);
        let max_storage = limits.max_storage_buffer_range;
        ensure!(
            ray_bytes <= u64::from(max_storage),
            "ray list for {width}x{height} needs {ray_bytes} bytes, storage buffer limit is {max_storage}"
        );
        let gbuf = recovery::Storage::new(width, height);
        ensure!(
            gbuf.width <= limits.max_image_dimension2_d
                && gbuf.height <= limits.max_image_dimension2_d,
            "geometry buffer for {width}x{height} exceeds image dimension limit {}",
            limits.max_image_dimension2_d
        );
        // Keep the two indirect dispatch headers in front of the ray
        // list. After tracing, mirrorlist reuses the space occupied by
        // pattern rays. Recovery rays remain live through shading and
        // are always outside that region, even in a smaller viewport.
        //
        // Each pixel can appear in at most one list. holes.comp rejects
        // pixels traced in the current pattern. A 12-byte MirrorRay
        // therefore fits inside the 16-byte slot reserved for every
        // full-rate pixel. No memory depends on the selected ray rate.
        let ray_offset = limits.min_storage_buffer_offset_alignment.max(32);
        let mirror_bytes = 32 + u64::from(width * height) * 12;
        debug_assert!(mirror_bytes <= ray_offset + u64::from(tiles * 1024 * RAY_BYTES));
        let pyramid_bytes = (1..=PYR_LEVELS)
            .map(|l| {
                let b = 1 << l;
                u64::from(width.div_ceil(b) * height.div_ceil(b)) * 8
            })
            .sum();
        Ok(Self {
            width,
            height,
            gbuf,
            ray_offset,
            ray_bytes,
            mirror_bytes,
            pyramid_bytes,
        })
    }

    fn fits(&self, next: Self) -> bool {
        next.width <= self.width && next.height <= self.height
    }

    /// The driver may add alignment or tiling overhead. Check this lower
    /// bound before allocating, then handle individual failures as well.
    fn bytes(&self) -> u64 {
        self.ray_offset
            + self.ray_bytes
            + self.pyramid_bytes
            + IMAGES
                .iter()
                .map(|&(bindings, _, format)| {
                    let (w, h) = self.extent(bindings[0]);
                    let bytes = match format {
                        vk::Format::R16_SFLOAT => 2,
                        vk::Format::R32_SFLOAT | vk::Format::R32_UINT => 4,
                        vk::Format::R16G16B16A16_SFLOAT | vk::Format::R32G32_UINT => 8,
                        vk::Format::R32G32B32A32_UINT => 16,
                        _ => unreachable!(),
                    };
                    u64::from(w * h) * bytes
                })
                .sum::<u64>()
    }

    fn extent(&self, binding: u32) -> (u32, u32) {
        if binding == 8 {
            (self.gbuf.width, self.gbuf.height)
        } else {
            (self.width, self.height)
        }
    }

    fn buffers(&self) -> [(u32, &'static str, u64, vk::BufferUsageFlags); 2] {
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
        let indirect =
            storage | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::INDIRECT_BUFFER;
        [
            (16, "ray-list", self.ray_offset + self.ray_bytes, indirect),
            (15, "depth-pyramid", self.pyramid_bytes, storage),
        ]
    }

    fn allocate_image(&self, gpu: &mut Gpu, i: usize) -> Result<Image> {
        let ([binding, _], name, format) = IMAGES[i];
        let (width, height) = self.extent(binding);
        let mut usage = vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_DST;
        match binding {
            0 | 6 => usage |= vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::SAMPLED,
            5 | 7 => usage |= vk::ImageUsageFlags::TRANSFER_SRC,
            _ => {}
        }
        gpu.create_storage_image(name, width, height, format, usage)
    }

    // If a second full frame won't fit, reuse storage for each temporary
    // resource as soon as it has been superseded. Neither dimension may
    // shrink, so any new allocation can also serve the original viewport.
    fn extension(
        &self,
        wanted: Self,
        limits: &vk::PhysicalDeviceLimits,
        free: u64,
    ) -> Option<Self> {
        if self.fits(wanted) || wanted.bytes() <= free {
            return None;
        }
        // Compositors can issue the width and height configurations
        // separately. Keep a small surplus on the other axis, but never
        // turn a monitor rotation into a square allocation.
        let next = Self::new(
            self.width.max(wanted.width),
            self.height.max(wanted.height),
            limits,
        )
        .ok()?;
        if next.width - wanted.width >= 128
            || next.height - wanted.height >= 128
            || next.gbuf.width < self.gbuf.width
            || next.gbuf.height < self.gbuf.height
        {
            return None;
        }
        // The ray list is the largest single allocation. Stage both
        // externally visible colour and depth pairs together (24 B/pixel).
        let peak = (next.ray_offset + next.ray_bytes).max(u64::from(next.width * next.height) * 24);
        (next.bytes() - self.bytes() + peak <= free).then_some(next)
    }

    fn check_budget(&self, free: Option<u64>) -> Result<()> {
        if let Some(free) = free {
            let bytes = self.bytes();
            ensure!(
                bytes <= free,
                "trace targets for {}x{} need at least {bytes} bytes, available device-local memory: {free} bytes",
                self.width,
                self.height
            );
        }
        Ok(())
    }

    fn replacement(
        &self,
        next: Self,
        limits: &vk::PhysicalDeviceLimits,
        free: Option<u64>,
    ) -> Result<Option<Self>> {
        if self.fits(next) {
            // Ordinary shrinking only changes the active viewport. Return
            // significant excess storage after leaving a large display.
            let old = self.bytes();
            let new = next.bytes();
            return Ok((new * 2 < old
                && old - new >= 128 << 20
                && next.check_budget(free).is_ok())
            .then_some(next));
        }
        next.check_budget(free)?;
        // During a live drag amortize allocations over small changes to
        // either axis. Avoid padding tiny axes or reserving a square on
        // landscape-to-portrait transitions.
        let pad = |n: u32| n.next_multiple_of(128).min(n + n / 8);
        let padded = Self::new(pad(next.width), pad(next.height), limits)
            .ok()
            .filter(|p| p.check_budget(free).is_ok());
        Ok(Some(padded.unwrap_or(next)))
    }
}

// The pipeline specialization fixes the offsets of two u32 tile tables
// and enables 2-D indexing for indirect dispatches. Size the tables once
// for every legal grid on this device (at most 2 MiB). The actual ray
// lists remain sized to the backing images. A compact direct dispatch
// still works with 2-D indexing, since its only row has index zero.
fn tile_stride(limits: &vk::PhysicalDeviceLimits) -> u32 {
    let axis = limits.max_image_dimension2_d.min(1 << 14).div_ceil(32);
    let tiles = (limits.max_storage_buffer_range / RAY_BYTES).saturating_sub(HOLE_CAP) / 1024;
    let max_tiles = tiles.min(axis * axis);
    if split_dispatch(max_tiles) {
        max_tiles.next_power_of_two()
    } else {
        SINGLE
    }
}

// Bindings by frame parity, debug name and image format. This one list
// drives allocation, descriptor writes, image transitions and teardown.
const IMAGES: [([u32; 2], &str, vk::Format); 14] = [
    ([0, 6], "color-a", vk::Format::R16G16B16A16_SFLOAT),
    ([6, 0], "color-b", vk::Format::R16G16B16A16_SFLOAT),
    ([5, 7], "t-a", vk::Format::R32_SFLOAT),
    ([7, 5], "t-b", vk::Format::R32_SFLOAT),
    ([17, 18], "near-a", vk::Format::R32_SFLOAT),
    ([18, 17], "near-b", vk::Format::R32_SFLOAT),
    ([14; 2], "shaded", vk::Format::R16G16B16A16_SFLOAT),
    ([11; 2], "ray-colour", vk::Format::R16G16B16A16_SFLOAT),
    ([27; 2], "ray-depth", vk::Format::R32_SFLOAT),
    ([24; 2], "stamp", vk::Format::R16_SFLOAT),
    ([22; 2], "near-hold", vk::Format::R32_UINT),
    ([8; 2], "gbuffer", vk::Format::R32G32B32A32_UINT),
    ([34; 2], "gbuffer-mirror", vk::Format::R32G32_UINT),
    ([36; 2], "mirror-search", vk::Format::R32_SFLOAT),
];

pub(super) struct Targets {
    layout: Layout,
    tile_stride: u32,
    images: Vec<([u32; 2], Image)>,
    buffers: Vec<(u32, Buffer)>,
    initialized: bool,
}

impl Targets {
    pub(super) fn new(gpu: &mut Gpu, width: u32, height: u32) -> Result<Self> {
        let layout = Layout::new(width, height, &gpu.props.limits)?;
        layout.check_budget(gpu.memory_available())?;
        Self::allocate(gpu, layout)
    }

    fn allocate(gpu: &mut Gpu, layout: Layout) -> Result<Self> {
        let mut targets = Self {
            layout,
            tile_stride: tile_stride(&gpu.props.limits),
            images: Vec::with_capacity(IMAGES.len()),
            buffers: Vec::with_capacity(layout.buffers().len()),
            initialized: false,
        };
        if let Err(err) = targets.allocate_all(gpu) {
            targets.destroy(gpu);
            return Err(err).with_context(|| {
                format!(
                    "allocating trace targets for {}x{} ({} bytes before alignment)",
                    layout.width,
                    layout.height,
                    layout.bytes()
                )
            });
        }
        Ok(targets)
    }

    fn allocate_all(&mut self, gpu: &mut Gpu) -> Result<()> {
        for (binding, name, bytes, usage) in self.layout.buffers() {
            let buffer = gpu.create_buffer(name, bytes, usage, MemoryLocation::GpuOnly)?;
            self.buffers.push((binding, buffer));
        }
        for (i, (bindings, _, _)) in IMAGES.iter().enumerate() {
            self.images
                .push((*bindings, self.layout.allocate_image(gpu, i)?));
        }
        Ok(())
    }

    /// Low-peak growth. The device is idle. Keep the externally visible
    /// views until every allocation succeeds. On failure the larger scratch
    /// resources still serve the old extent, but need fresh image layouts.
    fn extend(&mut self, gpu: &mut Gpu, next: Layout) -> Result<()> {
        for ((_, old), (_, name, bytes, usage)) in self.buffers.iter_mut().zip(next.buffers()) {
            if old.size < bytes {
                let buffer = gpu.create_buffer(name, bytes, usage, MemoryLocation::GpuOnly)?;
                gpu.destroy_buffer(std::mem::replace(old, buffer));
            }
        }
        for (i, (bindings, old)) in self.images.iter_mut().enumerate().skip(4) {
            let (w, h) = next.extent(bindings[0]);
            if old.width < w || old.height < h {
                let image = next.allocate_image(gpu, i)?;
                gpu.destroy_image(std::mem::replace(old, image));
            }
        }
        let mut visible = Vec::with_capacity(4);
        for i in 0..4 {
            match next.allocate_image(gpu, i) {
                Ok(image) => visible.push(image),
                Err(e) => {
                    for image in visible {
                        gpu.destroy_image(image);
                    }
                    return Err(e);
                }
            }
        }
        for ((_, old), image) in self.images.iter_mut().zip(visible) {
            gpu.destroy_image(std::mem::replace(old, image));
        }
        self.layout = next;
        Ok(())
    }

    pub(super) fn destroy(self, gpu: &mut Gpu) {
        for (_, image) in self.images {
            gpu.destroy_image(image);
        }
        for (_, buffer) in self.buffers {
            gpu.destroy_buffer(buffer);
        }
    }

    pub(super) fn tile_stride(&self) -> u32 {
        self.tile_stride
    }

    pub(super) fn mirror_rows(&self) -> u32 {
        if split_dispatch(self.tile_stride) {
            64
        } else {
            1
        }
    }

    pub(super) fn hole_rect(&self, mode: u32) -> [u32; 4] {
        let mut rect = self.layout.gbuf.rect(mode);
        rect[3] = self.layout.width.div_ceil(32) * self.layout.height.div_ceil(32) * 1024;
        rect
    }

    fn image(&self, parity: usize, binding: u32) -> &Image {
        &self
            .images
            .iter()
            .find(|(b, _)| b[parity] == binding)
            .unwrap()
            .1
    }

    pub(super) fn color(&self, parity: usize) -> &Image {
        self.image(parity, 0)
    }
    pub(super) fn depth(&self, parity: usize) -> &Image {
        self.image(parity, 5)
    }
    pub(super) fn hold(&self) -> &Image {
        self.image(0, 22)
    }

    pub(super) fn mirror_buffer(&self) -> &Buffer {
        &self.buffers.iter().find(|(b, _)| *b == 16).unwrap().1
    }

    pub(super) fn bind(&self, gpu: &Gpu, sets: [vk::DescriptorSet; 2], sampler: vk::Sampler) {
        for (parity, set) in sets.into_iter().enumerate() {
            let image = |img: &Image| {
                vk::DescriptorImageInfo::default()
                    .image_view(img.view)
                    .image_layout(vk::ImageLayout::GENERAL)
            };
            let images: Vec<_> = self
                .images
                .iter()
                .map(|(b, img)| (b[parity], [image(img)]))
                .collect();
            let mut buffers: Vec<_> = self
                .buffers
                .iter()
                .map(|(b, buf)| {
                    (
                        *b,
                        [vk::DescriptorBufferInfo::default()
                            .buffer(buf.raw)
                            .offset(if *b == 16 { self.layout.ray_offset } else { 0 })
                            .range(vk::WHOLE_SIZE)],
                    )
                })
                .collect();
            buffers.push((35, [vk::DescriptorBufferInfo::default()
                .buffer(self.mirror_buffer().raw)
                .range(self.layout.mirror_bytes)]));
            let history = [image(self.color(1 - parity)).sampler(sampler)];
            let write = |binding, ty| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(binding)
                    .descriptor_type(ty)
            };
            let mut writes = Vec::with_capacity(images.len() + buffers.len() + 1);
            for (b, info) in &images {
                writes.push(write(*b, vk::DescriptorType::STORAGE_IMAGE).image_info(info));
            }
            for (b, info) in &buffers {
                writes.push(write(*b, vk::DescriptorType::STORAGE_BUFFER).buffer_info(info));
            }
            writes.push(write(28, vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&history));
            unsafe { gpu.device.update_descriptor_sets(&writes, &[]) };
        }
    }

    /// Prepare newly allocated images and report whether they are fresh.
    /// The lighting cache and its request queue survive this operation.
    pub(super) fn initialize(&mut self, d: &ash::Device, cb: vk::CommandBuffer) -> bool {
        if self.initialized {
            return false;
        }
        let barriers: Vec<_> = self
            .images
            .iter()
            .map(|(_, img)| {
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                    .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                    .dst_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_WRITE
                            | vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::TRANSFER_WRITE,
                    )
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .image(img.raw)
                    .subresource_range(COLOR_SUBRANGE)
            })
            .collect();
        unsafe {
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().image_memory_barriers(&barriers),
            );
            let zero = vk::ClearColorValue { uint32: [0; 4] };
            for (_, img) in &self.images {
                d.cmd_clear_color_image(
                    cb,
                    img.raw,
                    vk::ImageLayout::GENERAL,
                    &zero,
                    &[COLOR_SUBRANGE],
                );
            }
        }
        self.initialized = true;
        true
    }
}

impl TraceRenderer {
    /// Lower bound on device-local storage for a frame, including the ray
    /// and mirror lists. Also validates per-axis and buffer limits.
    pub fn frame_storage(gpu: &Gpu, width: u32, height: u32) -> Result<u64> {
        Ok(Layout::new(width, height, &gpu.props.limits)?.bytes())
    }

    /// Match the active viewport to a nonzero physical framebuffer.
    ///
    /// Call after waiting for all submissions using this renderer to finish.
    /// Returns true when the underlying images changed. External references
    /// to their views need refreshing in that case. Frame sets, their layout,
    /// parity, the bound world, lighting and pipelines remain valid. On
    /// error the existing viewport and external views remain valid. A
    /// failed growth under memory pressure can reset temporal history.
    ///
    /// The active dimensions are `self.width` and `self.height`.
    /// The output image may have additional capacity. This does not resize
    /// caller-owned overlay, presentation or readback images. In particular,
    /// keep the active viewport within a headless wrapper's original size.
    pub fn resize(&mut self, gpu: &mut Gpu, width: u32, height: u32) -> Result<bool> {
        let current = self.targets.layout;
        let requested = Layout::new(width, height, &gpu.props.limits)?;
        let free = gpu.memory_available();
        if let Some(next) =
            free.and_then(|bytes| current.extension(requested, &gpu.props.limits, bytes))
        {
            let result = self.targets.extend(gpu, next);
            self.targets.initialized = false;
            self.targets.bind(gpu, self.dsets, self.history_sampler);
            self.discard_camera_history();
            result?;
            self.fit_viewport(width, height);
            return Ok(true);
        }
        let next = current.replacement(requested, &gpu.props.limits, free)?;
        if let Some(next) = next {
            let mut replacement = Targets::allocate(gpu, next);
            if replacement.is_err() && (next.width != width || next.height != height) {
                // Tiling or fragmentation may make the optional headroom
                // too expensive even when the exact size fits.
                replacement = Targets::allocate(gpu, requested);
            }
            match replacement {
                Ok(new) => {
                    debug_assert_eq!(new.tile_stride(), self.targets.tile_stride());
                    new.bind(gpu, self.dsets, self.history_sampler);
                    std::mem::replace(&mut self.targets, new).destroy(gpu);
                    self.width = width;
                    self.height = height;
                    self.projection_aspect = width as f32 / height as f32;
                    self.discard_camera_history();
                    return Ok(true);
                }
                Err(err) if current.fits(requested) => {
                    log::debug!("keeping larger trace targets during resize: {err:#}");
                }
                Err(err) => return Err(err),
            }
        }
        self.fit_viewport(width, height);
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
