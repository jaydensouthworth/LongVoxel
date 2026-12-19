//! Continuous, axis-aligned gameplay collision against the true solid voxels.
//! Position, extents and displacement are expressed in world metres.
use crate::voxels::WorldVoxels;
use crate::VOXEL_M;
use anyhow::{ensure, Result};
use glam::{DVec2, DVec3};

mod ledge;
pub use ledge::Ledge;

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
    /// The pace of the flight of stairs being taken (m/s, up
    /// positive): the last tread's height over the time since the one
    /// before it. Nothing on the first tread of a flight, or once a
    /// tread is long overdue.
    climb: f64,
    /// The last tread's height, and how long ago it was stepped.
    tread: f64,
    since: f64,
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
        // Changing stance moves the eye without changing the tread.
        let floor = body.grounded.then_some(body.centre_m.y - body.half_m.y);
        let mut stepped = 0.;
        if let (Some(now), Some(last)) = (floor, self.last_floor) {
            if (now - last).abs() <= body.max_step_m + 1e-7 {
                self.offset += last - now;
                stepped = now - last;
            } else {
                self.reset();
            }
        }
        self.last_floor = floor;
        // The frame that reached this tread belongs to the interval
        // since the previous tread as well. Leaving it out biases the
        // descent speed high (at 60 Hz, five frames become four).
        self.since += dt_s;
        if stepped != 0. {
            let repeated = stepped * self.tread > 0. && (0.022..0.60).contains(&self.since);
            self.climb = if repeated {
                let pace = stepped / self.since;
                if self.climb * pace > 0. {
                    // Average elapsed time, not its reciprocal. A pair
                    // of short and long frames then covers two risers.
                    2. * self.climb * pace / (self.climb + pace)
                } else {
                    pace
                }
            } else {
                0.
            };
            self.tread = stepped;
            self.since = 0.;
        } else if floor.is_none() || self.since > 2.5 * self.tread.abs() / self.climb.abs().max(1e-9) {
            self.climb = 0.;
            self.tread = 0.;
        }
        if response_s < 1e-6 || (self.offset.abs() < 1e-6 && self.speed.abs() < 1e-5) {
            self.offset = 0.;
            self.speed = 0.;
            return Ok(eye);
        }
        // Exact critically damped response, including velocity carried
        // from the previous tread. Limit the lag on long, fast flights.
        //
        // On a flight of stairs the eye comes down (or goes up) a
        // tread at a time and the flight itself is a straight line. A
        // spring answering each tread leaves a ripple at a walk, and at
        // a sprint it trailed past the limit below and was held there,
        // so that every tread came through whole: a tenth of a metre in
        // a frame, the jolt of running down a stair. Once two treads
        // have given the flight's pace, the lens takes off what that
        // pace accounts for, evenly, and rides the line; only what is
        // left over is let go slowly.
        let limit = (1.5 * body.max_step_m).max(0.).min(body.half_m.y * 0.5);
        if self.climb != 0. && self.offset * self.climb < 0. {
            // (a little over the pace, so that what is left over runs
            // out before the next tread and never builds up)
            let glide = (1.03 * self.climb.abs() * dt_s).min(self.offset.abs());
            self.offset -= glide * self.offset.signum();
            self.speed = 0.;
            self.offset = self.offset.clamp(-limit, limit);
        } else {
            let decay = (-dt_s / response_s).exp();
            let rate = self.speed + self.offset / response_s;
            let next = (self.offset + rate * dt_s) * decay;
            self.speed = (self.speed - rate * (dt_s / response_s)) * decay;
            self.offset = next.clamp(-limit, limit);
        }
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

/// Where to draw a body that the controller moves, and to stand a lens
/// on it: its place over the ground with the lips of the walls it goes
/// along taken out of it.
///
/// A box that goes along a wall which is not laid along the grid goes
/// along the lips the voxels make of that wall: on a few voxels, aside
/// one, a dozen times a second or two dozen. That is where the body is
/// and what it collides with. Drawn there, a figure buzzes from side to
/// side of its own way and the camera with it (a game's player, at a
/// sprint along the wall of a house that stands at one in two and a
/// half to the grid: 6 cm from side to side eighteen times a second).
///
/// This follows the body exactly along the way it is going and slowly
/// across it: what the body moves across its own way (its way over the
/// last tenth of a second or so) is kept back and given over a tenth of
/// a second. A walk in a straight line, a start and a stop are drawn
/// where the body is, to the frame; a turn is cut by a few centimetres
/// for a moment; and the place drawn is never further from the body
/// than `LEASH_M`. (The leash was 6 cm and the way a quarter of a
/// second's: steadier along a wall by a millimetre or two, and a turn
/// in the open was drawn wide for a third of a second, which is felt.)
#[derive(Clone, Copy, Debug, Default)]
pub struct Glide {
    last: Option<DVec2>,
    /// The body's velocity over the last tenth of a second or so (m/s).
    mean: DVec2,
    /// What is added to the body's place to get the place drawn.
    offset: DVec2,
}

impl Glide {
    /// The furthest the place drawn is from the body.
    pub const LEASH_M: f64 = 0.04;

    /// Forget the past after a cut or a teleport.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The way the body is going, with the lips out of it (m/s): what
    /// a figure drawn at the place this gives should face and stride
    /// by.
    pub fn velocity(&self) -> DVec2 {
        self.mean
    }

    /// Follow `body_m` (east and south, metres) and return the place to
    /// draw it at. A move of more than a metre in one call is a cut,
    /// and is taken at once.
    pub fn follow(&mut self, body_m: DVec2, dt_s: f64) -> DVec2 {
        self.follow_held(body_m, true, dt_s)
    }

    /// The same, keeping back what the body moves across its way only
    /// while `held`: for a body that is against something. In the open
    /// nothing is kept back, what was is given, and the place drawn
    /// comes to the body's own.
    pub fn follow_held(&mut self, body_m: DVec2, held: bool, dt_s: f64) -> DVec2 {
        let Some(last) = self.last.replace(body_m) else {
            return body_m;
        };
        let moved = body_m - last;
        if dt_s <= 0. || moved.length_squared() > 1. {
            *self = Self {
                last: Some(body_m),
                ..Self::default()
            };
            return body_m;
        }
        self.mean += (moved / dt_s - self.mean) * (1. - (-dt_s / 0.16).exp());
        // What it moved across its way is kept back, for a body that
        // has a way: one that is nearly at rest is drawn where it is.
        if let Some(way) = self.mean.try_normalize().filter(|_| held && self.mean.length() > 0.3) {
            self.offset -= moved - way * moved.dot(way);
        }
        self.offset *= (-dt_s / 0.1).exp();
        self.offset = self.offset.clamp_length_max(Self::LEASH_M);
        body_m + self.offset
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
        self.follow_eased(world, pivot_m, offset_m, probe_half_m, half_life_s, 0., dt_s)
    }

