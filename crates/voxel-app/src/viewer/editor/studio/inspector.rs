use super::{
    draw::*,
    icons::{self, Icon},
    Action, Focus, Prompt, State,
};
use anyhow::{ensure, Context, Result};
use glam::EulerRot;
use std::collections::HashSet;
use voxel_scene::{
    file::{raw, raw_of},
    kinds::{Rot, Transform},
    Change, FieldHint, Id, ReparentMode, Scene, Target,
};

const TOP: f32 = 128.;
const ROW: f32 = 31.;

#[derive(Clone)]
enum Property {
    Name,
    Parent,
    Axis(usize),
    Turn(usize),
    Scale,
    Field(String, String),
    Element(String, String, usize),
}

#[derive(Clone)]
pub(super) struct Value {
    pub label: String,
    pub text: String,
    pub row: usize,
    overridden: bool,
    property: Property,
    pub(super) hint: Option<FieldHint>,
}
impl Property {
    fn field(&self) -> Option<(&str, &str)> {
        Some(match self {
            Property::Axis(_) => ("Transform", "at"),
            Property::Turn(_) => ("Transform", "rot"),
            Property::Scale => ("Transform", "scale"),
            Property::Field(k, f) | Property::Element(k, f, _) => (k.as_str(), f.as_str()),
            _ => return None,
        })
    }
    fn overridden(&self, change: &voxel_scene::OverRec) -> bool {
        match self {
            Self::Name => change.name.is_some(),
            Self::Parent => change.parent.is_some(),
            _ => self.field().is_some_and(|(part, field)| {
                change
                    .parts
                    .get(part)
                    .is_some_and(|fields| fields.get(field).is_some())
            }),
        }
    }
}
impl Value {
    pub(super) fn is_patrol(&self) -> bool {
        matches!(&self.property, Property::Field(kind, field) if kind == "Formation" && field == "patrol")
    }
    pub(super) fn is_component_field(&self) -> bool {
        matches!(self.property, Property::Field(..) | Property::Element(..))
    }
}
enum Row {
    Section(String),
    Camera(bool),
    Axes(usize, String, &'static [&'static str]),
    Single(usize),
}

#[derive(Default)]
pub(super) struct Inspector {
    owner: Option<Id>,
    pub(super) overrides: bool,
    pub(super) linked: bool,
    revision: Option<u64>,
    layer: usize,
    collapsed: HashSet<String>,
    rows: Vec<Row>,
    values: Vec<Value>,
    pub cursor: usize,
    offset: usize,
    page: usize,
}

fn angles(rot: Rot) -> [f32; 3] {
    if let Rot::Quat(..) = rot {
        let (a, b, c) = rot.quat().to_euler(EulerRot::YZX);
        [-a.to_degrees(), b.to_degrees(), c.to_degrees()]
    } else {
        let (a, b) = rot.yaw_pitch();
        [a, b, 0.]
    }
}
/// Round rather than silently clipping significant digits. The expanded
/// field and command line retain the authored precision, even at planet scale.
fn compact_number(value: f64, columns: usize) -> String {
    let exact = value.to_string();
    if exact.len() <= columns {
        return exact;
    }
    for decimals in (0..=columns.min(8)).rev() {
        let rounded = format!("{value:.decimals$}");
        if rounded.len() <= columns && rounded.parse::<f64>().is_ok_and(|v| v != 0. || value == 0.)
        {
            return rounded;
        }
    }
    for decimals in (0..=columns.min(8)).rev() {
        let exp = format!("{value:.decimals$e}");
        if exp.len() <= columns {
            return exp;
        }
    }
    "…".into()
}

fn decimal(v: f64) -> String {
    if v == 0. {
        return "0".into();
    }
    v.to_string()
}

