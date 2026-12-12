//! Project scene selection, starter recipes, and the unsaved-work guard.
//! The picker takes over the asset dock and leaves the scene visible.
use super::{draw::*, icons::Icon, *};
use crate::viewer::documents::Action as Document;
use anyhow::{ensure, Context};
use voxel_scene::Project;
use winit::keyboard::ModifiersState as Mods;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Open,
    New,
    SaveAs,
    Variant,
    Reload,
    Close,
    Submit,
    Select(usize),
    Save,
    Discard,
}

struct Entry {
    value: String,
    title: String,
    detail: String,
}

pub(super) struct Picker {
    mode: Control,
    pub(super) input: Input,
    entries: Vec<Entry>,
    filtered: Vec<usize>,
    index: usize,
    confirm: Option<Document>,
    return_to: (Focus, bool),
}

impl Picker {
    fn empty(mode: Control) -> Self {
        Self {
            mode,
            input: Input::new(Prompt::Assets, String::new(), false),
            entries: Vec::new(),
            filtered: Vec::new(),
            index: 0,
            confirm: None,
            return_to: (Focus::Viewport, false),
        }
    }
    fn show(scene: &Scene, mode: Control) -> Result<Self> {
        let mut view = Self::empty(mode);
        match mode {
            Control::Open => {
                let project = Project::find(scene.root_file())?;
                for (name, file) in project.scene_files()? {
                    let display = file
                        .strip_prefix(&project.root)
                        .unwrap_or(&file)
                        .display()
                        .to_string();
                    view.entries.push(Entry {
                        title: name.clone(),
                        value: name,
                        detail: display,
                    });
                }
            }
            Control::New => {
                view.entries = scene
                    .registry()
                    .scene_recipes()
                    .map(|recipe| Entry {
                        value: recipe.id.into(),
                        title: recipe.title.into(),
                        detail: recipe.description.into(),
                    })
                    .collect();
                view.entries.sort_by_key(|e| match e.value.as_str() {
                    "core:flat" => 0,
                    "core:empty" => 1,
                    _ => 2,
                });
            }
            Control::Variant => {
                view.input = Input::new(Prompt::Assets, format!("{}-variant", scene.name()), true);
            }
            Control::SaveAs => {
                view.input = Input::new(Prompt::Assets, format!("{}-copy", scene.name()), true);
            }
            _ => unreachable!(),
        }
        view.filter();
        Ok(view)
    }
    fn confirm(doc: Document) -> Self {
        let mut view = Self::empty(Control::Close);
        view.confirm = Some(doc);
        view
    }
    pub fn confirming(&self) -> bool {
        self.confirm.is_some()
    }
    pub fn hints(&self) -> &'static str {
        match self.mode {
            Control::Open => {
                "Type to filter    ^J ^K  Move    Enter  Open    Tab  Next tab    Esc  Cancel"
            }
            Control::New => {
                "Type a name    ^J ^K  Template    Enter  Create    Tab  Next tab    Esc  Cancel"
            }
            Control::Variant => "Type a new name    Enter  Create linked scene    Esc  Cancel",
            Control::SaveAs => "Type a new name    Enter  Save and open copy    Esc  Cancel",
            _ => "s  Save and continue    d  Discard and continue    Esc  Cancel",
        }
    }
    fn filter(&mut self) {
        let term = if self.mode == Control::Open {
            self.input.line.text.trim().to_lowercase()
        } else {
            String::new()
        };
        self.filtered = (0..self.entries.len())
            .filter(|&i| self.entries[i].title.to_lowercase().contains(&term))
            .collect();
        if self.mode == Control::Open {
            self.filtered.sort_by_key(|&i| {
                let name = self.entries[i].title.to_lowercase();
                (name != term, !name.starts_with(&term))
            });
        }
        self.index = 0;
    }
    pub fn step(&mut self, n: isize) {
        self.index = self
            .index
            .saturating_add_signed(n)
            .min(self.filtered.len().saturating_sub(1));
    }
    fn action(&self) -> Result<Document> {
        let choice = || {
            self.filtered
                .get(self.index)
                .map(|&i| self.entries[i].value.clone())
                .context("Select a scene or template")
        };
        let name = self.input.line.text.trim().to_string();
        if self.mode != Control::Open {
            ensure!(!name.is_empty(), "Enter a scene name");
        }
        Ok(match self.mode {
            Control::Open => Document::Open(choice()?),
            Control::New => Document::Create {
                recipe: choice()?,
                name,
            },
            Control::SaveAs => Document::SaveAs(name),
            Control::Variant => Document::Variant(name),
            _ => unreachable!(),
        })
    }
}

