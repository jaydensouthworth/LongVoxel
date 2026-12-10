//! Shared CPU↔GPU types. Layouts must match `shaders/frame.glsl`.

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Vec3};

/// Per-frame uniform block (std140, 32 vec4).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FrameParams {
    pub pos: [f32; 4], // camera position, world meters (w unused)
    pub right: [f32; 4],
    pub up: [f32; 4],
    pub forward: [f32; 4],
    pub prev_pos: [f32; 4],
    pub prev_right: [f32; 4],
    pub prev_up: [f32; 4],
    pub prev_forward: [f32; 4],
    /// x = tan(fov_y/2), y = aspect (w/h), z = width, w = height
    pub params: [f32; 4],
    /// x = frame index, y = near root size in voxels, z = lod bias, w = debug mode
    pub misc: [f32; 4],
    /// x = beam grid width, y = beam grid height (0 disables the beam skip),
    /// z = frame index mod 8, w = trace mode (0 all, 1 checkerboard, 2 quarter, 3 eighth)
    pub misc2: [f32; 4],
    /// far tree: x = root index (f32 bit-cast of u32), y = near-origin offset
    /// in far units, z = far/near voxel scale, w = enabled
    pub misc3: [f32; 4],
    /// xyz = direction to the sun, w = angular radius
    pub sun: [f32; 4],
    /// rgb = sun irradiance at the surface, w = exposure
    pub sun_color: [f32; 4],
    /// x = haze extinction at 800 m, y = haze scale height, z = sun
    /// irradiance above the atmosphere
    pub atmo: [f32; 4],
    pub amb_up: [f32; 4],
    pub amb_side: [f32; 4],
    pub amb_down: [f32; 4],
    /// x = lighting-cache stamp, y = request queue capacity, z = samples
    /// to converge, w = temporal start enabled
    pub light: [f32; 4],
    /// x = refinement samples per frame (budget)
    pub light2: [f32; 4],
    /// x = top of near-tree content (voxels), y = top of far-tree content
    /// (far units), z = camera travel since the previous frame (voxels),
    /// w = distance from the camera to the nearest content (voxels)
    pub tops: [f32; 4],
    /// x = how many clouds follow, y = how strong the wind is at the eye
    pub cloud_n: [f32; 4],
    /// xyz = the middle of a cloud's base (m), w = its radius (m)
    pub cloud_a: [[f32; 4]; 2],
    /// x = height (m), y = share of the sun let through beneath, z = veil
    /// beneath (1/m), w = how many cells high its volume is
    pub cloud_b: [[f32; 4]; 2],
    /// rgb = colour, w = cell size (m)
    pub cloud_c: [[f32; 4]; 2],
    /// xy = where the wind blows to (x, z; unit length), z = how far a
    /// gust moves what sways (voxels; 0: calm), w = how far the gusts have
    /// travelled (radians of their wave)
    pub wind: [f32; 4],
    /// x = how far from the eye sway is worked out (voxels), y = radians of
    /// a gust's wave per voxel along the wind, z = how many wind zones,
    /// w = the swell's phase
    pub wind2: [f32; 4],
    /// Where the wind blows harder: xy = centre (world m: x, z), z =
    /// radius (m), w = how much harder (in multiples, added)
    pub wind_zone: [[f32; 4]; 2],
    /// Boxes of the world that have just been changed (dug, built on, a
    /// liquid run through): xyz = their corners (voxels), `hot_lo.w` = 1
    /// for one in use. What is seen through one takes its new samples as
    /// a moving picture does (resolve.comp).
    pub hot_lo: [[f32; 4]; 4],
    pub hot_hi: [[f32; 4]; 4],
    /// The puffs of gas there are to draw (see [`GasParams`]).
    pub gas_n: [f32; 4],
    pub gas_lo: [[f32; 4]; 8],
    pub gas_colour: [[f32; 4]; 8],
    pub gas_from: [[f32; 4]; 8],
    pub gas_upto: [[f32; 4]; 8],
    pub gas_more: [[f32; 4]; 8],
    pub gas_inner_lo: [[f32; 4]; 8],
    pub gas_inner_hi: [[f32; 4]; 8],
    pub sheet_n: [f32; 4],
    pub sheet_lo: [[f32; 4]; 32],
    pub sheet_hi: [[f32; 4]; 32],
}

