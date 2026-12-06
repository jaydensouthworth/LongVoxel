//! Shared trace renderer: beam pre-pass + full-res trace into a storage
//! image. Headless readback and the windowed viewer both wrap this.

use crate::gpu::{Buffer, Gpu, Image};
use crate::types::TracePush;
use anyhow::Result;
use ash::vk;
use gpu_allocator::MemoryLocation;

pub struct TraceRenderer {
    pub width: u32,
    pub height: u32,
    pub beam_grid: (u32, u32),
    pub target: Image,
    beam_buf: Buffer,
    dset_layout: vk::DescriptorSetLayout,
    dpool: vk::DescriptorPool,
    dset: vk::DescriptorSet,
    pipeline_layout: vk::PipelineLayout,
    trace_pipeline: vk::Pipeline,
    beam_pipeline: vk::Pipeline,
    query_pool: vk::QueryPool,
    trace_wg: (u32, u32),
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
    ) -> Result<Self> {
        unsafe {
            let target = gpu.create_storage_image(
                "trace-target",
                width,
                height,
                vk::Format::R8G8B8A8_UNORM,
                vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC,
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
                beam_buf,
                dset_layout,
                dpool,
                dset,
                pipeline_layout,
                trace_pipeline,
                beam_pipeline,
                query_pool,
                trace_wg,
            })
        }
    }

    /// Bind world buffers: nodes (1), materials (2), normals (4).
    pub fn bind_world(&mut self, gpu: &Gpu, nodes: &Buffer, bricks: &Buffer, normals: &Buffer) {
        unsafe {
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
                        .dst_set(self.dset)
                        .dst_binding(binding)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(info)
                })
                .collect();
            gpu.device.update_descriptor_sets(&writes, &[]);
        }
    }

    /// Record beam + trace dispatches. On return the target image is in
    /// GENERAL layout containing the frame (caller adds its own barriers to
    /// consume it). Timestamps: query 0 = start, 1 = after beam, 2 = end.
    pub fn record(&self, d: &ash::Device, cb: vk::CommandBuffer, push: &TracePush, timed: bool) {
        unsafe {
            let beam_enabled = push.misc2[1] > 0.5;
            if timed {
                d.cmd_reset_query_pool(cb, self.query_pool, 0, 4);
            }
            let to_general = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED) // fully overwritten
                .new_layout(vk::ImageLayout::GENERAL)
                .image(self.target.raw)
                .subresource_range(COLOR_SUBRANGE);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&to_general)),
            );
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[self.dset],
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
            if beam_enabled {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.beam_pipeline);
                d.cmd_dispatch(
                    cb,
                    self.beam_grid.0.div_ceil(8),
                    self.beam_grid.1.div_ceil(8),
                    1,
                );
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_STORAGE_READ);
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                );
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
            d.cmd_dispatch(
                cb,
                self.width.div_ceil(self.trace_wg.0),
                self.height.div_ceil(self.trace_wg.1),
                1,
            );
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

    /// (total_ms, beam_ms) of the most recent completed record().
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
            gpu.device
                .destroy_pipeline_layout(self.pipeline_layout, None);
            gpu.device.destroy_descriptor_pool(self.dpool, None);
            gpu.device
                .destroy_descriptor_set_layout(self.dset_layout, None);
        }
        gpu.destroy_image(self.target);
        gpu.destroy_buffer(self.beam_buf);
    }
}
