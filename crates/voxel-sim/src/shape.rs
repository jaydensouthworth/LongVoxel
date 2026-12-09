//! What a body is made of: a small grid of voxels, and what follows from
//! it - its mass and how it resists turning, the points it touches things
//! with, the points its volume is felt at.

use crate::VOXEL_M;
use glam::{IVec3, Mat3, Vec3};

pub struct VoxelShape {
    /// Edge of a cell of the grid, metres: a voxel's, or - of a thing too
    /// large to be felt voxel by voxel, a tree - several voxels'.
    pub cell: f32,
    /// Size of the grid, cells.
    pub dims: [u32; 3],
    /// Material of each voxel, 0 where there is none: `x + dx (y + dy z)`.
    pub mats: Vec<u8>,
    /// Kilograms.
    pub mass: f32,
    /// Centre of mass, metres from the grid's corner.
    pub com: Vec3,
    /// Inverse of the inertia tensor about the centre of mass, in the
    /// grid's axes.
    pub inv_inertia: Mat3,
    /// Rubble (see [`VoxelShape::as_rubble`]): it passes through other
    /// rubble.
    pub rubble: bool,
    /// The middle of every voxel on the surface, metres from the centre
    /// of mass: the body touches the world with a ball of half a voxel
    /// round each (see `physics`).
    pub shell: Vec<Vec3>,
    /// The material of each of those voxels.
    pub shell_mat: Vec<u8>,
    /// Voxels spread through the body, metres from the centre of mass,
    /// each standing for `sample_volume` cubic metres of it: where a
    /// liquid's lift and drag are felt.
    pub samples: Vec<Vec3>,
    pub sample_volume: f32,
    /// Nothing of the body is further than this from its centre of mass.
    pub radius: f32,
}

impl VoxelShape {
    /// A shape from a material per cell (0: none) and what a cubic metre
    /// of each material weighs. `None` if no cell is filled.
    pub fn from_fn(
        dims: [u32; 3],
        cell: impl Fn(u32, u32, u32) -> u8,
        density: impl Fn(u8) -> f32,
    ) -> Option<Self> {
        Self::of_cells(dims, VOXEL_M, cell, density)
    }

    /// As [`VoxelShape::from_fn`], of cells `size` metres wide.
    pub fn of_cells(
        dims: [u32; 3],
        size: f32,
        cell: impl Fn(u32, u32, u32) -> u8,
        density: impl Fn(u8) -> f32,
    ) -> Option<Self> {
        let [dx, dy, dz] = dims;
        let mut mats = vec![0u8; (dx * dy * dz) as usize];
        let vol = size * size * size;
        let (mut mass, mut moment, mut count) = (0f64, glam::DVec3::ZERO, 0usize);
        let middle = |x: u32, y: u32, z: u32| (Vec3::new(x as f32, y as f32, z as f32) + 0.5) * size;
        for z in 0..dz {
            for y in 0..dy {
                for x in 0..dx {
                    let m = cell(x, y, z);
                    mats[(x + dx * (y + dy * z)) as usize] = m;
                    if m != 0 {
                        let w = (density(m).max(1.0) * vol) as f64;
                        mass += w;
                        moment += middle(x, y, z).as_dvec3() * w;
                        count += 1;
                    }
                }
            }
        }
        if count == 0 {
            return None;
        }
        let com = (moment / mass).as_vec3();
        let mut shape = Self {
            cell: size,
            dims,
            mats,
            mass: mass as f32,
            com,
            inv_inertia: Mat3::IDENTITY,
            rubble: false,
            shell: Vec::new(),
            shell_mat: Vec::new(),
            samples: Vec::new(),
            sample_volume: 0.0,
            radius: 0.0,
        };
        // every `stride`th voxel each way stands for the volume
        let stride = ((count as f32 / 256.0).cbrt().ceil() as u32).max(1);
        let mut inertia = Mat3::ZERO;
        let mut all = Vec::new();
        for z in 0..dz {
            for y in 0..dy {
                for x in 0..dx {
                    let c = IVec3::new(x as i32, y as i32, z as i32);
                    let m = shape.material(c);
                    if m == 0 {
                        continue;
                    }
                    let r = middle(x, y, z) - com;
                    let w = density(m).max(1.0) * vol;
                    // a point mass at r, and the cube's own share
                    let own = w * size * size / 6.0;
                    inertia += Mat3::from_diagonal(Vec3::splat(w * r.length_squared() + own))
                        - Mat3::from_cols(r * (w * r.x), r * (w * r.y), r * (w * r.z));
                    shape.radius = shape.radius.max(r.length() + 0.87 * size);
                    let open = [IVec3::X, IVec3::Y, IVec3::Z]
                        .iter()
                        .any(|&a| !shape.solid(c + a) || !shape.solid(c - a));
                    if open {
                        shape.shell.push(r);
                        shape.shell_mat.push(m);
                    }
                    all.push(r);
                    let h = stride / 2;
                    if x % stride == h.min(dx - 1) % stride && y % stride == h.min(dy - 1) % stride && z % stride == h.min(dz - 1) % stride {
                        shape.samples.push(r);
                    }
                }
            }
        }
        if shape.samples.is_empty() {
            shape.samples = all;
        }
        shape.sample_volume = count as f32 * vol / shape.samples.len() as f32;
        shape.inv_inertia = inertia.inverse();
        Some(shape)
    }

