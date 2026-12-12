//! The field editor always has a text path. Faster controls edit the
//! same values through the same validated, undoable scene changes.
use super::{
    color::{self, Axis, Bounds, Picker},
    draw::*,
    icons::Icon,
    inspector::{Inspector, Value},
    Action, Editor, Focus, Layout, Prompt, Request,
};
use anyhow::{ensure, Context, Result};
use voxel_scene::{FieldHint as Hint, Id, Scene};
use winit::keyboard::{KeyCode, ModifiersState as Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Open(usize),
    Reset(usize),
    Adjust(usize, i16),
    Drag(usize),
    Select(usize),
    Hue(Axis),
    Clear,
    Accept,
    Cancel,
    Type(usize),
}

type Target = (Id, u64, usize);

impl Value {
    pub fn flag(&self) -> Option<bool> {
        if self.hint.is_none() && self.is_component_field() {
            self.text.parse().ok()
        } else {
            None
        }
    }

    pub fn action(&self, index: usize, mouse: bool) -> Action {
        if self.flag().is_some()
            || matches!(
                self.hint,
                Some(Hint::Choices(_) | Hint::Definition(_) | Hint::Color | Hint::OptionalColor)
            )
        {
            Action::Property(Control::Open(index))
        } else if mouse && matches!(self.hint, Some(Hint::Number { .. })) {
            Action::Property(Control::Drag(index))
        } else {
            Action::Prompt(Prompt::Value(index))
        }
    }
    pub fn color(&self) -> Option<[f32; 3]> {
        if matches!(self.hint, Some(Hint::OptionalColor)) {
            ron::from_str::<Option<[f32; 3]>>(&self.text).ok().flatten()
        } else {
            ron::from_str::<[f32; 3]>(&self.text).ok()
        }
    }
    pub fn nudge(&self, amount: i64) -> Result<String> {
        let Some(Hint::Number { step, min, max, .. }) = self.hint else {
            anyhow::bail!("Not a numeric field")
        };
        ensure!(
            step.is_finite() && step > 0. && min <= max,
            "Invalid field interval"
        );
        let old = self.text.parse::<f64>().context("Not a number")?;
        ensure!(old.is_finite(), "Invalid number");
        if amount == 0 {
            return Ok(self.text.clone());
        }
        let v = step.mul_add(amount as f64, old).clamp(min, max);
        ensure!(v.is_finite(), "Outside numeric range");
        // Don't show binary 0.1 increments as a long tail. Keep the
        // precision of explicitly typed values finer than the step.
        let round = (-step.log10().floor() + 5.).clamp(0., 15.) as usize;
        let clean = format!("{v:.round$}").parse::<f64>().unwrap();
        Ok(
            if clean != 0. && (v - clean).abs() <= v.abs() * f64::EPSILON * 4. {
                clean
            } else {
                v
            }
            .to_string(),
        )
    }
}

pub(super) struct Scrub {
    index: usize,
    owner: Target,
    start: f64,
    pub text: Option<String>,
}

impl Scrub {
    pub fn motion(&mut self, x: f64, scale: f64, ins: &Inspector) {
        let distance = (x - self.start) / scale;
        if distance.abs() >= 3. || self.text.is_some() {
            self.text = ins
                .get(self.index)
                .and_then(|v| v.nudge((distance / 4.).round() as i64).ok());
        }
    }
    pub fn value(&self, index: usize) -> Option<&str> {
        if index == self.index {
            self.text.as_deref()
        } else {
            None
        }
    }
}

enum Body {
    Choices {
        values: Vec<String>,
        selected: usize,
        page: usize,
    },
    Tint {
        picker: Picker,
        rgb: [f32; 3],
        intensity: f32,
        optional: bool,
        present: bool,
    },
}

pub(super) struct Panel {
    owner: Target,
    index: usize,
    top: f32,
    body: Body,
}

