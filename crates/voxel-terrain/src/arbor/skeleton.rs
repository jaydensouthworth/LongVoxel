//! Coverage of sub-voxel wood. A single point sample can miss the
//! entire stem of a rotated planting, even when a crown covers dozens
//! of coarse cells. Keep only the centre lines alongside the fine bake.
//! A cell crossed by a line receives wood behind the sampled foliage.
use super::*;

struct Segment {
    a: Vec3,
    delta: Vec3,
    first: usize,
}

#[derive(Default)]
pub(super) struct Skeleton {
    low: Vec2,
    step: Vec2,
    offsets: Box<[u32]>,
    indices: Box<[u32]>,
    lines: Box<[Segment]>,
}

impl Skeleton {
    pub(super) fn new(arbor: &Arbor) -> Self {
        let Some(bins) = &arbor.bins else { return Self::default() };
        if arbor.limbs.is_empty() {
            return Self::default();
        }
        // Reuse the projection built for the bake. A segment is listed
        // in a rectangular range of bins. When a footprint touches more
        // than one, visit the segment in the first bin common to both.
        let mut offsets = Vec::with_capacity(bins.bins.len()+1);
        let mut indices = Vec::new();
        let mut lines = arbor.limbs.iter().map(|l| Segment {
            a:l.root, delta:l.delta, first:usize::MAX
        }).collect::<Vec<_>>();
        for (i,b) in bins.bins.iter().enumerate() {
            offsets.push(indices.len() as u32);
            for &j in &b.limbs {
                lines[j].first = lines[j].first.min(i);
                indices.push(j as u32);
            }
        }
        offsets.push(indices.len() as u32);
        Self { low:bins.low,step:bins.step,offsets:offsets.into(),indices:indices.into(),lines:lines.into() }
    }

    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.offsets) + std::mem::size_of_val(&*self.indices)
            + std::mem::size_of_val(&*self.lines)
    }

    pub(super) fn cover(&self, xz: Vec2, axis: Vec2, base:i32, scale:f32, pitch:f32, wood:u8, c:&mut Pillar<'_>) {
        if self.lines.is_empty() { return }
        let half = 0.5*pitch/scale;
        let extent = half * (axis.x.abs()+axis.y.abs()) + 1e-5;
        let cell = |p:Vec2| ((p-self.low)*self.step).clamp(Vec2::ZERO,Vec2::splat((SIDE-1) as f32)).as_usizevec2();
        let min = cell(xz - extent);
        let max = cell(xz + extent);
        let inverse = Vec2::new(axis.x,-axis.y);
        let to_cell = scale / VOXEL_SIZE_M;
        for z in min.y..=max.y {
            for x in min.x..=max.x {
                let i = z*SIDE+x;
                for &j in &self.indices[self.offsets[i] as usize..self.offsets[i+1] as usize] {
                    let line = &self.lines[j as usize];
                    if (x != min.x && x != line.first%SIDE) || (z != min.y && z != line.first/SIDE) { continue }
                    let a = inverse.rotate(line.a.xz()-xz);
                    let delta = inverse.rotate(line.delta.xz());
                    // Clip the axis to the actual square, in world axes.
                    // A circular brush would give all the finer shoots
                    // two or three voxels of girth at a distance.
                    let Some((lo,hi)) = interval(a,delta,half) else {continue};
                    let u = (line.a.y + line.delta.y*lo)*to_cell;
                    let v = (line.a.y + line.delta.y*hi)*to_cell;
                    c.fill(base + u.min(v).floor() as i32, base + u.max(v).floor() as i32 + 1, wood);
                }
            }
        }
    }
}

#[inline]
fn interval(a: Vec2, d: Vec2, half:f32) -> Option<(f32,f32)> {
    let mut entry=0f32;
    let mut exit=1f32;
    for i in 0..2 {
        if d[i].abs()<1e-7 {
            if a[i]< -half || a[i]>=half {return None}
        } else {
            let inv=d[i].recip();
            let u=(-half-a[i])*inv;
            let v=(half-a[i])*inv;
            entry=entry.max(u.min(v));
            exit=exit.min(u.max(v));
        }
    }
    (entry<=exit).then_some((entry,exit))
}
