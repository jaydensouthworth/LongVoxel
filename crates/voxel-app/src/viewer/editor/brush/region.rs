//! Two-corner fine-grid selection. Share surface picking with the brush,
//! including work planes, depth occlusion and camera-relative positions.
use super::*;
use anyhow::{ensure, Context};
use std::sync::mpsc;
use voxel_engine::{ghost::Volume, place::AxisRotation};
use voxel_scene::{import::PreparedImport, VoxelStamp};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::viewer::editor) enum Op {
    Select,
    Pick,
    Copy,
    Cut,
    Paste,
    Air,
    Turn(usize),
    Adjust(usize, i64),
    Translate(usize, i64),
    Layer(isize),
    Model,
    Brush,
    Coordinates,
}

#[derive(Default)]
pub(in crate::viewer::editor) struct Region {
    first: Option<[i64; 3]>,
    selected: Option<Stamp>,
    paste: Option<Paste>,
    job: Option<mpsc::Receiver<Result<Finished>>>,
}

enum Finished {
    Capture {
        voxels: VoxelStamp,
        revision: u64,
        edits: Vec<u64>,
        then: After,
    },
    Model(PreparedImport),
}
enum After {
    Copy,
    Cut(String, Stamp),
    Export(String),
}

struct Paste {
    voxels: VoxelStamp,
    air: bool,
    ghost: Option<Volume>,
    pivot: DVec3,
    palette: u64,
    offset: [i64; 3],
}

impl Paste {
    fn new(scene: &Scene, voxels: VoxelStamp) -> Result<Self> {
        let model = voxels.model(scene)?;
        let ghost = Volume::new(&model, |id| scene.materials().albedo(id));
        Ok(Self {
            air: voxels.occupied() == 0,
            voxels,
            ghost,
            pivot: model.grid().pivot.into(),
            palette: scene.materials_version(),
            offset: [0; 3],
        })
    }

    // The one-voxel brush has already chosen one entry normal, including
    // for exact edge or corner ties. Centre the other two axes on the hit.
    fn target(&self, hit: [i64; 3], adjacent: [i64; 3]) -> Option<Stamp> {
        let size = self.voxels.size().map(i64::from);
        let mut lo = [0; 3];
        let mut hi = [0; 3];
        for i in 0..3 {
            let n = match adjacent[i].cmp(&hit[i]) {
                std::cmp::Ordering::Less => -size[i],
                std::cmp::Ordering::Greater => 1,
                std::cmp::Ordering::Equal => -(size[i] / 2),
            };
            lo[i] = hit[i].checked_add(n)?.checked_add(self.offset[i])?;
            hi[i] = lo[i].checked_add(size[i] - 1)?;
        }
        Some(Stamp { lo, hi })
    }
}

impl Stamp {
    fn between(a: [i64; 3], b: [i64; 3]) -> Self {
        Self {
            lo: std::array::from_fn(|i| a[i].min(b[i])),
            hi: std::array::from_fn(|i| a[i].max(b[i])),
        }
    }
}

impl Region {
    pub(in crate::viewer::editor) fn pending(&self) -> bool {
        self.job.is_some()
    }
    pub(in crate::viewer::editor) fn picking_end(&self) -> bool {
        self.first.is_some()
    }
    pub(in crate::viewer::editor) fn selected(&self) -> Option<([i64; 3], [i64; 3])> {
        self.selected.map(|s| (s.lo, s.hi))
    }
    pub(in crate::viewer::editor) fn paste_info(&self) -> Option<(&VoxelStamp, bool, [i64; 3])> {
        self.paste.as_ref().map(|p| (&p.voxels, p.air, p.offset))
    }
    fn choose(&mut self, a: [i64; 3], b: [i64; 3]) -> Result<()> {
        let sel = Stamp::between(a, b);
        VoxelStamp::dimensions(sel.lo, sel.hi)?;
        self.selected = Some(sel);
        self.first = None;
        self.paste = None;
        Ok(())
    }
    fn spawn(&mut self, job: impl FnOnce() -> Result<Finished> + Send + 'static) -> Result<()> {
        ensure!(!self.pending(), "Region job still running");
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("voxel-region".into())
            .spawn(move || {
                let _ = tx.send(job());
            })?;
        self.job = Some(rx);
        Ok(())
    }
}