impl Panel {
    fn new(index: usize, ins: &Inspector, scene: &Scene, height: f32) -> Result<Self> {
        let value = ins.get(index).context("Select a field")?;
        let body = match value.hint {
            Some(Hint::Color | Hint::OptionalColor) => {
                let rgb = value.color();
                let present = rgb.is_some();
                let rgb = rgb.unwrap_or([0.05, 0.12, 0.22]);
                let intensity = rgb.into_iter().fold(1f32, f32::max);
                Body::Tint {
                    picker: Picker::new(rgb.map(|x| x / intensity)),
                    rgb,
                    intensity,
                    optional: matches!(value.hint, Some(Hint::OptionalColor)),
                    present,
                }
            }
            _ => {
                let mut values = match value.hint {
                    Some(Hint::Definition(kind)) => scene
                        .defs(kind)
                        .map(|(s, _)| ron::to_string(s))
                        .collect::<std::result::Result<Vec<_>, _>>()?,
                    Some(Hint::Choices(list)) => list.iter().map(|v| v.to_string()).collect(),
                    _ => anyhow::bail!("Use i to edit this field"),
                };
                ensure!(
                    !values.is_empty(),
                    "No compatible assets in the current scene"
                );
                // A preset list can omit a custom value such as an
                // OnMarker binding. Accepting the current row preserves it.
                let selected = values
                    .iter()
                    .position(|t| t == &value.text)
                    .unwrap_or_else(|| {
                        values.insert(0, value.text.clone());
                        0
                    });
                Body::Choices {
                    values,
                    selected,
                    page: 1,
                }
            }
        };
        let mut p = Self {
            index,
            owner: ins.edit_target().context("Select an object")?,
            body,
            top: 0.,
        };
        p.layout(ins, height);
        Ok(p)
    }
    pub fn hint(&self) -> &'static str {
        match self.body {
            Body::Tint { .. } => {
                "h j k l  color   Shift  hue   Enter  apply   i  type   Esc  cancel"
            }
            Body::Choices { .. } => "j k  choose   Enter  apply   i  type   Esc  cancel",
        }
    }
    pub fn layout(&mut self, ins: &Inspector, h: f32) {
        if let Body::Choices { page, values, .. } = &mut self.body {
            *page = (((h - 140.) / 28.).floor() as usize)
                .clamp(1, 8)
                .min(values.len());
        }
        let y = ins.top(self.index).unwrap_or(98.);
        let height = self.height();
        self.top = if y + 31. + height < h - 8. {
            y + 31.
        } else {
            (y - height - 6.).max(44.).min((h - height - 8.).max(0.))
        };
    }
    fn height(&self) -> f32 {
        match &self.body {
            Body::Choices { page, .. } => *page as f32 * 28. + 52.,
            Body::Tint { .. } => 227.,
        }
    }
    fn bounds(&self, w: f32) -> Bounds {
        Bounds {
            x: 25.,
            y: self.top + 43.,
            w: (w - 50.).max(1.),
            h: 102.,
        }
    }
    pub fn motion(&mut self, layout: Layout, p: [f64; 2]) -> bool {
        let r = layout.inspector;
        let x = ((p[0] - r.x as f64) / layout.scale) as f32;
        let y = ((p[1] - r.y as f64) / layout.scale) as f32;
        let b = self.bounds(r.w as f32 / layout.scale as f32);
        if let Body::Tint {
            picker,
            rgb,
            intensity,
            present,
            ..
        } = &mut self.body
        {
            if let Some(v) = picker.point(b, [x, y]) {
                *rgb = v.map(|c| c * *intensity);
                *present = true;
                return true;
            }
        }
        false
    }
    pub fn release(&mut self) {
        if let Body::Tint { picker, .. } = &mut self.body {
            picker.drag = None;
        }
    }
    pub fn step(&mut self, n: isize) {
        if let Body::Choices {
            selected, values, ..
        } = &mut self.body
        {
            *selected = selected.saturating_add_signed(n).min(values.len() - 1);
        }
    }
    fn text(&self) -> Result<String> {
        Ok(match &self.body {
            Body::Choices {
                selected, values, ..
            } => values[*selected].clone(),
            Body::Tint {
                rgb,
                optional: true,
                present,
                ..
            } => ron::to_string(&present.then_some(*rgb))?,
            Body::Tint { rgb, .. } => ron::to_string(rgb)?,
        })
    }
    pub fn draw(&self, ui: &mut Ui) {
        let w = ui.w;
        let y = self.top;
        let h = self.height();
        ui.box_at(10., y, w - 20., h, RAIL);
        ui.border(10., y, w - 20., h, ACCENT);
        ui.small_button(
            w - 29.,
            y + 19.,
            Icon::Close,
            Action::Property(Control::Cancel),
        );
        let hot = ui.target(
            w - 121.,
            y + 5.,
            77.,
            28.,
            Action::Property(Control::Type(self.index)),
        );
        ui.label(
            w - 114.,
            y + 19.,
            69.,
            Mono,
            14.,
            "i  type",
            if hot { WHITE } else { MUTED },
        );
        match &self.body {
            Body::Choices {
                selected,
                values,
                page,
            } => {
                let first = selected.saturating_sub(*page / 2).min(values.len() - *page);
                ui.label(
                    23.,
                    y + 19.,
                    w - 150.,
                    Mono,
                    14.,
                    &format!("{} / {}   j k", selected + 1, values.len()),
                    ACCENT,
                );
                for (j, s) in values.iter().enumerate().skip(first).take(*page) {
                    let top = y + 39. + (j - first) as f32 * 28.;
                    let hot =
                        ui.target(16., top, w - 32., 28., Action::Property(Control::Select(j)));
                    let active = j == *selected;
                    if hot || active {
                        ui.box_at(16., top, w - 32., 28., if active { ACTIVE } else { HOVER });
                    }
                    if active {
                        ui.label(21., top + 14., 18., Mono, 14., ">", ACCENT);
                    }
                    ui.label(
                        39.,
                        top + 14.,
                        w - 68.,
                        Mono,
                        15.,
                        s.trim_matches('"'),
                        if active { ACCENT } else { TEXT },
                    );
                }
                ui.scroll(y + 39., *page as f32 * 28., first, values.len(), *page);
            }
            Body::Tint {
                rgb,
                picker,
                intensity,
                optional,
                present,
            } => {
                let base = rgb.map(|c| c / *intensity);
                ui.box_at(25., y + 11., 19., 17., color::display(base));
                let hex = color::hex(base);
                ui.label(
                    53.,
                    y + 19.,
                    w - 173.,
                    Mono,
                    15.,
                    if *present { &hex } else { "none" },
                    TEXT,
                );
                picker.draw(ui, self.bounds(w), |axis| {
                    Action::Property(Control::Hue(axis))
                });
                if *optional {
                    let hot = ui.target(20., y + 182., 82., 30., Action::Property(Control::Clear));
                    ui.center(
                        20.,
                        y + 197.,
                        82.,
                        Mono,
                        14.,
                        "clear",
                        if hot { WHITE } else { MUTED },
                    );
                } else if *intensity > 1. {
                    ui.label(
                        25.,
                        y + 197.,
                        w - 170.,
                        Mono,
                        14.,
                        &format!("x {intensity:.2}"),
                        GOLD,
                    );
                }
                let hot = ui.target(
                    w - 153.,
                    y + 182.,
                    130.,
                    30.,
                    Action::Property(Control::Accept),
                );
                ui.box_at(
                    w - 153.,
                    y + 182.,
                    130.,
                    30.,
                    if hot { ACCENT } else { ACTIVE },
                );
                ui.center(
                    w - 153.,
                    y + 197.,
                    130.,
                    Mono,
                    14.,
                    "apply  Enter",
                    if hot { BASE } else { ACCENT },
                );
            }
        }
    }
}

