//! The viewer's diagnostic overlay. Games can build their own HUD from
//! the same screen-space and world-space primitives.
use glam::{DVec3, Vec2};
use std::sync::LazyLock;
use voxel_engine::{
    local_light::PointLight,
    overlay::{Overlay, OverlayFont, OverlayView},
    types::Camera,
};

#[derive(Default)]
pub struct Hud {
    list: Overlay,
    font: OverlayFont,
}

impl Hud {
    pub fn editor(&mut self, keep_hud: bool) -> (&mut Overlay, &mut OverlayFont) {
        if !keep_hud { self.list.clear(); }
        (&mut self.list, &mut self.font)
    }

    pub fn frame(
        &mut self,
        camera: &Camera,
        size: [u32; 2],
        scale: f32,
        lights: &[PointLight],
        low_fps: Option<f32>,
    ) -> &Overlay {
        self.list.clear();
        let scale = scale.clamp(0.5, 4.);
        let view = OverlayView::new(camera, size);
        for lamp in lights {
            let center = DVec3::from_array(lamp.position);
            let radius = f64::from(lamp.radius_m);
            if !view.sphere_visible(center, radius) {
                continue;
            }
            let mut color = [0u8; 4];
            let max = lamp.color.into_iter().fold(0f32, f32::max).max(0.001);
            for (i, v) in lamp.color.into_iter().enumerate() {
                color[i] = (70. + 185. * (v / max).clamp(0., 1.).sqrt()) as u8;
            }
            color[3] = 180;
            static RING: LazyLock<[(f64, f64); 33]> = LazyLock::new(|| {
                std::array::from_fn(|i| (std::f64::consts::TAU * i as f64 / 32.).sin_cos())
            });
            for (u, v) in [
                (DVec3::X, DVec3::Y),
                (DVec3::Y, DVec3::Z),
                (DVec3::X, DVec3::Z),
            ] {
                let point = |(s, c)| center + radius * (u * c + v * s);
                for pair in RING.windows(2) {
                    self.list
                        .world_line(&view, point(pair[0]), point(pair[1]), scale, color);
                }
            }
        }
        let pad = 10. * scale;
        let width = (178. * scale).min(size[0] as f32);
        let left = (size[0] as f32 - width - pad).max(0.);
        let at = Vec2::new(left, pad);
        self.list
            .rect(at, Vec2::new(width, 59. * scale), [19, 27, 34, 220]);
        let ink = [237, 244, 247, 255];
        let body = (16. * scale).round() as u16;
        let top = low_fps
            .filter(|fps| fps.is_finite())
            .map(|fps| format!("1% low   {fps:.0} fps"))
            .unwrap_or_else(|| format!("Camera Y   {:.0} m", camera.pos.y));
        self.font.text(
            &mut self.list,
            at + Vec2::new(10., 7.) * scale,
            body,
            &top,
            ink,
        );
        self.font.text(
            &mut self.list,
            at + Vec2::new(10., 32.) * scale,
            body,
            &format!("Point lights   {}", lights.len()),
            [178, 207, 222, 255],
        );
        &self.list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "profiles building a 1440p debug HUD before GPU submission"]
    fn measure_light_range_hud() {
        let mut hud = Hud::default();
        let mut camera = Camera {
            pos: DVec3::new(204_800., 4., -204_800.),
            yaw: 0.,
            pitch: 0.,
            fov_y: 60f32.to_radians(),
        };
        let lights: Vec<_> = (0..128)
            .map(|i| PointLight {
                position: (camera.pos
                    + DVec3::new(
                        9. + (i / 8) as f64,
                        (i % 3) as f64 - 1.,
                        (i % 8) as f64 - 4.,
                    ))
                .into(),
                color: [1., 0.48, 0.12],
                intensity: 30.,
                radius_m: 4.,
            })
            .collect();
        for count in [0, 8, 128, 128, 8, 0] {
            let mut timings = Vec::with_capacity(1000);
            for i in 0..1050 {
                camera.yaw = 0.13 * (i as f32 / 80.).sin();
                let start = std::time::Instant::now();
                std::hint::black_box(hud.frame(
                    &camera,
                    [2560, 1440],
                    1.,
                    &lights[..count],
                    Some(250.),
                ));
                if i >= 50 {
                    timings.push(start.elapsed().as_secs_f64() * 1e3);
                }
            }
            timings.sort_by(f64::total_cmp);
            eprintln!(
                "{count} lamp ranges, HUD CPU p50/p99 {:.4}/{:.4} ms",
                timings[500], timings[990]
            );
        }
    }
}
