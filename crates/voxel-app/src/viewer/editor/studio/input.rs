//! Route input to exactly one focused region. Text entry always wins over
//! Vim navigation, editor tools and flight keys.
use super::*;
use anyhow::{bail, ensure, Context};

use voxel_scene::{Change, Fields, Target};
use winit::keyboard::ModifiersState as Mods;

use crate::viewer::documents::Action as Document;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::viewer) enum Request {
    Document(Document),
    Handled,
    Changed,
    Frame,
    Settings,
    Play,
    Pause,
    Step,
}

impl From<bool> for Request {
    fn from(b: bool) -> Self {
        if b {
            Self::Changed
        } else {
            Self::Handled
        }
    }
}

impl Input {
    pub(super) fn new(prompt: Prompt, text: String, replace: bool) -> Self {
        Self {
            prompt,
            original: text.clone(),
            asset_position: None,
            target: None,
            field_target: None,
            generation: None,
            line: EditLine::new(text, replace),
        }
    }
}

impl Editor {
    pub(in crate::viewer::editor) fn stop_piloting(&mut self) {
        if self.studio.state.preview.take().is_some() {
            self.studio.state.dirty = true;
        }
    }

    pub(super) fn focus_dock(&mut self, focus: Focus) {
        let state = &mut self.studio.state;
        if focus != Focus::Viewport {
            state.sizes.solo = false;
        }
        state.focus = focus;
        state.cancel_motion();
        state.dirty = true;
    }

    pub(super) fn prompt(&mut self, p: Prompt, prefill: &str) -> Result<()> {
        let (focus, input) = match p {
            Prompt::Command => (
                self.studio.state.focus,
                Input::new(p, prefill.to_owned(), false),
            ),
            Prompt::Fields => (
                Focus::Inspector,
                Input::new(p, self.studio.state.inspector.query.clone(), true),
            ),
            Prompt::Tree => (
                Focus::Tree,
                Input::new(p, self.studio.state.tree.query.clone(), true),
            ),
            Prompt::Assets => {
                let g = &self.studio.state.gallery;
                let mut input = Input::new(p, g.query.clone(), true);
                input.asset_position = Some((g.selected, g.offset));
                (Focus::Assets, input)
            }
            Prompt::Log => (
                Focus::Assets,
                Input::new(
                    p,
                    self.studio
                        .state
                        .monitor()
                        .context("Open console first")?
                        .log
                        .query
                        .clone(),
                    true,
                ),
            ),
            Prompt::Output => (
                Focus::Assets,
                Input::new(p, self.studio.state.package_mut()?.output.clone(), true),
            ),
            Prompt::Collection(op) => (
                Focus::Assets,
                Input::new(p, self.studio.state.library.initial_name(op)?, true),
            ),
            Prompt::Project => {
                self.studio.state.library.sort_menu = None;
                let panel = &self.studio.state.library;
                let mut input = Input::new(p, panel.query().to_owned(), true);
                input.asset_position = Some(panel.position());
                (Focus::Assets, input)
            }
            Prompt::References => (
                Focus::Assets,
                Input::new(
                    p,
                    self.studio
                        .state
                        .references()
                        .context("Open references")?
                        .search()
                        .to_owned(),
                    true,
                ),
            ),
            Prompt::Patrol(field) => (
                Focus::Inspector,
                Input::new(p, self.route_value(field)?, true),
            ),
            Prompt::Timeline(field) => (
                Focus::Assets,
                self.studio
                    .state
                    .timeline
                    .as_mut()
                    .context("Open a clip first")?
                    .prompt(field)?,
            ),
            Prompt::Placement(f) => (
                Focus::Inspector,
                Input::new(p, self.placement_value(f)?, true),
            ),
            Prompt::Material(f) => (
                Focus::Inspector,
                self.studio
                    .state
                    .material
                    .as_mut()
                    .context("Open a material")?
                    .prompt(f)?,
            ),
            Prompt::Parameter(i) => {
                let panel = self
                    .studio
                    .state
                    .world
                    .as_mut()
                    .context("Select the scene root")?;
                (Focus::Inspector, panel.prompt(i)?)
            }
            Prompt::Value(i) => {
                let ins = &mut self.studio.state.inspector;
                let v = ins.get(i).context("No field selected")?.text.clone();
                ins.cursor = i;
                ins.step(0);
                let mut input = Input::new(p, v, true);
                input.field_target = ins.edit_target();
                (Focus::Inspector, input)
            }
        };
        self.focus_dock(focus);
        if p == Prompt::Assets {
            self.studio.state.timeline = None;
            self.studio.state.detail = None;
        }
        if p == Prompt::Command {
            if let Some(panel) = self.studio.state.timeline.as_mut() {
                panel.pause();
            }
            self.studio.state.line.begin();
        }
        self.studio.state.input = Some(input);
        self.status(None);
        Ok(())
    }

    fn filter_dock(&mut self, p: Prompt, value: &str) {
        let state = &mut self.studio.state;
        match p {
            Prompt::Log => {
                if let Some(Detail::Diagnostic(panel)) = &mut state.detail {
                    panel.log.query = value.into();
                    panel.log.filter();
                }
            }
            Prompt::Project => state.library.search(value),
            Prompt::Collection(library::NameOp::Filter) => state.library.filter_sets(value),
            Prompt::References => {
                if let Some(panel) = state.references_mut() {
                    panel.filter(value);
                }
            }
            Prompt::Fields => state.inspector.search(value),
            Prompt::Tree if state.tree.query != value => {
                state.tree.query.clear();
                state.tree.query.push_str(value);
                state.tree.offset = 0;
                state.tree.rebuild();
            }
            Prompt::Assets if state.gallery.query != value => {
                state.gallery.search(value.to_owned());
            }
            _ => return,
        }
        state.dirty = true;
    }

    fn edit_input(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        key: KeyCode,
        text: Option<&str>,
        mods: Mods,
    ) -> Result<Request> {
        let mut input = self.studio.state.input.take().unwrap();
        self.studio.state.dirty = true;
        if key == KeyCode::Escape {
            if matches!(input.prompt, Prompt::Placement(_)) {
                self.focus_dock(Focus::Viewport);
            }
            self.filter_dock(input.prompt, &input.original);
            if input.prompt == Prompt::Assets {
                self.studio.state.gallery.restore = input.asset_position;
            } else if input.prompt == Prompt::Project {
                if let Some(position) = input.asset_position {
                    self.studio.state.library.restore_position(position);
                }
            }
            self.status(None);
            return Ok(Request::Handled);
        }
        if input.prompt == Prompt::Command {
            let selected = self.selected_id();
            let state = &mut self.studio.state;
            state.line.update(
                scene,
                selected,
                &input,
                state.layout.assets.h as f32 / state.layout.scale as f32,
            );
            if state.line.key(&mut input, key, mods) {
                state.input = Some(input);
                self.notice = None;
                return Ok(Request::Handled);
            }
        }
        if matches!(key, KeyCode::Enter | KeyCode::NumpadEnter) {
            let result = (|| -> Result<Request> {
                let selected = self.inspected_id();
                self.studio.state.update(scene, selected, self.group.ids());
                match input.prompt {
                    Prompt::Tree => {
                        let tree = &self.studio.state.tree;
                        let first = scene
                            .stage()
                            .row(&tree.query)
                            .or_else(|| tree.edge(false))
                            .context("No matching entities")?;
                        if self.playing() {
                            self.inspect_play_entity(Some(scene.stage().id(first)));
                        } else {
                            self.select_dock_row(scene, live, first)?;
                        }
                    }
                    Prompt::Log | Prompt::References | Prompt::Project | Prompt::Fields => {}
                    Prompt::Collection(op) => {
                        self.studio.state.library.save_name(op, &input.line.text)?
                    }
                    Prompt::Output => self
                        .studio
                        .state
                        .package_mut()?
                        .edit_path(&input.line.text)?,
                    Prompt::Assets => {
                        self.studio.state.gallery.choose(0);
                    }
                    Prompt::Command => {
                        let request = self.ex(scene, live, &input.line.text)?;
                        self.studio.state.line.remember(&input.line.text);
                        return Ok(request);
                    }
                    Prompt::Timeline(field) => return self.timeline_edit(scene, field, &input),
                    Prompt::Placement(f) => self.placement_set(f, &input.line.text)?,
                    Prompt::Patrol(f) => self
                        .studio
                        .state
                        .route
                        .as_mut()
                        .context("Open a route")?
                        .enter(f, &input.line.text)?,
                    Prompt::Material(f) => {
                        self.studio
                            .state
                            .material
                            .as_mut()
                            .context("Material was closed")?
                            .enter(f, &input.line.text)?;
                        if mods.control_key() {
                            return self.material_control(scene, material::Control::Apply(false));
                        }
                    }
                    Prompt::Parameter(i) => return self.parameter_edit(scene, i, &input),
                    Prompt::Value(i) => {
                        ensure!(
                            input.field_target.is_some()
                                && input.field_target == self.studio.state.inspector.edit_target(),
                            "Scene or selection changed during edit. Esc to discard"
                        );
                        if let Some(change) =
                            self.studio
                                .state
                                .inspector
                                .change(scene, i, &input.line.text)?
                        {
                            self.apply_edit(scene, change)?;
                            return Ok(Request::Changed);
                        }
                    }
                }
                self.status(None);
                Ok(Request::Handled)
            })();
            if result.is_err() {
                self.studio.state.input = Some(input);
            }
            return result;
        }
        if let Err(error) = input.line.edit(key, text, mods) {
            self.studio.state.input = Some(input);
            return Err(error);
        }
        if input.prompt == Prompt::Command {
            self.studio.state.line.begin();
        }
        self.filter_dock(input.prompt, &input.line.text);
        self.studio.state.input = Some(input);
        self.notice = None;
        Ok(Request::Handled)
    }

