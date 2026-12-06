//! Shared trace renderer: beam pre-pass + full-res trace into a storage
//! image, with optional checkerboard + temporal-reprojection resolve.
//! Headless readback and the windowed viewer both wrap this.
//!
//! Bindings: 0 color (rw), 1 nodes, 2 mats, 3 beam t, 4 node normals,
//! 5 t-out, 6 color history, 7 t history, 8 previous-camera data,
//! 9 material table.

use crate::gpu::{Buffer, Gpu, Image};
use crate::material::MaterialRegistry;
use crate::types::TracePush;
use anyhow::Result;
use ash::vk;
use gpu_allocator::MemoryLocation;

pub struct TraceRenderer {
    pub width: u32,
    pub height: u32,
    pub beam_grid: (u32, u32),
    pub target: Image,
    t_img: [Image; 2],
    color_prev: Image,
    beam_buf: Buffer,
    prevcam_buf: Buffer, // 2 x 64 B, one slot per parity
    materials_buf: Option<Buffer>,
    dset_layout: vk::DescriptorSetLayout,
    dpool: vk::DescriptorPool,
    dsets: [vk::DescriptorSet; 2], // indexed by frame parity
    pipeline_layout: vk::PipelineLayout,
    trace_pipeline: vk::Pipeline,
    beam_pipeline: vk::Pipeline,
    resolve_pipeline: vk::Pipeline,
    query_pool: vk::QueryPool,
    trace_wg: (u32, u32),
    aux_initialized: std::cell::Cell<bool>,
}

pub const COLOR_SUBRANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

