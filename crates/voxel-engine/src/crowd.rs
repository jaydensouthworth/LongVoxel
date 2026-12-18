//! Instanced voxel characters. The asset owns voxel surfaces, a sampled
//! joint palette and a set of directional depth images derived from the
//! same mesh. A shared animation costs only one instance record per
//! character. Nearby actors can additionally stream individual poses.
mod atlas;
mod components;
pub use components::{Assembly, Bend, Crossbar, Section};
pub(crate) use components::{Parts, Sections, SunPoints};
mod fine;
mod surface;
use crate::types::Camera;
use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};
pub use fine::FineSurface;
use glam::{DVec3, Quat, Vec2, Vec3, Vec3A};

/// A figure shorter than this many pixels is drawn from its directional
/// views. Set LV_CROWD_DETAIL_PX to measure the cost of the meshes drawn
/// above it. The views hold 32 texels and soften beyond that.
pub(crate) fn detail_px() -> f32 {
    static PIXELS: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *PIXELS.get_or_init(|| {
        std::env::var("LV_CROWD_DETAIL_PX")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|p: &f32| p.is_finite() && *p >= 8.)
            .unwrap_or(32.)
    })
}

/// (to measure with, LV_CROWD_FINE_REACH: how many times farther than
/// "its error is a pixel" a figure keeps its fine geometry. One unless
/// set. The rule is right where a model states its true error: a game
/// whose figures changed visibly at the switch had stated half of it.)
pub(crate) fn fine_reach() -> f32 {
    static REACH: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *REACH.get_or_init(|| {
        std::env::var("LV_CROWD_FINE_REACH")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|r: &f32| r.is_finite() && (0.25..=16.).contains(r))
            .unwrap_or(1.)
    })
}

/// (diagnostic, LV_CROWD_SKIP with b: a mesh gives way to its distant
/// view at a line, as it did before the two were drawn together across
/// a band of sizes)
pub(crate) fn tier_band_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LV_CROWD_SKIP").is_ok_and(|parts| parts.contains('b')))
}

/// (diagnostic, LV_CROWD_SKIP with f: no figure is given its fine
/// geometry and close shading)
pub(crate) fn fine_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LV_CROWD_SKIP").is_ok_and(|parts| parts.contains('f')))
}

/// One sample of a part's rigid transform, from its model's low corner
/// (metres) into the character's coordinate system. +Y is up, +X forward.
#[derive(Debug, Clone, Copy)]
pub struct Pose {
    pub rotation: Quat,
    pub translation: Vec3,
}

/// Transform of one visible piece, relative to the character. Column
/// lengths scale the original voxel grid along its local axes. The last
/// component of each column holds one component of the translation.
/// Unassigned pieces are hidden, which allows optional layers and props.
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct PartTransform {
    columns: [[f32; 4]; 3],
}

impl PartTransform {
    /// Scale the authored part about its low corner *before* rotating it.
    /// A uniform zero scale hides a piece. Reflections would reverse winding.
    #[inline]
    pub fn scaled(pose: Pose, scale: Vec3) -> Self {
        debug_assert!(pose.translation.is_finite() && pose.rotation.is_normalized());
        debug_assert!(scale.is_finite() && (scale.min_element() > 0. || scale == Vec3::ZERO));
        let r = glam::Mat3::from_quat(pose.rotation);
        Self {
            columns: [
                (r.x_axis * scale.x).extend(pose.translation.x).to_array(),
                (r.y_axis * scale.y).extend(pose.translation.y).to_array(),
                (r.z_axis * scale.z).extend(pose.translation.z).to_array(),
            ],
        }
    }
}

impl From<Pose> for PartTransform {
    #[inline]
    fn from(pose: Pose) -> Self {
        Self::scaled(pose, Vec3::ONE)
    }
}

// The sign bit of the normalised phase is free. For a live pose the
// lower 24 bits address a part in the current frame, leaving seven
// phase bits for the directional shadow. Static batches keep full f32
// interpolation and the same 32 byte instance record as before.
const LIVE: u32 = 1 << 31;
const PART_LIMIT: usize = 1 << 24;

pub(crate) fn live_capacity(models: &[Model]) -> Result<usize> {
    let sum = models
        .iter()
        .fold(0usize, |n, m| n.saturating_add(m.live_parts));
    ensure!(sum <= PART_LIMIT, "crowd pose address space exhausted");
    Ok(sum)
}

/// Per-part transforms in sample-major order. The last sample precedes
/// the end of the cycle by one sample interval.
pub const SAMPLES: usize = 64;
pub const MAX_PARTS: usize = 256;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Joint {
    rotation: [f32; 4],
    translation: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Vertex {
    position: [f32; 3],
    // material (8), face (3), occlusion (5), part (8), normal offset (8)
    face: u32,
}

/// Model-local paint. Overrides the world material at the final index
/// after both palette and uniform substitution, including on far views.
/// Channels and diffuse wrap are linear and dimensionless.
#[derive(Clone, Copy, Debug)]
pub struct Paint {
    pub albedo: Vec3,
    pub roughness: f32,
    pub f0: f32,
    /// Wrap diffuse light past the geometric terminator on soft surfaces.
    pub wrap: f32,
}

impl Paint {
    fn words(self) -> Result<[u32; 4]> {
        ensure!(
            self.albedo.is_finite()
                && self.albedo.min_element() >= 0.
                && self.albedo.max_element() <= 1.
                && [self.roughness, self.f0, self.wrap]
                    .iter()
                    .all(|x| (0. ..=1.).contains(x)),
            "invalid crowd paint"
        );
        let channel = |x: f32| (x * 1023.).round() as u32;
        let [r, g, b] = self.albedo.to_array().map(f32::to_bits);
        Ok([
            r,
            g,
            b,
            1 << 31 | channel(self.roughness) | channel(self.f0) << 10 | channel(self.wrap) << 20,
        ])
    }
}

const PAINT_WORDS: usize = 256 * 4;

/// A rigid, dense piece of a crowd model. Cells are x-fastest material
/// indices, with zero for air. Its pose places the low corner in metres.
/// A model can mix resolutions without changing the skeleton, instance
/// layout, world grid, or the scale of its distant views.
#[derive(Clone, Copy, Debug)]
pub struct Part<'a> {
    pub dims: [u32; 3],
    pub cells: &'a [u8],
    pub voxel_size_m: f32,
}

pub struct Model {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    fine: Option<fine::Level>,
    pub(crate) sections: Vec<Sections>,
    joints: Vec<Joint>,
    atlas: Vec<u32>,
    phases: usize,
    pub(crate) painted: bool,
    live_parts: usize,
    pose_margin: f32,
    center_y: f32,
    radius: f32,
    width: f32,
    height: f32,
}