impl Brush {
    pub(super) fn mark_region(&self) -> Option<Stamp> {
        let r = self.region.as_ref()?;
        if let Some(p) = &r.paste {
            return p.target(self.hit?.voxel, self.stamp?.lo);
        }
        if let Some(sel) = r.selected {
            return Some(sel);
        }
        let hit = self.hit.map(|h| h.voxel).or(r.first)?;
        Some(Stamp::between(r.first.unwrap_or(hit), hit))
    }
    pub(in crate::viewer::editor) fn region_preview(&self) -> Option<([i64; 3], [i64; 3])> {
        self.mark_region().map(|s| (s.lo, s.hi))
    }
    pub(in crate::viewer::editor) fn region_ghost(
        &self,
        scene: &Scene,
        eye: DVec3,
    ) -> Option<voxel_engine::ghost::Instance<'_>> {
        let p = self.region.as_ref()?.paste.as_ref()?;
        if p.palette != scene.materials_version() {
            return None;
        }
        let lo = self.mark_region()?.lo;
        let at = (DVec3::from(lo.map(|n| n as f64)) + p.pivot) * self.unit;
        p.ghost
            .as_ref()?
            .at(eye, at, glam::DQuat::IDENTITY, self.unit)
    }
}

impl Editor {
    fn arm_region(&mut self, scene: &Scene) -> Result<&mut Region> {
        ensure!(
            !self.drawing_slab() && !self.rebuilding() && !self.importing(),
            "Finish the current edit before working on a region"
        );
        if self.brush.is_none() {
            self.toggle_brush(scene);
        }
        let brush = self.brush.as_mut().unwrap();
        if brush.region.is_none() {
            brush.configure(ToolAction::Size(1))?;
            brush.configure(ToolAction::Carve(false))?;
            brush.region = Some(Box::default());
        }
        Ok(brush.region.as_deref_mut().unwrap())
    }

    pub(in crate::viewer::editor) fn select_region(
        &mut self,
        scene: &Scene,
        a: [i64; 3],
        b: [i64; 3],
    ) -> Result<()> {
        let region = self.arm_region(scene)?;
        ensure!(!region.pending(), "Region job still running");
        region.choose(a, b)?;
        self.status(Some(
            "y  Copy    d  Cut    m  Make model    Click  Start over".into(),
        ));
        Ok(())
    }

    fn capture_region(&mut self, scene: &Scene, then: After) -> Result<()> {
        let r = self.arm_region(scene)?;
        let mark = r.selected.context("Pick two opposite corners first")?;
        let revision = scene.inspection_revision();
        let edits = scene.edit_revisions()?.collect();
        let task = scene.plan_copy_voxels(mark.lo, mark.hi)?;
        r.spawn(move || {
            Ok(Finished::Capture {
                voxels: task.run()?,
                revision,
                edits,
                then,
            })
        })?;
        self.status(Some("Reading region    Esc  Cancel".into()));
        Ok(())
    }

    fn export_region(&mut self, scene: &Scene, name: &str, stamp: VoxelStamp) -> Result<()> {
        let job = scene.plan_stamp_model(name, &stamp)?;
        self.arm_region(scene)?
            .spawn(move || job.run().map(Finished::Model))?;
        self.status(Some(format!("Writing model {name}    Esc  Cancel")));
        Ok(())
    }

    pub(in crate::viewer::editor) fn make_region_model(
        &mut self,
        scene: &Scene,
        name: &str,
    ) -> Result<()> {
        if self.arm_region(scene)?.selected.is_some() {
            return self.capture_region(scene, After::Export(name.to_owned()));
        }
        let stamp = self
            .voxel_clipboard
            .clone()
            .context("Select or copy a region first")?;
        self.export_region(scene, name, stamp)
    }

    fn ready_to_paste(&mut self, scene: &Scene, stamp: VoxelStamp) -> Result<()> {
        let r = self.arm_region(scene)?;
        ensure!(!r.pending(), "Region job still running");
        let p = Paste::new(scene, stamp.clone())?;
        *r = Region {
            paste: Some(p),
            ..Default::default()
        };
        self.voxel_clipboard = Some(stamp);
        self.status(Some(
            "Click  Paste    r  Turn    a  Include air    m  Make model    Esc  Cancel".into(),
        ));
        Ok(())
    }

