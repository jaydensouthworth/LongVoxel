//! A component library is a set of interchangeable pieces. A figure
//! chooses its pieces after culling. Draws are sorted by piece instead
//! of every possible combination. Sun, sky, depth impostor, selection
//! and projected contact remain properties of the whole figure.
use super::*;
use std::ops::Range;

impl Model {
    /// Make each part of this model an independent template. Call last,
    /// after refinement. This model is then only a source of geometry for
    /// [Collector::assemble]. It needs no directional images or pose cycle.
    /// Each placement still refers to the low corner of its source part.
    pub fn into_components(mut self) -> Result<Self> {
        ensure!(self.sections.is_empty(), "already a component library");
        ensure!(self.live_parts == 0, "reserve poses on the silhouette");
        ensure!(self.lens == 0,"foreground fade requires an independent model");
        let parts = self.part_count();
        let mut groups = vec![[0..0, 0..0]; parts];
        // The stamps of a joint need not be contiguous. Partition each
        // resolution once so the renderer never visits a discarded piece.
        let mid = self.base_triangles() * 3;
        let mut indices = Vec::with_capacity(self.indices.len());
        let mut bins = vec![Vec::new(); parts];
        for (lod, source) in [&self.indices[..mid], &self.indices[mid..]]
            .into_iter()
            .enumerate()
        {
            for tri in source.chunks_exact(3) {
                let joint = (self.vertices[tri[0] as usize].face >> 16) & 255;
                if lod == 1 {
                    ensure!(
                        tri[1..]
                            .iter()
                            .all(|&i| (self.vertices[i as usize].face >> 16) & 255 == joint),
                        "connected skin cannot be separated into rigid components"
                    );
                }
                bins[joint as usize].extend_from_slice(tri);
            }
            for (bin, group) in bins.iter_mut().zip(groups.iter_mut()) {
                let first = indices.len() as u32;
                indices.append(bin);
                group[lod] = first..indices.len() as u32;
            }
        }
        self.indices = indices;
        self.retained = 0;
        self.bounds = groups.iter().map(|s| visibility::Bound::for_part(&self,s)).collect();
        self.sections = groups;
        // Placements supply their own transforms. Retain one track to
        // keep the pose descriptor valid and the next offset aligned
        // exactly as it is for a one-part animated model.
        self.tracks = 1;
        self.joints.truncate(SAMPLES);
        self.joints.shrink_to_fit();
        // Keep materials and palettes at offset zero.
        self.atlas = self.atlas.split_off(atlas::words(self.phases));
        self.phases = 0;
        Ok(self)
    }

    /// Join two component libraries, returning the new range of keys.
    /// This lets a library grow beyond the joint count of any single
    /// rig. Both libraries must use the same materials, palettes and
    /// number of detail levels. A rejected append leaves `self` intact.
    ///
    /// The packed joint byte is only used to separate the original
    /// geometry in [Self::into_components]. From then on a section owns
    /// two index ranges, and the live placement supplies its pose.
    pub fn append_components(&mut self, mut other: Self) -> Result<Range<usize>> {
        ensure!(
            !self.sections.is_empty() && !other.sections.is_empty(),
            "expected two component libraries"
        );
        ensure!(
            self.painted == other.painted && self.atlas == other.atlas,
            "incompatible component paints or palettes"
        );
        ensure!(
            self.has_refinement() == other.has_refinement(),
            "incompatible component detail levels"
        );
        ensure!(
            self.part_count() + other.part_count() <= u16::MAX as usize
                && self.vertices.len() + other.vertices.len() <= u32::MAX as usize
                && self.indices.len() + other.indices.len() <= u32::MAX as usize,
            "component library too large"
        );
        let first = self.part_count();
        let split = self.base_triangles() * 3;
        let added = other.base_triangles() * 3;
        let old = self.indices.len();
        let offset = self.vertices.len() as u32;
        self.vertices.append(&mut other.vertices);
        self.indices
            .extend(other.indices.into_iter().map(|i| i + offset));
        // A.base A.fine B.base B.fine -> A.base B.base A.fine B.fine.
        self.indices[split..old + added].rotate_right(added);
        let shift = |r: &mut Range<u32>, n: usize| {
            r.start += n as u32;
            r.end += n as u32;
        };
        for [_, fine] in &mut self.sections {
            shift(fine, added);
        }
        for [base, fine] in &mut other.sections {
            shift(base, split);
            shift(fine, old);
        }
        self.sections.append(&mut other.sections);
        self.bounds.append(&mut other.bounds);

        // Keep the original reference centre. The silhouette still
        // supplies the cull bounds for each assembled instance.
        let delta = (other.center_y - self.center_y).abs();
        self.width = self.width.max(other.width);
        self.span = self.span.max(other.span);
        self.height = self.height.max(other.height + 2. * delta);
        self.radius = self.radius.max(other.radius + delta);
        if let (Some(a), Some(b)) = (&mut self.fine, other.fine) {
            a.start += added as u32;
            a.error_m = a.error_m.max(b.error_m);
            a.radius = a.radius.max(b.radius + delta);
        }
        Ok(first..self.part_count())
    }
}

/// Address of packed xyz samples in the model's Views buffer.
#[derive(Clone, Copy)]
pub(crate) struct SunPoints {
    /// Welded indices address the original vertices using position alone.
    pub shadow:u32,
    pub first: u32,
    pub count: u32,
}