    /// As [`Self::follow`], except that the arm is drawn in over
    /// `shorten_half_life_s` where it can be: when something has come
    /// between the pivot and the lens, and the lens where it is stands
    /// in free space. A post, a jamb or the edge of a ceiling crossing
    /// the arm then takes the lens in over a few frames, where `follow`
    /// takes it the whole way in one, and in a passage does so again
    /// and again. A lens that would be in solid ground is still brought
    /// out of it at once. Zero is `follow`.
    #[allow(clippy::too_many_arguments)]
    pub fn follow_eased(
        &mut self,
        world: &mut WorldVoxels,
        pivot_m: DVec3,
        offset_m: DVec3,
        probe_half_m: f64,
        half_life_s: f64,
        shorten_half_life_s: f64,
        dt_s: f64,
    ) -> Result<DVec3> {
        ensure!(
            half_life_s.is_finite()
                && half_life_s >= 0.
                && shorten_half_life_s.is_finite()
                && shorten_half_life_s >= 0.
                && dt_s.is_finite()
                && dt_s >= 0.,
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
            Some(old) if old > safe && shorten_half_life_s > 0. && requested > 0. => {
                // Where the lens stands now, is it in the open? (A box
                // the size of the probe, asked to move nowhere.)
                let held = old.min(requested);
                let lens = pivot_m + offset_m * (held / requested);
                let stands =
                    !move_box(world, lens, DVec3::splat(probe_half_m), DVec3::ZERO)?.inside;
                if stands {
                    safe + (held - safe) * (-dt_s / shorten_half_life_s).exp2()
                } else {
                    safe
                }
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
    /// A step aside the walker is part of the way through (`sidestep`).
    /// The controller's own: nothing to set, and not saved. (Public so
    /// that a character can still be written out field by field with
    /// the rest taken from another.)
    #[serde(skip)]
    #[doc(hidden)]
    pub aside: Option<Aside>,
}

/// A step aside that a walker has begun, round something that stopped
/// them: kept until they are round it, so that they go round it and are
/// not asked every frame which way round they would like to go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aside {
    /// The axis the walk is stopped on (0 or 2), and which way along it.
    along: u8,
    onward: f64,
    /// Where the body's middle is to be across that, to be clear.
    target: f64,
    /// Aside and on: the way round, a unit vector in plan.
    way: DVec3,
    /// Where the middle is to be along the walk as well, for one that
    /// is taken aside and on together: a ride along the lips of a wall
    /// from the tip of one to the tip of the next (`ride_from`).
    ride_to: Option<f64>,
}

impl Character {
    pub const DEFAULT_STEP_M: f64 = 0.25;
    /// How far a walker steps aside of their own accord to get past what
    /// stopped them, in voxels (see `sidestep`).
    const LIP_VOXELS: i64 = 2;
    /// A 0.625 m wide, 1.75 m high player. The eye is 1.625 m above the feet.
    pub fn from_eye(eye: DVec3) -> Self {
        Self {
            centre_m: eye - DVec3::Y * 0.75,
            half_m: DVec3::new(0.3125, 0.875, 0.3125),
            vertical_speed: 0.,
            grounded: false,
            max_step_m: Self::DEFAULT_STEP_M,
            aside: None,
        }
    }

    pub fn eye(&self) -> DVec3 {
        self.centre_m + DVec3::Y * (self.half_m.y - 0.125).max(0.)
    }

    /// Change the clearance required by a standing or crouching body.
    /// The feet stay still. A failed expansion leaves the old box and
    /// its contacts intact, so walking out from under a beam still works.
    pub fn try_height(&mut self, world: &mut WorldVoxels, height_m: f64) -> Result<bool> {
        ensure!(height_m.is_finite() && height_m > 0., "invalid body height");
        let half = 0.5 * height_m;
        let shift = half - self.half_m.y;
        if shift > 0. {
            let up = DVec3::Y * (2. * shift);
            if sweep_box(world, self.centre_m, self.half_m, up)?
                .is_some_and(|hit| hit.inside || hit.fraction < 1.)
            {
                return Ok(false);
            }
        }
        self.centre_m.y += shift;
        self.half_m.y = half;
        Ok(true)
    }

    /// Whether the walker is part of the way round something, or
    /// riding along a wall (`sidestep`).
    pub fn going_round(&self) -> bool {
        self.aside.is_some()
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

    /// A box stops dead where a person would not: at the casing of a
    /// door a few fingers proud of the wall they are walking along, at a
    /// jamb they clipped by a hand's breadth, and at every lip of a wall
    /// that is not laid along the grid, which in plan is a flight of
    /// lips a voxel deep. Step aside by as much as clears what stopped
    /// the walk, and go on.
    ///
    /// Never off a floor, and never round anything deeper than
    /// `LIP_VOXELS`: a wall met square on still stops the walker.
    ///
    /// What a step is worth is read off the step itself: aside by so
    /// much and on for as far as it is then clear (up to a few voxels)
    /// is the way the wall runs just there, and the walk makes of it
    /// what it makes of going that way. A step is begun only for a
    /// fifth of the walk or better, the best of those there are; back
    /// against the walk's own lean only by a walker who is held on
    /// that side as well; and once begun it is finished (`Aside`), at
    /// the pace the walk makes along it.
    ///
    /// It was otherwise, and a walker pressed slantwise into a wall
    /// that is not laid along the grid was thrown about. A step aside
    /// was a frame and a half's walk back against the walker's own way
    /// from wherever they stood, chosen afresh every frame by which
    /// face had stopped them that frame: at a corner there is one to
    /// either hand, they were taken turn about, and the walk undid each
    /// in the two frames after. (A game's player, run into the wall of
    /// a house that stands at one in two and a half to the grid, by a
    /// post proud of it, at 275 frames a second: thrown 27 to 38 mm off
    /// their way in half the frames, and no further along the wall.)
    fn sidestep(
        &self,
        world: &mut WorldVoxels,
        horizontal: DVec3,
        stopped: MoveResult,
    ) -> Result<(Option<MoveResult>, Option<Aside>)> {
        let unit = f64::from(VOXEL_M);
        let pace = horizontal.length();
        let axis = |a: usize, v: f64| {
            let mut d = DVec3::ZERO;
            d[a] = v;
            d
        };
        let left = |along: usize| self.centre_m[along] + horizontal[along] - stopped.centre_m[along];
        // Riding the lips of a wall: straight on to the tip of the
        // next, while the walk still presses on the wall and makes
        // something of its line. The walk's own move this frame, into
        // the notch between two lips, is not taken.
        if let Some(mut a) = self.aside.filter(|a| a.ride_to.is_some()) {
            let mut centre = self.centre_m;
            // (of the frame: a lip is shorter than a frame's run at
            // sixty frames a second, and several are ridden in one)
            let mut time = 1.;
            let mut going = None;
            for _ in 0..16 {
                let (along, across) = (a.along as usize, 2 - a.along as usize);
                let to = axis(along, a.ride_to.unwrap() - centre[along]) + axis(across, a.target - centre[across]);
                // Into the wall: square to the ride, on the side the
                // steps aside go away from.
                let on = axis(along, a.onward);
                let aside = axis(across, to[across].signum());
                let into = on * a.way.dot(aside) - aside * a.way.dot(on);
                let worth = horizontal.dot(a.way);
                if to.length() <= 1e-9 || horizontal.dot(into) <= 1e-9 || worth < 0.1 * pace {
                    break;
                }
                let arrives = worth * time >= to.length();
                let go = to.normalize() * (worth * time).min(to.length());
                // (aside first: it is clear to step on by as much as
                // has been stepped aside, and no sooner)
                let first = move_box(world, centre, self.half_m, axis(across, go[across]))?;
                let second = move_box(world, first.centre_m, self.half_m, axis(along, go[along]))?;
                let clear = |r: &MoveResult| !r.inside && !r.blocked[0] && !r.blocked[2];
                if !clear(&first) || !clear(&second) {
                    break;
                }
                centre = second.centre_m;
                if !arrives {
                    going = Some(a);
                    break;
                }
                time -= to.length() / worth;
                // At the tip: on to the next, if the wall goes on as
                // it has.
                match self.ride_from(world, centre, along, a.onward, to[across].signum())? {
                    Some(next) => {
                        a = next;
                        going = Some(a);
                    }
                    None => {
                        going = None;
                        break;
                    }
                }
            }
            if centre != self.centre_m {
                return Ok((
                    Some(MoveResult {
                        centre_m: centre,
                        blocked: [false, stopped.blocked[1], false],
                        ..stopped
                    }),
                    going,
                ));
            }
        }
        // One begun is gone on with while the walk still asks for it:
        // still that way, still stopped, still clear to step.
        let mut step = self.aside.filter(|a| {
            let along = a.along as usize;
            a.ride_to.is_none()
                && stopped.blocked[along]
                && left(along) * a.onward > 1e-9
                && horizontal.dot(a.way) >= 0.1 * pace
        });
        if step.is_none() {
            // The best there is to begin.
            let mut best = 0.2 * pace;
            for (along, across) in [(0usize, 2usize), (2, 0)] {
                let left = left(along);
                if !stopped.blocked[along] || left.abs() < 1e-9 {
                    continue;
                }
                let lean = horizontal[across];
                // With the lean; and against it for whoever is held
                // on that side too, by the wall they lean on.
                // (Held: stopped on that side this frame, or within a
                // quarter of a voxel of it. A walker whose lean is a
                // twentieth of their walk is a dozen frames coming to
                // rest on what they are about to step out from.)
                let held = lean != 0.
                    && (stopped.blocked[across]
                        || sweep_box(
                            world,
                            stopped.centre_m,
                            self.half_m,
                            axis(across, lean.signum() * 0.25 * unit),
                        )?
                        .is_some());
                let sides: &[f64] = if lean == 0. {
                    &[1., -1.]
                } else if !held {
                    if lean > 0. { &[1.] } else { &[-1.] }
                } else if lean > 0. {
                    &[1., -1.]
                } else {
                    &[-1., 1.]
                };
                // (what the lean gained this frame is not kept while
                // stepping aside, either way)
                let mut from = stopped.centre_m;
                from[across] = self.centre_m[across];
                for &side in sides {
                    // What stops the walker is voxels, and is cleared
                    // when the edge of the body that trails as it steps
                    // aside is at the face of one: so far, no further.
                    let trailing = from[across] - side * self.half_m[across];
                    let first = if side > 0. {
                        ((trailing / unit + 1e-9).floor() + 1.) * unit - trailing
                    } else {
                        trailing - ((trailing / unit - 1e-9).ceil() - 1.) * unit
                    };
                    let mut here = from;
                    for depth in 1..=Self::LIP_VOXELS {
                        let stride = if depth == 1 { first } else { unit };
                        if sweep_box(world, here, self.half_m, axis(across, side * stride))?.is_some() {
                            break;
                        }
                        here += axis(across, side * stride);
                        // How far on it is clear from there, up to half
                        // a metre: a voxel at the least, or nothing was
                        // got past. (Past a casing it is clear all the
                        // way, and the way round it is the wall's own
                        // line; along a wall off the grid it is clear
                        // to the next lip.)
                        let reach = 8. * unit;
                        let run = sweep_box(world, here, self.half_m, axis(along, left.signum() * reach))?
                            .map_or(reach, |h| if h.inside { 0. } else { h.fraction * reach });
                        if run < unit * (1. - 1e-6) {
                            continue;
                        }
                        let down = -DVec3::Y * self.max_step_m.max(unit);
                        if !sweep_box(world, here, self.half_m, down)?.is_some_and(|h| h.normal[1] > 0) {
                            break;
                        }
                        let way = (axis(across, side * depth as f64 * unit) + axis(along, left.signum() * run))
                            .normalize();
                        let worth = horizontal.dot(way);
                        if worth > best {
                            best = worth;
                            step = Some(Aside {
                                along: along as u8,
                                onward: left.signum(),
                                target: here[across],
                                way,
                                ride_to: None,
                            });
                        }
                        break;
                    }
                }
            }
        }
        let Some(step) = step else {
            return Ok((None, None));
        };
        let (along, across) = (step.along as usize, 2 - step.along as usize);
        let left = left(along);
        let mut from = stopped.centre_m;
        from[across] = self.centre_m[across];
        let aside = step.target - from[across];
        // (it may have been closed since it was begun)
        if aside.abs() < 1e-9
            || sweep_box(world, from, self.half_m, axis(across, aside))?.is_some()
        {
            return Ok((None, None));
        }
        // As far aside as brings the frame's whole move to what the
        // walk makes along the way round, and on once there with what
        // is left of that. (What the walk went before it was stopped
        // counts: at sixty frames a second that is a lip's length.)
        // Never faster aside than a walk and a half: out from a wall
        // round a casing, the way round is nearly all onward.
        let part = |a: usize| step.way[a].abs().max(0.2);
        let mut owed = horizontal.dot(step.way) - (from - self.centre_m).dot(step.way);
        let shift = aside.abs().min(owed.max(0.) / part(across)).min(1.5 * pace);
        owed -= shift * part(across);
        let mut centre = from + axis(across, aside.signum() * shift);
        let mut blocked = stopped.blocked;
        blocked[across] = false;
        let mut going = Some(step);
        if shift == aside.abs() {
            // (a little way on at the least, to be past the lip and
            // held off it by its side)
            let on = left.abs().min((owed / part(along)).max(unit / 8.));
            let on = move_box(world, centre, self.half_m, axis(along, left.signum() * on))?;
            if on.inside {
                return Ok((None, None));
            }
            centre = on.centre_m;
            blocked[along] = on.blocked[along];
            // Round it. If that was a lip of a wall that is not laid
            // along the grid, the next is a few voxels on: ride to it.
            going = self.ride_from(world, centre, along, left.signum(), aside.signum())?;
        }
        Ok((
            Some(MoveResult {
                centre_m: centre,
                blocked,
                ..stopped
            }),
            going,
        ))
    }

    /// From just round one lip of a wall to just round the next, in a
    /// straight line: on by as far as it is clear (`onward` along
    /// `along`) and aside (`side`) by as much as clears what stops the
    /// walk there, the two together.
    ///
    /// A box can go that line. The lips of a wall that is not laid
    /// along the grid have their tips on a line, the wall is all on one
    /// side of it, and a box whose corner is on it is all on the other.
    /// Going along such a wall lip by lip (on a few voxels, aside one)
    /// is the same way, but from side to side of it by a lip's depth a
    /// dozen times a second.
    ///
    /// Nothing where it is open ahead, where there is no way round
    /// within half a metre either way, or where the floor ends.
    fn ride_from(
        &self,
        world: &mut WorldVoxels,
        at: DVec3,
        along: usize,
        onward: f64,
        side: f64,
    ) -> Result<Option<Aside>> {
        let unit = f64::from(VOXEL_M);
        let across = 2 - along;
        let axis = |a: usize, v: f64| {
            let mut d = DVec3::ZERO;
            d[a] = v;
            d
        };
        let reach = 8. * unit;
        let clear = |world: &mut WorldVoxels, from: DVec3| -> Result<f64> {
            Ok(sweep_box(world, from, self.half_m, axis(along, onward * reach))?
                .map_or(reach, |h| if h.inside { 0. } else { h.fraction * reach }))
        };
        let run = clear(world, at)?;
        if run >= reach || run < unit * 0.125 {
            return Ok(None);
        }
        let mut here = at + axis(along, onward * run);
        // The edge that trails as the body goes aside is cleared at
        // the face of a voxel (`sidestep`).
        let trailing = here[across] - side * self.half_m[across];
        let first = if side > 0. {
            ((trailing / unit + 1e-9).floor() + 1.) * unit - trailing
        } else {
            trailing - ((trailing / unit - 1e-9).ceil() - 1.) * unit
        };
        for depth in 1..=8 {
            let stride = if depth == 1 { first } else { unit };
            if sweep_box(world, here, self.half_m, axis(across, side * stride))?.is_some() {
                break;
            }
            here += axis(across, side * stride);
            if clear(world, here)? < unit * (1. - 1e-6) {
                continue;
            }
            let down = -DVec3::Y * self.max_step_m.max(unit);
            if !sweep_box(world, here, self.half_m, down)?.is_some_and(|h| h.normal[1] > 0) {
                break;
            }
            return Ok(Some(Aside {
                along: along as u8,
                onward,
                target: here[across],
                way: (here - at).normalize(),
                ride_to: Some(here[along]),
            }));
        }
        Ok(None)
    }

    pub(crate) fn follow_ground(
        &self,
        world: &mut WorldVoxels,
        horizontal: DVec3,
        fall: f64,
    ) -> Result<MoveResult> {
        Ok(self.over_ground(world, horizontal, fall)?.0)
    }

    /// The move over the ground, and the step aside it leaves the
    /// walker part of the way through, if any.
    fn over_ground(
        &self,
        world: &mut WorldVoxels,
        horizontal: DVec3,
        fall: f64,
    ) -> Result<(MoveResult, Option<Aside>)> {
        let mut result = move_box(world, self.centre_m, self.half_m, horizontal)?;
        if result.inside {
            return Ok((result, None));
        }
        if let Some(climbed) = self.climb(world, horizontal, result)? {
            return Ok((climbed, None));
        }
        let (aside, going) = self.sidestep(world, horizontal, result)?;
        if let Some(aside) = aside {
            result = aside;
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
        Ok((result, going))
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
        let (result, aside) = if self.grounded
            && !jump
            && motion.y <= 0.
            && horizontal != DVec3::ZERO
            && self.max_step_m > 0.
        {
            self.over_ground(world, horizontal, motion.y)?
        } else {
            (move_box(world, self.centre_m, self.half_m, motion)?, None)
        };
        self.aside = aside;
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
    fn diagonal_climb_rechecks_the_path_and_landing() -> Result<()> {
        let (edit,mut w)=world();
        edit.edit(|e| {
            for x in 10..36 {
                for z in -20..20 {
                    for y in 0..16 {e.set([x,y,z],1);}
                }
            }
        });
        let mut c=Character::from_eye(DVec3::new(0.,1.625,0.));
        c.grounded=true;
        for angle in [-0.79,0.,0.58,0.78] {
            let l=c.ledge(&mut w,DVec2::from_angle(angle),1.,2.,0.215)?.unwrap();
            assert!(l.forward.distance(DVec3::X)<1e-6);
            assert!(l.lip().distance(DVec3::new(0.625,1.,0.))<1e-6);
            let mut other=c;
            assert!(l.transfer(&mut w,&mut other,l.distance,l.rise)?);
            assert!(other.grounded);
        }
        let path=c.ledge(&mut w,DVec2::X,1.1,2.,0.215)?.unwrap();
        assert!(path.transfer(&mut w,&mut c,0.2,0.4)?);
        let before=c.centre_m;
        // A shutter closes over the far side of the landing.
        edit.edit(|e|e.set([14,31,1],1));
        w.clear();
        assert!(!path.transfer(&mut w,&mut c,path.distance,path.rise)?);
        assert_eq!(c.centre_m,before);
        assert!(!c.grounded);
        edit.edit(|e| {
            e.set([14,31,1],0);
            for x in 10..36 {
                for z in -20..20 {e.set([x,15,z],0);}
            }
        });
        w.clear();
        assert!(!path.transfer(&mut w,&mut c,path.distance,path.rise)?);
        assert!(!c.grounded);
        Ok(())
    }

    #[test]
    fn ledge_requires_a_clear_body_and_a_supported_landing() -> Result<()> {
        let unit=f64::from(VOXEL_M);
        for sign in [-1i64,1] {
            let x=sign*2_621_440;
            for (top,deep,wide,roof,ok) in [
                (4,30,12,90,false), (8,30,12,90,true), (16,28,12,90,true),
                (32,28,12,60,true), (32,28,12,59,false), (33,28,12,90,false),
                (19,3,12,90,false), (19,28,2,90,false),
            ] {
                let (edit,mut w)=world();
                edit.edit(|e| {
                    for a in -6..42 {
                        for z in -12..12 {
                            let p=x+if sign==1 {a}else{-a-1};
                            e.set([p,-1,z],1);
                            if (11..11+deep).contains(&a) && (-wide..wide).contains(&z){
                                for y in 0..top {e.set([p,y,z],1);}
                            }
                            if roof<90 { e.set([p,roof,z],1); }
                        }
                    }
                });
                let mut c=Character::from_eye(DVec3::new(x as f64*unit,1.625,0.));
                let dir=DVec2::X*sign as f64;
                assert!(c.ledge(&mut w,dir,1.,2.,0.175)?.is_none());
                c.grounded=true;
                assert!(c.ledge(&mut w,dir,0.65,2.,0.175)?.is_none());
                let result=c.ledge(&mut w,dir,1.,2.,0.175)?;
                assert_eq!(result.is_some(),ok,"{top} {deep} {wide} {roof} {sign}");
                if let Some(l)=result {
                    assert!((l.edge-11.*unit).abs()<1e-8 && (l.rise-top as f64*unit).abs()<1e-8);
                    let mut previous=c.centre_m;
                    for j in 1..=40 {
                        let t=j as f64/40.;
                        let d=l.approach*t + (l.distance-l.approach)*((t-0.6)*2.5).max(0.);
                        let p=l.position(d,l.rise*t/0.6)+DVec3::Y*c.half_m.y;
                        let touch=sweep_box(&mut w,previous,c.half_m,p-previous)?;
                        assert!(touch.is_none_or(|h|!h.inside && h.fraction==1.),"embedded along path at {t} {p} {touch:?}");
                        previous=p;
                    }
                    assert!(previous.distance(l.landing()+DVec3::Y*c.half_m.y)<1e-8);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn changing_height_under_a_low_lintel_preserves_footing_and_camera() -> Result<()> {
        let (edit, mut w) = world();
        edit.edit(|e| {
            for x in -5..5 {
                for z in -6..43 {
                    e.set([x, -1, z], 1);
                    if z < 14 {
                        e.set([x, 24, z], 1);
                    }
                }
            }
        });
        let mut c = Character::from_eye(DVec3::Y * 1.625 + DVec3::Z * 1.5);
        c.grounded = true;
        let mut camera = StepCamera::default();
        for i in 0..=16 {
            let height = 1.75 - (i as f64 / 64.);
            assert!(c.try_height(&mut w, height)?);
            assert_eq!(c.centre_m.y - c.half_m.y, 0.);
            assert_eq!(c.eye().y, height - 0.125);
            assert_eq!(camera.follow(&mut w, &c, 0.116, 0.085, 1./120.)?, c.eye());
        }
        for _ in 0..16 {
            c.step(&mut w, -DVec3::Z * 1.5, false, -9.81, 1./24.)?;
        }
        assert!((c.centre_m.z - 0.5).abs() < 1e-7 && c.grounded);
        assert!(!c.try_height(&mut w, 1.75)?);
        assert_eq!(c.half_m.y, 0.75);
        for _ in 0..16 {
            c.step(&mut w, DVec3::Z * 1.5, false, -9.81, 1./24.)?;
        }
        assert!(c.try_height(&mut w, 1.75)?);
        assert_eq!(c.centre_m.y - c.half_m.y, 0.);
        Ok(())
    }

    /// Down a flight of stairs at a walk, a run and a sprint: how much
    /// of the way the body is on the treads, and how far it drops in
    /// one frame. (A game's player, sprinting down a stair, was drawn
    /// with the legs of somebody in the air.)
    #[test]
    fn a_body_going_down_a_stair_is_on_the_treads() -> Result<()> {
        let cell = f64::from(VOXEL_M);
        // Fourteen treads of five cells' going and three cells' rise,
        // going down along x from a landing, two metres wide.
        let (going, rise, steps, landing) = (5i64, 3i64, 14i64, 24i64);
        let top = rise * steps;
        let build = || {
            let (edits, mut world) = world();
            edits.edit(|e| {
                for x in 0..landing + going * steps + 40 {
                    let step = ((x - landing).div_euclid(going) + 1).clamp(0, steps);
                    let height = top - rise * step;
                    for y in (height - 4).max(-4)..height {
                        for z in 0..32 {
                            e.set([x, y, z], 1);
                        }
                    }
                }
            });
            world.forget([0, -4, 0], [landing + going * steps + 40, top, 32]);
            (edits, world)
        };
        let mut report = String::new();
        for speed in [1.7, 2.9, 5.78] {
            for dt in [1. / 200., 1. / 60.] {
                let (_edits, mut world) = build();
                let mut body = Character::from_eye(DVec3::new(0.6, top as f64 * cell + 1.625, 1.));
                body.grounded = true;
                let (mut frames, mut off, mut longest, mut run, mut drop) = (0, 0, 0, 0, 0f64);
                let end = (landing + going * steps + 10) as f64 * cell;
                // The lens that follows it, as a game holds it (a
                // response of 0.085 s): how far it is from the straight
                // line of the flight, tread after tread, once it has
                // settled to the descent, and the most its height
                // changes in one frame.
                let mut lens = StepCamera::default();
                let slope = rise as f64 / going as f64;
                let (mut wobble, mut jolt) = ([f64::MAX, f64::MIN], 0f64);
                let mut seen: Option<f64> = None;
                while body.centre_m.x < end && frames < 20_000 {
                    let before = body.centre_m.y;
                    body.step(&mut world, DVec3::X * speed, false, -9.81, dt)?;
                    let eye = lens.follow(&mut world, &body, 0.116, 0.085, dt)?;
                    let x = body.centre_m.x / cell;
                    if x > (landing + going * 5) as f64 && x < (landing + going * (steps - 1)) as f64 {
                        // (height above the line of the treads' noses)
                        let above = eye.y + slope * (body.centre_m.x - landing as f64 * cell);
                        wobble = [wobble[0].min(above), wobble[1].max(above)];
                        if let Some(last) = seen {
                            jolt = jolt.max((eye.y - last).abs());
                        }
                    }
                    seen = Some(eye.y);
                    frames += 1;
                    drop = drop.max(before - body.centre_m.y);
                    if body.grounded {
                        run = 0;
                    } else {
                        off += 1;
                        run += 1;
                        longest = longest.max(run);
                    }
                }
                assert!(body.centre_m.x >= end, "stuck on the stair at {speed} m/s");
                report += &format!(
                    "{speed} m/s at {:.0} frames a second: off the treads in {off} of {frames} frames, {:.3} s at the longest, {:.3} m the most dropped in a frame; the lens wanders {:.3} m about the line of the flight and moves {:.3} m at most in a frame (the flight itself takes it {:.3})\n",
                    1. / dt,
                    longest as f64 * dt,
                    drop,
                    wobble[1] - wobble[0],
                    jolt,
                    speed * slope * dt
                );
                // Nobody walking or running down a stair leaves it.
                if speed < 3. {
                    assert_eq!(off, 0, "{report}");
                }
                // The lens rides the flight: at a frame rate that has
                // several frames to a tread, it never moves much more in
                // a frame than the flight itself takes it. (At a sprint
                // it moved 0.098 m in a frame against the flight's 0.017
                // before it was given the flight's pace.)
                if dt < 0.01 {
                    assert!(jolt < 1.6 * speed * slope * dt + 0.002, "{report}");
                }
            }
        }
        eprintln!("{report}");
        Ok(())
    }

    #[test]
    fn stair_camera_uses_the_whole_tread_interval_in_both_directions() -> Result<()> {
        let (_, mut world) = world();
        for sign in [-1., 1.] {
            for frames in [4, 7, 10, 25] {
                let mut cam = StepCamera::default();
                let mut body = Character::from_eye(DVec3::new(1., 1.625, 1.));
                body.grounded = true;
                let dt = 0.144 / frames as f64;
                let mut previous = body.eye().y;
                let mut peak = 0f64;
                let mut missed = 0usize;
                for i in 0..frames * 13 {
                    if i % frames == 1 {
                        body.centre_m.y += sign * 0.1875;
                    }
                    let y = cam.follow(&mut world, &body, 0.116, 0.085, dt)?.y;
                    if i >= frames * 4 {
                        let rate = sign * (y - previous) * frames as f64 / 0.1875;
                        peak = peak.max(rate);
                        missed += usize::from(rate < 0.4);
                    }
                    previous = y;
                }
                assert!(peak <= 1.05 && missed <= 3,
                    "camera lurching at {frames} frames/tread ({peak}, {missed} stalls)");
            }
        }
        Ok(())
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

    /// A body walked into a wall, a post and a corner at several
    /// angles: once it is against them, how much it shakes. (A game's
    /// player, run into things in tight places, "jerks rapidly and
    /// oscillates".)
    #[test]
    fn a_body_pressed_against_things_does_not_shake() -> Result<()> {
        let cell = f64::from(VOXEL_M);
        let build = |what: usize| {
            let (edits, mut world) = world();
            edits.edit(|e| {
                for x in -40..120 {
                    for z in -120..120 {
                        e.set([x, -1, z], 1);
                    }
                }
                match what {
                    // a wall across the way
                    0 => {
                        for y in 0..40 {
                            for z in -120..120 {
                                e.set([48, y, z], 1);
                            }
                        }
                    }
                    // a post
                    1 => {
                        for y in 0..40 {
                            for (x, z) in [(48, 0), (49, 0), (48, 1), (49, 1)] {
                                e.set([x, y, z], 1);
                            }
                        }
                    }
                    // an inside corner
                    _ => {
                        for y in 0..40 {
                            for k in -120..120 {
                                e.set([48, y, k.min(60)], 1);
                                if k < 49 {
                                    e.set([k.max(-40), y, 40], 1);
                                }
                            }
                        }
                    }
                }
            });
            world.forget([-40, -1, -120], [120, 40, 120]);
            (edits, world)
        };
        let mut report = String::new();
        let mut worst = 0f64;
        for (what, name) in [(0, "a wall"), (1, "a post"), (2, "a corner")] {
            for degrees in [0f64, 12., 30., 45., 70.] {
                for speed in [2.96, 5.78] {
                    let (_edits, mut world) = build(what);
                    let mut body = Character::from_eye(DVec3::new(0.5, 1.625, 0.03));
                    body.grounded = true;
                    let (s, c) = degrees.to_radians().sin_cos();
                    let v = DVec3::new(c, 0., s) * speed;
                    let dt = 1. / 200.;
                    let mut track = Vec::new();
                    for _ in 0..500 {
                        body.step(&mut world, v, false, -9.81, dt)?;
                        track.push(body.centre_m);
                    }
                    // The last second: how often each of its two
                    // directions turned back, and how far it went back.
                    let tail = &track[300..];
                    let (mut turns, mut back) = (0, 0f64);
                    for axis in [0, 2] {
                        let mut last = 0f64;
                        for pair in tail.windows(2) {
                            let d = pair[1][axis] - pair[0][axis];
                            if d.abs() > 1e-9 {
                                if last != 0. && d.signum() != last {
                                    turns += 1;
                                    back = back.max(d.abs());
                                }
                                last = d.signum();
                            }
                        }
                    }
                    worst = worst.max(back);
                    if turns > 0 {
                        report += &format!(
                            "into {name} at {degrees} degrees, {speed} m/s: turned back {turns} times in a second, {:.3} m at the most ({:.1} cells)\n",
                            back,
                            back / cell
                        );
                    }
                }
            }
        }
        eprintln!("{report}(nothing above this line: it did not shake)");
        assert!(worst < 0.004, "{report}");
        Ok(())
    }

    /// A body goes along a wall that is not laid along the grid from
    /// the tip of one lip to the tip of the next, and the tips are not
    /// quite in a line. The place `Glide` gives to draw it at goes from
    /// side to side under a centimetre at a run, is never more than its
    /// leash from the body, is where the body is to the frame on a
    /// straight walk, and is not carried on past a body that stops dead
    /// at a wall.
    #[test]
    fn a_glide_takes_the_lips_of_a_wall_out_of_a_bodys_way() -> Result<()> {
        let cell = f64::from(VOXEL_M);
        let (edits, mut world) = world();
        edits.edit(|e| {
            for x in -330..330i64 {
                for z in -330..400 {
                    e.set([x, -1, z], 1);
                }
                // (a house's wall: by twos and a three, one in two
                // and a third)
                let face = 3 * x.div_euclid(7) + [0, 0, 1, 1, 2, 2, 2][x.rem_euclid(7) as usize];
                for z in 40 + face..52 + face {
                    for y in 0..40 {
                        e.set([x, y, z], 1);
                    }
                }
            }
        });
        world.forget([-330, -1, -330], [330, 40, 400]);
        let along = DVec3::new(7. / 3., 0., 1.).normalize();
        let out = DVec3::new(1., 0., -7. / 3.).normalize();
        let plan = |p: DVec3| DVec2::new(p.x, p.z);
        // From side to side of a straight line through a track's ends.
        let across = |track: &[DVec2]| {
            let way = (track[track.len() - 1] - track[0]).normalize();
            let side = |p: &DVec2| (*p - track[0]).perp_dot(way);
            let least = track.iter().map(side).fold(f64::MAX, f64::min);
            track.iter().map(side).fold(f64::MIN, f64::max) - least
        };
        // (what is drawn: under a centimetre at a sprint and under two
        // at a run; at a careful walk the lips come too slowly for
        // anything to be taken out of the body's own two centimetres)
        for (speed, dt, share) in [
            (5.78, 1. / 275., 0.009),
            (2.96, 1. / 275., 0.016),
            (5.78, 1. / 60., 0.009),
            (2.96, 1. / 60., 0.016),
            (1.13, 1. / 275., 0.022),
        ] {
            for degrees in [35f64, 60.] {
                let mut body = Character::from_eye(DVec3::new(0.03, 1.625, 1.5));
                body.grounded = true;
                let (s, c) = degrees.to_radians().sin_cos();
                let v = (-along * s - out * c) * speed;
                let mut glide = Glide::default();
                let frames = (if speed > 3. { 2.5 } else { 4. } / dt) as usize;
                let (mut bodies, mut drawn) = (Vec::new(), Vec::new());
                for _ in 0..frames {
                    body.step(&mut world, v, false, -9.81, dt)?;
                    let at = glide.follow(plan(body.centre_m), dt);
                    assert!(at.distance(plan(body.centre_m)) <= Glide::LEASH_M + 1e-12);
                    bodies.push(plan(body.centre_m));
                    drawn.push(at);
                }
                let tail = frames - (1. / dt) as usize;
                let (raw, smooth) = (across(&bodies[tail..]), across(&drawn[tail..]));
                if std::env::var("LV_REPORT").is_ok() {
                    println!(
                        "{speed} m/s at {:.0}, {degrees} degrees: {:.1} mm from side to side of the body's {:.1}",
                        1. / dt,
                        smooth * 1e3,
                        raw * 1e3
                    );
                }
                // The body itself rides the lips' tips, which on this
                // wall are not quite in a line: under half a voxel.
                // (Lip by lip it was 73 to 92 mm.)
                assert!(raw < 0.5 * cell, "{speed} m/s at {:.0}, {degrees} degrees: the body goes {raw} m from side to side", 1. / dt);
                assert!(
                    smooth < share,
                    "{speed} m/s at {:.0}, {degrees} degrees: {smooth} m from side to side of {raw}",
                    1. / dt
                );
                // And its heading with the lips out is along the wall.
                let heading = glide.velocity().normalize();
                assert!(
                    heading.dot(plan(-along)) > 0.96,
                    "{speed} m/s at {:.0}: heading {heading}",
                    1. / dt
                );
            }
        }
        // A straight walk over open ground from rest, a start and all:
        // drawn where the body is.
        let mut body = Character::from_eye(DVec3::new(0.03, 1.625, -6.));
        body.grounded = true;
        let mut glide = Glide::default();
        for i in 0..400 {
            let speed = (f64::from(i) * 0.04).min(5.78);
            body.step(&mut world, DVec3::new(0.6, 0., -0.8) * speed, false, -9.81, 1. / 275.)?;
            let at = glide.follow(plan(body.centre_m), 1. / 275.);
            assert!(at.distance(plan(body.centre_m)) < 1e-9, "{i}: {at} for {}", plan(body.centre_m));
        }
        // Run square on at a wall across the way: stopped dead, and
        // the place drawn stops with it, not a millimetre past.
        let (edits, mut world) = tests::world();
        edits.edit(|e| {
            for x in -40..200i64 {
                for z in -40..40 {
                    e.set([x, -1, z], 1);
                    if x == 96 {
                        for y in 0..40 {
                            e.set([x, y, z], 1);
                        }
                    }
                }
            }
        });
        world.forget([-40, -1, -40], [200, 40, 40]);
        let mut body = Character::from_eye(DVec3::new(0.03, 1.625, 0.03));
        body.grounded = true;
        let mut glide = Glide::default();
        for _ in 0..500 {
            body.step(&mut world, DVec3::X * 5.78, false, -9.81, 1. / 275.)?;
            let at = glide.follow(plan(body.centre_m), 1. / 275.);
            assert!(at.x <= body.centre_m.x + 1e-9 && at.distance(plan(body.centre_m)) < 1e-9);
        }
        assert_eq!(body.centre_m.x, 6. - body.half_m.x);
        // A cut is taken at once.
        assert_eq!(glide.follow(DVec2::new(900., 0.), 1. / 275.), DVec2::new(900., 0.));
        Ok(())
    }

    /// A wall that is not laid along the grid is a flight of lips in
    /// plan. A body run into one slantwise goes along it the way it was
    /// going, at about the pace its walk makes along the wall, and
    /// never back along it, nor further from it than a lip is deep. Met
    /// square on, it stops.
    #[test]
    fn a_body_run_slantwise_into_a_slantwise_wall_goes_along_it() -> Result<()> {
        let cell = f64::from(VOXEL_M);
        // The wall's face is `at(x)` voxels south, and it is a dozen
        // thick: one voxel further south every `run` voxels east, the
        // irregular one by twos and a three as a house's does.
        let faces: [(&str, f64, fn(i64) -> i64); 4] = [
            ("one in one", 1., |x| x),
            ("one in two", 2., |x| x.div_euclid(2)),
            ("one in two and a third", 7. / 3., |x| {
                3 * x.div_euclid(7) + [0, 0, 1, 1, 2, 2, 2][x.rem_euclid(7) as usize]
            }),
            ("one in four", 4., |x| x.div_euclid(4)),
        ];
        let mut report = String::new();
        for (name, run, face) in faces {
            let (edits, mut world) = world();
            edits.edit(|e| {
                for x in -330..330i64 {
                    for z in -330..400 {
                        e.set([x, -1, z], 1);
                    }
                    for z in 40 + face(x)..52 + face(x) {
                        for y in 0..40 {
                            e.set([x, y, z], 1);
                        }
                    }
                }
            });
            world.forget([-330, -1, -330], [330, 40, 400]);
            // Along the wall (east and south) and out of it.
            let along = DVec3::new(run, 0., 1.).normalize();
            let out = DVec3::new(1., 0., -run).normalize();
            for degrees in [0f64, 20., 40., 60., 80.] {
                for side in [1., -1.] {
                    for speed in [1.13, 2.96, 5.78] {
                        for dt in [1. / 275., 1. / 60.] {
                            // (a pace from the wall: against it well
                            // within the first half of the time)
                            let mut body = Character::from_eye(DVec3::new(0.03, 1.625, 1.5));
                            body.grounded = true;
                            let (s, c) = degrees.to_radians().sin_cos();
                            let v = (along * side * s - out * c) * speed;
                            // (long enough to be against the wall at
                            // a walk, and not off the end of it at a
                            // sprint)
                            let frames = (if speed > 3. { 2.5 } else { 4. } / dt) as usize;
                            let mut track = Vec::with_capacity(frames);
                            for _ in 0..frames {
                                let r = body.step(&mut world, v, false, -9.81, dt)?;
                                assert!(!r.inside && body.grounded, "{name}: {r:?}");
                                track.push(body.centre_m);
                            }
                            // The last second, by which it is against
                            // the wall: what was undone, and how far
                            // along the wall it got.
                            let tail = &track[frames - (1. / dt) as usize..];
                            // (Along the wall, the way it is going.
                            // Towards the wall and away it does go
                            // back and forth, by a lip's depth: the
                            // walk leans on the wall between lips.)
                            let (mut undone, mut furthest) = (0f64, f64::MIN);
                            let (mut near, mut far) = (f64::MAX, f64::MIN);
                            for p in tail {
                                let u = p.dot(along * side);
                                furthest = furthest.max(u);
                                undone = undone.max(furthest - u);
                                near = near.min(p.dot(out));
                                far = far.max(p.dot(out));
                            }
                            // (a lip's depth, and what a frame's walk
                            // is: a voxel's worth at a run at sixty
                            // frames a second)
                            let band = 1.1 * cell + 1.2 * speed * dt;
                            if far - near >= band && std::env::var("LV_REPORT").is_ok() {
                                for (i, p) in tail.iter().enumerate().step_by((0.05 / dt) as usize + 1) {
                                    println!(
                                        "   {:.2} s: {:+.2} voxels along, {:+.2} out, at {:.2} {:.2}",
                                        i as f64 * dt,
                                        (p.dot(along * side) - tail[0].dot(along * side)) / cell,
                                        (p.dot(out) - tail[0].dot(out)) / cell,
                                        p.x / cell,
                                        p.z / cell
                                    );
                                }
                            }
                            assert!(
                                far - near < band,
                                "{name}, {degrees} degrees, side {side}, {speed} m/s, dt {dt}: {} m to and from the wall",
                                far - near
                            );
                            let pace = (tail[tail.len() - 1] - tail[0]).dot(along * side) / (tail.len() - 1) as f64 / dt;
                            let wanted = speed * s;
                            report.push_str(&format!(
                                "{name}, {degrees} degrees {}, {speed} m/s at {:.0}: {pace:.2} of {wanted:.2} m/s along, {:.1} mm undone\n",
                                if side > 0. { "east" } else { "west" },
                                1. / dt,
                                undone * 1e3
                            ));
                            assert!(undone < 0.1 * cell, "{name}, {degrees} degrees, side {side}, {speed} m/s, dt {dt}: {undone} m undone\n{report}");
                            if degrees == 0. {
                                assert!(pace.abs() < 0.02, "{name}: creeps at {pace} m/s square on\n{report}");
                            } else if degrees >= 40. {
                                // (Faster than a true slide by up
                                // to a third where the wall's lips
                                // are long: along each the walk goes
                                // at its own pace.)
                                assert!(
                                    pace > 0.55 * wanted && pace < 1.45 * wanted,
                                    "{name}, {degrees} degrees, side {side}, {speed} m/s, dt {dt}: {pace} of {wanted} m/s\n{report}"
                                );
                            } else {
                                // (Nearly square on, the walk's own
                                // pace along a long lip is most of
                                // what it makes: up to twice a true
                                // slide, of a quarter of a walk.)
                                assert!(pace > -0.02 && pace < 2. * wanted + 0.05, "{name}: {pace} of {wanted}\n{report}");
                            }
                        }
                    }
                }
            }
        }
        if std::env::var("LV_REPORT").is_ok() {
            println!("{report}");
        }
        Ok(())
    }

    /// A post crossing the arm takes an eased arm in over a few
    /// frames, and a wall the lens would be inside takes it out at once.
    #[test]
    fn an_eased_arm_is_drawn_in_by_a_post_and_thrown_in_by_a_wall() {
        let (edits, mut world) = world();
        let cell = f64::from(VOXEL_M);
        let eye = DVec3::new(0.5, 8.5, 0.5) * cell;
        let offset = DVec3::X * 4.;
        let mut arm = SpringArm::default();
        let free = arm.follow_eased(&mut world, eye, offset, 0.10, 0.26, 0.035, 0.005).unwrap();
        assert_eq!(free, eye + offset);
        // A post a metre along the arm, one cell thick: the lens, three
        // metres beyond it, stands in the open.
        edits.edit(|e| {
            for y in 0..20 {
                e.set([16, y, 0], 1);
            }
        });
        world.forget([16, 0, 0], [16, 20, 0]);
        let mut rigid = arm;
        let snapped = rigid.follow(&mut world, eye, offset, 0.10, 0.26, 0.005).unwrap();
        assert!(snapped.distance(eye) < 1.);
        let first = arm.follow_eased(&mut world, eye, offset, 0.10, 0.26, 0.035, 0.005).unwrap();
        // (a tenth of the way in the first frame, where the rigid arm
        // went three metres)
        assert!((3.5..3.9).contains(&first.distance(eye)), "{}", first.distance(eye));
        let mut at = first;
        for _ in 0..80 {
            at = arm.follow_eased(&mut world, eye, offset, 0.10, 0.26, 0.035, 0.005).unwrap();
        }
        assert!((at.distance(eye) - snapped.distance(eye)).abs() < 0.01);
        // The same in one long frame as in several short ones.
        let (mut one, mut many) = (SpringArm::default(), SpringArm::default());
        one.length_m = Some(4.);
        many.length_m = Some(4.);
        let a = one.follow_eased(&mut world, eye, offset, 0.10, 0.26, 0.035, 0.03).unwrap();
        let mut b = eye;
        for _ in 0..3 {
            b = many.follow_eased(&mut world, eye, offset, 0.10, 0.26, 0.035, 0.01).unwrap();
        }
        assert!(a.distance(b) < 1e-9);
        // A wall three cells thick where the lens is: out of it at once.
        let mut walled = SpringArm { length_m: Some(4.) };
        edits.edit(|e| {
            for x in 62..=66 {
                for y in 0..20 {
                    for z in -4..=4 {
                        e.set([x, y, z], 1);
                    }
                }
            }
        });
        world.forget([62, 0, -4], [66, 20, 4]);
        let out = walled.follow_eased(&mut world, eye, offset, 0.10, 0.26, 0.035, 0.005).unwrap();
        assert!(out.distance(eye) < 1., "{}", out.distance(eye));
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
    fn a_walker_goes_round_a_door_casing_and_a_clipped_jamb_but_not_a_wall() -> Result<()> {
        use voxel_engine::edit::Shape;
        let unit = f64::from(VOXEL_M);
        let walk = |c: &mut Character, ground: &mut WorldVoxels, v: DVec3, frames: usize| -> Result<()> {
            for _ in 0..frames {
                let before = c.centre_m;
                c.step(ground, v, false, -9.81, 0.004)?;
                // (aside at about the pace of the walk: no jump)
                assert!(c.centre_m.distance(before) < 2.6 * v.length() * 0.004 + 1e-9);
            }
            Ok(())
        };
        // A floor, a wall along x at z = 1 m, and a casing two voxels
        // proud of it at x = 2 m.
        let (edited, mut ground) = world();
        edited.edit(|e| {
            e.fill(Shape::Box { lo: [-64, -2, -64], hi: [160, -1, 64] }, 1);
            e.fill(Shape::Box { lo: [-64, 0, 16], hi: [160, 40, 18] }, 1);
            e.fill(Shape::Box { lo: [32, 0, 14], hi: [33, 40, 15] }, 1);
        });
        let mut c = Character::from_eye(DVec3::new(0., 1.625, 0.));
        c.grounded = true;
        // Pressed to the wall and walking along it: past the casing.
        walk(&mut c, &mut ground, DVec3::new(2., 0., 1.5), 700)?;
        assert!(c.centre_m.x > 3., "stopped at {}", c.centre_m.x);
        assert!((c.centre_m.z - (1. - c.half_m.z)).abs() < 1e-9, "left the wall: {}", c.centre_m.z);
        assert!(c.grounded);
        // (and leaning into the wall harder than walking along it)
        let mut c = Character::from_eye(DVec3::new(0., 1.625, 0.));
        c.grounded = true;
        walk(&mut c, &mut ground, DVec3::new(1.5, 0., 2.), 900)?;
        assert!(c.centre_m.x > 3., "stopped at {}", c.centre_m.x);
        assert!((c.centre_m.z - (1. - c.half_m.z)).abs() < 1e-9);

        // Square on to a wall across the way: stopped, and not moved aside.
        let (edited, mut ground) = world();
        edited.edit(|e| {
            e.fill(Shape::Box { lo: [-64, -2, -64], hi: [160, -1, 64] }, 1);
            e.fill(Shape::Box { lo: [32, 0, -64], hi: [33, 40, 64] }, 1);
        });
        let mut c = Character::from_eye(DVec3::new(0., 1.625, 0.3));
        c.grounded = true;
        walk(&mut c, &mut ground, DVec3::X * 3., 400)?;
        assert_eq!(c.centre_m.x, 2. - c.half_m.x);
        assert_eq!(c.centre_m.z, 0.3);

        // A doorway twelve voxels wide in that wall, met two voxels off
        // its line: through it. Met five off: stopped at the jamb.
        for (off, through) in [(2., true), (5., false)] {
            let (edited, mut ground) = world();
            edited.edit(|e| {
                e.fill(Shape::Box { lo: [-64, -2, -64], hi: [160, -1, 64] }, 1);
                e.fill(Shape::Box { lo: [32, 0, -64], hi: [33, 40, -7] }, 1);
                e.fill(Shape::Box { lo: [32, 0, 6], hi: [33, 40, 64] }, 1);
            });
            // (the opening runs from -6 to +6 voxels: a box ten wide
            // fits with one to spare either side)
            let mut c = Character::from_eye(DVec3::new(0., 1.625, (1. + off) * unit));
            c.grounded = true;
            walk(&mut c, &mut ground, DVec3::X * 3., 500)?;
            assert_eq!(c.centre_m.x > 2.5, through, "{off} voxels off: at {}", c.centre_m.x);
        }

        // A post on a beam one voxel wide, which the walker has only
        // an edge of a sole on: stepping aside would be stepping off.
        let (edited, mut ground) = world();
        edited.edit(|e| {
            e.fill(Shape::Box { lo: [-64, -2, 5], hi: [160, -1, 5] }, 1);
            e.fill(Shape::Box { lo: [32, 0, 5], hi: [33, 40, 5] }, 1);
        });
        let mut c = Character::from_eye(DVec3::new(0., 1.625, 0.0625));
        c.grounded = true;
        walk(&mut c, &mut ground, DVec3::X * 3., 400)?;
        assert!(c.grounded && c.eye().y == 1.625);
        assert_eq!(c.centre_m.x, 2. - c.half_m.x);
        Ok(())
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