impl Editor {
    fn show_files(&mut self, mut view: Picker) {
        let state = &self.studio.state;
        // Tab can move between three pickers. Preserve the original focus
        // and maximized viewport across the entire sequence.
        view.return_to = state
            .files
            .as_ref()
            .map_or((state.focus, state.sizes.solo), |old| old.return_to);
        self.close_brush();
        self.cancel_assets();
        self.close_browser();
        self.studio.state.input = None;
        self.focus_dock(Focus::Assets);
        self.studio.state.files = Some(view);
    }

    pub(super) fn close_files(&mut self) {
        if let Some(view) = self.studio.state.files.take() {
            let (focus, solo) = view.return_to;
            self.focus_dock(focus);
            self.studio.state.sizes.solo = solo;
        }
        self.studio.state.dirty = true;
        self.status(None);
    }

    pub(in crate::viewer) fn request_document(
        &mut self,
        scene: &Scene,
        action: Document,
        force: bool,
    ) -> Request {
        self.dismiss_menu();
        if self.studio.state.library.reviewing() {
            self.status(Some("Finish or cancel the import first    Esc back".into()));
            return Request::Handled;
        }
        if !force {
            if self.studio.state.route.is_some() {
                self.status(Some(
                    "Finish the patrol first    Enter apply    Esc discard".into(),
                ));
                return Request::Handled;
            }
            if let Err(err) = self.guard_material() {
                self.status(Some(err.to_string()));
                return Request::Handled;
            }
        }
        self.close_files();
        if !force && !matches!(action, Document::SaveAs(_)) && scene.has_unsaved_changes() {
            self.show_files(Picker::confirm(action));
            Request::Handled
        } else {
            Request::Document(action)
        }
    }

    pub(super) fn file_control(&mut self, scene: &mut Scene, op: Control) -> Result<Request> {
        self.studio.state.dirty = true;
        self.status(None);
        if let Some(doc) = self
            .studio
            .state
            .files
            .as_ref()
            .and_then(|f| f.confirm.clone())
        {
            match op {
                Control::Close => self.close_files(),
                Control::Save | Control::Discard => {
                    if op == Control::Save {
                        self.check_routes("Save")?;
                        scene.save()?;
                    }
                    self.close_files();
                    return Ok(Request::Document(doc));
                }
                _ => {}
            }
            return Ok(Request::Handled);
        }
        match op {
            Control::Open | Control::New | Control::SaveAs | Control::Variant => {
                let view = Picker::show(scene, op)?;
                self.show_files(view);
            }
            Control::Select(i) => {
                if let Some(view) = &mut self.studio.state.files {
                    if i < view.filtered.len() {
                        view.index = i;
                    }
                }
            }
            Control::Submit => {
                let Some(view) = &self.studio.state.files else {
                    return Ok(Request::Handled);
                };
                let doc = view.action()?;
                return Ok(self.request_document(scene, doc, false));
            }
            Control::Reload => return Ok(self.request_document(scene, Document::Reload, false)),
            Control::Close => self.close_files(),
            _ => {}
        }
        Ok(Request::Handled)
    }

