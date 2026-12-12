//! A small, bounded dense snapshot of one rig. The sample uses the game's
//! hierarchy, pivots, support points, clip interpolation and material IDs.
use super::{Animated, Animations, Rig, UNIT};
use crate::{crowd::Formation, Id, Part, Scene, WorldTransform};
use anyhow::{ensure, Context, Result};
use glam::DVec3;
use voxel_engine::place::VoxelModel;

impl Scene {
    /// Resolve a named rig without loading the grids referenced by its bones.
    pub fn rig(&self, name: &str) -> Result<Rig> {
        self.stage()
            .defs
            .get(Rig::NAME)
            .and_then(|defs| defs.get(name))
            .with_context(|| format!("unknown rig {name:?}"))?
            .to()
    }

    /// Starting settings for a single grounded actor. A rig is useful even
    /// without a conventional idle animation.
    pub fn new_actor(&self, name: &str) -> Result<Animated> {
        let rig = self.rig(name)?;
        Ok(Animated {
            rig: name.into(),
            clip: rig.first_clip(["idle", "stand", "rest"])?,
            grounded: true,
            phase_s: 0.,
            speed: 1.,
        })
    }

    /// Default small formation at the entity's height. A level with a
    /// terrain source can opt into ground following before placement.
    pub fn new_formation(&self, name: &str) -> Result<Formation> {
        let rig = self.rig(name)?;
        Ok(Formation {
            rig: name.into(),
            clip: rig.first_clip(["march", "walk", "run"])?,
            size: [4, 4],
            spacing_m: [1.8, 1.5],
            team: 0,
            uniform: None,
            speed_mps: 1.5,
            stride_m: 1.5,
            patrol: Vec::new(),
            grounded: false,
            roam_m: 0.,
            march: None,
        })
    }

    /// Bake a single pose for thumbnails and placement. The pivot is the
    /// actor's origin. Budget counts input and output voxels and limits
    /// sampling work on overlapping bones. Does not create an entity.
    pub fn bake_rig_pose(
        &self,
        actor: &Animated,
        seconds: f64,
        budget: usize,
    ) -> Result<VoxelModel> {
        ensure!(seconds.is_finite(), "invalid rig preview time");
        let mut left = budget;
        let mut charge = |size: [u32; 3]| -> Result<()> {
            let cells = size
                .into_iter()
                .try_fold(1usize, |n, d| n.checked_mul(d as usize));
            left = cells
                .and_then(|n| left.checked_sub(n))
                .context("rig exceeds preview budget")?;
            Ok(())
        };
        let mut inputs = std::collections::BTreeSet::new();
        for bone in self.rig(&actor.rig)?.parts {
            if inputs.insert(bone.model.clone()) {
                let (name, _) = crate::hand::model_key(self.stage(), &bone.model)?;
                let (_, grid) = self
                    .placement_models(name)?
                    .into_iter()
                    .find(|(key, _)| key == &bone.model)
                    .with_context(|| format!("unknown rig model {:?}", bone.model))?;
                charge(grid.size)?;
            }
        }
        // The ID never leaves this private animator.
        let id = Id(0);
        let posed = self.compile_actors(
            false,
            [(id, WorldTransform::default(), actor.clone(), None)],
        )?;
        let mut parts = Vec::new();
        posed.pose(seconds, &mut parts)?;
        let bounds = Animations::bounds(&parts, id).context("empty rig")?;
        let low = (DVec3::from(bounds.lo) / UNIT).floor();
        let high = (DVec3::from(bounds.hi) / UNIT).ceil();
        let extent = high - low;
        ensure!(
            extent.is_finite()
                && extent.min_element() > 0.
                && extent.max_element() < u32::MAX as f64
                && low.abs().max_element() < (1u64 << 52) as f64,
            "invalid rig preview bounds"
        );
        let size = extent.as_uvec3().to_array();
        charge(size)?;
        let [w, h, d] = size.map(|v| v as usize);
        let mut voxels = vec![0; w * h * d];
        for part in parts {
            let start = ((DVec3::from(part.bounds.lo) / UNIT).floor() - low).as_uvec3();
            let end = ((DVec3::from(part.bounds.hi) / UNIT).ceil() - low).as_uvec3();
            charge((end - start).to_array())?;
            let source = &posed.models[part.model].grid;
            let [sx, sy, sz] = source.grid().size.map(i64::from);
            let inv = part.rotation.conjugate();
            let corner = low + DVec3::splat(0.5) - part.joint / UNIT;
            for z in start.z..end.z {
                for y in start.y..end.y {
                    let row = w * (y as usize + h * z as usize);
                    let origin = corner + DVec3::new(0., y as f64, z as f64);
                    for x in start.x..end.x {
                        let out = &mut voxels[row + x as usize];
                        if *out != 0 {
                            continue;
                        }
                        let local = inv * (origin + DVec3::X * x as f64) + part.pivot_m / UNIT;
                        let [i, j, k] = local.floor().as_i64vec3().to_array();
                        if (0..sx).contains(&i) && (0..sy).contains(&j) && (0..sz).contains(&k) {
                            *out = source.voxels()[(i + sx * (j + sy * k)) as usize];
                        }
                    }
                }
            }
        }
        VoxelModel::from_voxels(size, self.build().block, voxels)?.with_pivot((-low).into())
    }
}
impl Rig {
    fn first_clip(&self, names: [&str; 3]) -> Result<String> {
        names
            .into_iter()
            .find(|n| self.clips.contains_key(*n))
            .map(str::to_owned)
            .or_else(|| self.clips.keys().next().cloned())
            .context("rig has no clips")
    }
}
