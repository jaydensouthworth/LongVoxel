use super::*;
use anyhow::{ensure, Context};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::viewer::editor) enum Form {
    Block,
    Ball,
    Slab,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::viewer::editor) enum ToolAction {
    Carve(bool),
    Pick,
    Shape(Form),
    Size(i64),
    Grow(i64),
    Material(isize),
    Layer(isize),
}

pub(super) struct Slab {
    view: Rect,
    camera: Camera,
    first: Stamp,
    face: usize,
    plane: f64,
}

impl Slab {
    // Work on the original face, even if this ray now hits a different
    // object or misses the world. The preview never modifies its own pick.
    fn stretch(&self, pos: [f64; 2], unit: f64, side: i64) -> Option<Stamp> {
        let dir = ray(&self.camera, self.view, pos)?;
        let a = self.face;
        if dir[a].abs() < 1e-10 {
            return None;
        }
        let t = (self.plane - self.camera.pos[a]) / dir[a];
        if !(0. ..=SELECT_M).contains(&t) {
            return None;
        }
        let point = (self.camera.pos + dir * t) / unit;
        let mut stamp = self.first;
        for i in 0..3 {
            if i == a {
                continue;
            }
            let lo = (point[i].floor() as i64).checked_sub(side / 2)?;
            stamp.lo[i] = stamp.lo[i].min(lo);
            stamp.hi[i] = stamp.hi[i].max(lo.checked_add(side - 1)?);
        }
        Some(stamp)
    }
}

impl Brush {
    pub(in crate::viewer::editor) fn settings(&self) -> (Form, i64, bool, bool) {
        (self.form, self.size, self.carve, self.sample)
    }
    pub(in crate::viewer::editor) fn material_name(&self) -> &str {
        self.materials.get(self.material).map_or("", String::as_str)
    }
    pub(in crate::viewer::editor) fn layer_name(&self) -> &str {
        self.layers.get(self.layer).map_or("", String::as_str)
    }
    pub(in crate::viewer::editor) fn choose_layer(&mut self, name: &str) -> Result<()> {
        self.layer = self.layers.iter().position(|n| n == name).context("Unknown voxel layer")?;
        self.invalidate();
        Ok(())
    }

    pub(super) fn choose_material(&mut self, name: &str) -> Result<()> {
        self.region=None;
        self.material = self
            .materials
            .iter()
            .position(|n| n == name)
            .context("Choose a solid material")?;
        self.carve = false;
        self.sample = false;
        self.invalidate();
        Ok(())
    }
    pub(in crate::viewer::editor) fn configure(&mut self, action: ToolAction) -> Result<()> {
        let cycle =
            |i: usize, n: usize, d: isize| (i as isize + d).rem_euclid(n.max(1) as isize) as usize;
        if !matches!(action,ToolAction::Layer(_)){self.region=None;}
        self.sample = false;
        match action {
            ToolAction::Carve(carve) => self.carve = carve,
            ToolAction::Pick => self.sample = true,
            ToolAction::Shape(form) => self.form = form,
            ToolAction::Size(size) => {
                ensure!((1..=256).contains(&size), "Choose 1 to 256 voxels");
                self.size = size;
            }
            ToolAction::Grow(delta) => self.size = (self.size + delta).clamp(1, 256),
            ToolAction::Material(delta) => {
                self.material = cycle(self.material, self.materials.len(), delta);
                self.carve = false;
            }
            ToolAction::Layer(delta) => self.layer = cycle(self.layer, self.layers.len(), delta),
        }
        self.invalidate();
        Ok(())
    }
    pub(super) fn begin_slab(
        &mut self,
        camera: &Camera,
        view: Rect,
        cursor: [f64; 2],
        first: Stamp,
    ) -> Result<()> {
        let hit = self.hit.context("No brush surface")?;
        let face = entry_face(
            hit.entry_normal,
            ray(camera, view, cursor).context("No ray")?,
        )
        .context("Select a voxel face")?;
        let plane =
            (hit.voxel[face] as f64 + if hit.entry_normal[face] > 0 { 1. } else { 0. }) * self.unit;
        self.drag = Some(Slab {
            camera: *camera,
            view,
            face,
            first,
            plane,
        });
        Ok(())
    }
    pub(in crate::viewer::editor) fn move_slab(&mut self, pos: [f64; 2]) {
        if let Some(slab) = &self.drag {
            self.stamp = slab.stretch(pos, self.unit, self.size);
        }
    }
    pub(in crate::viewer::editor) fn cancel_slab(&mut self) -> bool {
        if self.drag.is_none() {
            return false;
        }
        self.invalidate();
        true
    }
    pub(super) fn stroke(&mut self, stamp: Stamp) -> Change {
        let material = if self.carve {
            "air"
        } else {
            self.material_name()
        }
        .to_owned();
        let layer = self.layer_name().to_owned();
        let brush = match self.form {
            Form::Block | Form::Slab => Shape::Box {
                lo: stamp.lo,
                hi: stamp.hi,
            },
            Form::Ball => Shape::Ball {
                c: stamp.lo.map(|p| p as f64 + self.size as f64 * 0.5),
                r: self.size as f64 * 0.5,
            },
        };
        self.invalidate();
        Change::Voxels {
            layer,
            brush,
            material,
        }
    }
}

impl Editor {
    pub(in crate::viewer::editor) fn arm_material(
        &mut self,
        scene: &Scene,
        name: &str,
    ) -> Result<()> {
        if self.brush.is_none() {
            self.toggle_brush(scene);
        }
        self.brush.as_mut().unwrap().choose_material(name)?;
        self.status(Some(format!(
            "{name}    [ ] size   x carve   s sample   Esc exit"
        )));
        Ok(())
    }
    pub(in crate::viewer::editor) fn drawing_slab(&self) -> bool {
        self.brush.as_ref().is_some_and(|b| b.drag.is_some())
    }
    pub(in crate::viewer::editor) fn finish_slab(&mut self, scene: &mut Scene) -> Result<bool> {
        let brush = self.brush.as_mut().unwrap();
        if let Some(stamp) = brush.stamp {
            let change = brush.stroke(stamp);
            self.apply_edit(scene, change)?;
            let [x, y, z] = [0, 1, 2].map(|a| stamp.hi[a] - stamp.lo[a] + 1);
            self.status(Some(format!("Stamped {x} × {y} × {z} voxels")));
            Ok(true)
        } else {
            brush.invalidate();
            self.status(Some("Stamp cancelled".into()));
            Ok(false)
        }
    }
}
