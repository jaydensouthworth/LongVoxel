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
pub const BASE: Color = [20, 23, 27];
pub const RAIL: Color = [24, 28, 33];
pub const BAR: Color = [29, 33, 39];
pub const EDGE: Color = [48, 55, 62];
pub const DIM: Color = [115, 129, 143];
pub const MUTED: Color = [156, 169, 183];
pub const TEXT: Color = [209, 218, 226];
pub const WHITE: Color = [240, 245, 247];
pub const ACCENT: Color = [112, 226, 183];
pub const ACTIVE: Color = [36, 73, 66];
pub const HOVER: Color = [40, 48, 56];
pub const GOLD: Color = [242, 192, 116];
pub const RED: Color = [246, 134, 132];
pub const BLUE: Color = [116, 184, 237];
pub const PURPLE: Color = [188, 161, 231];

#[derive(Clone, Copy)]
pub enum Font {
    Sans,
    Mono,
}
pub use Font::*;
pub struct Fonts {
    sans: OverlayFont,
    mono: OverlayFont,
}
impl Default for Fonts {
    fn default() -> Self {
        let mono = FontArc::try_from_slice(include_bytes!(
            "../../../../assets/fonts/LiberationMono-Regular.ttf"
        ))
        .expect("editor monospace font");
        Self {
            sans: OverlayFont::default(),
            mono: OverlayFont::new(mono),
        }
    }
}
impl Fonts {
    fn get(&mut self, font: Font) -> &mut OverlayFont {
        match font {
            Sans => &mut self.sans,
            Mono => &mut self.mono,
        }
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
        self.fonts
            .get(face)
            .width((px * self.s).round() as u16, text)
            / self.s
    }

    /// Text at the vertical centre of a row, clipped to its allocated column.
    pub fn label(&mut self, x: f32, cy: f32, w: f32, face: Font, px: f32, text: &str, c: Color) {
        if w <= 0. || text.is_empty() {
            return;
        }
        let clip = self.canvas.clip().intersect(self.clip(x, 0., w, self.h));
        let old = self.canvas.set_clip(Some(clip));
        let px = (px * self.s).round() as u16;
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
    pub fn key(&mut self, x: f32, y: f32, w: f32, text: &str, c: Color) {
        self.box_at(x, y - 9., w, 18., BASE);
        self.border(x, y - 9., w, 18., EDGE);
        self.center(x, y, w, Mono, 13., text, c);
    }
    pub fn bar(&mut self, focused: bool) {
        self.box_at(0., 0., self.w, 39., BAR);
        self.box_at(0., 39., self.w, 1., EDGE);
        if focused {
            self.box_at(0., 38., self.w, 2., ACCENT);
        }
    }
    pub fn scroll(&mut self, top: f32, h: f32, offset: usize, total: usize, visible: usize) {
        if h <= 12. || total <= visible || visible == 0 {
            return;
        }
        let thumb = (h * visible as f32 / total as f32).max(12.);
        let y = top + (h - thumb) * (offset as f32 / (total - visible) as f32).clamp(0., 1.);
        self.box_at(self.w - 5., y, 3., thumb, DIM);
    }
}