// Components are serialized as a RON tuple or a list. Preserve all
// untouched numbers literally, including high precision or exponent notation.
fn components(text: &str) -> Option<Vec<&str>> {
    let body = text
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .or_else(|| text.strip_prefix('[').and_then(|s| s.strip_suffix(']')))?;
    let values: Vec<_> = body
        .trim_end()
        .trim_end_matches(',')
        .split(',')
        .map(str::trim)
        .collect();
    ((2..=4).contains(&values.len())
        && values
            .iter()
            .all(|v| v.parse::<f64>().is_ok_and(f64::is_finite)))
    .then_some(values)
}

impl Inspector {
    fn add(&mut self, property: Property, label: &str, text: String) {
        self.values.push(Value {
            label: label.to_owned(),
            text,
            row: self.rows.len(),
            overridden: false,
            hint: match property {
                Property::Axis(_) => Some(FieldHint::Number {
                    unit: "m",
                    step: 0.0625,
                    min: -f64::MAX,
                    max: f64::MAX,
                }),
                Property::Turn(_) => Some(FieldHint::Number {
                    unit: "deg",
                    step: 1.,
                    min: -(f32::MAX as f64),
                    max: f32::MAX as f64,
                }),
                Property::Scale => Some(FieldHint::Number {
                    unit: "x",
                    step: 0.01,
                    min: 0.0001,
                    max: f32::MAX as f64,
                }),
                _ => None,
            },
            property,
        });
    }
    fn single(&mut self, property: Property, label: &str, text: String) {
        self.add(property, label, text);
        self.rows.push(Row::Single(self.values.len() - 1));
    }
    fn section(&mut self, name: &str) -> bool {
        self.rows.push(Row::Section(name.into()));
        !self.collapsed.contains(name)
    }
    pub(super) fn has_camera(&self) -> bool {
        self.rows
            .iter()
            .any(|row| matches!(row,Row::Section(kind) if kind=="View"))
    }
    pub fn update(&mut self, scene: &Scene, id: Option<Id>, height: f32) {
        self.page = (((height - TOP - 63.) / ROW).floor() as usize).max(1);
        self.scroll(0);
        if id == self.owner
            && self.revision == Some(scene.inspection_revision())
            && self.layer == scene.stack().target()
        {
            return;
        }
        if id != self.owner {
            self.cursor = 0;
            self.offset = 0;
        }
        self.owner = id;
        self.revision = Some(scene.inspection_revision());
        self.layer = scene.stack().target();
        self.values.clear();
        self.rows.clear();
        self.overrides = false;
        self.linked = false;
        let Some(row) = id.and_then(|id| scene.row_of(id)) else {
            return;
        };
        let rec = &scene.stage().entities()[row];
        self.linked = rec.from.is_some() || scene.stage().template_member(row).is_some();
        let target = Target::Entity(rec.id.clone());
        self.single(Property::Name, "Name", rec.name.clone());
        self.single(
            Property::Parent,
            "Parent",
            rec.parent.as_ref().map_or(String::new(), |p| p.0.clone()),
        );
        if let Some(pose) = rec
            .parts
            .get("Transform")
            .and_then(|p| p.to::<Transform>().ok())
        {
            if self.section("Transform") {
                let start = self.values.len();
                for (i, key) in ["X", "Y", "Z"].iter().enumerate() {
                    self.add(Property::Axis(i), key, decimal(pose.at[i]));
                }
                self.rows
                    .push(Row::Axes(start, "Position".into(), &["X", "Y", "Z"]));
                let turn = angles(pose.rot);
                for (i, key) in ["Yaw", "Pitch", "Roll"].iter().enumerate() {
                    self.add(Property::Turn(i), key, turn[i].to_string());
                }
                self.rows
                    .push(Row::Axes(start + 3, "Rotation".into(), &["Y", "P", "R"]));
                self.single(Property::Scale, "Scale", pose.scale.to_string());
            }
        }
        for (kind, _) in &rec.parts.0 {
            if kind == "Spawn" && rec.parts.get("View").is_some() {
                continue;
            }
            if kind == "Transform" || !self.section(kind) {
                continue;
            }
            if kind == "View" {
                self.rows
                    .push(Row::Camera(rec.parts.get("Spawn").is_some()));
            }
            if let Some(fields) = scene.get(&target, kind) {
                for (key, v) in &fields.0 {
                    let hint = scene
                        .registry()
                        .part_kind(kind)
                        .and_then(|k| k.control(key));
                    if let Some(FieldHint::Vector {
                        axes,
                        unit,
                        step,
                        min,
                        max,
                    }) = hint
                    {
                        if let Some(values) =
                            components(v.get_ron()).filter(|v| v.len() == axes.len())
                        {
                            let start = self.values.len();
                            for (axis, n) in values.into_iter().enumerate() {
                                self.add(
                                    Property::Element(kind.clone(), key.clone(), axis),
                                    &format!("{key}.{}", axes[axis]),
                                    n.into(),
                                );
                                self.values.last_mut().unwrap().hint = Some(FieldHint::Number {
                                    unit,
                                    step,
                                    min,
                                    max,
                                });
                            }
                            self.rows.push(Row::Axes(start, key.clone(), axes));
                            continue;
                        }
                    }
                    self.single(
                        Property::Field(kind.clone(), key.clone()),
                        key,
                        v.get_ron().to_owned(),
                    );
                    self.values.last_mut().unwrap().hint = hint;
                }
            }
        }
        if let Some(change) = scene.stack().layers()[self.layer]
            .over
            .entities
            .get(&rec.id.0)
        {
            self.overrides = true;
            for v in &mut self.values {
                v.overridden = v.property.overridden(change);
            }
        }
        self.cursor = self.cursor.min(self.values.len().saturating_sub(1));
        self.scroll(0);
    }

