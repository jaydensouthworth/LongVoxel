//! A small game content pack, intentionally independent of Alpine. A
//! generator may occupy any part of 3D space and need not supply a height
//! function. The same physical bodies feed near and distant trees.
use anyhow::{ensure, Result};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc};
use voxel_engine::source::{RegionClass, VoxelSource};
use voxel_scene::{Build, CodeInfo, Ground, Layer, Registry, Tree};

pub fn register(code: &mut Registry) {
    let fingerprint = include_bytes!("sector.rs")
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |k, &b| {
            (k ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
        });
    code.generator_pack(
        "orbital",
        CodeInfo {
            version: 1,
            fingerprint,
        },
    );
    code.generator("orbital:debris", make);
    code.scene_recipe(
        "orbital:belt",
        "Asteroid belt",
        "3D ore bodies, station parts and a star field",
        |_, _| {
            Layer::parse(
                Path::new("sector.scene.ron"),
                include_str!("sector.scene.ron"),
            )
        },
    );
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
struct Sector {
    seed: u64,
    center_m: [f64; 3],
    count: u32,
    primary_m: f64,
    orbit_m: f64,
    spread_m: f64,
    tilt_deg: f64,
    radius_m: f64,
}

impl Default for Sector {
    fn default() -> Self {
        Self {
            seed: 42,
            center_m: [0.; 3],
            count: 290,
            primary_m: 8.3,
            orbit_m: 71.,
            spread_m: 16.,
            tilt_deg: 17.,
            radius_m: 3.4,
        }
    }
}

struct Dice(u64);
impl Dice {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ (x >> 31)) >> 11) as f64 / ((1u64 << 53) as f64)
    }

    fn symmetric(&mut self) -> f64 {
        self.unit() * 2. - 1.
    }
}

#[derive(Clone)]
struct Rock {
    center: DVec3,
    radius: DVec3,
    crater: DVec3,
    band: DVec3,
    stone: u8,
    seam: u8,
    frost: u8,
}

fn make(params: &Sector, tree: &Tree, build: &Build) -> Result<Ground> {
    let materials = ["basalt", "shale", "oxide", "nickel", "ice"].map(|key| build.material(key));
    let [a, b, c, d, e] = materials;
    let field = Field::create(params, tree, [a?, b?, c?, d?, e?])?;
    Ok(Ground {
        source: Arc::new(field),
        terrain: None,
    })
}

// Depth-first, stackless bounds. Empty blocks take only a handful of
// comparisons, regardless of how many objects the rest of the belt holds.
struct Node {
    lo: DVec3,
    hi: DVec3,
    end: usize,
    leaf: Option<usize>,
}

struct Field {
    rocks: Vec<Rock>,
    nodes: Vec<Node>,
}

