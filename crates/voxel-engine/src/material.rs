//! Data-driven material registry.
//!
//! Content registers materials with the engine and refers to them by id
//! (one byte per voxel). The engine uploads the table to the GPU; nothing
//! about a material is hardcoded in shaders.

use bytemuck::{Pod, Zeroable};

/// Thin scattering medium (leaves, grass): lit by wrap/transmission
/// rather than hard face shading.
pub const MAT_FOLIAGE: u32 = 1 << 0;
/// Shade as crisp cubes (face normals) instead of following the smooth
/// surface normal: bark, built blocks.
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
    /// Transparent materials: extinction per metre, per colour.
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
    pub transparent: bool,
    /// See [`MAT_SWAY`].
    pub sways: bool,
    pub absorb: [f32; 3],
    pub f0: f32,
}

impl Material {
    pub const fn solid(albedo: [f32; 3], variation: f32, macro_variation: f32) -> Self {
        Self {
            albedo,
            variation,
            macro_variation,
            roughness: 0.9,
            emission: 0.0,
            foliage: false,
            hard_faces: false,
            transparent: false,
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
            transparent: false,
            sways: false,
            absorb: [0.0; 3],
            f0: 0.04,
        }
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
            transparent: true,
            sways: false,
            absorb,
            f0,
        }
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
            transparent: false,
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
        let i = id as usize;
        assert!(i != 0, "material id 0 is reserved");
        if self.mats.len() <= i {
            self.mats.resize(i + 1, GpuMaterial::zeroed());
            self.names.resize(i + 1, String::new());
        }
        self.mats[i] = GpuMaterial {
            albedo: m.albedo,
            variation: m.variation,
            macro_variation: m.macro_variation,
            roughness: m.roughness,
            emission: m.emission,
            flags: if m.foliage { MAT_FOLIAGE } else { 0 }
                | if m.hard_faces { MAT_HARD_FACES } else { 0 }
                | if m.transparent { MAT_TRANSPARENT } else { 0 }
                | if m.sways { MAT_SWAY } else { 0 },
            absorb: m.absorb,
            f0: m.f0,
        };
        self.names[i] = name.into();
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

    /// Table bytes for upload (std430 array of `MaterialDef`).
    pub fn gpu_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.mats)
    }
}
