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

/// A conservative horizontal mask alongside the swept box. A rebalance
/// while travelling can add lamps at one edge and drop them at the
/// other edge, leaving every receiver in between unchanged. Keep the
/// two edges separate even when the update spans the whole view.
#[derive(Default)]
struct Sectors([u32; 32]);

impl Sectors {
    fn mark(&mut self, b: Bounds) {
        // Eight metre sectors, folded every 256 metres. Allow for
        // the four metre bounce, a 1.5-cell ray bias and a shared
        // receiver within a one metre texel. Wider texels use the box.
        const PAD: f64 = 7.;
        if b.lo
            .into_iter()
            .chain(b.hi)
            .any(|v| v.abs() > (1u64 << 46) as f64)
        {
            self.0.fill(u32::MAX);
            return;
        }
        let cells = |k: usize| {
            let lo = ((b.lo[k] - PAD) / 8.).floor() as i64;
            let hi = ((b.hi[k] + PAD) / 8.).floor() as i64;
            lo..=hi.min(lo + 31)
        };
        let bits = cells(0).fold(0u32, |bits, x| bits | 1 << (x & 31));
        for z in cells(2) {
            self.0[z as usize & 31] |= bits;
        }
    }
}

#[derive(Default)]
pub(crate) struct Motion {
    last: Option<u64>,
    previous: Option<Bounds>,
    current: Option<Bounds>,
    old: Sectors,
    recent: Sectors,
}

impl Motion {
    // A rebuild has a new row order. Compare multisets of emitting
    // sources, including duplicate lamps. A reorder still uploads its
    // tree but does not invalidate any incident light.
    pub fn record(&mut self, frame: u64, before: &super::LightTree, update: &LightUpdate) -> bool {
        let mut changed = false;
        let mut mark = |light: &PointLight| {
            self.add(frame, Bounds::of(light));
            changed = true;
        };
        match update {
            LightUpdate::Splice { old, new, .. } => {
                for l in old.iter().chain(new).filter(|l| emits(l)) {
                    mark(l);
                }
            }
            LightUpdate::Rebuild(after) => {
                // Bound temporary storage even for a mass replacement.
                if before.len().max(after.len()) > 32_768 {
                    self.add(
                        frame,
                        Bounds {
                            lo: [f64::from(f32::MIN); 3],
                            hi: [f64::from(f32::MAX); 3],
                        },
                    );
                    return true;
                }
                let key = |l: &PointLight| {
                    (
                        l.position.map(f64::to_bits),
                        l.color.map(f32::to_bits),
                        l.radius_m.to_bits(),
                        l.intensity.to_bits(),
                    )
                };
                let sorted = |t: &super::LightTree| {
                    let mut lights: Vec<_> = t.authored.iter().copied().filter(emits).collect();
                    lights.sort_unstable_by_key(&key);
                    lights.into_iter().peekable()
                };
                let (mut a, mut b) = (sorted(before), sorted(after));
                while let (Some(l), Some(r)) = (a.peek(), b.peek()) {
                    use std::cmp::Ordering::*;
                    let order = key(l).cmp(&key(r));
                    match order {
                        Less => mark(l),
                        Greater => mark(r),
                        Equal => {}
                    }
                    if order != Greater {
                        a.next();
                    }
                    if order != Less {
                        b.next();
                    }
                }
                for l in a.chain(b) {
                    mark(&l);
                }
            }
        }
        changed
    }

    pub fn sectors(&self) -> [[u32; 4]; 8] {
        std::array::from_fn(|i| {
            std::array::from_fn(|k| {
                let row = 4 * i + k;
                self.old.0[row] | self.recent.0[row]
            })
        })
    }

