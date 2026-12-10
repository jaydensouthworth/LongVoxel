//! What a body is made of: a small grid of voxels, and what follows from
//! it - its mass and how it resists turning, the points it touches things
//! with, the points its volume is felt at.

use crate::VOXEL_M;
use glam::{IVec3, Mat3, Vec3};

#[derive(Clone)]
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
    /// How far from under its centre of mass it can be held up without
    /// turning over, metres, about each of its own axes (0: it rolls
    /// freely, as a thing does that is all its voxels). Rubble has only
    /// its outermost points to lie on, and on those a lump of ground is
    /// as round as a ball and a trunk as a pole: this stands for the
    /// flats and corners of the one and the boughs of the other (see
    /// `physics`, where a body is turned).
    pub roll: Vec3,
    /// A long thing, its length along its own y - a felled tree: what
    /// keeps it from turning about its other two axes (`roll`) keeps it
    /// only as far as it lies. On end, nothing does: it goes over.
    pub long: bool,
    /// How much harder it rubs on the world than what it is made of
    /// does (1: no harder): a felled tree's boughs dig in.
    pub grip: f32,
    /// The middle of every voxel on the surface, metres from the centre
    /// of mass: the body touches the world with a ball of half a voxel
    /// round each (see `physics`).
    pub shell: Vec<Vec3>,
    /// Radius of the ball round each of those, metres: half a cell - or
    /// half a voxel, of a thing of coarse cells that touches the world
    /// with voxels of its own ([`VoxelShape::as_felled`]).
    pub ball: f32,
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

