//! World inspector. Generator and scatter controls come from the loaded
//! game. A field edit builds a replacement, never mutating the displayed
//! world or its undo stack until the GPU can show the entire replacement.
use super::{draw::*, icons::Icon, *};
use anyhow::{ensure, Context};
use voxel_scene::kinds::{LayerDef, LayerIs, PlacementBy};

const TOP: f32 = 102.;
const ROW: f32 = 27.;

pub(super) struct Field {
    layer: String,
    name: String,
    value: String,
    row: usize,
}

enum Row {
    Heading(String, String),
    Info(String, String),
    Source(usize, String),
    Parameter(usize),
    Brush(String),
}

#[derive(Default)]
pub(super) struct World {
    rows: Vec<Row>,
    fields: Vec<Field>,
    pub cursor: usize,
    page: usize,
    offset: usize,
    revision: Option<u64>,
}

impl World {
    fn read(&mut self, scene: &Scene) -> Result<()> {
        let rows = scene.stage().defs_of::<LayerDef>()?;
        for (name, layer) in rows {
            match layer.is {
                LayerIs::Generator { kind, .. }
                | LayerIs::Placed {
                    by: PlacementBy::Rule { kind, .. },
                    ..
                } => {
                    self.rows.push(Row::Heading(name.into(), kind));
                    match scene.layer_parameters(name) {
                        Ok(params) if params.fields.0.is_empty() => self
                            .rows
                            .push(Row::Info("settings".into(), "defaults".into())),
                        Ok(params) => {
                            for (field, raw) in params.fields.0 {
                                self.fields.push(Field {
                                    layer: name.into(),
                                    name: field,
                                    value: raw.get_ron().to_owned(),
                                    row: self.rows.len(),
                                });
                                self.rows.push(Row::Parameter(self.fields.len() - 1));
                            }
                        }
                        Err(_) => self
                            .rows
                            .push(Row::Info("settings".into(), "custom type".into())),
                    }
                }
                LayerIs::Placed {
                    by: PlacementBy::List,
                    ..
                } => {
                    self.rows.push(Row::Heading(name.into(), "placed".into()));
                }
                LayerIs::Edits { store, .. } => {
                    self.rows.push(Row::Heading(name.into(), "voxels".into()));
                    self.rows
                        .push(Row::Info("store".into(), store.display().to_string()));
                    self.rows.push(Row::Brush(name.into()));
                }
            }
        }
        if !self.rows.iter().any(|r| matches!(r, Row::Brush(_))) {
            for name in scene.edit_layer_names() {
                self.rows.push(Row::Heading(name.into(), "voxels".into()));
                self.rows.push(Row::Brush(name.into()));
            }
        }
        let source = scene.stack();
        let n = source.layers().len();
        self.rows.push(Row::Heading(
            "composition".into(),
            if n == 1 {
                "1 layer".into()
            } else {
                format!("{n} layers")
            },
        ));
        for (i, layer) in source.layers().iter().enumerate() {
            let name = layer
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            self.rows.push(if i < source.file_layer_count() {
                Row::Source(i, name)
            } else {
                Row::Info("session".into(), name)
            });
        }
        Ok(())
    }

    pub fn update(&mut self, scene: &Scene, height: f32) {
        let page = (((height - TOP - 42.) / ROW).floor() as usize).max(1);
        let resize = self.page != page;
        self.page = page;
        if self.revision == Some(scene.inspection_revision()) {
            if resize {
                self.step(0);
            }
            return;
        }
        self.revision = Some(scene.inspection_revision());
        self.fields.clear();
        self.rows.clear();
        if let Err(error) = self.read(scene) {
            self.rows
                .push(Row::Info("layers".into(), error.to_string()));
        }
        self.step(0);
    }

