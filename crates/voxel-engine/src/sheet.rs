//! Liquid lying on the ground in sheets, for the trace renderer: the
//! height of its surface over each cell of the tiles it lies on, in an
//! image the pass that lays it into the frame reads (`sheet.comp`).
//!
//! Whoever simulates the sheets hands a frame its tiles ([`SheetTile`]);
//! [`SheetRenderer::prepare`] keeps those nearest the eye, gives each a
//! place in the image, makes ready to send the cells of those that have
//! changed, and says what the shaders are to be told
//! (`TraceRenderer::set_sheets`).

use crate::gpu::{Buffer, Gpu};
use crate::types::SheetParams;
use anyhow::Result;
use ash::vk;
use gpu_allocator::MemoryLocation;
use std::sync::Arc;

/// Cells to a tile's edge.
pub const SHEET_TILE: u32 = 64;
/// Tiles shown at once: the image's places, across and down.
pub const SHEET_ACROSS: u32 = 8;
pub const SHEET_DOWN: u32 = 4;
pub const SHEET_SLOTS: usize = (SHEET_ACROSS * SHEET_DOWN) as usize;
const SLOT_BYTES: usize = (SHEET_TILE * SHEET_TILE * 8) as usize;
/// What the image holds where there is no sheet over a cell.
const NONE: f32 = -1e30;

/// A tile of a sheet, as it is to be drawn.
#[derive(Clone)]
pub struct SheetTile {
    /// Which tile (no two alike), and a number that changes when its
    /// cells do.
    pub key: [i64; 2],
    pub version: u64,
    /// Its low corner (metres: x, z) and a cell's edge.
    pub origin_m: [f64; 2],
    pub cell_m: f32,
    /// The lowest and the highest surface in it (metres up).
    pub span: [f32; 2],
    /// The surface over each cell, metres up, x within z; negative
    /// infinity where there is none.
    pub top: Arc<[f32]>,
}

pub struct SheetRenderer {
    image: vk::Image,
    staging: [Buffer; 2],
    slots: [Option<([i64; 2], u64)>; SHEET_SLOTS],
    sends: [Vec<usize>; 2],
}

