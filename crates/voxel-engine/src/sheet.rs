//! Liquid lying on the ground in sheets, for the trace renderer: the
//! height of its surface over each cell of the tiles it lies on, in an
//! image the pass that lays it into the frame reads (`sheet.comp`).
//!
//! Whoever simulates the sheets hands a frame its tiles ([`SheetTile`]) -
//! a lake's worth of them, if a lake is what is moving.
//! [`SheetRenderer::prepare`] gives each tile within reach of the eye a
//! place in the image, makes ready to send the cells of those that have
//! changed (so many a frame; a tile is not shown before its cells have
//! gone), and keeps a map of the ground about the eye - which tile lies
//! where, in which place, between what heights - that a ray is walked
//! across to find the tiles it passes over.

use crate::gpu::{Buffer, Gpu};
use crate::types::SheetParams;
use anyhow::Result;
use ash::vk;
use gpu_allocator::MemoryLocation;
use std::collections::HashMap;
use std::sync::Arc;

/// Cells to a tile's edge.
pub const SHEET_TILE: u32 = 64;
/// Places for tiles in the image, across and down.
pub const SHEET_ACROSS: u32 = 32;
pub const SHEET_DOWN: u32 = 32;
pub const SHEET_SLOTS: usize = (SHEET_ACROSS * SHEET_DOWN) as usize;
/// Tiles to the map's edge: the ground about the eye that sheets are
/// drawn on (with tiles of 64 m, four kilometres each way).
pub const SHEET_MAP: u32 = 128;
/// Tiles whose cells are sent in one frame at the most.
const SENDS: usize = 48;
const SLOT_BYTES: usize = (SHEET_TILE * SHEET_TILE * 8) as usize;
const MAP_BYTES: usize = (SHEET_MAP * SHEET_MAP * 16) as usize;
/// What the image holds where there is no sheet over a cell.
const NONE: f32 = -1e30;

/// A tile of a sheet, as it is to be drawn.
#[derive(Clone)]
pub struct SheetTile {
    /// Which tile (its low corner is this many tiles along x and z), and
    /// a number that changes when its cells do.
    pub key: [i64; 2],
    pub version: u64,
    /// A cell's edge (metres): a tile is [`SHEET_TILE`] of them a side.
    pub cell_m: f32,
    /// The lowest and the highest surface in it (metres up).
    pub span: [f32; 2],
    /// The surface over each cell, metres up, x within z; negative
    /// infinity where there is none.
    pub top: Arc<[f32]>,
}

struct Slot {
    key: [i64; 2],
    /// The version of its cells that has been sent (`u64::MAX`: none yet).
    sent: u64,
}

pub struct SheetRenderer {
    image: vk::Image,
    map: vk::Image,
    /// Cells on their way to the image, and the map: a frame in flight each.
    staging: [Buffer; 2],
    map_staging: [Buffer; 2],
    slots: Vec<Option<Slot>>,
    by_key: HashMap<[i64; 2], usize>,
    /// What each frame in flight has to send: the places, in the order
    /// their cells lie in its staging buffer; and whether the map.
    sends: [Vec<usize>; 2],
    map_sends: [bool; 2],
    /// The map as last made, to tell when it has changed.
    last_map: Vec<u8>,
}