    pub fn step(&mut self, n: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(n)
            .min(self.fields.len().saturating_sub(1));
        if let Some(field) = self.fields.get(self.cursor) {
            self.offset = self
                .offset
                .min(field.row)
                .max((field.row + 1).saturating_sub(self.page));
        } else {
            self.scroll(n);
        }
        self.scroll(0);
    }
    pub fn scroll(&mut self, n: isize) {
        self.offset = self
            .offset
            .saturating_add_signed(n)
            .min(self.rows.len().saturating_sub(self.page));
    }
    pub fn prompt(&mut self, i: usize) -> Result<Input> {
        self.cursor = i;
        self.step(0);
        let f = self
            .fields
            .get(i)
            .context("This layer has no editable fields")?;
        let mut input = Input::new(Prompt::Parameter(i), f.value.clone(), true);
        input.generation = self.revision;
        Ok(input)
    }
    pub fn hint(&self) -> Option<String> {
        let f = self.fields.get(self.cursor)?;
        Some(format!(
            "{}.{} = {}    i  Edit    j/k  Move    Esc  Back",
            f.layer, f.name, f.value
        ))
    }
}

fn change(scene: &Scene, layer: &str, name: &str, value: &str) -> Result<voxel_scene::Change> {
    let params = scene.layer_parameters(layer)?;
    let was = params
        .fields
        .get(name)
        .with_context(|| format!("Unknown parameter {layer}.{name}"))?;
    // A material or other string field accepts bare text as well as
    // quoted RON. All other values go through the game's own schema.
    let value = value.trim();
    let text;
    let ron = if was.get_ron().starts_with('"') && !value.starts_with('"') {
        text = ron::to_string(value)?;
        &text
    } else {
        value
    };
    scene.layer_parameter_change(layer, name, ron)
}

impl Editor {
    pub(super) fn show_world(&mut self, scene: &Scene) {
        self.cancel_assets();
        self.close_browser();
        self.close_brush();
        self.stop_piloting();
        self.focus_dock(Focus::Inspector);
        let state = &mut self.studio.state;
        let h = state.layout.inspector.h as f32 / state.layout.scale as f32;
        state
            .world
            .get_or_insert_with(World::default)
            .update(scene, h);
        self.status(None);
    }

    pub(in crate::viewer::editor) fn close_world(&mut self) {
        if self.studio.state.world.take().is_some() {
            self.studio.state.dirty = true;
        }
    }

    pub(super) fn parameter_edit(
        &mut self,
        scene: &Scene,
        i: usize,
        input: &Input,
    ) -> Result<Request> {
        let panel = self
            .studio
            .state
            .world
            .as_ref()
            .context("Select the scene root")?;
        ensure!(
            input.generation == Some(scene.inspection_revision()),
            "The world changed. Esc to discard"
        );
        let f = panel.fields.get(i).context("Field removed")?;
        if input.line.text.trim() == f.value {
            self.status(None);
            return Ok(Request::Handled);
        }
        let edit = change(scene, &f.layer, &f.name, &input.line.text)?;
        self.rebuild_world(scene.plan_world_change(edit)?)?;
        Ok(Request::Handled)
    }

    pub(super) fn generate(&mut self, scene: &Scene, args: &str) -> Result<Request> {
        let (path, value) = args
            .split_once(char::is_whitespace)
            .context("Use :generate [layer.]field value")?;
        let (base, _, _) = scene.stage().generator()?;
        let (layer, field) = path.rsplit_once('.').unwrap_or((base, path));
        let edit = change(scene, layer, field, value)?;
        let plan = scene.plan_world_change(edit)?;
        self.show_world(scene);
        let panel = self.studio.state.world.as_mut().unwrap();
        if let Some(i) = panel
            .fields
            .iter()
            .position(|f| f.layer == layer && f.name == field)
        {
            panel.cursor = i;
            panel.step(0);
        }
        self.rebuild_world(plan)?;
        Ok(Request::Handled)
    }
}