impl Model {
    /// Adjacent faces and material seams repeat positions. Within one
    /// placement every copy undergoes the same deformation. Only the
    /// position is shared here. Normals, UVs and paint stay per vertex.
    pub(crate) fn sun_points(&self, limit: usize) -> (Vec<u32>, Vec<SunPoints>) {
        use std::collections::HashMap;

        if self.sections.is_empty() || !self.painted || !self.has_refinement() {
            return Default::default();
        }
        if self.bytes() + 4 * self.vertices.len() > limit {
            return Default::default();
        }
        let bytes = self.bytes() - self.buffers()[0].len();
        let mut samples = Vec::new();
        let mut sections = Vec::with_capacity(self.sections.len());
        let mut ranks = vec![u32::MAX; self.vertices.len()];
        let mut known = HashMap::new();
        let mut shadow = Vec::new();
        for spans in &self.sections {
            known.clear();
            let first = (bytes / 4 + samples.len()) as u32;
            let start=shadow.len() as u32;
            for &i in &self.indices[spans[1].start as usize..spans[1].end as usize] {
                let point = self.vertices[i as usize].position.map(f32::to_bits);
                let next = known.len() as u32;
                let (rank, representative) = *known.entry(point).or_insert_with(|| {
                    samples.extend(point);
                    (next,i)
                });
                shadow.push(representative);
                let slot = &mut ranks[i as usize];
                if *slot != u32::MAX && *slot != rank {
                    return Default::default();
                }
                *slot = rank;
            }
            sections.push(SunPoints {
                shadow:start,
                first,
                count: known.len() as u32,
            });
        }
        if self.bytes() + 4 * (samples.len() + ranks.len()) > limit {
            return Default::default();
        }
        // A shadow consumes only the deformed position. Seams keep
        // the same winding and exact vertices but can now hit the
        // post-transform cache. No reordering across placements.
        if self.bytes()+4*(samples.len()+ranks.len()+shadow.len())<=limit {
            let base=(self.indices.len()+samples.len()) as u32;
            for s in &mut sections{s.shadow+=base;}
            samples.append(&mut shadow);
        }else{
            for (s,part) in sections.iter_mut().zip(&self.sections){s.shadow=part[1].start;}
        }
        // Walk backwards from the end of Views by vertex index. The paint
        // offsets stay fixed and no extra draw parameter is needed.
        samples.extend(ranks.into_iter().rev());
        (samples, sections)
    }

    /// Static table for an articulated model. Equal bind positions on
    /// different joints must stay distinct. The reverse map is indexed
    /// by gl_VertexIndex like the component table above.
    pub(crate) fn mesh_corners(&self, limit:usize) -> (Vec<u32>, Option<SunPoints>) {
        use std::collections::HashMap;
        if !self.sections.is_empty() || !self.painted || !self.has_refinement()
            || self.bytes()+4*self.vertices.len()>limit {
            return Default::default();
        }
        let [_,images,vertices,indices]=self.buffers();
        let first_vertex = (images.len()/4) as u32;
        let first = first_vertex + ((vertices.len()+indices.len())/4) as u32;
        let mut ranks = Vec::with_capacity(self.vertices.len());
        let mut table = Vec::new();
        let mut known = HashMap::new();
        for (i,v) in self.vertices.iter().enumerate() {
            let key = (v.position.map(f32::to_bits),(v.face>>16)&255);
            let rank = known.entry(key).or_insert_with(|| {
                let rank = table.len() as u32;
                table.push(first_vertex + 4*i as u32);
                rank
            });
            ranks.push(*rank);
        }
        let count = table.len() as u32;
        let waves = count.div_ceil(32);
        let fine = self.fine_start() as usize;
        let aligned = (waves*32) as usize;
        if waves == 0 || waves>65535 ||
            self.bytes()+4*(aligned+self.indices.len()-fine+ranks.len())>limit {
            return Default::default();
        }
        table.resize(aligned,u32::MAX);
        // A shadow vertex reads only joint and position. Weld seams
        // on this pass without changing the colour indices or winding.
        let shadow = self.indices.len() as u32 + aligned as u32;
        for &index in &self.indices[fine..] {
            let word = table[ranks[index as usize] as usize];
            table.push((word-first_vertex)/4);
        }
        table.extend(ranks.into_iter().rev());
        (table, Some(SunPoints{shadow,first,count}))
    }
}

/// An XZ section of a part in its original grid frame (metres).
/// Stretch around the low corner, then offset. The transform of the
/// whole part is applied last.
#[derive(Clone, Copy, Debug)]
pub struct Section {
    pub height: f32,
    pub scale: Vec2,
    pub offset: Vec2,
}

impl Section {
    /// Place the centre of this section at `pivot + offset` after scaling.
    pub fn around(height: f32, pivot: Vec2, scale: Vec2, offset: Vec2) -> Self {
        Self {
            height,
            scale,
            offset: pivot * (Vec2::ONE - scale) + offset,
        }
    }

    /// Compute a point on the same piecewise linear curve as the vertex
    /// shader. Use this for placement checks and interaction points.
    pub fn apply(profile: [Self; 3], mut p: Vec3) -> Vec3 {
        let i = usize::from(p.y >= profile[1].height);
        let (a, b) = (profile[i], profile[i + 1]);
        let t = ((p.y - a.height) / (b.height - a.height)).clamp(0., 1.);
        let xz = Vec2::new(p.x, p.z) * a.scale.lerp(b.scale, t) + a.offset.lerp(b.offset, t);
        p.x = xz.x;
        p.z = xz.y;
        p
    }
}

/// One horizontal line of a part swept through the local XY plane.
/// At `height` the point (x, height, z) maps to (origin + axis*x, z).
/// Use an increasing sequence of heights and keep neighbouring lines
/// from crossing over the occupied portion of the grid.
#[derive(Clone, Copy, Debug)]
pub struct Crossbar {
    pub height: f32,
    pub origin: Vec2,
    pub axis: Vec2,
}

impl Crossbar {
    /// Interpolate between bars, extrapolating the end intervals
    /// for knots just outside the first and last bars.
    pub fn apply(bars: [Self; 3], p: Vec3) -> Vec3 {
        let i = usize::from(p.y >= bars[1].height);
        let (a, b) = (bars[i], bars[i + 1]);
        let t = (p.y - a.height) / (b.height - a.height);
        (a.origin + a.axis * p.x)
            .lerp(b.origin + b.axis * p.x, t)
            .extend(p.z)
    }