impl Field {
    fn create(s: &Sector, tree: &Tree, palette: [u8; 5]) -> Result<Self> {
        let center = DVec3::from(s.center_m);
        ensure!(
            center.is_finite() && center.abs().max_element() <= 1e11,
            "Invalid sector centre"
        );
        ensure!(s.count <= 32_768, "Use up to 32768 satellites per belt");
        ensure!(
            [s.spread_m, s.primary_m, s.orbit_m, s.radius_m]
                .into_iter()
                .all(|x| (0.0..=1e8).contains(&x))
                && s.tilt_deg.is_finite(),
            "Use finite distances between zero and 100000000 m"
        );
        ensure!(
            s.count == 0 || s.radius_m > 0.,
            "Satellites need a positive radius"
        );
        let mut rocks = Vec::with_capacity(s.count as usize + 1);
        let mut rng = Dice(s.seed);
        let (sin, cos) = s.tilt_deg.to_radians().sin_cos();
        let origin = DVec3::from(tree.origin_m);
        let units = 1. / tree.voxel_m;
        for i in 0..=s.count {
            let (p, size) = if i == 0 {
                if s.primary_m == 0. {
                    continue;
                }
                (center, s.primary_m)
            } else {
                let (sy, cx) = (std::f64::consts::TAU * rng.unit()).sin_cos();
                let orbit = s.orbit_m + s.spread_m * rng.symmetric();
                let height = s.spread_m * rng.symmetric() * 0.63;
                let dx = cx * orbit;
                let point = center
                    + DVec3::new(cos * dx - sin * height, sin * dx + cos * height, sy * orbit);
                let k = rng.unit();
                (point, s.radius_m * (0.2 + 0.95 * k * k))
            };
            let radius = DVec3::new(
                0.72 + 0.35 * rng.unit(),
                0.62 + 0.39 * rng.unit(),
                0.68 + 0.51 * rng.unit(),
            ) * size
                * units;
            let crater = if i == 0 {
                DVec3::new(-0.75, 0.19, -0.39)
            } else {
                DVec3::new(rng.symmetric(), rng.symmetric(), rng.symmetric()).normalize_or_zero()
                    * 0.94
            };
            let band = DVec3::new(rng.symmetric() * 0.55, 1., rng.symmetric() * 0.42);
            let base = if i == 0 {
                1
            } else {
                (rng.unit() * 4.4) as usize
            };
            rocks.push(Rock {
                center: (p - origin) * units,
                radius,
                crater,
                band,
                stone: palette[base],
                seam: palette[(base + 1) % 5],
                frost: palette[4],
            });
        }
        let mut nodes = Vec::with_capacity(rocks.len() * 2);
        if !rocks.is_empty() {
            Self::build(&mut nodes, &mut rocks, 0);
        }
        Ok(Self { rocks, nodes })
    }

    fn build(nodes: &mut Vec<Node>, rocks: &mut [Rock], index: usize) {
        let root = nodes.len();
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = -lo;
        for r in rocks.iter() {
            lo = lo.min(r.center - r.radius);
            hi = hi.max(r.center + r.radius);
        }
        nodes.push(Node {
            lo,
            hi,
            end: root + 1,
            leaf: (rocks.len() == 1).then_some(index),
        });
        if rocks.len() > 1 {
            let span = hi - lo;
            let k = if span.x >= span.y && span.x >= span.z {
                0
            } else if span.y >= span.z {
                1
            } else {
                2
            };
            let mid = rocks.len() / 2;
            rocks.select_nth_unstable_by(mid, |a, b| a.center[k].total_cmp(&b.center[k]));
            let (l, r) = rocks.split_at_mut(mid);
            Self::build(nodes, l, index);
            Self::build(nodes, r, index + mid);
            nodes[root].end = nodes.len();
        }
    }

    fn visit(&self, lo: DVec3, size: f64, mut visit: impl FnMut(&Rock) -> bool) -> bool {
        let hi = lo + DVec3::splat(size);
        let mut i = 0;
        while i < self.nodes.len() {
            let node = &self.nodes[i];
            if lo.cmpgt(node.hi).any() || hi.cmplt(node.lo).any() {
                i = node.end;
                continue;
            }
            i += 1;
            if let Some(index) = node.leaf {
                let rock = &self.rocks[index];
                let q = (rock.center.clamp(lo, hi) - rock.center) / rock.radius;
                if q.length_squared() <= 1. && visit(rock) {
                    return true;
                }
            }
        }
        false
    }
}

fn position(p: [i64; 3]) -> DVec3 {
    p.map(|v| v as f64).into()
}

/// Continuous rock strata. Linear interpolation keeps the derivative
/// bounded by 2 per axis. That bound lets a coarse cell retain chipped
/// edges without inflating the whole body to its bounding ellipsoid.
fn strata(q: DVec3) -> f64 {
    let k = q.floor();
    let f = q - k;
    let [x, y, z] = k.as_ivec3().to_array().map(|i| i as u32);
    let h = x
        .wrapping_mul(0x8da6b343)
        .wrapping_add(y.wrapping_mul(0xd8163841))
        .wrapping_add(z.wrapping_mul(0xcb1ab31f));
    let hash = |a: u32| {
        let b = (a ^ (a >> 16)).wrapping_mul(0x7feb352d);
        ((b ^ (b >> 15)).wrapping_mul(0x846ca68b) as i32 as f64) / 2147483648.
    };
    let line = |k: u32| hash(k) * (1. - f.x) + hash(k.wrapping_add(0x8da6b343)) * f.x;
    let plane = |h: u32| line(h) * (1. - f.y) + line(h.wrapping_add(0xd8163841)) * f.y;
    plane(h) * (1. - f.z) + plane(h.wrapping_add(0xcb1ab31f)) * f.z
}

