//! Immediate-mode HUD and world debug drawing. Coordinates are physical pixels
//! from the top left of the rendered viewport. Colours are display RGB and alpha.
mod canvas;
pub use canvas::{Canvas, Clip};
mod font;
mod renderer;
mod sprite;
pub use sprite::Sprite;

use crate::types::Camera;
use bytemuck::{Pod, Zeroable};
pub use font::{OverlayFont, DEFAULT_FONT};
use glam::{DVec3, Vec2};
pub use renderer::OverlayRenderer;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Quad {
    origin: [f32; 2],
    across: [f32; 2],
    down: [f32; 2],
    color: [u8; 4],
    // Each word is a row of four coverage samples. Solid shapes use all ones.
    mask: [u32; 4],
    kind: u32,
}

#[derive(Default)]
pub struct Overlay {
    quads: Vec<Quad>,
    pictures: Vec<(usize, Sprite)>,
}

impl Overlay {
    /// Start a new frame, retaining the allocation.
    pub fn clear(&mut self) {
        self.quads.clear();
        self.pictures.clear();
    }

    /// Append a retained layer in painter's order, leaving it available
    /// for the next frame. Rebuild it when the physical size, scale or
    /// contents change. Glyph coverage is self-contained in the layer.
    pub fn draw_layer(&mut self, layer: &Self) {
        let base = self.quads.len();
        self.pictures.extend(layer.pictures.iter().map(|(i,s)| (base + i, s.clone())));
        self.quads.extend_from_slice(&layer.quads);
    }

    pub fn is_empty(&self) -> bool {
        self.quads.is_empty()
    }

    pub fn rect(&mut self, origin: Vec2, size: Vec2, color: [u8; 4]) {
        if size.x > 0. && size.y > 0. && color[3] > 0 {
            self.quad(
                origin,
                Vec2::X * size.x,
                Vec2::Y * size.y,
                color,
                [u32::MAX; 4],
            );
        }
    }

    /// A vertical ramp in display colour. Useful for shading a HUD panel
    /// or fading its backing into the view at the edge.
    pub fn gradient(&mut self, origin: Vec2, size: Vec2, top: [u8;4], bottom: [u8;4]) {
        if size.x>0. && size.y>0. && (top[3]>0 || bottom[3]>0) {
            self.quads.push(Quad {
                origin: origin.into(),
                across: [size.x,0.], down: [0.,size.y],
                color: top, kind: 2, mask:[u32::from_le_bytes(bottom),0,0,0]
            });
        }
    }

    pub fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: [u8; 4]) {
        let along = to - from;
        if let Some(dir) = along.try_normalize() {
            if width > 0. && color[3] > 0 {
                let across = dir.perp() * width;
                self.quad(from - across * 0.5, along, across, color, [u32::MAX; 4]);
            }
        }
    }

    fn quad(&mut self, origin: Vec2, across: Vec2, down: Vec2, color: [u8; 4], mask: [u32; 4]) {
        self.quads.push(Quad {
            origin: origin.into(),
            across: across.into(),
            down: down.into(),
            color,
            mask,
            kind: 0,
        });
    }

    /// Draw a world-space segment over the scene. Subtract the camera in f64
    /// and clip in view space before converting projected coordinates to f32.
    pub fn world_line(
        &mut self,
        view: &OverlayView,
        from: DVec3,
        to: DVec3,
        width: f32,
        color: [u8; 4],
    ) {
        if let Some((a, b)) = view.segment(from, to) {
            self.line(a, b, width, color);
        }
    }

    pub fn world_box(
        &mut self,
        view: &OverlayView,
        lo: DVec3,
        hi: DVec3,
        width: f32,
        color: [u8; 4],
    ) {
        let corners: [DVec3; 8] = std::array::from_fn(|i| {
            DVec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            )
        });
        for (i, corner) in corners.iter().enumerate() {
            for bit in [1, 2, 4] {
                if i & bit == 0 {
                    self.world_line(view, *corner, corners[i | bit], width, color);
                }
            }
        }
    }
}

/// One projection shared by all world primitives in a frame.
pub struct OverlayView {
    eye: DVec3,
    world_to_eye: glam::DMat3,
    half: glam::DVec2,
    tangent: glam::DVec2,
}

impl OverlayView {
    pub fn new(camera: &Camera, size: [u32; 2]) -> Self {
        let half = glam::DVec2::new(size[0] as f64, size[1] as f64) * 0.5;
        let tan_y = (f64::from(camera.fov_y) * 0.5).tan();
        Self {
            eye: camera.pos,
            world_to_eye: camera.basis().as_dmat3().transpose(),
            half,
            tangent: glam::DVec2::new(tan_y * half.x / half.y.max(0.5), tan_y),
        }
    }

