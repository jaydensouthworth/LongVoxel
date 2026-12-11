//! CPU preparation for the moving voxel draw list. Reuse memory across
//! frames. The mapped upload is write-only and receives one contiguous copy.
use super::{where_key, BodyInstance, MAX_BODIES, RELIGHT_EVERY, RELIGHT_MAX};
use std::cmp::Reverse;

#[derive(Default)]
struct DrawOrder {
    keys: Vec<u64>,
    instances: Vec<BodyInstance>,
}

impl DrawOrder {
    /// Nearest first permits early depth rejection. Sort compact distance
    /// keys rather than moving entire instances at every comparison.
    fn prepare(
        &mut self,
        input: &[BodyInstance],
        accept: impl Fn(f32) -> bool,
    ) -> &mut [BodyInstance] {
        self.instances.clear();
        if input.is_empty() {
            return &mut self.instances;
        }
        if input.len() == 1 {
            if accept(input[0].model) {
                self.instances.push(input[0]);
            }
        } else {
            let keys = &mut self.keys;
            keys.clear();
            // A host slice larger than this would need over 300 GiB for
            // instance data alone. GPU instance indices are 32 bits.
            assert!(u32::try_from(input.len()).is_ok());
            keys.extend(
                input
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| accept(b.model))
                    .map(|(i, b)| {
                        let [x, y, z] = b.pos;
                        let d2 = x * x + y * y + z * z;
                        // Positive f32 bit patterns order by distance. Equal
                        // distances preserve submission order, even at the cutoff.
                        (u64::from(d2.to_bits()) << 32) | i as u64
                    }),
            );
            if keys.len() > MAX_BODIES {
                keys.select_nth_unstable(MAX_BODIES);
                keys.truncate(MAX_BODIES);
            }
            keys.sort_unstable();
            self.instances
                .extend(keys.iter().map(|&key| input[key as u32 as usize]));
        }
        distinct_slots(&mut self.instances);
        &mut self.instances
    }
}

/// If the host submits exactly the previous poses (e.g. a paused
/// viewport), the two in-flight slots can share CPU preparation. Each
/// GPU slot must still receive its own copy once. The camera-dependent
/// lighting queue runs separately even when nothing needs uploading.
#[derive(Default)]
pub(super) struct DrawCache {
    order: DrawOrder,
    previous: Vec<BodyInstance>,
    valid: bool,
    sun: Option<glam::Vec3>,
    uploaded: [bool; 2],
}

impl DrawCache {
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    pub fn instances(&self) -> &[BodyInstance] {
        &self.order.instances
    }

    /// Return whether this GPU slot needs the prepared instances and tree.
    pub fn update(
        &mut self,
        input: &[BodyInstance],
        bounds: &mut super::bounds::Bounds,
        sun: Option<glam::Vec3>,
        parity: usize,
    ) -> bool {
        if !self.valid
            || bytemuck::cast_slice::<_, u8>(&self.previous) != bytemuck::cast_slice(input)
        {
            // Do not retain an unbounded copy of a host's rejected overflow.
            self.valid = input.len() <= MAX_BODIES;
            self.previous.clear();
            if self.valid {
                self.previous.extend_from_slice(input);
            }
            let bodies = self.order.prepare(input, |m| bounds.has_model(m));
            bounds.build(bodies);
            bounds.assign_sun_candidates(bodies, sun);
            self.sun = sun;
            self.uploaded = [false; 2];
        } else if self.sun != sun {
            bounds.assign_sun_candidates(&mut self.order.instances, sun);
            self.sun = sun;
            self.uploaded = [false; 2];
        }
        !std::mem::replace(&mut self.uploaded[parity], true)
    }
}

