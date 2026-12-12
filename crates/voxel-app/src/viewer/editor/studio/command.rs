//! The prompt belongs to the window. Results reuse the bottom pane so the
//! scene camera, selection and inspector stay in place while typing.
use super::{draw::*, Action, Id, Input, KeyCode, Scene};
use std::collections::VecDeque;
use winit::keyboard::ModifiersState as Mods;

// Trailing space means completion continues with a name or value.
const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "world",
        "Inspect terrain, placement rules and authored layers",
        "o",
    ),
    ("generate ", "Edit the generator or a scatter rule", ""),
    ("sculpt ", "Brush into a voxel layer", ""),
    (
        "region",
        "Select a voxel region by corners or coordinates",
        "B",
    ),
    ("yank", "Copy a voxel region", "y"),
    ("cut", "Copy a region and carve air", "d"),
    ("paste", "Paste solid voxels from the clipboard", "p"),
    ("paste!", "Paste including air", ""),
    ("extract ", "Make a reusable model from voxels", "m"),
    ("layer ", "Choose the file for scene edits", ""),
    ("revert", "Revert selected entities in this file", ""),
    ("wlayer", "Save active scene layer only", ""),
    ("find ", "Jump to an entity by name or ID", "/"),
    ("browse", "Choose a source file for import", "i Tab"),
    ("new ", "Create a scene root", "n"),
    ("child ", "Create under the selected entity", "N"),
    ("add ", "Add a registered component", ""),
    ("remove ", "Remove a component", ""),
    (
        "select ",
        "Select one or more names or IDs, separated by commas",
        "v",
    ),
    ("group", "Group selected branches under a new parent", "^G"),
    ("ungroup", "Dissolve a transform-only parent", "^Shift+G"),
    ("parent ", "Reparent the selection without moving it", ""),
    ("move ", "Translate in world metres   :move X Y Z", ""),
    ("rotate ", "Rotate about the pivot   :rotate Y 45", ""),
    ("scale ", "Scale about the pivot   :scale 1.5", ""),
    ("rename ", "Set the selected entity's name", ""),
    ("duplicate", "Duplicate selected branches", "^D"),
    ("delete", "Delete selected branches", "Del"),
    ("enable", "Enable the selected branch", ""),
    ("disable", "Disable the selected branch", ""),
    ("grid", "Toggle work plane or :grid y 0 in metres", "\\"),
    ("frame", "Frame the selection", "f"),
    (
        "pilot ",
        "Look through a camera, or return to the scene",
        "v",
    ),
    ("align", "Align selected camera to the viewport", "^Sh-F"),
    ("spawn", "Set the selected camera as the Play view", ""),
    ("shot", "Align selected camera and use it for Play", ""),
    ("timeline", "Preview animation on the selected actor", "F8"),
    ("patrol", "Edit the selected formation route", ""),
    ("clip ", "Assign a clip to this actor", "Enter"),
    ("copyclip ", "Duplicate a voxel clip for this actor", "^D"),
    ("time ", "Seek to clip time in seconds", "t"),
    ("marker ", "Add a named animation event", "m"),
    ("key ", "Set XYZ offset and XYZ rotation in degrees", "i"),
    ("duration ", "Stretch the voxel clip and its events", "d"),
    ("menu", "Open the application menus", "F10"),
    ("place ", "Place a model or linked prefab", ""),
    ("prefab ", "Place a linked prefab", ""),
    ("export ", "Save this branch as a new prefab", ""),
    ("package", "Build and verify a project folder", ""),
    ("watch", "Linked import sources   notify | auto | off", ""),
    ("console", "Filter logs and copy messages", "^5"),
    ("messages", "Read messages from the editor and game", ""),
    ("profiler", "Inspect CPU, GPU and wall frame times", "^6"),
    ("changes", "Changed or missing import sources", ""),
    ("checktime", "Read linked source hashes again", ""),
    ("verify ", "Check an existing build", ""),
    ("uses", "Find references to the asset in focus", "U"),
    (
        "definitions",
        "Browse scene definitions and their users",
        "",
    ),
    (
        "inputs",
        "Find the scenes that depend on each project file",
        "",
    ),
    ("audit", "Review missing inputs and scene errors", ""),
    ("overrides", "Inspect and revert prefab changes", ""),
    ("fork ", "Create and switch to a linked prefab variant", ""),
    (
        "share",
        "Apply overrides to this prefab in the current layer",
        "",
    ),
    ("reset", "Revert linked member or instance overrides", ""),
    (
        "unpack",
        "Turn a linked instance into ordinary scene entities",
        "",
    ),
    ("import", "Import VOX, OBJ, GLB or WAV", "i"),
    ("mesh ", "Place a mesh actor", ""),
    ("rig ", "Place an animated voxel character", ""),
    ("formation ", "Place a group of voxel characters", ""),
    ("sound ", "Place a spatial sound", ""),
    (
        "listen ",
        "Preview a sound, or stop with no argument",
        "Space",
    ),
    ("cue ", "Bind a sound to the selected animation event", ""),
    ("brush ", "Set brush size in voxels", "b"),
    ("material ", "Brush with the chosen material", ""),
    ("editmat ", "Edit a palette entry", "m"),
    ("newmat ", "Add a palette entry", "M"),
    ("open", "Find and open another scene", "^O"),
    ("newscene", "Choose a starting world", "^N"),
    ("saveas", "Save an independent scene copy", "^Shift+S"),
    ("variant", "Create a scene linked to this saved world", ""),
    ("reload", "Reopen the current scene from disk", ""),
    ("quit", "Close the editor", ":q"),
    ("write", "Write modified source files", "^S"),
    ("undo", "Undo one edit", "u"),
    ("redo", "Redo one edit", "^R"),
    ("play", "Play a disposable copy of the scene", "F5"),
    ("settings", "Open graphics settings", "F2"),
    ("tree", "Focus the hierarchy", "^1"),
    ("scene", "Focus the viewport", "^2"),
    ("inspector", "Focus selected components", "^3"),
    ("assets", "Browse scene assets", "^4"),
    (
        "project",
        "Search the whole project   t:model  path:  is:source",
        "^Shift+P",
    ),
    (
        "collections",
        "Open saved asset sets and live searches",
        "b",
    ),
    (
        "sort",
        "Project order   match name type folder size latest uses",
        "S",
    ),
    ("wide", "Toggle the full-width bottom dock", "^W o"),
    ("layout", "Restore the default pane sizes", ""),
];

