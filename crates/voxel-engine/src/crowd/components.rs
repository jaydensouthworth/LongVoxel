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
        // Keep materials and palettes at offset zero.
        self.atlas = self.atlas.split_off(atlas::words(self.phases));
        self.phases = 0;
        Ok(self)
    }
}

/// Per-frame writer for one figure. Invisible pieces require neither
/// transforms nor draw work. A component may be reused e.g. on both
/// shoulders, or with two different hands.
pub struct Assembly<'a> {
    draws: &'a mut [Parts],
    source: usize,
    instance: u32,
    level: usize,
    left: usize,
}

impl Assembly<'_> {
    #[inline]
    pub fn place(&mut self, part: usize, transform: PartTransform) {
        assert!(self.left != 0, "too many components on one actor");
        self.left -= 1;
        self.draws[part][self.level].push(Choice {
            source: self.source,
            instance: self.instance,
            transform,
        });
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Choice {
    pub source: usize,
    pub instance: u32,
    pub transform: PartTransform,
}
pub(crate) type Parts = [Vec<Choice>; 2];
pub(crate) type Sections = [Range<u32>; 2];

impl Collector<'_> {
    /// Submit a figure with a selection of live components. Reserve
    /// poses on the silhouette model. `limit` bounds the part count of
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
        let m = &self.models[silhouette];
        let book = &self.models[library];
        assert!(!book.sections.is_empty(), "expected a component library");
        assert!(
            book.painted == m.painted && palette <= book.palettes(),
            "incompatible component palette"
        );
        let Some((draw, depth, radius)) = self.project(silhouette, unit, gradient, palette, true)
        else {
            return false;
        };
        if !self.detailed(m, depth) || limit > self.live_parts - self.frame.posed_parts() {
            self.queue(
                silhouette,
                draw,
                depth,
                radius,
                None::<fn(&mut [PartTransform])>,
            );
            return false;
        }
        let near = book
            .fine
            .as_ref()
            .is_some_and(|l| depth - radius < l.error_m * 32. * self.detail);
        let figures = &mut self.frame.batches[silhouette].assembled;
        let instance = figures.len() as u32;
        figures.push(draw);
        let batch = &mut self.frame.batches[library];
        let mut writer = Assembly {
            draws: &mut batch.pieces,
            source: silhouette,
            instance,
            level: usize::from(near),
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
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        models.swap(0, 1);
        let mut c = frame.begin(&models, camera, [1600, 1000])?;
        assert!(!c.assemble(1, 0, unit(1.), Vec2::ZERO, 1, 1, |_| {}));
        assert_eq!(frame.posed_parts(), 0);
        assert_eq!(frame.geometry_triangles(&models), 24);
        Ok(())
    }
}