impl SheetRenderer {
    /// `image`: the trace renderer's (`TraceRenderer::sheet_image`).
    pub fn new(gpu: &mut Gpu, image: vk::Image) -> Result<Self> {
        let stage = |gpu: &mut Gpu| {
            gpu.create_buffer(
                "sheet-staging",
                (SLOT_BYTES * SHEET_SLOTS) as u64,
                vk::BufferUsageFlags::TRANSFER_SRC,
                MemoryLocation::CpuToGpu,
            )
        };
        let staging = [stage(gpu)?, stage(gpu)?];
        // (The image is this one's to make ready - it is written here
        // before the renderer records anything of a frame, the first
        // frame's own making-ready included: in the layout it is kept in,
        // with no sheet anywhere in it.)
        gpu.one_shot(|d, cb| unsafe {
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            let b = [vk::ImageMemoryBarrier2::default()
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::GENERAL)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .dst_stage_mask(vk::PipelineStageFlags2::CLEAR)
                .image(image)
                .subresource_range(range)];
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&b));
            let none = vk::ClearColorValue { float32: [NONE, NONE, 0.0, 0.0] };
            d.cmd_clear_color_image(cb, image, vk::ImageLayout::GENERAL, &none, &[range]);
        })?;
        Ok(Self { image, staging, slots: [None; SHEET_SLOTS], sends: [Vec::new(), Vec::new()] })
    }

    /// What the frame of this `parity` is told of `tiles`, seen from `eye`
    /// (metres): those nearest it, as many as there are places for.
    /// `material`: what the liquid is (the scene's table).
    pub fn prepare(&mut self, parity: usize, eye: [f64; 3], tiles: &[SheetTile], material: u8) -> SheetParams {
        let parity = parity & 1;
        self.sends[parity].clear();
        let mut out = SheetParams::default();
        if tiles.is_empty() {
            self.slots = [None; SHEET_SLOTS];
            return out;
        }
        // the nearest: by how far the eye is from each tile's square
        let side = |t: &SheetTile| t.cell_m as f64 * SHEET_TILE as f64;
        let far = |t: &SheetTile| {
            let s = side(t);
            let dx = (t.origin_m[0] - eye[0]).max(eye[0] - t.origin_m[0] - s).max(0.0);
            let dz = (t.origin_m[1] - eye[2]).max(eye[2] - t.origin_m[1] - s).max(0.0);
            dx * dx + dz * dz
        };
        let mut order: Vec<usize> = (0..tiles.len()).collect();
        if tiles.len() > SHEET_SLOTS {
            order.sort_by(|&a, &b| far(&tiles[a]).total_cmp(&far(&tiles[b])));
            order.truncate(SHEET_SLOTS);
        }
        for s in &mut self.slots {
            if s.is_some_and(|(key, _)| !order.iter().any(|&i| tiles[i].key == key)) {
                *s = None;
            }
        }
        let mut n = 0;
        let mut shown: Vec<(usize, [i64; 2], usize)> = Vec::new();
        for &i in &order {
            let t = &tiles[i];
            if t.top.len() != (SHEET_TILE * SHEET_TILE) as usize || !(t.span[1] >= t.span[0]) {
                continue;
            }
            let slot = match self.slots.iter().position(|s| s.is_some_and(|(key, _)| key == t.key)) {
                Some(s) => s,
                None => match self.slots.iter().position(|s| s.is_none()) {
                    Some(s) => s,
                    None => continue,
                },
            };
            if self.slots[slot] != Some((t.key, t.version)) {
                let Some(to) = self.staging[parity].mapped_slice_mut() else { continue };
                let to = &mut to[slot * SLOT_BYTES..(slot + 1) * SLOT_BYTES];
                // (beside each cell's surface, the highest among it and the
                // cells about it: what the pass that draws it goes by to
                // tell whether a ray comes near the cell's voxels at all.
                // At the tile's edge the cells beyond are another tile's:
                // half a metre is allowed for them.)
                let n = SHEET_TILE as i64;
                for c in 0..(n * n) as usize {
                    let h = t.top[c];
                    let (x, z) = (c as i64 % n, c as i64 / n);
                    let mut most = h;
                    for dz in -1..=1i64 {
                        for dx in -1..=1i64 {
                            let (ax, az) = (x + dx, z + dz);
                            if ax >= 0 && az >= 0 && ax < n && az < n {
                                let v = t.top[(ax + n * az) as usize];
                                if v.is_finite() {
                                    most = most.max(v);
                                }
                            }
                        }
                    }
                    if x == 0 || z == 0 || x == n - 1 || z == n - 1 {
                        most += 0.5;
                    }
                    let v = if h.is_finite() { h } else { NONE };
                    to[c * 8..c * 8 + 4].copy_from_slice(&v.to_le_bytes());
                    to[c * 8 + 4..c * 8 + 8].copy_from_slice(&(if h.is_finite() { most } else { NONE }).to_le_bytes());
                }
                self.sends[parity].push(slot);
                self.slots[slot] = Some((t.key, t.version));
            }
            // (its box from the eye: the low corner at its lowest
            // surface, and how high its highest stands over that)
            out.lo[n] = [
                (t.origin_m[0] - eye[0]) as f32,
                (t.span[0] as f64 - eye[1]) as f32,
                (t.origin_m[1] - eye[2]) as f32,
                slot as f32,
            ];
            out.hi[n] = [(t.span[1] as f64 - eye[1]) as f32, 0.0, 0.0, 0.0];
            shown.push((n, t.key, slot));
            out.n = [0.0, t.cell_m, material as f32, 0.0];
            n += 1;
        }
        // (the places of the tiles beside each, for a look past its edge:
        // one more than the place, the -x side's times 64 with the +x
        // side's; and so for z. 0: not shown.)
        for &(i, key, _) in &shown {
            let place = |dx: i64, dz: i64| {
                shown.iter().find(|s| s.1 == [key[0] + dx, key[1] + dz]).map_or(0, |s| s.2 as u32 + 1)
            };
            out.hi[i][1] = (place(-1, 0) * 64 + place(1, 0)) as f32;
            out.hi[i][2] = (place(0, -1) * 64 + place(0, 1)) as f32;
        }
        out.n[0] = n as f32;
        out
    }

    /// Send the cells [`Self::prepare`] made ready. Before the frame's
    /// passes are recorded.
    pub fn record_sends(&self, d: &ash::Device, cb: vk::CommandBuffer, parity: usize) {
        let parity = parity & 1;
        if self.sends[parity].is_empty() {
            return;
        }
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
                image_offset: vk::Offset3D {
                    x: ((slot as u32 % SHEET_ACROSS) * SHEET_TILE) as i32,
                    y: ((slot as u32 / SHEET_ACROSS) * SHEET_TILE) as i32,
                    z: 0,
                },
                image_extent: vk::Extent3D { width: SHEET_TILE, height: SHEET_TILE, depth: 1 },
            })
            .collect();
        unsafe {
            // (the image is kept in GENERAL, as the renderer's others are)
            let wait = |src, dst, sa, da| {
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(src)
                    .src_access_mask(sa)
                    .dst_stage_mask(dst)
                    .dst_access_mask(da);
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)));
            };
            wait(
                vk::PipelineStageFlags2::ALL_COMMANDS,
                vk::PipelineStageFlags2::COPY,
                vk::AccessFlags2::SHADER_STORAGE_READ,
                vk::AccessFlags2::TRANSFER_WRITE,
            );
            d.cmd_copy_buffer_to_image(cb, self.staging[parity].raw, self.image, vk::ImageLayout::GENERAL, &copies);
            wait(
                vk::PipelineStageFlags2::COPY,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::AccessFlags2::SHADER_STORAGE_READ,
            );
        }
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        let [a, b] = self.staging;
        gpu.destroy_buffer(a);
        gpu.destroy_buffer(b);
    }
}
