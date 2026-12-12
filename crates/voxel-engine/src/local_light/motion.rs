//! Recent influence of moving point lights, in absolute metres until
//! frame preparation. A cache entry outside the swept bounds is still
//! valid if its previous visit falls inside the retained time span.
//! Older visits refresh conservatively, even after a camera jump.
use super::{edit::LightUpdate, emits, PointLight};

const TICK: u64 = 8; // lcStamp
const WINDOW: u64 = 8 * TICK;
const STALE: u64 = 96; // LC_STALE

#[derive(Clone, Copy)]
struct Bounds {
    lo: [f64; 3],
    hi: [f64; 3],
}

impl Bounds {
    fn of(l: &PointLight) -> Self {
        let r = f64::from(l.radius_m);
        Self {
            lo: l.position.map(|p| p - r),
            hi: l.position.map(|p| p + r),
        }
    }

    fn include(&mut self, other: Self) {
        for k in 0..3 {
            self.lo[k] = self.lo[k].min(other.lo[k]);
            self.hi[k] = self.hi[k].max(other.hi[k]);
        }
    }
}

#[derive(Default)]
pub(crate) struct Motion {
    last: Option<u64>,
    previous: Option<Bounds>,
    current: Option<Bounds>,
}

impl Motion {
    /// A rebuild can replace lights anywhere. A single-row change
    /// covers both spheres so that old illumination is removed.
    pub fn record(&mut self, frame: u64, update: &LightUpdate) -> bool {
        let changed = match update {
            LightUpdate::Rebuild(_) => Bounds {
                lo: [f64::from(f32::MIN); 3],
                hi: [f64::from(f32::MAX); 3],
            },
            LightUpdate::Splice { old, new, .. } => {
                let mut spheres = old.iter().chain(new).filter(|p| emits(p)).map(Bounds::of);
                let Some(mut b) = spheres.next() else {
                    return false;
                };
                if let Some(next) = spheres.next() {
                    b.include(next);
                }
                b
            }
        };
        self.add(frame, changed);
        true
    }

    fn add(&mut self, frame: u64, changed: Bounds) {
        let bucket = frame / WINDOW;
        if let Some(last) = self.last {
            let elapsed = bucket - last / WINDOW;
            if elapsed > 0 {
                self.previous = if elapsed == 1 { self.current } else { None };
                self.current = None;
            }
        }
        if let Some(b) = self.current.as_mut() {
            b.include(changed);
        } else {
            self.current = Some(changed);
        }
        self.last = Some(frame);
    }

    /// w of the low corner is the time since the latest change plus
    /// one. The high corner carries the number of complete ticks for
    /// which the box covers every changed lamp. Both use light-cache
    /// ticks. Zero in the low corner disables testing in static scenes.
    pub fn params(&self, frame: u64, origin: [f64; 3]) -> [[f32; 4]; 2] {
        let (Some(last), Some(mut bounds)) = (self.last, self.current) else {
            return [[0.; 4]; 2];
        };
        if let Some(other) = self.previous {
            bounds.include(other);
        }
        let retained_since = (last / WINDOW).saturating_sub(1) * WINDOW;
        let offset = |point: [f64; 3], k: usize| (point[k] - origin[k]) as f32;
        let corner = |point: [f64; 3], ticks: u64| {
            [
                offset(point, 0),
                offset(point, 1),
                offset(point, 2),
                ticks as f32,
            ]
        };
        [
            corner(bounds.lo, 1 + ((frame - last) / TICK).min(STALE)),
            corner(bounds.hi, ((frame - retained_since) / TICK).min(STALE)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_light::LightTree;

    fn lamp(x: f64) -> PointLight {
        PointLight {
            position: [x, 3., -2_000_000.0625],
            radius_m: 4.,
            color: [1.; 3],
            intensity: 10.,
        }
    }

    #[test]
    fn unchanged_and_unlit_rows_leave_the_cache_alone() {
        let mut changes = Motion::default();
        let mut tree = LightTree::build(&[lamp(0.)]).unwrap();
        let update = tree.prepare(&[lamp(0.)]).unwrap();
        assert!(!changes.record(1, &update));
        let off = PointLight {
            intensity: 0.,
            ..lamp(2.)
        };
        let update = tree.prepare(&[lamp(0.), off]).unwrap();
        assert!(!changes.record(2, &update));
        tree.apply(update);
        let update = tree.prepare(&[lamp(0.)]).unwrap();
        assert!(!changes.record(3, &update));
        assert_eq!(changes.params(400, [0.; 3]), [[0.; 4]; 2]);
    }

    #[test]
    fn retains_departed_spheres_and_rebases_on_both_signs() {
        let mut changes = Motion::default();
        let origin = [2_000_000., 2., -2_000_000.];
        let mut tree = LightTree::build(&[lamp(origin[0] - 0.0625)]).unwrap();
        for (frame, x) in [(63, 2.), (64, 8.), (127, 16.), (128, 24.)] {
            let update = tree.prepare(&[lamp(origin[0] + x)]).unwrap();
            assert!(changes.record(frame, &update));
            tree.apply(update);
            let [lo, hi] = changes.params(frame, origin);
            assert_eq!(lo[0], if frame == 128 { -2. } else { -4.0625 });
            assert_eq!(lo[1..], [-3., -4.0625, 1.]);
            assert_eq!(hi[..3], [x as f32 + 4., 5., 3.9375]);
        }
        let [lo, hi] = changes.params(136, origin);
        assert_eq!(lo[3], 2.);
        assert_eq!(hi[3], 9.);
    }

    #[test]
    fn every_slot_stagger_covers_missed_edits_including_at_stamp_wrap() {
        // A texel outside both retained windows may still carry a
        // light's previous position. Revisit after arbitrarily many
        // intervening moves and check the shader's age gates.
        let mut changes = Motion::default();
        let mut edits = Vec::new();
        let base = 65536 * TICK - 293;
        for dt in 0..630 {
            let now = base + dt;
            if dt % 5 == 0 && !(80..265).contains(&dt) {
                let l = lamp(dt as f64 * 30.);
                edits.push((now, l.position[0]));
                changes.add(now, Bounds::of(&l));
            }
            let [lo, hi] = changes.params(now, [0.; 3]);
            for &(when, x) in &edits {
                let inside = lo[0] <= x as f32 && hi[0] >= x as f32;
                for lag in [1, 7, 8, 14, 32, 87] {
                    let previous = when - lag;
                    for slot in 0..8 {
                        let stamp = |f| ((f + slot) / TICK) & 0xffffu64;
                        let age = (stamp(now).wrapping_sub(stamp(previous)) & 0xffff) as f32;
                        assert!(age + 1. >= lo[3] && (age >= hi[3] || inside));
                    }
                }
            }
        }
    }
}
