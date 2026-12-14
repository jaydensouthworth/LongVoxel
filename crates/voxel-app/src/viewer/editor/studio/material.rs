//! Drafts are local to the inspector. A color drag never restages the
//! scene. Applying the draft adds exactly one undo entry after success.
use super::{
    color::{self, Axis, Bounds, Picker},
    draw::*,
    icons::Icon,
    Action, Editor, Filter, Focus, Input, Layout, Prompt, Request, State,
};
use anyhow::{bail, ensure, Context, Result};
use voxel_scene::{
    kinds::{Look, MaterialDef},
    Cost, Scene,
};
use winit::keyboard::{KeyCode, ModifiersState as Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    New,
    Edit(usize),
    Copy,
    Apply(bool),
    Close,
    Pick(Axis),
    Cycle(Field, i8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Name,
    Color,
    Rgb,
    Surface,
    Emission,
    Vary,
    Drift,
    Absorb,
    Reflect,
    Waves,
    Sway,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Color => "sRGB",
            Self::Rgb => "linear",
            Self::Surface => "surface",
            Self::Emission => "emission",
            Self::Vary => "variation",
            Self::Drift => "drift",
            Self::Sway => "wind",
            Self::Absorb => "absorb/m",
            Self::Reflect => "f0",
            Self::Waves => "waves",
        }
    }
    fn cycle(self) -> bool {
        matches!(self, Self::Surface | Self::Sway)
    }
    fn adjust(self) -> bool {
        self.cycle()
            || matches!(
                self,
                Self::Emission | Self::Vary | Self::Drift | Self::Reflect | Self::Waves
            )
    }
}

pub(super) struct Draft {
    name: String,
    original: Option<MaterialDef>,
    value: MaterialDef,
    picker: Picker,
    cursor: usize,
    paint: bool,
    // Retain parameters when cycling past the clear surface.
    clear: ([f32; 3], f32),
    waves: f32,
    opaque: (f32, f32),
}

fn triple(v: [f32; 3]) -> String {
    let [r, g, b] = v;
    format!("{r} {g} {b}")
}
fn parse3(text: &str) -> Result<[f32; 3]> {
    let v: Vec<f32> = text
        .trim_matches(['(', ')', '[', ']'])
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|v| !v.is_empty())
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()?;
    ensure!(
        v.len() == 3 && v.iter().all(|v| v.is_finite() && *v >= 0.),
        "Enter three nonnegative values"
    );
    Ok([v[0], v[1], v[2]])
}

