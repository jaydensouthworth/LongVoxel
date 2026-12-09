//! Gases drawn: puffs of smoke and dust as voxels - cubes that are there
//! or are not, as many as there is gas (see `gasAffine` in
//! `shaders/weather.glsl`, which lays them over what every ray shows).
//!
//! What a puff is - where its grid stands, how much is in each cell - is
//! the simulation's to say; this module knows nothing of that crate. An
//! application hands over each frame what there is to draw ([`GasPuff`]).
//! The cells of every puff are kept in one image of the trace renderer's,
//! side by side, and a puff's cells are sent again only when they have
//! changed; what the shaders are told of each puff goes with the frame's
//! parameters ([`GasParams`]).

use crate::gpu::{Buffer, Gpu};
use crate::types::GasParams;
use anyhow::Result;
use ash::vk;
use gpu_allocator::MemoryLocation;

/// Cells to a puff's grid (x, y, z), and how many puffs there may be.
pub const GAS_GRID: [u32; 3] = [48, 40, 48];
pub const GAS_SLOTS: usize = 8;

const SLOT_BYTES: usize = (GAS_GRID[0] * GAS_GRID[1] * GAS_GRID[2] * 4) as usize;

/// A puff of gas to draw.
#[derive(Clone)]
pub struct GasPuff {
    /// The same from frame to frame for the same puff.
    pub id: u32,
    /// Changes when its cells have.
    pub version: u64,
    /// The grid's low corner (world, metres) and a cell's edge.
    pub origin_m: [f64; 3],
    pub cell_m: f32,
    /// The cells to look at: from `lo` up to (not including) `hi`.
    pub lo: [u32; 3],
    pub hi: [u32; 3],
    pub colour: [f32; 3],
    /// How much a metre of it at density 1 hides (an exponent).
    pub thick: f32,
    /// The density a full byte stands for.
    pub full: f32,
    /// The box (world, metres) that a grid of finer cells shows: a ray is
    /// not walked through this one there.
    pub inner: Option<([f64; 3], [f64; 3])>,
    /// Four bytes a cell, `x + 48 (y + 40 z)`: the square root of its
    /// density over `full`, how much of the sun's light reaches it, 255 if
    /// it or a cell beside it holds enough to be seen, and one to spare.
    pub cells: std::sync::Arc<[u8]>,
}

/// The eye, for [`GasRenderer::prepare`].
#[derive(Clone, Copy, Debug)]
pub struct GasView {
    pub eye: [f64; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub forward: [f32; 3],
    /// tan(fovy / 2), and width over height.
    pub tan: f32,
    pub aspect: f32,
}

impl GasView {
    pub fn of(camera: &crate::types::Camera, aspect: f32) -> Self {
        let m = camera.basis();
        let p = camera.pos;
        Self {
            eye: [p.x as f64, p.y as f64, p.z as f64],
            right: m.x_axis.to_array(),
            up: m.y_axis.to_array(),
            forward: m.z_axis.to_array(),
            tan: (camera.fov_y * 0.5).tan(),
            aspect,
        }
    }
}

pub struct GasRenderer {
    /// The trace renderer's image of the puffs' cells.
    image: vk::Image,
    /// Cells on their way to it: a buffer a frame in flight.
    staging: [Buffer; 2],
    /// Which puff each grid of the image is, and as of which version.
    slots: [Option<(u32, u64)>; GAS_SLOTS],
    /// The grids each frame in flight has to send.
    sends: [Vec<usize>; 2],
}

impl GasRenderer {
    /// `image`: the trace renderer's (`TraceRenderer::gas_image`).
    pub fn new(gpu: &mut Gpu, image: vk::Image) -> Result<Self> {
        let stage = |gpu: &mut Gpu| {
            gpu.create_buffer(
                "gas-staging",
                (SLOT_BYTES * GAS_SLOTS) as u64,
                vk::BufferUsageFlags::TRANSFER_SRC,
                MemoryLocation::CpuToGpu,
            )
        };
        let staging = [stage(gpu)?, stage(gpu)?];
        Ok(Self { image, staging, slots: [None; GAS_SLOTS], sends: [Vec::new(), Vec::new()] })
    }

