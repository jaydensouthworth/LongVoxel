//! Shared CPU↔GPU types. Layouts must match `shaders/frame.glsl`.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat3, Vec3};

/// Per-frame uniform block (std140).
///
/// Every place in it is said from the corner of the tree it is a place
/// of - the detailed tree's, where no tree is named - which is where the
/// shaders walk. What they make of a place that has to be the same from
/// any corner has the corner handed to it here, each in its own way:
/// `corner`, `drift`, `ripple`, `phase`, and the eye's height in `pos`
/// (corner.rs).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FrameParams {
    /// xyz = the camera, metres from the near drawing origin; w = how
    /// high it is over the world's datum (m): what the air is thinned by
    pub pos: [f32; 4],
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
    /// xy = beam workgroup dimensions (0 disables the empty-radius query),
    /// z = frame index mod 16, w = trace mode (0 all through 4 sixteenth).
    pub misc2: [f32; 4],
    /// x = far root index (f32 bit-cast of u32), y = frames with the
    /// same camera and sample rate, z = far/near voxel scale, w = enabled
    pub misc3: [f32; 4],
    /// xyz = direction to the sun, w = angular radius
    pub sun: [f32; 4],
    /// rgb = sun irradiance at the surface, w = exposure
    pub sun_color: [f32; 4],
    /// x = relative Rayleigh density at the eye, y = haze scale height (m),
    /// z = haze extinction at the eye (1/m), w = experiment knob
    pub atmo: [f32; 4],
    /// Sky irradiance. w = minimum fresh sample share after a sky edit.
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
    /// xyz = the middle of a cloud's base (m, from the detailed tree's
    /// corner), w = its radius (m)
    pub cloud_a: [[f32; 4]; 2],
    /// x = height (m), y = share of the sun let through beneath, z = veil
    /// beneath (1/m), w = how many cells high its volume is
    pub cloud_b: [[f32; 4]; 2],
    /// rgb = colour, w = cell size (m)
    pub cloud_c: [[f32; 4]; 2],
    /// xy = where the wind blows to (x, z; unit length), z = how far a
    /// gust moves what sways (voxels; 0: calm), w = how far the gusts have
    /// travelled (radians of their wave) - past the detailed tree's
    /// corner: the wave at a place is `along * k - w`, with `along` said
    /// from that corner
    pub wind: [f32; 4],
    /// x = how far from the eye sway is worked out (voxels), y = radians of
    /// a gust's wave per voxel along the wind, z = how many wind zones,
    /// w = the swell's phase (at the detailed tree's corner, likewise)
    pub wind2: [f32; 4],
    /// Where the wind blows harder: xy = centre (m from the detailed
    /// tree's corner: x, z), z = radius (m), w = how much harder (in
    /// multiples, added)
    pub wind_zone: [[f32; 4]; 2],
    /// Boxes of the world that have just been changed (dug, built on, a
    /// liquid run through): xyz = their corners (voxels of the detailed
    /// tree), `hot_lo.w` = 1 for one in use. What is seen through one
    /// takes its new samples as a moving picture does (resolve.comp).
    pub hot_lo: [[f32; 4]; 4],
    pub hot_hi: [[f32; 4]; 4],
    /// The gases there are to draw (see [`GasParams`]).
    pub gas_n: [f32; 4],
    pub gas_lo: [[f32; 4]; 8],
    pub gas_colour: [[f32; 4]; 8],
    pub gas_from: [[f32; 4]; 8],
    pub gas_upto: [[f32; 4]; 8],
    pub gas_more: [[f32; 4]; 8],
    pub gas_inner_lo: [[f32; 4]; 8],
    pub gas_inner_hi: [[f32; 4]; 8],
    pub sheet_n: [f32; 4],
    pub sheet_map: [f32; 4],
    /// Near drawing origin in the far tree (xyz), and far root size (w),
    /// both in far-tree units.
    pub far_at: [f32; 4],
    /// Where the detailed tree starts in drawing coordinates (whole voxels).
    /// w = ticks since the latest local occluder edit, plus one, or zero.
    pub near_root: [i32; 4],
    /// World origins of drawing coordinates in near and far units.
    pub corner: [[i32; 4]; 2],
    /// The tint that drifts over metres (svo.glsl, `valueNoise2`), for a
    /// position relative to either drawing origin: xy = what to add to it in the
    /// lattice of 9 m, zw = in the lattice of 47 m (that lattice's own
    /// 31.7 with it) ...
    pub drift: [[f32; 4]; 2],
    /// ... and x, y = what to add to those two lattices' hashes
    /// (`corner::lattice`).
    pub drift_k: [[u32; 4]; 2],
    /// Lattice offsets for still (xy) and wind-driven (zw) water.
    pub ripple: [[f32; 4]; 3],
    /// ... and x, y, z = what to add to each one's hashes.
    pub ripple_k: [u32; 4],
    /// Hash offsets for wind-driven water.
    pub chop_k: [u32; 4],
    /// x = the tremble of a blade held over by the wind, past what `wind`
    /// has (turns: svo.glsl `leanAt`); y, z = the two waves a front of
    /// swash is bent by, at the detailed tree's corner (radians:
    /// particle.vert). w = ticks since a gradual sun change, plus one.
    pub phase: [f32; 4],
    /// Local-light BVH node count, cache generation, indirect lighting flags,
    /// query flags (0 body shadows, 1 spatial lists, 2 separate indirect
    /// storage), age of a diffuse-only change in ticks plus one (bits 8..15)
    /// and frames since the last lamp left plus one (bits 16..31).
    pub local_lights: [u32; 4],
    /// Geometry buffer origin and stride (xyz), first recovery ray (w).
    pub hole_rect: [u32; 4],
    /// Bounds in metres of recently changed lights, relative to the
    /// drawing origin. w components are lighting-cache tick counts.
    pub lamp_motion: [[f32; 4]; 2],
    /// Horizontal sector mask over both retained light-motion windows.
    pub lamp_sectors: [[u32; 4]; 8],
    /// Linear clear colour and star brightness. Negative w selects
    /// atmosphere, with xy the high cloud phase and z its strength.
    pub backdrop: [f32; 4],
    /// Recent LOD refinement in drawing voxels. W = active, nearest possible distance.
    pub refined: [[f32; 4]; 2],
    /// Recent changes in reach of lamps and emitting surfaces, one byte per sector.
    pub blocker_ages: [[u32; 4]; 64],
    /// Eye relative to the centre and peak extinction, then reciprocal radii.
    pub mist: [[f32; 4]; 2],
    pub sky_tint: [f32; 4],
    /// Screen tile scale for the start bounds, zero if no tile changed.
    pub added_scale: [f32; 2],
    /// Colour history offsets for this and the preceding frame, snorm2x16.
    pub color_shift: [u32; 2],
    /// Nearest newly occupied cell per tile, in 8 voxels. 255 is clear.
    pub added_depth: [[u8; 48]; 20],
}