    pub(super) fn select_dock_row(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        row: usize,
    ) -> Result<()> {
        self.cancel_drag();
        self.cancel_assets();
        self.close_brush();
        self.stop_piloting();
        self.select_row(scene, live, row)?;
        self.status(None);
        self.invalidate_handles();
        Ok(())
    }

    pub(super) fn range_to(
        &mut self,
        scene: &Scene,
        live: Option<&Live>,
        target: Id,
    ) -> Result<()> {
        let anchor = self
            .group
            .anchor
            .or_else(|| self.selected_id())
            .unwrap_or(target);
        let visual = self.group.visual;
        let ids = self.studio.state.tree.range(scene, anchor, target);
        self.select_ids(scene, live, ids)?;
        self.group.anchor = Some(anchor);
        self.group.visual = visual;
        self.status(None);
        Ok(())
    }

    pub(super) fn open_dock_asset(&mut self, scene: &Scene) -> Result<()> {
        let (kind, name) = self
            .studio
            .state
            .gallery
            .get()
            .cloned()
            .context("No asset selected")?;
        self.close_world();
        match kind {
            Filter::Models | Filter::Prefabs => {
                if kind == Filter::Prefabs {
                    self.dock_template(scene, &name)?;
                } else {
                    self.dock_asset(scene, &name)?;
                    if let Some(members) = self.dock_members() {
                        self.cancel_assets();
                        self.focus_dock(Focus::Assets);
                        self.studio.state.gallery.members(name, members);
                        self.status(Some("Choose a model    Backspace  Up".into()));
                        return Ok(());
                    }
                }
                self.focus_dock(Focus::Viewport);
                self.status(Some(format!(
                    "Place {name}    Click a surface    Esc  Cancel"
                )));
            }
            Filter::Rigs => {
                self.dock_rig(scene, &name, false)?;
                self.focus_dock(Focus::Viewport);
                self.status(Some(format!(
                    "Place {name}    G  formation    L  clip    Esc  cancel"
                )));
            }
            Filter::Meshes | Filter::Sounds => {
                let kind = kind.media().unwrap();
                let media = self.studio.state.gallery.media.choice(scene, kind, &name)?;
                self.dock_media(scene, media)?;
                self.focus_dock(Focus::Viewport);
                self.status(Some(format!(
                    "Place {name}    Click a surface or drop onto a parent    Esc  Cancel"
                )));
            }
            Filter::Materials => {
                self.cancel_assets();
                self.arm_material(scene, &name)?;
                self.focus_dock(Focus::Viewport);
            }
            Filter::All => unreachable!(),
        }
        Ok(())
    }

    pub(super) fn perform(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        action: Action,
    ) -> Result<Request> {
        use KeyCode::*;
        self.studio.state.dirty = true;
        if matches!(
            action,
            Action::Filter(_)
                | Action::AssetList
                | Action::InspectAsset(_)
                | Action::Asset(_)
                | Action::Import
                | Action::Reimport
                | Action::Brush(_)
                | Action::Region(_)
                | Action::Material(_)
        ) {
            self.studio.state.timeline = None;
            self.studio.state.detail = None;
        }
        let key = match action {
            Action::Key(c) => Some((c, Mods::empty())),
            Action::Undo => Some((KeyZ, Mods::CONTROL)),
            Action::Redo => Some((KeyY, Mods::CONTROL)),
            Action::Duplicate => Some((KeyD, Mods::CONTROL)),
            Action::Delete => Some((Delete, Mods::empty())),
            Action::Save => Some((KeyS, Mods::CONTROL)),
            _ => None,
        };
        if let Some((c, m)) = key {
            if m.is_empty() && matches!(c, KeyW | KeyE | KeyR | KeyB) {
                self.cancel_assets();
                self.close_browser();
                if c != KeyB {
                    self.close_brush();
                }
                self.focus_dock(Focus::Viewport);
            }
            let changed = self.key(scene, c, m)?;
            if changed {
                self.studio.state.gallery.invalidate();
            }
            return Ok(changed.into());
        }
        match action {
            Action::Menu(t) => self.show_menu(t, None),
            Action::MenuRow(i) => return self.choose_menu(scene, live, i),
            Action::MenuDismiss => self.dismiss_menu(),
            Action::Caret(_) | Action::Scroll(_) | Action::MenuInside => {}
            Action::Read(index) => {
                self.focus_dock(Focus::Inspector);
                self.studio.state.inspector.cursor = index;
                self.studio.state.inspector.step(0);
            }
            Action::Timeline(op) => return self.timeline_control(scene, live, op),
            Action::Prefab(op) => return self.prefab_control(scene, live, op),
            Action::Package(op) => return self.package_control(scene, op),
            Action::Diagnostic(op) => return self.diagnostic(op),
            Action::Sources(op) => return self.sources_control(scene, op),
            Action::References(op) => return self.references_control(scene, live, op),
            Action::Placement(op) => return self.placement_control(scene, op),
            Action::Patrol(op) => return self.patrol_control(scene, op),
            Action::Material(op) => return self.material_control(scene, op),
            Action::Property(op) => {
                return self.control_with(scene, live.map(|l| &l.animation.meshes), op)
            }
            Action::Grid => self.set_grid("")?,
            Action::World => self.show_world(scene),
            Action::TargetLayer(index) => self.target_layer(scene, index)?,
            Action::Revert => return self.layer_command(scene, "revert", ""),
            Action::CloseWorld => {
                self.close_world();
                self.focus_dock(Focus::Inspector);
            }
            Action::PromptGenerate => self.prompt(Prompt::Command, "generate ")?,
            Action::WriteLayer(name) => {
                if self.brush.is_none() {
                    self.toggle_brush(scene);
                }
                if let Some(brush) = self.brush.as_mut() {
                    brush.choose_layer(&name)?;
                }
                self.focus_dock(Focus::Viewport);
            }
            Action::Files(op) => return self.file_control(scene, op),
            Action::Play => return Ok(Request::Play),
            Action::Pause => return Ok(Request::Pause),
            Action::Step => return Ok(Request::Step),
            Action::Frame => return Ok(Request::Frame),
            Action::Settings => return Ok(Request::Settings),
            Action::Focus(f) => {
                if f == Focus::Inspector {
                    self.close_brush();
                }
                self.focus_dock(f)
            }
            Action::SizePrompt => self.prompt(Prompt::Command, "brush ")?,
            Action::Region(op) => return self.run_region(scene, op),
            Action::Brush(action) => {
                if self.brush.is_none() {
                    self.toggle_brush(scene);
                }
                self.brush.as_mut().unwrap().configure(action)?;
                self.focus_dock(Focus::Viewport);
                self.status(None);
            }
            Action::Prompt(p) => self.prompt(p, "")?,
            Action::Clear(p) => self.filter_dock(p, ""),
            Action::Wide => {
                self.focus_dock(Focus::Assets);
                self.studio.state.sizes.wide ^= true;
            }
            Action::Solo => {
                self.focus_dock(Focus::Viewport);
                self.studio.state.sizes.solo ^= true;
            }
            Action::Quality => {
                self.studio.state.quality = Some(match self.studio.state.rate() {
                    TraceRate::Quarter => TraceRate::Eighth,
                    TraceRate::Eighth => TraceRate::Sixteenth,
                    TraceRate::Sixteenth => TraceRate::Full,
                    TraceRate::Full => TraceRate::Half,
                    _ => TraceRate::Quarter,
                });
            }
            Action::Create | Action::Child => {
                self.cancel_assets();
                self.close_brush();
                self.prompt(
                    Prompt::Command,
                    if action == Action::Child {
                        "child "
                    } else {
                        "new "
                    },
                )?;
            }
            Action::Source(op) => {
                if let Some(input) = self.palette.as_mut().and_then(|p| p.import.as_mut()) {
                    if let Some(picker) = input.picker.as_mut() {
                        let outcome = picker.act(op)?;
                        input.choose(outcome);
                        self.status(None);
                    }
                }
            }
            Action::ImportKey(key) => {
                if let Some(changed) = self.import_key(scene, key, None, Mods::empty()) {
                    return changed.map(Into::into);
                }
            }
            Action::Listen(i) => {
                let g = &mut self.studio.state.gallery;
                g.choose(i);
                let (Filter::Sounds, name) = g.get().cloned().context("Choose a sound")? else {
                    return Ok(Request::Handled);
                };
                self.focus_dock(Focus::Assets);
                self.listen(scene, &name)?;
            }
            Action::Reimport => {
                let (kind, name) = self
                    .studio
                    .state
                    .gallery
                    .get()
                    .cloned()
                    .context("Select a file model")?;
                if let Some(media) = kind.media() {
                    self.reimport_media(scene, media, &name)?;
                    self.focus_dock(Focus::Assets);
                    return Ok(Request::Handled);
                }
                ensure!(kind == Filter::Models, "Select a file asset");
                self.dock_asset(scene, &name)?;
                if let Err(error) = self.asset_key(scene, KeyR, Mods::empty()) {
                    self.cancel_assets();
                    return Err(error);
                }
                self.focus_dock(Focus::Assets);
            }
            Action::Import => {
                self.cancel_assets();
                self.toggle_assets(scene)?;
                self.asset_key(scene, KeyI, Mods::empty())?;
                self.focus_dock(Focus::Assets);
            }
            Action::Entity(id) => {
                self.focus_dock(Focus::Tree);
                if let Some(row) = scene.row_of(id) {
                    self.select_dock_row(scene, live, row)?;
                }
            }
            Action::Expand(id) => {
                self.focus_dock(Focus::Tree);
                self.studio.state.tree.toggle(id);
            }
            Action::Collapse => self.studio.state.tree.collapse_all(),
            Action::Filter(filter) => {
                self.focus_dock(Focus::Assets);
                self.studio.state.gallery.filter(filter);
            }
            Action::Project(control) => return self.library_control(scene, control),
            Action::AssetList => {
                self.focus_dock(Focus::Assets);
                let gallery = &mut self.studio.state.gallery;
                gallery.list = !gallery.list;
            }
            Action::InspectAsset(i) => {
                self.focus_dock(Focus::Assets);
                self.studio.state.gallery.choose(i);
            }
            Action::Asset(i) => {
                self.focus_dock(Focus::Assets);
                self.studio.state.gallery.choose(i);
                self.open_dock_asset(scene)?;
            }
            Action::EditShared => {
                ensure!(self.group.multiple(), "Select several entities first");
                self.focus_dock(Focus::Inspector);
                let ins = &mut self.studio.state.inspector;
                if ins.shared() {
                    ins.active_only();
                } else {
                    ins.edit_selection(self.group.ids());
                }
                self.studio.state.dirty = true;
            }
            Action::Toggle(i) => {
                self.focus_dock(Focus::Inspector);
                self.studio.state.inspector.toggle(i);
            }
            Action::Enabled => {
                let id = self.selected_id().context("Select an entity")?;
                let rec = &scene.stage().entities()[scene.row_of(id).context("Entity removed")?];
                let change = Change::SetOff {
                    target: Target::Entity(rec.id.clone()),
                    off: !rec.off,
                };
                self.apply_and_select(scene, change, Some(id))?;
                return Ok(Request::Changed);
            }
            Action::AddPart => self.prompt(Prompt::Command, "add ")?,
            Action::RemovePart(kind) => self.prompt(Prompt::Command, &format!("remove {kind}"))?,
            Action::Camera(op) => return self.camera_command(scene, live, op, ""),
            _ => unreachable!(),
        }
        Ok(Request::Handled)
    }
}

