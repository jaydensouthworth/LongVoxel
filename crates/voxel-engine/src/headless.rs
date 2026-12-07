//! Headless wrapper over TraceRenderer: record → wait → readback → PNG.

use crate::gpu::{Buffer, Gpu};
use crate::renderer::{PassTimes, TraceRenderer};
use crate::types::FrameSetup;
use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;

pub struct HeadlessRenderer {
    pub inner: TraceRenderer,
    readback: Buffer,
}

impl HeadlessRenderer {
    pub fn new(gpu: &mut Gpu, width: u32, height: u32) -> Result<Self> {
        let inner = TraceRenderer::new(gpu, width, height)?;
        let readback = gpu.create_buffer(
            "hl-readback",
            (width as u64) * (height as u64) * 8,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?;
        Ok(Self { inner, readback })
    }

    /// Render one frame, wait for it, and return its per-pass GPU times.
    /// Frames accumulate exactly as in the viewer (temporal resolve,
    /// lighting cache), so a run of them converges to a still.
    pub fn render(&mut self, gpu: &Gpu, setup: &FrameSetup) -> Result<PassTimes> {
        let inner = &mut self.inner;
        let mut recorded: Result<usize> = Ok(0);
        gpu.one_shot(|d, cb| {
            recorded = inner.record(d, cb, setup, true);
        })?;
        let parity = recorded?;
        Ok(self.inner.read_times(gpu, parity, true)?.unwrap_or_default())
    }

    /// Like [`render`](Self::render), first applying streamed world
    /// updates so the frame sees them.
    pub fn render_streamed(
        &mut self,
        gpu: &Gpu,
        world: &mut crate::gpu_world::GpuWorld,
        packets: &[crate::stream::Packet],
        setup: &FrameSetup,
    ) -> Result<PassTimes> {
        let inner = &mut self.inner;
        if !packets.is_empty() {
            inner.note_world_changed();
        }
        let mut recorded: Result<usize> = Ok(0);
        gpu.one_shot(|d, cb| {
            recorded = world
                .record_packets(d, cb, 0, packets)
                .and_then(|()| inner.record(d, cb, setup, true));
        })?;
        let parity = recorded?;
        Ok(self.inner.read_times(gpu, parity, true)?.unwrap_or_default())
    }

    /// See [`Renderer::take_trace_stats`].
    pub fn take_trace_stats(&mut self) -> [u32; 128] {
        self.inner.take_trace_stats()
    }

    /// The last rendered frame as rgba8.
    pub fn read_pixels(&mut self, gpu: &Gpu) -> Result<Vec<u8>> {
        let (w, h) = (self.inner.width, self.inner.height);
        let src = self.inner.output().raw;
        let readback = self.readback.raw;
        gpu.one_shot(|d, cb| unsafe {
            d.cmd_copy_image_to_buffer(
                cb,
                src,
                vk::ImageLayout::GENERAL,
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
        let n = w as usize * h as usize;
        let raw = &self.readback.mapped_slice().context("readback not mapped")?[..n * 8];
        let halves: &[u16] = bytemuck::cast_slice(raw);
        let mut out = vec![0u8; n * 4];
        for (px, h4) in out.chunks_exact_mut(4).zip(halves.chunks_exact(4)) {
            for c in 0..3 {
                px[c] = (half_to_f32(h4[c]).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
            px[3] = 255;
        }
        Ok(out)
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        self.inner.destroy(gpu);
        gpu.destroy_buffer(self.readback);
    }
}

fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = ((h >> 10) & 0x1f) as i32;
    let m = (h & 0x3ff) as f32;
    let v = match e {
        0 => m * 2f32.powi(-24),
        31 => {
            if m == 0.0 {
                f32::INFINITY
            } else {
                0.0 // NaN: treat as black rather than poisoning the image
            }
        }
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    };
    sign * v
}

pub fn save_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    writer.write_image_data(rgba)?;
    Ok(())
}

/// Decode a PNG to (width, height, rgba8).
pub fn load_png(path: &std::path::Path) -> Result<(u32, u32, Vec<u8>)> {
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    let mut reader = dec.read_info()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf)?;
    anyhow::ensure!(
        info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
        "expected an rgba8 png"
    );
    buf.truncate(info.buffer_size());
    Ok((info.width, info.height, buf))
}