#[derive(Default)]
pub(super) struct Line {
    history: VecDeque<String>,
    walking: Option<(usize, String)>,
    results: Vec<Choice>,
    highlighted: Option<usize>,
    key: Option<(String, Option<Id>, u64)>,
    offset: usize,
    page: usize,
}
struct Choice {
    text: String,
    detail: String,
    hint: &'static str,
    run: bool,
}

impl Line {
    pub fn begin(&mut self) {
        self.walking = None;
        self.reset();
    }
    fn reset(&mut self) {
        self.key = None;
        self.highlighted = None;
        self.offset = 0;
    }

    pub fn remember(&mut self, cmd: &str) {
        let text = cmd.trim();
        if !text.is_empty() && self.history.back().is_none_or(|s| s != text) {
            if self.history.len() >= 100 {
                self.history.pop_front();
            }
            self.history.push_back(text.into());
        }
        self.begin();
    }
    fn assign(input: &mut Input, text: &str) {
        input.line = super::EditLine::new(text.to_owned(), false);
    }

    pub fn update(&mut self, scene: &Scene, selected: Option<Id>, input: &Input, h: f32) {
        self.page = (((h - 46.) / 26.).floor() as usize).max(1);
        if self.key.as_ref().is_some_and(|(last, id, rev)| {
            *last == input.line.text && *id == selected && *rev == scene.inspection_revision()
        }) {
            return;
        }
        self.key = Some((
            input.line.text.clone(),
            selected,
            scene.inspection_revision(),
        ));
        self.highlighted = None;
        self.offset = 0;
        self.results.clear();
        let text = input.line.text.trim_start();
        let Some((head, rest)) = text.split_once(char::is_whitespace) else {
            for &(cmd, detail, hint) in COMMANDS {
                if cmd.starts_with(text) {
                    self.results.push(Choice {
                        text: cmd.into(),
                        detail: detail.into(),
                        hint,
                        run: !cmd.ends_with(' ') && cmd != "delete",
                    });
                }
            }
            return;
        };
        let arg = rest.trim_start();
        let term = arg.to_ascii_lowercase();
        let matches = |s: &str| {
            term.is_empty()
                || s.as_bytes()
                    .windows(term.len())
                    .any(|w| w.eq_ignore_ascii_case(term.as_bytes()))
        };
        let selected = selected.and_then(|id| scene.row_of(id));
        let record = selected.map(|i| &scene.stage().entities()[i]);
        let mut add = |key: &str, detail: &str, run: bool| {
            self.results.push(Choice {
                text: format!("{head} {key}"),
                detail: detail.into(),
                hint: "",
                run,
            })
        };
        match head {
            "layer" | "layers" => {
                let stack = scene.stack();
                let dirty = stack.dirty();
                let owner = selected.map(|row| scene.stage().defining_layer(row));
                for i in (0..stack.file_layer_count()).rev() {
                    let l = &stack.layers()[i];
                    let file = super::layers::filename(scene, i);
                    let index = (i + 1).to_string();
                    let root = i + 1 == stack.file_layer_count();
                    if !(matches(&index)
                        || matches(&l.name)
                        || matches(&file)
                        || root && matches("root")
                        || owner == Some(i) && matches("source"))
                    {
                        continue;
                    }
                    let editable = stack.writable(i).is_ok();
                    let hint = if !editable {
                        "lock"
                    } else if i == stack.target() {
                        "write"
                    } else if root {
                        "root"
                    } else if owner == Some(i) {
                        "src"
                    } else {
                        "share"
                    };
                    let flag = if dirty.contains(&i) { "[+] " } else { "" };
                    let detail = format!(
                        "{flag}{file}   {} entities   {} overrides",
                        l.entities.len(),
                        l.over.entities.0.len()
                    );
                    self.results.push(Choice {
                        text: format!("layer {index}"),
                        detail,
                        hint,
                        run: true,
                    });
                }
            }
            "generate" | "gen" => {
                for (name, _) in scene.defs("layer") {
                    let Ok(params) = scene.layer_parameters(name) else {
                        continue;
                    };
                    for (key, value) in params.fields.0 {
                        let path = format!("{name}.{key}");
                        if matches(&path) {
                            add(
                                &format!("{path} "),
                                &format!("{}    {}", value.get_ron(), params.kind),
                                false,
                            );
                        }
                    }
                }
            }
            "sculpt" => {
                for name in scene.edit_layer_names().filter(|n| matches(n)) {
                    add(name, "Voxel layer", true);
                }
            }
            "find" | "select" | "parent" | "pilot" | "spawn" | "align" | "shot" => {
                if head == "parent" && matches("/") {
                    add("/", "Scene root", true);
                }
                let mut emitted = 0;
                for (i, r) in scene.stage().entities().iter().enumerate() {
                    if matches!(head, "pilot" | "spawn" | "align" | "shot")
                        && (r.parts.get("View").is_none() || !scene.stage().in_use(i))
                    {
                        continue;
                    }
                    if head == "parent" && Some(i) == selected {
                        continue;
                    }
                    if matches(&r.id.0) || matches(&r.name) {
                        add(
                            &r.id.0,
                            if r.name.is_empty() {
                                r.from.as_deref().unwrap_or("entity")
                            } else {
                                &r.name
                            },
                            true,
                        );
                        // Never build one UI string per unit in a large scene.
                        emitted += 1;
                        if emitted >= 128 {
                            break;
                        }
                    }
                }
            }
            "add" => {
                if let Some(r) = record {
                    if let Some((name, query)) = arg.split_once(char::is_whitespace) {
                        let kind = scene
                            .registry()
                            .part_kinds()
                            .find(|k| k.name.eq_ignore_ascii_case(name));
                        if let Some((kind, asset)) = kind.and_then(|k| k.from_asset.map(|a| (k, a)))
                        {
                            let term = query.trim().to_ascii_lowercase();
                            for (name, _) in scene
                                .defs(asset.kind)
                                .filter(|(n, _)| {
                                    term.is_empty() || n.to_ascii_lowercase().contains(&term)
                                })
                                .take(128)
                            {
                                let value = if name.starts_with(['(', '"']) || name.trim() != name {
                                    ron::to_string(name).unwrap_or_else(|_| name.to_owned())
                                } else {
                                    name.to_owned()
                                };
                                add(&format!("{} {value}", kind.name), asset.kind, true);
                            }
                            return;
                        }
                    }
                    for kind in scene.registry().part_kinds() {
                        if r.parts.get(kind.name).is_none() && matches(kind.name) {
                            if let Some(asset) = kind.from_asset {
                                add(kind.name, &format!("Choose {}   →", asset.kind), true);
                                continue;
                            }
                            let mut info = kind.fields().join("  ");
                            let default = kind.blank().is_some();
                            if !default {
                                info = format!("fields required   {info}");
                            }
                            add(kind.name, &info, default);
                        }
                    }
                }
            }
            "remove" => {
                if let Some(r) = record {
                    for (key, _) in r.parts.iter() {
                        if matches(key) {
                            add(key, "Remove component", false);
                        }
                    }
                }
            }
            "uses" => {
                for (kind, defs) in scene.stage().defs.iter() {
                    for (key, _) in defs.iter() {
                        let label = format!("{kind} {key}");
                        if matches(&label) {
                            add(&label, "Users of this definition", true);
                        }
                    }
                }
            }
            "material" | "editmat" => {
                for (key, _) in scene.defs("material") {
                    if matches(key) {
                        add(
                            key,
                            if head == "material" {
                                "Voxel brush"
                            } else {
                                "Edit material"
                            },
                            true,
                        );
                    }
                }
            }
            "listen" | "cue" => {
                for (key, _) in scene.defs("sound") {
                    if matches(key) {
                        add(key, "Spatial sound", true);
                    }
                }
            }
            "place" | "prefab" | "mesh" | "sound" | "rig" | "formation" => {
                for (kind, label) in [
                    ("model", "Voxel model"),
                    ("template", "Linked prefab"),
                    ("mesh", "Mesh actor"),
                    ("rig", "Voxel rig"),
                    ("sound", "Spatial sound"),
                ] {
                    let filter = match head {
                        "prefab" => "template",
                        "formation" => "rig",
                        _ => head,
                    };
                    if filter != "place" && filter != kind {
                        continue;
                    }
                    for (key, _) in scene.defs(kind) {
                        if matches(key) {
                            add(key, label, true);
                        }
                    }
                }
            }
            "new" | "child" => {
                for (kind, description) in [
                    ("empty", "Empty entity"),
                    ("camera", "Camera from viewport"),
                    ("light", "Point light"),
                    ("emitter", "Particle emitter"),
                ] {
                    if matches(kind) {
                        add(kind, description, true);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn scroll(&mut self, delta: isize) {
        self.offset = self
            .offset
            .saturating_add_signed(delta)
            .min(self.results.len().saturating_sub(self.page));
    }

    /// Retain the original set while cycling, including through intervening redraws.
    pub fn complete(&mut self, input: &mut Input, index: usize) -> bool {
        let Some(choice) = self.results.get(index) else {
            return false;
        };
        Self::assign(input, &choice.text);
        if let Some((key, _, _)) = &mut self.key {
            key.clone_from(&input.line.text);
        }
        self.highlighted = Some(index);
        self.offset = self
            .offset
            .clamp((index + 1).saturating_sub(self.page.max(1)), index);
        choice.run
    }

    pub fn key(&mut self, input: &mut Input, key: KeyCode, mods: Mods) -> bool {
        use KeyCode::*;
        match key {
            Tab | KeyP | KeyN if key == Tab || mods.control_key() => {
                let n = self.results.len();
                if n != 0 {
                    let backwards = key == KeyP || mods.shift_key();
                    let i = if backwards {
                        self.highlighted.map_or(n - 1, |i| (i + n - 1) % n)
                    } else {
                        self.highlighted.map_or(0, |i| (i + 1) % n)
                    };
                    self.complete(input, i);
                }
                true
            }
            ArrowUp | ArrowDown => {
                let n = self.history.len();
                let (index, draft) = self
                    .walking
                    .get_or_insert_with(|| (n, input.line.text.clone()));
                *index = if key == ArrowUp {
                    index.saturating_sub(1)
                } else {
                    (*index + 1).min(n)
                };
                Self::assign(input, self.history.get(*index).unwrap_or(draft));
                self.reset();
                true
            }
            _ => false,
        }
    }

    pub fn draw(&self, ui: &mut Ui, notice: Option<&str>) {
        ui.bar(true);
        let w = ui.w;
        ui.label(16., 20., 105., Bold, 16., ">_ command", ACCENT);
        if let Some(error) = notice {
            ui.label(130., 20., w - 148., Mono, 15., error, RED);
        } else if w > 410. {
            ui.label(
                141.,
                20.,
                w - 197.,
                Mono,
                14.,
                "Tab / S-Tab  complete    ↑ ↓  history    Enter  run    Esc  close",
                MUTED,
            );
            ui.center(
                w - 58.,
                20.,
                50.,
                Mono,
                14.,
                &self.results.len().to_string(),
                DIM,
            );
        }
        let slot = (w * 0.38).min(342.);
        for (i, item) in self
            .results
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(self.page)
        {
            let y = 44. + 26. * (i - self.offset) as f32;
            let hot = ui.target(4., y, w - 8., 26., Action::Complete(i));
            let selected = self.highlighted == Some(i);
            if hot || selected {
                ui.box_at(6., y, w - 12., 26., if selected { ACTIVE } else { HOVER });
            }
            ui.label(
                16.,
                y + 13.,
                slot - 20.,
                Mono,
                15.,
                &format!(":{}", item.text.trim_end()),
                if selected || hot { ACCENT } else { WHITE },
            );
            ui.label(
                slot,
                y + 13.,
                w - slot - 79.,
                Mono,
                14.,
                &item.detail,
                MUTED,
            );
            ui.center(w - 69., y + 13., 57., Mono, 14., item.hint, BLUE);
        }
        if self.results.is_empty() {
            ui.label(
                16.,
                65.,
                w - 32.,
                Mono,
                15.,
                "Enter to execute the command as typed",
                MUTED,
            );
        }
        ui.scroll(43., ui.h - 45., self.offset, self.results.len(), self.page);
    }
}