impl Editor {
    pub(super) fn ex(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        cmd: &str,
    ) -> Result<Request> {
        let (head, arg) = cmd
            .trim()
            .split_once(char::is_whitespace)
            .map_or((cmd.trim(), ""), |(a, b)| (a, b.trim()));
        let action = match head {
            "sort" => {
                let order = library::Order::parse(arg)
                    .context("Use sort match, name, type, folder, size, latest or uses")?;
                self.library_control(scene, library::Control::Open)?;
                return self.library_control(scene, library::Control::Sort(order));
            }
            "collections" => {
                self.library_control(scene, library::Control::Open)?;
                let response =
                    self.library_control(scene, library::Control::Sets(library::SetOp::Show))?;
                self.studio.state.library.filter_sets(arg);
                return Ok(response);
            }
            "project" => {
                let result = self.library_control(scene, library::Control::Open)?;
                if !arg.is_empty() {
                    self.studio.state.library.search_project(arg);
                }
                return Ok(result);
            }
            "definitions" | "uses" | "inputs" | "audit" => {
                return self.find_references(scene, head, arg)
            }
            "console" | "messages" | "profile" | "profiler" => {
                let profile = matches!(head, "profile" | "profiler");
                let mode = if profile {
                    diagnostics::Mode::Profile
                } else {
                    diagnostics::Mode::Console
                };
                ensure!(
                    !profile || matches!(arg, "" | "clear"),
                    "Use :profiler or :profiler clear"
                );
                let req = self.diagnostic(diagnostics::Control::Open(mode))?;
                if arg == "clear" {
                    return self.diagnostic(diagnostics::Control::Clear);
                }
                if !arg.is_empty() {
                    self.filter_dock(Prompt::Log, arg);
                }
                return Ok(req);
            }
            "watch" | "changes" | "checktime" => return self.watch_command(head, arg),
            "package" | "verify" => return self.open_package(scene, arg, head == "verify"),
            "menu" => Action::Menu(menu::Tab::File),
            n if !n.is_empty() && arg.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                self.jump_line(scene, live, n.parse()?)?;
                return Ok(Request::Handled);
            }
            "open" | "e" | "edit" if arg.is_empty() => Action::Files(files::Control::Open),
            "open" | "e" | "edit" | "e!" if !arg.is_empty() => {
                return Ok(self.request_document(scene, Document::Open(arg.into()), head == "e!"))
            }
            "reload" | "e!" => {
                return Ok(self.request_document(scene, Document::Reload, head == "e!"))
            }
            "q" | "quit" | "q!" => {
                return Ok(self.request_document(scene, Document::Quit, head == "q!"))
            }
            "wq" | "x" => {
                self.check_routes("Save")?;
                scene.save()?;
                return Ok(Request::Document(Document::Quit));
            }
            "saveas" | "sav" | "w" | "write" if !arg.is_empty() => {
                return Ok(self.request_document(scene, Document::SaveAs(arg.into()), false))
            }
            "saveas" | "sav" => Action::Files(files::Control::SaveAs),
            "variant" if !arg.is_empty() => {
                return Ok(self.request_document(scene, Document::Variant(arg.into()), false))
            }
            "variant" => Action::Files(files::Control::Variant),
            "newscene" if arg.is_empty() => Action::Files(files::Control::New),
            "newscene" => {
                let (recipe, name) = arg
                    .split_once(char::is_whitespace)
                    .context("newscene <template> <name>")?;
                return Ok(self.request_document(
                    scene,
                    Document::Create {
                        recipe: recipe.into(),
                        name: name.trim().into(),
                    },
                    false,
                ));
            }
            "w" | "write" | "save" => Action::Save,
            "u" | "undo" => Action::Undo,
            "redo" => Action::Redo,
            "play" => Action::Play,
            "f" | "frame" => Action::Frame,
            "pilot" | "align" | "spawn" | "shot" => {
                let op = match head {
                    "pilot" => cameras::Command::Pilot,
                    "align" => cameras::Command::Align,
                    "spawn" => cameras::Command::Spawn,
                    _ => cameras::Command::Shot,
                };
                return self.camera_command(scene, live, op, arg);
            }
            "" => return Ok(Request::Handled),
            "help" => Action::Prompt(Prompt::Command),
            "delete" => Action::Delete,
            "new" | "child" if arg.is_empty() => {
                if head == "child" {
                    Action::Child
                } else {
                    Action::Create
                }
            }
            "new" | "child" => {
                let (kind, name) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
                let eye = self.studio.state.camera.context("Viewport not ready")?;
                self.stop_piloting();
                self.cancel_assets();
                self.close_brush();
                self.create_docked(scene, eye, head == "child", kind, name)?;
                self.focus_dock(Focus::Inspector);
                return Ok(Request::Changed);
            }
            "overrides" if arg.is_empty() => Action::Prefab(prefab::Control::Open),
            "fork" => return self.publish_prefab(scene, Some(arg)),
            "share" if arg.is_empty() => return self.publish_prefab(scene, None),
            "enable" | "disable" | "reset" | "unpack" | "export" => {
                let id = self.selected_id().context("Select an entity")?;
                let change = match head {
                    "reset" => scene.reset_template_overrides(id)?,
                    "unpack" => scene.unpack_instance(id)?,
                    "export" => scene.export_template(id, arg)?.1,
                    _ => Change::SetOff {
                        target: Target::Entity(
                            scene.id_text(id).context("unknown entity")?.clone(),
                        ),
                        off: head == "disable",
                    },
                };
                self.apply_and_select(scene, change, Some(id))?;
                if head == "export" {
                    self.studio.state.timeline = None;
                    self.studio.state.detail = None;
                    self.focus_dock(Focus::Assets);
                    let g = &mut self.studio.state.gallery;
                    g.filter(Filter::Prefabs);
                    g.search(String::new());
                    g.update(scene, 0., 0.);
                    g.find(arg);
                    self.status(Some(format!("Exported linked prefab {arg}")));
                }
                return Ok(Request::Changed);
            }
            "duplicate" => Action::Duplicate,
            "region" | "yank" | "cut" | "paste" | "paste!" | "extract" => {
                return self.region_command(scene, head, arg)
            }
            "brush" if arg.is_empty() => Action::Key(KeyCode::KeyB),
            "brush" => Action::Brush(ToolAction::Size(
                arg.parse().context("Enter a brush size in voxels")?,
            )),
            "editmat" | "newmat" => return self.start_material(scene, head == "newmat", arg),
            "material" => {
                ensure!(
                    scene.material(arg).is_some_and(|id| id != 0),
                    "Unknown solid material"
                );
                self.arm_material(scene, arg)?;
                self.focus_dock(Focus::Viewport);
                return Ok(Request::Handled);
            }
            "browse" => {
                if arg.is_empty() {
                    self.perform(scene, live, Action::Import)?;
                } else {
                    self.import_dropped(scene, std::path::Path::new(arg))?;
                    self.focus_dock(Focus::Assets);
                }
                Action::ImportKey(KeyCode::Tab)
            }
            "import" if arg.is_empty() => Action::Import,
            "import" => {
                self.import_dropped(scene, std::path::Path::new(arg))?;
                return Ok(Request::Handled);
            }
            "select" if arg.contains(',') => {
                let ids = arg
                    .split(',')
                    .map(|v| resolve_entity(scene, v.trim()))
                    .collect::<Result<Vec<_>>>()?;
                self.cancel_assets();
                self.close_brush();
                self.stop_piloting();
                self.select_ids(scene, live, ids)?;
                self.focus_dock(Focus::Tree);
                self.status(None);
                return Ok(Request::Handled);
            }
            "group" | "ungroup" | "move" | "rotate" | "scale" => {
                return self.arrange(scene, head, arg);
            }
            "find" | "select" => Action::Entity(resolve_entity(scene, arg)?),
            "listen" => {
                self.listen(scene, arg)?;
                return Ok(Request::Handled);
            }
            "place" | "prefab" | "mesh" | "sound" | "rig" | "formation" => {
                self.studio.state.timeline = None;
                self.studio.state.detail = None;
                let g = &mut self.studio.state.gallery;
                g.query.clear();
                g.filter(match head {
                    "prefab" => Filter::Prefabs,
                    "rig" | "formation" => Filter::Rigs,
                    "mesh" => Filter::Meshes,
                    "sound" => Filter::Sounds,
                    _ => Filter::All,
                });
                g.update(scene, 0., 0.);
                if !g.find(arg) && head == "place" {
                    if let Some((prefix, _)) = arg.rsplit_once('/') {
                        g.members(prefix.into(), scene.placement_models(prefix)?);
                        g.update(scene, 0., 0.);
                    }
                }
                ensure!(g.find(arg), "No placeable asset named {arg}");
                if head == "formation" {
                    self.dock_rig(scene, arg, true)?;
                    self.focus_dock(Focus::Viewport);
                    self.status(Some(format!(
                        "Place {arg} formation    G  single    L  clip    Esc  cancel"
                    )));
                } else {
                    self.open_dock_asset(scene)?;
                }
                return Ok(Request::Handled);
            }
            "parent" => {
                let parent = if matches!(arg, "" | "/") {
                    None
                } else {
                    Some(resolve_entity(scene, arg)?)
                };
                return self.move_under(scene, parent);
            }
            "rename" | "add" | "remove" => {
                let id = self.selected_id().context("Select an entity")?;
                let row = scene.row_of(id).context("No such entity")?;
                let rec = &scene.stage().entities()[row];
                let change = match head {
                    "rename" => Change::Rename {
                        id: rec.id.clone(),
                        name: arg.to_owned(),
                    },
                    _ => {
                        let (kind, data) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
                        ensure!(
                            !kind.is_empty(),
                            "Enter a component name, e.g. Light or View"
                        );
                        let kind = match kind {
                            "light" => "Light",
                            "camera" | "view" => "View",
                            "transform" => "Transform",
                            _ => kind,
                        };
                        let adding = head == "add";
                        let kind = if adding {
                            scene
                                .registry()
                                .part_kinds()
                                .find(|k| k.name.eq_ignore_ascii_case(kind))
                                .context("Unknown component kind")?
                                .name
                        } else {
                            kind
                        };
                        ensure!(
                            rec.parts.get(kind).is_some() != adding,
                            "Component {kind} is {}",
                            if adding { "already present" } else { "absent" }
                        );
                        let fields = if !adding {
                            None
                        } else {
                            let part = scene
                                .registry()
                                .part_kind(kind)
                                .context("Unknown component")?;
                            let data = data.trim();
                            if data.starts_with('(') {
                                Some(ron::from_str::<Fields>(data)?)
                            } else if let Some(asset) = part.from_asset {
                                if data.is_empty() {
                                    ensure!(
                                        scene.defs(asset.kind).next().is_some(),
                                        "No {} assets in this scene",
                                        asset.kind
                                    );
                                    self.prompt(Prompt::Command, &format!("add {kind} "))?;
                                    return Ok(Request::Handled);
                                }
                                let name = if data.starts_with('"') {
                                    ron::from_str::<String>(data)?
                                } else {
                                    data.to_owned()
                                };
                                ensure!(
                                    scene.defs(asset.kind).any(|(n, _)| n == name),
                                    "Unknown {} {name}",
                                    asset.kind
                                );
                                Some((asset.build)(scene, id, &name)?)
                            } else if data.is_empty() {
                                Some(part.blank().with_context(|| {
                                    format!(
                                        "{kind} needs fields. Supply a RON struct after its name"
                                    )
                                })?)
                            } else {
                                Some(ron::from_str::<Fields>(data)?)
                            }
                        };
                        Change::SetPart {
                            target: Target::Entity(rec.id.clone()),
                            kind: kind.into(),
                            fields,
                        }
                    }
                };
                self.apply_and_select(scene, change, Some(id))?;
                return Ok(Request::Changed);
            }
            "world" => Action::World,
            "layer" | "layers" | "revert" | "wlayer" => {
                return self.layer_command(scene, head, arg)
            }
            "generate" | "gen" if arg.is_empty() => Action::PromptGenerate,
            "generate" | "gen" => return self.generate(scene, arg),
            "sculpt" => Action::WriteLayer(arg.into()),
            "tree" => Action::Focus(Focus::Tree),
            "assets" => {
                self.studio.state.timeline = None;
                self.studio.state.detail = None;
                Action::Focus(Focus::Assets)
            }
            "patrol" if arg.is_empty() => Action::Patrol(patrol::Control::Open),
            "timeline" => return self.open_timeline(scene, live, arg),
            "clip" => {
                if !arg.is_empty() {
                    self.open_timeline(scene, live, arg)?;
                }
                Action::Timeline(timeline::Control::Assign)
            }
            "marker" | "duration" | "key" | "copyclip" | "time" | "cue" => {
                return self.timeline_command(scene, live, head, arg)
            }
            "inspector" => Action::Focus(Focus::Inspector),
            "scene" => Action::Focus(Focus::Viewport),
            "grid" => {
                self.set_grid(arg)?;
                return Ok(Request::Handled);
            }
            "settings" => Action::Settings,
            "wide" => Action::Wide,
            "layout" => {
                self.studio.state.sizes = Sizes::default();
                Action::Focus(Focus::Viewport)
            }
            _ => bail!("Unknown command {head:?}"),
        };
        self.perform(scene, live, action)
    }

    fn set_grid(&mut self, arg: &str) -> Result<()> {
        use voxel_engine::grid::{Axis, Plane};
        let state = &mut self.studio.state;
        let on = match arg.trim() {
            "" => !state.grid,
            "on" => true,
            "off" => false,
            value => {
                let mut args = value.split_whitespace();
                let axis = match args.next() {
                    Some("x" | "X") => Axis::X,
                    Some("y" | "Y") => Axis::Y,
                    Some("z" | "Z") => Axis::Z,
                    _ => bail!("Use :grid x|y|z [metres]  or  :grid off"),
                };
                let m: f64 = args
                    .next()
                    .unwrap_or("0")
                    .parse()
                    .context("Expected a coordinate in metres")?;
                let level = (m / f64::from(voxel_engine::VOXEL_SIZE_M)).round();
                ensure!(
                    level.is_finite()
                        && level.abs() <= (1u64 << 51) as f64
                        && args.next().is_none(),
                    "Invalid plane coordinate"
                );
                state.plane = Plane {
                    axis,
                    level: level as i64,
                };
                true
            }
        };
        state.grid = on;
        state.dirty = true;
        let plane = state.plane;
        self.invalidate_handles();
        self.status(Some(if on {
            format!(
                "Grid  {:?} = {} m   :grid x|y|z [metres]   \\  Hide",
                plane.axis,
                plane.metres()
            )
        } else {
            "Grid off".into()
        }));
        Ok(())
    }

    pub fn dock_key(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        key: KeyCode,
        text: Option<&str>,
        mods: Mods,
        repeat: bool,
    ) -> Result<Option<Request>> {
        use KeyCode::*;
        if !self.docked() || self.graphics_open() || self.rebuilding() {
            return Ok(None);
        }
        if self.playing() {
            if !self.studio.state.play_captured {
                if self.studio.state.input.is_some() && !matches!(key, F5 | F6 | F7) {
                    return self.edit_input(scene, live, key, text, mods).map(Some);
                }
                if let Some(op) = self.diagnostic_key(key, mods, false, None, repeat) {
                    return self.diagnostic(op).map(Some);
                }
                if let Some(request) = self.play_nav(scene, key, mods, repeat)? {
                    return Ok(Some(request));
                }
            }
            return Ok(match key {
                F5 | Tab | F6 | F7 if repeat => Some(Request::Handled),
                F5 | Tab => Some(Request::Play),
                F6 => Some(Request::Pause),
                F7 => Some(Request::Step),
                _ => None,
            });
        }
        if self.studio.state.library.reviewing() {
            let Some(action) = self.studio.state.library.batch_key(key, repeat) else {
                return Ok(Some(Request::Handled));
            };
            return self.perform(scene, live, action).map(Some);
        }
        if self.studio.state.menu.is_some() {
            return self.menu_key(scene, live, key, mods, repeat).map(Some);
        }
        if self.studio.state.files.is_some() {
            return self.files_key(scene, key, text, mods, repeat).map(Some);
        }
        if self.studio.state.input.is_some() {
            return Ok(Some(self.edit_input(scene, live, key, text, mods)?));
        }
        if self.studio.state.route.is_some() {
            return self.patrol_key(scene, key, mods, repeat).map(Some);
        }
        if self.studio.state.control.is_some() || self.studio.state.scrub.is_some() {
            return self.control_key(scene, key, text, mods).map(Some);
        }
        if self
            .studio
            .state
            .timeline
            .as_ref()
            .is_some_and(timeline::Panel::dragging)
        {
            if key == Escape {
                self.dock_release();
            }
            return Ok(Some(Request::Handled));
        }
        if self.studio.state.material.is_some() {
            return self.material_key(scene, key, mods, repeat).map(Some);
        }
        if self.drawing_slab()
            || self.marquee.is_some()
            || self.studio.state.row_drag.is_some()
            || self.studio.state.asset_drag.is_some()
        {
            if key == Escape {
                self.cancel_drag();
            }
            return Ok(Some(Request::Handled));
        }
        if self.drag.is_some() || self.browser.as_ref().is_some_and(|b| b.editing_text()) {
            return Ok(None);
        }
        // Tab completes active prompts first. In plain editing it never
        // falls through to the standalone viewer's pause/resume binding.
        if key == Tab {
            if !repeat {
                let order = [
                    Focus::Tree,
                    Focus::Viewport,
                    Focus::Inspector,
                    Focus::Assets,
                ];
                let index = order
                    .iter()
                    .position(|&f| f == self.studio.state.focus)
                    .unwrap();
                let delta = if mods.shift_key() { order.len() - 1 } else { 1 };
                self.focus_dock(order[(index + delta) % order.len()]);
            }
            return Ok(Some(Request::Handled));
        }
        // A modifier's own keydown must leave a count or chord alive for
        // the following key (3G, zM). Gameplay still sees the real events.
        if matches!(
            key,
            ShiftLeft
                | ShiftRight
                | ControlLeft
                | ControlRight
                | AltLeft
                | AltRight
                | SuperLeft
                | SuperRight
        ) {
            return Ok(Some(Request::Handled));
        }
        // Several keyboard events can arrive between presentations.
        // Update row and field indices before acting on another motion.
        let selected = self.selected_id();
        self.studio.state.update(scene, selected, self.group.ids());
        let focus = self.studio.state.focus;
        if self.palette.is_none()
            && self.browser.is_none()
            && self.studio.state.count_digit(key, mods)
        {
            return Ok(Some(Request::Handled));
        }
        let state = &mut self.studio.state;
        let chord = state.chord.take();
        let count = state.count.take();
        if chord.is_some() || count.is_some() {
            state.repaint |= STATUS;
            if key == Escape {
                return Ok(Some(Request::Handled));
            }
        }
        if chord == Some(KeyZ) && focus == Focus::Tree {
            self.fold_motion(scene, live, key, mods)?;
            return Ok(Some(Request::Handled));
        }
        let by = count.unwrap_or(1).max(1) as isize;
        let shift = mods.shift_key();
        let plain = mods.is_empty();
        let handle = Some(Request::Handled);
        if chord.is_none() {
            if let Some(op) = self.region_key(key, mods) {
                if repeat && !matches!(op, RegionOp::Adjust(..) | RegionOp::Translate(..)) {
                    return Ok(handle);
                }
                return self.perform(scene, live, Action::Region(op)).map(Some);
            }
        }
        if let Some(action) = self.placement_key(key, mods) {
            if repeat && !matches!(key, PageUp | PageDown) {
                return Ok(handle);
            }
            return self.perform(scene, live, action).map(Some);
        }
        if chord.is_none() {
            if let Some(action) = self.timeline_key(key, mods, by, repeat) {
                return self.perform(scene, live, action).map(Some);
            }
        }
        if chord != Some(KeyW) {
            if let Some(action) = self.library_key(key, mods, chord == Some(KeyG), count, repeat) {
                return self.perform(scene, live, action).map(Some);
            }
            if let Some(op) = self.diagnostic_key(key, mods, chord == Some(KeyG), count, repeat) {
                return self.diagnostic(op).map(Some);
            }
            if let Some(op) = self.sources_key(key, mods, chord == Some(KeyG), count, repeat) {
                return self.perform(scene, live, op).map(Some);
            }
            if let Some(op) = self.package_key(key, mods, chord == Some(KeyG), count, repeat) {
                return self.perform(scene, live, op).map(Some);
            }
            if let Some(op) = self.references_key(key, mods, chord == Some(KeyG), count, repeat) {
                return self.perform(scene, live, op).map(Some);
            }
        }
        if let Some(op) = self.prefab_key(key, mods, chord == Some(KeyG), count, repeat) {
            return self.perform(scene, live, op).map(Some);
        }
        if let Some(tab) = menu::Tab::shortcut(key, mods) {
            if !repeat {
                self.show_menu(tab, None);
            }
            return Ok(handle);
        }
        if key == ContextMenu || (key == F10 && shift) {
            if !repeat {
                self.menu_at_focus();
            }
            return Ok(handle);
        }
        if let Some(brush) = self
            .brush
            .as_ref()
            .filter(|_| plain && focus == Focus::Viewport && chord.is_none())
        {
            let (form, _, carve, _) = brush.settings();
            let action = match key {
                KeyX => Some(ToolAction::Carve(!carve)),
                KeyS => Some(ToolAction::Pick),
                KeyV => Some(ToolAction::Shape(match form {
                    Form::Block => Form::Ball,
                    Form::Ball => Form::Slab,
                    Form::Slab => Form::Block,
                })),
                BracketLeft => Some(ToolAction::Grow(-1)),
                BracketRight => Some(ToolAction::Grow(1)),
                _ => None,
            };
            if let Some(action) = action {
                if repeat && !matches!(action, ToolAction::Grow(_)) {
                    return Ok(handle);
                }
                return Ok(Some(self.perform(scene, live, Action::Brush(action))?));
            }
        }
        let action = match key {
            KeyW | KeyE | KeyR if self.brush.is_some() && focus == Focus::Viewport && plain => {
                Action::Key(key)
            }
            KeyG if mods.control_key() => {
                if repeat {
                    return Ok(handle);
                }
                return self
                    .arrange(scene, if shift { "ungroup" } else { "group" }, "")
                    .map(Some);
            }
            KeyV if plain && focus == Focus::Tree => {
                if !repeat {
                    let id = self
                        .selected_id()
                        .context("Select the first row of a range")?;
                    self.group.visual = !self.group.visual;
                    self.group.anchor = Some(id);
                    self.status(None);
                }
                return Ok(handle);
            }
            KeyA if mods.control_key() && focus == Focus::Tree => {
                let ids = self.studio.state.tree.visible_ids(scene);
                self.select_ids(scene, live, ids)?;
                self.status(None);
                return Ok(handle);
            }
            Digit1 if mods.control_key() => Action::Focus(Focus::Tree),
            Digit2 if mods.control_key() => Action::Focus(Focus::Viewport),
            Digit3 if mods.control_key() => Action::Focus(Focus::Inspector),
            Digit4 if mods.control_key() => Action::Focus(Focus::Assets),
            KeyO if mods.control_key() => Action::Files(files::Control::Open),
            KeyO if plain && chord == Some(KeyW) => Action::Wide,
            KeyO if plain => Action::World,
            Escape if self.studio.state.world.is_some() && focus == Focus::Inspector => {
                Action::CloseWorld
            }
            KeyN if mods.control_key() => Action::Files(files::Control::New),
            KeyS if mods.control_key() && mods.shift_key() => Action::Files(files::Control::SaveAs),
            KeyP if mods.control_key() => Action::Prompt(Prompt::Command),
            KeyM if mods == Mods::SHIFT && !repeat => Action::Material(material::Control::New),
            KeyM if plain && !repeat => return self.start_material(scene, false, "").map(Some),
            Backslash if plain && !repeat => Action::Grid,
            KeyN if plain => Action::Create,
            KeyN if shift => Action::Child,
            KeyW if mods.control_key() && !repeat => {
                self.studio.state.chord = Some(KeyW);
                self.studio.state.dirty = true;
                return Ok(handle);
            }
            KeyH if chord == Some(KeyW) || mods.alt_key() => Action::Focus(Focus::Tree),
            KeyL if chord == Some(KeyW) || mods.alt_key() => Action::Focus(Focus::Inspector),
            KeyJ if chord == Some(KeyW) || mods.alt_key() => Action::Focus(Focus::Assets),
            KeyK if chord == Some(KeyW) || mods.alt_key() => Action::Focus(Focus::Viewport),
            Semicolon if shift || text == Some(":") => Action::Prompt(Prompt::Command),
            KeyF if mods.control_key() && mods.shift_key() => {
                Action::Camera(cameras::Command::Align)
            }
            KeyF | Slash
                if ((key == KeyF && mods.control_key()) || (key == Slash && plain))
                    && focus == Focus::Inspector
                    && self.studio.state.world.is_none()
                    && self.studio.state.route.is_none()
                    && self.studio.state.material.is_none()
                    && self.brush.is_none()
                    && !self.palette.as_ref().is_some_and(|p| p.placing()) =>
            {
                Action::Prompt(Prompt::Fields)
            }
            KeyF if mods.control_key() => Action::Prompt(if focus == Focus::Assets {
                Prompt::Assets
            } else {
                Prompt::Tree
            }),
            Slash if plain => Action::Prompt(if focus == Focus::Assets {
                Prompt::Assets
            } else {
                Prompt::Tree
            }),
            KeyL if mods == Mods::SHIFT
                && focus == Focus::Assets
                && self.studio.state.detail.is_none()
                && self.studio.state.timeline.is_none() =>
            {
                if repeat {
                    return Ok(handle);
                }
                Action::AssetList
            }
            KeyU if mods == Mods::SHIFT
                && focus == Focus::Assets
                && self.studio.state.detail.is_none()
                && self.studio.state.timeline.is_none() =>
            {
                Action::References(references::Control::Browse)
            }
            KeyU if plain => Action::Undo,
            KeyR if mods.control_key() => Action::Redo,
            F5 if repeat => return Ok(handle),
            F5 => Action::Play,
            Space if shift => Action::Solo,
            Space
                if plain
                    && focus == Focus::Assets
                    && self.studio.state.timeline.is_none()
                    && matches!(self.studio.state.gallery.get(), Some((Filter::Sounds, _))) =>
            {
                if repeat {
                    return Ok(handle);
                }
                Action::Listen(self.studio.state.gallery.selected)
            }
            Escape if self.palette.is_some() || self.brush.is_some() || self.browser.is_some() => {
                return Ok(None)
            }
            Backspace | Escape
                if focus == Focus::Assets
                    && self.studio.state.gallery.in_set()
                    && self.studio.state.gallery.query.is_empty() =>
            {
                Action::Filter(Filter::Models)
            }
            Escape
                if focus == Focus::Inspector && !self.studio.state.inspector.query.is_empty() =>
            {
                Action::Clear(Prompt::Fields)
            }
            Escape if self.group.visual || self.group.multiple() => {
                let ids = self.selected_id().into_iter().collect();
                self.select_ids(scene, live, ids)?;
                self.status(None);
                return Ok(handle);
            }
            Escape => {
                self.stop_piloting();
                self.studio.state.sizes.solo = false;
                if focus == Focus::Tree && !self.studio.state.tree.query.is_empty() {
                    Action::Clear(Prompt::Tree)
                } else if focus == Focus::Assets && !self.studio.state.gallery.query.is_empty() {
                    Action::Clear(Prompt::Assets)
                } else {
                    Action::Focus(Focus::Viewport)
                }
            }
            KeyA if mods == Mods::SHIFT
                && focus == Focus::Inspector
                && self.group.multiple()
                && self.studio.state.world.is_none()
                && self.studio.state.material.is_none()
                && self.studio.state.route.is_none()
                && self.brush.is_none()
                && !self.studio.state.placing =>
            {
                Action::EditShared
            }
            KeyA if plain => Action::Focus(Focus::Assets),
            KeyR if plain && focus == Focus::Assets && self.studio.state.timeline.is_none() => {
                Action::Reimport
            }
            KeyC if plain => Action::Focus(Focus::Inspector),
            KeyI if (plain || shift) && focus != Focus::Inspector => Action::Import,
            KeyH if plain && focus == Focus::Viewport => Action::Focus(Focus::Tree),
            _ if mods.intersects(Mods::CONTROL | Mods::ALT | Mods::SUPER) => return Ok(None),
            _ if self.palette.is_some()
                || (self.brush.is_some() && focus == Focus::Viewport)
                || self.browser.is_some() =>
            {
                return Ok(None)
            }
            KeyF if plain => Action::Frame,
            KeyZ if plain && focus == Focus::Tree => {
                self.studio.state.chord = Some(KeyZ);
                self.studio.state.repaint |= STATUS;
                return Ok(handle);
            }
            KeyG if plain && chord != Some(KeyG) => {
                self.studio.state.chord = Some(KeyG);
                self.studio.state.count = count;
                self.studio.state.repaint |= STATUS;
                return Ok(handle);
            }
            _ => {
                let state = &mut self.studio.state;
                state.dirty = true;
                let is_first = key == Home || key == KeyG && chord == Some(KeyG);
                let is_last = key == End || key == KeyG && shift;
                let delta = match key {
                    KeyJ | ArrowDown => Some(by),
                    KeyK | ArrowUp => Some(-by),
                    _ => None,
                };
                match focus {
                    Focus::Tree => {
                        let tree = &mut state.tree;
                        let row = if is_first || is_last {
                            count.map_or_else(|| tree.edge(is_last), |n| tree.line(n))
                        } else if let Some(n) = delta {
                            tree.relative(scene, n)
                        } else if matches!(key, PageUp | PageDown) {
                            tree.relative(
                                scene,
                                (tree.page as isize).saturating_mul(if key == PageDown {
                                    by
                                } else {
                                    -by
                                }),
                            )
                        } else if matches!(key, KeyH | KeyL | ArrowLeft | ArrowRight) {
                            let Some(id) = self.selected_id() else {
                                return Ok(handle);
                            };
                            let Some(row) = scene.row_of(id) else {
                                return Ok(handle);
                            };
                            let children = scene.stage().child_rows(Some(row));
                            let left = matches!(key, KeyH | ArrowLeft);
                            if !children.is_empty() && self.studio.state.tree.expanded(id) == left {
                                self.studio.state.tree.toggle(id);
                                return Ok(handle);
                            } else if left {
                                scene.stage().entities()[row]
                                    .parent
                                    .as_ref()
                                    .and_then(|p| scene.stage().row(&p.0))
                            } else {
                                children.first().copied()
                            }
                        } else if key == Enter {
                            self.focus_dock(Focus::Inspector);
                            return Ok(handle);
                        } else {
                            return Ok(None);
                        };
                        if let Some(row) = row {
                            if self.group.visual || (shift && (delta.is_some() || key != KeyG)) {
                                self.range_to(scene, live, scene.stage().id(row))?;
                            } else {
                                self.select_dock_row(scene, live, row)?;
                            }
                        }
                        return Ok(handle);
                    }
                    Focus::Assets if state.timeline.is_some() => {
                        if is_first || is_last {
                            state.timeline.as_mut().unwrap().jump_track(is_last, count);
                            return Ok(handle);
                        }
                        return Ok(None);
                    }
                    Focus::Assets => {
                        let g = &mut state.gallery;
                        if matches!(key, PageUp | PageDown) {
                            g.page(if key == PageDown { by } else { -by });
                            return Ok(handle);
                        }
                        if is_first || is_last {
                            g.choose(count.map_or(if is_first { 0 } else { usize::MAX }, |n| {
                                n.saturating_sub(1)
                            }));
                            return Ok(handle);
                        }
                        if let Some(n) = delta {
                            g.step(n.saturating_mul(g.columns as isize));
                            return Ok(handle);
                        }
                        match key {
                            KeyH | ArrowLeft => {
                                g.step(-by);
                                return Ok(handle);
                            }
                            KeyL | ArrowRight => {
                                g.step(by);
                                return Ok(handle);
                            }
                            Enter | NumpadEnter => {
                                self.open_dock_asset(scene)?;
                                return Ok(handle);
                            }
                            _ => return Ok(None),
                        }
                    }
                    Focus::Inspector if state.world.is_some() => {
                        let world = state.world.as_mut().unwrap();
                        if is_first || is_last {
                            world.step(
                                count.map_or(if is_first { isize::MIN } else { isize::MAX }, |n| {
                                    n.saturating_sub(1) as isize - world.cursor as isize
                                }),
                            );
                            return Ok(handle);
                        }
                        if let Some(delta) = delta {
                            world.step(delta);
                            return Ok(handle);
                        }
                        match key {
                            KeyH | KeyL | ArrowRight | ArrowLeft => {
                                world.step(if matches!(key, KeyH | ArrowLeft) {
                                    -by
                                } else {
                                    by
                                });
                                return Ok(handle);
                            }
                            KeyI | Enter | NumpadEnter => {
                                Action::Prompt(Prompt::Parameter(world.cursor))
                            }
                            _ => return Ok(None),
                        }
                    }
                    Focus::Inspector => {
                        let ins = &mut state.inspector;
                        if is_first || is_last {
                            ins.step(
                                count.map_or(if is_first { isize::MIN } else { isize::MAX }, |n| {
                                    n.saturating_sub(1) as isize - ins.cursor as isize
                                }),
                            );
                            return Ok(handle);
                        }
                        if let Some(n) = delta {
                            ins.step(n);
                            return Ok(handle);
                        }
                        match key {
                            KeyH => {
                                ins.step(-by);
                                return Ok(handle);
                            }
                            KeyL => {
                                ins.step(by);
                                return Ok(handle);
                            }
                            KeyI => Action::Prompt(Prompt::Value(ins.cursor)),
                            Space | Enter | NumpadEnter => ins
                                .get(ins.cursor)
                                .context("Select a field")?
                                .action(ins.cursor, false),
                            ArrowLeft | ArrowRight
                                if ins.get(ins.cursor).is_some_and(|v| {
                                    matches!(v.hint, Some(voxel_scene::FieldHint::Number { .. }))
                                }) =>
                            {
                                let d = if shift { 10 } else { 1 };
                                Action::Property(controls::Control::Adjust(
                                    ins.cursor,
                                    if key == ArrowLeft { -d } else { d },
                                ))
                            }
                            Backspace => Action::Property(controls::Control::Reset(ins.cursor)),
                            KeyV => Action::Camera(cameras::Command::Pilot),
                            _ => return Ok(None),
                        }
                    }
                    Focus::Viewport => return Ok(None),
                }
            }
        };
        if repeat && !matches!(action, Action::Focus(_)) {
            return Ok(handle);
        }
        if matches!(
            action,
            Action::Focus(_)
                | Action::Prompt(
                    Prompt::Assets
                        | Prompt::Tree
                        | Prompt::References
                        | Prompt::Project
                        | Prompt::Fields
                )
        ) && self.palette.is_some()
        {
            self.cancel_assets();
        }
        Ok(Some(self.perform(scene, live, action)?))
    }
}

