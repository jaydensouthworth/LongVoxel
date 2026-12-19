//! Bake a growth form once in its own frame. A page of forest then
//! pays for the columns a viewer can see, independent of branch count.
use super::*;
use crate::ColumnProbe;
use anyhow::{ensure, Result};
use glam::{IVec2, UVec2};

const WOOD: u8 = 9;
const TABLE: Foliage = Foliage {
    wood: WOOD,
    leaves: [1, 2, 3, 4, 5, 6, 7, 8],
};

struct Span {
    lo: i16,
    hi: i16,
    kind: u8,
}

/// Column runs at the engine's native voxel pitch. The model has no
/// world position, scale or material IDs. Share it across instances.
pub struct BakedArbor {
    skeleton: skeleton::Skeleton,
    origin: IVec2,
    dims: UVec2,
    ranges: Box<[u32]>,
    data: Box<[Span]>,
    low: i16,
    high: i16,
    radius: f32,
}
impl Arbor {
    /// Convert a frequently repeated model to vertical spans. Empty
    /// models are accepted. The caller can still paint the original at
    /// arbitrary coordinates when a continuous query is preferable.
    pub fn bake(&mut self) -> Result<BakedArbor> {
        if self.bins.is_none() {
            self.prepare();
        }
        let (origin, dims) = if let Some(b) = &self.bins {
            let high = b.low + (SIDE as f32) / b.step;
            let min = (b.low / VOXEL_SIZE_M).floor() - 1.;
            let max = (high / VOXEL_SIZE_M).ceil() + 1.;
            ensure!(
                min.is_finite()
                    && max.is_finite()
                    && min.min_element() >= i16::MIN as f32
                    && max.max_element() <= i16::MAX as f32,
                "tree exceeds model coordinates"
            );
            let dims = (max - min).as_uvec2();
            ensure!(
                dims.x as usize * dims.y as usize <= 1 << 23,
                "tree projection too large"
            );
            (min.as_ivec2(), dims)
        } else {
            (IVec2::ZERO, UVec2::ZERO)
        };
        let mut ranges = Vec::with_capacity(dims.x as usize * dims.y as usize + 1);
        let mut data = Vec::new();
        let mut scratch = ColumnProbe::default();
        let (mut low, mut high) = (0i16, 0i16);
        let mut radius = 0f32;
        ranges.push(0);
        for z in 0..dims.y {
            for x in 0..dims.x {
                let p = (origin + IVec2::new(x as i32, z as i32)).as_vec2() + 0.5;
                let mut c = scratch.begin();
                self.paint(p * VOXEL_SIZE_M, 0, 1., 1, TABLE, &mut c);
                for (a, b, kind) in c.runs() {
                    let lo = i16::try_from(a)?;
                    let hi = i16::try_from(b)?;
                    data.push(Span { lo, hi, kind });
                    low = low.min(lo);
                    high = high.max(hi);
                }
                if c.top().is_some() {
                    // Include the outer corner of the occupied square.
                    radius = radius.max((p.abs() + 0.5).length_squared());
                }
                ranges.push(u32::try_from(data.len())?);
            }
        }
        Ok(BakedArbor {
            skeleton: skeleton::Skeleton::new(self),
            origin,
            dims,
            ranges: ranges.into_boxed_slice(),
            data: data.into_boxed_slice(),
            low,
            high,
            radius: radius.sqrt() * VOXEL_SIZE_M,
        })
    }
}
impl BakedArbor {
    /// Maximum horizontal reach about the foot, in model metres.
    pub fn radius(&self) -> f32 {
        self.radius
    }
    /// Inclusive low and exclusive high native voxel levels relative to
    /// the origin. Always includes the foot.
    pub fn levels(&self) -> [i32; 2] {
        [i32::from(self.low), i32::from(self.high)]
    }
    /// Bytes occupied by shared runs and their index.
    pub fn storage_bytes(&self) -> usize {
        std::mem::size_of_val(&*self.ranges) + std::mem::size_of_val(&*self.data) + self.skeleton.bytes()
    }
    #[inline]
    fn spans(&self, xz: Vec2) -> &[Span] {
        let q = (xz / VOXEL_SIZE_M).floor() - self.origin.as_vec2();
        if !q.cmpge(Vec2::ZERO).all() || !q.cmplt(self.dims.as_vec2()).all() {
            return &[];
        }
        let u = q.as_uvec2();
        let i = (u.x + u.y * self.dims.x) as usize;
        &self.data[self.ranges[i] as usize..self.ranges[i + 1] as usize]
    }

    /// Paint support for thin wood at a rotated or reduced resolution
    /// before drawing the sampled leaves. `xz` is the column centre in
    /// model metres and `axis` the world X direction in that same frame.
    /// `step` is the side of the column in native voxels.
    pub fn support(&self, xz: Vec2, axis: Vec2, base:i32, scale:f32, step:i64, wood:u8, c:&mut Pillar<'_>) {
        debug_assert!(axis.is_normalized() && step>0 && scale>0. && wood!=0);
        self.skeleton.cover(xz,axis,base,scale,step as f32 * VOXEL_SIZE_M,wood,c);
    }