impl SheetRenderer {
    /// `image`, `map`: the trace renderer's (`TraceRenderer::sheet_images`).
    pub fn new(gpu: &mut Gpu, image: vk::Image, map: vk::Image) -> Result<Self> {
        let stage = |gpu: &mut Gpu, bytes: usize| {
            gpu.create_buffer("sheet-staging", bytes as u64, vk::BufferUsageFlags::TRANSFER_SRC, MemoryLocation::CpuToGpu)
        };
        let staging = [stage(gpu, SLOT_BYTES * SENDS)?, stage(gpu, SLOT_BYTES * SENDS)?];
        let map_staging = [stage(gpu, MAP_BYTES)?, stage(gpu, MAP_BYTES)?];
        // (The images are this one's to make ready - they are written here
        // before the renderer records anything of a frame, the first
        // frame's own making-ready included: in the layout they are kept
        // in, with no sheet anywhere.)
        gpu.one_shot(|d, cb| unsafe {
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            for (img, value) in [(image, [NONE, NONE, 0.0, 0.0]), (map, [0.0; 4])] {
                let b = [vk::ImageMemoryBarrier2::default()
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                    .dst_stage_mask(vk::PipelineStageFlags2::CLEAR)
                    .image(img)
                    .subresource_range(range)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&b));
                let none = vk::ClearColorValue { float32: value };
                d.cmd_clear_color_image(cb, img, vk::ImageLayout::GENERAL, &none, &[range]);
            }
        })?;
        Ok(Self {
            image,
            map,
            staging,
            map_staging,
            slots: (0..SHEET_SLOTS).map(|_| None).collect(),
            by_key: HashMap::new(),
            sends: [Vec::new(), Vec::new()],
            map_sends: [false; 2],
            last_map: Vec::new(),
        })
    }

    /// What the frame of this `parity` is told of `tiles`, seen from `eye`
    /// (metres). `material`: what the liquid is (the scene's table).
    pub fn prepare(&mut self, parity: usize, eye: [f64; 3], tiles: &[SheetTile], material: u8) -> SheetParams {
        let parity = parity & 1;
        self.sends[parity].clear();
        self.map_sends[parity] = false;
        let mut out = SheetParams::default();
        if tiles.is_empty() {
            if !self.by_key.is_empty() {
                self.by_key.clear();
                self.slots.iter_mut().for_each(|s| *s = None);
                self.last_map.clear();
            }
            return out;
        }
        let cell_m = tiles[0].cell_m;
        let tile_m = cell_m as f64 * SHEET_TILE as f64;
        // the map: SHEET_MAP tiles a side, the eye's tile in its middle
        let half = (SHEET_MAP / 2) as i64;
        let eye_tile = [(eye[0] / tile_m).floor() as i64, (eye[2] / tile_m).floor() as i64];
        let map_lo = [eye_tile[0] - half, eye_tile[1] - half];
        let in_map = |key: [i64; 2]| {
            let (x, z) = (key[0] - map_lo[0], key[1] - map_lo[1]);
            (x >= 0 && z >= 0 && x < SHEET_MAP as i64 && z < SHEET_MAP as i64).then_some((x as usize, z as usize))
        };
        // the tiles within it, nearest the eye first
        let far = |t: &SheetTile| (t.key[0] - eye_tile[0]).abs().max((t.key[1] - eye_tile[1]).abs());
        let mut order: Vec<usize> = (0..tiles.len())
            .filter(|&i| {
                let t = &tiles[i];
                in_map(t.key).is_some() && t.top.len() == (SHEET_TILE * SHEET_TILE) as usize && t.span[1] >= t.span[0]
            })
            .collect();
        order.sort_by_key(|&i| far(&tiles[i]));
        order.truncate(SHEET_SLOTS);
        // places: a tile keeps its own; one no longer shown gives its up
        let wanted: std::collections::HashSet<[i64; 2]> = order.iter().map(|&i| tiles[i].key).collect();
        for s in self.slots.iter_mut() {
            if s.as_ref().is_some_and(|s| !wanted.contains(&s.key)) {
                self.by_key.remove(&s.as_ref().unwrap().key);
                *s = None;
            }
        }
        let mut free: Vec<usize> = (0..SHEET_SLOTS).filter(|&i| self.slots[i].is_none()).rev().collect();
        let mut map = vec![0u8; MAP_BYTES];
        let mut any = false;
        for &i in &order {
            let t = &tiles[i];
            let slot = match self.by_key.get(&t.key) {
                Some(&s) => s,
                None => {
                    let Some(s) = free.pop() else { continue };
                    self.slots[s] = Some(Slot { key: t.key, sent: u64::MAX });
                    self.by_key.insert(t.key, s);
                    s
                }
            };
            let state = self.slots[slot].as_mut().unwrap();
            if state.sent != t.version && self.sends[parity].len() < SENDS {
                if let Some(to) = self.staging[parity].mapped_slice_mut() {
                    let at = self.sends[parity].len() * SLOT_BYTES;
                    Self::cells(t, &mut to[at..at + SLOT_BYTES]);
                    self.sends[parity].push(slot);
                    state.sent = t.version;
                }
            }
            // (not shown until its cells have gone at least once: what is
            // in its place of the image until then is another tile's)
            if state.sent == u64::MAX {
                continue;
            }
            let (mx, mz) = in_map(t.key).unwrap();
            let at = (mx + SHEET_MAP as usize * mz) * 16;
            // (its place, one more; its lowest and highest surface from
            // the eye; and whether it is one level surface all over - a
            // lake at rest - which a ray need not walk cell by cell)
            let flat = t.span[1] - t.span[0] < 0.5 * crate::VOXEL_SIZE_M && t.top.iter().all(|h| h.is_finite());
            let word = [(slot + 1) as f32, t.span[0], t.span[1], flat as u32 as f32];
            for (k, v) in word.iter().enumerate() {
                map[at + 4 * k..at + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
            }
            any = true;
        }
        if map != self.last_map {
            if let Some(to) = self.map_staging[parity].mapped_slice_mut() {
                to[..MAP_BYTES].copy_from_slice(&map);
                self.map_sends[parity] = true;
                self.last_map = map;
            }
        }
        if std::env::var_os("LV_SHEET_SAY").is_some() {
            let shown = self.last_map.chunks_exact(16).filter(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]) > 0.5).count();
            eprintln!(
                "sheets: {} tiles given, {} in the map's reach, {} shown, {} sent this frame; eye tile {:?}; spans {:?}",
                tiles.len(),
                order.len(),
                shown,
                self.sends[parity].len(),
                eye_tile,
                order.iter().take(6).map(|&i| (tiles[i].key, tiles[i].span)).collect::<Vec<_>>()
            );
        }
        if any {
            out.n = [1.0, cell_m, material as f32, tile_m as f32];
            out.map = [
                (map_lo[0] as f64 * tile_m - eye[0]) as f32,
                (map_lo[1] as f64 * tile_m - eye[2]) as f32,
                eye[1] as f32,
                SHEET_MAP as f32,
            ];
        }
        out
    }

    /// A tile's cells as the image holds them: beside each cell's surface,
    /// the highest among it and the cells about it - what the pass that
    /// draws it goes by to tell whether a ray comes near the cell's voxels
    /// at all. (At the tile's edge the cells beyond are another tile's:
    /// half a metre is allowed for them.)
    fn cells(t: &SheetTile, to: &mut [u8]) {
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
            let (v, m) = if h.is_finite() { (h, most) } else { (NONE, NONE) };
            to[c * 8..c * 8 + 4].copy_from_slice(&v.to_le_bytes());
            to[c * 8 + 4..c * 8 + 8].copy_from_slice(&m.to_le_bytes());
        }
    }

    /// Send what [`Self::prepare`] made ready. Before the frame's passes
    /// are recorded.
    pub fn record_sends(&self, d: &ash::Device, cb: vk::CommandBuffer, parity: usize) {
        let parity = parity & 1;
        if self.sends[parity].is_empty() && !self.map_sends[parity] {
            return;
        }
        let layers = vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        };
        let copies: Vec<vk::BufferImageCopy> = self.sends[parity]
            .iter()
            .enumerate()
            .map(|(i, &slot)| vk::BufferImageCopy {
                buffer_offset: (i * SLOT_BYTES) as u64,
                buffer_row_length: 0,
                buffer_image_height: 0,
                image_subresource: layers,
                image_offset: vk::Offset3D {
                    x: ((slot as u32 % SHEET_ACROSS) * SHEET_TILE) as i32,
                    y: ((slot as u32 / SHEET_ACROSS) * SHEET_TILE) as i32,
                    z: 0,
                },
                image_extent: vk::Extent3D { width: SHEET_TILE, height: SHEET_TILE, depth: 1 },
            })
            .collect();
        unsafe {
            // (the images are kept in GENERAL, as the renderer's others are)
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
            if !copies.is_empty() {
                d.cmd_copy_buffer_to_image(cb, self.staging[parity].raw, self.image, vk::ImageLayout::GENERAL, &copies);
            }
            if self.map_sends[parity] {
                let whole = [vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: layers,
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D { width: SHEET_MAP, height: SHEET_MAP, depth: 1 },
                }];
                d.cmd_copy_buffer_to_image(cb, self.map_staging[parity].raw, self.map, vk::ImageLayout::GENERAL, &whole);
            }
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
        let [c, e] = self.map_staging;
        for buf in [a, b, c, e] {
            gpu.destroy_buffer(buf);
        }
    }
}
