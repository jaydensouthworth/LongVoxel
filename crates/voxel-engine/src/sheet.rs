//! Liquid lying on the ground in sheets, for the trace renderer: over each
//! cell of the tiles it lies on, where its surface stands and how deep it
//! is, in an image the pass that lays it into the frame reads
//! (`sheet.comp`, by way of `sheet.glsl`).
//!
//! Whoever simulates the sheets hands a frame its tiles ([`SheetTile`]) -
//! a lake's worth of them, if a lake is what is moving.
//! [`SheetRenderer::prepare`] gives each tile within reach of the eye a
//! place in the image, makes ready to send the cells of those that have
//! changed (so many a frame; a tile is not shown before its cells have
//! gone), and keeps a map of the ground about the eye - which tile lies
//! where, in which place, between what heights - by which the sheet over
//! any point is found in one read.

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
/// What the image holds of a cell with no surface over it.
const NONE: u16 = u16::MAX;
/// Heights in the image are counted in these (metres), a tile's surfaces
/// from its lowest: sixteen bits of four millimetres are 256 m, and a
/// sixteenth of a voxel.
const UNIT: f32 = 1.0 / 256.0;
/// A cell's bits in the image (`sheet.glsl` has the same).
const HELD: u16 = 1;
const FILM: u16 = 2;
const BANK: u16 = 4;
const FILMS: u16 = 8;
const QUIET: u16 = 16;
/// Liquid thinner than this (metres: three quarters of a voxel) has no
/// side for a ray to go in by and out of again that would show - nor has
/// a film, whatever its depth: no surface is drawn of one.
const SHALLOW: f32 = 0.75 * crate::VOXEL_SIZE_M;
/// ... and a surface that falls further than this from one cell to the
/// next has one (metres: `sheet.comp`'s STEP_MOST).
const STEP: f32 = 2.5 * crate::VOXEL_SIZE_M;
/// How far about a cell (cells) there is no surface to draw, for it to be
/// [`QUIET`]: `sheet.glsl` has the same.
const QUIET_REACH: usize = 4;
/// A tile's bits in the map.
const LEVEL: u32 = 1;
const RUNS: u32 = 2;
const TAKEN: u32 = 4;

/// A tile of a sheet, as it is to be drawn: what whoever simulates the
/// liquid hands over (`voxel_sim::sheet::SheetShot` is this, field for
/// field).
///
/// A cell is one of five things:
/// - liquid of the sheet's own lies on it, deep enough to be drawn as a
///   surface: `top` is that surface, `deep` how deep it lies;
/// - a **film** lies on it, too thin to draw as a surface (`film`): `top`
///   and `deep` as before - the ground there is drawn wet. Which cells
///   are films is whoever simulates the sheet's to say, and the pass
///   draws by it: no surface over a film, one over everything else that
///   has a `top` - with the line between a film and its neighbour that
///   is none laid where the liquid is about a voxel deep, their depths
///   weighed, and not along the cells' edge (`sheet.glsl`, `sheetAt`);
/// - the world's own body stands over it, still in the tree (`held`):
///   `top` is that body's level and `deep` its depth, so that a sheet
///   beside it comes down to it and not to a wall;
/// - it is a dry **bank** beside liquid, its ground at about that
///   liquid's level or over it: `top` is the level beside it and `deep` 0
///   - the surface runs on into the bank at its level, and what is drawn
///   of it there is what of the bank's own voxels lies under it: the
///   shore is cut by the ground, as a lake's is, and not in squares;
/// - nothing: `top` negative infinity, `deep` 0.
#[derive(Clone)]
pub struct SheetTile {
    /// Which tile: its low corner is this many tiles along x and z.
    pub key: [i64; 2],
    /// Rises only when what would be drawn of the tile has changed.
    pub version: u64,
    /// A cell's edge (metres): a tile is [`SHEET_TILE`] of them a side.
    pub cell_m: f32,
    /// The lowest and the highest surface in it (metres up).
    pub span: [f32; 2],
    /// The surface over each cell, metres up, x within z (negative
    /// infinity: none). Over a cell whose liquid is the world's own body
    /// still in the tree: that body's level.
    pub top: Arc<[f32]>,
    /// How deep the liquid is under it, metres (0: none).
    pub deep: Arc<[f32]>,
    /// A bit a cell (row z, bit x): its liquid is the world's own, in the
    /// tree.
    pub held: Arc<[u64; 64]>,
    /// A bit a cell: only wet - too thin to draw as a surface.
    pub film: Arc<[u64; 64]>,
    /// Every cell has liquid and all round to one voxel's level: that
    /// level.
    pub level: Option<f32>,
    /// Its liquid changed within the last quarter second.
    pub runs: bool,
    /// (For a later stage: the tree's own liquid over this tile is no
    /// longer there. Always false for now.)
    pub taken: bool,
}