impl Editor {
    fn point_text(&mut self, pos: usize, extend: bool) -> bool {
        let state = &mut self.studio.state;
        let line = if let Some(input) = state.input.as_mut() {
            &mut input.line
        } else if let Some(filter) = state.control.as_mut().and_then(|panel| panel.filter_line()) {
            filter
        } else if let Some(files) = state.files.as_mut().filter(|f| !f.confirming()) {
            &mut files.input.line
        } else if let Some(import) = self
            .palette
            .as_mut()
            .and_then(|p| p.import.as_mut())
            .filter(|i| !i.busy())
        {
            if let Some(picker) = import.picker.as_mut() {
                picker.typing = true;
                &mut picker.search
            } else {
                &mut import.path
            }
        } else {
            return false;
        };
        line.point(pos, extend);
        state.selecting_text = true;
        state.dirty = true;
        true
    }

    pub fn dock_pointer(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
        mods: Mods,
    ) -> Result<Option<Request>> {
        if !self.docked() {
            return Ok(None);
        }
        let Some(p) = self.cursor else {
            return Ok(None);
        };
        self.studio.state.cancel_motion();
        if self.studio.state.library.reviewing() {
            if let Some(action @ Action::Project(library::Control::Batch(_))) =
                self.studio.action(p).cloned()
            {
                return self.perform(scene, live, action).map(Some);
            }
            return Ok(Some(Request::Handled));
        }
        if self.playing() {
            if self.studio.state.input.is_some() {
                if let Some(Action::Caret(pos)) = self.studio.action(p).cloned() {
                    self.point_text(pos, mods.shift_key());
                    return Ok(Some(Request::Handled));
                }
                self.studio.state.input = None;
                self.studio.state.repaint |= 1 << 4;
            }
            return self.play_pointer(scene, live, p);
        }
        if let Some(Action::Caret(pos)) = self.studio.action(p).cloned() {
            if self.point_text(pos, mods.shift_key()) {
                return Ok(Some(Request::Handled));
            }
        }
        if self.studio.state.menu.is_some() {
            let action = match self.studio.action(p) {
                Some(a @ (Action::MenuRow(_) | Action::Menu(_) | Action::MenuInside)) => a.clone(),
                _ => Action::MenuDismiss,
            };
            return self.perform(scene, live, action).map(Some);
        }
        if self.importing() {
            if let Some(action @ (Action::ImportKey(_) | Action::Source(_))) =
                self.studio.action(p).cloned()
            {
                return Ok(Some(self.perform(scene, live, action)?));
            }
            return Ok(Some(Request::Handled));
        }
        if let Some(files) = &self.studio.state.files {
            if let Some(Action::Files(op)) = self.studio.action(p) {
                return self.file_control(scene, *op).map(Some);
            }
            if files.confirming() || self.studio.state.layout.assets.holds(p) {
                return Ok(Some(Request::Handled));
            }
            self.close_files();
        }
        if self.studio.state.control.is_some() {
            if let Some(Action::Property(op)) = self.studio.action(p).cloned() {
                if matches!(
                    op,
                    controls::Control::Hue(_)
                        | controls::Control::Filter
                        | controls::Control::Select(_)
                        | controls::Control::Clear
                        | controls::Control::Accept
                        | controls::Control::Type(_)
                        | controls::Control::Cancel
                ) {
                    return self.control(scene, op).map(Some);
                }
            }
            return self.control(scene, controls::Control::Cancel).map(Some);
        }
        if let Some(&Action::Scroll(track)) = self.studio.action(p) {
            self.studio.state.grab_scroll(track, p[1]);
            return Ok(Some(Request::Handled));
        }
        let state = &mut self.studio.state;
        if let Some(split) = state.layout.divider(p) {
            state.resize = Some(split);
            return Ok(Some(Request::Handled));
        }
        if let Some(Action::Project(library::Control::FinishName(save))) =
            self.studio.action(p).cloned()
        {
            if self
                .studio
                .state
                .input
                .as_ref()
                .is_some_and(|i| matches!(i.prompt, Prompt::Collection(_)))
            {
                return self
                    .edit_input(
                        scene,
                        live,
                        if save {
                            KeyCode::Enter
                        } else {
                            KeyCode::Escape
                        },
                        None,
                        Mods::empty(),
                    )
                    .map(Some);
            }
        }
        let state = &mut self.studio.state;
        // A click on Apply or another field accepts the typed value first.
        // Invalid input keeps the draft and the caret in place.
        if state.input.as_ref().is_some_and(|i| {
            matches!(
                i.prompt,
                Prompt::Material(_) | Prompt::Placement(_) | Prompt::Patrol(_)
            )
        }) && !matches!(
            self.studio.action(p),
            Some(
                Action::Material(material::Control::Close)
                    | Action::Placement(place::Control::Cancel)
                    | Action::Patrol(patrol::Control::Cancel)
            )
        ) {
            self.edit_input(scene, live, KeyCode::Enter, None, Mods::empty())?;
        }
        if self.studio.state.route.is_some() {
            if self.pointer_over_viewport() {
                self.patrol_press(scene, live, p, mods.shift_key())?;
                return Ok(Some(Request::Handled));
            }
            match self.studio.action(p) {
                Some(Action::Patrol(_) | Action::Prompt(Prompt::Patrol(_))) => {}
                _ => {
                    self.status(Some(
                        "Finish the patrol first    Enter apply    Esc discard".into(),
                    ));
                    return Ok(Some(Request::Handled));
                }
            }
        }
        let state = &mut self.studio.state;
        if state.material.is_some()
            && !state.layout.inspector.holds(p)
            && !state.layout.viewport.holds(p)
        {
            self.guard_material()?;
        }
        if let Some(Action::Complete(index)) = self.studio.action(p).cloned() {
            let state = &mut self.studio.state;
            let Some(input) = state.input.as_mut().filter(|i| i.prompt == Prompt::Command) else {
                return Ok(Some(Request::Handled));
            };
            let run = state.line.complete(input, index);
            state.dirty = true;
            self.notice = None;
            return Ok(Some(if run {
                self.edit_input(scene, live, KeyCode::Enter, None, Mods::empty())?
            } else {
                Request::Handled
            }));
        }
        let state = &mut self.studio.state;
        if let Some(input) = state.input.take() {
            // A property hit is indexed in the currently filtered list.
            // Commit that search on click. Esc still restores the old one.
            if !matches!(
                input.prompt,
                Prompt::Fields
                    | Prompt::Assets
                    | Prompt::Project
                    | Prompt::Collection(library::NameOp::Filter)
            ) {
                self.filter_dock(input.prompt, &input.original);
            }
        }
        self.studio.state.dirty = true;
        if self.studio.state.layout.viewport.holds(p) {
            self.focus_dock(Focus::Viewport);
            return Ok(None);
        }
        if let Some(action) = self.studio.action(p).cloned() {
            if let Action::Project(library::Control::Select(i) | library::Control::Toggle(i)) =
                action
            {
                if mods.intersects(Mods::CONTROL | Mods::SHIFT) {
                    let op = if mods.shift_key() {
                        library::Control::Range(i)
                    } else {
                        library::Control::Toggle(i)
                    };
                    return self.perform(scene, live, Action::Project(op)).map(Some);
                }
            }
            if let Action::Asset(_) = action {
                let result = self.perform(scene, live, action)?;
                self.begin_asset_drag(p);
                return Ok(Some(result));
            }
            if let Action::Entity(id) = action {
                if mods.intersects(Mods::CONTROL | Mods::SHIFT) && scene.row_of(id).is_some() {
                    self.cancel_drag();
                    self.cancel_assets();
                    self.close_brush();
                    self.stop_piloting();
                    self.focus_dock(Focus::Tree);
                    if mods.shift_key() {
                        self.range_to(scene, live, id)?;
                    } else {
                        self.combine_selection(scene, live, vec![id], mods)?;
                        self.status(None);
                    }
                    return Ok(Some(Request::Handled));
                }
                if let Some(row) = scene.row_of(id) {
                    self.focus_dock(Focus::Tree);
                    let deferred = self.group.contains(id);
                    if !deferred {
                        self.select_dock_row(scene, live, row)?;
                    }
                    self.studio.state.row_drag = Some(arrange::RowDrag {
                        id,
                        start: p,
                        moving: false,
                        deferred,
                    });
                    return Ok(Some(Request::Handled));
                }
            }
            return Ok(Some(self.perform(scene, live, action)?));
        }
        Ok(Some(Request::Handled))
    }

