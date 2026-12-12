//! Native resolution panels. Rasterize only an invalidated dock. A frame
//! slot owns its mapped buffer until the window's fence has signalled.
use super::super::encode;
use super::{Action, Rect};
use ab_glyph::FontArc;
use anyhow::{Context, Result};
use ash::vk;
use glam::{IVec2, Vec2};
use voxel_engine::{
    gpu::{Buffer, Gpu},
    overlay::{Canvas, Clip, OverlayFont},
};

pub type Color = [u8; 3];
pub const BASE: Color = [10, 13, 18];
pub const RAIL: Color = [15, 18, 25];
pub const BAR: Color = [21, 26, 35];
pub const EDGE: Color = [43, 51, 64];
pub const DIM: Color = [112, 128, 149];
pub const MUTED: Color = [155, 172, 194];
pub const TEXT: Color = [207, 219, 233];
pub const WHITE: Color = [243, 247, 252];
pub const ACCENT: Color = [112, 236, 190];
pub const ACTIVE: Color = [27, 60, 57];
pub const HOVER: Color = [31, 39, 53];
pub const GOLD: Color = [255, 199, 123];
pub const RED: Color = [255, 134, 141];
pub const BLUE: Color = [126, 190, 255];
pub const PURPLE: Color = [194, 164, 251];

#[derive(Clone, Copy)]
pub enum Font {
    Bold,
    Mono,
}
pub use Font::*;
pub struct Fonts {
    bold: OverlayFont,
    mono: OverlayFont,
}
impl Default for Fonts {
    fn default() -> Self {
        let mono = FontArc::try_from_slice(include_bytes!(
            "../../../../assets/fonts/JetBrainsMono-Medium.ttf"
        ))
        .expect("editor regular font");
        let bold = FontArc::try_from_slice(include_bytes!(
            "../../../../assets/fonts/JetBrainsMono-Bold.ttf"
        ))
        .expect("editor bold font");
        Self {
            bold: OverlayFont::new(bold),
            mono: OverlayFont::new(mono),
        }
    }
}
impl Fonts {
    fn get(&mut self, font: Font) -> &mut OverlayFont {
        match font {
            Bold => &mut self.bold,
            Mono => &mut self.mono,
        }
    }
    // Maintain a shared cell width for labels, values, command input and hints.
    // JetBrains Mono advances 600 units on a 1320 unit line.
    fn pixels(scale: f32, px: f32) -> u16 {
        let cell = if px <= 14. {
            7.
        } else if px <= 16.5 {
            8.
        } else if px <= 18.5 {
            9.
        } else {
            10.
        };
        (cell * scale * 2.2).round().max(1.) as u16
    }
}

struct Slot {
    buffer: Buffer,
    version: u64,
    format: vk::Format,
}

#[derive(Default)]
pub(super) struct Dock {
    rect: Rect,
    canvas: Canvas,
    targets: Vec<(Clip, Action)>,
    version: u64,
    slots: Vec<Option<Slot>>,
}

impl Dock {
    #[cfg(test)]
    pub(super) fn pixels(&self) -> &[[u8; 4]] {
        self.canvas.pixels()
    }

    #[cfg(test)]
    pub(super) fn test_version(&self) -> u64 {
        self.version
    }

    pub fn action(&self, p: [f64; 2]) -> Option<&Action> {
        if !self.rect.holds(p) {
            return None;
        }
        let pos = IVec2::new(
            p[0].floor() as i32 - self.rect.x,
            p[1].floor() as i32 - self.rect.y,
        );
        self.targets
            .iter()
            .rev()
            .find_map(|(r, a)| r.contains(pos).then_some(a))
    }

    pub fn paint(
        &mut self,
        rect: Rect,
        scale: f64,
        fonts: &mut Fonts,
        hover: Option<&Action>,
        paint: impl FnOnce(&mut Ui),
    ) {
        self.rect = rect;
        self.targets.clear();
        self.version = self.version.wrapping_add(1);
        if rect.w == 0 || rect.h == 0 {
            return;
        }
        let size = [rect.w, rect.h];
        self.canvas.clear(size, RAIL);
        let s = scale as f32;
        paint(&mut Ui {
            canvas: &mut self.canvas,
            fonts,
            hover,
            targets: &mut self.targets,
            s,
            w: rect.w as f32 / s,
            h: rect.h as f32 / s,
        });
    }

