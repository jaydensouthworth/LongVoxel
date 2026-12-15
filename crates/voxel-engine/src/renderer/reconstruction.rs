//! Keep small rotations from filtering the world image again every frame.
//!
//! Depth, sight rays, actors and overlays stay on the camera's pixel grid.
//! Only colour history has an offset, which the display pass removes once.

use super::FrameParams;
use glam::{DVec2, DVec3};

#[derive(Default)]
pub(super) struct Reconstruction {
    pub(super) enabled: bool,
    shift: DVec2,
}

impl Reconstruction {
    pub(super) fn write(&mut self, fp: &mut FrameParams) {
        // A cut or resize invalidates both images, even when the lens is identical.
        let old = if fp.misc[0] == 0. {
            DVec2::ZERO
        } else {
            self.shift
        };
        self.shift = if self.enabled
            && fp.misc[0] > 0.
            && fp.misc2[3] == 2.
            && fp.misc3[1] == 0.
            && fp.misc[3] == 0.
            && fp.prev_up[3] == fp.params[0]
        {
            pan(fp, old)
        } else {
            DVec2::ZERO
        };

        // On a stop, a rate change or disabling the display pass the previous
        // image still needs one last shift back to pixel centres.
        fp.color_shift = [pack(self.shift), pack(old)];
    }
}

fn pan(fp: &FrameParams, old: DVec2) -> DVec2 {
    // Project the new optical axis in the previous camera. This component
    // of optical flow is the same for any depth. Use the actual viewport
    // aspect, which can differ from the internal image's aspect.
    let xyz = |v: [f32; 4]| DVec3::new(v[0] as f64, v[1] as f64, v[2] as f64);
    let d = xyz(fp.forward);
    let z = d.dot(xyz(fp.prev_forward));
    if z <= 0.9 {
        return DVec2::ZERO;
    }
    let [tan, aspect, width, height] = fp.params.map(f64::from);
    let movement = DVec2::new(
        d.dot(xyz(fp.prev_right)) * width / aspect,
        -d.dot(xyz(fp.prev_up)) * height,
    ) * (0.5 / (tan * z));
    // Ignore round-off of a single-precision camera basis during translation.
    if movement.length_squared() <= 1e-6 {
        return DVec2::ZERO;
    }

    // For p at the centre, p + movement + shift - old is now an integer
    // displacement from p. Keep the residual in double precision between
    // frames so repeated slow turns don't build up quantisation error.
    let residual = old - movement;
    residual - residual.round()
}

fn pack(v: DVec2) -> u32 {
    let snorm = |x: f64| (x * i16::MAX as f64).round() as i16 as u16 as u32;
    snorm(v.x) | (snorm(v.y) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;

    fn frame(dx: f64, dy: f64) -> FrameParams {
        let mut fp = FrameParams::zeroed();
        fp.misc[0] = 1.;
        fp.misc2[3] = 2.;
        fp.params = [0.5, 2., 2463., 1388.];
        fp.prev_up = [0., 1., 0., 0.5];
        fp.prev_forward = [1., 0., 0., 0.];
        fp.prev_right = [0., 0., 1., 0.];
        fp.forward = DVec3::new(1., -dy / 1388., dx * 2. / 2463.)
            .normalize()
            .as_vec3()
            .extend(0.)
            .to_array();
        fp
    }

    fn offset(word: u32) -> DVec2 {
        DVec2::new(word as i16 as f64, (word >> 16) as i16 as f64) / i16::MAX as f64
    }

    #[test]
    fn quarter_rate_pans_keep_integral_history_motion() {
        let mut filter = Reconstruction {
            enabled: true,
            ..Default::default()
        };
        let mut last = 0;
        for v in [DVec2::new(0.018, -0.26), DVec2::new(-1.17, 0.84)] {
            let mut fp = frame(v.x, v.y);
            for _ in 0..1024 {
                filter.write(&mut fp);
                let [now, old] = fp.color_shift;
                assert_eq!(old, last);
                let shift = offset(now);
                assert!(shift.abs().max_element() < 0.501);
                let displacement = v + shift - offset(old);
                assert!((displacement - displacement.round()).abs().max_element() < 0.00004);
                last = now;
            }
        }
    }

    #[test]
    fn return_to_centres_once_on_stop_lens_or_rate_change_and_immediately_on_cut() {
        let mut filter = Reconstruction {
            enabled: true,
            ..Default::default()
        };
        for event in 0..6 {
            filter.enabled = true;
            let mut fp = frame(0.31, -0.23);
            filter.write(&mut fp);
            let last = fp.color_shift[0];
            assert_ne!(last, 0);
            match event {
                0 => fp.misc3[1] = 1.,
                1 => fp.params[0] = 0.4,
                2 => fp.misc2[3] = 3.,
                3 => filter.enabled = false,
                4 => fp = frame(0., 0.),
                _ => fp.misc[0] = 0.,
            }
            filter.write(&mut fp);
            assert_eq!(fp.color_shift, [0, if event == 5 { 0 } else { last }]);
            filter.write(&mut fp);
            assert_eq!(fp.color_shift, [0, 0]);
        }
    }
}