    pub fn dock_motion(&mut self, p: [f64; 2]) {
        if !self.docked() || self.graphics_open() {
            return;
        }
        if self.studio.state.drag_scroll(p[1]) {
            return;
        }
        let (region, action) = self.studio.hit(p);
        let action = action.cloned();
        let state = &mut self.studio.state;
        if state
            .timeline
            .as_mut()
            .is_some_and(|panel| panel.motion(state.layout, p[0]))
        {
            state.repaint |= 1 << 4;
            return;
        }
        if self.studio.state.selecting_text {
            if let Some(Action::Caret(pos)) = action {
                self.point_text(pos, true);
            }
            return;
        }
        if self.studio.state.menu.is_some() {
            self.menu_motion(region, action.as_ref());
            return;
        }
        let state = &mut self.studio.state;
        if let Some(scrub) = state.scrub.as_mut() {
            scrub.motion(p[0], state.layout.scale, &state.inspector);
            state.repaint |= INSPECTOR;
            return;
        }
        if let Some(panel) = state.control.as_mut() {
            if panel.motion(state.layout, p) {
                state.repaint |= INSPECTOR;
                return;
            }
        }
        if let Some(d) = state.material.as_mut() {
            if d.motion(state.layout, p) {
                state.repaint |= INSPECTOR;
                return;
            }
        }
        if let Some(drag) = &mut state.asset_drag {
            if !drag.moving
                && (p[0] - drag.start[0]).hypot(p[1] - drag.start[1]) > 5. * state.layout.scale
            {
                drag.moving = true;
                state.dirty = true;
            }
        }
        if let Some(row) = &mut state.row_drag {
            let distance = (p[0] - row.start[0]).hypot(p[1] - row.start[1]);
            if !row.moving && distance > 5. * state.layout.scale {
                row.moving = true;
                state.dirty = true;
            }
        }
        if let Some(split) = state.resize {
            state.layout.resize(&mut state.sizes, split, p);
            state.dirty = true;
        } else if state.hover != action || state.hover_region != region {
            state.repaint |= state.hover_region | region;
            state.hover_region = region;
            state.hover = action;
        }
    }
    pub fn dock_release(&mut self) {
        if let Some(r) = &mut self.studio.state.route {
            r.cancel_drag();
        }
        if self
            .studio
            .state
            .timeline
            .as_mut()
            .is_some_and(timeline::Panel::cancel)
        {
            self.studio.state.repaint |= 1 << 4;
        }
        self.studio.state.selecting_text = false;
        if self.studio.state.scrub.take().is_some() {
            self.studio.state.dirty = true;
        }
        if let Some(panel) = self.studio.state.control.as_mut() {
            panel.release();
        }
        if let Some(d) = self.studio.state.material.as_mut() {
            d.release();
        }
        self.studio.state.resize = None;
        self.studio.state.scroll_drag = None;
    }

