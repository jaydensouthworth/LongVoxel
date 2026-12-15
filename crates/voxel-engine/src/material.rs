//! Data-driven material registry.
//!
//! Content registers materials with the engine and refers to them by id
//! (one byte per voxel). The engine uploads the table to the GPU; nothing
//! about a material is hardcoded in shaders.

use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};

/// Thin scattering medium (leaves, grass): lit by wrap/transmission
/// rather than hard face shading.
pub const MAT_FOLIAGE: u32 = 1 << 0;
/// Shade as crisp cubes (face normals) instead of following the smooth
/// surface normal: bark, built blocks. On transparent material this
/// marks a solid pane. Keep the enclosed surface's light through a side.
pub const MAT_HARD_FACES: u32 = 1 << 1;
/// Light passes through (water, ice, glass): rays go on to what lies
/// behind, which is seen through as much of the material as they crossed -
/// dimmed by `absorb`, tinted by `albedo` (the colour of light the body
/// of it scatters back) - under a reflection off its surface.
pub const MAT_TRANSPARENT: u32 = 1 << 2;
/// Moves in the wind (grass blades, flower heads): where such voxels stand
/// on one another, all but the lowest lean with the gusts (see `Wind` in
/// effects.rs). Only at full detail, and only near the camera.
/// Such voxels are slight things, and are taken for that in one more way:
/// they cast no shadow of the sun (svo.glsl, `traceOcc`). What they stand
/// on is lit as it is from afar, where they are not drawn at all. (A
/// scene that wants something to sway *and* to shade - a tree's foliage -
/// needs a flag of its own for one of the two.)
pub const MAT_SWAY: u32 = 1 << 3;
/// A hard edge across the plane and a continuous lighting normal along it.
pub const MAT_PLANAR: u32 = 1 << 4;
/// Gather short-range diffuse reflection and shade an opaque dielectric surface.
pub const MAT_FINISH: u32 = 1 << 5;
/// Bits 6..9 select a continuous relief pattern on finished surfaces.
/// Like roughness, changing these does not change the world tree.
pub const MAT_RELIEF: u32 = 15 << 6;
/// Intersect the oblique courses supplied by a WallGrid.
pub const MAT_CONTOUR: u32 = 1 << 10;

/// Local profile of a material. The scale lives in metres
/// independently of the density of the geometry that carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Pattern {
    Mineral = 1,
    RunningBond = 2,
    Boards = 3,
    Grain = 4,
    Overlap = 5,
    Weave = 6,
    /// A fine diamond network on a transparent, solid pane.
    Lattice = 7,
    /// Worn flat stones with split ends, laid across horizontal surfaces.
    Setts = 8,
    /// Exposed grains in a bed of compacted earth, gravel or concrete.
    Aggregate = 9,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Relief {
    pub pattern: Pattern,
    pub size_m: [f32; 2],
    pub strength: f32,
}

/// Upper byte of the GPU flags stores the strength of a clear
/// surface's moving ripples. Keep the 48-byte material table stride.
const WAVE_SHIFT: u32 = 24;

/// GPU layout (std430 `MaterialDef`, 48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct GpuMaterial {
    /// Linear RGB albedo.
    pub albedo: [f32; 3],
    /// Per-voxel brightness jitter, as a fraction of albedo.
    pub variation: f32,
    /// Meter-scale tint drift, as a fraction of albedo.
    pub macro_variation: f32,
    pub roughness: f32,
    pub emission: f32,
    pub flags: u32,
    /// Extinction per metre on transparent materials. On an opaque relief,
    /// the same words hold the two frequencies (per voxel) and strength.
    pub absorb: [f32; 3],
    /// Reflectance of the surface seen head on.
    pub f0: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub albedo: [f32; 3],
    pub variation: f32,
    pub macro_variation: f32,
    pub roughness: f32,
    pub emission: f32,
    pub foliage: bool,
    pub hard_faces: bool,
    /// Use a block's horizontal surface normal on its vertical faces.
    pub planar: bool,
    /// Recover the faces of [`crate::source::WallGrid`] courses at close range.
    pub contour: bool,
    /// Enable the near-field light transport and dielectric highlight.
    pub finish: bool,
    pub relief: Option<Relief>,
    pub transparent: bool,
    /// Motion of a wind-driven water surface in [0, 1]. Zero keeps
    /// the still reflection and is the default for every material.
    pub waves: f32,
    /// See [`MAT_SWAY`].
    pub sways: bool,
    pub absorb: [f32; 3],
    pub f0: f32,
}

impl Material {
    pub fn validate_relief(&self) -> Result<()> {
        ensure!(!self.contour || (self.finish && self.planar && self.hard_faces && !self.transparent && !self.foliage),
            "needs an opaque finished planar surface for a contour");
        if let Some(r) = self.relief {
            if r.pattern == Pattern::Lattice {
                ensure!(self.transparent && self.hard_faces, "needs solid glazing to carry a lattice");
            } else {
                ensure!(self.finish, "needs a finish to carry relief");
            }
            ensure!(r.size_m.into_iter().all(|s| (0.001..=16.).contains(&s))
                && (0.0..=1.).contains(&r.strength),
                "needs relief dimensions in 0.001..16 metres and strength in 0..1");
        }
        Ok(())
    }