    pub(super) fn top(&self, index: usize) -> Option<f32> {
        let row = self.get(index)?.row.checked_sub(self.offset)?;
        (row < self.page).then_some(TOP + row as f32 * ROW)
    }
    pub(super) fn reset(&self, scene: &Scene, index: usize) -> Result<Change> {
        let id = self.owner.context("Select an entity")?;
        ensure!(
            self.edit_target() == Some((id, scene.inspection_revision(), scene.stack().target())),
            "Scene changed during edit"
        );
        let rec = &scene.stage().entities()[scene.row_of(id).context("Selection removed")?];
        let v = self.get(index).context("Select a field")?;
        let (kind, key) = v.property.field().context("Choose a component field")?;
        let value = if v.overridden {
            None
        } else {
            let fields = scene
                .registry()
                .part_kind(kind)
                .and_then(|k| k.blank())
                .context("This field has no default")?;
            let reset = fields
                .0
                .into_iter()
                .find(|(name, _)| name == key)
                .context("This field has no default")?
                .1;
            ensure!(
                scene
                    .get(&Target::Entity(rec.id.clone()), kind)
                    .and_then(|f| f.get(key).map(|a| a.get_ron() != reset.get_ron()))
                    .unwrap_or(false),
                "Already at the default"
            );
            Some(reset)
        };
        Ok(Change::Set {
            target: Target::Entity(rec.id.clone()),
            kind: kind.into(),
            field: key.into(),
            value,
        })
    }
    pub fn edit_target(&self) -> Option<(Id, u64, usize)> {
        Some((self.owner?, self.revision?, self.layer))
    }
    pub fn get(&self, index: usize) -> Option<&Value> {
        self.values.get(index)
    }
    pub fn toggle(&mut self, row: usize) {
        if let Some(Row::Section(k)) = self.rows.get(row) {
            if !self.collapsed.remove(k) {
                self.collapsed.insert(k.clone());
            }
            self.revision = None;
        }
    }
    pub fn step(&mut self, delta: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(delta)
            .min(self.values.len().saturating_sub(1));
        if let Some(v) = self.values.get(self.cursor) {
            self.offset = self
                .offset
                .clamp((v.row + 1).saturating_sub(self.page), v.row);
        }
    }
    pub fn scroll(&mut self, delta: isize) {
        self.offset = self
            .offset
            .saturating_add_signed(delta)
            .min(self.rows.len().saturating_sub(self.page));
    }