    pub fn scroll_docks(&mut self, lines: isize) -> bool {
        if self.studio.state.library.reviewing() {
            self.studio.state.library.wheel(0., lines);
            self.studio.state.repaint |= 1 << 4;
            return true;
        }
        if let Some(import) = self.palette.as_mut().and_then(|p| p.import.as_mut()) {
            if let Some(picker) = &mut import.picker {
                picker.step(lines);
                self.repaint_import();
            }
            return self.docked();
        }
        if let Some(menu) = self.studio.state.menu.as_mut() {
            if lines != 0 {
                menu.step(lines.signum(), self.studio.state.layout);
            }
            self.studio.state.repaint |= POPUP;
            return true;
        }
        if self.studio.state.scrub.is_some() {
            return true;
        }
        if let Some(panel) = self.studio.state.control.as_mut() {
            panel.step(lines);
            self.studio.state.dirty = true;
            return true;
        }
        if let Some(files) = &mut self.studio.state.files {
            files.step(lines);
            self.studio.state.dirty = true;
            return true;
        }
        if !self.docked() {
            return false;
        }
        let Some(p) = self.cursor else {
            return false;
        };
        let state = &mut self.studio.state;
        let l = state.layout;
        if state.playing.is_some() && l.assets.holds(p) && state.monitor().is_none() {
            return true;
        }
        if let Some(route) = &mut state.route {
            if l.viewport.holds(p) {
                return false;
            }
            if l.inspector.holds(p) && state.input.is_none() {
                route.scroll(lines);
                state.dirty = true;
            }
            return true;
        }
        if l.tree.holds(p) {
            state.tree.scroll(lines);
        } else if l.inspector.holds(p) {
            if let Some(d) = &mut state.material {
                d.step(lines);
            } else if let Some(world) = &mut state.world {
                world.scroll(lines);
            } else {
                state.inspector.scroll(lines);
            }
        } else if l.assets.holds(p) {
            if state.editing(Prompt::Command) {
                state.line.scroll(lines);
            } else if let Some(panel) = &mut state.timeline {
                if state.input.is_none() && !panel.dragging() {
                    panel.scroll(lines);
                }
            } else if state.library_open() {
                state
                    .library
                    .wheel(((p[0] - f64::from(l.assets.x)) / l.scale) as f32, lines);
            } else if let Some(panel) = &mut state.detail {
                panel.scroll(lines, state.package.as_deref_mut());
            } else {
                state.gallery.scroll(if state.gallery.list {
                    lines
                } else {
                    lines.signum()
                });
            }
        } else {
            return false;
        }
        state.dirty = true;
        true
    }
}

pub(super) fn resolve_entity(scene: &Scene, key: &str) -> Result<Id> {
    if let Some(id) = scene.id(key) {
        return Ok(id);
    }
    ensure!(!key.is_empty(), "Choose an entity");
    let mut matches = scene
        .stage()
        .entities()
        .iter()
        .enumerate()
        .filter(|(_, r)| r.name.eq_ignore_ascii_case(key));
    let (row, _) = matches.next().context("Unknown entity name or ID")?;
    ensure!(
        matches.next().is_none(),
        "Several entities share this name. Use an ID"
    );
    Ok(scene.stage().id(row))
}