    pub(in crate::viewer) fn poll_region(&mut self, scene: &mut Scene) -> Option<Result<bool>> {
        let r = self.brush.as_mut()?.region.as_mut()?;
        let result = match r.job.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Region worker stopped")),
        };
        r.job = None;
        self.status(None);
        Some(result.and_then(|done| self.finish_region(scene, done)))
    }

    fn finish_region(&mut self, scene: &mut Scene, done: Finished) -> Result<bool> {
        match done {
            Finished::Capture {
                voxels,
                revision,
                edits,
                then,
            } => {
                ensure!(
                    scene.inspection_revision() == revision && scene.edit_revisions()?.eq(edits),
                    "Scene changed while reading the region. Copy again"
                );
                match then {
                    After::Copy => self.ready_to_paste(scene, voxels)?,
                    After::Cut(layer, mark) => {
                        ensure!(voxels.occupied() > 0, "Nothing to cut here");
                        self.ready_to_paste(scene, voxels)?;
                        self.apply_edit(
                            scene,
                            Change::Voxels {
                                layer,
                                brush: Shape::Box {
                                    lo: mark.lo,
                                    hi: mark.hi,
                                },
                                material: "air".into(),
                            },
                        )?;
                        self.status(Some(
                            "Cut to clipboard    Click  Paste    u  Undo cut".into(),
                        ));
                        return Ok(true);
                    }
                    After::Export(name) => self.export_region(scene, &name, voxels)?,
                }
            }
            Finished::Model(job) => {
                let asset = scene.commit_model_import(job)?;
                self.close_brush();
                self.show_model_revision(&asset);
                if let Some(inverse) = asset.undo {
                    self.remember_edit(inverse);
                }
                self.status(Some(format!(
                    "Created {}    Enter  Place model    u  Undo",
                    asset.name
                )));
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Editor {
    pub(in crate::viewer::editor) fn paste_at(
        &mut self,
        scene: &mut Scene,
        lo: [i64; 3],
        air: bool,
    ) -> Result<()> {
        let layer = {
            self.arm_region(scene)?;
            self.brush.as_ref().unwrap().layer_name().to_owned()
        };
        let stamp = self
            .voxel_clipboard
            .as_ref()
            .context("Copy some voxels first")?;
        let change = stamp.paste(&layer, lo, air);
        self.apply_edit(scene, change)?;
        self.status(Some(format!(
            "Pasted into {layer} at {} {} {}    u  Undo",
            lo[0], lo[1], lo[2]
        )));
        Ok(())
    }

    pub(in crate::viewer::editor) fn region_op(
        &mut self,
        scene: &mut Scene,
        op: Op,
    ) -> Result<bool> {
        let region = self.arm_region(scene)?;
        ensure!(
            !region.pending(),
            "Finish the region job first or press Esc"
        );
        match op {
            Op::Select => {
                *region = Region::default();
                self.status(Some("Click two opposite corners    i  Type bounds".into()));
            }
            Op::Brush => {
                self.brush.as_mut().unwrap().region = None;
                self.status(None);
            }
            Op::Layer(n) => {
                self.brush
                    .as_mut()
                    .unwrap()
                    .configure(ToolAction::Layer(n))?;
                self.status(None);
            }
            Op::Copy => self.capture_region(scene, After::Copy)?,
            Op::Cut => {
                let sel = region.selected.context("Pick two opposite corners")?;
                let layer = self.brush.as_ref().unwrap().layer_name().to_owned();
                self.capture_region(scene, After::Cut(layer, sel))?;
            }
            Op::Paste => {
                let clip = self
                    .voxel_clipboard
                    .clone()
                    .context("Copy some voxels first")?;
                self.ready_to_paste(scene, clip)?;
            }
            Op::Pick => {
                let b = self.brush.as_mut().unwrap();
                let r = b.region.as_mut().unwrap();
                if let Some(p) = &r.paste {
                    let air = p.air;
                    let lo = b
                        .mark_region()
                        .context("Point at a voxel or the construction grid")?
                        .lo;
                    b.invalidate();
                    self.paste_at(scene, lo, air)?;
                    return Ok(true);
                }
                let point = b
                    .hit
                    .context("Point at a voxel or the construction grid")?
                    .voxel;
                if let Some(first) = r.first {
                    self.select_region(scene, first, point)?;
                } else {
                    r.selected = None;
                    r.first = Some(point);
                    self.status(Some("Click the opposite corner    Esc  Cancel".into()));
                }
            }
            Op::Turn(i) => {
                let p = region
                    .paste
                    .as_mut()
                    .context("Copy a region before rotating")?;
                let axes = match i {
                    0 => [1, -3, 2],
                    1 => [3, 2, -1],
                    _ => [-2, 1, 3],
                };
                let voxels = p.voxels.rotated(AxisRotation::from_axes(axes).unwrap())?;
                let mut next = Paste::new(scene, voxels.clone())?;
                next.offset = p.offset;
                next.air = p.air;
                *p = next;
                self.voxel_clipboard = Some(voxels);
                self.status(None);
            }
            Op::Air => {
                let p = region.paste.as_mut().context("Copy a region first")?;
                p.air = !p.air;
                self.status(None);
            }
            Op::Adjust(axis, delta) | Op::Translate(axis, delta) => {
                if let Some(p) = region.paste.as_mut() {
                    p.offset[axis] = p.offset[axis].saturating_add(delta).clamp(-4096, 4096);
                } else {
                    let Stamp { mut lo, mut hi } =
                        region.selected.context("Pick two opposite corners")?;
                    if matches!(op, Op::Translate(..)) {
                        lo[axis] += delta;
                    }
                    hi[axis] += delta;
                    ensure!(
                        lo[axis] <= hi[axis],
                        "A region must include at least one voxel"
                    );
                    region.choose(lo, hi)?;
                }
                self.status(None);
            }
            Op::Model | Op::Coordinates => unreachable!("handled by the command line"),
        }
        Ok(false)
    }
}