impl VoxelSource for Field {
    fn classify(&self, origin: [i64; 3], size: i64) -> RegionClass {
        if self.visit(position(origin), size as f64, |_| true) {
            RegionClass::Mixed
        } else {
            RegionClass::Empty
        }
    }

    fn child_mask(&self, origin: [i64; 3], size: i64) -> u64 {
        let mut mask = 0;
        let p = position(origin);
        let step = size as f64 / 4.;
        self.visit(p, size as f64, |r| {
            let cell = |c: DVec3| {
                ((c - p) / step)
                    .floor()
                    .clamp(DVec3::ZERO, DVec3::splat(3.))
                    .as_uvec3()
            };
            let a = cell(r.center - r.radius);
            let b = cell(r.center + r.radius);
            let row = (1u64 << (b.x + 1)) - (1u64 << a.x);
            for z in a.z..=b.z {
                for y in a.y..=b.y {
                    mask |= row << (4 * y + 16 * z);
                }
            }
            mask == u64::MAX
        });
        mask
    }

    fn sample_block(
        &self,
        origin: [i64; 3],
        cell: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64 {
        let lo = position(origin);
        let step = cell as f64;
        let mut mask = 0u64;
        let mut sum = DVec3::ZERO;
        self.visit(lo, step * 4., |r| {
            let inv = DVec3::ONE / r.radius;
            // Fine cells use their centres. Coarse cells cover the entire
            // range of finer centres, including partial silhouettes.
            let half = inv * ((step - 1.) * 0.5);
            let stride = inv * step;
            let first = (lo - r.center) * inv + stride * 0.5;
            for z in 0..4 {
                for y in 0..4 {
                    let py = first.y + stride.y * y as f64;
                    let pz = first.z + stride.z * z as f64;
                    for x in 0..4 {
                        let bit = x + 4 * y + 16 * z;
                        if mask & (1u64 << bit) != 0 {
                            continue;
                        }
                        let q = DVec3::new(first.x + stride.x * x as f64, py, pz);
                        let near = (q.abs() - half).max(DVec3::ZERO);
                        if near.length_squared() > 1. || near.dot(DVec3::new(1., 0.82, 0.95)) > 1.42
                        {
                            continue;
                        }
                        let crater = q - r.crater;
                        let span = half.element_sum();
                        let rough = strata(q * 3.1 + r.band);
                        let chips = strata(q * 10. + r.crater);
                        let radius = 0.81 + 0.134 * rough + 0.054 * chips;
                        // 0.134*2*3.1 + 0.054*2*10 < 1.92. This bound
                        // holds for every finer sample centre in the box.
                        if near.length_squared() > (radius + 1.92 * span).powi(2) {
                            continue;
                        }
                        let hole = 0.253 + 0.063 * chips;
                        if (crater.abs() + half).length_squared()
                            < (hole - 1.26 * span).max(0.).powi(2)
                        {
                            continue;
                        }
                        let seam =
                            (q.dot(r.band) * 1.42 + q.x * q.z * 0.8 + rough * 0.53 + chips * 0.17)
                                .rem_euclid(1.);
                        mats[bit] = if crater.length_squared() < (hole + 0.013).powi(2)
                            || (seam < 0.035 && rough > 0.1)
                        {
                            r.frost
                        } else if (seam < 0.185 && chips > -0.28) || rough + chips * 0.4 > 0.52 {
                            r.seam
                        } else {
                            r.stone
                        };
                        sum += if crater.length_squared() < 0.077 {
                            -crater * 2.
                        } else {
                            q
                        };
                        mask |= 1u64 << bit;
                    }
                }
            }
            mask == u64::MAX
        });
        if sum.length_squared() > 1e-9 {
            *normal = sum.normalize().as_vec3().to_array();
        }
        mask
    }
}

#[cfg(test)]
mod tests;