/// How much harder a felled tree rubs on what it lies on than bark
/// does, and how far (metres) from under its middle it is held against
/// pivoting on a hump: see [`VoxelShape::as_felled`].
const FELLED_GRIP: f32 = 2.0;
const FELLED_PIVOT: f32 = 0.25;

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
            roll: Vec3::ZERO,
            long: false,
            grip: 1.0,
            shell: Vec::new(),
            ball: 0.5 * size,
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
        // It lies as a lump with flats and corners does - a cube is held
        // up as far out as half its side, a little over half as far as
        // it reaches - and does not roll like the ball its few points
        // make of it. (Without this, of the pieces of twelve blasts on
        // a hillside of thirty-three degrees some ninety were still
        // rolling down it ten seconds after the last, at up to eight
        // metres a second: 2026-12-09.)
        self.roll = Vec3::splat(0.5 * self.radius);
        self
    }

    /// The same thing as one of the world's that has come down whole - a
    /// tree a blast cut through, of which a forest coming down is dozens
    /// at once. It is rubble: it touches the world only at `points`
    /// (metres from the grid's corner, and what each is of), a ball of
    /// half a voxel round each - voxels of its own, so that it lies on
    /// what it is made of and not on cells of several voxels - and
    /// other rubble not at all. `keel`: how far out its boughs would
    /// hold it from rolling about its length (its y), metres.
    ///
    /// What is solid of a tree is its trunk: a pole, that on a hillside
    /// rolls, and slides where bark on earth just fails to hold (three
    /// fifths, against the two thirds a slope of thirty-three degrees
    /// asks) - of twenty-seven trees twelve blasts felled there, eight
    /// were still creeping down it ten seconds after the last, bodies
    /// all the while. A tree has boughs: they keep it from rolling
    /// (`keel`), from pivoting on a hump as it lies (a quarter of a
    /// metre, about its other axes - as far as it lies: `long`), and
    /// they dig in (it rubs twice as hard as bark).
    ///
    /// (Kept so from turning about those axes however it stood, a top
    /// that came down on its cut end - the ground blown from under its
    /// tree, or its trunk taken from under it - stayed standing there,
    /// on the wall of the crater, and was written so: a quarter of a
    /// metre is more than a trunk is through. Seen in the first
    /// pictures of a second blast on the rim of a first, 2026-12-10.)
    ///
    /// (Felt with a ball for every cell of its surface, each looking at
    /// the 343 voxels round it, seventy-four felled trees were most of
    /// the simulation's slow steps - see `scene_sim` - and were for
    /// that written into the world wherever they were after two
    /// seconds: in the air, and half gone over.)
    pub fn as_felled(mut self, points: &[(Vec3, u8)], keel: f32) -> Self {
        if !points.is_empty() {
            self.shell = points.iter().map(|p| p.0 - self.com).collect();
            self.shell_mat = points.iter().map(|p| p.1).collect();
            self.ball = 0.5 * VOXEL_M;
            for p in &self.shell {
                self.radius = self.radius.max(p.length() + self.ball);
            }
        }
        self.rubble = true;
        self.roll = Vec3::new(FELLED_PIVOT, keel, FELLED_PIVOT);
        self.long = true;
        self.grip = FELLED_GRIP;
        self
    }

    /// The same thing with its hold gone ([`VoxelShape::grip`], and what
    /// keeps it from pivoting): what a felled tree is made when it is
    /// found caught where it cannot lie (see `rubble`).
    pub fn let_go(&self) -> Self {
        let mut s = self.clone();
        s.grip = 1.0;
        s.roll = Vec3::new(0.0, s.roll.y, 0.0);
        s
    }

    /// The same thing rubbing on nothing at all, wherever it touches:
    /// what a felled tree is made when it has come to rest on end,
    /// leaning on something - its foot slides out from under it.
    pub fn slick(&self) -> Self {
        let mut s = self.clone();
        s.grip = 0.0;
        s.roll = Vec3::new(0.0, s.roll.y, 0.0);
        s
    }

    /// ... and with its hold again, as [`VoxelShape::as_felled`] gives
    /// it.
    pub fn hold(&self) -> Self {
        let mut s = self.clone();
        s.grip = FELLED_GRIP;
        s.roll = Vec3::new(FELLED_PIVOT, s.roll.y, FELLED_PIVOT);
        s
    }

    /// Of the voxels `own` of a long thing (in voxels from its grid's
    /// corner; `along`: which axis its length is), a few to touch the
    /// world with: in every stretch of `every` voxels of its length the
    /// furthest out each of eight ways round it, and its two ends. As
    /// [`VoxelShape::as_felled`] takes them.
    pub fn points_along(own: &[([i32; 3], u8)], along: usize, every: i32) -> Vec<(Vec3, u8)> {
        let (u, w) = ((along + 1) % 3, (along + 2) % 3);
        let Some(lo) = own.iter().map(|v| v.0[along]).min() else { return Vec::new() };
        let hi = own.iter().map(|v| v.0[along]).max().unwrap();
        let every = every.max(1);
        let ways: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
        // (of each stretch, each way: how far out, and which voxel)
        let stretches = ((hi - lo) / every + 1) as usize;
        let mut far = vec![[(i32::MIN, usize::MAX); 8]; stretches];
        let (mut first, mut last) = (0, 0);
        for (i, (p, _)) in own.iter().enumerate() {
            let s = &mut far[((p[along] - lo) / every) as usize];
            for (k, (a, b)) in ways.iter().enumerate() {
                let out = p[u] * a + p[w] * b;
                if out > s[k].0 {
                    s[k] = (out, i);
                }
            }
            if p[along] < own[first].0[along] {
                first = i;
            }
            if p[along] > own[last].0[along] {
                last = i;
            }
        }
        let mut picked: Vec<usize> = far.iter().flatten().map(|f| f.1).filter(|&i| i != usize::MAX).collect();
        picked.extend([first, last]);
        picked.sort_unstable();
        picked.dedup();
        picked
            .into_iter()
            .map(|i| {
                let (p, m) = own[i];
                ((Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32) + 0.5) * VOXEL_M, m)
            })
            .collect()
    }

    /// Of the voxels `own` of a tree (as [`VoxelShape::points_along`]
    /// takes them; its length along y), those of its trunk: the ones
    /// with its own over them and under them. A bough is a line of bark
    /// one voxel through, a metre or two out from the trunk, and has
    /// neither. If that leaves next to nothing - a thing that is all
    /// boughs - all of them.
    ///
    /// For what a felled tree touches the world with. Of all its solid
    /// voxels the furthest out are the tips of its boughs: it came to
    /// rest on a few of those, its trunk a metre or two off the ground,
    /// and was written so - a trunk in the air.
    pub fn trunk_of(own: &[([i32; 3], u8)]) -> Vec<([i32; 3], u8)> {
        let all: std::collections::HashSet<[i32; 3]> = own.iter().map(|v| v.0).collect();
        let trunk: Vec<([i32; 3], u8)> = own
            .iter()
            .copied()
            .filter(|(p, _)| all.contains(&[p[0], p[1] + 1, p[2]]) && all.contains(&[p[0], p[1] - 1, p[2]]))
            .collect();
        if trunk.len() >= 32 { trunk } else { own.to_vec() }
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