    pub fn change(&self, scene: &Scene, index: usize, text: &str) -> Result<Option<Change>> {
        let id = self.owner.context("Select an entity")?;
        ensure!(
            self.revision == Some(scene.inspection_revision())
                && self.layer == scene.stack().target(),
            "Scene changed during edit"
        );
        let record =
            &scene.stage().entities()[scene.row_of(id).context("Selection was removed")?];
        let prop = self.get(index).context("Select a field")?;
        if text == prop.text {
            return Ok(None);
        }
        let target = Target::Entity(record.id.clone());
        let set = |kind: &str, key: &str, value| Change::Set {
            target: target.clone(),
            kind: kind.into(),
            field: key.into(),
            value: Some(value),
        };
        let value = text.trim();
        let pose = || {
            record
                .parts
                .get("Transform")
                .context("No transform")?
                .to::<Transform>()
        };
        let parse = || -> Result<f64> {
            let n = value.parse::<f64>().context("Enter a number")?;
            ensure!(n.is_finite(), "Enter a finite number");
            Ok(n)
        };
        Ok(Some(match &prop.property {
            Property::Name => Change::Rename {
                id: record.id.clone(),
                name: text.into(),
            },
            Property::Parent => {
                let p = if matches!(value, "" | "/") {
                    None
                } else {
                    Some(super::input::resolve_entity(scene, value)?)
                };
                scene.reparent_branch(id, p, ReparentMode::KeepWorld)?
            }
            Property::Axis(i) => {
                let mut at = pose()?.at;
                at[*i] = parse()?;
                set("Transform", "at", raw_of(&at)?)
            }
            Property::Turn(i) => {
                let mut a = angles(pose()?.rot);
                a[*i] = parse()? as f32;
                ensure!(a[*i].is_finite(), "Rotation out of range");
                let r = super::super::assets::rotation(a);
                set("Transform", "rot", raw_of(&r)?)
            }
            Property::Scale => {
                let s = parse()? as f32;
                ensure!(s > 0. && s.is_finite(), "Scale must be positive");
                set("Transform", "scale", raw_of(&s)?)
            }
            Property::Element(kind, key, axis) => {
                let original = scene.get(&target, kind).context("Missing component")?;
                let original = original.get(key).context("Missing vector")?.get_ron();
                let mut parts = components(original).context("Expected a numeric tuple")?;
                let n = value.parse::<f64>().context("Enter a number")?;
                ensure!(n.is_finite(), "Enter a finite number");
                if let Some(FieldHint::Number { min, max, .. }) = prop.hint {
                    ensure!((min..=max).contains(&n), "Outside numeric range");
                }
                *parts.get_mut(*axis).context("Vector length changed")? = value;
                let tuple = parts.join(", ");
                set(
                    kind,
                    key,
                    raw(&if original.starts_with('[') {
                        format!("[{tuple}]")
                    } else {
                        format!("({tuple})")
                    })?,
                )
            }
            Property::Field(kind, key) => {
                if matches!(prop.hint, Some(FieldHint::Color | FieldHint::OptionalColor))
                    && value.starts_with('#')
                {
                    let rgb = super::color::parse(value)?;
                    let raw = if matches!(prop.hint, Some(FieldHint::OptionalColor)) {
                        raw_of(&Some(rgb))?
                    } else {
                        raw_of(&rgb)?
                    };
                    set(kind, key, raw)
                } else if let Some(change) =
                    super::super::hierarchy::field_change(kind, key, record.id.clone(), value)?
                {
                    change
                } else {
                    let v = if prop.text.starts_with('"') && !value.starts_with('"') {
                        raw_of(&text)?
                    } else {
                        raw(value)?
                    };
                    set(kind, key, v)
                }
            }
        }))
    }
}