    fn profile(bars: [Self; 3]) -> [[f32; 4]; 4] {
        let [a, b, c] = bars;
        assert!(
            a.height < b.height
                && b.height < c.height
                && bars.iter().all(|k| k.height.is_finite()
                    && k.origin.is_finite()
                    && k.axis.is_finite()
                    && k.axis.length_squared() > 0.),
            "invalid crossbars"
        );
        // Header order distinguishes this from a Section without a
        // tag or an extra buffer. The first word is reserved for lighting.
        let bar = |p: Self| [p.origin.x, p.origin.y, p.axis.x, p.axis.y];
        [[0., c.height, a.height, b.height], bar(a), bar(b), bar(c)]
    }
}

/// A cross section that can twist independently around the local Y
/// axis. Stretch along X first, then yaw and translate in XZ. Three
/// sections share one profile, including their normal transforms.
#[derive(Clone, Copy, Debug)]
pub struct Ring {
    pub height: f32,
    pub stretch: f32,
    /// Radians in the open interval (-pi/2, pi/2).
    pub yaw: f32,
    pub offset: Vec2,
}

impl Ring {
    pub fn map(self, xz:Vec2) -> Vec2 {
        let (s,c)=self.yaw.sin_cos();
        self.offset+Vec2::new(c,-s)*(self.stretch*xz.x)+Vec2::new(s,c)*xz.y
    }

    /// Interpolate the *positions* of one point on consecutive rings.
    /// The end sections continue unchanged past their heights.
    pub fn apply(profile:[Self;3],p:Vec3)->Vec3 {
        let i=usize::from(p.y>=profile[1].height);
        let (a,b)=(profile[i],profile[i+1]);
        let t=((p.y-a.height)/(b.height-a.height)).clamp(0.,1.);
        let xz=Vec2::new(p.x,p.z);
        let m=a.map(xz).lerp(b.map(xz),t);
        Vec3::new(m.x,p.y,m.y)
    }

    fn profile(rings:[Self;3])->[[f32;4];4] {
        let [a,b,c]=rings;
        assert!(a.height < b.height && b.height < c.height &&
            rings.iter().all(|k|k.height.is_finite() && k.stretch.is_finite() && k.stretch>0.
                && k.yaw.abs()<std::f32::consts::FRAC_PI_2 && k.offset.is_finite()),
            "invalid rings");
        // Z < Y < W. The other axis-aligned profile uses Y < Z < W.
        let row = |k:Self| [k.stretch,k.yaw.sin(),k.offset.x,k.offset.y];
        [[0.,b.height,a.height,c.height],row(a),row(b),row(c)]
    }
}

/// Move the free edge of a component in its local XY plane and
/// progressively widen it across Z about the centre seam. The
/// four corners at `low.y` can move independently. Bilinear interpolation
/// across XZ lets one side move while the other stays put. The change
/// goes to zero at `high.y`. Points outside the rectangle use its edge
/// values in XZ and continue the slope below it in Y.
///
/// The corner order is (-X,-Z), (+X,-Z), (-X,+Z), (+X,+Z). Keep
/// the fold clear of the fixed edge and avoid crossing opposing corners.
#[derive(Clone, Copy, Debug)]
pub struct Fold {
    pub low: Vec3,
    pub high: Vec3,
    pub offsets: [Vec2; 4],
    /// Width at low.y relative to the original. One leaves Z unchanged.
    pub spread: f32,
}

impl Fold {
    /// Evaluate the deformation used by the draw, shadow and probe passes.
    pub fn apply(self, p: Vec3) -> Vec3 {
        let t = (p - self.low) / (self.high - self.low);
        let [a,b,c,d] = self.offsets;
        let x = t.x.clamp(0.,1.);
        let shift = a.lerp(b,x).lerp(c.lerp(d,x),t.z.clamp(0.,1.));
        let widen = (p.z - (self.low.z + self.high.z) * 0.5) * (self.spread - 1.);
        p + shift.extend(widen) * (1. - t.y).max(0.)
    }

    fn profile(self) -> [[f32; 4]; 4] {
        let extent = self.high - self.low;
        assert!(
            extent.is_finite() && extent.min_element() > 0.
                && self.spread.is_finite() && self.spread > 0.
                && self.offsets.iter().all(|d| d.is_finite() && d.y < extent.y),
            "invalid fold"
        );
        // Z > W identifies a two-level shape. A bend always has a
        // positive reciprocal height in Y. Store the width ratio
        // negated to distinguish a fold without another pose slot.
        let [a,b,c,d] = self.offsets;
        [
            [0., -self.spread, self.high.y, self.low.y],
            [self.low.x,self.low.z,extent.x.recip(),extent.z.recip()],
            [a.x,a.y,b.x,b.y],
            [c.x,c.y,d.x,d.y],
        ]
    }
}

/// Skin the bottom of a component to a second pose in the original
/// grid frame. Below `lower` the full change is applied, above `upper`
/// none is applied. Heights are in metres from the grid's low corner.
/// The ordinary part placement is applied last. Use small rotations
/// and keep enough space between heights to prevent folding the mesh.
#[derive(Clone, Copy, Debug)]
pub struct Bend {
    pub lower: f32,
    pub upper: f32,
    pub delta: Pose,
}

impl Bend {
    /// Evaluate the same smooth weights as the vertex shader.
    pub fn apply(self, p: Vec3) -> Vec3 {
        let t = ((self.upper - p.y) / (self.upper - self.lower)).clamp(0., 1.);
        p.lerp(
            self.delta.rotation * p + self.delta.translation,
            t * t * (3. - 2. * t),
        )
    }