/// What a tile's heights in the image are counted from, and whether it is
/// a plane to the pass: one level all over, and no film in it (a level
/// tile is every cell under liquid that rounds to one voxel - which a
/// film on a meadow all but flat can be too, and over a film no surface
/// is drawn).
///
/// Of a tile that is not, a whole number of [`UNIT`]s at or under its
/// lowest surface: a cell that has not moved is then the same number in
/// the image whatever the lowest cell does. (Counted from the lowest
/// surface as it came, every cell of the tile was rounded afresh when
/// that one cell moved - up to two millimetres each way, enough to take
/// a column whose surface stood at the middle between two voxels a voxel
/// up or down with nothing near it having changed: what holding a cell's
/// surface until the liquid has moved clear of it is there to prevent.)
fn base(t: &SheetTile) -> (f32, bool) {
    match t.level {
        Some(level) if t.film.iter().all(|&row| row == 0) => (level, true),
        _ => ((t.span[0] / UNIT).floor() * UNIT, false),
    }
}

struct Slot {
    key: [i64; 2],
    /// The version of its cells that has been sent (`u64::MAX`: none yet).
    sent: u64,
    /// What the map says of it - of the cells as they were sent, not of
    /// the tile as it has since become: its lowest surface (what the
    /// image's heights are counted from; a level tile's level), its
    /// highest, its bits.
    said: [f32; 3],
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
            let none = vk::ClearColorValue { uint32: [NONE as u32, NONE as u32, 0, 0] };
            for (img, value) in [(image, none), (map, vk::ClearColorValue { float32: [0.0; 4] })] {
                let b = [vk::ImageMemoryBarrier2::default()
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                    .dst_stage_mask(vk::PipelineStageFlags2::CLEAR)
                    .image(img)
                    .subresource_range(range)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&b));
                d.cmd_clear_color_image(cb, img, vk::ImageLayout::GENERAL, &value, &[range]);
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
        let cells = (SHEET_TILE * SHEET_TILE) as usize;
        let mut order: Vec<usize> = (0..tiles.len())
            .filter(|&i| {
                let t = &tiles[i];
                in_map(t.key).is_some() && t.top.len() == cells && t.deep.len() == cells && t.span[1] >= t.span[0]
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
        let (mut any, mut near) = (false, false);
        for &i in &order {
            let t = &tiles[i];
            let slot = match self.by_key.get(&t.key) {
                Some(&s) => s,
                None => {
                    let Some(s) = free.pop() else { continue };
                    self.slots[s] = Some(Slot { key: t.key, sent: u64::MAX, said: [0.0; 3] });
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
                    // (What the map says of a tile is said of the cells
                    // that have gone, with them: said of the tile as it is
                    // now, a tile whose cells were still waiting their
                    // turn was read against a span that was not theirs.
                    // And one level all over is the tile's own to say - it
                    // was found here, every frame, by looking at all 4,096
                    // heights of every tile shown.)
                    let (lo, plane) = base(t);
                    let bits = plane as u32 * LEVEL | t.runs as u32 * RUNS | t.taken as u32 * TAKEN;
                    state.said = [lo, t.span[1], bits as f32];
                }
            }
            // (not shown until its cells have gone at least once: what is
            // in its place of the image until then is another tile's)
            if state.sent == u64::MAX {
                continue;
            }
            let (mx, mz) = in_map(t.key).unwrap();
            let at = (mx + SHEET_MAP as usize * mz) * 16;
            // (its place, one more; what its heights are counted from and
            // its highest surface; its bits)
            let word = [(slot + 1) as f32, state.said[0], state.said[1], state.said[2]];
            for (k, v) in word.iter().enumerate() {
                map[at + 4 * k..at + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
            }
            any = true;
            near |= far(t) <= 1;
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
                order.iter().take(6).map(|&i| (tiles[i].key, tiles[i].span, tiles[i].level, tiles[i].runs)).collect::<Vec<_>>()
            );
        }
        if any {
            // (2: there is one in the eye's tile or beside it - sheet.comp
            // walks a ray's first metres only then)
            // (diagnostic: LV_SHEET_NO_WALK - no ray is walked, to tell
            // what the walk costs and what it shows)
            let walk = near && std::env::var_os("LV_SHEET_NO_WALK").is_none();
            out.n = [if walk { 2.0 } else { 1.0 }, cell_m, material as f32, tile_m as f32];
            out.map = [
                (map_lo[0] as f64 * tile_m - eye[0]) as f32,
                (map_lo[1] as f64 * tile_m - eye[2]) as f32,
                eye[1] as f32,
                SHEET_MAP as f32,
            ];
        }
        out
    }

    /// A tile's cells as the image holds them, four numbers of sixteen
    /// bits a cell (`sheet.glsl` reads them):
    /// - its surface, in [`UNIT`]s over the tile's lowest ([`NONE`]: it
    ///   has none);
    /// - the highest surface among it and the cells about it, likewise:
    ///   no voxel of it stands higher (at the tile's edge the cells
    ///   beyond are another tile's: half a metre is allowed for them);
    /// - how deep the liquid is, in [`UNIT`]s - over a bank, where there
    ///   is none, as deep as the deepest beside it: by this the pass
    ///   tells water with a bank from a film too thin to draw, and a film
    ///   is thin at its edge as in its middle;
    /// - its bits: the tree holds it; a film (said of a bank too, if all
    ///   the liquid beside it is one: the bank of a film is no shore to
    ///   draw a surface up to); a bank; and two that say
    ///   where the pass need not walk a ray for liquid it went through
    ///   and out of again. A ray comes out of liquid by a side of it: where
    ///   liquid as deep as [`SHALLOW`] ends - the cell beside it has less,
    ///   or none - or falls more than a step to the next cell. There is
    ///   no such cell beside this one ([`FILMS`]: the middle of a pond as
    ///   much as a meadow of films), or within [`QUIET_REACH`] of it
    ///   ([`QUIET`], said of every cell, with a surface or without).
    ///   Neither is said where the cells it would be said of are another
    ///   tile's.
    fn cells(t: &SheetTile, to: &mut [u8]) {
        let n = SHEET_TILE as i64;
        // (what the map says its heights are counted from)
        let (lo, _) = base(t);
        let bit = |b: &[u64; 64], x: i64, z: i64| b[z as usize] >> x & 1 == 1;
        // Where liquid lies deep enough to have a side that would show, a
        // row of cells a word; of those, the cells where it has one - not
        // all eight about them have as much (what lies beyond the tile's
        // edge is taken to have none), or the next stands more than a step
        // lower; and where there is such a cell within one cell, and
        // within QUIET_REACH: the rows spread sideways, then gathered up
        // and down.
        let mut deep = [0u64; 64];
        for c in 0..(n * n) as usize {
            let (x, z) = (c as i64 % n, c as i64 / n);
            if t.top[c].is_finite() && !bit(&t.film, x, z) && (t.deep[c] >= SHALLOW || bit(&t.held, x, z)) {
                deep[z as usize] |= 1 << x;
            }
        }
        let mut sides = [0u64; 64];
        for z in 0..64usize {
            let all = |r: u64| r & r << 1 & r >> 1;
            let within = all(deep[z]) & if z > 0 { all(deep[z - 1]) } else { 0 } & if z < 63 { all(deep[z + 1]) } else { 0 };
            sides[z] = deep[z] & !within;
            let mut row = within;
            while row != 0 {
                let x = row.trailing_zeros() as usize;
                row &= row - 1;
                let c = x + 64 * z;
                if [c - 1, c + 1, c - 64, c + 64].into_iter().any(|a| t.top[c] - t.top[a] > STEP) {
                    sides[z] |= 1 << x;
                }
            }
        }
        let about = |reach: usize| -> [u64; 64] {
            let wide: Vec<u64> = sides.iter().map(|&r| (0..=reach).fold(0, |a, k| a | r << k | r >> k)).collect();
            std::array::from_fn(|z| (z.saturating_sub(reach)..=(z + reach).min(63)).fold(0, |a, k| a | wide[k]))
        };
        let (beside1, beside4) = (about(1), about(QUIET_REACH));
        for c in 0..(n * n) as usize {
            let h = t.top[c];
            let (x, z) = (c as i64 % n, c as i64 / n);
            let (held, mut film) = (bit(&t.held, x, z), bit(&t.film, x, z));
            let bank = h.is_finite() && !held && t.deep[c] <= 0.0;
            let (mut most, mut beside) = (h, 0f32);
            // (a bank: is there liquid beside it, and any that is no film?)
            let (mut wet, mut drawn) = (false, false);
            let from_edge = x.min(z).min(n - 1 - x).min(n - 1 - z);
            let films = from_edge >= 1 && !bit(&beside1, x, z);
            let quiet = from_edge >= QUIET_REACH as i64 && !bit(&beside4, x, z);
            for dz in -1..=1i64 {
                for dx in -1..=1i64 {
                    let (ax, az) = (x + dx, z + dz);
                    if ax >= 0 && az >= 0 && ax < n && az < n {
                        let a = (ax + n * az) as usize;
                        if t.top[a].is_finite() {
                            most = most.max(t.top[a]);
                            beside = beside.max(t.deep[a]);
                            if t.deep[a] > 0.0 {
                                wet = true;
                                drawn |= !bit(&t.film, ax, az);
                            }
                        }
                    }
                }
            }
            if from_edge == 0 {
                most += 0.5;
            }
            if bank {
                film = wet && !drawn;
            }
            let units = |m: f32| (m / UNIT + 0.5).clamp(0.0, NONE as f32 - 1.0) as u16;
            let word: [u16; 4] = if h.is_finite() {
                [
                    units(h - lo),
                    units(most - lo),
                    units(if bank { beside } else { t.deep[c] }),
                    held as u16 * HELD | film as u16 * FILM | bank as u16 * BANK | films as u16 * FILMS | quiet as u16 * QUIET,
                ]
            } else {
                [NONE, NONE, 0, quiet as u16 * QUIET]
            };
            for (k, v) in word.iter().enumerate() {
                to[c * 8 + 2 * k..c * 8 + 2 * k + 2].copy_from_slice(&v.to_le_bytes());
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(top: Vec<f32>, deep: Vec<f32>, held: [u64; 64], film: [u64; 64]) -> SheetTile {
        let (lo, hi) = top.iter().filter(|h| h.is_finite()).fold((f32::MAX, f32::MIN), |(a, b), &h| (a.min(h), b.max(h)));
        SheetTile {
            key: [0, 0],
            version: 1,
            cell_m: 1.0,
            span: [lo, hi],
            top: top.into(),
            deep: deep.into(),
            held: Arc::new(held),
            film: Arc::new(film),
            level: None,
            runs: false,
            taken: false,
        }
    }

    fn word(bytes: &[u8], x: usize, z: usize) -> [u16; 4] {
        let c = (x + 64 * z) * 8;
        [0, 1, 2, 3].map(|k| u16::from_le_bytes([bytes[c + 2 * k], bytes[c + 2 * k + 1]]))
    }

    #[test]
    fn a_tiles_cells_go_to_the_image_as_the_pass_reads_them() {
        // water a metre deep at 100 m over x < 10, a bank beside it at
        // x = 10 (the level, no liquid), a film at x = 20, the world's own
        // body at x = 30, and nothing elsewhere
        let (mut top, mut deep) = (vec![f32::NEG_INFINITY; 4096], vec![0.0f32; 4096]);
        let (mut held, mut film) = ([0u64; 64], [0u64; 64]);
        for z in 0..64 {
            for x in 0..10 {
                top[x + 64 * z] = 100.0;
                deep[x + 64 * z] = 1.0;
            }
            top[10 + 64 * z] = 100.0;
            top[20 + 64 * z] = 103.25;
            deep[20 + 64 * z] = 0.01;
            film[z] |= 1 << 20;
            top[30 + 64 * z] = 98.0;
            deep[30 + 64 * z] = 12.5;
            held[z] |= 1 << 30;
        }
        let t = tile(top, deep, held, film);
        let mut bytes = vec![0u8; SLOT_BYTES];
        SheetRenderer::cells(&t, &mut bytes);
        // (heights from the tile's lowest surface, 98 m, in 256ths of a metre)
        // (in the water's middle: no side of it in the cell or beside it -
        // but within four cells, where it ends at x = 9 and at the tile's
        // edge, beyond which nothing is known)
        assert_eq!(word(&bytes, 4, 7), [512, 512, 256, FILMS]);
        // (its last cell before the bank: a side)
        assert_eq!(word(&bytes, 9, 7), [512, 512, 256, 0]);
        // the bank: the level, and as deep as the water beside it
        assert_eq!(word(&bytes, 10, 7), [512, 512, 256, BANK]);
        assert_eq!(word(&bytes, 11, 7), [NONE, NONE, 0, 0]);
        // the film: no side of liquid in it or beside it, nor within four
        // cells (the water ends at x = 9, the lake is at 30)
        let f = word(&bytes, 20, 7);
        assert_eq!((f[0], f[2], f[3]), (1344, 3, FILM | FILMS | QUIET));
        assert_eq!(word(&bytes, 14, 7), [NONE, NONE, 0, QUIET]);
        assert_eq!(word(&bytes, 13, 7), [NONE, NONE, 0, 0]);
        assert_eq!(word(&bytes, 26, 7), [NONE, NONE, 0, 0]);
        // (... and not said within four cells of the tile's edge)
        assert_eq!(word(&bytes, 20, 3)[3], FILM | FILMS);
        let h = word(&bytes, 30, 7);
        assert_eq!((h[0], h[2], h[3]), (0, 3200, HELD));
        // (a tile's edge cells allow half a metre for what stands beyond)
        assert_eq!(word(&bytes, 0, 7)[1], 512 + 128);
    }

    #[test]
    fn the_bank_of_a_film_is_a_films() {
        // a film along x = 20 with a bank to each side of it, and water a
        // metre deep at x = 40 with one: the first banks say film (no
        // surface is drawn up to them), the last does not
        let (mut top, mut deep) = (vec![f32::NEG_INFINITY; 4096], vec![0.0f32; 4096]);
        let mut film = [0u64; 64];
        for z in 0..64 {
            for x in [19, 20, 21] {
                top[x + 64 * z] = 50.0 + z as f32 * 0.1;
            }
            deep[20 + 64 * z] = 0.02;
            film[z] |= 1 << 20;
            top[40 + 64 * z] = 60.0;
            deep[40 + 64 * z] = 1.0;
            top[41 + 64 * z] = 60.0;
        }
        let t = tile(top, deep, [0; 64], film);
        let mut bytes = vec![0u8; SLOT_BYTES];
        SheetRenderer::cells(&t, &mut bytes);
        assert_eq!(word(&bytes, 19, 30)[3] & (FILM | BANK), FILM | BANK);
        assert_eq!(word(&bytes, 21, 30)[3] & (FILM | BANK), FILM | BANK);
        assert_eq!(word(&bytes, 20, 30)[3] & (FILM | BANK), FILM);
        assert_eq!(word(&bytes, 41, 30)[3] & (FILM | BANK), BANK);
        // (and a film has no side for a ray to go in by: none of these
        // cells is one a ray is walked through)
        assert_eq!(word(&bytes, 20, 30)[3] & FILMS, FILMS);
    }

    #[test]
    fn a_cell_that_has_not_moved_is_the_same_number_whatever_the_lowest_does() {
        // two cells; the lower moves by a millimetre and a bit, the upper
        // stays where it is - in the middle between two of the image's
        // units over where the lower one first stood
        let cells = |low: f32| {
            let (mut top, mut deep) = (vec![f32::NEG_INFINITY; 4096], vec![0.0f32; 4096]);
            top[0] = low;
            deep[0] = 0.5;
            top[1] = 1200.0 + 7.5 * UNIT;
            deep[1] = 0.5;
            let t = tile(top, deep, [0; 64], [0; 64]);
            let mut bytes = vec![0u8; SLOT_BYTES];
            SheetRenderer::cells(&t, &mut bytes);
            (base(&t).0, word(&bytes, 1, 0)[0])
        };
        let (lo_a, a) = cells(1200.0 + 0.1 * UNIT);
        let (lo_b, b) = cells(1200.0 + 0.6 * UNIT);
        assert_eq!(lo_a + a as f32 * UNIT, lo_b + b as f32 * UNIT);
        // (a plane is one with no film in it)
        let mut t = tile(vec![100.0; 4096], vec![1.0; 4096], [0; 64], [0; 64]);
        t.level = Some(100.0);
        assert_eq!(base(&t), (100.0, true));
        let mut film = [0u64; 64];
        film[3] = 1 << 9;
        t.film = Arc::new(film);
        assert_eq!(base(&t), (100.0, false));
    }
}