    /// Paint a model-space column with the given instance palette.
    /// Neighbouring runs share the same rounding rule. A gap under a
    /// limb or between two crowns therefore scales with the branches.
    #[inline]
    pub fn paint(&self, xz: Vec2, base: i32, scale: f32, palette: Foliage, c: &mut Pillar<'_>) {
        debug_assert!(scale.is_finite() && scale > 0.);
        debug_assert!(palette.wood != 0 && !palette.leaves.contains(&0));
        let y = |v: i16| base + (scale * f32::from(v)).round() as i32;
        for s in self.spans(xz) {
            let mat = if s.kind == WOOD {
                palette.wood
            } else {
                palette.leaves[usize::from(s.kind) - 1]
            };
            c.fill(y(s.lo), y(s.hi), mat);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn column_bake_matches_every_native_spray_and_maps_materials() {
        let mut a = Arbor::default();
        a.limb(
            Vec3::new(-0.41, -1.1, 0.38),
            Vec3::new(0., 2., -0.53),
            0.21,
            0.05,
        );
        a.spray(
            Vec3::new(0., 2., -0.53),
            Vec3::new(-0.77, 2.7, 0.62),
            1.3,
            0.63,
            1092,
        );
        a.spray(
            Vec3::new(-0.35, 1.6, -0.61),
            Vec3::new(0.98, 0.73, 0.12),
            0.98,
            0.64,
            7331,
        );
        a.tuft(Vec3::new(0., 3.91, 1.27), Vec3::new(0.89, 0.43, 0.52), 1729);
        let buf = a.bake().unwrap();
        let (mut source, mut target) = (ColumnProbe::default(), ColumnProbe::default());
        let palette = Foliage {
            wood: 13,
            leaves: [12, 32, 14, 23, 61, 76, 91, 5],
        };
        let mut occupied = [false; 256];
        for z in -40..40 {
            for x in -40..40 {
                let p = (Vec2::new(x as f32, z as f32) + 0.5) * VOXEL_SIZE_M;
                let mut c = source.begin();
                let mut b = target.begin();
                a.paint(p, 100, 1., 1, palette, &mut c);
                buf.paint(p, 100, 1., palette, &mut b);
                // Adjacent writes of one material can coalesce.
                let voxels = |col: &Pillar<'_>| {
                    col.runs()
                        .flat_map(|(lo, hi, m)| (lo..hi).map(move |y| (y, m)))
                        .collect::<Vec<_>>()
                };
                assert_eq!(voxels(&c), voxels(&b), "cell {p:?}");
                if c.top().is_some() {
                    for (_, _, id) in c.runs() {
                        occupied[id as usize] = true;
                    }
                    assert!(p.length() < buf.radius());
                }
            }
        }
        assert!(occupied[palette.wood as usize]);
        for m in palette.leaves {
            assert!(occupied[m as usize]);
        }
        assert!(buf.levels()[0] < 0 && buf.levels()[1] > 60);
    }
    #[test]
    fn column_coverage_follows_each_fork_at_arbitrary_rotation() {
        let mut tree = Arbor::default();
        let trunk = Vec3::new(0., 3., 0.);
        let fork = Vec3::new(1.9, 4.5, 1.3);
        let points = [Vec3::ZERO, trunk, fork, Vec3::new(2.2, 4., -0.8)];
        for pair in points.windows(2) {
            tree.limb(pair[0], pair[1], 0.09, 0.023);
        }
        let bake = tree.bake().unwrap();
        let mut scratch = ColumnProbe::default();
        for (angle, scale) in [(0.03,0.37),(1.31,0.71),(-0.52,1.4)] {
            let axis = Vec2::from_angle(angle);
            let back = Vec2::new(axis.x, -axis.y);
            for step in [1,4,16] {
                let pitch = step as f32 * VOXEL_SIZE_M / scale;
                let offset = Vec2::new(0.283, 0.643);
                for pair in points.windows(2) {
                    for k in 0..=80 {
                        let p = pair[0].lerp(pair[1], k as f32 / 80.);
                        let cell = (back.rotate(p.xz()) / pitch - offset).round();
                        let q = axis.rotate((cell + offset) * pitch);
                        let mut c = scratch.begin();
                        bake.support(q, axis, 70, scale, step, WOOD, &mut c);
                        let y = 70 + (p.y * scale / VOXEL_SIZE_M).floor() as i32;
                        assert!(c.runs().any(|(lo,hi,m)|lo <= y && y < hi && m == WOOD),
                            "missing branch at {p} in {cell}, step {step}, scale {scale}");
                    }
                }
            }
        }
        let mut c = scratch.begin();
        bake.support(Vec2::new(-2.,0.),Vec2::X,0,1.,16,WOOD,&mut c);
        assert!(c.top().is_none(), "the support must not fatten the stem");
    }

    #[test]
    fn empty_model_leaves_the_surface_intact() {
        let b = Arbor::default().bake().unwrap();
        let mut scratch = ColumnProbe::default();
        let mut c = scratch.begin();
        c.fill(0, 5, 1);
        b.paint(Vec2::ZERO, 3, 1.5, TABLE, &mut c);
        assert_eq!(c.top(), Some(5));
        assert_eq!(b.radius(), 0.);
    }
}
