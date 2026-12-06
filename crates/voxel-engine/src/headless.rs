//! Headless wrapper over TraceRenderer: dispatch → readback → PNG.

use crate::gpu::{Buffer, Gpu};
use crate::renderer::{TraceRenderer, COLOR_SUBRANGE};
use crate::types::TracePush;
use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;

pub struct HeadlessRenderer {
    pub inner: TraceRenderer,
    readback: Buffer,
}

impl HeadlessRenderer {
    pub fn new(
        gpu: &mut Gpu,
        width: u32,
        height: u32,
        trace_spv: &[u8],
        beam_spv: &[u8],
    ) -> Result<Self> {
        let inner = TraceRenderer::new(
            gpu,
            width,
            height,
            trace_spv,
            beam_spv,
            crate::shaders::RESOLVE,
        )?;
        let readback = gpu.create_buffer(
            "hl-readback",
            (width as u64) * (height as u64) * 4,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?;
        Ok(Self { inner, readback })
    }

    pub fn bind_world(&mut self, gpu: &Gpu, nodes: &Buffer, bricks: &Buffer, normals: &Buffer) {
        self.inner.bind_world(gpu, nodes, bricks, normals);
    }

    pub fn set_materials(
        &mut self,
        gpu: &mut Gpu,
        reg: &crate::material::MaterialRegistry,
    ) -> Result<()> {
        self.inner.set_materials(gpu, reg)
    }

    pub fn beam_grid(&self) -> (u32, u32) {
        self.inner.beam_grid
    }

    /// Returns (rgba8 pixels, total gpu ms, beam gpu ms).
    pub fn render(&mut self, gpu: &Gpu, push: &TracePush) -> Result<(Vec<u8>, f64, f64)> {
        let (w, h) = (self.inner.width, self.inner.height);
        let inner = &self.inner;
        let readback = self.readback.raw;
        gpu.one_shot(|d, cb| unsafe {
            inner.record(d, cb, push, true);
            let to_src = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .image(inner.target.raw)
                .subresource_range(COLOR_SUBRANGE);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(std::slice::from_ref(&to_src)),
            );
            d.cmd_copy_image_to_buffer(
                cb,
                inner.target.raw,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                readback,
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
        })?;

        let (total_ms, beam_ms) = self.inner.read_timestamps(gpu)?;
        let pixels = self
            .readback
            .mapped_slice()
            .context("readback not mapped")?[..(w as usize * h as usize * 4)]
            .to_vec();
        Ok((pixels, total_ms, beam_ms))
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        self.inner.destroy(gpu);
        gpu.destroy_buffer(self.readback);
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