fn value(
    ui: &mut Ui,
    state: &State,
    index: usize,
    x: f32,
    y: f32,
    w: f32,
    prefix: Option<(Color, &str)>,
) {
    let Some(v) = state.inspector.get(index) else {
        return;
    };
    let prompt = Prompt::Value(index);
    let hot = ui.target(x, y, w, 25., v.action(index, true));
    let focus = state.focus == Focus::Inspector && state.inspector.cursor == index;
    let editing = state.editing(prompt);
    ui.box_at(
        x,
        y,
        w,
        25.,
        if editing {
            BASE
        } else if focus {
            ACTIVE
        } else if hot {
            HOVER
        } else {
            BASE
        },
    );
    if v.overridden {
        ui.box_at(x + 2., y + 24., w - 4., 1., GOLD);
    }
    if focus || editing {
        ui.box_at(x, y, 2., 25., ACCENT);
        if editing {
            ui.box_at(x, y + 24., w, 1., ACCENT);
        }
    }
    let pad = if let Some((c, name)) = prefix {
        ui.label(x + 6., y + 12., 18., Mono, 13., name, c);
        18.
    } else {
        7.
    };
    if editing {
        ui.editor_text(x + pad, y + 12., w - pad - 4., state, 15.);
    } else {
        if v.is_patrol() {
            ui.label(
                x + pad,
                y + 12.,
                w - pad - 4.,
                Mono,
                15.,
                if v.text == "[]" {
                    "+ draw route"
                } else {
                    "edit route  >"
                },
                ACCENT,
            );
            return;
        }
        if let Some(flag) = v.flag() {
            ui.label(
                x + pad,
                y + 12.,
                w - pad - 3.,
                Mono,
                15.,
                if flag { "[x] true" } else { "[ ] false" },
                if flag { ACCENT } else { MUTED },
            );
            return;
        }
        if matches!(v.hint, Some(FieldHint::Color | FieldHint::OptionalColor)) {
            let rgb = v.color();
            let sw = rgb.map(super::color::display).unwrap_or(EDGE);
            ui.box_at(x + pad, y + 4., 31., 17., sw);
            let label = rgb.map(super::color::hex).unwrap_or("none".into());
            ui.label(
                x + pad + 39.,
                y + 12.,
                w - pad - 43.,
                Mono,
                15.,
                &label,
                TEXT,
            );
            return;
        }
        let right = match v.hint {
            Some(FieldHint::Choices(_) | FieldHint::Definition(_) | FieldHint::Options(_)) => {
                ui.icon(Icon::Down, x + w - 13., y + 12., 13., MUTED);
                25.
            }
            Some(FieldHint::Number { unit, .. }) if w > 107. && !unit.is_empty() => {
                let space = ui.width(Mono, 13., unit) + 9.;
                ui.label(x + w - space, y + 12., space, Mono, 13., unit, DIM);
                space
            }
            _ => 4.,
        };
        let available = w - pad - right;
        let rounded;
        if let Some(draft) = state.scrub.as_ref().and_then(|d| d.value(index)) {
            let n = (available / ui.width(Mono, 15., "0")).floor() as usize;
            let num = draft.parse::<f64>().unwrap_or_default();
            ui.label(
                x + pad,
                y + 12.,
                available,
                Mono,
                15.,
                &compact_number(num, n),
                ACCENT,
            );
            return;
        }
        let shown = match &v.property {
            Property::Axis(_) | Property::Turn(_) | Property::Scale | Property::Element(..) => {
                let cell = ui.width(Mono, 15., "0");
                let n = (available / cell).floor() as usize;
                rounded = v.text.parse::<f64>().ok().map(|v| compact_number(v, n));
                rounded.as_deref().unwrap_or(&v.text)
            }
            Property::Name if v.text.is_empty() => "<entity id>",
            Property::Parent if v.text.is_empty() => "<root>",
            _ if matches!(v.hint, Some(FieldHint::Options(_))) && v.text == "\"\"" => "<rest pose>",
            _ if matches!(
                v.hint,
                Some(FieldHint::Definition(_) | FieldHint::Options(_))
            ) =>
            {
                v.text.trim_matches('"')
            }
            _ => &v.text,
        };
        ui.label(
            x + pad,
            y + 12.,
            available,
            Mono,
            15.,
            shown,
            if v.text.is_empty() {
                DIM
            } else if v.text.starts_with('"') {
                ACCENT
            } else if v.text.starts_with('(') || v.text.parse::<f64>().is_ok() {
                GOLD
            } else if matches!(v.text.as_str(), "true" | "false") {
                PURPLE
            } else {
                TEXT
            },
        );
    }
}

