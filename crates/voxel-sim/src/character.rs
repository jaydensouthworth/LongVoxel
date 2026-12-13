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

/// Vertical response for a walking camera or a shoulder camera's pivot.
/// Keeps the controller and the horizontal position exact. Only grounded
/// changes within the character's step height drive the spring.
#[derive(Clone, Copy, Debug, Default)]
pub struct StepCamera {
    last_floor: Option<f64>,
    offset: f64,
    speed: f64,
}

impl StepCamera {
    /// Discard the previous floor after a cut or teleport.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Follow the player's eye. At one response time the lens has moved
    /// 26% of the way up a new step, at four it has moved 91%. Zero
    /// disables smoothing. A descent under a lintel checks headroom.
    pub fn follow(
        &mut self,
        world: &mut WorldVoxels,
        body: &Character,
        probe_half_m: f64,
        response_s: f64,
        dt_s: f64,
    ) -> Result<DVec3> {
        ensure!(
            response_s.is_finite() && response_s >= 0. && dt_s.is_finite() && dt_s >= 0.,
            "invalid step camera timing"
        );
        let eye = body.eye();
        let up = eye.y - body.centre_m.y;
        ensure!(
            probe_half_m > 0.
                && probe_half_m <= body.half_m.min_element()
                && up.abs() + probe_half_m <= body.half_m.y,
            "camera probe must fit inside the character at rest"
        );
        let floor = body.grounded.then_some(eye.y);
        if let (Some(now), Some(last)) = (floor, self.last_floor) {
            if (now - last).abs() <= body.max_step_m + 1e-7 {
                self.offset += last - now;
            } else {
                self.reset();
            }
        }
        self.last_floor = floor;
        if response_s < 1e-6 || (self.offset.abs() < 1e-6 && self.speed.abs() < 1e-5) {
            self.offset = 0.;
            self.speed = 0.;
            return Ok(eye);
        }
        // Exact critically damped response, including velocity carried
        // from the previous tread. Limit the lag on long, fast flights.
        let decay = (-dt_s / response_s).exp();
        let rate = self.speed + self.offset / response_s;
        let next = (self.offset + rate * dt_s) * decay;
        self.speed = (self.speed - rate * (dt_s / response_s)) * decay;
        let limit = (1.5 * body.max_step_m).max(0.).min(body.half_m.y * 0.5);
        self.offset = next.clamp(-limit, limit);
        if (up + self.offset).abs() + probe_half_m > body.half_m.y {
            if let Some(hit) = sweep_box(
                world,
                eye,
                DVec3::splat(probe_half_m),
                DVec3::Y * self.offset,
            )? {
                let safe = (self.offset.abs() * hit.fraction - f64::from(VOXEL_M) / 32.).max(0.);
                self.offset = self.offset.signum() * safe;
                self.speed = 0.;
            }
        }
        Ok(eye + DVec3::Y * self.offset)
    }
}

/// Camera boom that retracts on contact and eases out into free space.
/// Only the length has inertia. The pivot and direction follow the target
/// exactly, so turning a corner cannot swing the lens through a wall.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpringArm {
    length_m: Option<f64>,
}

impl SpringArm {
    /// Snap to the next safe offset, for example after a scene change.
    pub fn reset(&mut self) {
        self.length_m = None;
    }