/// Liquid lying in sheets as the shaders take it (sheet.comp): a frame's
/// worth, from `sheet::SheetRenderer::prepare`.
#[derive(Clone, Copy, Default)]
pub struct SheetParams {
    /// x = 1 if there is any - 2 if within a tile of the eye, y = a cell's
    /// edge (m), z = the liquid's material, w = a tile's edge (m)
    pub n: [f32; 4],
    /// xy = the low corner of the map of tiles from the eye (m: x, z),
    /// z = how high the eye is (m: the surfaces are kept as heights),
    /// w = tiles to the map's edge
    pub map: [f32; 4],
}

/// The gases as the shaders take them (weather.glsl): a frame's worth,
/// from `gas::GasRenderer::prepare`. Of the eight places each of these
/// has, the first four are used - one to a grid: cells of a metre, of
/// three, of nine, of twenty-seven.
#[derive(Clone, Copy, Default)]
pub struct GasParams {
    /// x = how many grids (four, or none), y = how far this frame is
    /// from the gases' state of a step ago to their last (0..1)
    pub n: [f32; 4],
    /// xyz = a grid's low corner from the eye (m), w = a cell's edge (m)
    pub lo: [[f32; 4]; 8],
    /// Unused (a cell's colour is in the image with it).
    pub colour: [[f32; 4]; 8],
    /// xyz = the first cell to look at, w = which grid of the image
    pub from: [[f32; 4]; 8],
    /// xyz = one past the last (the same as the first: nothing in this
    /// grid), w = what a full byte stands for - how much a metre of a
    /// cell hides
    pub upto: [[f32; 4]; 8],
    /// `[0]`: xyz = where the eye is in the lattice the gases' cubes are
    /// of (m, within 64 each way). `[1]`: xyz = how far the lumps they
    /// are drawn in have drifted (m, within 64).
    pub more: [[f32; 4]; 8],
    /// Unused.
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
    /// Where it is: metres of the world, which has no edge - not of a
    /// tree's window. In f64: an f32 is 4 mm coarse 32 km from the
    /// origin and 6 cm coarse at a thousand. The renderer makes the
    /// window's own f32 camera of it each frame, from the corner the
    /// tree it draws has (`TraceRenderer::eye`).
    pub pos: DVec3,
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

    /// Direction through a viewport position in pixels, measured from
    /// the top left. The forward coefficient is one, so scaling by
    /// depth gives a point on a camera plane. Both edges are valid.
    pub fn viewport_direction(&self, viewport: [u32; 2], pixel: [f64; 2]) -> Option<DVec3> {
        let [w, h] = viewport.map(f64::from);
        if w == 0.0 || h == 0.0 || !self.pos.is_finite()
            || !(self.fov_y > 0.0 && self.fov_y < std::f32::consts::PI)
            || !(0.0..=w).contains(&pixel[0]) || !(0.0..=h).contains(&pixel[1]) {
            return None;
        }
        let tan = f64::from(self.fov_y * 0.5).tan();
        let basis = self.basis();
        let x = (2.0 * pixel[0] - w) / h * tan;
        let y = (1.0 - 2.0 * pixel[1] / h) * tan;
        let dir = basis.z_axis.as_dvec3() + x * basis.x_axis.as_dvec3() + y * basis.y_axis.as_dvec3();
        dir.is_finite().then_some(dir)
    }

    /// Unit direction for a pick ray from the camera through a pixel.
    pub fn viewport_ray(&self, viewport: [u32; 2], pixel: [f64; 2]) -> Option<DVec3> {
        self.viewport_direction(viewport, pixel)?.try_normalize()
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
    /// Opt-in GPU query for an empty radius around the eye in the current
    /// near tree. Rigid primary rays may start inside this certified region.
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