impl Draft {
    fn new(name: String, def: MaterialDef, create: bool) -> Self {
        let m = def.material();
        Self {
            name,
            original: (!create).then(|| def.clone()),
            picker: Picker::new(m.albedo),
            cursor: 0,
            paint: false,
            waves: m.waves,
            clear: if m.transparent {
                (m.absorb, m.f0)
            } else {
                ([0.24, 0.08, 0.03], 0.02)
            },
            opaque: if m.transparent {
                (0.08, 0.)
            } else {
                (m.variation, m.macro_variation)
            },
            value: def,
        }
    }
    fn changed(&self) -> bool {
        self.original.as_ref() != Some(&self.value)
    }
    fn fields(&self) -> &[Field] {
        use Field::*;
        let start = usize::from(self.original.is_some());
        let fields: &'static [Field] = if matches!(self.value.look, Look::Clear { .. }) {
            &[Name, Color, Rgb, Surface, Emission, Absorb, Reflect, Waves, Sway]
        } else {
            &[Name, Color, Rgb, Surface, Emission, Vary, Drift, Sway]
        };
        &fields[start..]
    }
    fn active(&self) -> Field {
        self.fields()[self.cursor]
    }
    pub(super) fn step(&mut self, d: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(d)
            .min(self.fields().len() - 1);
    }
    fn text(&self, field: Field) -> String {
        let m = self.value.material();
        match field {
            Field::Name => self.name.clone(),
            Field::Color => color::hex(m.albedo),
            Field::Rgb => triple(m.albedo),
            Field::Surface => match self.value.look {
                Look::Solid { .. } => "solid",
                Look::Hard { .. } => "hard",
                Look::Planar { .. } => "planar",
                Look::Foliage { .. } => "foliage",
                Look::Clear { .. } => "clear",
            }
            .into(),
            Field::Emission => m.emission.to_string(),
            Field::Vary => self.opaque.0.to_string(),
            Field::Drift => self.opaque.1.to_string(),
            Field::Absorb => triple(self.clear.0),
            Field::Reflect => self.clear.1.to_string(),
            Field::Waves => self.waves.to_string(),
            Field::Sway => if self.value.sways { "on" } else { "off" }.into(),
        }
    }
    fn surface(&self) -> i8 {
        match self.value.look {
            Look::Hard { .. } => 0,
            Look::Solid { .. } => 1,
            Look::Foliage { .. } => 2,
            Look::Clear { .. } => 3,
            Look::Planar { .. } => 4,
        }
    }
    fn refresh(&mut self, i: i8, albedo: [f32; 3]) {
        let (vary, drift) = self.opaque;
        let (absorb, f0) = self.clear;
        self.value.look = match i.rem_euclid(5) {
            0 => Look::Hard {
                albedo,
                vary,
                drift,
            },
            1 => Look::Solid {
                albedo,
                vary,
                drift,
            },
            2 => Look::Foliage {
                albedo,
                vary,
                drift,
            },
            4 => Look::Planar {
                albedo,
                vary,
                drift,
                contour: matches!(self.value.look, Look::Planar { contour: true, .. }),
            },
            _ => Look::Clear {
                scatter: albedo,
                absorb,
                f0,
                waves: self.waves,
            },
        };
    }
    fn cursor_to(&mut self, field: Field) -> Result<()> {
        self.cursor = self
            .fields()
            .iter()
            .position(|f| *f == field)
            .context("Field no longer visible")?;
        Ok(())
    }
    fn cycle(&mut self, field: Field, amount: i8) -> Result<()> {
        self.cursor_to(field)?;
        let d = amount as f32;
        let mut i = self.surface();
        match field {
            Field::Surface => i += amount,
            Field::Sway => self.value.sways = !self.value.sways,
            Field::Emission => self.value.emission = (self.value.emission + 0.1 * d).max(0.),
            Field::Vary => self.opaque.0 = (self.opaque.0 + 0.01 * d).clamp(0., 1.),
            Field::Drift => self.opaque.1 = (self.opaque.1 + 0.01 * d).clamp(0., 1.),
            Field::Reflect => self.clear.1 = (self.clear.1 + 0.01 * d).clamp(0., 1.),
            Field::Waves => self.waves = (self.waves + 0.01 * d).clamp(0., 1.),
            _ => return Ok(()),
        }
        self.refresh(i, self.value.material().albedo);
        Ok(())
    }
    pub(super) fn prompt(&mut self, field: Field) -> Result<Input> {
        self.cursor_to(field)?;
        Ok(Input::new(Prompt::Material(field), self.text(field), true))
    }
    pub(super) fn enter(&mut self, field: Field, text: &str) -> Result<()> {
        self.cursor_to(field)?;
        let mut rgb = self.value.material().albedo;
        let text = text.trim();
        let scalar = |unit: bool| -> Result<f32> {
            let v = text.parse::<f32>().context("Enter a number")?;
            ensure!(v.is_finite() && v >= 0., "Use a finite, nonnegative value");
            ensure!(!unit || v <= 1., "Use a value in 0..1");
            Ok(v)
        };
        match field {
            Field::Name => {
                ensure!(!text.is_empty(), "A name is required");
                self.name = text.into();
            }
            Field::Color => rgb = color::parse(text)?,
            Field::Rgb => {
                rgb = parse3(text)?;
                ensure!(
                    rgb.iter().all(|v| *v <= 1.),
                    "Linear RGB channels must be in 0..1"
                );
            }
            Field::Emission => self.value.emission = scalar(false)?,
            Field::Vary => self.opaque.0 = scalar(true)?,
            Field::Drift => self.opaque.1 = scalar(true)?,
            Field::Absorb => self.clear.0 = parse3(text)?,
            Field::Reflect => self.clear.1 = scalar(true)?,
            Field::Waves => self.waves = scalar(true)?,
            _ => bail!("Use h and l to cycle"),
        }
        if matches!(field, Field::Color | Field::Rgb) {
            self.picker.sync(rgb);
        }
        self.refresh(self.surface(), rgb);
        Ok(())
    }
    fn bounds(w: f32, h: f32) -> Bounds {
        Bounds {
            x: 14.,
            y: 86.,
            w: (w - 28.).max(1.),
            h: (h - 442.).clamp(38., 182.),
        }
    }
    pub(super) fn motion(&mut self, layout: Layout, p: [f64; 2]) -> bool {
        let r = layout.inspector;
        let x = ((p[0] - r.x as f64) / layout.scale) as f32;
        let y = ((p[1] - r.y as f64) / layout.scale) as f32;
        let bounds = Self::bounds(
            r.w as f32 / layout.scale as f32,
            r.h as f32 / layout.scale as f32,
        );
        let Some(rgb) = self.picker.point(bounds, [x, y]) else {
            return false;
        };
        self.refresh(self.surface(), rgb);
        true
    }
    pub(super) fn release(&mut self) {
        self.picker.drag = None;
    }
}

