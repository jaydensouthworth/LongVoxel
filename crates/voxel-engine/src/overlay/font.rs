use super::Overlay;
use ab_glyph::{point, Font, FontArc, GlyphId, ScaleFont};
use glam::Vec2;
use std::collections::HashMap;

pub const DEFAULT_FONT: &[u8] = include_bytes!("../../assets/fonts/AtkinsonHyperlegibleNext.ttf");

struct Glyph {
    advance: f32,
    tiles: Vec<(Vec2, [u32; 4])>,
}

/// Glyph coverage is rasterized once per glyph and pixel size. Each nonempty
/// 4×4 tile fits in one draw instance, including its antialiasing samples.
pub struct OverlayFont {
    font: FontArc,
    cache: HashMap<(GlyphId, u16), Glyph>,
}

impl Default for OverlayFont {
    fn default() -> Self {
        Self::new(FontArc::try_from_slice(DEFAULT_FONT).expect("bundled overlay font"))
    }
}

impl OverlayFont {
    pub fn new(font: FontArc) -> Self {
        Self {
            font,
            cache: HashMap::new(),
        }
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// Lay out a multiline UTF-8 string with its top left at `origin`.
    pub fn text(&mut self, out: &mut Overlay, origin: Vec2, px: u16, text: &str, color: [u8; 4]) {
        if px == 0 || color[3] == 0 {
            return;
        }
        self.tiles(origin, px, text, f32::INFINITY, |p, mask| {
            out.quad(p, Vec2::X * 4., Vec2::Y * 4., color, mask);
        });
    }

    /// Width in physical pixels of the first line. Matches the pen used by
    /// both the GPU overlay and cached canvases.
    pub fn width(&self, px: u16, text: &str) -> f32 {
        let font = self.font.as_scaled(f32::from(px));
        let mut len = 0.;
        let mut last = None;
        for c in text
            .chars()
            .take_while(|c| *c != '\n')
            .filter(|c| !c.is_control())
        {
            let id = font.glyph_id(c);
            if let Some(k) = last {
                len += font.kern(k, id);
            }
            last = Some(id);
            len += font.h_advance(id);
        }
        len
    }

    pub(super) fn tiles(
        &mut self,
        origin: Vec2,
        px: u16,
        text: &str,
        end: f32,
        mut tile: impl FnMut(Vec2, [u32; 4]),
    ) {
        let font = self.font.as_scaled(f32::from(px));
        let mut pen = origin + Vec2::Y * font.ascent();
        let mut previous = None;
        for ch in text.chars() {
            if ch == '\n' {
                pen.x = origin.x;
                pen.y += font.height() + font.line_gap();
                previous = None;
                continue;
            }
            if ch.is_control() {
                continue;
            }
            if pen.x >= end {
                break;
            }
            let id = font.glyph_id(ch);
            let shape = self.cache.entry((id, px)).or_insert_with(|| {
                let mut result = Glyph {
                    advance: font.h_advance(id),
                    tiles: Vec::new(),
                };
                if let Some(outline) =
                    font.outline_glyph(id.with_scale_and_position(f32::from(px), point(0., 0.)))
                {
                    let bounds = outline.px_bounds();
                    let cols = (bounds.width() as usize).div_ceil(4);
                    let rows = (bounds.height() as usize).div_ceil(4);
                    let mut masks = vec![[0u32; 4]; cols * rows];
                    outline.draw(|x, y, v| {
                        masks[(y / 4) as usize * cols + (x / 4) as usize][(y % 4) as usize] |=
                            ((v * 255.).round() as u32) << (8 * (x % 4));
                    });
                    for (i, mask) in masks.into_iter().enumerate() {
                        if mask != [0; 4] {
                            result.tiles.push((
                                Vec2::new(
                                    bounds.min.x + (i % cols * 4) as f32,
                                    bounds.min.y + (i / cols * 4) as f32,
                                ),
                                mask,
                            ));
                        }
                    }
                }
                result
            });
            if let Some(prev) = previous {
                pen.x += font.kern(prev, id);
            }
            for &(offset, mask) in &shape.tiles {
                tile(pen.round() + offset, mask);
            }
            pen.x += shape.advance;
            previous = Some(id);
        }
    }
}