impl TraceRenderer {
    pub fn new(
        gpu: &mut Gpu,
        width: u32,
        height: u32,
        trace_spv: &[u8],
        beam_spv: &[u8],
        resolve_spv: &[u8],
    ) -> Result<Self> {
        unsafe {
            let target = gpu.create_storage_image(
                "trace-target",
                width,
                height,
                vk::Format::R8G8B8A8_UNORM,
                vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
            )?;
            let color_prev = gpu.create_storage_image(
                "color-history",
                width,
                height,
                vk::Format::R8G8B8A8_UNORM,
                vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_DST,
            )?;
            let t_img = [
                gpu.create_storage_image(
                    "t-a",
                    width,
                    height,
                    vk::Format::R32_SFLOAT,
                    vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_DST,
                )?,
                gpu.create_storage_image(
                    "t-b",
                    width,
                    height,
                    vk::Format::R32_SFLOAT,
                    vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_DST,
                )?,
            ];
            let beam_grid = (width / 8 + 1, height / 8 + 1);
            let beam_buf = gpu.create_buffer(
                "beam-t",
                (beam_grid.0 as u64) * (beam_grid.1 as u64) * 4,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                MemoryLocation::GpuOnly,
            )?;
            let prevcam_buf = gpu.create_buffer(
                "prev-cam",
                128,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                MemoryLocation::CpuToGpu,
            )?;

            let img_bindings = [0u32, 5, 6, 7];
            let buf_bindings = [1u32, 2, 3, 4, 8, 9];
            let mut bindings: Vec<vk::DescriptorSetLayoutBinding> = Vec::new();
            for &b in &img_bindings {
                bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE),
                );
            }
            for &b in &buf_bindings {
                bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE),
                );
            }
            let dset_layout = gpu.device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let pool_sizes = [
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_IMAGE,
                    descriptor_count: 8,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_BUFFER,
                    descriptor_count: 24,
                },
            ];
            let dpool = gpu.device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(2)
                    .pool_sizes(&pool_sizes),
                None,
            )?;
            let layouts = [dset_layout, dset_layout];
            let sets = gpu.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(dpool)
                    .set_layouts(&layouts),
            )?;
            let dsets = [sets[0], sets[1]];

            // static bindings per parity: 5 = t[cur], 7 = t[prev]
            for (s, set) in dsets.iter().enumerate() {
                let img = |view: vk::ImageView| {
                    [vk::DescriptorImageInfo::default()
                        .image_view(view)
                        .image_layout(vk::ImageLayout::GENERAL)]
                };
                let t_cur = img(t_img[s].view);
                let t_prev = img(t_img[1 - s].view);
                let tgt = img(target.view);
                let hist = img(color_prev.view);
                let beam = [vk::DescriptorBufferInfo::default()
                    .buffer(beam_buf.raw)
                    .range(vk::WHOLE_SIZE)];
                let cam = [vk::DescriptorBufferInfo::default()
                    .buffer(prevcam_buf.raw)
                    .offset(s as u64 * 64)
                    .range(64)];
                fn w<'a>(
                    set: vk::DescriptorSet,
                    b: u32,
                    info: &'a [vk::DescriptorImageInfo; 1],
                ) -> vk::WriteDescriptorSet<'a> {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(b)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .image_info(info)
                }
                gpu.device.update_descriptor_sets(
                    &[
                        w(*set, 0, &tgt),
                        w(*set, 5, &t_cur),
                        w(*set, 6, &hist),
                        w(*set, 7, &t_prev),
                        vk::WriteDescriptorSet::default()
                            .dst_set(*set)
                            .dst_binding(3)
                            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                            .buffer_info(&beam),
                        vk::WriteDescriptorSet::default()
                            .dst_set(*set)
                            .dst_binding(8)
                            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                            .buffer_info(&cam),
                    ],
                    &[],
                );
            }

            let push_range = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .size(std::mem::size_of::<TracePush>() as u32)];
            let pipeline_layout = gpu.device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts[..1])
                    .push_constant_ranges(&push_range),
                None,
            )?;

            let make_pipeline = |gpu: &Gpu, spv: &[u8], wg: (u32, u32)| -> Result<vk::Pipeline> {
                let module = gpu.create_shader_module(spv)?;
                let entry = std::ffi::CStr::from_bytes_with_nul(b"main\0")?;
                let spec_data: [u32; 2] = [wg.0, wg.1];
                let spec_entries = [
                    vk::SpecializationMapEntry::default()
                        .constant_id(0)
                        .offset(0)
                        .size(4),
                    vk::SpecializationMapEntry::default()
                        .constant_id(1)
                        .offset(4)
                        .size(4),
                ];
                let spec_info = vk::SpecializationInfo::default()
                    .map_entries(&spec_entries)
                    .data(bytemuck::cast_slice(&spec_data));
                let stage = vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::COMPUTE)
                    .module(module)
                    .name(entry)
                    .specialization_info(&spec_info);
                let p = gpu
                    .device
                    .create_compute_pipelines(
                        vk::PipelineCache::null(),
                        &[vk::ComputePipelineCreateInfo::default()
                            .stage(stage)
                            .layout(pipeline_layout)],
                        None,
                    )
                    .map_err(|(_, e)| e)?[0];
                gpu.device.destroy_shader_module(module, None);
                Ok(p)
            };
            let trace_wg = std::env::var("LONGVOXEL_WG")
                .ok()
                .and_then(|v| {
                    let (a, b) = v.split_once('x')?;
                    Some((a.parse().ok()?, b.parse().ok()?))
                })
                .unwrap_or((16, 8));
            let trace_pipeline = make_pipeline(gpu, trace_spv, trace_wg)?;
            let beam_pipeline = make_pipeline(gpu, beam_spv, (8, 8))?;
            let resolve_pipeline = make_pipeline(gpu, resolve_spv, (16, 8))?;

            let query_pool = gpu.device.create_query_pool(
                &vk::QueryPoolCreateInfo::default()
                    .query_type(vk::QueryType::TIMESTAMP)
                    .query_count(4),
                None,
            )?;

            Ok(Self {
                width,
                height,
                beam_grid,
                target,
                t_img,
                color_prev,
                beam_buf,
                prevcam_buf,
                materials_buf: None,
                dset_layout,
                dpool,
                dsets,
                pipeline_layout,
                trace_pipeline,
                beam_pipeline,
                resolve_pipeline,
                query_pool,
                trace_wg,
                aux_initialized: std::cell::Cell::new(false),
            })
        }
    }

    /// Bind world buffers: nodes (1), materials (2), normals (4).
    pub fn bind_world(&mut self, gpu: &Gpu, nodes: &Buffer, bricks: &Buffer, normals: &Buffer) {
        unsafe {
            for set in self.dsets {
                let infos: Vec<[vk::DescriptorBufferInfo; 1]> = [nodes, bricks, normals]
                    .iter()
                    .map(|b| {
                        [vk::DescriptorBufferInfo::default()
                            .buffer(b.raw)
                            .range(vk::WHOLE_SIZE)]
                    })
                    .collect();
                let writes: Vec<vk::WriteDescriptorSet> = [1u32, 2, 4]
                    .iter()
                    .zip(infos.iter())
                    .map(|(&binding, info)| {
                        vk::WriteDescriptorSet::default()
                            .dst_set(set)
                            .dst_binding(binding)
                            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                            .buffer_info(info)
                    })
                    .collect();
                gpu.device.update_descriptor_sets(&writes, &[]);
            }
        }
    }

    /// Upload the material table (binding 9). Call before the first frame
    /// and again whenever content re-registers materials.
    pub fn set_materials(&mut self, gpu: &mut Gpu, reg: &MaterialRegistry) -> Result<()> {
        let bytes = reg.gpu_bytes();
        let buf = gpu.create_buffer(
            "materials-table",
            bytes.len() as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuOnly,
        )?;
        gpu.upload_to_buffer(&buf, 0, bytes)?;
        unsafe {
            for set in self.dsets {
                let info = [vk::DescriptorBufferInfo::default()
                    .buffer(buf.raw)
                    .range(vk::WHOLE_SIZE)];
                gpu.device.update_descriptor_sets(
                    &[vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(9)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&info)],
                    &[],
                );
            }
        }
        if let Some(old) = self.materials_buf.replace(buf) {
            gpu.destroy_buffer(old);
        }
        Ok(())
    }

    /// Store the previous frame's camera for this frame's resolve pass.
    /// Call before submitting; `parity` must match the frame's parity and
    /// alternates, so the slot written here is not in flight.
    pub fn set_prev_camera(&mut self, parity: u32, push: &TracePush) {
        let mut data = [0f32; 16];
        data[0..4].copy_from_slice(&push.pos);
        data[4..8].copy_from_slice(&push.right);
        data[8..12].copy_from_slice(&push.up);
        data[12..16].copy_from_slice(&push.forward);
        let off = (parity & 1) as usize * 64;
        if let Some(mem) = self.prevcam_buf.mapped_slice_mut() {
            mem[off..off + 64].copy_from_slice(bytemuck::cast_slice(&data));
        }
    }

    /// Record beam + trace (+ checkerboard resolve when push.misc2.w > 0.5).
    /// On return the target image is in GENERAL layout containing the frame.
    /// Timestamps (if `timed`): query 0 = start, 1 = after beam, 2 = end.
    pub fn record(&self, d: &ash::Device, cb: vk::CommandBuffer, push: &TracePush, timed: bool) {
        unsafe {
            let beam_enabled = push.misc2[1] > 0.5;
            let checker = push.misc2[3] > 0.5;
            let parity = (push.misc2[2] as u32) & 1;
            if timed {
                d.cmd_reset_query_pool(cb, self.query_pool, 0, 4);
            }

            // target is fully overwritten each frame; history images keep
            // their contents (GENERAL after first use)
            let mut barriers = vec![vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::GENERAL)
                .image(self.target.raw)
                .subresource_range(COLOR_SUBRANGE)];
            if !self.aux_initialized.get() {
                for img in [&self.t_img[0], &self.t_img[1], &self.color_prev] {
                    barriers.push(
                        vk::ImageMemoryBarrier2::default()
                            .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                            .dst_access_mask(
                                vk::AccessFlags2::SHADER_STORAGE_WRITE
                                    | vk::AccessFlags2::SHADER_STORAGE_READ,
                            )
                            .old_layout(vk::ImageLayout::UNDEFINED)
                            .new_layout(vk::ImageLayout::GENERAL)
                            .image(img.raw)
                            .subresource_range(COLOR_SUBRANGE),
                    );
                }
                self.aux_initialized.set(true);
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
                // zero history so the first temporal frames can't overshoot
                let zero = vk::ClearColorValue { float32: [0.0; 4] };
                for img in [&self.t_img[0], &self.t_img[1], &self.color_prev] {
                    d.cmd_clear_color_image(
                        cb,
                        img.raw,
                        vk::ImageLayout::GENERAL,
                        &zero,
                        &[COLOR_SUBRANGE],
                    );
                }
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::CLEAR)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    );
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default()
                        .memory_barriers(std::slice::from_ref(&mem)),
                );
            } else {
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
            }
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[self.dsets[parity as usize]],
                &[],
            );
            d.cmd_push_constants(
                cb,
                self.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                bytemuck::bytes_of(push),
            );
            if timed {
                d.cmd_write_timestamp2(
                    cb,
                    vk::PipelineStageFlags2::TOP_OF_PIPE,
                    self.query_pool,
                    0,
                );
            }
            let compute_to_compute = |d: &ash::Device, cb: vk::CommandBuffer| {
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    );
                unsafe {
                    d.cmd_pipeline_barrier2(
                        cb,
                        &vk::DependencyInfo::default()
                            .memory_barriers(std::slice::from_ref(&mem)),
                    );
                }
            };
            if beam_enabled {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.beam_pipeline);
                d.cmd_dispatch(
                    cb,
                    self.beam_grid.0.div_ceil(8),
                    self.beam_grid.1.div_ceil(8),
                    1,
                );
                compute_to_compute(d, cb);
            }
            if timed {
                d.cmd_write_timestamp2(
                    cb,
                    vk::PipelineStageFlags2::BOTTOM_OF_PIPE,
                    self.query_pool,
                    1,
                );
            }
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.trace_pipeline);
            let trace_w = if checker {
                self.width.div_ceil(2)
            } else {
                self.width
            };
            d.cmd_dispatch(
                cb,
                trace_w.div_ceil(self.trace_wg.0),
                self.height.div_ceil(self.trace_wg.1),
                1,
            );
            if checker {
                compute_to_compute(d, cb);
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.resolve_pipeline);
                d.cmd_dispatch(
                    cb,
                    self.width.div_ceil(16),
                    self.height.div_ceil(8),
                    1,
                );
            }
            if timed {
                d.cmd_write_timestamp2(
                    cb,
                    vk::PipelineStageFlags2::BOTTOM_OF_PIPE,
                    self.query_pool,
                    2,
                );
            }
        }
    }

    /// Record a copy of the finished frame into the history image. Call
    /// after the frame's last read of `target` while it is in
    /// TRANSFER_SRC_OPTIMAL (the viewer calls this right after its blit).
    pub fn record_history_copy(&self, d: &ash::Device, cb: vk::CommandBuffer) {
        unsafe {
            let pre = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ)
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .image(self.color_prev.raw)
                .subresource_range(COLOR_SUBRANGE);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&pre)),
            );
            d.cmd_copy_image(
                cb,
                self.target.raw,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                self.color_prev.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[vk::ImageCopy {
                    src_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    src_offset: vk::Offset3D::default(),
                    dst_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    dst_offset: vk::Offset3D::default(),
                    extent: vk::Extent3D {
                        width: self.width,
                        height: self.height,
                        depth: 1,
                    },
                }],
            );
            let post = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ)
                .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .image(self.color_prev.raw)
                .subresource_range(COLOR_SUBRANGE);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&post)),
            );
        }
    }

    /// (total_ms, beam_ms) of the most recent completed timed record().
    pub fn read_timestamps(&self, gpu: &Gpu) -> Result<(f64, f64)> {
        let mut stamps = [0u64; 3];
        unsafe {
            gpu.device.get_query_pool_results(
                self.query_pool,
                0,
                &mut stamps,
                vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
            )?;
        }
        let period = gpu.timestamp_period_ns();
        Ok((
            stamps[2].wrapping_sub(stamps[0]) as f64 * period / 1e6,
            stamps[1].wrapping_sub(stamps[0]) as f64 * period / 1e6,
        ))
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_query_pool(self.query_pool, None);
            gpu.device.destroy_pipeline(self.trace_pipeline, None);
            gpu.device.destroy_pipeline(self.beam_pipeline, None);
            gpu.device.destroy_pipeline(self.resolve_pipeline, None);
            gpu.device
                .destroy_pipeline_layout(self.pipeline_layout, None);
            gpu.device.destroy_descriptor_pool(self.dpool, None);
            gpu.device
                .destroy_descriptor_set_layout(self.dset_layout, None);
        }
        gpu.destroy_image(self.target);
        let [a, b] = self.t_img;
        gpu.destroy_image(a);
        gpu.destroy_image(b);
        gpu.destroy_image(self.color_prev);
        gpu.destroy_buffer(self.beam_buf);
        gpu.destroy_buffer(self.prevcam_buf);
        if let Some(b) = self.materials_buf {
            gpu.destroy_buffer(b);
        }
    }
}
