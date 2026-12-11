//! A gesture can rasterize uncached model grids away from the viewport. The
//! normal placement transaction validates and publishes the completed grids.
use super::*;
use crate::{kinds::Transform, WorldTransform};
use glam::Quat;

type Grid = Arc<VoxelModel>;
#[derive(Clone, Default)]
pub(crate) struct PoseModels(pub(super) HashMap<Variant, (Grid, Grid)>);

impl PoseModels {
    pub(crate) fn raster_bytes(&self) -> usize {
        self.0.values().fold(0usize, |bytes, (_, grid)| {
            bytes.saturating_add(grid.voxels().len())
        })
    }
}

impl Variant {
    pub(super) fn at(
        asset: &Asset,
        pose: WorldTransform,
        anchor: [f64; 3],
    ) -> (Self, Quat, [f64; 3]) {
        let mut q = pose.rot.normalize();
        if q.w < 0. {
            q = -q;
        }
        let phase = anchor.map(|v| v.rem_euclid(1.) % 1.);
        let turn = AxisRotation::from_quat(q)
            .map(Turn::Axis)
            .unwrap_or_else(|| Turn::Free {
                quat: q.to_array().map(f32::to_bits),
                phase: phase.map(f64::to_bits),
            });
        (
            Self {
                asset: asset.clone(),
                turn,
                scale: pose.scale.to_bits(),
            },
            q,
            phase,
        )
    }
}

struct Sample {
    base: Grid,
    rotation: Quat,
    phase: [f64; 3],
}

/// Detached immutable inputs for an expensive placement pose and its children.
pub struct ModelPoseJob {
    id: Id,
    revision: u64,
    local: Transform,
    samples: HashMap<Variant, Sample>,
}

/// Results are applicable only while the originating scene revision and source
/// grids still match. It is safe to discard a superseded result.
pub struct PreparedModelPose {
    pub(crate) id: Id,
    pub(crate) revision: u64,
    pub(crate) local: Transform,
    pub(crate) models: PoseModels,
}

impl ModelPoseJob {
    pub fn rasterize(self) -> Result<PreparedModelPose> {
        let mut models = PoseModels::default();
        for (key, sample) in self.samples {
            let model = sample.base.transformed(
                sample.rotation,
                f32::from_bits(key.scale),
                sample.phase,
            )?;
            model.prepare_lod();
            models.0.insert(key, (sample.base, Arc::new(model)));
        }
        Ok(PreparedModelPose {
            id: self.id,
            revision: self.revision,
            local: self.local,
            models,
        })
    }
}

impl Hand {
    pub(crate) fn swap_pose_models(&mut self, cached: &mut PoseModels) {
        std::mem::swap(&mut self.prepared, cached);
    }

    pub(crate) fn current_models(
        &self,
        stage: &Stage,
        row: usize,
        targets: &BTreeSet<Id>,
    ) -> PoseModels {
        let mut saved = PoseModels::default();
        let mut visit = vec![row];
        while let Some(at) = visit.pop() {
            let id = stage.id(at);
            if !targets.contains(&id) {
                continue;
            }
            if let Some(instance) = self.instances.get(&id.0) {
                let key = &instance.variant;
                // The untransformed grid is already retained by the placement.
                if key.turn != Turn::Axis(AxisRotation::IDENTITY) || key.scale != 1f32.to_bits() {
                    saved.0.entry(key.clone()).or_insert_with(|| {
                        (
                            self.assets.original[&key.asset].clone(),
                            self.assets.turned[key].clone(),
                        )
                    });
                }
            }
            visit.extend(stage.child_rows(Some(at)));
        }
        saved
    }

    pub(crate) fn pose_job(
        &self,
        stage: &Stage,
        root: usize,
        local: &Transform,
        voxel_m: f64,
        targets: &BTreeSet<Id>,
        revision: u64,
    ) -> Result<Option<ModelPoseJob>> {
        if !targets.contains(&stage.id(root)) {
            return Ok(None);
        }
        let parent = stage.parents[root].map(|r| stage.placed(r));
        let mut visit = vec![(root, WorldTransform::of(parent.as_ref(), local))];
        let mut samples = HashMap::new();
        let mut work = 0u64;
        while let Some((at, world)) = visit.pop() {
            if let Some(instance) = self.instances.get(&stage.id(at).0) {
                let asset = &instance.variant.asset;
                let (key, rotation, phase) =
                    Variant::at(asset, world, world.at.map(|v| v / voxel_m));
                if !self.assets.turned.contains_key(&key)
                    && !samples.contains_key(&key)
                    && !(key.turn == Turn::Axis(AxisRotation::IDENTITY) && world.scale == 1.)
                {
                    let base = &self.assets.original[asset];
                    let size = base.grid().transformed(rotation, world.scale, phase)?.size;
                    let len = size
                        .into_iter()
                        .try_fold(1u64, |n, s| n.checked_mul(u64::from(s)))
                        .context("transformed model exceeds the addressable grid")?;
                    work = work.saturating_add(len.max(base.voxels().len() as u64));
                    samples.insert(
                        key,
                        Sample {
                            base: base.clone(),
                            rotation,
                            phase,
                        },
                    );
                }
            }
            for &child in stage.child_rows(Some(at)) {
                if targets.contains(&stage.id(child)) {
                    let own: Transform = stage.part(&stage.entities[child])?.unwrap_or_default();
                    visit.push((child, WorldTransform::of(Some(&world), &own)));
                }
            }
        }
        // Small prefabs are cheaper to pose directly. Count both source and
        // output so shrinking a large model and enlarging a small one qualify.
        Ok((work >= 64 * 1024).then(|| ModelPoseJob {
            id: stage.id(root),
            revision,
            local: local.clone(),
            samples,
        }))
    }

    pub(crate) fn matches_pose_sources(&self, models: &PoseModels) -> bool {
        models.0.iter().all(|(key, (base, _))| {
            self.assets
                .original
                .get(&key.asset)
                .is_some_and(|current| Arc::ptr_eq(current, base))
        })
    }
}
