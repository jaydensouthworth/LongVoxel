//! Offscreen compute-raytrace target: beam pre-pass + full-res dispatch →
//! readback → PNG, with GPU timing.

use crate::gpu::{Buffer, Gpu, Image};
use crate::types::TracePush;
use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;

pub struct HeadlessRenderer {
    pub width: u32,
    pub height: u32,
    pub beam_grid: (u32, u32),
    target: Image,
    readback: Buffer,
    beam_buf: Buffer,
    dset_layout: vk::DescriptorSetLayout,
    dpool: vk::DescriptorPool,
    dset: vk::DescriptorSet,
    pipeline_layout: vk::PipelineLayout,
    trace_pipeline: vk::Pipeline,
    beam_pipeline: vk::Pipeline,
    query_pool: vk::QueryPool,
    first_use: bool,
    trace_wg: (u32, u32),
}

/// Bindings: 0 = output image, 1 = node pool, 2 = material pool, 3 = beam t,
/// 4 = node normals.
impl HeadlessRenderer {
    pub fn new(
        gpu: &mut Gpu,
        width: u32,
        height: u32,
        trace_spv: &[u8],
        beam_spv: &[u8],
    ) -> Result<Self> {
        unsafe {
            let target = gpu.create_storage_image(
                "hl-target",
                width,
                height,
                vk::Format::R8G8B8A8_UNORM,
                vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
            )?;
            let readback = gpu.create_buffer(
                "hl-readback",
                (width as u64) * (height as u64) * 4,
                vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuToCpu,
            )?;
            let beam_grid = (width / 8 + 1, height / 8 + 1);
            let beam_buf = gpu.create_buffer(
                "beam-t",
                (beam_grid.0 as u64) * (beam_grid.1 as u64) * 4,
                vk::BufferUsageFlags::STORAGE_BUFFER,
                MemoryLocation::GpuOnly,
            )?;

            let bindings: Vec<vk::DescriptorSetLayoutBinding> = (0..5)
                .map(|i| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(i)
                        .descriptor_type(if i == 0 {
                            vk::DescriptorType::STORAGE_IMAGE
                        } else {
                            vk::DescriptorType::STORAGE_BUFFER
                        })
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                })
                .collect();
            let dset_layout = gpu.device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;

            let pool_sizes = [
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_IMAGE,
                    descriptor_count: 1,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_BUFFER,
                    descriptor_count: 4,
                },
            ];
            let dpool = gpu.device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&pool_sizes),
                None,
            )?;
            let layouts = [dset_layout];
            let dset = gpu.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(dpool)
                    .set_layouts(&layouts),
            )?[0];

            let img_info = [vk::DescriptorImageInfo::default()
                .image_view(target.view)
                .image_layout(vk::ImageLayout::GENERAL)];
            let beam_info = [vk::DescriptorBufferInfo::default()
                .buffer(beam_buf.raw)
                .range(vk::WHOLE_SIZE)];
            gpu.device.update_descriptor_sets(
                &[
                    vk::WriteDescriptorSet::default()
                        .dst_set(dset)
                        .dst_binding(0)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .image_info(&img_info),
                    vk::WriteDescriptorSet::default()
                        .dst_set(dset)
                        .dst_binding(3)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&beam_info),
                ],
                &[],
            );

            let push_range = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .size(std::mem::size_of::<TracePush>() as u32)];
            let pipeline_layout = gpu.device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts)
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
                readback,
                beam_buf,
                dset_layout,
                dpool,
                dset,
                pipeline_layout,
                trace_pipeline,
                beam_pipeline,
                query_pool,
                first_use: true,
                trace_wg,
            })
        }
    }

    /// Bind world buffers: nodes (1), materials (2), normals (4).
    pub fn bind_world(&mut self, gpu: &Gpu, nodes: &Buffer, bricks: &Buffer, normals: &Buffer) {
        unsafe {
            let node_info = [vk::DescriptorBufferInfo::default()
                .buffer(nodes.raw)
                .range(vk::WHOLE_SIZE)];
            let brick_info = [vk::DescriptorBufferInfo::default()
                .buffer(bricks.raw)
                .range(vk::WHOLE_SIZE)];
            let normal_info = [vk::DescriptorBufferInfo::default()
                .buffer(normals.raw)
                .range(vk::WHOLE_SIZE)];
            gpu.device.update_descriptor_sets(
                &[
                    vk::WriteDescriptorSet::default()
                        .dst_set(self.dset)
                        .dst_binding(1)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&node_info),
                    vk::WriteDescriptorSet::default()
                        .dst_set(self.dset)
                        .dst_binding(2)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&brick_info),
                    vk::WriteDescriptorSet::default()
                        .dst_set(self.dset)
                        .dst_binding(4)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&normal_info),
                ],
                &[],
            );
        }
    }

    /// Dispatch beam + trace, read back pixels.
    /// Returns (rgba8 pixels, total gpu ms, beam gpu ms).
    pub fn render(&mut self, gpu: &Gpu, push: &TracePush) -> Result<(Vec<u8>, f64, f64)> {
        let first = std::mem::take(&mut self.first_use);
        let (w, h) = (self.width, self.height);
        let beam_enabled = push.misc2[1] > 0.5;
        let (bw, bh) = self.beam_grid;
        let (target_img, readback_buf, beam_raw) =
            (self.target.raw, self.readback.raw, self.beam_buf.raw);
        let wg = self.trace_wg;
        let (trace_p, beam_p, layout, dset, qp) = (
            self.trace_pipeline,
            self.beam_pipeline,
            self.pipeline_layout,
            self.dset,
            self.query_pool,
        );
        let push_bytes = bytemuck::bytes_of(push).to_vec();

        let subrange = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };

        gpu.one_shot(|d, cb| unsafe {
            d.cmd_reset_query_pool(cb, qp, 0, 4);
            let barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                .old_layout(if first {
                    vk::ImageLayout::UNDEFINED
                } else {
                    vk::ImageLayout::GENERAL
                })
                .new_layout(vk::ImageLayout::GENERAL)
                .image(target_img)
                .subresource_range(subrange);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&barrier)),
            );

            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                layout,
                0,
                &[dset],
                &[],
            );
            d.cmd_push_constants(cb, layout, vk::ShaderStageFlags::COMPUTE, 0, &push_bytes);

            d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::TOP_OF_PIPE, qp, 0);
            if beam_enabled {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, beam_p);
                d.cmd_dispatch(cb, bw.div_ceil(8), bh.div_ceil(8), 1);
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ);
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default()
                        .memory_barriers(std::slice::from_ref(&mem)),
                );
                let _ = beam_raw;
            }
            d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::BOTTOM_OF_PIPE, qp, 1);

            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, trace_p);
            d.cmd_dispatch(cb, w.div_ceil(wg.0), h.div_ceil(wg.1), 1);
            d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::BOTTOM_OF_PIPE, qp, 2);

            let to_src = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .image(target_img)
                .subresource_range(subrange);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&to_src)),
            );
            d.cmd_copy_image_to_buffer(
                cb,
                target_img,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                readback_buf,
                &[vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D {
                        width: w,
                        height: h,
                        depth: 1,
                    },
                }],
            );
            let back = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .src_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .image(target_img)
                .subresource_range(subrange);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&back)),
            );
        })?;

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
        let beam_ms = stamps[1].wrapping_sub(stamps[0]) as f64 * period / 1.0e6;
        let total_ms = stamps[2].wrapping_sub(stamps[0]) as f64 * period / 1.0e6;

        let pixels = self
            .readback
            .mapped_slice()
            .context("readback not mapped")?[..(w as usize * h as usize * 4)]
            .to_vec();
        Ok((pixels, total_ms, beam_ms))
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_query_pool(self.query_pool, None);
            gpu.device.destroy_pipeline(self.trace_pipeline, None);
            gpu.device.destroy_pipeline(self.beam_pipeline, None);
            gpu.device.destroy_pipeline_layout(self.pipeline_layout, None);
            gpu.device.destroy_descriptor_pool(self.dpool, None);
            gpu.device
                .destroy_descriptor_set_layout(self.dset_layout, None);
        }
        gpu.destroy_image(self.target);
        gpu.destroy_buffer(self.readback);
        gpu.destroy_buffer(self.beam_buf);
    }
}

pub fn save_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(rgba)?;
    Ok(())
}