impl Model {
    /// Surface extraction and view generation happen once, at asset load.
    /// A piece is a dense x-fastest array of material IDs. Zero is air.
    pub fn bake(parts: &[([u32; 3], &[u8])], poses: &[Pose]) -> Result<Self> {
        Self::build(
            parts.iter().map(|&(dims, cells)| Part {
                dims,
                cells,
                voxel_size_m: crate::VOXEL_SIZE_M as f32,
            }),
            poses,
            atlas::PHASES,
            &[],
            0,
        )
    }

    /// Like [Self::bake], with independent voxel sizes for each piece.
    /// Provide one [Pose] per part for each sample in sample-major order.
    pub fn bake_parts(parts: &[Part<'_>], poses: &[Pose]) -> Result<Self> {
        Self::bake_parts_with_phases(parts, poses, atlas::PHASES)
    }

    /// Select the number of poses used for distant images and projected
    /// shadows (1, 2, 4, 8, or 16). All [SAMPLES] joint poses still drive
    /// close geometry. A phase costs about 578 KiB per model. Rigid models
    /// always share a single phase, including when using [Self::bake].
    pub fn bake_parts_with_phases(
        parts: &[Part<'_>],
        poses: &[Pose],
        phases: usize,
    ) -> Result<Self> {
        Self::build(parts.iter().copied(), poses, phases, &[], 0)
    }

    /// Bake per-vertex shading directions from the local occupancy
    /// gradient. Supply one strength per part from zero (flat faces)
    /// to one (full rounding). Occupancy, depth and joints are unchanged.
    pub fn bake_sculpted(
        parts: &[Part<'_>],
        poses: &[Pose],
        phases: usize,
        rounding: &[f32],
    ) -> Result<Self> {
        Self::bake_rigged(parts, poses, phases, rounding, 0)
    }

    /// Like [Self::bake_sculpted], with additional control joints for
    /// [FineSurface::skin]. Append these transforms to *each* sample
    /// and live pose. They need no duplicate voxel volume, base mesh
    /// or draw. The total palette must still fit in [MAX_PARTS].
    pub fn bake_rigged(
        parts: &[Part<'_>],
        poses: &[Pose],
        phases: usize,
        rounding: &[f32],
        controls: usize,
    ) -> Result<Self> {
        ensure!(
            rounding.len() == parts.len() && rounding.iter().all(|x| (0. ..=1.).contains(x)),
            "invalid per-part rounding"
        );
        Self::build(parts.iter().copied(), poses, phases, rounding, controls)
    }

    fn build<'a>(
        parts: impl ExactSizeIterator<Item = Part<'a>>,
        poses: &[Pose],
        phases: usize,
        rounding: &[f32],
        controls: usize,
    ) -> Result<Self> {
        ensure!(
            phases.is_power_of_two() && phases <= atlas::PHASES,
            "invalid number of directional phases"
        );
        let count = parts.len().saturating_add(controls);
        ensure!(
            parts.len() != 0 && count <= MAX_PARTS,
            "invalid crowd part count"
        );
        ensure!(
            poses.len() == count * SAMPLES,
            "incorrect crowd pose palette length"
        );
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        let mut joints = Vec::with_capacity(poses.len());
        for p in poses {
            ensure!(
                p.translation.is_finite() && p.rotation.is_normalized(),
                "invalid crowd transform"
            );
            joints.push(Joint {
                rotation: p.rotation.to_array(),
                translation: p.translation.extend(0.).to_array(),
            });
        }
        let mut radius_xz_sq: f32 = 0.;
        for (part, piece) in parts.enumerate() {
            let start = vertices.len();
            surface::extract(part as u32, piece, &mut vertices, &mut indices)?;
            ensure!(vertices.len() > start, "empty part {part} in crowd model");
            if !rounding.is_empty() && rounding[part] > 0. {
                surface::sculpt(piece, &mut vertices[start..], rounding[part]);
            }
            for p in poses[part..].iter().step_by(count) {
                for v in &vertices[start..] {
                    let point = p.rotation * Vec3::from(v.position) + p.translation;
                    lo = lo.min(point);
                    hi = hi.max(point);
                    radius_xz_sq = radius_xz_sq.max(point.x * point.x + point.z * point.z);
                }
            }
        }
        let center_y = 0.5 * (hi.y + lo.y);
        let height = hi.y - lo.y;
        let radius = (radius_xz_sq + 0.25 * height * height).sqrt();
        ensure!(
            radius > 0. && radius.is_finite() && center_y.is_finite(),
            "invalid crowd extent"
        );
        let rigid = poses
            .iter()
            .skip(count)
            .zip(poses)
            .all(|(a, b)| a.rotation == b.rotation && a.translation == b.translation);
        let mut model = Model {
            phases: if rigid { 1 } else { phases },
            vertices,
            indices,
            fine: None,
            sections: Vec::new(),
            joints,
            center_y,
            radius,
            height,
            width: 2. * radius_xz_sq.sqrt(),
            painted: false,
            live_parts: 0,
            pose_margin: 0.,
            atlas: Vec::new(),
        };
        model.atlas = atlas::bake(&model)?;
        Ok(model)
    }

    /// Install a material variant before calling set_crowd. Each variant
    /// occupies 256 bytes once on the model, shared by both detail levels.
    /// Index 0 is the authored appearance. Remaps are simultaneous and
    /// apply before the instance's optional uniform colour.
    pub fn add_palette(&mut self, changes: &[[u8; 2]]) -> Result<u16> {
        let index = self.palettes() + 1;
        ensure!(index < 1 << 15, "too many crowd palettes");
        let mut table = std::array::from_fn::<_, 256, _>(|i| i as u8);
        for &[from, to] in changes {
            ensure!(from != 0 && to != 0, "crowd palette changes occupancy");
            table[from as usize] = to;
        }
        self.atlas.extend(
            table
                .chunks_exact(4)
                .map(|q| u32::from_le_bytes(q.try_into().unwrap())),
        );
        Ok(index)
    }

    /// Contribute space for this many individual poses per frame to
    /// the model table's shared pool. Call before installing the models.
    /// Budget 48 bytes per part per frame (64 with component libraries),
    /// with two frames in flight.
    /// Other models may use spare space. Positions should stay within
    /// the baked bounds expanded by `margin_m` for frustum culling.
    pub fn reserve_poses(&mut self, count: usize, margin_m: f32) -> Result<()> {
        ensure!(self.sections.is_empty(), "reserve poses on the figure");
        ensure!(
            margin_m.is_finite() && margin_m >= 0.,
            "invalid pose margin"
        );
        ensure!(
            count <= PART_LIMIT / self.part_count(),
            "crowd pose capacity overflow"
        );
        self.live_parts = self.part_count() * count;
        self.pose_margin = margin_m;
        Ok(())
    }

    /// Supply local colour and light response without spending a world
    /// material index. A painted model also samples overhead cover at
    /// both detail levels. Existing palette numbers are stable in either order.
    pub fn set_paint(&mut self, id: u8, paint: Paint) -> Result<()> {
        ensure!(id != 0, "index zero is air");
        let words = paint.words()?;
        let base = atlas::words(self.phases);
        if !self.painted {
            self.atlas.splice(base..base, [0; PAINT_WORDS]);
            self.painted = true;
        }
        let offset = base + 4 * id as usize;
        self.atlas[offset..offset + 4].copy_from_slice(&words);
        Ok(())
    }

    /// Add a fine, object-space grain and a slight roll at carved
    /// surface boundaries when this paint is resolved up close.
    pub fn set_carved_paint(&mut self, id: u8, paint: Paint) -> Result<()> {
        self.set_paint(id, paint)?;
        self.atlas[atlas::words(self.phases) + 4 * id as usize + 3] |= 1 << 30;
        Ok(())
    }

    /// Paint a scuffed, matte surface. The stain follows the moving part
    /// in metres and collects in its creases. Distant views use the area
    /// mix. Both colours are linear, coverage is in 0..=1.
    pub fn set_weathered_paint(
        &mut self,
        id: u8,
        paint: Paint,
        stain: Vec3,
        coverage: f32,
    ) -> Result<()> {
        ensure!(
            stain.is_finite()
                && stain.min_element() >= 0.
                && stain.max_element() <= 1.
                && (0. ..=1.).contains(&coverage),
            "invalid crowd stain"
        );
        self.set_paint(id, paint)?;
        // The two high bits encode plain (10), carved (11) or
        // weathered (01). Keep one four-word entry per final colour
        // and the same palette offsets for impostors and joints.
        let base = atlas::words(self.phases) + 4 * id as usize;
        let [r, g, b] = paint.albedo.to_array();
        let pair =
            |a: f32, b: f32| (a * 65535.).round() as u32 | ((b * 65535.).round() as u32) << 16;
        self.atlas[base] = pair(r, g);
        self.atlas[base + 1] = pair(b, coverage);
        let [x, y, z] = stain.to_array().map(|v| (v.sqrt() * 1023.).round() as u32);
        self.atlas[base + 2] = x | y << 10 | z << 20;
        self.atlas[base + 3] ^= 3 << 30;
        Ok(())
    }

    fn palettes(&self) -> u16 {
        let start = atlas::words(self.phases) + usize::from(self.painted) * PAINT_WORDS;
        ((self.atlas.len() - start) / 64) as u16
    }

    pub(crate) fn buffers(&self) -> [&[u8]; 4] {
        [
            bytemuck::cast_slice(&self.joints),
            if self.atlas.is_empty() {
                bytemuck::bytes_of(&0u32)
            } else {
                bytemuck::cast_slice(&self.atlas)
            },
            bytemuck::cast_slice(&self.vertices),
            bytemuck::cast_slice(&self.indices),
        ]
    }

    pub(crate) fn radius(&self) -> f32 {
        self.radius
    }

    // Include the space swept between baked samples as well as the
    // caller's envelope for live poses. Calculated once at upload.
    pub(crate) fn cull_radius(&self) -> f32 {
        let radius = self.fine.as_ref().map_or(self.radius, |l| l.radius);
        if !self.sections.is_empty() {
            return radius; // the silhouette owns the bound for assembled units
        }
        let mut reach2 = [0.0_f32; MAX_PARTS];
        for v in &self.vertices {
            let i = ((v.face >> 16) & 255) as usize;
            reach2[i] = reach2[i].max(Vec3::from(v.position).length_squared());
        }
        let parts = self.part_count();
        let mut margin = self.pose_margin;
        for (i, a) in self.joints.iter().enumerate() {
            let b = self.joints[(i + parts) % self.joints.len()];
            if a.rotation == b.rotation {
                continue; // translation alone stays inside the convex bound
            }
            // In the nearest half-interval, nlerp through an angle θ
            // can displace a point by at most 2 r sin(θ/4), and the
            // joint translates by at most half the key separation.
            let q = Quat::from_array(a.rotation);
            let dot = q.dot(Quat::from_array(b.rotation)).abs().min(1.);
            let arc = ((2. - 2. * dot) * reach2[i % parts]).sqrt();
            let shift = Vec3::from_slice(&a.translation) - Vec3::from_slice(&b.translation);
            margin = margin.max(arc + 0.5 * shift.length());
        }
        radius + margin
    }

    /// Actual number of animation steps in the directional image atlas.
    pub fn view_phases(&self) -> usize {
        self.phases
    }

    pub fn part_count(&self) -> usize {
        if self.sections.is_empty() {
            self.joints.len() / SAMPLES
        } else {
            self.sections.len()
        }
    }
    /// Triangle count of the nearest surface.
    pub fn triangle_count(&self) -> usize {
        (self.indices.len() - self.fine_start() as usize) / 3
    }

    pub fn has_refinement(&self) -> bool {
        self.fine.is_some()
    }

    pub(crate) fn fine_start(&self) -> u32 {
        self.fine.as_ref().map_or(0, |level| level.start)
    }

    /// Triangle count of the surface used to make directional views.
    pub fn base_triangles(&self) -> usize {
        self.fine
            .as_ref()
            .map_or(self.indices.len(), |l| l.start as usize)
            / 3
    }
    pub fn bytes(&self) -> usize {
        use std::mem::size_of_val;
        size_of_val(self.vertices.as_slice())
            + size_of_val(self.indices.as_slice())
            + size_of_val(self.joints.as_slice())
            + size_of_val(self.atlas.as_slice()).max(4)
    }

    /// Conservative axis-aligned bounds about the vertical axis, in metres.
    pub fn half_size(&self) -> Vec3 {
        Vec3::new(self.width, self.height, self.width) * 0.5
    }

    pub fn center_y(&self) -> f32 {
        self.center_y
    }
}

/// Device-local bytes for the library and shared attachments. Count the
/// four-sample RGBA8 and D32 surfaces once, even with many painted models.
/// Callers can round the window area up to the renderer's allocation tiles.
pub fn resident_bytes(models: &[Model], pixels: u64) -> u64 {
    let mut bytes = 0u64;
    let mut painted = false;
    let mut refined = false;
    for model in models {
        bytes = bytes.saturating_add(model.bytes() as u64);
        painted |= model.painted;
        refined |= model.has_refinement();
    }
    if refined {
        bytes = bytes.saturating_add(1536 * 1536 * 4);
    }
    if painted {
        bytes = bytes.saturating_add(pixels.saturating_mul(4 * (4 + 4)));
    }
    bytes
}

/// World-relative data is narrowed to f32 after subtracting the eye.
/// Facing is (cos yaw, sin yaw), turning +X toward +Z.
#[derive(Debug, Clone, Copy)]
pub struct Instance {
    pub at: DVec3,
    pub facing: Vec2,
    /// Cycles, in [0, 1).
    pub phase: f32,
    /// Replace one uniform material by another, [source, destination].
    /// [0, 0] keeps the authored palette.
    pub uniform: [u8; 2],
    pub selected: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct DrawUnit {
    position: [f32; 3],
    motion: u32,
    // A unit direction needs two signed normalized coordinates.
    // Leave a full float for size without widening the instance stream.
    direction: u32,
    scale: f32,
    style: u32,
    // The slope of the ground in two signed halves. The lowest bit of
    // the first says the figure has its own near shadow map; the
    // lowest five of the second carry the change of tier below. A
    // slope is none the worse for a thousandth.
    gradient: u32,
}

/// The sizes, as multiples of the size at which a mesh gives way to its
/// distant view, between which both are drawn (see `mesh_share`).
/// The whole band is above that size: a mesh costs what it did when it
/// simply stopped there, and what is added is a small view of each
/// figure up to a quarter larger. (About it, seven eighths to nine
/// eighths, there were some 15% more meshes to draw and a walk through
/// a market town lost 0.12 ms of GPU time a frame.)
const TIER_BAND: [f32; 2] = [1., 1.25];
/// In [DrawUnit::gradient]: the mesh's share of the figure in
/// sixteenths while both tiers draw it (nothing when one draws it all).
const TIER_SHARE: u32 = 15 << 16;
/// In [DrawUnit::gradient]: the distant view of a figure whose mesh is
/// drawn as well. The mesh casts the figure's shadow, the view none.
const TIER_NO_SHADOW: u32 = 1 << 20;

impl DrawUnit {
    #[inline]
    fn shared(mut self, mesh_sixteenths: u32, second: bool) -> Self {
        let share = if mesh_sixteenths >= 16 { 0 } else { mesh_sixteenths };
        self.gradient = (self.gradient & !(TIER_SHARE | TIER_NO_SHADOW))
            | (share << 16)
            | if second { TIER_NO_SHADOW } else { 0 };
        self
    }

    /// Drawn in part only, the rest of it by its other tier.
    #[inline]
    fn in_part(&self) -> bool {
        self.gradient & TIER_SHARE != 0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub geometry: usize,
    pub distant: usize,
    pub culled: usize,
}

impl Counts {
    pub fn submitted(&self) -> usize {
        self.geometry + self.distant
    }
    pub fn total(&self) -> usize {
        self.submitted() + self.culled
    }
}

#[derive(Default)]
struct Batch {
    posed_stride: usize,
    refined: Vec<DrawUnit>,
    geometry: Vec<DrawUnit>,
    distant: Vec<DrawUnit>,
    assembled: Vec<DrawUnit>,
    pieces: Vec<Parts>,
}

/// Reuse across frames. Only instances intersecting the camera frustum
/// enter the upload lists. No count-based LOD or arbitrary draw limit.
#[derive(Default)]
pub struct Frame {
    batches: Vec<Batch>,
    poses: Vec<PartTransform>,
    pub(crate) profiles: Vec<[[f32; 4]; 4]>,
    attached: usize,
    culled: usize,
    // Bytes 44..64 of CrowdPass. Height, eye-relative actor anchor and radius.
    pub(crate) sight: [f32; 5],
    // Vertical span in metres at a depth of one metre.
    pub(crate) span: f32,
}

impl Frame {
    /// Number of live slots, including one extra per shaped part.
    pub fn posed_parts(&self) -> usize {
        self.poses.len() + self.attached
    }

    /// Figures put together from a library's pieces this frame, each in
    /// its own pose. Those that asked to be and were not (too small on
    /// screen, or no live slots left) are among [Counts::geometry] and
    /// [Counts::distant] as their plain silhouettes.
    pub fn assembled(&self) -> usize {
        self.batches.iter().map(|b| b.assembled.len()).sum()
    }

    pub(crate) fn pose_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.poses)
    }

    // The fragment mask can only change for a root projected inside
    // this horizontal segment. Ignore height and pad the capsule so
    // borderline candidates use the original shader calculation.
    fn may_fade(&self, unit: &DrawUnit) -> bool {
        // (A figure changing tier is drawn on some samples of a pixel
        // and not on others, which is the same programmable mask.)
        if unit.in_part() {
            return true;
        }
        let [_, x, _, z, radius] = self.sight;
        let [px, _, pz] = unit.position;
        if radius <= 0. || (x == px && z == pz) {
            return false;
        }
        let reach = radius + 0.0001 * (1. + x.abs() + z.abs());
        if px < x.min(0.) - reach || px > x.max(0.) + reach
            || pz < z.min(0.) - reach || pz > z.max(0.) + reach
        {
            return false;
        }
        let area = px * z - pz * x;
        area * area <= reach * reach * (x * x + z * z)
    }

    pub(crate) fn regular_fade(&self, model: usize) -> bool {
        let batch = &self.batches[model];
        batch
            .geometry
            .iter()
            .chain(&batch.refined)
            .any(|unit| self.may_fade(unit))
    }

    #[inline]
    pub(crate) fn component_fade(&self, source: usize, actor: u32) -> bool {
        self.may_fade(&self.batches[source].assembled[actor as usize])
    }

    pub(crate) fn components(&self) -> impl ExactSizeIterator<Item = &[Parts]> {
        self.batches.iter().map(|b| b.pieces.as_slice())
    }

    pub(crate) fn buffers(&self) -> impl ExactSizeIterator<Item = (usize, [&[u8]; 4])> {
        self.batches.iter().map(|batch| {
            (
                batch.posed_stride,
                [
                    bytemuck::cast_slice(&batch.refined),
                    bytemuck::cast_slice(&batch.geometry),
                    bytemuck::cast_slice(&batch.assembled),
                    bytemuck::cast_slice(&batch.distant),
                ],
            )
        })
    }

    /// Triangles submitted for the geometry pass, before any depth
    /// rejection. Supply the same model table as in Frame::begin.
    pub fn geometry_triangles(&self, models: &[Model]) -> usize {
        self.batches
            .iter()
            .zip(models)
            .map(|(b, m)| {
                b.geometry.len() * m.base_triangles()
                    + b.refined.len() * m.triangle_count()
                    + b.pieces
                        .iter()
                        .zip(&m.sections)
                        .map(|(draws, parts)| {
                            (draws[0].len() * parts[0].len() + draws[1].len() * parts[1].len()) / 3
                        })
                        .sum::<usize>()
            })
            .sum()
    }

    pub fn counts(&self) -> Counts {
        Counts {
            geometry: self
                .batches
                .iter()
                .map(|b| b.geometry.len() + b.refined.len() + b.assembled.len())
                .sum(),
            distant: self.batches.iter().map(|b| b.distant.len()).sum(),
            culled: self.culled,
        }
    }

    pub fn clear(&mut self) {
        for b in &mut self.batches {
            b.geometry.clear();
            b.refined.clear();
            b.posed_stride = 0;
            b.assembled.clear();
            for group in &mut b.pieces {
                group[0].clear();
                group[1].clear();
            }
            b.distant.clear();
        }
        self.poses.clear();
        self.attached = 0;
        self.profiles.clear();
        self.culled = 0;
        self.sight = [0.; 5];
    }

    pub fn begin<'a>(
        &'a mut self,
        models: &'a [Model],
        camera: Camera,
        viewport: [u32; 2],
    ) -> Result<Collector<'a>> {
        let [w, h] = viewport;
        ensure!(
            w > 0
                && h > 0
                && camera.pos.is_finite()
                && camera.yaw.is_finite()
                && camera.pitch.is_finite()
                && camera.fov_y > 0.
                && camera.fov_y < std::f32::consts::PI,
            "invalid crowd viewport"
        );
        self.clear();
        self.batches.resize_with(models.len(), Batch::default);
        for (batch, model) in self.batches.iter_mut().zip(models) {
            if batch.pieces.len() != model.sections.len() {
                batch
                    .pieces
                    .resize_with(model.sections.len(), Default::default);
            }
        }
        let basis = camera.basis();
        let y = (camera.fov_y * 0.5).tan();
        self.span = 2. * y;
        let x = y * w as f32 / h as f32;
        Ok(Collector {
            frame: self,
            live_parts: live_capacity(models)?,
            models,
            eye: camera.pos,
            right: basis.x_axis.into(),
            up: basis.y_axis.into(),
            forward: basis.z_axis.into(),
            tan: Vec2::new(x, y),
            margin: Vec2::new(1f32.hypot(x), 1f32.hypot(y)),
            detail: h as f32 / (2. * y * detail_px()),
        })
    }
}

/// Built once per view. Call push for each simulation instance.
pub struct Collector<'a> {
    frame: &'a mut Frame,
    live_parts: usize,
    models: &'a [Model],
    eye: DVec3,
    right: Vec3A,
    up: Vec3A,
    forward: Vec3A,
    tan: Vec2,
    margin: Vec2,
    detail: f32,
}

