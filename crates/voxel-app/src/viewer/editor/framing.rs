use super::*;

/// A hierarchy root often has no geometry of its own. Walk its branch
/// once per changed pose, without scanning any unrelated siblings.
#[derive(Default)]
pub(super) struct Branch {
    stamp: Option<(Id, u64, usize, crate::animation::PoseStamp)>,
    bounds: Option<Bounds>,
}

impl Branch {
    pub(super) fn bounds(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        root: usize,
    ) -> Result<Option<Bounds>> {
        let stage = scene.stage();
        let stamp = (
            stage.id(root),
            scene.inspection_revision(),
            live.map_or(0, Live::editor_snapshot_id),
            live.map_or_else(Default::default, |l| l.animation.editor_pose()),
        );
        if self.stamp != Some(stamp) {
            let mut combined: Option<Bounds> = None;
            let mut stack = stage.child_rows(Some(root)).to_vec();
            while let Some(row) = stack.pop() {
                if !stage.in_use(row) {
                    continue;
                }
                let id = stage.id(row);
                let parts = &stage.entities()[row].parts;
                let drawn = if parts.get("Placed").is_some() {
                    scene.placed_bounds(id)?
                } else if parts.get("Animated").is_some() || parts.get("MeshActor").is_some() {
                    live.and_then(|l| l.animation.bounds(id))
                } else if parts.get("Formation").is_some() {
                    live.and_then(|l| l.animation.formations.bounds(id))
                } else if parts.get("Body").is_some() {
                    live.and_then(|l| l.editor_authored_body(id))
                        .map(|(_, bounds, _)| bounds)
                } else {
                    None
                };
                if let Some(b) = drawn {
                    combined = Some(combined.map_or(b, |a| a.with(b)));
                }
                stack.extend_from_slice(stage.child_rows(Some(row)));
            }
            self.stamp = Some(stamp);
            self.bounds = combined;
        }
        Ok(self.bounds)
    }
}

impl Editor {
    pub fn focus_point(&self) -> Option<DVec3> {
        let selected = self.selected.as_ref()?;
        Some(
            self.group.bounds.or(selected.bounds)
                .map(|b| (DVec3::from(b.lo) + DVec3::from(b.hi)) * 0.5)
                .unwrap_or_else(|| selected.transform.at.into()),
        )
    }

    pub fn frame_selection(&self, camera: &Camera, shown: vk::Rect2D) -> Option<DVec3> {
        let selected = self.selected.as_ref()?;
        if self.drag.is_some() || self.palette.is_some() {
            return None;
        }
        let bounds = self.group.bounds.or(selected.bounds)
            .unwrap_or_else(|| Bounds::about(selected.transform.at, 0.5, 0.5, 0.5));
        let view = area(shown);
        let panel = self.picture.as_ref()?.rect(view);
        frame_bounds(camera, view, panel, bounds)
    }
}

// Fit all eight corners next to or below the inspector. Keep the current
// viewing direction and pick the closer of the two camera positions.
fn frame_bounds(camera: &Camera, view: Rect, panel: Rect, bounds: Bounds) -> Option<DVec3> {
    let lo = DVec3::from_array(bounds.lo);
    let hi = DVec3::from_array(bounds.hi);
    let centre = (lo + hi) * 0.5;
    let basis = camera.basis();
    let right = basis.x_axis.as_dvec3();
    let up = basis.y_axis.as_dvec3();
    let forward = basis.z_axis.as_dvec3();
    let (x_end, y_end) = view.end();
    let (panel_right, panel_bottom) = panel.end();
    let windows = [
        [panel_right, view.y, x_end, y_end],
        [view.x, panel_bottom, x_end, y_end],
    ];
    let slope = (f64::from(camera.fov_y) * 0.5).tan() * 2. / f64::from(view.h);
    let x_slope = |x| (f64::from(x - view.x) - f64::from(view.w) * 0.5) * slope;
    let y_slope = |y| (f64::from(view.h) * 0.5 - f64::from(y - view.y)) * slope;
    windows
        .into_iter()
        .filter_map(|[x0, y0, x1, y1]| {
            if x1 - x0 < 24 || y1 - y0 < 24 {
                return None;
            }
            let (cx, cy) = (
                (x_slope(x0) + x_slope(x1)) * 0.5,
                (y_slope(y0) + y_slope(y1)) * 0.5,
            );
            let (half_w, half_h) = (
                0.40 * (x_slope(x1) - x_slope(x0)),
                0.40 * (y_slope(y0) - y_slope(y1)),
            );
            let mut distance = 0.0f64;
            for i in 0..8 {
                let rel = DVec3::new(
                    if i & 1 == 0 { lo.x } else { hi.x },
                    if i & 2 == 0 { lo.y } else { hi.y },
                    if i & 4 == 0 { lo.z } else { hi.z },
                ) - centre;
                let (x, y, z) = (rel.dot(right), rel.dot(up), rel.dot(forward));
                // At depth d+z the corner must lie inside each padded screen edge.
                distance = distance
                    .max((x - cx * z).abs() / half_w - z)
                    .max((y - cy * z).abs() / half_h - z)
                    .max(0.25 - z);
            }
            Some((
                distance,
                centre - (forward + right * cx + up * cy) * distance,
            ))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, eye)| eye)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_the_entire_signed_distant_selection_clear_of_the_inspector() {
        for x in [-2_000_000., 2_000_000.] {
            let bounds = Bounds::about([x + 0.03125, 50., -x], 1.25, 2., 10.);
            for (w, h) in [(1280, 720), (540, 960)] {
                let view = Rect { x: 10, y: 40, w, h };
                let panel = Rect {
                    x: 24,
                    y: 54,
                    w: 374,
                    h: 247,
                };
                let mut camera = Camera {
                    pos: DVec3::ZERO,
                    yaw: 0.61,
                    pitch: -0.18,
                    fov_y: 50f32.to_radians(),
                };
                camera.pos = frame_bounds(&camera, view, panel, bounds).unwrap();
                let screen = screen_bounds(&camera, view, bounds).unwrap();
                assert!(!screen.overlaps(panel));
                assert!(screen.x > view.x && screen.y > view.y);
                assert!(screen.end().0 < view.end().0 && screen.end().1 < view.end().1);
                assert!(screen.h > 200);
            }
        }
    }
}