    fn profile(self) -> [[f32; 4]; 4] {
        let Pose {
            rotation,
            translation,
        } = self.delta;
        assert!(
            self.lower.is_finite()
                && self.upper.is_finite()
                && self.lower < self.upper
                && rotation.is_normalized()
                && translation.is_finite(),
            "invalid bend"
        );
        // Descending heights distinguish a bend from a section profile
        // (ascending) or a palette override (equal). Store the change
        // from rest, so applying it takes a single multiply and add.
        let col = |e: Vec3, d: f32| (rotation * e - e).extend(d).to_array();
        [
            [0., 1. / (self.upper - self.lower), self.upper, self.lower],
            col(Vec3::X, translation.x),
            col(Vec3::Y, translation.y),
            col(Vec3::Z, translation.z),
        ]
    }
}

/// Per-frame writer for one figure. Invisible pieces require neither
/// transforms nor draw work. A component may be reused e.g. on both
/// shoulders, or with two different hands.
pub struct Assembly<'a> {
    parts: visibility::PieceView<'a>,
    draws: &'a mut [Parts],
    profiles: &'a mut Vec<[[f32; 4]; 4]>,
    palettes: u16,
    source: usize,
    instance: u32,
    level: usize,
    probe: bool,
    shadow_only: bool,
    left: usize,
}