impl Collector<'_> {
    /// The actual rendering lens, including free cameras, cinematics or
    /// third-person booms which can be well away from the controlled body.
    pub fn eye(&self) -> DVec3 {
        self.eye
    }

    /// Conservative view test for a procedural group before expanding
    /// its members. Include movement and pose margins in the supplied
    /// radius. This query does not spend the pose budget or count a draw.
    #[inline]
    pub fn sphere_visible(&self, center: DVec3, radius: f32) -> bool {
        debug_assert!(radius.is_finite() && radius >= 0.);
        self.in_view((center - self.eye).as_vec3a(), radius)
            .is_some()
    }

    /// Does an instance at this depth qualify for individual geometry?
    /// Visibility and the remaining pose budget are checked on submission.
    /// Useful when reconstructing attachments or an expensive body plan.
    #[inline]
    pub fn needs_pose(&self, model: usize, at: DVec3, scale: f32) -> bool {
        let m = &self.models[model];
        let center = (at - self.eye).as_vec3a() + Vec3A::Y * (m.center_y * scale);
        self.detailed(m, self.forward.dot(center), scale)
    }

    #[inline]
    fn in_view(&self, center: Vec3A, radius: f32) -> Option<f32> {
        let z = self.forward.dot(center);
        let screen = Vec2::new(self.right.dot(center), self.up.dot(center)).abs();
        let limit = self.tan * z + self.margin * radius;
        (z >= -radius && !screen.cmpgt(limit).any()).then_some(z)
    }

    /// Apparent size of a vertical metre facing the camera at this depth.
    /// Points at or behind the eye have no finite projection.
    pub fn pixels_per_metre(&self, at: DVec3) -> f32 {
        let z = self.forward.dot((at - self.eye).as_vec3a());
        if z <= 0. {
            f32::INFINITY
        } else {
            self.detail * detail_px() / z
        }
    }

    /// Fade intervening close actors along the line of sight to keep one
    /// subject in view. All pieces submitted at its exact world anchor
    /// remain opaque. Aim `height_m` above that anchor, with the given
    /// radius in the horizontal plane. Leaves shadows and distant images intact.
    /// This optional setting lasts for one frame. Zero radius disables it.
    pub fn keep_in_view(&mut self, anchor: DVec3, height_m: f32, radius_m: f32) {
        let p = (anchor - self.eye).as_vec3();
        self.frame.sight =
            if p.is_finite() && height_m.is_finite() && radius_m.is_finite() && radius_m > 0. {
                [height_m, p.x, p.y, p.z, radius_m]
            } else {
                [0.; 5]
            };
    }

    #[inline]
    pub fn push(&mut self, model: usize, unit: Instance) {
        self.push_on_slope(model, unit, Vec2::ZERO)
    }

    /// Project the silhouette onto the local ground tangent. The contact
    /// check in the shader still uses the actual world depth.
    #[inline]
    pub fn push_on_slope(&mut self, model: usize, unit: Instance, gradient: Vec2) {
        self.push_with_palette(model, unit, gradient, 0)
    }

    /// Like push_on_slope with a material variant from Model::add_palette.
    /// A palette must belong to the selected model.
    #[inline]
    pub fn push_with_palette(
        &mut self,
        model: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
    ) {
        self.submit(
            model,
            unit,
            gradient,
            palette,
            None::<fn(&mut [PartTransform])>,
        );
    }

    /// Uniformly scale a model about its ground anchor. Culling,
    /// projected detail, surface lighting, and shadows follow its size.
    pub fn push_scaled(
        &mut self,
        model: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
        scale: f32,
    ) {
        if let Some((draw, depth, radius)) =
            self.project(model, unit, gradient, palette, false, scale)
        {
            self.queue(model, draw, depth, radius, None::<fn(&mut [PartTransform])>);
        }
    }

    /// Pose one character after culling and detail selection. The callback
    /// receives one entry per part in bake order. Leave a piece at its
    /// default value to hide it. Supply the nearest matching cycle in
    /// `unit.phase` for distant views, ground shadows and overflow.
    ///
    /// Returns true if the callback ran. See [Model::reserve_poses].
    #[inline]
    pub fn push_posed(
        &mut self,
        model: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
        pose: impl FnOnce(&mut [PartTransform]),
    ) -> bool {
        self.submit(model, unit, gradient, palette, Some(pose))
    }

    #[inline]
    fn submit(
        &mut self,
        model: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
        pose: Option<impl FnOnce(&mut [PartTransform])>,
    ) -> bool {
        let Some((draw, depth, radius)) =
            self.project(model, unit, gradient, palette, pose.is_some(), 1.)
        else {
            return false;
        };
        self.queue(model, draw, depth, radius, pose)
    }

    #[inline]
    fn project(
        &mut self,
        model: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
        posed: bool,
        scale: f32,
    ) -> Option<(DrawUnit, f32, f32)> {
        assert!(scale.is_finite() && scale > 0., "invalid model scale");
        let m = &self.models[model];
        assert!(m.sections.is_empty(), "a library is not a standalone model");
        assert!(
            palette == 0 || palette <= m.palettes(),
            "unknown crowd palette"
        );
        let delta = (unit.at - self.eye).as_vec3a();
        let center = delta + Vec3A::Y * (m.center_y * scale);
        let radius = (m.fine.as_ref().map_or(m.radius, |l| l.radius)
            + if posed { m.pose_margin } else { 0. })
            * scale;
        let Some(z) = self.in_view(center, radius) else {
            self.frame.culled += 1;
            return None;
        };
        let phase = if unit.phase.is_sign_negative() {
            unit.phase.rem_euclid(1.).abs()
        } else {
            unit.phase
        };
        let [src, dst] = unit.uniform;
        let draw = DrawUnit {
            position: delta.into(),
            motion: phase.to_bits(),
            direction: pack_pair(unit.facing),
            scale,
            style: u32::from(src)
                | u32::from(dst) << 8
                | (u32::from(unit.selected) << 16)
                | (u32::from(palette) << 17),
            // Reserve the low bit of slope X to select the current-pose
            // ground shadow. Both slopes retain sub-millimetre precision.
            gradient: pack_pair(gradient) & !1,
        };
        Some((draw, z, radius))
    }

    #[inline]
    fn detailed(&self, m: &Model, z: f32, scale: f32) -> bool {
        z < (m.height.max(m.width) * self.detail + m.radius) * scale
    }

    /// How much of a figure its mesh draws, in sixteenths; its distant
    /// view draws the rest. Sixteen nearer than the band about the
    /// size at which the two change over, nothing beyond it.
    ///
    /// The two are different pictures of one figure (a posed mesh and
    /// a small view of its silhouette at a baked moment of its walk),
    /// and exchanged at a line each exchange is seen, at any size: a
    /// figure near the line also went back and forth as the camera
    /// turned, since its depth along the view changes though its
    /// distance does not. Across the band each is drawn on the samples
    /// the other leaves, so one gives way to the other by degrees.
    #[inline]
    fn mesh_share(&self, m: &Model, z: f32, scale: f32) -> u32 {
        let change = (m.height.max(m.width) * self.detail + m.radius) * scale;
        let size = change / z.max(1e-3);
        if tier_band_off() {
            return if size > 1. { 16 } else { 0 };
        }
        let t = (size - TIER_BAND[0]) / (TIER_BAND[1] - TIER_BAND[0]);
        (t.clamp(0., 1.) * 16.).round() as u32
    }

    #[inline]
    fn queue(
        &mut self,
        model: usize,
        mut draw: DrawUnit,
        z: f32,
        radius: f32,
        pose: Option<impl FnOnce(&mut [PartTransform])>,
    ) -> bool {
        let m = &self.models[model];
        let phase = f32::from_bits(draw.motion);
        let share = self.mesh_share(m, z, draw.scale);
        let batch = &mut self.frame.batches[model];
        if share < 16 {
            batch.distant.push(draw.shared(share, share > 0));
        }
        draw = draw.shared(share, false);
        let instances = if share > 0 {
            if let Some(write) = pose {
                let start = self.frame.poses.len();
                let end = start + m.part_count();
                if end + self.frame.attached <= self.live_parts {
                    batch.posed_stride = m.part_count();
                    self.frame.poses.resize(end, PartTransform::default());
                    write(&mut self.frame.poses[start..end]);
                    let sample = (phase * 128.).round() as u32 & 127;
                    draw.motion = LIVE | (sample << 24) | start as u32;
                }
            }
            if m.fine
                .as_ref()
                .is_some_and(|l| !fine_off() && z - radius < l.error_m * detail_px() * self.detail * draw.scale * fine_reach())
            {
                draw.gradient |= 1;
                &mut batch.refined
            } else {
                &mut batch.geometry
            }
        } else {
            return false;
        };
        let live = draw.motion & LIVE != 0;
        instances.push(draw);
        live
    }
}