    fn add(&mut self, frame: u64, changed: Bounds) {
        let bucket = frame / WINDOW;
        if let Some(last) = self.last {
            let elapsed = bucket - last / WINDOW;
            if elapsed > 0 {
                self.previous = if elapsed == 1 { self.current } else { None };
                self.current = None;
                self.old = if elapsed == 1 {
                    std::mem::take(&mut self.recent)
                } else {
                    self.recent = Sectors::default();
                    Sectors::default()
                };
            }
        }
        if let Some(b) = self.current.as_mut() {
            b.include(changed);
        } else {
            self.current = Some(changed);
        }
        self.recent.mark(changed);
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

    fn dirty(changes: &Motion, x: f64, z: f64) -> bool {
        let sectors = changes.sectors();
        let at = |m: f64| ((m * 16.).floor() as i64 as usize >> 7) & 31;
        let (i, j) = (at(x), at(z));
        sectors[j >> 2][j & 3] & (1 << i) != 0
    }

    #[test]
    fn streamed_ring_does_not_relight_the_middle_of_the_view() {
        let mut changes = Motion::default();
        let off = lamp(96.).position[2];
        for sign in [-1., 1.] {
            let base = sign * (1u64 << 41) as f64;
            let a = lamp(base - 69.);
            let b = lamp(base);
            let c = lamp(base + 72.);
            let mut tree = LightTree::build(&[a, a, b]).unwrap();
            let update = tree.prepare(&[b, a, a]).unwrap();
            assert!(!changes.record(62, &tree, &update));
            tree.apply(update);
            let update = tree.prepare(&[a, b, c]).unwrap();
            // Remove one copy of a, add c. The reorder leaves b lit.
            assert!(changes.record(63, &tree, &update));
            assert!(!dirty(&changes, base, off));
            for x in [base - 69., base + 72.] {
                for offset in [-10.5, 0., 10.5] {
                    assert!(dirty(&changes, x + offset, off));
                    assert!(dirty(&changes, x, off + offset));
                }
            }
            tree.apply(update);
            let update = tree
                .prepare(&[
                    a,
                    PointLight {
                        intensity: 0.1,
                        ..b
                    },
                    c,
                ])
                .unwrap();
            assert!(changes.record(64, &tree, &update));
            for x in [base - 69., base, base + 72.] {
                assert!(dirty(&changes, x, off));
            }
            tree.apply(update);
            let update = tree.prepare(&[a, b, c]).unwrap();
            assert!(changes.record(193, &tree, &update));
            assert!(dirty(&changes, base, off));
            assert!(!dirty(&changes, base + 72., off));
            changes = Motion::default();
        }
    }

    #[test]
    fn unchanged_and_unlit_rows_leave_the_cache_alone() {
        let mut changes = Motion::default();
        let mut tree = LightTree::build(&[lamp(0.)]).unwrap();
        let update = tree.prepare(&[lamp(0.)]).unwrap();
        assert!(!changes.record(1, &tree, &update));
        let off = PointLight {
            intensity: 0.,
            ..lamp(2.)
        };
        let update = tree.prepare(&[lamp(0.), off]).unwrap();
        assert!(!changes.record(2, &tree, &update));
        tree.apply(update);
        let update = tree.prepare(&[lamp(0.)]).unwrap();
        assert!(!changes.record(3, &tree, &update));
        assert_eq!(changes.params(400, [0.; 3]), [[0.; 4]; 2]);
    }

    #[test]
    fn retains_departed_spheres_and_rebases_on_both_signs() {
        let mut changes = Motion::default();
        let origin = [2_000_000., 2., -2_000_000.];
        let mut tree = LightTree::build(&[lamp(origin[0] - 0.0625)]).unwrap();
        for (frame, x) in [(63, 2.), (64, 8.), (127, 16.), (128, 24.)] {
            let update = tree.prepare(&[lamp(origin[0] + x)]).unwrap();
            assert!(changes.record(frame, &tree, &update));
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
                let inside = lo[0] <= x as f32
                    && hi[0] >= x as f32
                    && dirty(&changes, x, lamp(x).position[2]);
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
