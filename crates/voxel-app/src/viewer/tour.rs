use glam::DVec3;
use voxel_engine::types::Camera;
use voxel_scene::kinds::TourStop;

/// Write the view at this time and identify the stop for the window title.
pub(super) fn sample(
    stops: &[TourStop],
    elapsed: f64,
    ground: &dyn Fn(f64, f64) -> f64,
    camera: &mut Camera,
) -> Option<(usize, bool)> {
    let pose = |s: &TourStop, t: f64| {
        let yaw = s.yaw_deg.to_radians();
        let (sin, cos) = yaw.sin_cos();
        let heading = DVec3::new(f64::from(cos), 0.0, f64::from(sin));
        let mut pos = DVec3::from_array(s.pos) + heading * (f64::from(s.walk_m_s) * t);
        if s.on_foot && t != 0.0 && s.walk_m_s != 0.0 {
            let height = s.pos[1] - ground(s.pos[0], s.pos[2]);
            pos.y = ground(pos.x, pos.z) + height;
        }
        (pos, yaw + s.turn_deg_s.to_radians() * t as f32, s.pitch_deg.to_radians())
    };
    let mut from = pose(stops.first()?, 0.0);
    let mut t = elapsed;
    for (i, stop) in stops.iter().enumerate() {
        let to = pose(stop, 0.0);
        let travel = if i == 0 { 0.0 } else { (to.0.distance(from.0) / 60.0).clamp(3.0, 14.0) };
        if t < travel {
            let u = t / travel;
            let e = u * u * (3.0 - 2.0 * u);
            let mut p = from.0.lerp(to.0, e);
            let floor = ground(p.x, p.z) + 4.0 + 30.0 * (4.0 * u * (1.0 - u));
            p.y = p.y.max(floor.min(from.0.y.max(to.0.y) + 60.0)).max(from.0.y.min(to.0.y));
            let turn = (to.1 - from.1 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            camera.pos = p;
            camera.yaw = from.1 + turn * e as f32;
            camera.pitch = from.2 + (to.2 - from.2) * e as f32;
            return Some((i, true));
        }
        t -= travel;
        if t < f64::from(stop.stay_s) {
            (camera.pos, camera.yaw, camera.pitch) = pose(stop, t);
            return Some((i, false));
        }
        t -= f64::from(stop.stay_s);
        from = pose(stop, f64::from(stop.stay_s));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walking_and_flying_a_tour_preserve_fractional_world_positions() {
        for offset in [-2_000_000.0, 2_000_000.0] {
            let start = DVec3::new(offset + 0.03125, 80.03125, -offset - 0.09375);
            let mut stop = TourStop {
                caption: String::new(), pos: start.to_array(), yaw_deg: 0.0, pitch_deg: -12.0,
                stay_s: 1.0, walk_m_s: 0.125, turn_deg_s: 5.0, on_foot: true,
            };
            let mut stops = vec![stop.clone()];
            stop.pos[0] += 5.0;
            stop.walk_m_s = 0.0;
            stops.push(stop);
            let ground = |x: f64, _: f64| (x - start.x) * 0.5;
            let mut cam = Camera { pos: DVec3::ZERO, yaw: 0.0, pitch: 0.0, fov_y: 1.0 };
            assert_eq!(sample(&stops, 0.25, &ground, &mut cam), Some((0, false)));
            assert_eq!(cam.pos, start + DVec3::new(0.03125, 0.015625, 0.0));
            assert_eq!(sample(&stops, 2.5, &ground, &mut cam), Some((1, true)));
            assert_eq!(cam.pos, start + DVec3::new(2.5625, 0.03125, 0.0));
            assert_eq!(sample(&stops, 4.0, &ground, &mut cam), Some((1, false)));
            assert_eq!(cam.pos.to_array(), stops[1].pos);
            assert_eq!(sample(&stops, 5.0, &ground, &mut cam), None);
        }
    }
}