    pub fn upload(&mut self, gpu: &mut Gpu, slot: usize, format: vk::Format) -> Result<()> {
        if self.rect.w == 0 || self.rect.h == 0 {
            return Ok(());
        }
        if slot >= self.slots.len() {
            self.slots.resize_with(slot + 1, || None);
        }
        let target = &mut self.slots[slot];
        let bytes = (self.canvas.pixels().len() * 4) as u64;
        if target.as_ref().is_none_or(|slot| slot.buffer.size < bytes) {
            let buffer = gpu.create_buffer(
                "editor dock",
                bytes.next_multiple_of(64 << 10),
                vk::BufferUsageFlags::TRANSFER_SRC,
                gpu_allocator::MemoryLocation::CpuToGpu,
            )?;
            if let Some(old) = target.replace(Slot {
                buffer,
                version: self.version.wrapping_sub(1),
                format,
            }) {
                gpu.destroy_buffer(old.buffer);
            }
        }
        let slot = target.as_mut().unwrap();
        if slot.version == self.version && slot.format == format {
            return Ok(());
        }
        let memory = slot
            .buffer
            .mapped_slice_mut()
            .context("editor dock staging buffer not mapped")?;
        let dst = bytemuck::cast_slice_mut::<_, [u8; 4]>(&mut memory[..bytes as usize]);
        let src = self.canvas.pixels();
        match format {
            vk::Format::R8G8B8A8_UNORM | vk::Format::R8G8B8A8_SRGB => dst.copy_from_slice(src),
            vk::Format::B8G8R8A8_UNORM | vk::Format::B8G8R8A8_SRGB => {
                for (d, &[r, g, b, a]) in dst.iter_mut().zip(src) {
                    *d = [b, g, r, a];
                }
            }
            _ => {
                for (d, &p) in dst.iter_mut().zip(src) {
                    *d = encode(format, p);
                }
            }
        }
        slot.format = format;
        slot.version = self.version;
        Ok(())
    }

    pub fn record(&self, d: &ash::Device, cb: vk::CommandBuffer, img: vk::Image, slot: usize) {
        let Rect { x, y, w, h } = self.rect;
        if w == 0 || h == 0 {
            return;
        }
        let slot = self.slots[slot].as_ref().unwrap();
        debug_assert_eq!(slot.version, self.version);
        let copy = vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            .image_offset(vk::Offset3D { x, y, z: 0 })
            .image_extent(vk::Extent3D {
                width: w,
                height: h,
                depth: 1,
            });
        unsafe {
            d.cmd_copy_buffer_to_image(
                cb,
                slot.buffer.raw,
                img,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[copy],
            );
        }
    }

    pub fn destroy(&mut self, gpu: &mut Gpu) {
        for slot in self.slots.drain(..).flatten() {
            gpu.destroy_buffer(slot.buffer);
        }
    }
}

pub(super) struct Ui<'a> {
    pub canvas: &'a mut Canvas,
    fonts: &'a mut Fonts,
    hover: Option<&'a Action>,
    targets: &'a mut Vec<(Clip, Action)>,
    pub s: f32,
    pub w: f32,
    pub h: f32,
}