    /// A full box of one material.
    /// The same thing as rubble: a piece of what a blast broke, of which
    /// there are hundreds at once. It touches the world at a few points
    /// only - of the voxels of its surface, the furthest out each of
    /// twenty-six ways - and other rubble not at all (`physics`): a heap
    /// of it comes about by each piece becoming ground again where it
    /// comes to rest. (With a ball for every voxel of its surface, two
    /// hundred to a piece, finding what five hundred pieces touched was
    /// most of a step and as many as could be stepped in time.)
    pub fn as_rubble(mut self) -> Self {
        let mut far: Vec<usize> = Vec::new();
        for dz in -1i32..=1 {
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if (dx, dy, dz) == (0, 0, 0) {
                        continue;
                    }
                    let d = Vec3::new(dx as f32, dy as f32, dz as f32);
                    let best = (0..self.shell.len()).max_by(|&a, &b| self.shell[a].dot(d).total_cmp(&self.shell[b].dot(d)));
                    if let Some(k) = best {
                        if !far.contains(&k) {
                            far.push(k);
                        }
                    }
                }
            }
        }
        far.sort_unstable();
        self.shell = far.iter().map(|&k| self.shell[k]).collect();
        self.shell_mat = far.iter().map(|&k| self.shell_mat[k]).collect();
        self.rubble = true;
        self
    }

    pub fn cuboid(size: [u32; 3], mat: u8, density: f32) -> Self {
        Self::from_fn(size.map(|s| s.max(1)), |_, _, _| mat, |_| density).unwrap()
    }

    /// A ball of one material, `radius` voxels.
    pub fn ball(radius: f32, mat: u8, density: f32) -> Self {
        let n = (2.0 * radius).ceil().max(1.0) as u32;
        let mid = n as f32 / 2.0;
        let r2 = radius.max(0.5) * radius.max(0.5);
        let inside = |x: u32, y: u32, z: u32| {
            let d = Vec3::new(x as f32, y as f32, z as f32) + 0.5 - mid;
            if d.length_squared() <= r2 { mat } else { 0 }
        };
        Self::from_fn([n; 3], inside, |_| density).unwrap()
    }

    #[inline]
    pub fn material(&self, c: IVec3) -> u8 {
        let [dx, dy, dz] = self.dims;
        if c.x < 0 || c.y < 0 || c.z < 0 || c.x as u32 >= dx || c.y as u32 >= dy || c.z as u32 >= dz {
            return 0;
        }
        self.mats[(c.x as u32 + dx * (c.y as u32 + dy * c.z as u32)) as usize]
    }

    #[inline]
    pub fn solid(&self, c: IVec3) -> bool {
        self.material(c) != 0
    }

    pub fn voxels(&self) -> usize {
        self.mats.iter().filter(|&&m| m != 0).count()
    }
}