#[inline]
fn pack_pair(v: Vec2) -> u32 {
    let packed = (v.clamp(Vec2::splat(-1.), Vec2::ONE) * 32767.)
        .round()
        .as_ivec2();
    (packed.x as u32 & 0xffff) | ((packed.y as u32) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occlusion_bounds_cover_midstep_and_cycle_wrap() -> Result<()> {
        // A long part on a displaced joint swings further forward
        // between the endpoints than it does at either baked sample.
        let part = Part {
            dims: [8, 1, 1],
            cells: &[2; 8],
            voxel_size_m: 0.125,
        };
        let mut poses = [Pose {
            translation: Vec3::X,
            rotation: Quat::from_rotation_y(1.4),
        }; SAMPLES];
        poses[0].rotation = Quat::from_rotation_y(-1.4);
        let mut model = Model::bake_parts_with_phases(&[part], &poses, 1)?;
        let outer = Vec3::new(2., 0., 0.125) - Vec3::Y * model.center_y;
        assert!(outer.length() > model.radius());
        assert!(model.cull_radius() >= outer.length());
        model.reserve_poses(1, 2.)?;
        assert!(model.cull_radius() >= model.radius() + 2.);
        Ok(())
    }

    #[test]
    fn pose_budget_only_spent_on_visible_geometry() -> Result<()> {
        assert_eq!(std::mem::size_of::<DrawUnit>(), 32);
        assert_eq!(std::mem::size_of::<PartTransform>(), 48);
        let p = Pose {
            translation: Vec3::new(0., 0.3, 0.1),
            rotation: Quat::IDENTITY,
        };
        let mut model = Model::bake(&[([1; 3], &[2])], &[p; SAMPLES])?;
        assert!(model.reserve_poses(usize::MAX, 0.).is_err());
        assert!(model.reserve_poses(2, f32::NAN).is_err());
        model.reserve_poses(2, 0.35)?;
        let models = [model];
        let mut frame = Frame::default();
        let camera = Camera {
            pos: DVec3::new(-1e6, 0.3, 1e6),
            yaw: 0.,
            pitch: 0.,
            fov_y: 1.,
        };
        let make = |d| Instance {
            at: camera.pos + DVec3::X * d - DVec3::Y * 0.3,
            facing: Vec2::X,
            phase: 0.625,
            uniform: [0; 2],
            selected: false,
        };
        for _ in 0..2 {
            let mut out = frame.begin(&models, camera, [1920, 1080])?;
            assert_eq!(out.eye(), camera.pos);
            assert!(out.sphere_visible(camera.pos, 1.));
            assert!(!out.sphere_visible(make(-2.).at, 1.));
            assert!(out.sphere_visible(make(6.).at, 0.));
            let edge = make(16.).at + DVec3::Y * 10.;
            assert!(!out.sphere_visible(edge, 0.));
            assert!(out.sphere_visible(edge, 2.));
            assert!(out.needs_pose(0, make(1.).at, 1.));
            assert!(!out.needs_pose(0, make(101.).at, 1.));
            let size = out.pixels_per_metre(make(1.).at);
            assert!(size > 980. && size < 990.);
            assert_eq!(out.pixels_per_metre(make(2.).at), size * 0.5);
            assert!(out.pixels_per_metre(make(-1.).at).is_infinite());
            for d in [-1., 101.] {
                assert!(!out.push_posed(0, make(d), Vec2::ZERO, 0, |_| panic!()));
            }
            for d in [1., 1.25] {
                assert!(out.push_posed(0, make(d), Vec2::ZERO, 0, |pieces| {
                    assert_eq!(pieces.len(), 1);
                    assert_eq!(pieces[0].columns, [[0.; 4]; 3]);
                    pieces[0] = PartTransform::scaled(p, Vec3::new(2., 3., d as f32));
                }));
            }
            assert!(!out.push_posed(0, make(0.93), Vec2::ZERO, 0, |_| panic!()));
            out.push(0, make(1.));
            assert_eq!(frame.posed_parts(), 2);
            assert_eq!(frame.geometry_triangles(&models), 4 * 12);
            assert_eq!(frame.poses[1].columns[2], [0., 0., 1.25, 0.1]);
            let visible = &frame.batches[0].geometry;
            assert_eq!(
                frame.counts(),
                Counts {
                    geometry: 4,
                    distant: 1,
                    culled: 1
                }
            );
            assert_eq!(visible[0].motion, LIVE | (80 << 24));
            assert_eq!(visible[1].motion, visible[0].motion | 1);
            assert_eq!(visible[2].motion, 0.625f32.to_bits());
            assert_eq!(visible[2].motion, visible[3].motion);
        }
        Ok(())
    }

    #[test]
    fn a_figure_changes_tier_by_degrees() -> Result<()> {
        let p = Pose {
            translation: Vec3::new(0., 0.3, 0.1),
            rotation: Quat::IDENTITY,
        };
        let models = [Model::bake(&[([1; 3], &[2])], &[p; SAMPLES])?];
        let mut frame = Frame::default();
        let camera = Camera {
            pos: DVec3::new(-1e6, 0.3, 1e6),
            yaw: 0.,
            pitch: 0.,
            fov_y: 1.,
        };
        // Drawing back from it: all mesh, then both with the mesh's
        // share falling a sixteenth at a time, then all distant view.
        let mut last = 16;
        let mut band = [f64::NAN; 2];
        let mut d = 0.5;
        while d < 60. {
            let mut out = frame.begin(&models, camera, [1920, 1080])?;
            out.push(
                0,
                Instance {
                    at: camera.pos + DVec3::X * d - DVec3::Y * 0.3,
                    facing: Vec2::X,
                    phase: 0.625,
                    uniform: [0; 2],
                    selected: false,
                },
            );
            let batch = &frame.batches[0];
            let share = match (batch.geometry.as_slice(), batch.distant.as_slice()) {
                ([mesh], []) => {
                    assert!(!mesh.in_part() && mesh.gradient & TIER_NO_SHADOW == 0);
                    assert!(!frame.regular_fade(0));
                    16
                }
                ([], [view]) => {
                    assert!(!view.in_part() && view.gradient & TIER_NO_SHADOW == 0);
                    0
                }
                ([mesh], [view]) => {
                    // Each on the samples the other leaves, and one shadow.
                    assert_eq!(mesh.gradient & TIER_SHARE, view.gradient & TIER_SHARE);
                    assert!(mesh.in_part() && frame.regular_fade(0));
                    assert_eq!(mesh.gradient & TIER_NO_SHADOW, 0);
                    assert_eq!(view.gradient & TIER_NO_SHADOW, TIER_NO_SHADOW);
                    (mesh.gradient & TIER_SHARE) >> 16
                }
                other => panic!("{:?}", (other.0.len(), other.1.len())),
            };
            assert!(share == last || share + 1 == last, "{last} to {share} at {d}");
            if share < 16 && last == 16 {
                band[0] = d;
            }
            if share == 0 && last > 0 {
                band[1] = d;
            }
            last = share;
            d *= 1.002;
        }
        assert_eq!(last, 0);
        // (Sizes of five quarters of the change down to the change, less
        // the half sixteenth at either end that rounds to all or none.)
        let ratio = band[1] / band[0];
        assert!(ratio > 1.2 && ratio < 1.29, "{band:?}");
        Ok(())
    }

    #[test]
    fn sight_bound_keeps_overlapping_roots_and_releases_the_subject() {
        let mut f = Frame::default();
        f.sight = [1.27, 3., -1.62, 4., 0.5];
        let root = |x, z| DrawUnit {
            position: [x, -1.66, z],
            ..DrawUnit::zeroed()
        };
        assert!(!f.may_fade(&root(3., 4.)));
        assert!(!f.may_fade(&root(9., 12.)));
        assert!(!f.may_fade(&root(1., 3.)));
        for t in 0..101 {
            let t = t as f32 * 0.01;
            for side in [-0.5, 0.5] {
                assert!(f.may_fade(&root(3.*t + 0.8*side, 4.*t - 0.6*side)));
            }
        }
        f.sight[4] = 0.;
        assert!(!f.may_fade(&root(1.5, 2.)));
    }

    #[test]
    fn sight_is_camera_relative_and_only_applies_to_one_frame() -> Result<()> {
        let mut frame = Frame::default();
        let camera = Camera {
            pos: DVec3::new(2e6, 40., -3e6),
            yaw: 0.,
            pitch: 0.,
            fov_y: 1.,
        };
        let at = camera.pos + DVec3::new(0.0625, -0.125, 3.3125);
        frame
            .begin(&[], camera, [1600, 900])?
            .keep_in_view(at, 1.2, 0.75);
        assert_eq!(frame.sight, [1.2, 0.0625, -0.125, 3.3125, 0.75]);
        frame.begin(&[], camera, [1600, 900])?;
        assert_eq!(frame.sight, [0.; 5]);
        frame
            .begin(&[], camera, [1600, 900])?
            .keep_in_view(at, f32::NAN, 0.75);
        assert_eq!(frame.sight, [0.; 5]);
        Ok(())
    }

    #[test]
    fn rounding_and_paint_preserve_occupancy_and_variant_indices() -> Result<()> {
        let part = Part {
            dims: [5, 4, 3],
            cells: &[8; 60],
            voxel_size_m: 1. / 48.,
        };
        let poses = [Pose {
            rotation: Quat::IDENTITY,
            translation: Vec3::ZERO,
        }; SAMPLES];
        let make = |strength: &[f32]| Model::bake_sculpted(&[part], &poses, 1, strength);
        for bad in [&[][..], &[0., 0.], &[-0.2], &[f32::NAN], &[1.5]] {
            assert!(make(bad).is_err());
        }
        let flat = Model::bake_parts_with_phases(&[part], &poses, 1)?;
        assert_eq!(flat.buffers(), make(&[0.])?.buffers());
        let mut soft = make(&[0.75])?;
        assert_eq!(flat.indices, soft.indices);
        assert_eq!(flat.half_size(), soft.half_size());
        for (a, b) in flat.vertices.iter().zip(&soft.vertices) {
            assert_eq!(a.position, b.position);
            assert_eq!(a.face, b.face & 0xff_ffff);
            assert_ne!(b.face >> 24, 0);
        }
        let paint = Paint {
            albedo: Vec3::new(0.4, 0.18, 0.04),
            roughness: 0.8,
            f0: 0.032,
            wrap: 0.25,
        };
        assert!(soft.set_paint(0, paint).is_err());
        assert!(soft
            .set_paint(
                8,
                Paint {
                    f0: f32::NAN,
                    ..paint
                }
            )
            .is_err());
        assert!(soft
            .set_paint(
                8,
                Paint {
                    albedo: -Vec3::Y,
                    ..paint
                }
            )
            .is_err());
        let size = soft.bytes();
        assert_eq!(soft.add_palette(&[[8, 199]])?, 1);
        soft.set_paint(199, paint)?;
        assert_eq!(soft.add_palette(&[[8, 177]])?, 2);
        soft.set_paint(177, paint)?;
        assert_eq!(soft.bytes(), size + 4096 + 512);
        let mut first = make(&[0.75])?;
        first.set_paint(199, paint)?;
        first.set_paint(177, paint)?;
        first.add_palette(&[[8, 199]])?;
        first.add_palette(&[[8, 177]])?;
        assert_eq!(soft.atlas, first.atlas);
        let old = soft.atlas.clone();
        for (stain, fraction) in [
            (Vec3::splat(-1.), 0.),
            (Vec3::splat(f32::NAN), 0.5),
            (Vec3::ONE, f32::INFINITY),
            (Vec3::ZERO, 1.01),
        ] {
            assert!(soft
                .set_weathered_paint(199, paint, stain, fraction)
                .is_err());
        }
        assert_eq!(soft.atlas, old);
        let at = atlas::words(soft.phases) + 199 * 4;
        soft.set_weathered_paint(199, paint, Vec3::new(0.25, 0., 1.), 0.5)?;
        assert_eq!(soft.palettes(), 2);
        assert_eq!(soft.atlas[at + 3] >> 30, 1);
        assert_eq!(soft.atlas[at + 1] >> 16, 32768);
        assert_eq!(soft.atlas[at + 2], 512 | 1023 << 20);
        assert_eq!(old[at + 3] ^ soft.atlas[at + 3], 3 << 30);
        soft.set_paint(199, paint)?;
        assert_eq!(soft.atlas, old);
        assert_eq!(
            resident_bytes(std::slice::from_ref(&flat), 123),
            flat.bytes() as u64
        );
        let base = (soft.bytes() + first.bytes()) as u64;
        let pair = [soft, first];
        assert_eq!(resident_bytes(&pair, 123), base + 123 * 32);
        assert_eq!(resident_bytes(&pair, u64::MAX), u64::MAX);
        Ok(())
    }

    #[test]
    fn mixed_grids_share_metric_joints_and_distant_views() -> Result<()> {
        let cell = crate::VOXEL_SIZE_M as f32;
        let poses = [
            Pose {
                rotation: Quat::IDENTITY,
                translation: Vec3::ZERO,
            },
            Pose {
                rotation: Quat::IDENTITY,
                translation: Vec3::Y * cell,
            },
        ]
        .repeat(SAMPLES);
        let coarse = Part {
            dims: [1; 3],
            cells: &[3],
            voxel_size_m: cell,
        };
        let fine = Part {
            dims: [4; 3],
            cells: &[5; 64],
            voxel_size_m: cell * 0.25,
        };
        let mixed = Model::bake_parts(&[coarse, fine], &poses)?;
        let solid = Model::bake(&[([1; 3], &[3]), ([1; 3], &[5])], &poses)?;
        assert_eq!(mixed.half_size(), solid.half_size());
        assert_eq!(mixed.center_y(), cell);
        assert_eq!(mixed.part_count(), 2);
        // A uniformly painted cube merges to six faces at either pitch.
        assert_eq!(mixed.triangle_count(), 24);
        for (a, b) in mixed.buffers().into_iter().zip(solid.buffers()) {
            assert!(a == b, "different GPU data for physically identical parts");
        }
        for size in [0., -cell, f32::NAN, f32::INFINITY] {
            assert!(Model::bake_parts(
                &[
                    coarse,
                    Part {
                        voxel_size_m: size,
                        ..fine
                    }
                ],
                &poses
            )
            .is_err());
        }
        Ok(())
    }
}