pub(super) fn draw(ui: &mut Ui, state: &State, scene: &Scene, selected: Option<Id>, count: usize) {
    let inspection = &state.inspector;
    let w = ui.w;
    let focus = state.focus == Focus::Inspector;
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Inspector));
    ui.bar(focus);
    ui.box_at(0., 0., 1., ui.h, EDGE);
    if count > 1 {
        ui.pane(
            focus,
            "^3",
            Icon::Tune,
            &format!("active / {count} selected"),
            w - 10.,
        );
    } else {
        ui.pane(focus, "^3", Icon::Tune, "inspector", w - 10.);
    }
    let Some(row) = selected.and_then(|id| scene.row_of(id)) else {
        ui.icon(Icon::Frame, w * 0.5, 154., 35., DIM);
        ui.center(8., 204., w - 16., Mono, 19., "No selection", TEXT);
        ui.center(
            8.,
            233.,
            w - 16.,
            Mono,
            15.,
            "Select a row or click in the scene",
            MUTED,
        );
        return;
    };
    let stage = scene.stage();
    let rec = &stage.entities()[row];
    let name = if rec.name.is_empty() {
        &rec.id.0
    } else {
        &rec.name
    };
    let icon = if rec.from.is_some() {
        Icon::Layers
    } else {
        icons::entity(rec)
    };
    ui.icon(icon, 30., 74., 24., ACCENT);
    ui.label(55., 64., w - 110., Bold, 18., name, WHITE);
    let source = if state.inspector.linked {
        let outer = stage
            .template_member(row)
            .and_then(|m| stage.entity(&m.instance.0))
            .unwrap_or(rec);
        let name = outer.from.as_deref().unwrap_or("prefab");
        if w >= 306. && !state.inspector.overrides {
            format!("overrides / {name}")
        } else {
            "overrides".into()
        }
    } else {
        stage
            .defined_in(row)
            .0
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    let (x, color) = if state.inspector.linked {
        let limit = if state.inspector.overrides {
            w - 180.
        } else {
            w - 108.
        };
        let hot = ui.target(
            51.,
            76.,
            limit,
            22.,
            Action::Prefab(super::prefab::Control::Open),
        );
        let color = if hot {
            WHITE
        } else if state.prefab().is_some() {
            ACCENT
        } else {
            BLUE
        };
        ui.icon(Icon::Link, 62., 87., 15., color);
        (76., color)
    } else {
        (55., MUTED)
    };
    if state.inspector.overrides {
        let hot = ui.target(w - 124., 77., 74., 21., Action::Revert);
        ui.label(
            w - 121.,
            87.,
            70.,
            Mono,
            13.,
            ":revert",
            if hot { WHITE } else { GOLD },
        );
        ui.label(x, 87., w - 129. - x, Mono, 13., &source, color);
    } else {
        ui.label(x, 87., w - 53. - x, Mono, 13., &source, color);
    }
    let enabled = !rec.off;
    let hot = ui.target(w - 48., 55., 38., 40., Action::Enabled);
    ui.label(
        w - 40.,
        74.,
        36.,
        Bold,
        16.,
        if enabled { "[x]" } else { "[ ]" },
        if hot {
            WHITE
        } else if enabled {
            ACCENT
        } else {
            DIM
        },
    );
    ui.box_at(15., 112., w - 30., 1., EDGE);
    let side = (w * 0.30).min(124.);
    for (i, line) in inspection
        .rows
        .iter()
        .enumerate()
        .skip(inspection.offset)
        .take(inspection.page)
    {
        let y = TOP + (i - inspection.offset) as f32 * ROW;
        match line {
            Row::Camera(start) => super::cameras::buttons(ui, y, *start, state.preview == selected),
            Row::Section(kind) => {
                let hot = ui.target(6., y, w - 12., 28., Action::Toggle(i));
                ui.box_at(1., y, w - 1., 27., if hot { HOVER } else { BAR });
                let expanded = !inspection.collapsed.contains(kind);
                ui.icon(
                    if expanded { Icon::Down } else { Icon::Chevron },
                    21.,
                    y + 13.,
                    14.,
                    MUTED,
                );
                ui.label(38., y + 13., w - 104., Bold, 16., kind, BLUE);
                if kind == "Transform" {
                    ui.label(w - 64., y + 13., 50., Mono, 13., "local", MUTED);
                } else if kind == "View" {
                    let hot = ui.target(
                        w - 112.,
                        y,
                        78.,
                        27.,
                        Action::Camera(super::cameras::Command::Pilot),
                    );
                    let active = state.preview == selected;
                    ui.icon(
                        Icon::Eye,
                        w - 96.,
                        y + 13.,
                        14.,
                        if hot || active { ACCENT } else { TEXT },
                    );
                    ui.label(
                        w - 82.,
                        y + 13.,
                        46.,
                        Mono,
                        15.,
                        if active { "Exit" } else { "Pilot" },
                        MUTED,
                    );
                }
                if kind != "Transform" {
                    ui.small_button(
                        w - 19.,
                        y + 13.,
                        Icon::Close,
                        Action::RemovePart(kind.clone()),
                    );
                }
            }
            Row::Axes(first, title, axes) => {
                ui.label(15., y + 12., side - 16., Mono, 15., title, MUTED);
                let width = (w - side - 11.) / axes.len() as f32;
                for (axis, name) in axes.iter().enumerate() {
                    let tint = match *name {
                        "X" => RED,
                        "Y" if axes[0] == "X" => ACCENT,
                        "Z" => BLUE,
                        _ => [RED, ACCENT, BLUE, GOLD][axis],
                    };
                    value(
                        ui,
                        state,
                        first + axis,
                        side + axis as f32 * width,
                        y,
                        width - 4.,
                        Some((tint, name)),
                    );
                }
            }
            Row::Single(index) => {
                let v = &inspection.values[*index];
                ui.label(15., y + 12., side - 19., Mono, 15., &v.label, MUTED);
                value(ui, state, *index, side, y, w - side - 15., None);
            }
        }
    }
    ui.scroll(
        TOP,
        ui.h - TOP - 60.,
        inspection.offset,
        inspection.rows.len(),
        inspection.page,
    );
    ui.box_at(0., ui.h - 55., w, 55., RAIL);
    ui.box_at(15., ui.h - 55., w - 30., 1., EDGE);
    let y = ui.h - 28.;
    let hot = ui.target(15., y - 15., w - 108., 30., Action::AddPart);
    ui.box_at(
        15.,
        y - 15.,
        w - 108.,
        30.,
        if hot { ACTIVE } else { HOVER },
    );
    ui.icon(Icon::Add, 32., y, 15., ACCENT);
    ui.label(47., y, w - 144., Mono, 16., "add component", TEXT);
    ui.small_button(w - 64., y, Icon::Duplicate, Action::Duplicate);
    ui.small_button(w - 27., y, Icon::Trash, Action::Delete);
}
