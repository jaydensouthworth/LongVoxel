//! An opaque panel rasterized on demand. Games can keep these pixels and
//! their hit regions between UI changes. The immediate GPU HUD and panels
//! use the same glyph cache and advances. All coordinates are physical pixels.
use super::OverlayFont;
use glam::{IVec2, Vec2};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clip {
    pub min: IVec2,
    pub max: IVec2,
}

impl Clip {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        let min = IVec2::new(x, y);
        Self {
            min,
            max: min.saturating_add(IVec2::new(w.max(0), h.max(0))),
        }
    }

    pub fn intersect(self, other: Self) -> Self {
        let min = self.min.max(other.min);
        Self {
            min,
            max: self.max.min(other.max).max(min),
        }
    }

    pub fn contains(self, p: IVec2) -> bool {
        p.cmpge(self.min).all() && p.cmplt(self.max).all()
    }
}

#[derive(Default)]
pub struct Canvas {
    size: [u32; 2],
    pixels: Vec<[u8; 4]>,
    clip: Clip,
}

fn rgba([r, g, b]: [u8; 3]) -> [u8; 4] {
    [r, g, b, 255]
}

impl Canvas {
    pub fn clear(&mut self, size: [u32; 2], color: [u8; 3]) {
        self.size = size;
        self.pixels.clear();
        self.pixels
            .resize(size[0] as usize * size[1] as usize, rgba(color));
        self.set_clip(None);
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Row-major opaque RGBA8, first row at the top.
    pub fn pixels(&self) -> &[[u8; 4]] {
        &self.pixels
    }

    /// Return the previous clipping rectangle for nested widgets.
    pub fn set_clip(&mut self, rect: Option<Clip>) -> Clip {
        let bounds = Clip::new(0, 0, self.size[0] as i32, self.size[1] as i32);
        std::mem::replace(&mut self.clip, rect.map_or(bounds, |r| r.intersect(bounds)))
    }

    pub fn clip(&self) -> Clip {
        self.clip
    }

    pub fn fill(&mut self, rect: Clip, color: [u8; 3]) {
        let r = self.clip.intersect(rect);
        let width = self.size[0] as usize;
        if r.min.x >= r.max.x {
            return;
        }
        for y in r.min.y..r.max.y {
            let row = y as usize * width;
            self.pixels[row + r.min.x as usize..row + r.max.x as usize].fill(rgba(color));
        }
    }

    /// Bilinear RGB8 gradient, ordered as top-left, top-right,
    /// bottom-left, bottom-right. Clip without stretching the ramp.
    pub fn gradient(&mut self, rect: Clip, corners: [[u8; 3]; 4]) {
        let r = self.clip.intersect(rect);
        if r.min.cmpge(r.max).any() {
            return;
        }
        let size = (rect.max.as_vec2() - rect.min.as_vec2() - Vec2::ONE).max(Vec2::ONE);
        let [nw, ne, sw, se] = corners.map(|color| glam::Vec3::from_array(color.map(f32::from)));
        let width = self.size[0] as usize;
        for y in r.min.y..r.max.y {
            let v = (y as f32 - rect.min.y as f32) / size.y;
            let left = nw.lerp(sw, v);
            let step = (ne.lerp(se, v) - left) / size.x;
            let row = y as usize * width;
            for x in r.min.x..r.max.x {
                let rgb = left + step * (x as f32 - rect.min.x as f32);
                self.pixels[row + x as usize] = rgba(rgb.to_array().map(|c| (c + 0.5) as u8));
            }
        }
    }

    #[inline]
    pub fn blend(&mut self, p: IVec2, color: [u8; 3], alpha: u8) {
        if alpha == 0 || !self.clip.contains(p) {
            return;
        }
        let px = &mut self.pixels[p.y as usize * self.size[0] as usize + p.x as usize];
        if alpha == 255 {
            *px = rgba(color);
            return;
        }
        let a = u32::from(alpha);
        for i in 0..3 {
            px[i] = ((u32::from(px[i]) * (255 - a) + u32::from(color[i]) * a + 127) / 255) as u8;
        }
    }

    /// An antialiased line with round caps. A zero-length segment is a disc.
    pub fn line(&mut self, start: Vec2, end: Vec2, width: f32, color: [u8; 3]) {
        if width <= 0. || !start.is_finite() || !end.is_finite() {
            return;
        }
        let r = 0.5 * width + 0.5;
        let d = end - start;
        let v = if d == Vec2::ZERO {
            Vec2::ZERO
        } else {
            d / d.length_squared()
        };
        let bounds = self.clip.intersect(Clip {
            min: (start.min(end) - r).floor().as_ivec2(),
            max: (start.max(end) + r).ceil().as_ivec2(),
        });
        for y in bounds.min.y..bounds.max.y {
            for x in bounds.min.x..bounds.max.x {
                let p = IVec2::new(x, y);
                let diff = p.as_vec2() + 0.5 - start;
                let distance = (diff - d * diff.dot(v).clamp(0., 1.)).length();
                self.blend(p, color, ((r - distance) * 255. + 0.5) as u8);
            }
        }
    }

    /// Draw one clipped line. Text uses the same vertical metrics as Overlay.
    pub fn text(
        &mut self,
        font: &mut OverlayFont,
        origin: Vec2,
        px: u16,
        text: &str,
        color: [u8; 3],
    ) {
        if px == 0
            || origin.y > self.clip.max.y as f32
            || origin.y + 2. * f32::from(px) < self.clip.min.y as f32
        {
            return;
        }
        let line = text.split_once('\n').map_or(text, |s| s.0);
        font.tiles(origin, px, line, self.clip.max.x as f32, |p, mask| {
            let x0 = p.x as i32;
            for (j, mut row) in mask.into_iter().enumerate() {
                let mut x = x0;
                while row != 0 {
                    self.blend(IVec2::new(x, p.y as i32 + j as i32), color, row as u8);
                    row >>= 8;
                    x += 1;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_clips_without_moving_endpoints() {
        let mut c = Canvas::default();
        c.clear([4, 3], [1; 3]);
        c.set_clip(Some(Clip::new(1, 0, 3, 3)));
        c.gradient(Clip::new(0, 0, 3, 3), [[0; 3], [80; 3], [160; 3], [240; 3]]);
        assert_eq!(
            c.pixels.iter().map(|p| p[0]).collect::<Vec<_>>(),
            [1, 40, 80, 1, 1, 120, 160, 1, 1, 200, 240, 1]
        );
        c.gradient(Clip::new(1, 2, 1, 1), [[10; 3]; 4]);
        assert_eq!(c.pixels[9], [10, 10, 10, 255]);
    }

    #[test]
    fn clipped_text_lines_and_fills_never_reach_a_neighbouring_widget() {
        let mut c = Canvas::default();
        let mut font = OverlayFont::default();
        let line = "scene/écho";
        assert!(font.width(16, line) > 50.);
        assert_eq!(font.width(16, line), font.width(16, "scene/écho\nnew"));
        for size in [[41, 17], [2, 1], [0, 0], [19, 64]] {
            c.clear(size, [0; 3]);
            let r = Clip::new(5, -5, 16, 18);
            let old = c.set_clip(Some(r));
            c.fill(Clip::new(-300, -200, 500, 600), [10; 3]);
            c.line(Vec2::new(0., 5.), Vec2::new(100., 14.), 2., [91, 78, 204]);
            c.text(&mut font, Vec2::new(-4., -3.), 17, line, [255; 3]);
            c.set_clip(Some(old));
            let mut covered = 0;
            for (i, p) in c.pixels().iter().enumerate() {
                let at = IVec2::new(i as i32 % size[0] as i32, i as i32 / size[0] as i32);
                assert_eq!(*p != [0, 0, 0, 255], r.contains(at));
                covered += usize::from(p[0] > 100);
            }
            if size[0] > 8 {
                assert!(covered > 0);
            }
        }
    }
}
