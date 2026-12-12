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

mod shared;
pub(super) type EditTarget = (Id, u64, usize, u64);

const TOP: f32 = 128.;
const ROW: f32 = 31.;

#[derive(Clone, PartialEq, Eq, Hash)]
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
    peers: Vec<shared::Peer>,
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
    generation: u64,
    selection: Vec<Id>,
    pub(super) overrides: bool,
    pub(super) linked: bool,
    revision: Option<u64>,
    layer: usize,
    collapsed: HashSet<String>,
    pub(super) query: String,
    search_folds: HashSet<String>,
    restore: Option<Property>,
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
            peers: Vec::new(),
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
        self.shared() || !self.query.trim().is_empty() || !self.collapsed.contains(name)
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
            self.restore = None;
            self.cursor = 0;
            self.offset = 0;
        }
        self.generation = self.generation.wrapping_add(1);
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
        if self.shared() {
            self.collect_peers(scene);
        }
        if self.shared() || !self.query.trim().is_empty() {
            self.filter_fields();
        }
        self.cursor = self.cursor.min(self.values.len().saturating_sub(1));
        if let Some(key) = self.restore.take() {
            if let Some(index) = self.values.iter().position(|v| v.property == key) {
                self.cursor = index;
                self.step(0);
            }
        }
        self.scroll(0);
    }

    pub(super) fn top(&self, index: usize) -> Option<f32> {
        let row = self.get(index)?.row.checked_sub(self.offset)?;
        (row < self.page).then_some(TOP + row as f32 * ROW)
    }
    pub(super) fn reset(&self, scene: &Scene, index: usize) -> Result<Change> {
        self.across(scene, index, |id, v, _, overridden| {
            let rec = &scene.stage().entities()[scene.row_of(id).context("Selection removed")?];
            let (kind, key) = v.property.field().context("Choose a component field")?;
            let value = if overridden {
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
                if !scene
                    .get(&Target::Entity(rec.id.clone()), kind)
                    .and_then(|f| f.get(key).map(|a| a.get_ron() != reset.get_ron()))
                    .unwrap_or(false)
                {
                    return Ok(None);
                }
                Some(reset)
            };
            Ok(Some(Change::Set {
                target: Target::Entity(rec.id.clone()),
                kind: kind.into(),
                field: key.into(),
                value,
            }))
        })?
        .context("Already at the default")
    }
    pub fn edit_target(&self) -> Option<EditTarget> {
        Some((self.owner?, self.revision?, self.layer, self.generation))
    }
    pub fn get(&self, index: usize) -> Option<&Value> {
        self.values.get(index)
    }
    pub fn toggle(&mut self, row: usize) {
        if let Some(Row::Section(k)) = self.rows.get(row) {
            let folds = if self.query.trim().is_empty() {
                &mut self.collapsed
            } else {
                &mut self.search_folds
            };
            if !folds.remove(k) {
                folds.insert(k.clone());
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
        self.across(scene, index, |id, prop, was, _| {
            Self::write_value(scene, id, prop, was, text)
        })
    }
    fn write_value(
        scene: &Scene,
        id: Id,
        prop: &Value,
        was: &str,
        text: &str,
    ) -> Result<Option<Change>> {
        if text == was {
            return Ok(None);
        }
        let record =
            &scene.stage().entities()[scene.row_of(id).context("Selection was removed")?];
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
                    let v = if was.starts_with('"') && !value.starts_with('"') {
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
    if v.any_override() {
        ui.box_at(x + 2., y + 24., w - 4., 1., GOLD);
    }
    if focus || editing {
        ui.box_at(x, y, 2., 25., ACCENT);
        if editing {
            ui.box_at(x, y + 24., w, 1., ACCENT);
        }
    }
    let pad = if let Some((c, name)) = prefix {
        let compact = w < 73.;
        ui.label(
            x + if compact { 4. } else { 6. },
            y + 12.,
            18.,
            Mono,
            13.,
            name,
            c,
        );
        if compact {
            14.
        } else {
            18.
        }
    } else {
        7.
    };
    if editing {
        ui.editor_text(x + pad, y + 12., w - pad - 4., state, 15.);
    } else {
        if v.mixed()
            && !state
                .scrub
                .as_ref()
                .is_some_and(|s| s.value(index).is_some())
        {
            ui.label(
                x + pad,
                y + 12.,
                w - pad - 4.,
                Mono,
                14.,
                if prefix.is_some() {
                    "--"
                } else if v.flag().is_some() {
                    "[-] mixed"
                } else {
                    "<mixed>"
                },
                GOLD,
            );
            return;
        }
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
        let draft = state.scrub.as_ref().and_then(|d| d.value(index));
        let px = if prefix.is_some() {
            let len = draft.unwrap_or(&v.text).len().min(7) as f32;
            [15., 14., 13.]
                .into_iter()
                .find(|&px| len * ui.width(Mono, px, "0") <= available)
                .unwrap_or(13.)
        } else {
            15.
        };
        if let Some(draft) = draft {
            let n = (available / ui.width(Mono, px, "0")).floor() as usize;
            let num = draft.parse::<f64>().unwrap_or_default();
            ui.label(
                x + pad,
                y + 12.,
                available,
                Mono,
                px,
                &compact_number(num, n),
                ACCENT,
            );
            return;
        }
        let shown = match &v.property {
            Property::Axis(_) | Property::Turn(_) | Property::Scale | Property::Element(..) => {
                let cell = ui.width(Mono, px, "0");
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
            px,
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
    let frame = state.editing(Prompt::Fields) || !inspection.query.is_empty();
    let caption = "inspector";
    if frame {
        ui.label(
            12.,
            20.,
            27.,
            Mono,
            14.,
            "^3",
            if focus { ACCENT } else { DIM },
        );
        ui.search(
            42.,
            6.,
            w - 52.,
            "filter properties",
            &inspection.query,
            Prompt::Fields,
            state,
        );
    } else {
        let start = if w >= 286. {
            (w - 139.).max(159.)
        } else {
            w - 72.
        };
        ui.pane(focus, "^3", Icon::Tune, caption, start - 4.);
        if w >= 286. {
            ui.search(
                start,
                6.,
                w - start - 10.,
                "fields",
                "",
                Prompt::Fields,
                state,
            );
        } else {
            let hot = ui.target(start, 4., 66., 30., Action::Prompt(Prompt::Fields));
            let color = if hot { ACCENT } else { MUTED };
            ui.icon(Icon::Search, w - 50., 20., 15., color);
            ui.label(w - 28., 20., 18., Mono, 14., "/", color);
        }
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
    let shared = inspection.shared();
    if count > 1 {
        shared::header(ui, inspection, count, name);
    } else {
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
            let room = w - 129. - x;
            let short = if ui.width(Mono, 13., &source) > room {
                source
                    .strip_suffix(".layer.ron")
                    .or_else(|| source.strip_suffix(".scene.ron"))
                    .unwrap_or(&source)
            } else {
                &source
            };
            ui.label(x, 87., room, Mono, 13., short, color);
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
    }
    ui.box_at(15., 112., w - 30., 1., EDGE);
    if inspection.rows.is_empty() && shared && inspection.query.is_empty() {
        ui.center(8., TOP + 18., w - 16., Mono, 15., "No shared fields", MUTED);
        ui.center(
            8.,
            TOP + 42.,
            w - 16.,
            Mono,
            14.,
            "A  Edit active entity",
            DIM,
        );
    } else if inspection.rows.is_empty() && !inspection.query.is_empty() {
        ui.center(
            8.,
            TOP + 17.,
            w - 16.,
            Mono,
            15.,
            "No matching fields",
            MUTED,
        );
        ui.center(
            8.,
            TOP + 43.,
            w - 16.,
            Mono,
            14.,
            "/  Search     Esc  Clear",
            DIM,
        );
    }
    // Keep transform triplets wide enough for world coordinates. Give
    // component keys a common column sized to their actual labels.
    let side = (w * 0.30).clamp(94., 124.).min(w * 0.41);
    let column = inspection
        .rows
        .iter()
        .filter_map(|row| match row {
            Row::Single(index) if inspection.values[*index].is_component_field() => {
                Some(inspection.values[*index].label.as_str())
            }
            Row::Axes(i, key, _) if inspection.values[*i].is_component_field() => {
                Some(key.as_str())
            }
            _ => None,
        })
        .map(|s| ui.width(Mono, 15., s) + 24.)
        .fold(side, f32::max)
        .min(w * 0.475);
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
                let expanded = !inspection.folded(kind);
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
                } else if kind == "View" && !shared {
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
                if kind != "Transform" && !shared {
                    ui.small_button(
                        w - 19.,
                        y + 13.,
                        Icon::Close,
                        Action::RemovePart(kind.clone()),
                    );
                }
            }
            Row::Axes(first, title, axes) => {
                let side = if inspection.values[*first].is_component_field() {
                    column.min((w - 12. - axes.len() as f32 * 52.).max(side))
                } else if w < 320. {
                    48.
                } else {
                    side
                };
                let title = match title.as_str() {
                    "Position" if side < 70. => "Pos",
                    "Rotation" if side < 70. => "Rot",
                    name => name,
                };
                key_label(ui, y, side, title);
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
                let side = if v.is_component_field() { column } else { side };
                key_label(ui, y, side, &v.label);
                value(ui, state, *index, side, y, w - side - 15., None);
            }
        }
    }
    ui.rail(
        super::scroll::Pane::Inspector,
        TOP,
        ui.h - TOP - 60.,
        inspection.offset,
        inspection.rows.len(),
        inspection.page,
    );
    ui.box_at(0., ui.h - 55., w, 55., RAIL);
    ui.box_at(15., ui.h - 55., w - 30., 1., EDGE);
    let y = ui.h - 28.;
    if shared {
        let hot = ui.target(15., y - 15., w - 108., 30., Action::EditShared);
        ui.box_at(
            15.,
            y - 15.,
            w - 108.,
            30.,
            if hot { ACTIVE } else { HOVER },
        );
        ui.icon(Icon::Tune, 32., y, 15., ACCENT);
        ui.label(47., y, w - 144., Mono, 15., "active only  A", TEXT);
    } else {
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
    }
    ui.small_button(w - 64., y, Icon::Duplicate, Action::Duplicate);
    ui.small_button(w - 27., y, Icon::Trash, Action::Delete);
}

impl Inspector {
    fn folded(&self, kind: &str) -> bool {
        if self.query.trim().is_empty() {
            self.collapsed.contains(kind)
        } else {
            self.search_folds.contains(kind)
        }
    }

    pub(super) fn search(&mut self, q: &str) {
        if self.query == q {
            return;
        }
        if q.trim().is_empty() {
            self.restore = self.get(self.cursor).map(|v| v.property.clone());
        } else {
            self.restore = None;
        }
        self.query = q.to_owned();
        self.search_folds.clear();
        self.revision = None;
        self.cursor = 0;
        self.offset = 0;
    }

    // Filter only when rebuilding the cached inspector. Search across
    // folded sections without changing their normal state. Keep all axes
    // together, with their original component and field names for editing.
    fn filter_fields(&mut self) {
        let needle = self.query.to_lowercase();
        let matches = |name: &str| {
            let name = name.to_lowercase();
            needle.split_whitespace().all(|term| name.contains(term))
        };
        let old = std::mem::take(&mut self.values);
        let rows = std::mem::take(&mut self.rows);
        let mut include = vec![false; rows.len()];
        let mut section = None;
        let mut kind = "";
        for (n, row) in rows.iter().enumerate() {
            let hit = match row {
                Row::Section(k) => {
                    kind = k;
                    section = Some(n);
                    include[n] = !self.shared() && matches(kind);
                    continue;
                }
                Row::Camera(_) => !self.shared() && matches(&format!("{kind} camera start")),
                Row::Single(i) => {
                    self.common(&old[*i]) && matches(&format!("{kind} {}", old[*i].label))
                }
                Row::Axes(i, label, axes) => {
                    if !old[*i..*i + axes.len()].iter().all(|v| self.common(v)) {
                        continue;
                    }
                    let mut path = format!("{kind} {label}");
                    for v in &old[*i..*i + axes.len()] {
                        path.push(' ');
                        path.push_str(&v.label);
                    }
                    matches(&path)
                }
            };
            if hit {
                if let Some(parent) = section {
                    include[parent] = true;
                }
                include[n] = !self.folded(kind);
            }
        }
        let mut values = old.into_iter();
        for (mut row, show) in rows.into_iter().zip(include) {
            let n = match &mut row {
                Row::Single(i) => {
                    *i = self.values.len();
                    1
                }
                Row::Axes(i, _, axes) => {
                    *i = self.values.len();
                    axes.len()
                }
                _ => 0,
            };
            for mut v in values.by_ref().take(n) {
                if show {
                    v.row = self.rows.len();
                    self.values.push(v);
                }
            }
            if show {
                self.rows.push(row);
            }
        }
        debug_assert!(values.next().is_none());
    }
}

fn key_label(ui: &mut Ui, y: f32, side: f32, key: &str) {
    let room = side - 20.;
    for px in [15., 14., 13.] {
        if ui.width(Mono, px, key) <= room {
            ui.label(15., y + 12., room, Mono, px, key, MUTED);
            return;
        }
    }
    let cols = (room / ui.width(Mono, 13., "M")).floor() as usize;
    let n = key
        .char_indices()
        .nth(cols.saturating_sub(1))
        .map_or(key.len(), |(i, _)| i);
    ui.label(
        15.,
        y + 12.,
        room,
        Mono,
        13.,
        &format!("{}…", &key[..n]),
        MUTED,
    );
}

/// Runtime reads share the component schema and filters with Edit. No
/// targets are emitted for mutation, placement, add, delete or override.
pub(super) fn draw_runtime(
    ui: &mut Ui,
    state: &State,
    scene: &Scene,
    runtime: &super::runtime::Session,
) {
    use super::scroll::Pane;
    let w = ui.w;
    let focus = state.focus == Focus::Inspector;
    let panel = &state.inspector;
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Inspector));
    ui.bar(focus);
    ui.box_at(0., 0., 1., ui.h, EDGE);
    if !panel.query.is_empty() || state.editing(Prompt::Fields) {
        ui.search(
            10.,
            6.,
            w - 20.,
            "filter properties",
            &panel.query,
            Prompt::Fields,
            state,
        );
    } else {
        ui.pane(focus, "^3", Icon::Layers, "inspect", 143.);
        ui.search(
            144.,
            6.,
            w - 154.,
            "fields",
            &panel.query,
            Prompt::Fields,
            state,
        );
    }
    let Some(row) = runtime.selected.and_then(|id| scene.row_of(id)) else {
        ui.label(16., 73., w - 34., Mono, 16., "No entity selected", TEXT);
        ui.label(
            16.,
            108.,
            w - 34.,
            Mono,
            14.,
            "^1   Browse the hierarchy",
            MUTED,
        );
        ui.label(
            16.,
            134.,
            w - 34.,
            Mono,
            14.,
            "F6   Pause and pick in Game",
            MUTED,
        );
        return;
    };
    let stage = scene.stage();
    let rec = &stage.entities()[row];
    ui.icon(icons::entity(rec), 23., 67., 18., ACCENT);
    let name = if rec.name.is_empty() {
        &rec.id.0
    } else {
        &rec.name
    };
    ui.label(43., 66., w - 154., Bold, 17., name, WHITE);
    ui.label(w - 98., 66., 91., Mono, 14., "read-only", GOLD);
    if let Some((source, at)) = runtime.position {
        let width = (w - 20.) / 3.;
        ui.label(
            14.,
            89.,
            w - 24.,
            Mono,
            13.,
            &format!("{source} / m"),
            MUTED,
        );
        for (i, x) in at.iter().enumerate() {
            let value = compact_number(*x, ((width - 21.) / 8.) as usize);
            ui.label(
                14. + width * i as f32,
                109.,
                width,
                Mono,
                14.,
                &format!("{} {value}", ["x", "y", "z"][i]),
                [GOLD, ACCENT, BLUE][i],
            );
        }
    } else {
        let tag = if stage.in_use(row) {
            "active"
        } else {
            "inactive"
        };
        ui.label(
            14.,
            98.,
            w - 28.,
            Mono,
            14.,
            &format!("{tag} / {}", rec.id.0),
            MUTED,
        );
    }
    ui.box_at(10., TOP - 3., w - 20., 1., EDGE);
    let label = (w * 0.36).min(159.).floor();
    for (i, entry) in panel
        .rows
        .iter()
        .enumerate()
        .skip(panel.offset)
        .take(panel.page)
    {
        let y = TOP + (i - panel.offset) as f32 * ROW;
        let cy = y + ROW * 0.5;
        match entry {
            Row::Section(kind) => {
                let hot = ui.target(5., y, w - 11., ROW, Action::Toggle(i));
                ui.box_at(5., y, w - 11., ROW - 2., if hot { HOVER } else { BAR });
                let closed = if panel.query.is_empty() {
                    &panel.collapsed
                } else {
                    &panel.search_folds
                }
                .contains(kind);
                ui.icon(
                    if closed { Icon::Chevron } else { Icon::Down },
                    21.,
                    cy,
                    13.,
                    MUTED,
                );
                ui.label(36., cy, w - 116., Bold, 15., kind, BLUE);
                if kind == "Transform" {
                    ui.label(w - 71., cy, 60., Mono, 13., "local", MUTED);
                }
            }
            Row::Single(idx) => {
                let Some(value) = panel.get(*idx) else {
                    continue;
                };
                let hot = ui.target(7., y, w - 20., ROW, Action::Read(*idx));
                let on = panel.cursor == *idx && focus;
                if hot || on {
                    ui.box_at(7., y, w - 20., ROW - 2., if on { ACTIVE } else { HOVER });
                }
                ui.label(15., cy, label - 18., Mono, 15., &value.label, MUTED);
                let text = if value.text.is_empty() {
                    "--"
                } else {
                    &value.text
                };
                ui.label(label, cy, w - label - 19., Mono, 15., text, TEXT);
            }
            Row::Axes(start, name, axes) => {
                ui.label(15., cy, label - 18., Mono, 15., name, MUTED);
                let step = (w - label - 15.) / axes.len().max(1) as f32;
                for (j, axis) in axes.iter().enumerate() {
                    let idx = *start + j;
                    let x = label + j as f32 * step;
                    let Some(v) = panel.get(idx) else {
                        continue;
                    };
                    let hot = ui.target(x, y, step, ROW, Action::Read(idx));
                    let on = focus && panel.cursor == idx;
                    if hot || on {
                        ui.box_at(x, y, step - 1., ROW - 2., if on { ACTIVE } else { HOVER });
                    }
                    let text = v
                        .text
                        .parse::<f64>()
                        .map(|n| compact_number(n, ((step - 17.) / 8.) as usize))
                        .unwrap_or_else(|_| v.text.clone());
                    ui.label(
                        x + 2.,
                        cy,
                        step - 3.,
                        Mono,
                        14.,
                        &format!("{axis} {text}"),
                        [GOLD, ACCENT, BLUE, PURPLE][j % 4],
                    );
                }
            }
            Row::Camera(on) => {
                ui.label(
                    14.,
                    cy,
                    w - 30.,
                    Mono,
                    14.,
                    if *on { "Start camera" } else { "Camera" },
                    ACCENT,
                );
            }
        }
    }
    ui.rail_at(
        Pane::Inspector,
        w,
        TOP,
        panel.page as f32 * ROW,
        panel.offset,
        panel.rows.len(),
        panel.page,
    );
    let y = ui.h - 32.;
    ui.box_at(13., y - 18., w - 26., 1., EDGE);
    let text = if focus {
        panel.get(panel.cursor).map_or_else(
            || "No matching fields".to_owned(),
            |v| format!("y  copy   {}  {}", v.label, v.text),
        )
    } else {
        "j k  Browse    /  Filter    y  Copy".to_owned()
    };
    ui.label(
        15.,
        y,
        w - 30.,
        Mono,
        14.,
        &text,
        if focus { ACCENT } else { MUTED },
    );
}
