//! Keep illumination outside local voxel edits. Folding the horizontal
//! plane every 512 m can refresh unrelated texels but cannot lose a
//! blocker. Large edits cost at most one pass over this fixed array.
use super::LightTree;
use crate::VOXEL_SIZE_M;

const SIDE: usize = 32;
const SECTOR_M: f64 = 16.;
const TICK: u64 = 8;
const STALE: u64 = 96;
const EMISSION_M: f64 = 16.; // sampleEmission in light.comp
                             // The cache is shared within a texel. The indirect ray can start
                             // another 1.5 cells from the surface. Wider texels use the global
                             // date. The unbounded sun already resamples by disagreement.
const PAD_M: f64 = 3. * 4.;

pub(crate) struct Blockers {
    last: u64,
    dates: Box<[u64; SIDE * SIDE]>,
}

impl Default for Blockers {
    fn default() -> Self {
        Self {
            last: 0,
            dates: Box::new([0; SIDE * SIDE]),
        }
    }
}

fn age(frame: u64, date: u64) -> u32 {
    if date == 0 {
        return 0;
    }
    (1 + (frame + 1 - date) / TICK).min(STALE + 1) as u32
}

impl Blockers {
    pub fn record(
        &mut self,
        frame: u64,
        lo: [i64; 3],
        hi: [i64; 3],
        lights: &LightTree,
        emissive: bool,
    ) {
        let m = f64::from(VOXEL_SIZE_M);
        let a = lo.map(|v| v as f64 * m);
        let b = hi.map(|v| (v as f64 + 1.) * m);
        // A cast shadow may fall on the far side of a point source's
        // sphere. A newly lit or extinguished voxel can reach 16 m.
        if emissive {
            self.mark(frame, a.map(|x| x - EMISSION_M), b.map(|x| x + EMISSION_M));
        }
        lights.visit_reaching(a, b, |lamp| {
            let r = f64::from(lamp.radius_m);
            self.mark(
                frame,
                lamp.position.map(|x| x - r),
                lamp.position.map(|x| x + r),
            );
            false
        });
    }

    fn mark(&mut self, frame: u64, a: [f64; 3], b: [f64; 3]) {
        let span = |axis: usize| {
            let low = ((a[axis] - PAD_M) / SECTOR_M).floor() as i64;
            let high = ((b[axis] + PAD_M) / SECTOR_M).floor() as i64;
            let count = high.saturating_sub(low).clamp(0, SIDE as i64 - 1) as usize;
            (0..=count).map(move |i| (low as usize).wrapping_add(i) & (SIDE - 1))
        };
        self.last = frame + 1;
        for z in span(2) {
            for x in span(0) {
                self.dates[z * SIDE + x] = self.last;
            }
        }
    }

    pub fn params(&self, frame: u64) -> (i32, [[u32; 4]; 64]) {
        let mut data = [[0u32; 4]; 64];
        if self.last != 0 {
            for (i, word) in data.iter_mut().flatten().enumerate() {
                *word = u32::from_le_bytes(std::array::from_fn(|k| {
                    age(frame, self.dates[4 * i + k]) as u8
                }));
            }
        }
        (age(frame, self.last) as i32, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Resolve the same word and byte as lcTouch, including on wrap.
    fn cell(b: &Blockers, frame: u64, x: i64, z: i64) -> u32 {
        let (_, ages) = b.params(frame);
        let i = (((z as usize >> 8) & 31) << 5) | ((x as usize >> 8) & 31);
        (ages[i >> 4][(i >> 2) & 3] >> (8 * (i & 3))) & 255
    }

    #[test]
    fn emitter_changes_include_neighbouring_sectors_in_absolute_voxels() {
        let mut b = Blockers::default();
        let tree = LightTree::build(&[]).unwrap();
        let x = -(1i64 << 38) - 171;
        let z = (1i64 << 36) + 127;
        let p = [x, 0, z];
        b.record(0, p, p, &tree, false);
        assert_eq!(b.params(0).0, 0);
        b.record(0, p, p, &tree, true);
        for k in [-448, -256, 0, 256, 448] {
            assert_eq!(cell(&b, 7, x + k, z - k), 1);
            assert_eq!(cell(&b, 8, x + k, z - k), 2);
        }
        b.record(9, [x + 1200, 0, z], [x + 1220, 1, z], &tree, true);
        assert_eq!(cell(&b, 9, x + 1200, z), 1);
        assert_eq!(cell(&b, 9, x, z), 2);
        assert_eq!(cell(&b, 9, x + 8192, z), 2);
        assert_eq!(cell(&b, 100_000, x, z), 97);
        assert_eq!(cell(&b, 100_000, x, z + 2048), 0);
    }

    #[test]
    fn shadow_of_a_small_edit_reaches_the_whole_sphere_but_only_if_it_intersects() {
        let mut b = Blockers::default();
        let light = crate::local_light::PointLight {
            position: [0., 0., 0.],
            radius_m: 96.,
            color: [1.; 3],
            intensity: 1.,
        };
        let tree = LightTree::build(&[light]).unwrap();
        b.record(20, [1400, 0, 0], [1402, 1, 1], &tree, false);
        b.record(28, [1400, 840, 0], [1402, 841, 1], &tree, false);
        assert_eq!(cell(&b, 29, -1536, 0), 2);
        assert_eq!(cell(&b, 29, 2000, 0), 0);
        b.mark(30, [f64::MIN; 3], [f64::MAX; 3]);
        assert_eq!(b.params(30), (1, [[0x01010101; 4]; 64]));
    }
}
