//! Continuous, axis-aligned gameplay collision against the true solid voxels.
//! Position, extents and displacement are expressed in world metres.
use crate::voxels::WorldVoxels;
use crate::VOXEL_M;
use anyhow::{ensure, Result};
use glam::DVec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SweepHit {
    /// Fraction of this displacement completed at contact (including 0 or 1).
    pub fraction: f64,
    /// Outward axis normals. An edge or corner may contribute several.
    pub normal: [i8; 3],
    /// The box already overlapped solid material before this sweep.
    pub inside: bool,
}

fn span(centre: DVec3, half: DVec3) -> ([i64; 3], [i64; 3]) {
    (
        (centre - half).floor().as_i64vec3().to_array(),
        ((centre + half).ceil().as_i64vec3() - glam::I64Vec3::ONE).to_array(),
    )
}

/// Test the first occupied voxel face crossed by any leading box face.
///
/// Intersection uses positive volume. A box touching a surface may move
/// tangentially or leave it. The starting signed cell is kept separately so
/// the floating-point plane arithmetic stays local to the cast.
pub fn sweep_box(
    world: &mut WorldVoxels,
    centre_m: DVec3,
    half_m: DVec3,
    motion_m: DVec3,
) -> Result<Option<SweepHit>> {
    let unit = f64::from(VOXEL_M);
    ensure!(
        centre_m.is_finite()
            && half_m.is_finite()
            && motion_m.is_finite()
            && half_m.min_element() > 0.,
        "a voxel sweep requires a finite box of positive size and a finite displacement"
    );
    let start = centre_m / unit;
    let half = half_m / unit;
    let delta = motion_m / unit;
    // Beyond this range adjacent metre-space doubles cannot represent every
    // voxel plane, even before converting to the signed integer grid.
    ensure!(
        (start.abs() + half + delta.abs()).max_element() < (1u64 << 52) as f64,
        "voxel sweep outside the exact signed cell range"
    );
    let origin = start.floor().as_i64vec3().to_array();
    let centre = start - start.floor();
    let occupied = |world: &mut WorldVoxels, lo: [i64; 3], hi: [i64; 3]| {
        world.any_solid(
            [0, 1, 2].map(|a| origin[a] + lo[a]),
            [0, 1, 2].map(|a| origin[a] + hi[a]),
        )
    };
    let (lo, hi) = span(centre, half);
    if occupied(world, lo, hi) {
        return Ok(Some(SweepHit {
            fraction: 0.,
            normal: [0; 3],
            inside: true,
        }));
    }
    let step = delta.to_array().map(|v| {
        if v > 0. {
            1i64
        } else if v < 0. {
            -1
        } else {
            0
        }
    });
    let face = [0, 1, 2].map(|a| centre[a] + step[a] as f64 * half[a]);
    let mut plane = [0, 1, 2].map(|a| {
        if step[a] > 0 {
            face[a].ceil() as i64
        } else {
            face[a].floor() as i64
        }
    });
    loop {
        let times = [0, 1, 2].map(|a| {
            if step[a] == 0 {
                f64::INFINITY
            } else {
                (plane[a] as f64 - face[a]) / delta[a]
            }
        });
        let t = times.into_iter().fold(f64::INFINITY, f64::min);
        if t > 1. {
            return Ok(None);
        }
        let crossing = times.map(|time| (time - t).abs() <= 8. * f64::EPSILON * t.abs().max(1.));
        let (lo, hi) = span(centre + delta * t, half);
        let entered = [0, 1, 2].map(|a| plane[a] - i64::from(step[a] < 0));
        let mut hit = [0i8; 3];
        for corners in [false, true] {
            for a in 0..3 {
                if !crossing[a] {
                    continue;
                }
                let (mut low, mut high) = (lo, hi);
                for b in 0..3 {
                    if b == a {
                        low[b] = entered[b];
                        high[b] = entered[b];
                    } else if crossing[b] {
                        // Use the exact simultaneous plane. The first pass checks
                        // the open face. The second also accepts a corner-only hit.
                        if step[b] > 0 {
                            high[b] = plane[b] - i64::from(!corners);
                        } else {
                            low[b] = plane[b] - i64::from(corners);
                        }
                    }
                }
                if occupied(world, low, high) {
                    hit[a] = -step[a] as i8;
                }
            }
            if hit != [0; 3] {
                return Ok(Some(SweepHit {
                    fraction: t.max(0.),
                    normal: hit,
                    inside: false,
                }));
            }
            if crossing.iter().filter(|&&v| v).count() < 2 {
                break;
            }
        }
        for a in 0..3 {
            if crossing[a] {
                plane[a] += step[a];
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MoveResult {
    pub centre_m: DVec3,
    pub floor: bool,
    pub ceiling: bool,
    pub blocked: [bool; 3],
    pub inside: bool,
}

/// Advance as far as possible, then slide the remaining motion along any
/// contacted faces. At most three distinct axes can be clipped.
pub fn move_box(
    world: &mut WorldVoxels,
    centre_m: DVec3,
    half_m: DVec3,
    mut motion_m: DVec3,
) -> Result<MoveResult> {
    let mut result = MoveResult {
        centre_m,
        ..Default::default()
    };
    for _ in 0..3 {
        let Some(hit) = sweep_box(world, result.centre_m, half_m, motion_m)? else {
            result.centre_m += motion_m;
            break;
        };
        if hit.inside {
            result.inside = true;
            break;
        }
        result.centre_m += motion_m * hit.fraction;
        motion_m *= 1. - hit.fraction;
        for (a, &normal) in hit.normal.iter().enumerate() {
            if normal == 0 {
                continue;
            }
            // Snap the contacted face back to its integer grid plane. This
            // also avoids entering it by one rounding bit on the next sweep.
            let normal = f64::from(normal);
            let unit = f64::from(VOXEL_M);
            let plane = ((result.centre_m[a] - normal * half_m[a]) / unit).round() * unit;
            let mut snapped = plane + normal * half_m[a];
            // A non-binary half-extent at a distant plane can round the
            // centre slightly into the wall. Choose the exterior neighbour.
            if normal * (snapped - plane) < half_m[a] {
                snapped = if normal > 0. {
                    snapped.next_up()
                } else {
                    snapped.next_down()
                };
            }
            result.centre_m[a] = snapped;
            result.blocked[a] = true;
            motion_m[a] = 0.;
        }
        result.floor |= hit.normal[1] > 0;
        result.ceiling |= hit.normal[1] < 0;
        if motion_m == DVec3::ZERO {
            break;
        }
    }
    Ok(result)
}

#[derive(Clone, Copy, Debug)]
pub struct Character {
    pub centre_m: DVec3,
    pub half_m: DVec3,
    pub vertical_speed: f64,
    pub grounded: bool,
}

impl Character {
    /// A 0.625 m wide, 1.75 m high player. The eye is 1.625 m above the feet.
    pub fn from_eye(eye: DVec3) -> Self {
        Self {
            centre_m: eye - DVec3::Y * 0.75,
            half_m: DVec3::new(0.3125, 0.875, 0.3125),
            vertical_speed: 0.,
            grounded: false,
        }
    }

    pub fn eye(&self) -> DVec3 {
        self.centre_m + DVec3::Y * 0.75
    }

    /// Walk at the supplied horizontal velocity. A jump is a press event.
    pub fn step(
        &mut self,
        world: &mut WorldVoxels,
        horizontal_m_s: DVec3,
        jump: bool,
        gravity: f64,
        dt: f64,
    ) -> Result<MoveResult> {
        ensure!(
            dt.is_finite() && dt > 0. && gravity.is_finite() && gravity <= 0.,
            "invalid character timestep or gravity"
        );
        let vy = if self.grounded && jump {
            5.
        } else {
            self.vertical_speed
        };
        let end_vy = vy + gravity * dt;
        let motion = DVec3::new(horizontal_m_s.x, (vy + end_vy) * 0.5, horizontal_m_s.z) * dt;
        let result = move_box(world, self.centre_m, self.half_m, motion)?;
        self.centre_m = result.centre_m;
        self.vertical_speed = if result.floor || result.ceiling || result.inside {
            0.
        } else {
            end_vy
        };
        self.grounded = result.floor;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxels::Phase;
    use std::sync::Arc;
    use voxel_engine::edit::Edited;
    use voxel_engine::source::{RegionClass, VoxelSource};

    struct Air;
    impl VoxelSource for Air {
        fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
            RegionClass::Empty
        }
        fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
            0
        }
    }

    fn world() -> (Arc<Edited>, WorldVoxels) {
        let edited = Arc::new(Edited::new(Arc::new(Air)));
        let mut phase = [Phase::Solid; 256];
        phase[0] = Phase::Nothing;
        phase[2] = Phase::Liquid;
        phase[3] = Phase::Nothing;
        (edited.clone(), WorldVoxels::new(edited, phase))
    }

    #[test]
    fn swept_body_stops_at_the_first_true_solid_in_both_signed_directions() {
        let u = f64::from(VOXEL_M);
        for sign in [-1, 1] {
            let base = sign * 3_276_800;
            let (edited, mut world) = world();
            edited.edit(|e| {
                for (distance, material) in [(4, 2), (7, 3), (160, 1)] {
                    e.set([base + sign * distance, 0, 0], material);
                }
            });
            let centre = DVec3::new(base as f64 + 0.5, 0.5, 0.5) * u;
            let half = DVec3::splat(0.25 * u);
            let motion = DVec3::X * (sign as f64 * 100.);
            let hit = sweep_box(&mut world, centre, half, motion)
                .unwrap()
                .unwrap();
            assert!(!hit.inside);
            assert_eq!(hit.normal, [-(sign as i8), 0, 0]);
            assert!((hit.fraction - 159.25 * u / 100.).abs() < 1e-12);
            let result = move_box(&mut world, centre, half, motion).unwrap();
            assert_eq!(
                result.centre_m,
                centre + DVec3::X * (sign as f64 * 159.25 * u)
            );
            let solid = [base + sign * 160, 0, 0];
            edited.edit(|e| e.set(solid, 0));
            world.forget(solid, solid);
            assert!(sweep_box(&mut world, centre, half, motion)
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn diagonal_walk_slides_along_a_wall_and_clips_both_faces_in_a_corner() {
        let (edited, mut world) = world();
        let u = f64::from(VOXEL_M);
        let half = DVec3::splat(0.5 * u);
        let start = DVec3::splat(0.5 * u);
        for corner in [false, true] {
            edited.edit(|e| {
                for i in 0..32 {
                    e.set([4, 0, i], 1);
                    if corner {
                        e.set([i, 0, 4], 1);
                    }
                }
            });
            world.clear();
            let hit = move_box(&mut world, start, half, DVec3::new(8., 0., 8.) * u).unwrap();
            assert!(!hit.inside);
            assert_eq!(
                hit.centre_m,
                DVec3::new(3.5, 0.5, if corner { 3.5 } else { 8.5 }) * u
            );
            assert_eq!(hit.blocked, [true, false, corner]);
        }
        let inside = sweep_box(&mut world, DVec3::new(4.5, 0.5, 0.5) * u, half, DVec3::ZERO)
            .unwrap()
            .unwrap();
        assert!(inside.inside);
    }

    #[test]
    fn oblique_sweeps_match_independent_ray_intervals_for_sparse_cells() {
        let cells = [
            [-3, 1, 2],
            [-1, -2, 0],
            [0, 0, 0],
            [1, 1, 1],
            [3, 2, -4],
            [-4, 2, -2],
            [2, -4, 2],
        ];
        let (edits, mut world) = world();
        edits.edit(|e| {
            for p in cells {
                e.set(p, 1);
            }
        });
        let mut state = 931u32;
        let mut random = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(state) / f64::from(u32::MAX)
        };
        let u = f64::from(VOXEL_M);
        for _ in 0..1000 {
            let start = DVec3::from_array([0, 1, 2].map(|_| 12. * random() - 6.));
            let delta = DVec3::from_array([0, 1, 2].map(|_| 20. * random() - 10.));
            let half = DVec3::from_array([0, 1, 2].map(|_| 0.01 + 1.4 * random()));
            let mut expected: Option<f64> = None;
            for p in cells {
                let mut enter = f64::NEG_INFINITY;
                let mut exit = f64::INFINITY;
                for a in 0..3 {
                    let lo = (p[a] as f64 - half[a] - start[a]) / delta[a];
                    let hi = (p[a] as f64 + 1. + half[a] - start[a]) / delta[a];
                    enter = enter.max(lo.min(hi));
                    exit = exit.min(lo.max(hi));
                }
                if exit > enter.max(0.) && enter <= 1. {
                    expected = Some(expected.unwrap_or(1.).min(enter.max(0.)));
                }
            }
            let actual = sweep_box(&mut world, start * u, half * u, delta * u)
                .unwrap()
                .map(|h| h.fraction);
            if let (Some(a), Some(b)) = (actual, expected) {
                assert!((a - b).abs() < 1e-12);
            } else {
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn a_decimal_half_extent_at_distant_planes_can_slide_after_contact() {
        let (edits, mut world) = world();
        let u = f64::from(VOXEL_M);
        for sign in [-1, 1] {
            let x = sign * 16_384_001;
            edits.edit(|e| {
                for y in 0..8 {
                    for z in -8..24 {
                        e.set([x, y, z], 1);
                    }
                }
            });
            world.clear();
            let centre = DVec3::new(x as f64 * u - sign as f64 * 5., 0.25, 0.);
            let half = DVec3::splat(0.3);
            let result = move_box(
                &mut world,
                centre,
                half,
                DVec3::new(sign as f64 * 10., 0., 0.23),
            )
            .unwrap();
            assert_eq!(result.blocked, [true, false, false]);
            assert!(!result.inside);
            assert!((result.centre_m.z - 0.23).abs() < 1e-12);
            assert!(
                sweep_box(&mut world, result.centre_m, half, DVec3::Z * 0.23)
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn gravity_jump_ceiling_and_landing_agree_with_the_voxel_faces() {
        let (edited, mut world) = world();
        edited.edit(|e| {
            for y in [-1, 34] {
                for x in -8..8 {
                    for z in -8..8 {
                        e.set([x, y, z], 1);
                    }
                }
            }
        });
        let mut c = Character::from_eye(DVec3::Y * 1.625);
        let step = |c: &mut Character, w: &mut WorldVoxels, jump| {
            c.step(w, DVec3::ZERO, jump, -9.81, 1. / 250.).unwrap()
        };
        assert!(step(&mut c, &mut world, false).floor);
        assert!(!step(&mut c, &mut world, true).floor);
        let mut ceiling = false;
        for _ in 0..600 {
            let r = step(&mut c, &mut world, false);
            if r.ceiling {
                ceiling = true;
                assert_eq!(c.centre_m.y + c.half_m.y, 34. * f64::from(VOXEL_M));
            }
            if r.floor {
                break;
            }
        }
        assert!(ceiling && c.grounded);
        assert_eq!(c.eye(), DVec3::Y * 1.625);
    }
}