impl Assembly<'_> {
    /// Omit the following pieces from this camera while retaining
    /// their real transforms in the close shadow map. For example, a
    /// camera mounted in a helmet sees its shadow on the hands. This
    /// applies to the live assembly only. Submit the subject before
    /// optional details to ensure its pose reservation is available.
    pub fn shadow_only(&mut self, place: impl FnOnce(&mut Self)) {
        let saved = self.shadow_only;
        self.shadow_only = true;
        place(self);
        self.shadow_only = saved;
    }

    #[inline]
    pub fn place(&mut self, part: usize, transform: PartTransform) {
        self.push(part, transform, None)
    }

    /// Place a group of rigid parts with their own library palette
    /// and uniform colour substitution. They share the parent's root,
    /// selection and lighting. The group costs one extra pose slot
    /// regardless of the number of transforms. An empty group costs none.
    pub fn with_palette(
        &mut self,
        palette: u16,
        uniform: [u8; 2],
        place: impl FnOnce(&mut dyn FnMut(usize, PartTransform)),
    ) {
        assert!(palette <= self.palettes, "invalid component palette");
        let mut record = None;
        place(&mut |part, transform| {
            let index = *record.get_or_insert_with(|| {
                assert!(self.left >= 2, "too many components on one actor");
                self.left -= 1;
                let id = self.profiles.len() as u32;
                // Reserve equal upper knots for a colour record. Shape
                // profiles always have strictly increasing heights.
                // The upload fills in the common centre in row[0][0].
                let dye = f32::from(u16::from_le_bytes(uniform));
                let mut row = [[0.; 4]; 4];
                row[0] = [0., f32::from(palette), dye, dye];
                self.profiles.push(row);
                id
            });
            self.push(part, transform, Some(index));
        });
    }

    fn place_shaped(&mut self,part:usize,transform:PartTransform,profile:[[f32;4];4]) {
        assert!(self.left>=2,"too many components on one actor");
        self.left-=1;
        let index=self.profiles.len() as u32;
        self.profiles.push(profile);
        self.push(part,transform,Some(index));
    }

    /// Blend two poses through the component without separating the
    /// mesh. Like [Self::shape], this consumes two reservation slots.
    pub fn bend(&mut self, part: usize, transform: PartTransform, bend: Bend) {
        self.place_shaped(part,transform,bend.profile());
    }

    /// Twist three sections of one part, using the same two slots
    /// as [Self::shape].
    pub fn twist(&mut self, part:usize,transform:PartTransform,rings:[Ring;3]) {
        self.place_shaped(part, transform, Ring::profile(rings));
    }

    /// Place a component with an independently moving edge. Like
    /// [Self::sweep], this consumes two slots.
    pub fn fold(&mut self, part: usize, transform: PartTransform, fold: Fold) {
        self.place_shaped(part,transform,fold.profile());
    }

    /// Sweep the part through three tilted cross sections before
    /// applying the rigid placement. Uses two slots like [Self::shape].
    /// Include a row of knots at the middle crossbar.
    pub fn sweep(&mut self, part: usize, transform: PartTransform, bars: [Crossbar; 3]) {
        self.place_shaped(part,transform,Crossbar::profile(bars));
    }

    /// Interpolate three ordered cross sections along local Y. The
    /// first and last continue unchanged outside their interval. Keep
    /// cell boundaries at the bends so neighbours share an edge.
    /// A shaped part uses two slots of the reservation.
    pub fn shape(&mut self, part: usize, transform: PartTransform, profile: [Section; 3]) {
        let [a, b, c] = profile;
        assert!(
            a.height < b.height
                && b.height < c.height
                && profile.iter().all(|p| p.height.is_finite()
                    && p.scale.is_finite()
                    && p.scale.min_element() > 0.
                    && p.offset.is_finite()),
            "invalid part profile"
        );
        assert!(self.left >= 2, "too many components on one actor");
        self.left -= 1;
        let row = |s: Section| [s.scale.x, s.scale.y, s.offset.x, s.offset.y];
        let profile_index = self.profiles.len() as u32;
        self.profiles
            .push([[0., a.height, b.height, c.height], row(a), row(b), row(c)]);
        self.push(part, transform, Some(profile_index));
    }

    fn push(&mut self, part: usize, transform: PartTransform, profile: Option<u32>) {
        assert!(self.left != 0, "too many components on one actor");
        self.left -= 1;
        let warped = profile.map(|i|&self.profiles[i as usize]);
        let Some((bin,layer)) = self.parts.bin(part,transform,warped,self.level==1) else {return;};
        let (bin,layer) = if self.shadow_only {
            // A colour-only part lies outside the shadow volume.
            if !matches!(bin, 1..=3) { return; }
            (2, 0)
        } else {
            (bin, layer)
        };
        self.draws[part][self.level].push(Choice {
            bin,layer,
            source: self.source,
            instance: self.instance,
            probe: self.probe,
            profile,
            transform,
        });
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Choice {
    pub source: usize,
    pub instance: u32,
    pub transform: PartTransform,
    pub profile: Option<u32>,
    pub probe: bool,
    pub bin: u8,
    pub layer: u8,
}
pub(crate) type Parts = [Vec<Choice>; 2];
pub(crate) type Sections = [Range<u32>; 2];

/// Exact sampled counterpart of a live rig. An application can fit
/// its joints towards the shared clip, then dissolve any residual
/// differences (individual proportions, cloth simulation, accessories)
/// on complementary samples. Both sides use the same lighting.
#[derive(Clone, Copy)]
pub struct RigBlend {
    /// World origin of the sampled mesh, including any root motion.
    pub at: DVec3,
    pub motion: Blend,
    pub transition: Option<Transition>,
    /// Fraction of the surface covered by the sampled pose, in [0, 1].
    pub weight: f32,
}

impl Collector<'_> {
    /// Submit a figure with a selection of live components. Reserve
    /// poses on the silhouette model. `limit` bounds the live slot count of
    /// this appearance. If the common pool has less room, draw the entire
    /// fallback model. The callback never runs for distant or culled
    /// instances. Use matching palettes and paint mode on both models.
    #[allow(clippy::too_many_arguments)]
    pub fn assemble(
        &mut self,
        silhouette: usize,
        library: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
        limit: usize,
        place: impl FnOnce(&mut Assembly<'_>),
    ) -> bool {
        self.assemble_scaled(
            silhouette, library, unit, gradient, palette, 1., limit, place,
        )
    }

    /// As [`Self::assemble`], with a uniform size in all detail levels.
    /// Submit attachments and cross sections in original model space.
    /// The complete figure is scaled around the instance origin.
    #[allow(clippy::too_many_arguments)]
    pub fn assemble_scaled(
        &mut self,
        silhouette: usize,
        library: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
        scale: f32,
        limit: usize,
        place: impl FnOnce(&mut Assembly<'_>),
    ) -> bool {
        self.assemble_blended(silhouette, library, unit, gradient, palette, scale, limit, None, place)
    }

    /// As [Self::assemble_scaled], but supply the exact animation to
    /// continue even if no live slots are free. Fade at close range,
    /// before the mesh itself changes into its distant image. A partial
    /// transition needs an extra instance but no additional pose slots.
    #[allow(clippy::too_many_arguments)]
    pub fn assemble_blended(
        &mut self,
        silhouette: usize,
        library: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
        scale: f32,
        limit: usize,
        sampled: Option<RigBlend>,
        place: impl FnOnce(&mut Assembly<'_>),
    ) -> bool {
        let m = &self.models[silhouette];
        let book = &self.models[library];
        assert!(!book.sections.is_empty(), "expected a component library");
        assert!(
            book.painted == m.painted && palette <= book.palettes(),
            "incompatible component palette"
        );
        let Some((draw, depth, radius)) =
            self.project(silhouette, unit, gradient, palette, true, scale)
        else {
            return false;
        };
        let share = self.mesh_share(m, depth, scale);
        let mut fallback;
        let mut sample_depth = depth;
        let mut tiles = 0;
        if let Some(sample) = sampled {
            let image = (f32::from_bits(draw.motion) * 16.).round() as u32 & 15;
            fallback = draw.with_tracks(sample.motion, m.tracks, image);
            fallback.position = (sample.at - self.eye).as_vec3().into();
            sample_depth += (sample.at - unit.at).as_vec3a().dot(self.forward);
            tiles = (sample.weight.clamp(0., 1.) * 16.).round() as u32;
            if let Some(change) = sample.transition {
                fallback.transition(self.frame, m.tracks, sample.motion, change);
            }
        } else {
            fallback = m.view_pose(draw);
        }
        if share == 0 || limit > self.live_parts - self.frame.posed_parts()
            || tiles == 16 || (sampled.is_some() && share < 16)
        {
            self.queue(
                silhouette,
                fallback,
                sample_depth,
                radius,
                true,
                None::<fn(&mut [PartTransform])>,
            );
            return false;
        }
        let draw = if tiles == 0 { draw.shared(share, false) } else { draw.shared(tiles, true) };
        let near = book
            .fine
            .as_ref()
            .is_some_and(|l| !fine_off() && (sampled.is_some()
                || depth - radius < l.error_m * detail_px() * self.detail * scale * fine_reach()));
        let figures = &mut self.frame.batches[silhouette].assembled;
        let instance = figures.len() as u32;
        // The silhouette receives light on behalf of the entire assembly.
        // Project the same live shadow as its selected pieces.
        let mut root = draw;
        // Only the sampled instance casts during the residual blend.
        root.gradient |= u32::from(near && tiles == 0);
        figures.push(root);
        let heading = Vec2::new((root.direction as i16) as f32, ((root.direction >> 16) as i16) as f32) / 32767.;
        let parts = visibility::PieceView {
            bounds: &book.bounds,
            view: self.animation_view(),
            window: self.window,
            origin: Vec3A::from_array(root.position),
            heading,
            scale,
            fade: self.frame.may_fade(&root),
        };
        let batch = &mut self.frame.batches[library];
        let mut writer = Assembly {
            parts,
            draws: &mut batch.pieces,
            profiles: &mut self.frame.profiles,
            palettes: book.palettes(),
            source: silhouette,
            instance,
            level: usize::from(near),
            // Schedule slightly before crowd_sun.glsl starts tracing at
            // 440 * 0.96 px. This only chooses where to evaluate a ray.
            // The transition and the direct fallback stay in the shader.
            probe: near && m.painted && depth * 410. < m.half_size().y * 64. * self.detail * scale,
            shadow_only: false,
            left: limit,
        };
        place(&mut writer);
        let placed = limit - writer.left;
        if placed == 0 {
            self.frame.batches[silhouette].assembled.pop();
            self.queue(
                silhouette,
                fallback,
                sample_depth,
                radius,
                true,
                None::<fn(&mut [PartTransform])>,
            );
            return false;
        }
        self.frame.attached += placed;
        // Changing over to its distant view, a figure is drawn by both:
        // the silhouette's view takes the samples its pieces leave.
        if tiles > 0 {
            let mut other = fallback.shared(tiles, false);
            let batch = &mut self.frame.batches[silhouette];
            if m.fine.is_some() && !fine_off() {
                other.gradient |= 1;
                batch.refined.push(other);
            } else {
                batch.geometry.push(other);
            }
        } else if share < 16 {
            self.frame.batches[silhouette]
                .distant
                .push(draw.shared(share, true));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twist_interpolates_about_a_common_pivot() {
        let pivot=Vec2::new(0.25,0.131);
        let rings=[-0.87,-0.45,0.07].map(|h|{
            let mut ring=Ring{height:h,stretch:1.-0.6*h,yaw:h*0.2,offset:Vec2::ZERO};
            ring.offset=pivot-ring.map(pivot);
            ring
        });
        let [header,a,b,c]=Ring::profile(rings);
        assert!(header[2]<header[1] && header[1]<header[3]);
        for x in [0.,0.25,0.77] {
            for y in [-0.94,-0.87,-0.62,-0.45,-0.27,0.07,0.43] {
                let p=Vec3::new(x,y,pivot.y);
                let v=Ring::apply(rings,p);
                let (a,b,lo,hi)=if y>=header[1] {(b,c,header[1],header[3])} else {(a,b,header[2],header[1])};
                let map=|[stretch,s,tx,tz]:[f32;4]| {
                    let c=(1.-s*s).sqrt();
                    Vec3::new(c*stretch*x+s*p.z+tx,y,-s*stretch*x+c*p.z+tz)
                };
                assert!(v.abs_diff_eq(map(a).lerp(map(b),((y-lo)/(hi-lo)).clamp(0.,1.)),1e-6));
                if x==pivot.x {assert!(v.abs_diff_eq(p,1e-6));}
            }
        }
    }

    #[test]
    fn independent_corners_share_the_fixed_edge_and_one_record() {
        use glam::vec3;
        for spread in [1., 1.46, 0.78] {
        let fold = Fold {
            spread,
            low: vec3(0.13,0.01,0.02), high: vec3(0.37,0.26,0.15),
            offsets: [Vec2::new(0.,0.02),Vec2::new(0.08,0.09),Vec2::new(-0.06,0.01),Vec2::ZERO],
        };
        let [row,rect,front,back] = fold.profile();
        assert!(row[2] > row[3] && row[1]<0.);
        for x in [-0.1,0.13,0.24,0.37,0.44] {
            for y in [0.,0.01,0.09,0.26,0.55] {
                for z in [0.,0.02,0.126,0.15,0.3] {
                    let p=vec3(x,y,z);
                    let sample=|a:[f32;4]| Vec2::new(a[0],a[1]).lerp(Vec2::new(a[2],a[3]),((p.x-rect[0])*rect[2]).clamp(0.,1.));
                    let line=sample(front).lerp(sample(back),((p.z-rect[1])*rect[3]).clamp(0.,1.));
                    let width=(z-rect[1]-0.5/rect[3])*(-row[1]-1.);
                    let pos=p+line.extend(width)*((row[2]-y)/(row[2]-row[3])).max(0.);
                    assert!(fold.apply(p).abs_diff_eq(pos,1e-6));
                    if y>=fold.high.y { assert_eq!(pos,p); }
                }
            }
        }
        }
    }

    #[test]
    fn tilted_sections_share_one_edge_and_use_one_profile() {
        let bars = [-2., -0.35, 0.67].map(|height| Crossbar {
            height,
            origin: Vec2::new(height * height * 0.55, height),
            axis: Vec2::new(1., -height * 0.19),
        });
        let profile = Crossbar::profile(bars);
        let [_, top, low, mid] = profile[0];
        assert!(low < mid && mid < top);
        for y in [low - 0.02, low, -0.6, mid, 0.2, top, top + 0.01] {
            let i = usize::from(y >= mid);
            let [start, end] = if i == 1 { [mid, top] } else { [low, mid] };
            for x in [-0.43, 0., 0.31] {
                let t = (y - start) / (end - start);
                let sample = |j: usize| {
                    let [a, b, c, d] = profile[j];
                    Vec2::new(a + c * x, b + d * x)
                };
                let expected = sample(i + 1).lerp(sample(i + 2), t).extend(-0.08);
                let q = Crossbar::apply(bars, Vec3::new(x, y, -0.08));
                assert!((q - expected).length() < 1e-6);
            }
        }
    }

    #[test]
    fn bent_parts_pin_the_top_and_follow_the_bottom_joint() {
        let bend = Bend {
            lower: 1.,
            upper: 3.,
            delta: Pose {
                rotation: Quat::from_rotation_z(0.15),
                translation: Vec3::new(0., -0.07, 0.015),
            },
        };
        let [header, a, b, c] = bend.profile();
        assert!(header[2] > header[3]);
        for y in [0., 1., 1.25, 2., 2.75, 3., 4.] {
            let p = Vec3::new(0.24, y, -0.21);
            let t = ((header[2] - y) * header[1]).clamp(0., 1.);
            let diff = Vec3::new(a[3], b[3], c[3])
                + Vec3::from_slice(&a) * p.x
                + Vec3::from_slice(&b) * p.y
                + Vec3::from_slice(&c) * p.z;
            let v = bend.apply(p);
            assert!((p + diff * t * t * (3. - 2. * t)).abs_diff_eq(v, 1e-6));
            if y >= 3. {
                assert_eq!(v, p);
            }
            if y <= 1. {
                assert!(v.abs_diff_eq(bend.delta.rotation * p + bend.delta.translation, 1e-6));
            }
        }
    }

    #[test]
    fn shaped_parts_stretch_about_a_fixed_axis_and_clamp_ends() {
        let axis = Vec2::new(2., 3.);
        let sections = [(1., 1.), (3., 2.), (7., 0.5)]
            .map(|(h, s)| Section::around(h, axis, Vec2::new(s, 1.), Vec2::new(0., h)));
        for (y, x, z) in [
            (-1., 3., 4.),
            (2., 3.5, 5.),
            (3., 4., 6.),
            (5., 3.25, 8.),
            (9., 2.5, 10.),
        ] {
            assert_eq!(
                Section::apply(sections, Vec3::new(3., y, 3.)),
                Vec3::new(x, y, z)
            );
            assert_eq!(Section::apply(sections, Vec3::new(2., y, 3.)).x, 2.);
        }
    }

    fn figure(n: usize) -> Result<Model> {
        let p = Pose {
            rotation: Quat::IDENTITY,
            translation: Vec3::splat(-0.25),
        };
        let one = Part {
            dims: [1; 3],
            cells: &[2],
            voxel_size_m: 0.5,
        };
        Model::bake_parts_with_phases(&vec![one; n], &vec![p; SAMPLES * n], 1)
    }

    #[test]
    fn joined_libraries_keep_both_levels_and_independent_keys() -> Result<()> {
        fn library(n: usize, colour: u8) -> Result<Model> {
            let mut rig = figure(n)?;
            rig.refine(0.013, |f| {
                for i in [0, n - 1] {
                    f.stamp(
                        i,
                        Part {
                            dims: [1; 3],
                            cells: &[colour],
                            voxel_size_m: 0.4,
                        },
                        0.,
                        [&[]; 3],
                        |p| Vec3::from(p.map(|c| c as f32)) * 0.4,
                    )?;
                }
                Ok(())
            })?;
            rig.into_components()
        }
        let mut all = library(MAX_PARTS, 11)?;
        assert_eq!(
            all.append_components(library(3, 15)?)?,
            MAX_PARTS..MAX_PARTS + 3
        );
        all.append_components(library(1, 17)?)?;
        assert_eq!(all.part_count(), MAX_PARTS + 4);
        assert_eq!(all.base_triangles(), all.part_count() * 12);
        assert_eq!(all.triangle_count(), all.base_triangles() + 12);
        let mut last = [0, all.fine_start()];
        for (part, pair) in all.sections.iter().enumerate() {
            let expected = match part {
                0 => 11,
                i if i == MAX_PARTS - 1 => 11,
                i if i == MAX_PARTS || i == MAX_PARTS + 2 => 15,
                i if i == MAX_PARTS + 3 => 17,
                _ => 2,
            };
            for (level, section) in pair.iter().enumerate() {
                assert_eq!(section.start, last[level]);
                last[level] = section.end;
                assert!(!section.is_empty());
                for index in section.clone() {
                    let v = all.vertices[all.indices[index as usize] as usize];
                    assert_eq!(v.face & 255, if level == 0 { 2 } else { expected });
                }
            }
        }
        assert_eq!(last, [all.fine_start(), all.indices.len() as u32]);
        Ok(())
    }

    #[test]
    fn incompatible_libraries_leave_the_first_intact() -> Result<()> {
        let mut all = figure(1)?.into_components()?;
        let mut different = figure(1)?.into_components()?;
        different.add_palette(&[[2, 4]])?;
        assert!(all.append_components(different).is_err());
        assert!(all.append_components(figure(1)?).is_err());
        assert_eq!(all.append_components(figure(2)?.into_components()?)?, 1..3);
        assert_eq!(all.base_triangles(), 3 * 12);
        assert_eq!(all.sections[2][0], 72..108);
        Ok(())
    }

    #[test]
    fn one_world_ray_per_distinct_component_position() -> Result<()> {
        let one = Part {
            dims: [1; 3],
            cells: &[2],
            voxel_size_m: 0.125,
        };
        let mut model = figure(2)?;
        model.refine(0.01, |fine| {
            for i in [1, 0, 1] {
                fine.stamp(i, one, 0.3, [&[]; 3], |q| {
                    Vec3::from(q.map(|v| v as f32)) * 0.125
                })?;
            }
            Ok(())
        })?;
        model.set_paint(
            2,
            Paint {
                albedo: Vec3::splat(0.65),
                roughness: 0.5,
                f0: 0.03,
                wrap: 0.,
            },
        )?;
        let model = model.into_components()?;
        assert!(model.sun_points(model.bytes()).1.is_empty());
        let (extra, spans) = model.sun_points(usize::MAX);
        let [_, images, vertices, indices] = model.buffers();
        let vertices: &[[u32; 4]] = bytemuck::cast_slice(vertices);
        let indices: &[u32] = bytemuck::cast_slice(indices);
        let first = images.len() / 4 + vertices.len() * 4 + indices.len();
        assert_eq!(spans.len(), 2);
        for (part, p) in model.sections.iter().zip(spans) {
            assert_eq!(p.count, 8);
            let start=p.shadow as usize-indices.len();
            let welded=&extra[start..start+part[1].len()];
            assert_eq!(welded.iter().copied().collect::<std::collections::HashSet<_>>().len(),8);
            for (&j,&i) in welded.iter().zip(&indices[part[1].start as usize..part[1].end as usize]){
                assert_eq!(vertices[j as usize][..3],vertices[i as usize][..3]);
            }
            for &i in &indices[part[1].start as usize..part[1].end as usize] {
                let rank = extra[extra.len() - 1 - i as usize];
                assert!(rank < p.count);
                let words = (p.first + 3 * rank) as usize - first;
                assert_eq!(&extra[words..words + 3], &vertices[i as usize][..3]);
            }
        }
        Ok(())
    }

    #[test]
    fn sort_chosen_components_only_and_fall_back_as_one_person() -> Result<()> {
        let mut person = figure(2)?;
        person.reserve_poses(1, 0.2)?;
        let mut library = figure(8)?;
        library.refine(0.007, |fine| {
            for i in [7, 3, 7] {
                fine.stamp(
                    i,
                    Part {
                        dims: [1; 3],
                        cells: &[1],
                        voxel_size_m: 0.5,
                    },
                    0.,
                    [&[]; 3],
                    |q| Vec3::from(q.map(|v| v as f32)) * 0.4,
                )?;
            }
            Ok(())
        })?;
        let mut library = library.into_components()?;
        assert_eq!(library.view_phases(), 0);
        assert_eq!(library.sections[7][1].len(), 72);
        assert_eq!(library.sections[3][1].len(), 36);
        assert_eq!(library.sections[0][1].len(), 36);
        assert!(library.reserve_poses(1, 0.).is_err());
        assert_eq!(
            library.bytes(),
            library.buffers().iter().map(|s| s.len()).sum::<usize>()
        );
        for m in [&mut library, &mut person] {
            assert_eq!(m.add_palette(&[[2, 3]])?, 1);
        }
        assert_eq!(library.buffers()[1].len(), 256);
        let mut models = [person, library];
        let unit = |d| Instance {
            at: DVec3::X * d,
            phase: 0.78,
            facing: Vec2::X,
            uniform: [0; 2],
            selected: false,
        };
        let camera = Camera {
            pos: DVec3::ZERO,
            yaw: 0.,
            pitch: 0.,
            fov_y: 1.,
        };
        let mut frame = Frame::default();
        for (depth, expected) in [(1., 48), (12., 36)] {
            let mut c = frame.begin(&models, camera, [1600, 1000])?;
            let bone = Pose {
                rotation: Quat::IDENTITY,
                translation: Vec3::splat(-0.25),
            };
            for z in [-3., 70.] {
                assert!(!c.assemble(0, 1, unit(z), Vec2::ZERO, 1, 2, |_| panic!()));
            }
            assert!(c.assemble(0, 1, unit(depth), Vec2::ZERO, 1, 2, |p| {
                p.place(7, bone.into());
                p.place(3, bone.into());
            }));
            assert!(!c.assemble(0, 1, unit(1.), Vec2::ZERO, 1, 1, |_| panic!()));
            assert_eq!(frame.counts().geometry, 2);
            assert_eq!(frame.counts().distant, 1);
            assert_eq!(frame.counts().culled, 1);
            assert_eq!(frame.posed_parts(), 2);
            assert_eq!(frame.geometry_triangles(&models), expected + 12);
        }
        // Exhausting slots doesn't restart an action or return to its
        // standing pose. Both members of a pair cover the same pixels.
        let mut c = frame.begin(&models, camera, [1600, 1000])?;
        let near = Pose {
            rotation: Quat::IDENTITY,
            translation: Vec3::splat(-0.25),
        };
        assert!(c.assemble(0, 1, unit(1.), Vec2::ZERO, 1, 2, |p| {
            p.shadow_only(|p| p.place(3, near.into()));
            p.place(7, near.into());
        }));
        let parts = &frame.batches[1].pieces;
        assert_eq!(parts[3][1][0].bin, 2);
        assert_eq!(parts[7][1][0].bin, 1);
        let mut c = frame.begin(&models, camera, [1600, 1000])?;
        let sample = RigBlend {
            at: DVec3::X * 1.25, motion: Blend::single(4.25), transition: None, weight: 0.375,
        };
        let bone = Pose { rotation: Quat::IDENTITY, translation: Vec3::ZERO };
        assert!(c.assemble_blended(0, 1, unit(1.), Vec2::ZERO, 1, 1., 2, Some(sample),
            |p| { p.place(3, bone.into()); p.place(7, bone.into()); }));
        assert!(!c.assemble_blended(0, 1, unit(1.), Vec2::ZERO, 1, 1., 2, Some(sample), |_| panic!()));
        let batch = &frame.batches[0];
        let assembled = &batch.assembled[0];
        let [mixed, full] = &batch.geometry[..] else { panic!() };
        assert_eq!(mixed.motion, full.motion);
        assert_eq!(mixed.position, [1.25, 0., 0.]);
        assert_eq!(assembled.gradient & (TIER_SHARE|TIER_SECOND), (6<<16)|TIER_SECOND);
        assert_eq!(mixed.gradient & (TIER_SHARE|TIER_SECOND), 6<<16);
        assert!(frame.may_fade(mixed) && frame.may_fade(assembled) && !frame.may_fade(full));
        // Two recoloured pieces share one slot. Empty callbacks consume
        // no slots, in particular when an attachment is invisible.
        models[0].reserve_poses(3, 0.)?;
        let mut c = frame.begin(&models, camera, [1600, 1000])?;
        let transform = PartTransform::from(Pose {
            rotation: Quat::IDENTITY,
            translation: Vec3::ZERO,
        });
        assert!(c.assemble(0, 1, unit(1.), Vec2::ZERO, 0, 3, |p| {
            p.with_palette(0, [0, 0], |_| {});
            p.with_palette(1, [2, 4], |place| {
                place(7, transform);
                place(3, transform);
            });
        }));
        assert_eq!(frame.profiles.len(), 1);
        assert_eq!(frame.posed_parts(), 3);
        assert_eq!(frame.profiles[0][0], [0., 1., 1026., 1026.]);

        models.swap(0, 1);
        let mut c = frame.begin(&models, camera, [1600, 1000])?;
        assert!(!c.assemble(1, 0, unit(1.), Vec2::ZERO, 1, 1, |_| {}));
        assert_eq!(frame.posed_parts(), 0);
        assert_eq!(frame.geometry_triangles(&models), 24);
        Ok(())
    }
}