    /// Sweep a cubic camera probe from a clear pivot to the requested offset.
    /// Returns a position in world metres. A blocked pivot collapses the arm.
    /// Shortening takes effect immediately, even with time paused. Set the
    /// extension half-life to zero for a rigid arm.
    pub fn follow(
        &mut self,
        world: &mut WorldVoxels,
        pivot_m: DVec3,
        offset_m: DVec3,
        probe_half_m: f64,
        half_life_s: f64,
        dt_s: f64,
    ) -> Result<DVec3> {
        ensure!(
            half_life_s.is_finite() && half_life_s >= 0. && dt_s.is_finite() && dt_s >= 0.,
            "invalid spring arm timing"
        );
        let hit = sweep_box(world, pivot_m, DVec3::splat(probe_half_m), offset_m)?;
        let requested = offset_m.length();
        // Leave a small rounding margin at the plane, including for a
        // non-binary probe size far from the world origin.
        let safe = hit.map_or(requested, |h| {
            (h.fraction * requested - f64::from(VOXEL_M) / 32.).max(0.)
        });
        let length = match self.length_m {
            Some(old) if old < safe && half_life_s > 0. => {
                safe - (safe - old) * (-dt_s / half_life_s).exp2()
            }
            _ => safe,
        };
        self.length_m = Some(length);
        if length == 0. {
            Ok(pivot_m)
        } else {
            Ok(pivot_m + offset_m * (length / requested))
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

fn centre_on_plane(plane: f64, normal: f64, half: f64) -> f64 {
    let snapped = plane + normal * half;
    // A non-binary half-extent at a distant plane can round the centre
    // slightly into the wall. Choose the exterior neighbour.
    if normal * (snapped - plane) >= half {
        snapped
    } else if normal > 0. {
        snapped.next_up()
    } else {
        snapped.next_down()
    }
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
            result.centre_m[a] = centre_on_plane(plane, normal, half_m[a]);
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

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Character {
    pub centre_m: DVec3,
    pub half_m: DVec3,
    pub vertical_speed: f64,
    pub grounded: bool,
    /// Maximum height of a grounded step up or down, in metres. Zero disables automatic steps.
    pub max_step_m: f64,
}

impl Character {
    pub const DEFAULT_STEP_M: f64 = 0.25;
    /// A 0.625 m wide, 1.75 m high player. The eye is 1.625 m above the feet.
    pub fn from_eye(eye: DVec3) -> Self {
        Self {
            centre_m: eye - DVec3::Y * 0.75,
            half_m: DVec3::new(0.3125, 0.875, 0.3125),
            vertical_speed: 0.,
            grounded: false,
            max_step_m: Self::DEFAULT_STEP_M,
        }
    }

    pub fn eye(&self) -> DVec3 {
        self.centre_m + DVec3::Y * 0.75
    }

    fn climb(
        &self,
        world: &mut WorldVoxels,
        horizontal: DVec3,
        ordinary: MoveResult,
    ) -> Result<Option<MoveResult>> {
        let unit = f64::from(VOXEL_M);
        if self.max_step_m < unit || !(ordinary.blocked[0] || ordinary.blocked[2]) {
            return Ok(None);
        }
        // Keep the whole approach at its original elevation. Starting the
        // lift at the obstacle also permits leaving a low ceiling behind.
        let Some(first) = sweep_box(world, self.centre_m, self.half_m, horizontal)? else {
            return Ok(None);
        };
        if first.inside {
            return Ok(None);
        }
        let mut contact = self.centre_m + horizontal * first.fraction;
        for (a, &normal) in first.normal.iter().enumerate() {
            if normal == 0 {
                continue;
            }
            let n = f64::from(normal);
            let plane = ((contact[a] - n * self.half_m[a]) / unit).round() * unit;
            contact[a] = centre_on_plane(plane, n, self.half_m[a]);
        }
        let floor = sweep_box(world, contact, self.half_m, -DVec3::Y * unit)?;
        if !floor.is_some_and(|h| h.normal[1] > 0 && h.fraction < 1e-6) {
            return Ok(None);
        }
        let foot_plane = ((contact.y - self.half_m.y) / unit).round() * unit;
        let remaining = horizontal * (1. - first.fraction);
        // A voxel floor can only be reached at a grid plane. Try the lowest
        // riser first so a low overhang beyond the obstacle does not reject
        // a lower step which fits. A full sweep protects thin walls at speed.
        let max_risers = (self.max_step_m / unit).floor() as i64;
        let mut previous = contact;
        for rise in 1..=max_risers {
            let y = centre_on_plane(foot_plane + rise as f64 * unit, 1., self.half_m.y);
            let raised = DVec3::new(contact.x, y, contact.z);
            let head = sweep_box(world, previous, self.half_m, raised - previous)?;
            if head.is_some_and(|h| h.inside || h.fraction < 1. - 1e-12) {
                break;
            }
            previous = raised;
            let across = move_box(world, raised, self.half_m, remaining)?;
            if across.inside || (across.centre_m - ordinary.centre_m).dot(horizontal) <= 0. {
                continue;
            }
            let down = move_box(
                world,
                across.centre_m,
                self.half_m,
                DVec3::Y * (contact.y - y),
            )?;
            // A low fence crossed entirely in one frame has no landing on
            // its top. Keep the ordinary collision in that case.
            if down.floor && down.centre_m.y > contact.y {
                return Ok(Some(MoveResult {
                    centre_m: down.centre_m,
                    floor: true,
                    blocked: [across.blocked[0], true, across.blocked[2]],
                    ..across
                }));
            }
            if !across.blocked[0] && !across.blocked[2] {
                // Raising farther would cross the same obstacle and land at
                // the same horizontal destination.
                return Ok(None);
            }
        }
        Ok(None)
    }

    pub(crate) fn follow_ground(
        &self,
        world: &mut WorldVoxels,
        horizontal: DVec3,
        fall: f64,
    ) -> Result<MoveResult> {
        let mut result = move_box(world, self.centre_m, self.half_m, horizontal)?;
        if result.inside {
            return Ok(result);
        }
        if let Some(climbed) = self.climb(world, horizontal, result)? {
            return Ok(climbed);
        }
        // Test support at the end of the horizontal move, after the trailing
        // sole has left the old tread. With no floor in reach, the player
        // falls by gravity's displacement for this frame.
        let down = self.max_step_m.max(-fall);
        let below = move_box(world, result.centre_m, self.half_m, -DVec3::Y * down)?;
        result.floor = below.floor;
        result.blocked[1] = below.floor;
        result.centre_m.y = if below.floor {
            below.centre_m.y
        } else {
            self.centre_m.y + fall
        };
        Ok(result)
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
        ensure!(
            self.max_step_m.is_finite() && self.max_step_m >= 0.,
            "invalid maximum step height"
        );
        let vy = if self.grounded && jump {
            5.
        } else {
            self.vertical_speed
        };
        let end_vy = vy + gravity * dt;
        let motion = DVec3::new(horizontal_m_s.x, (vy + end_vy) * 0.5, horizontal_m_s.z) * dt;
        let horizontal = DVec3::new(motion.x, 0., motion.z);
        let result = if self.grounded
            && !jump
            && motion.y <= 0.
            && horizontal != DVec3::ZERO
            && self.max_step_m > 0.
        {
            self.follow_ground(world, horizontal, motion.y)?
        } else {
            move_box(world, self.centre_m, self.half_m, motion)?
        };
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
    fn stair_lag_is_frame_independent_and_cannot_enter_a_lintel() -> Result<()> {
        let (edits, mut world) = world();
        let lower = DVec3::new(0.5, 1.625, 0.5);
        let mut body = Character::from_eye(lower);
        body.grounded = true;
        let mut cam = StepCamera::default();
        let view = |world: &mut WorldVoxels, c: &mut StepCamera, p: &Character, dt| {
            c.follow(world, p, 0.116, 0.036, dt)
        };
        assert_eq!(view(&mut world, &mut cam, &body, 0.01)?, lower);
        let mut split = cam;
        body.centre_m.y += 0.1875;
        let first = view(&mut world, &mut split, &body, 0.015)?;
        assert!((0.005..0.02).contains(&(first.y - lower.y)));
        let a = view(&mut world, &mut split, &body, 0.025)?;
        let b = view(&mut world, &mut cam, &body, 0.04)?;
        assert!(a.distance(b) < 1e-9);
        assert!(view(&mut world, &mut cam, &body, 0.8)?.distance(body.eye()) < 1e-7);
        // At the lower tread the standing player just fits. A lingering
        // higher view would put the camera inside the floor above.
        let lintel = [40, 28, 8];
        edits.edit(|e| e.set(lintel, 1));
        world.forget(lintel, lintel);
        body.centre_m.x += 2.;
        body.centre_m.y -= 0.1875;
        let lens = view(&mut world, &mut cam, &body, 0.005)?;
        assert_eq!(lens.x, body.eye().x);
        assert!(lens.y >= lower.y && lens.y + 0.116 < 1.75);
        cam.reset();
        assert_eq!(view(&mut world, &mut cam, &body, 0.005)?, body.eye());
        body.grounded = false;
        body.centre_m.y += 0.15;
        assert_eq!(view(&mut world, &mut cam, &body, 0.005)?, body.eye());
        assert!(cam.follow(&mut world, &body, 0.16, 0.01, 0.01).is_err());
        assert!(cam.follow(&mut world, &body, 0.10, 0.01, -0.01).is_err());
        Ok(())
    }

    #[test]
    fn camera_probe_catches_an_off_axis_post_and_recovers_in_real_time() {
        for sign in [1, -1] {
            let (edits, mut world) = world();
            let mut arm = SpringArm::default();
            let cell = f64::from(VOXEL_M);
            let base = sign * 31_200_000;
            let eye = DVec3::new(base as f64 + 0.5, 0.5, 0.5) * cell;
            let offset = DVec3::X * sign as f64 * 4.;
            assert_eq!(
                arm.follow(&mut world, eye, offset, 0.10, 0.1, 0.).unwrap(),
                eye + offset
            );
            // A ray to the centre of the screen clears this thin post.
            let post = [base + sign * 16, 0, 2];
            edits.edit(|e| e.set(post, 1));
            world.forget(post, post);
            let at = arm.follow(&mut world, eye, offset, 0.10, 0.1, 0.).unwrap();
            assert!((0.85..0.88).contains(&at.distance(eye)));
            assert!(sweep_box(&mut world, eye, DVec3::splat(0.10), at - eye)
                .unwrap()
                .is_none());
            // The arm cannot interpolate laterally through the corner.
            let side = DVec3::Z * 4.;
            let mut split = arm;
            let a = arm.follow(&mut world, eye, side, 0.10, 0.1, 0.10).unwrap();
            split
                .follow(&mut world, eye, side, 0.10, 0.1, 0.04)
                .unwrap();
            let b = split
                .follow(&mut world, eye, side, 0.10, 0.1, 0.06)
                .unwrap();
            assert!(a.distance(b) < 1e-12);
            assert_eq!(a.x, eye.x);
            assert!((a.distance(eye) - (4. + at.distance(eye)) / 2.).abs() < 1e-10);
            arm.reset();
            assert_eq!(
                arm.follow(&mut world, eye, side, 0.10, 0.1, 0.).unwrap(),
                eye + side
            );
            assert_eq!(
                arm.follow(&mut world, eye, DVec3::ZERO, 0.10, 0.1, 0.)
                    .unwrap(),
                eye
            );
            assert!(arm
                .follow(&mut world, eye, side, 0.10, f64::NAN, 0.)
                .is_err());
        }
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
    fn climb_checks_riser_height_low_ceilings_and_corner_walls_at_both_signed_sites() {
        use voxel_engine::edit::Shape;
        let unit = f64::from(VOXEL_M);
        for sign in [-1i64, 1] {
            let base = sign * 3_276_800;
            // High ceiling, exactly enough headroom, then one voxel too low.
            for (ceiling, rise, limit, climbs) in [
                (40, 4, 0.25, true),
                (40, 4, 0.24, false),
                (29, 1, 0.25, true),
                (28, 1, 0.25, false),
            ] {
                let (edited, mut world) = world();
                let orient = |x| base + sign * x;
                let box_at = |a: i64, b: i64, y: i64, top: i64, z: i64, far: i64| Shape::Box {
                    lo: [orient(a).min(orient(b)), y, z],
                    hi: [orient(a).max(orient(b)), top, far],
                };
                edited.edit(|e| {
                    e.fill(box_at(-32, 96, -2, -1, -32, 32), 1);
                    e.fill(box_at(16, 80, 0, rise - 1, -32, 32), 1);
                    e.fill(box_at(16, 80, ceiling, ceiling, -32, 32), 1);
                    e.fill(box_at(-32, 96, 0, 64, 16, 16), 1);
                });
                let mut c = Character::from_eye(DVec3::new(orient(0) as f64 * unit, 1.625, 0.));
                c.grounded = true;
                c.max_step_m = limit;
                let moved = c
                    .step(
                        &mut world,
                        DVec3::new(sign as f64 * 4., 0., 4.),
                        false,
                        -9.81,
                        0.5,
                    )
                    .unwrap();
                assert!(moved.floor && !moved.inside);
                assert_eq!(
                    c.eye().y,
                    1.625 + if climbs { rise as f64 * unit } else { 0. }
                );
                assert_eq!(c.centre_m.z, 1. - c.half_m.z);
                let advance = sign as f64 * (c.centre_m.x - base as f64 * unit);
                if climbs {
                    assert!((advance - 2.).abs() < 1e-8);
                } else {
                    assert!(advance < 1.);
                }
            }
        }
    }

    #[test]
    fn an_unsupported_drop_falls_and_a_fast_player_does_not_step_through_a_thin_fence() {
        use voxel_engine::edit::Shape;
        let (edited, mut world) = world();
        edited.edit(|e| {
            e.fill(
                Shape::Box {
                    lo: [-32, -1, -16],
                    hi: [128, -1, 16],
                },
                1,
            );
            e.fill(
                Shape::Box {
                    lo: [-32, 0, -16],
                    hi: [15, 4, 16],
                },
                1,
            );
            e.fill(
                Shape::Box {
                    lo: [64, 0, -16],
                    hi: [64, 0, 16],
                },
                1,
            );
        });
        let initial_y = 1.625 + 5. * f64::from(VOXEL_M);
        let mut c = Character::from_eye(DVec3::Y * initial_y);
        c.grounded = true;
        let mut fell = false;
        for _ in 0..150 {
            c.step(&mut world, DVec3::X * 4.5, false, -9.81, 1. / 250.)
                .unwrap();
            if !fell && !c.grounded {
                assert!(initial_y - c.eye().y < 0.001);
                fell = true;
            }
        }
        assert!(fell && c.grounded);
        assert_eq!(c.eye().y, 1.625);
        let hit = c
            .step(&mut world, DVec3::X * 100., false, -9.81, 0.03)
            .unwrap();
        assert_eq!(hit.centre_m.x, 4. - c.half_m.x);
        assert!(hit.floor && hit.blocked[0]);
        let jump = c
            .step(&mut world, DVec3::ZERO, true, -9.81, 1. / 250.)
            .unwrap();
        assert!(!jump.floor && c.eye().y > 1.625);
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