impl Editor {
    fn commit_property(
        &mut self,
        scene: &mut Scene,
        index: usize,
        owner: Target,
        text: &str,
    ) -> Result<bool> {
        let ins = &self.studio.state.inspector;
        ensure!(
            ins.edit_target() == Some(owner) && self.selected_id() == Some(owner.0),
            "Selection changed during edit"
        );
        self.status(None);
        if let Some(change) = self.studio.state.inspector.change(scene, index, text)? {
            self.apply_edit(scene, change)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub(super) fn release_scrub(&mut self, scene: &mut Scene) -> Result<bool> {
        let scrub = self
            .studio
            .state
            .scrub
            .take()
            .context("No active field drag")?;
        self.studio.state.dirty = true;
        if let Some(text) = scrub.text {
            self.commit_property(scene, scrub.index, scrub.owner, &text)
        } else {
            ensure!(
                self.studio.state.inspector.edit_target() == Some(scrub.owner),
                "Selection changed during edit"
            );
            self.prompt(Prompt::Value(scrub.index), "")?;
            Ok(false)
        }
    }
    pub(super) fn control(&mut self, scene: &mut Scene, control: Control) -> Result<Request> {
        use Control::*;
        self.focus_dock(Focus::Inspector);
        self.status(None);
        match control {
            Type(index) => {
                self.studio.state.control = None;
                self.prompt(Prompt::Value(index), "")?;
            }
            Reset(i) | Open(i) | Adjust(i, _) | Drag(i) => {
                let s = &mut self.studio.state;
                let ins = &mut s.inspector;
                let owner = ins.edit_target().context("Select an entity")?;
                ins.cursor = i;
                ins.step(0);
                let v = ins.get(i).context("Select a property")?;
                match control {
                    Reset(_) => {
                        let change = ins.reset(scene, i)?;
                        self.apply_edit(scene, change)?;
                        return Ok(Request::Changed);
                    }
                    Adjust(_, amount) => {
                        let text = v.nudge(amount as i64)?;
                        return self.commit_property(scene, i, owner, &text).map(Into::into);
                    }
                    Drag(_) => {
                        s.scrub = Some(Scrub {
                            index: i,
                            owner,
                            start: self.cursor.context("Missing cursor")?[0],
                            text: None,
                        });
                    }
                    _ => {
                        if let Some(b) = v.flag() {
                            return self
                                .commit_property(scene, i, owner, &(!b).to_string())
                                .map(Into::into);
                        }
                        s.control = Some(Panel::new(
                            i,
                            ins,
                            scene,
                            s.layout.inspector.h as f32 / s.layout.scale as f32,
                        )?);
                    }
                }
            }
            Cancel => {
                self.studio.state.control = None;
                self.studio.state.scrub = None;
            }
            Hue(axis) => {
                let s = &mut self.studio.state;
                let panel = s.control.as_mut().context("Missing picker")?;
                if let Body::Tint { picker, .. } = &mut panel.body {
                    picker.drag = Some(axis);
                    panel.motion(s.layout, self.cursor.context("Missing cursor")?);
                }
            }
            Select(_) | Accept | Clear => {
                let mut panel = self
                    .studio
                    .state
                    .control
                    .take()
                    .context("Missing control")?;
                match (control, &mut panel.body) {
                    (
                        Select(i),
                        Body::Choices {
                            values, selected, ..
                        },
                    ) => {
                        ensure!(i < values.len(), "Invalid selection");
                        *selected = i;
                    }
                    (
                        Clear,
                        Body::Tint {
                            optional: true,
                            present,
                            ..
                        },
                    ) => *present = false,
                    _ => {}
                }
                let text = panel.text()?;
                let result = self.commit_property(scene, panel.index, panel.owner, &text);
                if result.is_err() {
                    self.studio.state.control = Some(panel);
                }
                return result.map(Into::into);
            }
        }
        Ok(Request::Handled)
    }

    pub(super) fn control_key(
        &mut self,
        scene: &mut Scene,
        key: KeyCode,
        mods: Mods,
    ) -> Result<Request> {
        use KeyCode::*;
        let s = &mut self.studio.state;
        s.dirty = true;
        let op = match key {
            Escape => Control::Cancel,
            _ if s.scrub.is_some() => return Ok(Request::Handled),
            KeyI => Control::Type(s.control.as_ref().unwrap().index),
            Enter | NumpadEnter | Space => Control::Accept,
            Backspace | Delete
                if s.control
                    .as_ref()
                    .is_some_and(|c| matches!(c.body, Body::Tint { optional: true, .. })) =>
            {
                Control::Clear
            }
            _ => {
                let c = s.control.as_mut().unwrap();
                match &mut c.body {
                    Body::Choices { .. } => c.step(match key {
                        KeyJ | ArrowDown => 1,
                        KeyK | ArrowUp => -1,
                        Home => isize::MIN,
                        End => isize::MAX,
                        PageUp => -7,
                        PageDown => 7,
                        _ => 0,
                    }),
                    Body::Tint {
                        picker,
                        rgb,
                        intensity,
                        present,
                        ..
                    } => {
                        let (dx, dy) = match key {
                            KeyJ | ArrowDown => (0, 1),
                            KeyK | ArrowUp => (0, -1),
                            KeyH | ArrowLeft => (-1, 0),
                            KeyL | ArrowRight => (1, 0),
                            _ => return Ok(Request::Handled),
                        };
                        *rgb = picker
                            .nudge(dx, dy, mods.shift_key())
                            .map(|c| c * *intensity);
                        *present = true;
                    }
                }
                return Ok(Request::Handled);
            }
        };
        self.control(scene, op)
    }
}