impl Ui<'_> {
    pub fn clip(&self, x: f32, y: f32, w: f32, h: f32) -> Clip {
        let edge = |x: f32| (x * self.s).round() as i32;
        Clip {
            min: IVec2::new(edge(x), edge(y)),
            max: IVec2::new(edge(x + w), edge(y + h)),
        }
    }
    pub fn box_at(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        self.canvas.fill(self.clip(x, y, w, h), c);
    }
    pub fn border(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        self.box_at(x, y, w, 1., c);
        self.box_at(x, y + h - 1., w, 1., c);
        self.box_at(x, y, 1., h, c);
        self.box_at(x + w - 1., y, 1., h, c);
    }
    pub fn line(&mut self, a: [f32; 2], b: [f32; 2], thickness: f32, c: Color) {
        self.canvas.line(
            Vec2::from(a) * self.s,
            Vec2::from(b) * self.s,
            thickness * self.s,
            c,
        );
    }
    pub fn target(&mut self, x: f32, y: f32, w: f32, h: f32, action: Action) -> bool {
        let bounds = self.canvas.clip().intersect(self.clip(x, y, w, h));
        if bounds.max.cmple(bounds.min).any() {
            return false;
        }
        let hovered = self.hover == Some(&action);
        self.targets.push((bounds, action));
        hovered
    }

    pub fn width(&mut self, face: Font, px: f32, text: &str) -> f32 {
        self.fonts.get(face).width(Fonts::pixels(self.s, px), text) / self.s
    }

    /// Keep the end of a path or a distinguishing numeric suffix visible
    /// even in a compact column. The UI uses a fixed pitch for asset labels.
    pub fn compact<'a>(
        &mut self,
        text: &'a str,
        w: f32,
        px: f32,
        path: bool,
    ) -> std::borrow::Cow<'a, str> {
        use std::borrow::Cow;
        let room = (w / self.width(Mono, px, "0").max(1.)).floor() as usize;
        if room >= text.len() {
            return Cow::Borrowed(text);
        }
        let count = text.chars().count();
        if room >= count {
            return Cow::Borrowed(text);
        }
        if path && room >= 6 {
            let mut used = 2;
            let mut tail = text.len();
            for segment in text.rsplit('/') {
                used += segment.chars().count() + 1;
                if used > room {
                    break;
                }
                tail = tail.saturating_sub(segment.len() + 1);
            }
            if tail > 0 && tail < text.len() {
                return Cow::Owned(format!("..{}", &text[tail..]));
            }
        }
        let dots = if room > 4 { ".." } else { "" };
        let start = if path {
            0
        } else {
            room.saturating_sub(dots.len()) / 3
        };
        let keep = room - start - dots.len();
        let head = text.char_indices().nth(start).map_or(0, |(i, _)| i);
        let tail = text
            .char_indices()
            .nth(count - keep)
            .map_or(text.len(), |(i, _)| i);
        Cow::Owned(format!("{}{dots}{}", &text[..head], &text[tail..]))
    }

    /// Text at the vertical centre of a row, clipped to its allocated column.
    pub fn label(&mut self, x: f32, cy: f32, w: f32, face: Font, px: f32, text: &str, c: Color) {
        if w <= 0. || text.is_empty() {
            return;
        }
        let clip = self.canvas.clip().intersect(self.clip(x, 0., w, self.h));
        let old = self.canvas.set_clip(Some(clip));
        let px = Fonts::pixels(self.s, px);
        let start = Vec2::new(
            (x * self.s).round(),
            (cy * self.s - 0.5 * px as f32).round(),
        );
        self.canvas.text(self.fonts.get(face), start, px, text, c);
        self.canvas.set_clip(Some(old));
    }
    pub fn center(&mut self, x: f32, cy: f32, w: f32, face: Font, px: f32, text: &str, c: Color) {
        let len = self.width(face, px, text).min(w);
        self.label(
            x + (w - len) * 0.5,
            cy,
            w - (w - len) * 0.5,
            face,
            px,
            text,
            c,
        );
    }
    pub fn bar(&mut self, focused: bool) {
        self.box_at(0., 0., self.w, 39., if focused { BAR } else { RAIL });
        self.box_at(0., 39., self.w, 1., if focused { ACCENT } else { EDGE });
    }
    /// Numbered pane labels also advertise the Ctrl+number motion.
    pub fn pane(
        &mut self,
        focused: bool,
        key: &str,
        icon: super::icons::Icon,
        name: &str,
        width: f32,
    ) {
        let tint = if focused { ACCENT } else { DIM };
        self.label(12., 20., 23., Mono, 14., key, tint);
        self.icon(icon, 42., 20., 15., if focused { ACCENT } else { MUTED });
        self.label(
            58.,
            20.,
            width - 58.,
            Bold,
            16.,
            name,
            if focused { ACCENT } else { TEXT },
        );
    }
    pub fn scroll(&mut self, top: f32, h: f32, offset: usize, total: usize, visible: usize) {
        self.scroll_at(self.w, top, h, offset, total, visible);
    }
    pub fn scroll_at(
        &mut self,
        right: f32,
        top: f32,
        h: f32,
        offset: usize,
        total: usize,
        visible: usize,
    ) {
        if h <= 12. || total <= visible || visible == 0 {
            return;
        }
        let thumb = (h * visible as f32 / total as f32).max(12.);
        let y = top + (h - thumb) * (offset as f32 / (total - visible) as f32).clamp(0., 1.);
        self.box_at(right - 5., y, 3., thumb, DIM);
    }
}
