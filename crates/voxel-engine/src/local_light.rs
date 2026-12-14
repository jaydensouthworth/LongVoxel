//! Point lights and their world-space bounding volumes. The lighting pass
//! walks the flattened tree without a stack and samples only lights whose
//! sphere contains the requested surface texel.
use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};

mod bins;
pub(crate) use bins::Bins;
mod edit;
mod motion;
mod blockers;
pub(crate) use blockers::Blockers;
mod upload;
pub(crate) use motion::Motion;
pub(crate) use upload::LightWrites;
#[cfg(test)]
mod profile;
#[cfg(test)]
mod tests;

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

#[derive(Clone, Copy)]
enum Node {
    Light(PointLight),
    Branch {
        lo: [f64; 3],
        hi: [f64; 3],
        span: u32,
    },
}
impl Node {
    fn span(self) -> usize {
        match self {
            Self::Light(_) => 1,
            Self::Branch { span, .. } => span as usize,
        }
    }

    fn bounds(self) -> ([f64; 3], [f64; 3]) {
        match self {
            Self::Light(l) => (
                l.position.map(|x| x - f64::from(l.radius_m)),
                l.position.map(|x| x + f64::from(l.radius_m)),
            ),
            Self::Branch { lo, hi, .. } => (lo, hi),
        }
    }

    fn parent(left: Self, right: Self) -> Self {
        let (a, b) = left.bounds();
        let (c, d) = right.bounds();
        Self::Branch {
            lo: std::array::from_fn(|i| a[i].min(c[i])),
            hi: std::array::from_fn(|i| b[i].max(d[i])),
            span: (1 + left.span() + right.span()) as u32,
        }
    }
}

#[derive(Default)]
pub(crate) struct LightTree {
    nodes: Vec<Node>,
    authored: Vec<PointLight>,
}

fn emits(l: &PointLight) -> bool {
    l.intensity > 0. && l.color != [0.; 3]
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
        let mut authored = Vec::with_capacity(lights.len().saturating_add(8));
        authored.extend_from_slice(lights);
        let mut lights: Vec<_> = lights.iter().copied().filter(emits).collect();
        ensure!(
            lights.len() <= (u32::MAX / 2) as usize,
            "light tree exceeds GPU indexing"
        );
        let mut tree = Self {
            nodes: Vec::with_capacity(lights.len().saturating_add(8).saturating_mul(2)),
            authored,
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
        self.nodes.push(Node::Branch { lo, hi, span: 0 });
        self.split(&mut lights[..mid]);
        self.split(&mut lights[mid..]);
        self.nodes[at] = Node::Branch {
            lo,
            hi,
            span: (self.nodes.len() - at) as u32,
        };
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Rebase in f64 before uploading any f32 metres. The CPU keeps the
    /// absolute positions when a drawing window crosses its grid boundary.
    pub fn write(&self, origin: [f64; 3], dst: &mut [u8]) {
        self.write_range(origin, dst, 0..self.nodes.len());
    }

    fn write_range(&self, origin: [f64; 3], dst: &mut [u8], range: std::ops::Range<usize>) {
        let start = range.start;
        let size = size_of::<GpuLightNode>();
        for (offset, (n, out)) in self.nodes[range]
            .iter()
            .zip(dst[start * size..].chunks_exact_mut(size))
            .enumerate()
        {
            let at = start + offset;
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
                Node::Branch { lo, hi, span } => GpuLightNode {
                    a: relative(lo, 0.),
                    b: relative(hi, f32::from_bits(at as u32 + span)),
                },
            };
            out.copy_from_slice(bytemuck::bytes_of(&gpu));
        }
    }

    /// A changed blocker can affect any receiver inside an intersecting
    /// light's influence. Traverse the same bounds used by the shader.
    pub fn reaches(&self, lo: [f64; 3], hi: [f64; 3]) -> bool {
        self.visit_reaching(lo, hi, |_| true)
    }

    fn visit_reaching(&self, lo: [f64; 3], hi: [f64; 3], mut stop: impl FnMut(PointLight) -> bool) -> bool {
        let mut i = 0;
        while i < self.nodes.len() {
            match self.nodes[i] {
                Node::Branch { lo: a, hi: b, span }
                    if (0..3).any(|k| a[k] > hi[k] || b[k] < lo[k]) =>
                {
                    i += span as usize;
                    continue;
                }
                Node::Light(l) => {
                    let d2: f64 = (0..3)
                        .map(|k| (l.position[k] - l.position[k].clamp(lo[k], hi[k])).powi(2))
                        .sum();
                    if d2 <= f64::from(l.radius_m).powi(2) && stop(l) {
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
