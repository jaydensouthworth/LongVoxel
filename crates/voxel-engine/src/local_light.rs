//! Point lights and their world-space bounding volumes. The lighting pass
//! walks the flattened tree without a stack and samples only lights whose
//! sphere contains the requested surface texel.
use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};

/// Linear RGB intensity at one metre, with a smooth cutoff at the radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointLight {
    pub position: [f64; 3],
    pub color: [f32; 3],
    pub intensity: f32,
    pub radius_m: f32,
}

impl PointLight {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.position.iter().all(|x| x.is_finite()),
            "invalid light position"
        );
        ensure!(
            self.radius_m.is_finite() && self.radius_m > 0.,
            "light radius must be positive and finite"
        );
        ensure!(
            self.intensity.is_finite()
                && self.intensity >= 0.
                && self
                    .color
                    .iter()
                    .all(|v| *v >= 0. && (*v * self.intensity).is_finite()),
            "invalid light color or intensity"
        );
        Ok(())
    }
}

#[derive(Clone)]
enum Node {
    Light(PointLight),
    Branch {
        lo: [f64; 3],
        hi: [f64; 3],
        end: u32,
    },
}
#[derive(Default)]
pub(crate) struct LightTree {
    nodes: Vec<Node>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct GpuLightNode {
    a: [f32; 4],
    b: [f32; 4],
}

impl LightTree {
    pub fn build(lights: &[PointLight]) -> Result<Self> {
        for &light in lights {
            light.validate()?;
        }
        let mut lights: Vec<_> = lights
            .iter()
            .copied()
            .filter(|l| l.intensity > 0. && l.color != [0.; 3])
            .collect();
        ensure!(
            lights.len() <= (u32::MAX / 2) as usize,
            "light tree exceeds GPU indexing"
        );
        let mut tree = Self {
            nodes: Vec::with_capacity(lights.len().saturating_mul(2)),
        };
        if !lights.is_empty() {
            tree.split(&mut lights);
        }
        Ok(tree)
    }