/// Liquid lying in sheets as the shaders take it (sheet.comp): a frame's
/// worth, from `sheet::SheetRenderer::prepare`.
#[derive(Clone, Copy, Default)]
pub struct SheetParams {
    /// x = how many tiles, y = a cell's edge (m), z = the liquid's material
    pub n: [f32; 4],
    /// xyz = a tile's low corner from the eye (m), at its lowest surface;
    /// w = its place in the image
    pub lo: [[f32; 4]; 32],
    /// x = its highest surface from the eye (m); y, z = the places of the
    /// tiles beside it along x and along z (see `SheetRenderer::prepare`)
    pub hi: [[f32; 4]; 32],
}

/// Puffs of gas as the shaders take them (weather.glsl, `gasAffine`): a
/// frame's worth, from `gas::GasRenderer::prepare`.
#[derive(Clone, Copy, Default)]
pub struct GasParams {
    /// x = how many puffs
    pub n: [f32; 4],
    /// xyz = a puff's grid's low corner from the eye (m), w = a cell's edge (m)
    pub lo: [[f32; 4]; 8],
    /// rgb = what colour it is, a = how much a metre of it at density 1 hides
    pub colour: [[f32; 4]; 8],
    /// xyz = the first cell to look at, w = which grid of the image
    pub from: [[f32; 4]; 8],
    /// xyz = one past the last, w = the density a full byte stands for
    pub upto: [[f32; 4]; 8],
    /// x = cubes to a cell's edge, yzw = where the grid's corner is in the
    /// world, in cubes
    pub more: [[f32; 4]; 8],
    /// The box a grid of finer cells shows, from the eye (m): xyz = its
    /// corners, `inner_lo.w` = 1 if there is one. A ray is not walked
    /// through this grid there.
    pub inner_lo: [[f32; 4]; 8],
    pub inner_hi: [[f32; 4]; 8],
}

/// The clouds of a scene as the shaders take them (see [`FrameParams`]).
#[derive(Clone, Copy, Default)]
pub struct CloudParams {
    pub n: [f32; 4],
    pub a: [[f32; 4]; 2],
    pub b: [[f32; 4]; 2],
    pub c: [[f32; 4]; 2],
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
}

/// What the application decides per frame; everything else in
/// [`FrameParams`] the renderer fills in itself.
#[derive(Clone, Copy, Debug)]
pub struct FrameSetup {
    pub camera: Camera,
    pub lod_bias: f32,
    /// 0 = normal; 1 = iteration heatmap; 3 = far tree only; 5 = lighting
    /// samples; 6 = sun visibility; 7 = sky visibility; 8 = albedo; 9 = normals
    pub debug: f32,
    /// 8x8-tile beam pre-pass. Faster starts for rays without history, but
    /// its four-corner sample is not conservative: thin features can be
    /// clipped. Off in the exact path.
    pub beam: bool,
    pub checkerboard: bool,
    /// Trace one pixel of every 2x2 block per frame instead of a
    /// checkerboard (needs `checkerboard`): half the rays again, each
    /// pixel refreshed every fourth frame.
    pub quarter: bool,
    /// Trace one pixel of every other 2x2 block per frame (needs
    /// `quarter`): half the rays once more, each pixel refreshed every
    /// eighth frame.
    pub eighth: bool,
    /// Trace one pixel of one 2x2 block in four per frame (needs
    /// `eighth`): half the rays a third time, each pixel refreshed every
    /// sixteenth frame.
    pub sixteenth: bool,
    /// Start rays at the depth earlier rays returned (conservatively
    /// reprojected). Purely an acceleration.
    pub temporal_start: bool,
    /// The camera is inside transparent matter (`Streamer::submerged`).
    /// Rays then start at the eye: how much water one has come through
    /// cannot be told from where an earlier ray ended.
    pub eye_submerged: bool,
    /// A distance (voxels) around the camera known to be empty
    /// (`World::clearance_vox`); bounds how far unseen content can have
    /// moved on screen. Zero is always safe.
    pub clearance_vox: f32,
    /// Seconds since the scene began: effects (particles) are a function
    /// of it.
    pub time_s: f64,
}