impl Editor {
    fn draft(&mut self) -> Result<&mut Draft> {
        self.studio
            .state
            .material
            .as_mut()
            .context("Open a material first")
    }
    pub(super) fn start_material(
        &mut self,
        scene: &Scene,
        create: bool,
        name: &str,
    ) -> Result<Request> {
        self.guard_material()?;
        let (name, value) = if create {
            let value = scene.new_material(None)?;
            let name = if name.is_empty() {
                unique(scene, "paint")
            } else {
                name.to_string()
            };
            scene.define_material(&name, &value)?;
            (name, value)
        } else {
            let name = if name.is_empty() {
                self.brush
                    .as_ref()
                    .map(|b| b.material_name())
                    .filter(|m| !m.is_empty())
                    .or_else(|| {
                        self.studio
                            .state
                            .gallery
                            .get()
                            .filter(|(k, _)| *k == Filter::Materials)
                            .map(|(_, n)| n.as_str())
                    })
                    .context("Choose a material or use :editmat name")?
            } else {
                name
            };
            (name.to_string(), scene.material_definition(name)?)
        };
        self.cancel_drag();
        self.cancel_assets();
        self.close_world();
        self.close_brush();
        self.close_browser();
        self.stop_piloting();
        self.focus_dock(Focus::Inspector);
        self.studio.state.material = Some(Draft::new(name, value, create));
        self.status(None);
        Ok(Request::Handled)
    }
    pub(super) fn guard_material(&mut self) -> Result<()> {
        ensure!(
            !self
                .studio
                .state
                .material
                .as_ref()
                .is_some_and(Draft::changed)
                && !self.studio.state.input.as_ref().is_some_and(|i| matches!(
                    i.prompt,
                    Prompt::Material(_)
                ) && i.line.text
                    != i.original),
            "Finish the material first    Ctrl+Enter apply    Esc discard"
        );
        if self.studio.state.material.is_some() {
            self.close_material();
        }
        Ok(())
    }
    fn close_material(&mut self) {
        self.studio.state.material = None;
        self.studio.state.input = None;
        self.studio.state.dirty = true;
        self.status(None);
    }
    pub(in crate::viewer::editor) fn material_applied(&mut self, scene: &Scene) {
        let Some(draft) = self.studio.state.material.take() else {
            return;
        };
        self.close_material();
        let name = draft.name;
        self.studio.state.gallery.reveal_material(&name);
        if draft.paint {
            self.focus_dock(Focus::Viewport);
            if let Err(err) = self.arm_material(scene, &name) {
                self.status(Some(format!("Applied {name}    {err}")));
            }
        } else {
            self.focus_dock(Focus::Assets);
            self.status(Some(format!("Applied {name}    Enter paint    m edit")));
        }
    }
    pub(super) fn material_control(&mut self, scene: &mut Scene, op: Control) -> Result<Request> {
        self.focus_dock(Focus::Inspector);
        self.status(None);
        match op {
            Control::New => {
                self.start_material(scene, true, "")?;
                self.studio.state.input = Some(self.draft()?.prompt(Field::Name)?);
            }
            Control::Edit(i) => {
                self.studio.state.gallery.choose(i);
                let (_, name) = self
                    .studio
                    .state
                    .gallery
                    .get()
                    .cloned()
                    .filter(|(kind, _)| *kind == Filter::Materials)
                    .context("Choose a material")?;
                return self.start_material(scene, false, &name);
            }
            Control::Copy => {
                let src = self.draft()?;
                let name = unique(scene, &src.name);
                let value = MaterialDef {
                    id: scene.new_material(None)?.id,
                    ..src.value.clone()
                };
                self.studio.state.material = Some(Draft::new(name, value, true));
                self.studio.state.input = Some(self.draft()?.prompt(Field::Name)?);
            }
            Control::Close => self.close_material(),
            Control::Cycle(f, n) => self.draft()?.cycle(f, n)?,
            Control::Pick(axis) => {
                let layout = self.studio.state.layout;
                let p = self.cursor.context("Missing cursor")?;
                let draft = self.draft()?;
                draft.cursor_to(Field::Color)?;
                draft.picker.drag = Some(axis);
                draft.motion(layout, p);
            }
            Control::Apply(paint) => {
                let d = self.draft()?;
                d.paint = paint;
                let (change, cost) = if let Some(original) = &d.original {
                    ensure!(
                        scene.material_definition(&d.name)? == *original,
                        "Material changed. Reopen it before editing"
                    );
                    if !d.changed() {
                        self.material_applied(scene);
                        return Ok(Request::Handled);
                    }
                    scene.material_change(&d.name, &d.value)?
                } else {
                    (scene.define_material(&d.name, &d.value)?, Cost::World)
                };
                if cost == Cost::World {
                    self.rebuild_world(scene.plan_world_change(change)?)?;
                } else {
                    self.apply_edit(scene, change)?;
                    self.material_applied(scene);
                    return Ok(Request::Changed);
                }
            }
        }
        Ok(Request::Handled)
    }
    pub(super) fn material_key(
        &mut self,
        scene: &mut Scene,
        key: KeyCode,
        mods: Mods,
        repeat: bool,
    ) -> Result<Request> {
        use KeyCode::*;
        self.focus_dock(Focus::Inspector);
        let d = self.draft()?;
        let f = d.active();
        let op = match key {
            Escape => Control::Close,
            KeyJ | ArrowDown | KeyK | ArrowUp | Tab | Home | End => {
                d.step(match key {
                    Home => isize::MIN,
                    End => isize::MAX,
                    KeyK | ArrowUp => -1,
                    Tab if mods.shift_key() => -1,
                    _ => 1,
                });
                return Ok(Request::Handled);
            }
            KeyH | ArrowLeft | KeyL | ArrowRight if f.adjust() => {
                let n = if mods.shift_key() && !f.cycle() {
                    10
                } else {
                    1
                };
                Control::Cycle(
                    f,
                    if matches!(key, KeyH | ArrowLeft) {
                        -n
                    } else {
                        n
                    },
                )
            }
            _ if repeat => return Ok(Request::Handled),
            Enter | NumpadEnter if mods.control_key() => Control::Apply(false),
            KeyB if mods.control_key() => Control::Apply(true),
            KeyD if mods.control_key() && d.original.is_some() => Control::Copy,
            Enter | NumpadEnter | KeyI | Space if f.cycle() => Control::Cycle(f, 1),
            Enter | NumpadEnter | KeyI => {
                self.studio.state.input = Some(d.prompt(f)?);
                self.status(None);
                return Ok(Request::Handled);
            }
            KeyS if mods.control_key() => {
                bail!("Ctrl+Enter applies the material. Then Ctrl+S saves the scene")
            }
            _ => return Ok(Request::Handled),
        };
        self.material_control(scene, op)
    }
}