    pub const fn solid(albedo: [f32; 3], variation: f32, macro_variation: f32) -> Self {
        Self {
            albedo,
            variation,
            macro_variation,
            roughness: 0.9,
            emission: 0.0,
            foliage: false,
            hard_faces: false,
            planar: false,
            contour: false,
            finish: false,
            relief: None,
            transparent: false,
            waves: 0.0,
            sways: false,
            absorb: [0.0; 3],
            f0: 0.04,
        }
    }

    pub const fn foliage(albedo: [f32; 3], variation: f32, macro_variation: f32) -> Self {
        Self {
            albedo,
            variation,
            macro_variation,
            roughness: 0.8,
            emission: 0.0,
            foliage: true,
            hard_faces: false,
            planar: false,
            contour: false,
            finish: false,
            relief: None,
            transparent: false,
            waves: 0.0,
            sways: false,
            absorb: [0.0; 3],
            f0: 0.04,
        }
    }

    /// An opaque surface with perceptual roughness and a normal-incidence
    /// reflectance. Both values are in 0..=1. Also enables a short-range
    /// diffuse bounce from other surfaces on this receiver.
    pub const fn finished(mut self, roughness: f32, f0: f32) -> Self {
        self.finish = true;
        self.roughness = roughness;
        self.f0 = f0;
        self
    }

    /// The same material, moving in the wind (see [`MAT_SWAY`]).
    pub const fn swaying(mut self) -> Self {
        self.sways = true;
        self
    }

    /// A clear medium: `scatter` is the colour a deep body of it shows
    /// under white light, `absorb` what a metre of it takes from light
    /// passing through (1/m, per colour).
    pub const fn clear(scatter: [f32; 3], absorb: [f32; 3], f0: f32) -> Self {
        Self {
            albedo: scatter,
            variation: 0.0,
            macro_variation: 0.0,
            roughness: 0.02,
            emission: 0.0,
            foliage: false,
            hard_faces: false,
            planar: false,
            contour: false,
            finish: false,
            relief: None,
            transparent: true,
            waves: 0.0,
            sways: false,
            absorb,
            f0,
        }
    }

    /// A solid cut on a plane, e.g. a wall at an angle to the voxel
    /// grid. Supply the outward normal in sample_block. The vertical
    /// sides share its light while the top and underside stay sharp.
    /// With a finish, inclined cuts (e.g. a roof) can also share light
    /// on the upward steps that face out along the supplied normal.
    pub const fn planar(albedo: [f32; 3], variation: f32, macro_variation: f32) -> Self {
        Self { planar: true, ..Self::hard(albedo, variation, macro_variation) }
    }

    /// A solid shaded as crisp cubes.
    pub const fn hard(albedo: [f32; 3], variation: f32, macro_variation: f32) -> Self {
        Self {
            albedo,
            variation,
            macro_variation,
            roughness: 0.9,
            emission: 0.0,
            foliage: false,
            hard_faces: true,
            planar: false,
            contour: false,
            finish: false,
            relief: None,
            transparent: false,
            waves: 0.0,
            sways: false,
            absorb: [0.0; 3],
            f0: 0.04,
        }
    }
}

/// Up to 256 materials; id 0 is reserved for "no material".
#[derive(Clone)]
pub struct MaterialRegistry {
    mats: Vec<GpuMaterial>,
    names: Vec<String>,
}

impl Default for MaterialRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl MaterialRegistry {
    pub fn new() -> Self {
        Self {
            mats: vec![GpuMaterial::zeroed()],
            names: vec!["air".into()],
        }
    }

    /// Register under an explicit id (content keeps stable id constants).
    pub fn set(&mut self, id: u8, name: &str, m: Material) {
        self.try_set(id, name, m).expect("valid material registration");
    }