    fn split(&mut self, lights: &mut [PointLight]) {
        if lights.len() == 1 {
            self.nodes.push(Node::Light(lights[0]));
            return;
        }
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for light in lights.iter() {
            for k in 0..3 {
                lo[k] = lo[k].min(light.position[k] - f64::from(light.radius_m));
                hi[k] = hi[k].max(light.position[k] + f64::from(light.radius_m));
            }
        }
        let axis = (0..3)
            .max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b])))
            .unwrap();
        let mid = lights.len() / 2;
        lights.select_nth_unstable_by(mid, |a, b| a.position[axis].total_cmp(&b.position[axis]));
        let at = self.nodes.len();
        self.nodes.push(Node::Branch { lo, hi, end: 0 });
        self.split(&mut lights[..mid]);
        self.split(&mut lights[mid..]);
        self.nodes[at] = Node::Branch {
            lo,
            hi,
            end: self.nodes.len() as u32,
        };
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Rebase in f64 before uploading any f32 metres. The CPU keeps the
    /// absolute positions when a drawing window crosses its grid boundary.
    pub fn write(&self, origin: [f64; 3], dst: &mut [u8]) {
        for (n, out) in self
            .nodes
            .iter()
            .zip(dst.chunks_exact_mut(size_of::<GpuLightNode>()))
        {
            let relative = |p: [f64; 3], w| {
                [
                    (p[0] - origin[0]) as f32,
                    (p[1] - origin[1]) as f32,
                    (p[2] - origin[2]) as f32,
                    w,
                ]
            };
            let gpu = match *n {
                Node::Light(l) => {
                    let [r, g, b] = l.color.map(|v| v * l.intensity);
                    GpuLightNode {
                        a: relative(l.position, l.radius_m),
                        b: [r, g, b, 0.],
                    }
                }
                Node::Branch { lo, hi, end } => GpuLightNode {
                    a: relative(lo, 0.),
                    b: relative(hi, f32::from_bits(end)),
                },
            };
            out.copy_from_slice(bytemuck::bytes_of(&gpu));
        }
    }

    /// A changed blocker can affect any receiver inside an intersecting
    /// light's influence. Traverse the same bounds used by the shader.
    pub fn reaches(&self, lo: [f64; 3], hi: [f64; 3]) -> bool {
        let mut i = 0;
        while i < self.nodes.len() {
            match self.nodes[i] {
                Node::Branch { lo: a, hi: b, end }
                    if (0..3).any(|k| a[k] > hi[k] || b[k] < lo[k]) =>
                {
                    i = end as usize;
                    continue;
                }
                Node::Light(l) => {
                    let d2: f64 = (0..3)
                        .map(|k| (l.position[k] - l.position[k].clamp(lo[k], hi[k])).powi(2))
                        .sum();
                    if d2 <= f64::from(l.radius_m).powi(2) {
                        return true;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_cull_distant_lights_and_keep_centimetres_after_rebasing() {
        let make = |x| PointLight {
            position: [x, 0., 0.],
            color: [1., 0.5, 0.],
            intensity: 6.,
            radius_m: 2.,
        };
        let tree = LightTree::build(&[make(-204800.03125), make(204800.03125)]).unwrap();
        let mut buffer = vec![0; 3 * size_of::<GpuLightNode>()];
        tree.write([204800., 0., 0.], &mut buffer);
        let nodes: &[GpuLightNode] = bytemuck::cast_slice(&buffer);
        assert_eq!(nodes[0].b[3].to_bits(), 3);
        assert!(nodes.iter().any(|n| n.a[0] == 0.03125 && n.b[1] == 3.));
        assert!(tree.reaches([204799., -1., -1.], [204801., 1., 1.]));
        assert!(!tree.reaches([-100.; 3], [100.; 3]));
    }
}

#[cfg(test)]
mod profile {
    use super::*;
    use std::hint::black_box;
    use std::time::Instant;

    #[test]
    #[ignore = "release CPU timings for light edits and both renderer upload slots"]
    fn local_light_refresh_profile() -> Result<()> {
        let origin = [2_000_000., 0., -2_000_000.];
        let light = |i: usize| PointLight {
            position: [
                origin[0] + (i % 97) as f64 * 24.,
                ((i / 97) % 17) as f64 * 12.,
                origin[2] + (i / (17 * 97)) as f64 * 24.,
            ],
            color: [1., 0.5, 0.25],
            intensity: 4.,
            radius_m: 8.,
        };
        for count in [1_000, 10_000, 99_999] {
            let mut lights: Vec<_> = (0..count).map(light).collect();
            let mut tree = LightTree::build(&lights)?;
            let bytes = (count * 2 + 1) * size_of::<GpuLightNode>();
            let mut slots = [vec![0u8; bytes], vec![0u8; bytes]];
            for slot in &mut slots {
                tree.write(origin, slot);
            }
            let mut times = [(); 4].map(|_| Vec::new());
            // One light added or removed each frame. Measure the same build and
            // rebased write as the renderer using resident CPU memory for both slots.
            for i in 0..=120 {
                if i % 2 == 0 {
                    lights.push(light(count));
                } else {
                    lights.pop();
                }
                let start = Instant::now();
                tree = LightTree::build(black_box(&lights))?;
                let built = start.elapsed();
                tree.write(origin, black_box(&mut slots[0]));
                let first_frame = start.elapsed();
                tree.write(origin, black_box(&mut slots[1]));
                let both = start.elapsed();
                if i > 0 {
                    for (samples, elapsed) in times.iter_mut().zip([
                        built,
                        first_frame - built,
                        first_frame,
                        both - first_frame,
                    ]) {
                        samples.push(elapsed);
                    }
                }
            }
            for (label, mut samples) in [
                "build",
                "first slot write",
                "build + first slot",
                "second slot write",
            ]
            .into_iter()
            .zip(times)
            {
                samples.sort();
                eprintln!(
                    "local light {label} lights={count} n={} p50={:?} p99={:?} max={:?}",
                    samples.len(),
                    samples[samples.len().div_ceil(2) - 1],
                    samples[(99 * samples.len()).div_ceil(100) - 1],
                    samples.last().unwrap()
                );
            }
        }
        Ok(())
    }
}