pub(super) fn draw(ui: &mut Ui, state: &State, scene: &Scene, world: &World) {
    let w = ui.w;
    let focus = state.focus == Focus::Inspector;
    ui.bar(focus);
    ui.pane(focus, "^3", Icon::World, "world", w - 40.);
    ui.small_button(w - 22., 20., Icon::Close, Action::CloseWorld);
    ui.box_at(0., 0., 1., ui.h, EDGE);
    ui.icon(Icon::Layers, 21., 62., 18., BLUE);
    ui.label(39., 62., w - 48., Bold, 16., scene.name(), WHITE);
    let frame = scene.frame();
    let spec = format!(
        "{:.2} cm    depth {}    {} trees",
        frame.voxel_m * 100.,
        frame.depth,
        if frame.far.is_some() { 2 } else { 1 }
    );
    ui.label(13., 85., w - 21., Mono, 14., &spec, MUTED);
    let x = (w * 0.45).clamp(98., 168.);
    for (idx, row) in world
        .rows
        .iter()
        .skip(world.offset)
        .take(world.page)
        .enumerate()
    {
        let top = TOP + idx as f32 * ROW;
        let cy = top + ROW * 0.5;
        match row {
            Row::Heading(label, kind) => {
                ui.box_at(1., top, w - 1., ROW - 1., BAR);
                ui.label(13., cy, x - 18., Bold, 15., label, BLUE);
                ui.label(x, cy, w - x - 8., Mono, 14., kind, PURPLE);
            }
            Row::Info(key, value) => {
                ui.label(14., cy, x - 17., Mono, 14., key, MUTED);
                ui.label(x + 4., cy, w - x - 13., Mono, 14., value, TEXT);
            }
            Row::Source(i, file) => {
                let stack = scene.stack();
                let active = *i == stack.target();
                let allow = state.playing.is_none() && stack.writable(*i).is_ok();
                let hot = allow && ui.target(10., top, w - 20., ROW, Action::TargetLayer(Some(*i)));
                let root = *i + 1 == stack.file_layer_count();
                let color = if hot {
                    WHITE
                } else if active {
                    if root {
                        ACCENT
                    } else {
                        GOLD
                    }
                } else if allow {
                    TEXT
                } else {
                    MUTED
                };
                let key = if active {
                    "write >"
                } else if !allow {
                    "locked"
                } else if root {
                    "scene"
                } else {
                    "shared"
                };
                ui.label(
                    14.,
                    cy,
                    x - 17.,
                    Mono,
                    14.,
                    &format!("{:02} {key}", i + 1),
                    color,
                );
                ui.label(x + 4., cy, w - x - 13., Mono, 14., file, color);
            }
            Row::Brush(name) => {
                let hot = ui.target(10., top, w - 20., ROW, Action::WriteLayer(name.clone()));
                let shared = scene.shared_edit_store(name);
                let color = if shared { GOLD } else { ACCENT };
                ui.icon(Icon::Brush, 23., cy, 15., color);
                ui.label(
                    42.,
                    cy,
                    w - 54.,
                    Mono,
                    14.,
                    if shared {
                        "Sculpt shared layer"
                    } else {
                        "Sculpt in this layer"
                    },
                    if hot { WHITE } else { color },
                );
            }
            Row::Parameter(i) => {
                let f = &world.fields[*i];
                let prompt = Prompt::Parameter(*i);
                let edit = state.editing(prompt);
                let active = edit || (focus && world.cursor == *i);
                let hot = ui.target(8., top, w - 16., ROW, Action::Prompt(prompt));
                ui.label(
                    13.,
                    cy,
                    x - 20.,
                    Mono,
                    14.,
                    &f.name,
                    if active { ACCENT } else { TEXT },
                );
                ui.box_at(
                    x,
                    top + 2.,
                    w - x - 10.,
                    ROW - 4.,
                    if hot {
                        HOVER
                    } else if active {
                        ACTIVE
                    } else {
                        BASE
                    },
                );
                if edit {
                    ui.editor_text(x + 5., cy, w - x - 23., state, 15.);
                } else {
                    let tint = if f.value.starts_with('"') {
                        ACCENT
                    } else if f.value.parse::<bool>().is_ok() {
                        PURPLE
                    } else {
                        GOLD
                    };
                    ui.label(x + 5., cy, w - x - 19., Mono, 15., &f.value, tint);
                }
            }
        }
    }
    ui.rail(
        super::scroll::Pane::World,
        TOP,
        ui.h - TOP - 42.,
        world.offset,
        world.rows.len(),
        world.page,
    );
    ui.box_at(1., ui.h - 39., w - 1., 1., EDGE);
    let hot = ui.target(4., ui.h - 37., w - 10., 34., Action::PromptGenerate);
    ui.label(
        13.,
        ui.h - 20.,
        w - 22.,
        Mono,
        14.,
        ":generate [layer.]field value",
        if hot { WHITE } else { ACCENT },
    );
}
