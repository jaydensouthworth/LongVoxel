//! The asset inspector edits the pending pose. The scene has no transient
//! entity to save, simulate, revoxelize or undo while the pointer moves.
use super::{
    super::assets::{Palette, Placement, Snap},
    draw::*,
    icons::Icon,
    Action, Editor, Focus, Form, KeyCode, Live, Prompt, Request, Scene, State,
};
use anyhow::{ensure, Context, Result};
use winit::keyboard::ModifiersState as Mods;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Yaw,
    Pitch,
    Roll,
    Scale,
    Lift,
}
use Field::*;
const FIELDS: [Field; 5] = [Yaw, Pitch, Roll, Scale, Lift];

impl Field {
    fn title(self) -> &'static str {
        match self {
            Yaw => "Yaw",
            Pitch => "Pitch",
            Roll => "Roll",
            Scale => "Scale",
            Lift => "Offset",
        }
    }
    fn value(self, p: Placement) -> String {
        match self {
            Yaw | Pitch | Roll => p.angles[self as usize].to_string(),
            Scale => p.scale.to_string(),
            Lift => p.lift.to_string(),
        }
    }
    fn set(self, p: &mut Placement, n: f64) -> Result<()> {
        ensure!(n.is_finite(), "Enter a finite number");
        match self {
            Yaw | Pitch | Roll => {
                p.angles[self as usize] = (n % 360.) as f32;
            }
            Scale => {
                ensure!(
                    n > 0. && (n as f32).is_finite() && (n as f32) > 0.,
                    "Enter a positive scale"
                );
                p.scale = n as f32;
            }
            Lift => {
                ensure!(n.abs() <= 512., "Use an offset within 512 m of the hit");
                p.lift = n;
            }
        }
        Ok(())
    }
    fn step(self, p: &mut Placement, by: i8, unit: f64) -> Result<()> {
        let n = f64::from(by);
        self.set(
            p,
            match self {
                Yaw | Pitch | Roll => f64::from(p.angles[self as usize]) + n * 15.,
                Scale => f64::from(p.scale) * 2.0f64.powf(n),
                Lift => p.lift + n * unit,
            },
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Step(Field, i8),
    Repeat,
    Snap,
    Layer(isize),
    Cancel,
    Reset,
}
pub(super) struct Drag {
    pub start: [f64; 2],
    pub moving: bool,
    pub paint: bool,
}

impl Editor {
    pub(super) fn placement_value(&self, f: Field) -> Result<String> {
        Ok(f.value(self.palette.as_ref().context("Choose an asset")?.placement))
    }
    pub(super) fn placement_set(&mut self, f: Field, value: &str) -> Result<()> {
        let p = self.palette.as_mut().context("Choose an asset")?;
        f.set(
            &mut p.placement,
            value.trim().parse().context("Enter a number")?,
        )?;
        p.clear_query();
        self.focus_dock(Focus::Viewport);
        self.status(None);
        Ok(())
    }
    pub(super) fn placement_control(&mut self, scene: &Scene, op: Control) -> Result<Request> {
        let Some(p) = self.palette.as_mut().filter(|p| p.placing()) else {
            return Ok(Request::Handled);
        };
        p.clear_query();
        match op {
            Control::Cancel => {
                self.cancel_assets();
            }
            Control::Step(f, by) => f.step(&mut p.placement, by, scene.frame().voxel_m)?,
            Control::Layer(by) => p.cycle_layer(by),
            Control::Snap => {
                p.placement.snap = match p.placement.snap {
                    Snap::Voxel => Snap::Metre,
                    Snap::Metre => Snap::Free,
                    Snap::Free => Snap::Voxel,
                }
            }
            Control::Repeat => p.placement.repeat = !p.placement.repeat,
            Control::Reset => p.placement = Placement::default(),
        }
        self.focus_dock(Focus::Viewport);
        self.status(None);
        Ok(Request::Handled)
    }

    pub(super) fn placement_key(&self, key: KeyCode, mods: Mods) -> Option<Action> {
        if self.studio.state.focus != Focus::Viewport
            || !self.palette.as_ref().is_some_and(|p| p.placing())
            || mods.intersects(Mods::CONTROL | Mods::ALT | Mods::SUPER)
        {
            return None;
        }
        use KeyCode::*;
        Some(Action::Placement(match key {
            KeyR => Control::Step(Yaw, if mods.shift_key() { -6 } else { 6 }),
            KeyY => return Some(Action::Prompt(Prompt::Placement(Yaw))),
            KeyT => Control::Repeat,
            KeyS => Control::Snap,
            BracketLeft => Control::Step(Scale, -1),
            BracketRight => Control::Step(Scale, 1),
            PageUp => Control::Step(Lift, 1),
            PageDown => Control::Step(Lift, -1),
            KeyL => Control::Layer(if mods.shift_key() { -1 } else { 1 }),
            Escape => Control::Cancel,
            _ => return None,
        }))
    }

    pub(super) fn begin_asset_drag(&mut self, start: [f64; 2]) {
        let paint = self.brush.is_some();
        if paint || self.palette.as_ref().is_some_and(|p| p.placing()) {
            self.studio.state.asset_drag = Some(Drag {
                start,
                moving: false,
                paint,
            });
        }
    }

    pub(in crate::viewer::editor) fn cancel_asset_drag(&mut self) -> bool {
        if let Some(d) = self.studio.state.asset_drag.take() {
            if d.paint {
                self.close_brush();
            } else {
                self.cancel_assets();
            }
            self.studio.state.dirty = true;
            return true;
        }
        false
    }

    pub(super) fn end_asset_drag(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        drag: Drag,
    ) -> Result<bool> {
        self.studio.state.dirty = true;
        if !drag.moving {
            return Ok(false);
        }
        if self.pointer_over_viewport() {
            let cam = self.studio.state.camera.context("Viewport not ready")?;
            let area = self.studio.state.layout.displayed();
            self.update_scale(self.studio.state.layout.scale);
            self.focus_dock(Focus::Viewport);
            if drag.paint {
                if self
                    .brush
                    .as_ref()
                    .is_some_and(|b| b.settings().0 == Form::Slab)
                {
                    self.status(Some("Drag on a surface to draw a slab".into()));
                    return Ok(false);
                }
                return Ok(self.brush_click(scene, live, &cam, area)?.unwrap_or(false));
            }
            if self.asset_click(scene, live, &cam, area)? == Some(true) {
                return Ok(true);
            }
        } else if !drag.paint {
            if let Some(Action::Entity(id) | Action::Expand(id)) =
                self.cursor.and_then(|p| self.studio.action(p)).cloned()
            {
                self.commit_placement(scene, glam::DVec3::ZERO, Some(id))?;
                if let Some(row) = scene.row_of(id) {
                    self.studio.state.tree.reveal(scene.stage(), row);
                }
                return Ok(true);
            }
        }
        if drag.paint {
            self.close_brush();
        } else {
            self.cancel_assets();
        }
        self.focus_dock(Focus::Assets);
        self.status(Some("Drop cancelled".into()));
        Ok(false)
    }
}

fn button(ui: &mut Ui, x: f32, y: f32, w: f32, text: &str, op: Control, active: bool) {
    let hot = ui.target(x, y - 13., w, 26., Action::Placement(op));
    ui.box_at(
        x,
        y - 13.,
        w,
        26.,
        if hot {
            HOVER
        } else if active {
            ACTIVE
        } else {
            BAR
        },
    );
    ui.center(
        x,
        y,
        w,
        Mono,
        15.,
        text,
        if active || hot { ACCENT } else { TEXT },
    );
}

pub(super) fn draw(ui: &mut Ui, state: &State, p: &Palette, scene: &Scene) {
    let (name, icon, description) = if let Some(media) = &p.media {
        let icon = match media.kind {
            voxel_scene::import::MediaKind::Sound => Icon::Sound,
            voxel_scene::import::MediaKind::Mesh => Icon::Walker,
        };
        (media.name.as_str(), icon, media.description.clone())
    } else if let Some((name, grid)) = p.model() {
        let [x, y, z] = grid.size;
        (
            name,
            if p.linked() { Icon::Link } else { Icon::Cube },
            format!("{x} x {y} x {z} vox"),
        )
    } else {
        return;
    };
    let w = ui.w;
    ui.pane(true, "^3", Icon::Cube, "placement", w - 38.);
    ui.small_button(
        w - 21.,
        20.,
        Icon::Close,
        Action::Placement(Control::Cancel),
    );
    ui.icon(icon, 24., 68., 19., ACCENT);
    ui.label(44., 67., w - 58., Bold, 17., name, WHITE);
    ui.label(15., 97., w - 29., Mono, 14., &description, MUTED);
    ui.box_at(14., 116., w - 28., 1., EDGE);
    ui.label(15., 137., w - 29., Bold, 15., "Transform", BLUE);
    button(ui, w - 83., 137., 69., "reset", Control::Reset, false);
    let by = if ui.h < 550. { 29. } else { 34. };
    let field_x = 91.;
    for (i, f) in FIELDS.iter().copied().enumerate() {
        let cy = 173. + by * i as f32;
        let prompt = Prompt::Placement(f);
        let room = w - field_x - 80.;
        ui.label(15., cy, field_x - 21., Mono, 15., f.title(), TEXT);
        let hot = ui.target(field_x, cy - 13., room, 26., Action::Prompt(prompt));
        ui.box_at(field_x, cy - 13., room, 26., if hot { HOVER } else { BASE });
        if state.editing(prompt) {
            ui.editor_text(field_x + 6., cy, room - 10., state, 15.);
        } else {
            let units = match f {
                Yaw | Pitch | Roll => "°",
                Scale => "x",
                Lift => " m",
            };
            ui.label(
                field_x + 6.,
                cy,
                room - 10.,
                Mono,
                15.,
                &format!("{}{units}", f.value(p.placement)),
                GOLD,
            );
        }
        for (j, d) in [-1, 1].into_iter().enumerate() {
            button(
                ui,
                w - 76. + j as f32 * 32.,
                cy,
                29.,
                if d < 0 { "-" } else { "+" },
                Control::Step(f, d),
                false,
            );
        }
    }
    let mut y = 178. + by * 5.;
    ui.label(15., y, 70., Mono, 15., "Snap", TEXT);
    let name = match p.placement.snap {
        Snap::Free => "free".into(),
        Snap::Voxel => format!("{} cm", scene.frame().voxel_m * 100.),
        Snap::Metre => "1 m".into(),
    };
    button(
        ui,
        field_x,
        y,
        w - field_x - 15.,
        &name,
        Control::Snap,
        p.placement.snap != Snap::Free,
    );
    y += by;
    if !p.linked() {
        let title = match p.media.as_ref().map(|m| m.kind) {
            Some(voxel_scene::import::MediaKind::Sound) => "Sound",
            Some(voxel_scene::import::MediaKind::Mesh) => "Clip",
            None => "Layer",
        };
        ui.label(15., y, 70., Mono, 15., title, TEXT);
        button(
            ui,
            field_x,
            y,
            w - field_x - 15.,
            p.media
                .as_ref()
                .map(|m| m.setting())
                .unwrap_or_else(|| p.layer().unwrap_or("+ placements")),
            Control::Layer(1),
            false,
        );
        y += by;
    }
    button(
        ui,
        15.,
        y,
        w - 30.,
        if p.placement.repeat {
            "[x] repeat   t"
        } else {
            "[ ] repeat   t"
        },
        Control::Repeat,
        p.placement.repeat,
    );
    y += by + 10.;
    for row in [
        "r  turn 90°    y  yaw",
        "[ ]  scale     s  snap",
        "PgUp/Dn  offset",
        "Esc  finish",
    ] {
        ui.label(15., y, w - 29., Mono, 14., row, MUTED);
        y += 23.;
    }
}

impl Editor {
    pub(in crate::viewer::editor) fn invalidate_asset_inspector(&mut self) {
        self.studio.state.dirty = true;
    }
}