    pub(super) fn files_key(
        &mut self,
        scene: &mut Scene,
        key: KeyCode,
        text: Option<&str>,
        mods: Mods,
        repeat: bool,
    ) -> Result<Request> {
        use KeyCode::*;
        let f = self.studio.state.files.as_mut().unwrap();
        let ctrl = mods.control_key();
        self.studio.state.dirty = true;
        let action = match key {
            Escape => Control::Close,
            _ if f.confirming() => match key {
                KeyS if !repeat => Control::Save,
                KeyD if !repeat && mods.is_empty() => Control::Discard,
                _ => return Ok(Request::Handled),
            },
            KeyO if ctrl => Control::Open,
            KeyN if ctrl => Control::New,
            KeyS if ctrl && mods.shift_key() => Control::SaveAs,
            Tab => {
                let modes = [
                    Control::Open,
                    Control::New,
                    Control::SaveAs,
                    Control::Variant,
                ];
                let i = modes.iter().position(|m| *m == f.mode).unwrap_or(0);
                modes[(i + if mods.shift_key() { modes.len() - 1 } else { 1 }) % modes.len()]
            }
            Enter | NumpadEnter if !repeat => Control::Submit,
            _ => {
                match key {
                    ArrowDown => f.step(1),
                    ArrowUp => f.step(-1),
                    PageUp => f.step(-5),
                    PageDown => f.step(5),
                    KeyJ if ctrl => f.step(1),
                    KeyK if ctrl => f.step(-1),
                    _ => {
                        f.input.line.edit(key, text, mods)?;
                        if f.mode == Control::Open {
                            f.filter();
                        }
                    }
                }
                self.notice = None;
                return Ok(Request::Handled);
            }
        };
        self.file_control(scene, action)
    }
}

fn button(
    ui: &mut Ui,
    x: f32,
    y: f32,
    w: f32,
    op: Control,
    label: &str,
    ink: Color,
    selected: bool,
) {
    let hot = ui.target(x, y, w, 28., Action::Files(op));
    ui.box_at(
        x,
        y,
        w,
        28.,
        if hot {
            HOVER
        } else if selected {
            ACTIVE
        } else {
            BAR
        },
    );
    ui.center(
        x,
        y + 14.,
        w - 3.,
        if selected { Bold } else { Mono },
        14.,
        label,
        if selected || hot { ink } else { MUTED },
    );
}

