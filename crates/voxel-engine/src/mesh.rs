//! Opaque triangle geometry and its camera-relative skinning palette.
//! Static geometry uses one matrix and a single weight of one.
use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Affine3A, Vec3, Vec4};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    /// Linear RGB after combining vertex colour with the material tint.
    pub albedo: [f32; 3],
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

impl Vertex {
    /// CPU counterpart of the vertex shader for precise selection.
    pub fn skinned(&self, palette: &[Joint]) -> Vec3 {
        let p = Vec3::from(self.position).extend(1.);
        let mut result = Vec3::ZERO;
        for (&index, &weight) in self.joints.iter().zip(&self.weights) {
            if weight != 0. {
                let rows = &palette[index as usize].rows;
                result += Vec3::from(rows.map(|v| Vec4::from(v).dot(p))) * weight;
            }
        }
        result
    }
}

#[derive(Default)]
pub struct Geometry {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// Number of joint matrices per instance.
    pub joints: usize,
}

impl Geometry {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=65536).contains(&self.joints),
            "invalid mesh joint count"
        );
        ensure!(
            !self.indices.is_empty()
                && self.indices.len().is_multiple_of(3)
                && self
                    .indices
                    .iter()
                    .all(|&i| (i as usize) < self.vertices.len()),
            "invalid mesh triangle indices"
        );
        for v in &self.vertices {
            ensure!(
                Vec3::from(v.position).is_finite()
                    && v.albedo.iter().all(|&x| (0.0..=1.0).contains(&x))
                    && v.joints.iter().all(|&j| (j as usize) < self.joints)
                    && v.weights.iter().all(|&x| (0.0..=1.0).contains(&x))
                    && (v.weights.iter().sum::<f32>() - 1.).abs() <= 1e-5,
                "invalid mesh vertex or skin weights"
            );
        }
        Ok(())
    }
}

/// Three rows of a 3x4 affine matrix. Translation is in metres from the
/// eye. Keep absolute coordinates in double precision outside this type.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub struct Joint {
    pub rows: [[f32; 4]; 3],
}

impl From<Affine3A> for Joint {
    fn from(value: Affine3A) -> Self {
        let t = Vec3::from(value.translation);
        Self {
            rows: std::array::from_fn(|i| Vec3::from(value.matrix3.row(i)).extend(t[i]).to_array()),
        }
    }
}

/// Instances of the same geometry occupy contiguous palettes.
#[derive(Default)]
pub struct Frame {
    pub joints: Vec<Joint>,
    pub batches: Vec<Batch>,
    pub shadow: Option<ShadowVolume>,
}

/// Bounding sphere in camera-relative metres for the local sun depth map.
#[derive(Clone, Copy, Debug)]
pub struct ShadowVolume {
    pub center: [f32; 3],
    pub radius: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Batch {
    pub mesh: usize,
    pub first_joint: u32,
    pub count: u32,
}
