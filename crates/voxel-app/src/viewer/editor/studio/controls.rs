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
use voxel_scene::{FieldHint as Hint, Scene};
use winit::keyboard::{KeyCode, ModifiersState as Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Open(usize),
    Reset(usize),
    Adjust(usize, i16),
    Drag(usize),
    Select(usize),
    Filter,
    Hue(Axis),
    Clear,
    Accept,
    Cancel,
    Type(usize),
}

type Target = super::inspector::EditTarget;

impl Value {
    pub fn flag(&self) -> Option<bool> {
        if self.hint.is_none() && self.is_component_field() {
            self.text.parse().ok()
        } else {
            None
        }
    }

    pub fn action(&self, index: usize, mouse: bool) -> Action {
        if self.is_patrol() {
            return Action::Patrol(super::patrol::Control::Open);
        }
        if self.flag().is_some()
            || matches!(
                self.hint,
                Some(
                    Hint::Choices(_)
                        | Hint::Options(_)
                        | Hint::Definition(_)
                        | Hint::Color
                        | Hint::OptionalColor
                )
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
        self.nudge_from(&self.text, amount)
    }
    pub(super) fn nudge_from(&self, base: &str, amount: i64) -> Result<String> {
        let Some(Hint::Number { step, min, max, .. }) = self.hint else {
            anyhow::bail!("Not a numeric field")
        };
        ensure!(
            step.is_finite() && step > 0. && min <= max,
            "Invalid field interval"
        );
        let old = base.parse::<f64>().context("Not a number")?;
        ensure!(old.is_finite(), "Invalid number");
        if amount == 0 {
            return Ok(base.to_owned());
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
    amount: i64,
}

impl Scrub {
    pub fn motion(&mut self, x: f64, scale: f64, ins: &Inspector) {
        let distance = (x - self.start) / scale;
        if distance.abs() >= 3. || self.text.is_some() {
            self.amount = (distance / 4.).round() as i64;
            self.text = ins.get(self.index).and_then(|v| v.nudge(self.amount).ok());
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

struct Choices {
    values: Vec<String>,
    visible: Vec<usize>,
    selected: usize,
    page: usize,
    filter: super::EditLine,
    editing: bool,
}

impl Choices {
    fn new(values: Vec<String>, selected: usize) -> Self {
        Self {
            visible: (0..values.len()).collect(),
            values,
            selected,
            page: 1,
            filter: Default::default(),
            editing: false,
        }
    }
    fn label(&self, i: usize) -> &str {
        match self.values[i].as_str() {
            "\"\"" => "<rest pose>",
            s => s.trim_matches('"'),
        }
    }

    fn refresh(&mut self) {
        let keep = self.visible.get(self.selected).copied();
        let query = self.filter.text.trim().to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        self.visible.clear();
        for i in 0..self.values.len() {
            if !words.is_empty() {
                let label = self.label(i).to_lowercase();
                if !words.iter().all(|word| label.contains(word)) {
                    continue;
                }
            }
            self.visible.push(i);
        }
        self.selected = keep
            .and_then(|id| self.visible.iter().position(|&i| i == id))
            .unwrap_or_default();
    }

    fn step(&mut self, n: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(n)
            .min(self.visible.len().saturating_sub(1));
    }

    fn key(&mut self, key: KeyCode, text: Option<&str>, mods: Mods) -> Result<Option<Control>> {
        use KeyCode::*;
        let ctrl = mods.control_key();
        match key {
            Escape if self.editing || !self.filter.text.is_empty() => {
                self.editing = false;
                self.filter = Default::default();
                self.refresh();
            }
            Escape => return Ok(Some(Control::Cancel)),
            KeyF if ctrl => {
                self.filter.select_all();
                self.editing = true;
            }
            ArrowDown => self.step(1),
            ArrowUp => self.step(-1),
            KeyN if ctrl => self.step(1),
            KeyP if ctrl => self.step(-1),
            PageUp => self.step(-(self.page as isize)),
            PageDown => self.step(self.page as isize),
            Enter | NumpadEnter => return Ok(Some(Control::Accept)),
            Tab => self.editing = !self.editing,
            _ if self.editing => {
                let before = self.filter.text.clone();
                self.filter.edit(key, text, mods)?;
                if self.filter.text != before {
                    self.refresh();
                }
            }
            Slash => self.editing = true,
            KeyJ => self.step(1),
            KeyK => self.step(-1),
            Home => self.step(isize::MIN),
            End => self.step(isize::MAX),
            Space => return Ok(Some(Control::Accept)),
            _ => {}
        }
        Ok(None)
    }

    fn draw(&self, ui: &mut Ui, y: f32) {
        let w = ui.w;
        let n = self.visible.len();
        let first = self
            .selected
            .saturating_sub(self.page / 2)
            .min(n.saturating_sub(self.page));
        ui.label(
            23.,
            y + 19.,
            w - 150.,
            Mono,
            14.,
            &format!(
                "{} / {}   j k",
                if n == 0 { 0 } else { self.selected + 1 },
                n
            ),
            ACCENT,
        );
        let hot = ui.target(
            16.,
            y + 35.,
            w - 32.,
            26.,
            Action::Property(Control::Filter),
        );
        ui.box_at(16., y + 35., w - 32., 26., if hot { HOVER } else { BASE });
        ui.label(
            22.,
            y + 48.,
            18.,
            Mono,
            15.,
            "/",
            if self.editing { ACCENT } else { MUTED },
        );
        if self.editing {
            ui.input_text(39., y + 48., w - 66., &self.filter, 15.);
        } else {
            let label = if self.filter.text.is_empty() {
                "filter"
            } else {
                &self.filter.text
            };
            ui.label(
                39.,
                y + 48.,
                w - 66.,
                Mono,
                15.,
                label,
                if hot { WHITE } else { MUTED },
            );
        }
        if n == 0 {
            ui.label(23., y + 81., w - 46., Mono, 14., "No matches", MUTED);
        }
        for (j, &i) in self.visible.iter().enumerate().skip(first).take(self.page) {
            let top = y + 67. + (j - first) as f32 * 28.;
            let hot = ui.target(16., top, w - 32., 28., Action::Property(Control::Select(i)));
            let active = j == self.selected;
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
                self.label(i),
                if active { ACCENT } else { TEXT },
            );
        }
        if n > self.page {
            ui.scroll(y + 67., self.page as f32 * 28., first, n, self.page);
        }
    }
}

enum Body {
    Choices(Choices),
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
    fn new(
        index: usize,
        ins: &Inspector,
        scene: &Scene,
        meshes: Option<&voxel_scene::mesh::Meshes>,
        height: f32,
    ) -> Result<Self> {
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
                    Some(Hint::Options(build)) => build(voxel_scene::Inspection {
                        scene,
                        entity: ins.edit_target().context("Select an object")?.0,
                        meshes,
                    })?,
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
                Body::Choices(Choices::new(values, selected))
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
            Body::Choices(ref c) if c.editing => {
                "Ctrl N / P  choose   Tab  list   Enter  apply   Esc  clear"
            }
            Body::Choices(_) => "j k  choose   /  filter   Enter  apply   i  type   Esc  cancel",
        }
    }
    pub fn layout(&mut self, ins: &Inspector, h: f32) {
        if let Body::Choices(c) = &mut self.body {
            c.page = (((h - 168.) / 28.).floor() as usize)
                .clamp(1, 8)
                .min(c.values.len());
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
            Body::Choices(c) => c.page as f32 * 28. + 80.,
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
        if let Body::Choices(c) = &mut self.body {
            c.step(n);
        }
    }
    pub fn filter_line(&mut self) -> Option<&mut super::EditLine> {
        match &mut self.body {
            Body::Choices(c) if c.editing => Some(&mut c.filter),
            _ => None,
        }
    }
    fn text(&self) -> Result<String> {
        Ok(match &self.body {
            Body::Choices(c) => c.values[*c.visible.get(c.selected).context("No matches")?].clone(),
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
            Body::Choices(c) => c.draw(ui, y),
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
    fn adjust_property(&mut self, scene: &mut Scene, index: usize, amount: i64) -> Result<bool> {
        if let Some(change) = self.studio.state.inspector.adjust(scene, index, amount)? {
            self.apply_edit(scene, change)?;
            return Ok(true);
        }
        Ok(false)
    }
    pub(super) fn release_scrub(&mut self, scene: &mut Scene) -> Result<bool> {
        let scrub = self
            .studio
            .state
            .scrub
            .take()
            .context("No active field drag")?;
        self.studio.state.dirty = true;
        if scrub.text.is_some() {
            ensure!(
                self.studio.state.inspector.edit_target() == Some(scrub.owner)
                    && self.selected_id() == Some(scrub.owner.0),
                "Selection changed during field drag"
            );
            self.adjust_property(scene, scrub.index, scrub.amount)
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
        self.control_with(scene, None, control)
    }

    pub(super) fn control_with(
        &mut self,
        scene: &mut Scene,
        meshes: Option<&voxel_scene::mesh::Meshes>,
        control: Control,
    ) -> Result<Request> {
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
                        return self
                            .adjust_property(scene, i, amount as i64)
                            .map(Into::into);
                    }
                    Drag(_) => {
                        s.scrub = Some(Scrub {
                            index: i,
                            owner,
                            start: self.cursor.context("Missing cursor")?[0],
                            text: None,
                            amount: 0,
                        });
                    }
                    _ => {
                        if let Some(b) = v.flag() {
                            let next = v.mixed() || !b;
                            return self
                                .commit_property(scene, i, owner, &next.to_string())
                                .map(Into::into);
                        }
                        s.control = Some(Panel::new(
                            i,
                            ins,
                            scene,
                            meshes,
                            s.layout.inspector.h as f32 / s.layout.scale as f32,
                        )?);
                    }
                }
            }
            Cancel => {
                self.studio.state.control = None;
                self.studio.state.scrub = None;
            }
            Filter => {
                let panel = self
                    .studio
                    .state
                    .control
                    .as_mut()
                    .context("Missing picker")?;
                if let Body::Choices(c) = &mut panel.body {
                    c.editing = true;
                }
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
                    (Select(i), Body::Choices(c)) => {
                        c.selected = c
                            .visible
                            .iter()
                            .position(|&j| j == i)
                            .context("Invalid selection")?;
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
                let result = panel
                    .text()
                    .and_then(|text| self.commit_property(scene, panel.index, panel.owner, &text));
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
        text: Option<&str>,
        mods: Mods,
    ) -> Result<Request> {
        use KeyCode::*;
        let s = &mut self.studio.state;
        s.dirty = true;
        let Some(panel) = s.control.as_mut() else {
            return if key == Escape {
                self.control(scene, Control::Cancel)
            } else {
                Ok(Request::Handled)
            };
        };
        let op = match &mut panel.body {
            Body::Choices(c) if key == KeyI && !c.editing => Control::Type(panel.index),
            Body::Choices(c) => match c.key(key, text, mods)? {
                Some(op) => op,
                None => return Ok(Request::Handled),
            },
            Body::Tint {
                picker,
                rgb,
                intensity,
                present,
                optional,
            } => match key {
                Escape => Control::Cancel,
                KeyI => Control::Type(panel.index),
                Enter | NumpadEnter | Space => Control::Accept,
                Backspace | Delete if *optional => Control::Clear,
                _ => {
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
                    return Ok(Request::Handled);
                }
            },
        };
        self.control(scene, op)
    }
}