impl Picker {
    pub fn draw(&self, ui: &mut Ui, scene: &Scene, notice: Option<&str>) {
        let w = ui.w;
        let h = ui.h;
        ui.box_at(0., 0., w, h, RAIL);
        ui.bar(true);
        if let Some(task) = &self.confirm {
            let file = scene
                .root_file()
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            let next = match task {
                Document::Open(name) => format!("open {name}"),
                Document::Locate { scene, entity } => format!("open {scene} / {entity}"),
                Document::Reload => "reload this scene".into(),
                Document::Create { name, .. } => format!("create {name}"),
                Document::Variant(name) => format!("create variant {name}"),
                Document::SaveAs(name) => format!("copy to {name}"),
                Document::Quit => "quit".into(),
            };
            ui.label(14., 20., w - 28., Bold, 15., &format!("[+]  {file}"), GOLD);
            ui.label(
                14.,
                58.,
                w - 28.,
                Mono,
                15.,
                &format!("Save changes before you {next}?"),
                WHITE,
            );
            let y = if h < 124. { h - 32. } else { 81. };
            let width = ((w - 37.) / 3.).min(174.);
            for (i, (label, op, color)) in [
                ("[s] save", Control::Save, ACCENT),
                ("[d] discard", Control::Discard, RED),
                ("[esc] cancel", Control::Close, TEXT),
            ]
            .into_iter()
            .enumerate()
            {
                let x = 12. + i as f32 * (width + 6.);
                let hot = ui.target(x, y, width, 28., Action::Files(op));
                ui.box_at(
                    x,
                    y,
                    width,
                    28.,
                    if hot {
                        HOVER
                    } else if i == 0 {
                        ACTIVE
                    } else {
                        BAR
                    },
                );
                ui.center(x, y + 14., width - 4., Mono, 15., label, color);
            }
            if let Some(message) = notice {
                ui.label(14., 124., w - 28., Mono, 14., message, RED);
            }
            return;
        }
        let narrow = w < 820.;
        let width = ((w - 54.) / 5.).min(165.);
        for (i, (long, short, op)) in [
            ("open   ^O", "open", Control::Open),
            ("new   ^N", "new", Control::New),
            ("save as ^Shift S", "save as", Control::SaveAs),
            ("variant", "variant", Control::Variant),
            ("reload", "reload", Control::Reload),
        ]
        .into_iter()
        .enumerate()
        {
            button(
                ui,
                7. + i as f32 * width,
                6.,
                width - 4.,
                op,
                if narrow { short } else { long },
                ACCENT,
                self.mode == op,
            );
        }
        let close = ui.target(w - 36., 4., 32., 32., Action::Files(Control::Close));
        ui.icon(
            Icon::Close,
            w - 20.,
            20.,
            15.,
            if close { WHITE } else { MUTED },
        );
        let (prompt, verb) = match self.mode {
            Control::New | Control::Variant => ("name", "create"),
            Control::SaveAs => ("name", "save as"),
            _ => ("/", "open"),
        };
        let end = (w - 130.).max(w * 0.62);
        let x = if prompt == "/" { 35. } else { 64. };
        ui.box_at(10., 48., end - 16., 27., BASE);
        ui.box_at(10., 74., end - 16., 1., ACCENT);
        ui.label(17., 61., x - 18., Bold, 15., prompt, ACCENT);
        ui.input_text(x, 61., end - x - 15., &self.input.line, 15.);
        if self.input.line.text.is_empty() && end - x > 178. {
            ui.label(
                x + 16.,
                61.,
                end - x - 28.,
                Mono,
                14.,
                if self.mode == Control::Open {
                    "filter scenes"
                } else {
                    "new scene name"
                },
                DIM,
            );
        }
        let accept = format!("{verb}  Enter");
        button(
            ui,
            end,
            47.,
            w - end - 10.,
            Control::Submit,
            if w >= 540. { &accept } else { verb },
            ACCENT,
            true,
        );
        if let Some(message) = notice {
            ui.label(14., 91., w - 28., Mono, 14., message, RED);
            return;
        }
        if matches!(self.mode, Control::SaveAs | Control::Variant) {
            let linked = self.mode == Control::Variant;
            let path = format!("../{0}/{0}.scene.ron", self.input.line.text);
            ui.label(15., 98., w - 28., Mono, 15., &path, BLUE);
            ui.label(
                15.,
                127.,
                w - 28.,
                Mono,
                14.,
                if linked {
                    "Inherit the saved scene, including future changes."
                } else {
                    "Copy local assets and voxel edits. Keep shared layer references."
                },
                MUTED,
            );
            ui.label(
                15.,
                150.,
                w - 28.,
                Mono,
                14.,
                if linked {
                    "New overrides and brush strokes stay local by default."
                } else {
                    "The original scene stays unchanged."
                },
                MUTED,
            );
            return;
        }
        if self.filtered.is_empty() {
            ui.label(14., 96., w - 28., Mono, 14., "No matching scenes", DIM);
            return;
        }
        let visible = (((h - 82.) / 26.).floor() as usize).max(1);
        let offset = self.index.saturating_sub(visible - 1);
        for (i, &key) in self.filtered.iter().enumerate().skip(offset).take(visible) {
            let item = &self.entries[key];
            let y = 82. + (i - offset) as f32 * 26.;
            let selected = i == self.index;
            let hot = ui.target(7., y, w - 14., 26., Action::Files(Control::Select(i)));
            if selected || hot {
                ui.box_at(7., y, w - 14., 26., if selected { ACTIVE } else { HOVER });
            }
            if selected {
                ui.label(13., y + 13., 14., Bold, 15., ">", ACCENT);
            }
            let x = (w * 0.33).clamp(124., 277.);
            ui.label(
                31.,
                y + 13.,
                x - 36.,
                Mono,
                15.,
                &item.title,
                if selected { WHITE } else { TEXT },
            );
            if self.mode == Control::New && w > 768. {
                ui.label(x, y + 13., 157., Mono, 14., &item.value, PURPLE);
                ui.label(
                    x + 160.,
                    y + 13.,
                    w - x - 174.,
                    Mono,
                    14.,
                    &item.detail,
                    MUTED,
                );
            } else {
                ui.label(x, y + 13., w - x - 14., Mono, 14., &item.detail, MUTED);
            }
        }
        ui.scroll(82., h - 82., offset, self.filtered.len(), visible);
    }
}
