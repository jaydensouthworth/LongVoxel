//! One horizontal move among stationary discs. Useful for a controlled
//! character in a crowd where the other walkers decide at a lower rate.
//! Heights, collision layers and how to combine the radii are caller policy.
use glam::DVec2;

struct Plane {
    normal: DVec2,
    gap: f64,
}

/// Reusable scratch for a move. Only the neighbours reachable within
/// a step have to be retained.
#[derive(Default)]
pub struct DiscMotion {
    planes: Vec<Plane>,
}

impl DiscMotion {
    /// Clip a requested displacement to supporting planes of nearby
    /// circles. Supply offsets from the start of the move to each centre
    /// and a positive combined radius, in the same units as the move.
    /// Leave overlaps freely but do not move deeper into them. Coincident
    /// centres have no privileged escape direction.
    ///
    /// The feasible set includes zero. A glancing move entirely clear of
    /// all circles is preserved. A blocked move can slide, but no part of
    /// the returned straight segment can go through a circle.
    pub fn slide(
        &mut self,
        wanted: DVec2,
        obstacles: impl IntoIterator<Item = (DVec2, f64)>,
    ) -> DVec2 {
        self.planes.clear();
        let step = wanted.length();
        if step <= 1e-12 {
            return DVec2::ZERO;
        }
        let direction = wanted / step;
        let mut motion = wanted;
        for (to, radius) in obstacles {
            let d2 = to.length_squared();
            if d2 >= (radius + step).powi(2) || d2 < 1e-22 || radius <= 0. {
                continue;
            }
            // When the original segment passes beside a circle, support
            // it at the closest point. Otherwise face it from the start,
            // keeping the full tangent available to a sidestep.
            let nearest = to - direction * to.dot(direction).clamp(0., step);
            let normal = if nearest.length_squared() > radius * radius {
                nearest.normalize()
            } else {
                to / d2.sqrt()
            };
            let gap = (to.dot(normal) - radius).max(0.);
            if gap >= step {
                continue;
            }
            if motion.dot(normal) > gap {
                // Adding a violated constraint puts the new closest
                // point on its boundary. Intersect that line with every
                // earlier half-plane and project on the remaining span.
                let on = normal * gap;
                let along = normal.perp();
                let mut span = -step..step;
                for p in &self.planes {
                    let slope = along.dot(p.normal);
                    let distance = p.gap - on.dot(p.normal);
                    if slope > 1e-12 {
                        span.end = span.end.min(distance / slope);
                    } else if slope < -1e-12 {
                        span.start = span.start.max(distance / slope);
                    } else if distance < -1e-12 {
                        return DVec2::ZERO;
                    }
                }
                if span.start > span.end {
                    return DVec2::ZERO;
                }
                motion = on + along * wanted.dot(along).clamp(span.start, span.end);
            }
            self.planes.push(Plane { normal, gap });
        }
        motion
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use glam::dvec2;
    #[test]
    fn stop_at_a_shoulder_or_leave_at_a_tangent() {
        let mut d = DiscMotion::default();
        let block = [(dvec2(0.73, 0.), 0.52)];
        assert!(d
            .slide(dvec2(1., 0.065), block)
            .abs_diff_eq(dvec2(0.21, 0.065), 1e-12));
        let clear = dvec2(1., 1.1);
        assert_eq!(d.slide(clear, block), clear);
        let near = [(dvec2(0.32, 0.), 0.52)];
        assert_eq!(d.slide(-DVec2::X, near), -DVec2::X);
        assert_eq!(d.slide(DVec2::Y, near), DVec2::Y);
        assert_eq!(d.slide(DVec2::X, near), DVec2::ZERO);
    }
    #[test]
    fn a_corner_never_sends_you_through_the_other_person() {
        let mut d = DiscMotion::default();
        let mut group = [
            (dvec2(0.47, 0.2), 0.49),
            (dvec2(0.45, -0.24), 0.48),
            (dvec2(-0.14, 0.58), 0.59),
            (dvec2(-1.12, 0.5), 0.44),
        ];
        for j in 1..4096 {
            let v = DVec2::from_angle(j as f64 * 0.13) * (0.05 + ((j * 7) % 29) as f64 * 0.13);
            let a = d.slide(v, group);
            group.reverse();
            let b = d.slide(v, group);
            assert!(a.abs_diff_eq(b, 1e-9));
            assert!(a.length() <= v.length() + 1e-10);
            for (p, r) in group {
                let t = p.dot(a) / a.length_squared().max(1e-30);
                let nearest = (p - a * t.clamp(0., 1.)).length();
                assert!(nearest >= r.min(p.length()) - 1e-10);
            }
        }
    }
}