fn unique(scene: &Scene, base: &str) -> String {
    (1u32..)
        .map(|i| format!("{base}_{i:02}"))
        .find(|s| scene.materials().id(s).is_none())
        .unwrap()
}

pub(super) fn draw(ui: &mut Ui, state: &State, d: &Draft) {
    let (w, h) = (ui.w, ui.h);
    let focus = state.focus == Focus::Inspector;
    ui.bar(focus);
    ui.pane(
        focus,
        "^3",
        Icon::Grid,
        if d.original.is_some() {
            "material"
        } else {
            "new material"
        },
        w - 65.,
    );
    ui.small_button(w - 22., 20., Icon::Close, Action::Material(Control::Close));
    if d.original.is_some() {
        ui.small_button(
            w - 52.,
            20.,
            Icon::Duplicate,
            Action::Material(Control::Copy),
        );
    }
    ui.box_at(0., 0., 1., h, EDGE);
    ui.label(13., 62., w - 104., Bold, 17., &d.name, WHITE);
    ui.label(
        w - 88.,
        62.,
        76.,
        Mono,
        14.,
        &format!("[{:03}] {}", d.value.id, if d.changed() { "*" } else { "" }),
        if d.changed() { GOLD } else { DIM },
    );
    let bounds = Draft::bounds(w, h);
    d.picker
        .draw(ui, bounds, |axis| Action::Material(Control::Pick(axis)));
    let top = bounds.y + bounds.h + 36.;
    let step = ((h - top - 58.) / d.fields().len() as f32).clamp(22., 33.);
    let x = (w * 0.32).clamp(88., 125.);
    for (i, &f) in d.fields().iter().enumerate() {
        let y = top + step * i as f32;
        let cy = y + step * 0.5;
        let prompt = Prompt::Material(f);
        let editing = state.editing(prompt);
        let active = editing || (focus && d.cursor == i);
        let action = if f.cycle() {
            Action::Material(Control::Cycle(f, 1))
        } else {
            Action::Prompt(prompt)
        };
        let hot = ui.target(7., y, w - 14., step, action);
        if active {
            ui.box_at(5., y + 3., 2., step - 6., ACCENT);
        }
        ui.label(
            13.,
            cy,
            x - 15.,
            Mono,
            14.,
            f.label(),
            if active { ACCENT } else { MUTED },
        );
        ui.box_at(
            x,
            y + 2.,
            w - x - 12.,
            step - 4.,
            if hot {
                HOVER
            } else if active {
                ACTIVE
            } else {
                BASE
            },
        );
        let left = x + 6.;
        let room = w - x - 23.;
        if editing {
            ui.editor_text(left, cy, room, state, 15.);
            continue;
        }
        if f == Field::Color {
            let prev = d.original.as_ref().unwrap_or(&d.value);
            ui.box_at(
                w - 64.,
                y + 5.,
                22.,
                step - 10.,
                color::display(prev.material().albedo),
            );
            ui.box_at(
                w - 42.,
                y + 5.,
                25.,
                step - 10.,
                color::display(d.value.material().albedo),
            );
        }
        let (val, tint) = match f {
            Field::Name | Field::Color => (d.text(f), ACCENT),
            Field::Surface | Field::Sway => (d.text(f), PURPLE),
            Field::Rgb | Field::Absorb => {
                let [r, g, b] = if f == Field::Rgb {
                    d.value.material().albedo
                } else {
                    d.clear.0
                };
                let val = if room > 163. {
                    format!("{r:.3} {g:.3} {b:.3}")
                } else {
                    format!("{r:.2} {g:.2} {b:.2}")
                };
                (val, GOLD)
            }
            _ => {
                let value = d.text(f);
                let text = if value.len() > 8 {
                    format!("{:.4}", value.parse::<f32>().unwrap())
                } else {
                    value
                };
                (text, GOLD)
            }
        };
        let extra = if f.adjust() {
            48.
        } else if f == Field::Color {
            52.
        } else {
            0.
        };
        ui.label(left, cy, room - extra, Mono, 15., &val, tint);
        if f.adjust() {
            for (x, n, t) in [(w - 60., -1, "<"), (w - 36., 1, ">")] {
                let over = ui.target(
                    x,
                    y + 2.,
                    24.,
                    step - 4.,
                    Action::Material(Control::Cycle(f, n)),
                );
                ui.center(x, cy, 24., Mono, 16., t, if over { WHITE } else { DIM });
            }
        }
    }
    let y = top + step * d.fields().len() as f32;
    if h - y > 114. {
        ui.box_at(14., y + 14., w - 28., 1., EDGE);
        ui.label(
            13.,
            y + 34.,
            w - 25.,
            Mono,
            14.,
            "j k  move   h l  adjust   i  edit",
            MUTED,
        );
        let help = if d.original.is_some() {
            "^D  copy       Esc  close"
        } else {
            "Esc  discard draft"
        };
        ui.label(13., y + 56., w - 25., Mono, 14., help, DIM);
    }
    let gap = 6.;
    let split = (w - 24. - gap) * 0.6;
    for (x, width, paint, label) in [
        (
            12.,
            split,
            false,
            if split > 139. {
                "apply  ^Enter"
            } else {
                "apply"
            },
        ),
        (
            12. + split + gap,
            w - 24. - gap - split,
            true,
            if w > 251. { "paint  ^B" } else { "paint" },
        ),
    ] {
        let hot = ui.target(
            x,
            h - 44.,
            width,
            32.,
            Action::Material(Control::Apply(paint)),
        );
        ui.box_at(
            x,
            h - 44.,
            width,
            32.,
            if hot {
                ACCENT
            } else if paint {
                BAR
            } else {
                ACTIVE
            },
        );
        ui.center(
            x,
            h - 28.,
            width,
            Mono,
            15.,
            label,
            if hot {
                BASE
            } else if paint {
                TEXT
            } else {
                ACCENT
            },
        );
    }
}