    /// What the frame of this `parity` is told of `puffs` (the first
    /// [`GAS_SLOTS`] of them), seen from `view` in a picture `height_px`
    /// high: to be given to the trace renderer (`set_gases`). The cells
    /// of those that have changed are made ready to send
    /// ([`Self::record_sends`]).
    pub fn prepare(&mut self, parity: usize, view: &GasView, puffs: &[GasPuff], height_px: f32) -> GasParams {
        let parity = parity & 1;
        self.sends[parity].clear();
        let mut out = GasParams::default();
        let puffs = &puffs[..puffs.len().min(GAS_SLOTS)];
        // a grid of the image for each: its own if it had one, else one
        // no puff of this frame has
        for s in &mut self.slots {
            if s.is_some_and(|(id, _)| !puffs.iter().any(|p| p.id == id)) {
                *s = None;
            }
        }
        let mut n = 0;
        for p in puffs {
            if p.cells.len() != SLOT_BYTES || (0..3).any(|a| p.lo[a] >= p.hi[a] || p.hi[a] > GAS_GRID[a]) {
                continue;
            }
            let slot = match self.slots.iter().position(|s| s.is_some_and(|(id, _)| id == p.id)) {
                Some(s) => s,
                None => match self.slots.iter().position(|s| s.is_none()) {
                    Some(s) => s,
                    None => continue,
                },
            };
            if self.slots[slot] != Some((p.id, p.version)) {
                let Some(to) = self.staging[parity].mapped_slice_mut() else { continue };
                to[slot * SLOT_BYTES..(slot + 1) * SLOT_BYTES].copy_from_slice(&p.cells);
                self.sends[parity].push(slot);
                self.slots[slot] = Some((p.id, p.version));
            }
            // where the cells to look at are, from the eye, and how far
            // off the nearest of them is
            let low = [0, 1, 2].map(|a| (p.origin_m[a] - view.eye[a]) as f32);
            let c0 = [0, 1, 2].map(|a| low[a] + p.lo[a] as f32 * p.cell_m);
            let c1 = [0, 1, 2].map(|a| low[a] + p.hi[a] as f32 * p.cell_m);
            let near_m = (0..3).map(|a| c0[a].max(-c1[a]).max(0.0).powi(2)).sum::<f32>().sqrt();
            // How fine its cubes are: the finest - a quarter of a metre
            // if its cells are a metre or four, a metre if they are
            // sixteen; then half as fine, and half again - that is still
            // some pixels across at the puff's nearest: as the world's
            // own detail is no finer than shows.
            let cell_px = p.cell_m * 0.5 / view.tan * height_px / near_m.max(0.05);
            let mut sub = (p.cell_m / 0.25).round().clamp(4.0, 16.0);
            while sub > 1.0 && (cell_px / sub < 5.0 || p.cell_m / sub < 0.99 * crate::VOXEL_SIZE_M) {
                sub *= 0.5;
            }
            out.lo[n] = [low[0], low[1], low[2], p.cell_m];
            out.colour[n] = [p.colour[0], p.colour[1], p.colour[2], p.thick];
            out.from[n] = [p.lo[0] as f32, p.lo[1] as f32, p.lo[2] as f32, slot as f32];
            out.upto[n] = [p.hi[0] as f32, p.hi[1] as f32, p.hi[2] as f32, p.full];
            // (where the grid's corner is in the world, in cubes: what
            // makes a cube there or not belongs to its place)
            let corner =
                [0, 1, 2].map(|a| ((p.origin_m[a] / p.cell_m as f64 * sub as f64).round() as i64).rem_euclid(65536) as f32);
            out.more[n] = [sub, corner[0], corner[1], corner[2]];
            if let Some((lo, hi)) = p.inner {
                let lo = [0, 1, 2].map(|a| (lo[a] - view.eye[a]) as f32);
                let hi = [0, 1, 2].map(|a| (hi[a] - view.eye[a]) as f32);
                out.inner_lo[n] = [lo[0], lo[1], lo[2], 1.0];
                out.inner_hi[n] = [hi[0], hi[1], hi[2], 0.0];
            }
            n += 1;
        }
        out.n[0] = n as f32;
        out
    }

    /// Send the cells [`Self::prepare`] made ready. Before the frame's
    /// passes are recorded, outside any render pass.
    pub fn record_sends(&self, d: &ash::Device, cb: vk::CommandBuffer, parity: usize) {
        let parity = parity & 1;
        if self.sends[parity].is_empty() {
            return;
        }
        let range = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        unsafe {
            let to = |old, new, sa, da, ss, ds| {
                let b = [vk::ImageMemoryBarrier2::default()
                    .old_layout(old)
                    .new_layout(new)
                    .src_access_mask(sa)
                    .dst_access_mask(da)
                    .src_stage_mask(ss)
                    .dst_stage_mask(ds)
                    .image(self.image)
                    .subresource_range(range)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&b));
            };
            to(
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::AccessFlags2::SHADER_READ,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                vk::PipelineStageFlags2::COPY,
            );
            let copies: Vec<vk::BufferImageCopy> = self.sends[parity]
                .iter()
                .map(|&slot| vk::BufferImageCopy {
                    buffer_offset: (slot * SLOT_BYTES) as u64,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: (slot as u32 * GAS_GRID[0]) as i32, y: 0, z: 0 },
                    image_extent: vk::Extent3D { width: GAS_GRID[0], height: GAS_GRID[1], depth: GAS_GRID[2] },
                })
                .collect();
            d.cmd_copy_buffer_to_image(
                cb,
                self.staging[parity].raw,
                self.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &copies,
            );
            to(
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::AccessFlags2::SHADER_READ,
                vk::PipelineStageFlags2::COPY,
                vk::PipelineStageFlags2::ALL_COMMANDS,
            );
        }
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        let [a, b] = self.staging;
        gpu.destroy_buffer(a);
        gpu.destroy_buffer(b);
    }
}