// The default host derives a slot from an unbounded entity ID modulo
// MAX_BODIES. Two visible IDs can alias. Allow only one writer to each
// lighting cell, retaining all unambiguous preferences before using holes.
fn distinct_slots(bodies: &mut [BodyInstance]) {
    let mut used = [0u64; MAX_BODIES.div_ceil(64)];
    let mut conflicts = false;
    for b in bodies.iter_mut() {
        let slot = b.slot as usize;
        if slot < MAX_BODIES && b.slot == slot as f32 {
            let bit = 1u64 << (slot % 64);
            let word = &mut used[slot / 64];
            if *word & bit == 0 {
                *word |= bit;
                continue;
            }
        }
        b.slot = -1.;
        conflicts = true;
    }
    if conflicts {
        let mut word = 0;
        for b in bodies.iter_mut().filter(|b| b.slot < 0.) {
            while used[word] == u64::MAX {
                word += 1;
            }
            let bit = used[word].trailing_ones();
            used[word] |= 1u64 << bit;
            b.slot = (word * 64 + bit as usize) as f32;
        }
    }
}

#[derive(Default)]
pub(super) struct Relight {
    eligible: Vec<(Reverse<u64>, u32)>,
}

impl Relight {
    /// Changed poses first, then oldest first within each group. Distance
    /// breaks ties. Lighting only the nearest moving bodies would starve
    /// the others while more than one frame's budget keep moving.
    pub fn choose(
        &mut self,
        bodies: &[BodyInstance],
        cam: &[f64; 3],
        lit: &[(u64, u64)],
        frame: u64,
    ) -> &[(Reverse<u64>, u32)] {
        let list = &mut self.eligible;
        list.clear();
        for (i, b) in bodies.iter().enumerate() {
            let (was, when) = lit[b.slot as usize];
            let age = frame - when;
            let changed = was != where_key(cam, b);
            if changed || age >= RELIGHT_EVERY {
                let priority = (u64::from(changed) << 63) | age.min(i64::MAX as u64);
                list.push((Reverse(priority), i as u32));
            }
        }
        if list.len() > RELIGHT_MAX {
            list.select_nth_unstable(RELIGHT_MAX);
            list.truncate(RELIGHT_MAX);
        }
        list.sort_unstable();
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bodies::{bounds::Bounds, PREFAB_BASE};
    use glam::Vec3;

    fn sample(i: usize) -> BodyInstance {
        BodyInstance {
            pos: [
                ((i * 997) % 1009) as f32,
                ((i * 7877) % 1201) as f32,
                ((i * 4567) % 4409) as f32,
            ],
            slot: (i % MAX_BODIES) as f32,
            rot: [0., 0., 0., 1.],
            model: i as f32,
            ..Default::default()
        }
    }

    #[test]
    fn cached_bounds_follow_both_slots_camera_relative_poses_sun_and_model_edits() {
        let mut cache = DrawCache::default();
        let mut bounds = Bounds::default();
        let mut input = [sample(0), sample(0)];
        input[1].pos[1] = 2.;
        let sun = Some(Vec3::Y);
        let low_sun = Some(Vec3::new(1., 0.1, 0.).normalize());
        assert!(cache.update(&input, &mut bounds, sun, 0));
        assert!(cache.instances().is_empty());
        bounds.models.push([8; 3]);
        cache.invalidate();
        assert!(cache.update(&input, &mut bounds, sun, 0));
        assert_eq!(cache.instances()[0].spare[2], 2.);
        assert_eq!(bounds.nodes().len(), 3);
        assert!(cache.update(&input, &mut bounds, sun, 1));
        assert!(!cache.update(&input, &mut bounds, sun, 1));
        assert!(!cache.update(&input, &mut bounds, sun, 0));
        assert!(cache.update(&input, &mut bounds, low_sun, 0));
        assert_eq!(cache.instances()[0].spare[2], 0.);
        input[1].pos = [2., 0., 0.];
        assert!(cache.update(&input, &mut bounds, low_sun, 0));
        assert_eq!(cache.instances()[0].spare[2], 2.);
        input[1].cut[3] = 0.1;
        assert!(cache.update(&input, &mut bounds, low_sun, 1));
        assert!(cache.update(&input, &mut bounds, low_sun, 0));
        bounds.models[0] = [16; 3];
        cache.invalidate();
        assert!(cache.update(&input, &mut bounds, low_sun, 0));
        assert!(bounds.nodes()[0].hi[0] > 2.9);
        assert!(cache.update(&[], &mut bounds, low_sun, 0));
        assert!(bounds.nodes().is_empty() && cache.instances().is_empty());
    }

    #[test]
    fn dynamic_only_and_prefab_only_lists_drop_missing_models_before_culling() {
        let mut bounds = Bounds::default();
        let mut cache = DrawCache::default();
        let mut input = vec![sample(0); MAX_BODIES + 1];
        input.last_mut().unwrap().model = PREFAB_BASE as f32;
        input.last_mut().unwrap().pos[0] = 100.;
        bounds.prefabs.push([12; 3]);
        assert!(cache.update(&input, &mut bounds, None, 1));
        assert_eq!(cache.instances().len(), 1);
        assert_eq!(cache.instances()[0].model, PREFAB_BASE as f32);
        bounds.prefabs.clear();
        bounds.models = vec![[0; 3], [4; 3]];
        input.last_mut().unwrap().model = 1.;
        cache.invalidate();
        assert!(cache.update(&input, &mut bounds, None, 1));
        assert_eq!(cache.instances().len(), 1);
        assert_eq!(cache.instances()[0].model, 1.);
        assert!(cache.update(&[], &mut bounds, None, 1));
        assert!(cache.instances().is_empty());
    }

    #[test]
    fn nearest_visible_instances_have_distinct_in_range_slots() {
        let mut order = DrawOrder::default();
        let mut input: Vec<_> = (0..MAX_BODIES * 3 + 1).map(sample).collect();
        for b in input.iter_mut().step_by(3) {
            b.pos = [0.; 3];
        }
        let mut reference = input.clone();
        let dist = |b: &BodyInstance| b.pos.iter().map(|x| x * x).sum::<f32>();
        reference.sort_by(|a, b| dist(a).total_cmp(&dist(b)));
        let result = order.prepare(&input, |_| true);
        assert_eq!(result.len(), MAX_BODIES);
        let mut seen = [false; MAX_BODIES];
        for (b, wanted) in result.iter().zip(reference) {
            assert_eq!(b.model, wanted.model);
            assert!(!std::mem::replace(&mut seen[b.slot as usize], true));
        }
        assert!(order.prepare(&[], |_| true).is_empty());
        for b in &mut input {
            b.pos = sample(b.model as usize).pos;
            b.slot = 1.;
        }
        let result = order.prepare(&input, |_| true);
        assert_eq!(result[0].slot, 1.);
        assert!(result
            .windows(2)
            .all(|pair| dist(&pair[0]) <= dist(&pair[1])));
        seen.fill(false);
        for b in result {
            assert!(!std::mem::replace(&mut seen[b.slot as usize], true));
        }
    }

    #[test]
    fn slot_fallback_respects_other_preferences_and_repairs_invalid_indices() {
        let input =
            [0., 0., 3., 1., f32::NAN, -1., 0.5, MAX_BODIES as f32].map(|slot| BodyInstance {
                slot,
                ..Default::default()
            });
        let mut order = DrawOrder::default();
        let result = order.prepare(&input, |_| true);
        assert_eq!(
            result.iter().map(|b| b.slot as u32).collect::<Vec<_>>(),
            [0, 2, 3, 1, 4, 5, 6, 7]
        );
        assert_eq!(order.prepare(&input[4..5], |_| true)[0].slot, 0.);
        assert_eq!(order.prepare(&input[2..3], |_| true)[0].slot, 3.);
    }

    #[test]
    fn relight_rotation_is_fair_and_prioritises_changes_then_age_and_distance() {
        let mut queue = Relight::default();
        let mut input: Vec<_> = (0..MAX_BODIES).map(sample).collect();
        let mut lit = vec![(u64::MAX, 0); input.len()];
        let cam = [0.; 3];
        for frame in 1..=MAX_BODIES.div_ceil(RELIGHT_MAX) {
            for b in &mut input {
                b.pos[1] += 0.01;
            }
            let chosen = queue.choose(&input, &cam, &lit, frame as u64);
            assert_eq!(chosen.len(), RELIGHT_MAX);
            let start = (frame - 1) * RELIGHT_MAX;
            assert_eq!(chosen[0].1 as usize, start);
            for &(_, i) in chosen {
                lit[i as usize] = (where_key(&cam, &input[i as usize]), frame as u64);
            }
        }
        assert!(lit.iter().all(|&(_, frame)| frame != 0));
        let now = 1024;
        for (i, b) in input.iter().enumerate() {
            lit[i] = (where_key(&cam, b), now - 1);
        }
        lit[0].1 = now - RELIGHT_EVERY;
        lit[1].1 = now - RELIGHT_EVERY - 1;
        lit[2].1 = now - RELIGHT_EVERY + 1;
        input[3].pos[0] += 1.;
        input[5].pos[0] += 1.;
        let list = queue.choose(&input, &cam, &lit, now);
        assert_eq!(list.iter().map(|v| v.1).collect::<Vec<_>>(), [3, 5, 1, 0]);
    }

    #[test]
    #[ignore = "CPU timing"]
    fn time_paused_and_moving_draw_preparation() {
        use std::{hint::black_box, time::Instant};
        let lit = vec![(u64::MAX, 0); MAX_BODIES];
        let sun = Some(Vec3::new(-1., 1., 0.2).normalize());
        for count in [1, 128, MAX_BODIES] {
            let mut input: Vec<_> = (0..count)
                .map(|i| BodyInstance {
                    model: 0.,
                    pos: [
                        2. * (i % 64) as f32,
                        (i % 7) as f32 * 0.5,
                        (i / 64) as f32 * 1.75,
                    ],
                    rot: glam::Quat::from_rotation_y(i as f32 * 0.07).into(),
                    ..sample(i)
                })
                .collect();
            let mut bounds = Bounds::default();
            bounds.models.push([12; 3]);
            let mut cache = DrawCache::default();
            let mut queue = Relight::default();
            for moving in [true, false] {
                let mut us = Vec::new();
                for i in 0..450 {
                    if moving {
                        input[0].pos[0] = (i % 2) as f32 * 0.01;
                    }
                    let start = Instant::now();
                    let upload = cache.update(black_box(&input), &mut bounds, sun, i % 2);
                    let list =
                        queue.choose(black_box(cache.instances()), &[0.; 3], black_box(&lit), 200);
                    black_box(list);
                    if i >= 50 {
                        us.push(start.elapsed().as_secs_f64() * 1e6);
                        assert_eq!(upload, moving);
                    }
                }
                us.sort_by(f64::total_cmp);
                eprintln!("{count} bodies, moving {moving}, order, hierarchy and lighting p50/p99 {:.2}/{:.2} us", us[200], us[396]);
            }
        }
    }

    #[test]
    #[ignore = "CPU timing"]
    fn time_moving_draw_order_and_relight_selection() {
        use std::{hint::black_box, time::Instant};
        let mut order = DrawOrder::default();
        let mut queue = Relight::default();
        let lit: Vec<_> = (0..MAX_BODIES)
            .map(|i| (u64::MAX, (i % 153) as u64))
            .collect();
        for count in [1, 128, MAX_BODIES, MAX_BODIES * 2] {
            let input: Vec<_> = (0..count).map(sample).collect();
            let mut us = Vec::new();
            for i in 0..1100 {
                let start = Instant::now();
                let bodies = order.prepare(black_box(&input), |_| true);
                let list = queue.choose(black_box(bodies), &[0.; 3], black_box(&lit), 200);
                black_box(list);
                if i >= 100 {
                    us.push(start.elapsed().as_secs_f64() * 1e6);
                }
            }
            us.sort_by(f64::total_cmp);
            eprintln!(
                "{} inputs, draw order and lighting queue p50/p99 {:.2}/{:.2} us",
                count, us[500], us[990]
            );
        }
    }
}
