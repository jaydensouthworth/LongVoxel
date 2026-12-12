use super::{
    draw::*,
    icons::{self, Icon},
    Action, Focus, Prompt, State,
};
use anyhow::{ensure, Context, Result};
use glam::{EulerRot, Quat};
use std::collections::HashSet;
use voxel_scene::{
    file::{raw, raw_of},
    kinds::{Rot, Transform},
    Change, Id, ReparentMode, Scene, Target,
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
}

#[derive(Clone)]
pub(super) struct Value {
    pub label: String,
    pub text: String,
    pub row: usize,
    property: Property,
}
enum Row {
    Section(String),
    Triple(usize, &'static str),
    Single(usize),
}

#[derive(Default)]
pub(super) struct Inspector {
    owner: Option<Id>,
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
fn decimal(v: f64) -> String {
    if v == 0. {
        return "0".into();
    }
    v.to_string()
}

impl Inspector {
    fn add(&mut self, property: Property, label: &str, text: String) {
        self.values.push(Value {
            label: label.to_owned(),
            text,
            row: self.rows.len(),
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
        let Some(row) = id.and_then(|id| scene.row_of(id)) else {
            return;
        };
        let rec = &scene.stage().entities()[row];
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
                self.rows.push(Row::Triple(start, "Position"));
                let turn = angles(pose.rot);
                for (i, key) in ["Yaw", "Pitch", "Roll"].iter().enumerate() {
                    self.add(Property::Turn(i), key, turn[i].to_string());
                }
                self.rows.push(Row::Triple(start + 3, "Rotation"));
                self.single(Property::Scale, "Scale", pose.scale.to_string());
            }
        }
        for (kind, _) in &rec.parts.0 {
            if kind == "Transform" || !self.section(kind) {
                continue;
            }
            if let Some(fields) = scene.get(&target, kind) {
                for (key, v) in &fields.0 {
                    self.single(
                        Property::Field(kind.clone(), key.clone()),
                        key,
                        v.get_ron().to_owned(),
                    );
                }
            }
        }
        self.cursor = self.cursor.min(self.values.len().saturating_sub(1));
        self.scroll(0);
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
                let p = if value.is_empty() {
                    None
                } else {
                    Some(scene.id(value).context("Unknown parent ID")?)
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
                let [yaw, pitch, roll] = a;
                let r = if roll == 0. {
                    Rot::YawPitch(yaw, pitch)
                } else {
                    let q = Quat::from_euler(
                        EulerRot::YZX,
                        -yaw.to_radians(),
                        pitch.to_radians(),
                        roll.to_radians(),
                    );
                    Rot::Quat(q.x, q.y, q.z, q.w)
                };
                set("Transform", "rot", raw_of(&r)?)
            }
            Property::Scale => {
                let s = parse()? as f32;
                ensure!(s > 0. && s.is_finite(), "Scale must be positive");
                set("Transform", "scale", raw_of(&s)?)
            }
            Property::Field(kind, key) => {
                if let Some(change) =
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
    let hot = ui.target(x, y, w, 25., Action::Prompt(prompt));
    let focus = state.focus == Focus::Inspector && state.inspector.cursor == index;
    let editing = state.editing(prompt);
    ui.box_at(x, y, w, 25., if hot && !editing { HOVER } else { BASE });
    ui.border(
        x,
        y,
        w,
        25.,
        if editing {
            ACCENT
        } else if focus {
            [70, 121, 107]
        } else {
            EDGE
        },
    );
    let pad = if let Some((c, name)) = prefix {
        ui.label(x + 6., y + 12., 18., Mono, 13., name, c);
        18.
    } else {
        7.
    };
    if editing {
        ui.editor_text(x + pad, y + 12., w - pad - 4., state, 15.);
    } else {
        let shown = match &v.property {
            Property::Name if v.text.is_empty() => "Use entity ID",
            Property::Parent if v.text.is_empty() => "Scene root",
            _ => &v.text,
        };
        ui.label(
            x + pad,
            y + 12.,
            w - pad - 4.,
            Mono,
            15.,
            shown,
            if v.text.is_empty() { DIM } else { TEXT },
        );
    }
}

pub(super) fn draw(ui: &mut Ui, state: &State, scene: &Scene, selected: Option<Id>) {
    let inspection = &state.inspector;
    let w = ui.w;
    let focus = state.focus == Focus::Inspector;
    ui.target(0., 0., w, ui.h, Action::Focus(Focus::Inspector));
    ui.bar(focus);
    ui.box_at(0., 0., 1., ui.h, EDGE);
    ui.icon(
        Icon::Tune,
        22.,
        20.,
        16.,
        if focus { ACCENT } else { MUTED },
    );
    ui.label(40., 20., w - 102., Sans, 18., "Inspector", WHITE);
    if w > 218. {
        ui.key(w - 38., 20., 23., "C", MUTED);
    }
    let Some(row) = selected.and_then(|id| scene.row_of(id)) else {
        ui.icon(Icon::Frame, w * 0.5, 154., 35., DIM);
        ui.center(8., 204., w - 16., Sans, 19., "No selection", TEXT);
        ui.center(
            8.,
            233.,
            w - 16.,
            Sans,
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
    ui.box_at(14., 54., 42., 42., ACTIVE);
    ui.icon(icon, 35., 75., 24., ACCENT);
    ui.label(68., 65., w - 127., Sans, 20., name, WHITE);
    let source = if let Some(from) = &rec.from {
        format!("{from}  /  prefab")
    } else {
        stage
            .defined_in(row)
            .0
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    ui.label(69., 87., w - 117., Mono, 13., &source, MUTED);
    let enabled = !rec.off;
    let hot = ui.target(w - 48., 55., 38., 40., Action::Enabled);
    ui.box_at(w - 41., 65., 27., 16., if enabled { ACTIVE } else { HOVER });
    ui.box_at(
        w - if enabled { 28. } else { 38. },
        68.,
        11.,
        10.,
        if hot {
            WHITE
        } else if enabled {
            ACCENT
        } else {
            MUTED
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
                ui.label(38., y + 13., w - 104., Sans, 16., kind, WHITE);
                if kind == "Transform" {
                    ui.label(w - 64., y + 13., 50., Mono, 13., "Local", MUTED);
                } else if kind == "View" {
                    let hot = ui.target(w - 86., y, 82., 27., Action::Preview);
                    let active = state.preview == selected;
                    ui.icon(
                        Icon::Eye,
                        w - 70.,
                        y + 13.,
                        14.,
                        if hot || active { ACCENT } else { TEXT },
                    );
                    ui.label(
                        w - 56.,
                        y + 13.,
                        46.,
                        Sans,
                        15.,
                        if active { "Exit" } else { "Pilot" },
                        MUTED,
                    );
                }
            }
            Row::Triple(first, title) => {
                ui.label(15., y + 12., side - 16., Sans, 15., title, MUTED);
                let width = (w - side - 11.) / 3.;
                for axis in 0..3 {
                    let prefix = if *title == "Position" {
                        ["X", "Y", "Z"]
                    } else {
                        ["Y", "P", "R"]
                    };
                    let tint = [RED, ACCENT, BLUE][axis];
                    value(
                        ui,
                        state,
                        first + axis,
                        side + axis as f32 * width,
                        y,
                        width - 4.,
                        Some((tint, prefix[axis])),
                    );
                }
            }
            Row::Single(index) => {
                let v = &inspection.values[*index];
                ui.label(15., y + 12., side - 19., Sans, 15., &v.label, MUTED);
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
    ui.label(47., y, w - 144., Sans, 16., "Add component", TEXT);
    ui.small_button(w - 64., y, Icon::Duplicate, Action::Duplicate);
    ui.small_button(w - 27., y, Icon::Trash, Action::Delete);
}
