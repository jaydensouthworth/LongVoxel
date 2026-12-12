//! A rig can start one actor or an entire formation. No persistent scene
//! entry is needed to sample a pose or to preview the formation footprint.
use super::{Editor, Palette};
use anyhow::{ensure, Context, Result};
use voxel_engine::{ghost::PREVIEW_LIMIT, place::VoxelModel};
use voxel_scene::{animation::Animated, crowd::Formation, Record, Scene};

pub(in crate::viewer::editor) struct RigAsset {
    actor: Animated,
    pub group: Option<Formation>,
    pub preview: VoxelModel,
    clips: Vec<String>,
}

impl RigAsset {
    fn make(scene: &Scene, name: &str, formation: bool) -> Result<Self> {
        let mut actor = scene.new_actor(name)?;
        let group = if formation {
            let mut f = scene.new_formation(name)?;
            f.grounded = scene.terrain()?.is_some();
            actor.clip.clone_from(&f.clip);
            Some(f)
        } else {
            None
        };
        let clips = scene.rig(name)?.clips.into_keys().collect();
        let preview = sample(scene, &actor, group.as_ref())?;
        Ok(Self {
            actor,
            group,
            preview,
            clips,
        })
    }
    pub fn name(&self) -> &str {
        &self.actor.rig
    }
    pub fn clip(&self) -> &str {
        &self.actor.clip
    }
    pub fn cycle(&mut self, scene: &Scene, by: isize) -> Result<()> {
        if self.clips.len() < 2 {
            return Ok(());
        }
        let old = self
            .clips
            .iter()
            .position(|n| n == self.clip())
            .context("unknown animation")?;
        let n = (old as isize + by).rem_euclid(self.clips.len() as isize);
        let mut actor = self.actor.clone();
        actor.clip.clone_from(&self.clips[n as usize]);
        self.preview = sample(scene, &actor, self.group.as_ref())?;
        if let Some(f) = self.group.as_mut() {
            f.clip.clone_from(&actor.clip);
        }
        self.actor = actor;
        Ok(())
    }
    pub fn apply(&self, record: Record) -> Result<Record> {
        if let Some(f) = &self.group {
            record.with(f)
        } else {
            record.with(&self.actor)
        }
    }
}

fn sample(scene: &Scene, actor: &Animated, group: Option<&Formation>) -> Result<VoxelModel> {
    let pose = scene.bake_rig_pose(actor, 0., PREVIEW_LIMIT)?;
    let Some(f) = group else {
        return Ok(pose);
    };
    // The formation preview has one voxel grid. Round each offset from
    // the original spacing to avoid accumulating rounding over the ranks.
    let g = pose.grid();
    let [sx, sy, sz] = g.size.map(|n| n as usize);
    let offset = |i: u32, axis: usize| {
        (i as f64 * f.spacing_m[axis] as f64 / scene.frame().voxel_m).round() as usize
    };
    let dx = offset(f.size[0] - 1, 0);
    let dz = offset(f.size[1] - 1, 1);
    let w = sx + dx;
    let d = sz + dz;
    let count = w
        .checked_mul(sy)
        .and_then(|n| n.checked_mul(d))
        .context("formation bounds overflow")?;
    ensure!(count <= PREVIEW_LIMIT, "formation too large to preview");
    let mut cells = vec![0; count];
    for i in 0..f.size[0] {
        for j in 0..f.size[1] {
            let base = offset(i, 0) + w * sy * offset(j, 1);
            for (r, line) in pose.voxels().chunks_exact(sx).enumerate() {
                let at = base + r * w;
                for (to, &from) in cells[at..at + sx].iter_mut().zip(line) {
                    if *to == 0 {
                        *to = from;
                    }
                }
            }
        }
    }
    let [x, y, z] = g.pivot;
    VoxelModel::from_voxels([w as u32, g.size[1], d as u32], g.block, cells)?.with_pivot([
        x + dx as f64 * 0.5,
        y,
        z + dz as f64 * 0.5,
    ])
}

impl Editor {
    pub(in crate::viewer::editor) fn dock_rig(
        &mut self,
        scene: &Scene,
        name: &str,
        formation: bool,
    ) -> Result<()> {
        let mut p = Palette::open(scene)?;
        p.rig = Some(RigAsset::make(scene, name, formation)?);
        self.arm_palette(p);
        Ok(())
    }
}

impl Palette {
    pub(in crate::viewer::editor) fn switch_group(&mut self, scene: &Scene) -> Result<()> {
        let asset = self.rig.as_ref().context("Choose a rig")?;
        self.rig = Some(RigAsset::make(scene, asset.name(), asset.group.is_none())?);
        if self
            .rig
            .as_ref()
            .and_then(|rig| rig.group.as_ref())
            .is_some_and(|f| f.grounded)
        {
            self.placement.lift = 0.;
        }
        self.ghost = None;
        self.clear_query();
        Ok(())
    }
}
