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
        self.sections = groups;
        // Placements supply their own transforms. Retain one track to
        // keep the pose descriptor valid and the next offset aligned
        // exactly as it is for a one-part animated model.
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

        // Keep the original reference centre. The silhouette still
        // supplies the cull bounds for each assembled instance.
        let delta = (other.center_y - self.center_y).abs();
        self.width = self.width.max(other.width);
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
        for spans in &self.sections {
            known.clear();
            let first = (bytes / 4 + samples.len()) as u32;
            for &i in &self.indices[spans[1].start as usize..spans[1].end as usize] {
                let point = self.vertices[i as usize].position.map(f32::to_bits);
                let next = known.len() as u32;
                let rank = *known.entry(point).or_insert_with(|| {
                    samples.extend(point);
                    next
                });
                let slot = &mut ranks[i as usize];
                if *slot != u32::MAX && *slot != rank {
                    return Default::default();
                }
                *slot = rank;
            }
            sections.push(SunPoints {
                first,
                count: known.len() as u32,
            });
        }
        if self.bytes() + 4 * (samples.len() + ranks.len()) > limit {
            return Default::default();
        }
        // Walk backwards from the end of Views by vertex index. The paint
        // offsets stay fixed and no extra draw parameter is needed.
        samples.extend(ranks.into_iter().rev());
        (samples, sections)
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
    draws: &'a mut [Parts],
    profiles: &'a mut Vec<[[f32; 4]; 4]>,
    palettes: u16,
    source: usize,
    instance: u32,
    level: usize,
    probe: bool,
    left: usize,
}

impl Assembly<'_> {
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

    /// Blend two poses through the component without separating the
    /// mesh. Like [Self::shape], this consumes two reservation slots.
    pub fn bend(&mut self, part: usize, transform: PartTransform, bend: Bend) {
        assert!(self.left >= 2, "too many components on one actor");
        self.left -= 1;
        let index = self.profiles.len() as u32;
        self.profiles.push(bend.profile());
        self.push(part, transform, Some(index));
    }

    /// Sweep the part through three tilted cross sections before
    /// applying the rigid placement. Uses two slots like [Self::shape].
    /// Include a row of knots at the middle crossbar.
    pub fn sweep(&mut self, part: usize, transform: PartTransform, bars: [Crossbar; 3]) {
        assert!(self.left >= 2, "too many components on one actor");
        self.left -= 1;
        let index = self.profiles.len() as u32;
        self.profiles.push(Crossbar::profile(bars));
        self.push(part, transform, Some(index));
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
        self.draws[part][self.level].push(Choice {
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
}
pub(crate) type Parts = [Vec<Choice>; 2];
pub(crate) type Sections = [Range<u32>; 2];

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
        if share == 0 || limit > self.live_parts - self.frame.posed_parts() {
            self.queue(
                silhouette,
                draw,
                depth,
                radius,
                None::<fn(&mut [PartTransform])>,
            );
            return false;
        }
        let draw = draw.shared(share, false);
        let near = book
            .fine
            .as_ref()
            .is_some_and(|l| !fine_off() && depth - radius < l.error_m * detail_px() * self.detail * scale * fine_reach());
        let figures = &mut self.frame.batches[silhouette].assembled;
        let instance = figures.len() as u32;
        // The silhouette receives light on behalf of the entire assembly.
        // Project the same live shadow as its selected pieces.
        let mut root = draw;
        root.gradient |= u32::from(near);
        figures.push(root);
        let batch = &mut self.frame.batches[library];
        let mut writer = Assembly {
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
            left: limit,
        };
        place(&mut writer);
        let placed = limit - writer.left;
        if placed == 0 {
            self.frame.batches[silhouette].assembled.pop();
            self.queue(
                silhouette,
                draw,
                depth,
                radius,
                None::<fn(&mut [PartTransform])>,
            );
            return false;
        }
        self.frame.attached += placed;
        // Changing over to its distant view, a figure is drawn by both:
        // the silhouette's view takes the samples its pieces leave.
        if share < 16 {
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