    /// Register a named material from a content file, preserving the previous
    /// registry on a conflicting name or reserved ID.
    pub fn try_set(&mut self, id: u8, name: &str, m: Material) -> Result<()> {
        ensure!(id != 0, "material id 0 is reserved");
        ensure!(!name.is_empty(), "empty material name");
        if m.finish {
            ensure!(!m.transparent && !m.foliage, "material {name:?} needs an opaque surface for a finish");
            ensure!(
                (0.0..=1.0).contains(&m.f0) && (0.0..=1.0).contains(&m.roughness),
                "material {name:?} reflectance and roughness must be in 0..1"
            );
        }
        m.validate_relief().map_err(|e| anyhow::anyhow!("material {name:?} {e}"))?;
        ensure!(m.emission.is_finite() && m.emission >= 0., "material {name:?} emission must be finite and nonnegative");
        ensure!((0.0..=1.0).contains(&m.waves) && (m.transparent || m.waves == 0.0),
            "material {name:?} waves require a clear surface and a strength in 0..1");
        if let Some(other) = self.id(name) {
            ensure!(other == id, "material name {name:?} already belongs to id {other}");
        }
        let i = id as usize;
        if self.mats.len() <= i {
            self.mats.resize(i + 1, GpuMaterial::zeroed());
            self.names.resize(i + 1, String::new());
        }
        // Opaque profiles use the extinction slots. Glass needs those
        // for transmission, but has no opaque grain or diffuse lobe.
        let pane = m.relief.filter(|r| r.pattern == Pattern::Lattice);
        self.mats[i] = GpuMaterial {
            albedo: m.albedo,
            variation: pane.map_or(m.variation, |r| crate::VOXEL_SIZE_M / r.size_m[0]),
            macro_variation: pane.map_or(m.macro_variation, |r| crate::VOXEL_SIZE_M / r.size_m[1]),
            roughness: pane.map_or(m.roughness, |r| r.strength),
            emission: m.emission,
            flags: if m.foliage { MAT_FOLIAGE } else { 0 }
                | if m.hard_faces { MAT_HARD_FACES } else { 0 }
                | if m.planar { MAT_PLANAR } else { 0 }
                | if m.contour { MAT_CONTOUR } else { 0 }
                | if m.finish { MAT_FINISH } else { 0 }
                | m.relief.map_or(0, |r| (r.pattern as u32) << 6)
                | if m.transparent { MAT_TRANSPARENT } else { 0 }
                | if m.sways { MAT_SWAY } else { 0 }
                | (((m.waves * 255.0).round() as u32) << WAVE_SHIFT),
            absorb: m.relief.filter(|_| !m.transparent).map_or(m.absorb, |r| {
                [crate::VOXEL_SIZE_M / r.size_m[0], crate::VOXEL_SIZE_M / r.size_m[1], r.strength]
            }),
            f0: m.f0,
        };
        self.names[i] = name.into();
        Ok(())
    }

    /// The registered byte of a material, including reserved air at zero.
    pub fn id(&self, name: &str) -> Option<u8> {
        if name.is_empty() {
            return None;
        }
        self.names.iter().position(|registered| registered == name).map(|id| id as u8)
    }

    /// Register under the next free id.
    pub fn add(&mut self, name: &str, m: Material) -> u8 {
        let id = self.mats.len();
        assert!(id < 256, "material registry full");
        self.set(id as u8, name, m);
        id as u8
    }

    pub fn len(&self) -> usize {
        self.mats.len()
    }

    pub fn is_empty(&self) -> bool {
        self.mats.len() <= 1
    }

    pub fn name(&self, id: u8) -> &str {
        self.names.get(id as usize).map(|s| s.as_str()).unwrap_or("")
    }

    pub fn albedo_u8(&self, id: u8) -> [u8; 3] {
        let a = self.mats.get(id as usize).map(|m| m.albedo).unwrap_or([0.0; 3]);
        [
            (a[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (a[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            (a[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        ]
    }

    pub fn albedo(&self, id: u8) -> [f32; 3] {
        self.mats.get(id as usize).map(|m| m.albedo).unwrap_or([0.0; 3])
    }

    pub fn is_foliage(&self, id: u8) -> bool {
        self.mats
            .get(id as usize)
            .is_some_and(|m| m.flags & MAT_FOLIAGE != 0)
    }

    pub fn is_transparent(&self, id: u8) -> bool {
        self.mats
            .get(id as usize)
            .is_some_and(|m| m.flags & MAT_TRANSPARENT != 0)
    }

    pub fn sways(&self, id: u8) -> bool {
        self.mats
            .get(id as usize)
            .is_some_and(|m| m.flags & MAT_SWAY != 0)
    }

    pub fn has_finishes(&self) -> bool {
        self.mats.iter().any(|material| material.flags & MAT_FINISH != 0)
    }

    pub fn has_emission(&self) -> bool {
        self.mats.iter().any(|material| material.emission > 0.)
    }

    /// Table bytes for upload (std430 array of `MaterialDef`).
    pub fn gpu_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.mats)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_names_are_unique_and_failed_registration_preserves_the_table() {
        let m = Material::solid([0.4; 3], 0.1, 0.);
        let mut table = MaterialRegistry::new();
        table.try_set(9, "brick", m).unwrap();
        table.try_set(2, "rock", m).unwrap();
        assert_eq!(table.id("air"), Some(0));
        assert_eq!(table.id("brick"), Some(9));
        assert_eq!(table.id(""), None);
        for (id, name) in [(2, "brick"), (250, "air"), (0, "invalid"), (14, "")] {
            assert!(table.try_set(id, name, m).is_err());
        }
        assert_eq!(table.len(), 10);
        assert_eq!(table.name(2), "rock");
        table.try_set(9, "tile", m).unwrap();
        table.try_set(9, "tile", m).unwrap();
        assert_eq!(table.id("brick"), None);
        assert_eq!(table.id("tile"), Some(9));
    }
}
