//! Shared CPU↔GPU types. Layouts must match the GLSL push-constant block.

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Vec3};

/// Push constants for the trace kernel (must stay ≤128 bytes).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct TracePush {
    pub pos: [f32; 4],     // camera position, world meters (w unused)
    pub right: [f32; 4],   // camera basis
    pub up: [f32; 4],
    pub forward: [f32; 4],
    /// x = tan(fov_y/2), y = aspect (w/h), z = width, w = height
    pub params: [f32; 4],
    /// x = time seconds, y = root size in voxels, z = lod bias, w = debug mode
    pub misc: [f32; 4],
    /// x = beam grid width, y = beam grid height (0 disables beam skip),
    /// z = checkerboard parity, w = checkerboard enabled
    pub misc2: [f32; 4],
    /// far tree: x = root index (f32 bit-cast of u32), y = near-origin offset
    /// in far units, z = far/near voxel scale, w = enabled
    pub misc3: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub pos: Vec3,
    pub yaw: f32,   // radians, 0 = +X, counterclockwise around +Y
    pub pitch: f32, // radians, positive = up
    pub fov_y: f32, // radians
}

impl Camera {
    pub fn basis(&self) -> Mat3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let forward = Vec3::new(cy * cp, sp, sy * cp);
        let right = Vec3::new(-sy, 0.0, cy);
        let up = right.cross(forward).normalize();
        Mat3::from_cols(right, up, forward)
    }

    /// misc: x = time, y = root size (voxels), z = lod bias, w = debug mode
    pub fn push(
        &self,
        width: u32,
        height: u32,
        misc: [f32; 4],
        misc2: [f32; 4],
        misc3: [f32; 4],
    ) -> TracePush {
        let b = self.basis();
        let aspect = width as f32 / height as f32;
        TracePush {
            pos: self.pos.extend(0.0).to_array(),
            right: b.x_axis.extend(0.0).to_array(),
            up: b.y_axis.extend(0.0).to_array(),
            forward: b.z_axis.extend(0.0).to_array(),
            params: [
                (self.fov_y * 0.5).tan(),
                aspect,
                width as f32,
                height as f32,
            ],
            misc,
            misc2,
            misc3,
        }
    }
}