    /// Reject spheres completely outside the near or side planes.
    pub fn sphere_visible(&self, center: DVec3, radius: f64) -> bool {
        let p = self.world_to_eye * (center - self.eye);
        p.z + radius >= 0.01
            && p.x.abs() <= p.z * self.tangent.x + radius * self.tangent.x.hypot(1.)
            && p.y.abs() <= p.z * self.tangent.y + radius * self.tangent.y.hypot(1.)
    }

    /// Visible point in viewport-local pixels, using the same planes
    /// and camera-relative projection as the line overlay.
    pub fn project(&self, world: DVec3) -> Option<Vec2> {
        let p = self.world_to_eye * (world - self.eye);
        (p.z >= 0.01
            && p.x.abs() <= p.z * self.tangent.x
            && p.y.abs() <= p.z * self.tangent.y
            && p.is_finite())
        .then(|| self.screen(p))
    }

    fn screen(&self, p: DVec3) -> Vec2 {
        (self.half + glam::DVec2::new(p.x, -p.y) * (self.half.y / (self.tangent.y * p.z))).as_vec2()
    }

    fn segment(&self, from: DVec3, to: DVec3) -> Option<(Vec2, Vec2)> {
        let a = self.world_to_eye * (from - self.eye);
        let b = self.world_to_eye * (to - self.eye);
        let planes = |p: DVec3| {
            [
                p.z - 0.01,
                p.z * self.tangent.x + p.x,
                p.z * self.tangent.x - p.x,
                p.z * self.tangent.y + p.y,
                p.z * self.tangent.y - p.y,
            ]
        };
        let (mut enter, mut leave) = (0f64, 1f64);
        for (u, v) in planes(a).into_iter().zip(planes(b)) {
            if u < 0. && v < 0. {
                return None;
            }
            if u < 0. {
                enter = enter.max(u / (u - v));
            }
            if v < 0. {
                leave = leave.min(u / (u - v));
            }
        }
        if enter >= leave {
            return None;
        }
        Some((self.screen(a.lerp(b, enter)), self.screen(a.lerp(b, leave))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_layer_keeps_coverage_and_order_across_frames() {
        let mut panel = Overlay::default();
        panel.quad(Vec2::X, Vec2::X, Vec2::Y, [25; 4], [11, 19, 2, 400]);
        panel.line(Vec2::ZERO, Vec2::X, 3., [34; 4]);
        let mut frame = Overlay::default();
        for _ in 0..2 {
            frame.clear();
            frame.rect(Vec2::ZERO, Vec2::ONE, [7; 4]);
            frame.draw_layer(&panel);
            frame.rect(Vec2::ONE, Vec2::ONE, [3; 4]);
            assert_eq!(
                frame.quads.iter().map(|q| q.color[0]).collect::<Vec<_>>(),
                [7, 25, 34, 3]
            );
            assert_eq!(frame.quads[1].mask, [11, 19, 2, 400]);
            assert_eq!(panel.quads.len(), 2);
        }
    }

    #[test]
    fn clipped_segments_match_at_both_signed_world_sites() {
        for shift in [-2_000_000.03125, 0., 2_000_000.03125] {
            let eye = DVec3::new(shift, 12., -shift);
            let camera = Camera {
                pos: eye,
                yaw: 0.,
                pitch: 0.,
                fov_y: 90f32.to_radians(),
            };
            let view = OverlayView::new(&camera, [400, 200]);
            let point = |x, y, z| eye + DVec3::new(x, y, z);
            let (a, b) = view
                .segment(point(2., 0., -15.), point(2., 0., 15.))
                .unwrap();
            assert!(a.abs_diff_eq(Vec2::new(0., 100.), 0.001));
            assert!(b.abs_diff_eq(Vec2::new(400., 100.), 0.001));
            assert!(view
                .segment(point(-3., 0., 0.), point(-1., 0., 2.))
                .is_none());
            let (a, b) = view.segment(point(-1., 0., 0.), point(3., 1., 1.)).unwrap();
            assert!(a.is_finite() && b.is_finite() && a.x <= 400.01 && a.y >= -0.01);
            assert!(view
                .project(point(2., 1., 1.))
                .unwrap()
                .abs_diff_eq(Vec2::new(250., 50.), 0.001));
            assert!(view.project(point(2., 0., 5.)).is_none());
            assert!(view.project(point(-2., 0., 0.)).is_none());
            assert!(view.sphere_visible(point(-0.3, 0., 0.), 1.));
            assert!(!view.sphere_visible(point(-3., 0., 0.), 1.));
        }
    }
}
