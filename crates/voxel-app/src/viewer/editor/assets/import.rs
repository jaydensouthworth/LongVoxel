//! Source-file entry, background conversion, and scene-relative asset registration.
use super::{Editor, Panel, Scene, ACCENT, WIDTH};
use super::super::text::Line;
use super::source;
use anyhow::{ensure, Context, Result};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use voxel_scene::{import::{MediaKind, PreparedImport, PreparedMedia}, Project};

pub(in crate::viewer::editor) enum Prepared {
    Model(PreparedImport),
    Media(PreparedMedia),
}
use winit::keyboard::{KeyCode, ModifiersState};

pub(in crate::viewer::editor) struct Import {
    pub(in crate::viewer::editor) path: Line,
    pub(in crate::viewer::editor) picker: Option<source::Picker>,
    materials: Vec<String>,
    material: usize,
    replace: Option<String>,
    replacing_media: Option<MediaKind>,
    worker: Option<Receiver<Result<Prepared>>>,
}

impl Import {
    pub(in crate::viewer::editor) fn busy(&self) -> bool { self.worker.is_some() }
    pub(in crate::viewer::editor) fn replacing(&self) -> Option<&str> { self.replace.as_deref() }
    pub(in crate::viewer::editor) fn fallback(&self) -> &str { self.materials.get(self.material).map_or("None", String::as_str) }

    pub(super) fn new(scene: &Scene) -> Self {
        let materials: Vec<String> = (1..=u8::MAX)
            .map(|i| scene.materials().name(i))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let material = materials.iter().position(|s| s == "stone").unwrap_or(0);
        Self {
            path: Line::default(),
            picker: None,
            materials,
            material,
            replace: None,
            replacing_media: None,
            worker: None,
        }
    }

    pub(super) fn reimport(scene: &Scene, name: &str) -> Result<Self> {
        let mut ui = Self::new(scene);
        ensure!(
            scene.model_file(name)?.is_some(),
            "generated models have no source file"
        );
        // A damaged sidecar should still allow R to point at a new file.
        // Leave the path blank to require an explicit choice in this case.
        let source = scene.model_source(name).unwrap_or_else(|error| {
            log::warn!("cannot read the source of {name}: {error:#}");
            None
        });
        if let Some(link) = source {
            ui.path.text = link
                .source
                .to_str()
                .context("source path contains invalid Unicode")?
                .into();
            if !link.fallback.is_empty() {
                ui.material = ui
                    .materials
                    .iter()
                    .position(|s| *s == link.fallback)
                    .with_context(|| format!("missing fallback material {:?}", link.fallback))?;
            }
        }
        ui.replace = Some(name.into());
        ui.path.select_all();
        Ok(ui)
    }

    pub(in crate::viewer::editor) fn media(&self) -> Option<MediaKind> {
        self.replacing_media.or_else(|| MediaKind::for_path(Path::new(self.path.text.trim())))
    }

    pub(in crate::viewer::editor) fn relink(
        scene: &Scene,
        kind: MediaKind,
        name: &str,
    ) -> Result<Self> {
        let mut ui = Self::new(scene);
        ui.replacing_media = Some(kind);
        ui.replace = Some(name.into());
        let file = scene.media_file(kind, name)?;
        let path = match scene.media_source(kind, name) {
            Ok(Some(link)) => link.source,
            Ok(None) => file,
            Err(error) => {
                log::warn!("cannot read the source of {name}: {error:#}");
                Default::default()
            }
        };
        ui.path.text = path
            .to_str()
            .context("source path contains invalid Unicode")?
            .into();
        ui.path.select_all();
        Ok(ui)
    }

    fn browse(&mut self, scene:&Scene)->Result<()> {
        let filter=match (self.replace.is_some(),self.replacing_media) {
            (_,Some(media))=>source::Filter::Media(media),
            (true,None)=>source::Filter::Model,
            _=>source::Filter::Any,
        };
        self.picker=Some(source::Picker::new(scene,&self.path.text,filter)?);
        Ok(())
    }

    pub(in crate::viewer::editor) fn choose(&mut self,outcome:source::Outcome) {
        match outcome {
            source::Outcome::Stay=>return,
            source::Outcome::Close=>{},
            source::Outcome::File(path)=>self.path=Line::new(path,true),
        }
        self.picker=None;
    }

    fn start(&mut self, scene: &Scene) -> Result<()> {
        ensure!(
            !scene.stack().playing(),
            "stop Play before importing an authored asset"
        );
        ensure!(self.worker.is_none(), "an import is already in progress");
        let layer = scene.stack().layers()[scene.stack().target()].path.clone();
        let text = self.path.text.trim();
        ensure!(!text.is_empty(), "enter or drop a source file");
        let source = match text.strip_prefix("project://") {
            Some(local) => {
                let root = scene
                    .stack()
                    .layers()
                    .last()
                    .context("scene has no root layer")?;
                Project::find(&root.path)?.root.join(local)
            }
            None => {
                let local = layer.parent().context("layer has no directory")?.join(text);
                // Preserve layer-relative paths, including files below an
                // assets/ directory local to the layer. A project-relative
                // assets/... path is also convenient when typing in the UI.
                if Path::new(text).starts_with("assets") && !local.exists() {
                    Project::find(&layer)?.root.join(text)
                } else { local }
            }
        };
        let fallback = self
            .materials
            .get(self.material)
            .cloned()
            .unwrap_or_default();
        let run: Box<dyn FnOnce() -> Result<Prepared> + Send> =
            if let Some(kind) = self.media() {
                ensure!(self.replace.is_none() || self.replacing_media.is_some(),
                    "A voxel model requires a voxel or mesh voxelization source");
                let plan=scene.plan_media_import(kind,&source,self.replace.as_deref())?;
                Box::new(move || plan.run().map(Prepared::Media))
            } else {
                let plan=scene.plan_model_import(&source,&fallback,self.replace.as_deref())?;
                Box::new(move || plan.run().map(Prepared::Model))
            };
        self.worker = Some(spawn(run)?);
        Ok(())
    }

    pub(in crate::viewer::editor) fn refresh(
        scene: &Scene,
        file: &voxel_scene::import::ImportFile,
        source: &voxel_scene::import::ImportSource,
    ) -> Result<Receiver<Result<Prepared>>> {
        let name = Some(file.name.as_str());
        if let Some(kind) = file.media {
            ensure!(
                scene.media_file(kind, &file.name)? == file.path,
                "Asset changed, check sources again"
            );
            let plan = scene.plan_media_import(kind, &source.source, name)?;
            spawn(move || plan.run().map(Prepared::Media))
        } else {
            ensure!(
                scene.model_file(&file.name)?.as_deref() == Some(&file.path),
                "Model changed, check sources again"
            );
            let plan = scene.plan_model_import(&source.source, &source.fallback, name)?;
            spawn(move || plan.run().map(Prepared::Model))
        }
    }
}

fn spawn(
    run: impl FnOnce() -> Result<Prepared> + Send + 'static,
) -> Result<Receiver<Result<Prepared>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("asset-import".into())
        .spawn(move || {
            voxel_engine::stream::background_priority();
            let _ = tx.send(run());
        })?;
    Ok(rx)
}

impl Import {
    pub(super) fn panel(&self, scale: f64, notice: Option<&str>, rebuilding: bool) -> Panel {
        let size = [WIDTH, 180].map(|x| (x as f64 * scale).ceil() as u32);
        let mut p = Panel {
            rgba: [25, 31, 37, 255u8].repeat((size[0] * size[1]) as usize),
            size,
            scale,
        };
        let title = self.replace.as_ref().map_or_else(
            || "Import asset".to_owned(),
            |name| format!("Replace  {}", name.chars().take(16).collect::<String>()),
        );
        p.text(15., 8., 17., &title, [239, 244, 242]);
        let busy = rebuilding || self.worker.is_some();
        p.text(
            270.,
            8.,
            13.,
            if busy { "Esc  Cancel" } else { "Esc  Back" },
            ACCENT,
        );
        p.text(
            15.,
            36.,
            13.,
            "Drop VOX, OBJ, GLB, WAV or .import.ron",
            [190, 205, 211],
        );
        let tail: String = self
            .path.text
            .chars()
            .rev()
            .take(44)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        p.text(
            15.,
            55.,
            15.,
            if tail.is_empty() {
                "Type a path…"
            } else {
                &tail
            },
            [239, 244, 242],
        );
        p.text(
            15.,
            85.,
            14.,
            &match self.media() {
                Some(MediaKind::Mesh)=>"GLB   Mesh and animations".to_owned(),
                Some(MediaKind::Sound)=>"WAV   Spatial sound".to_owned(),
                None=>format!("Fallback material   ‹  {}  ›",self.materials.get(self.material).map_or("none",String::as_str)),
            },
            ACCENT,
        );
        p.text(
            15.,
            113.,
            15.,
            if rebuilding {
                "Preparing replacement…"
            } else if self.worker.is_some() {
                "Reading asset…"
            } else if self.replace.is_some() {
                "Enter   Reimport in place"
            } else {
                "Enter   Import model"
            },
            [106, 232, 205],
        );
        if let Some(note) = notice {
            p.text(15., 146., 13., note, ACCENT);
        }
        p
    }
}

impl Editor {
    pub fn import_dropped(&mut self, scene: &Scene, path: &Path) -> Result<bool> {
        if !self.active
            || self.dock_text_input()
            || self.drawing_slab()
            || self.graphics.is_some()
            || self.drag.is_some()
            || self
                .browser
                .as_ref()
                .is_some_and(|browser| browser.editing_text())
        {
            return Ok(false);
        }
        if self.palette.is_none() {
            self.toggle_assets(scene)?;
        }
        let palette = self.palette.as_mut().unwrap();
        palette.clear_query();
        let ui = palette.import.get_or_insert_with(|| Import::new(scene));
        ensure!(ui.worker.is_none(), "wait for the current import");
        ui.picker = None;
        ui.path.text = path
            .to_str()
            .context("source path contains invalid Unicode")?
            .to_owned();
        ui.path.select_all();
        self.status(None);
        Ok(true)
    }

    pub fn import_key(
        &mut self,
        scene: &Scene,
        code: KeyCode,
        text: Option<&str>,
        mods: ModifiersState,
    ) -> Option<Result<bool>> {
        if !self.importing(){return None;}
        let docked = self.docked();
        if docked { self.repaint_import(); }
        let p = self.palette.as_mut()?;
        let ui = p.import.as_mut()?;
        if let Some(picker)=&mut ui.picker {
            let outcome=match picker.key(code,text,mods){
                Ok(outcome)=>outcome,
                Err(e)=>return Some(Err(e)),
            };
            ui.choose(outcome);
            self.status(None);
            return Some(Ok(false));
        }
        match code {
            KeyCode::Escape if docked => {
                self.cancel_assets();
                return Some(Ok(false));
            }
            KeyCode::Escape => {
                p.import = None;
            }
            _ if ui.worker.is_some() => return Some(Ok(false)),
            KeyCode::Tab if docked => {
                if let Err(e) = ui.browse(scene) { return Some(Err(e)); }
            }
            KeyCode::Enter | KeyCode::NumpadEnter if docked && ui.path.text.trim().ends_with('/') => {
                if let Err(e)=ui.browse(scene){return Some(Err(e));}
            }
            KeyCode::Enter | KeyCode::NumpadEnter => {
                if let Err(e) = ui.start(scene) {
                    return Some(Err(e));
                }
            }
            KeyCode::ArrowLeft | KeyCode::ArrowRight if mods.is_empty() && ui.media().is_none() && !ui.materials.is_empty() => {
                let len = ui.materials.len();
                ui.material = (ui.material
                    + if code == KeyCode::ArrowLeft {
                        len - 1
                    } else {
                        1
                    })
                    % len;
            }
            _ => if let Err(error) = ui.path.edit(code, text, mods) {
                return Some(Err(error));
            },
        }
        self.status(None);
        Some(Ok(false))
    }

    pub fn poll_import(
        &mut self,
        scene: &mut Scene,
        live: Option<&super::Live>,
    ) -> Option<Result<bool>> {
        let ui = self.palette.as_mut()?.import.as_mut()?;
        let result = match ui.worker.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("import thread stopped")),
            Ok(r) => r,
        };
        ui.worker = None;
        let replaced = ui.replace.is_some();
        Some(
            result
                .and_then(|prepared| self.commit_import(scene, live, prepared, replaced, true))
                .map_err(|e| {
                    log::warn!("import failed: {e:#}");
                    anyhow::anyhow!("{}", e.root_cause())
                }),
        )
    }

    pub(in crate::viewer::editor) fn commit_import(
        &mut self,
        scene: &mut Scene,
        live: Option<&super::Live>,
        prepared: Prepared,
        replaced: bool,
        reveal: bool,
    ) -> Result<bool> {
        let prepared = match prepared {
            Prepared::Media(job) => {
                let asset = scene.commit_media_import(job)?;
                let changed = asset.undo.is_some();
                if let Some(change) = asset.undo {
                    self.remember_edit(change);
                }
                if reveal {
                    self.palette = None;
                    self.reveal_dock_media(asset.kind, &asset.name);
                }
                let action = if !changed {
                    "Unchanged"
                } else if replaced {
                    "Reimported"
                } else {
                    "Imported"
                };
                log::info!(
                    "{action} {} {} as {}",
                    asset.kind.definition(),
                    asset.name,
                    asset.path.display()
                );
                self.status(Some(format!(
                    "{action} {} {}",
                    asset.kind.definition(),
                    asset.name
                )));
                return Ok(changed);
            }
            Prepared::Model(model) => model,
        };
        if let Some((name, grid)) = prepared.replacement() {
            if let Some(live) = live {
                live.check_model_replacement(name, grid.size)?;
            }
            if !scene.model_rule_layers(name)?.is_empty() {
                self.rebuild_world(scene.plan_world_import(prepared)?)?;
                return Ok(false);
            }
        }
        let asset = scene.commit_model_import(prepared)?;
        let changed = asset.undo.is_some();
        if reveal {
            self.show_model_revision(&asset);
        }
        if let Some(change) = asset.undo {
            self.remember_edit(change);
        }
        let action = if !changed {
            "Unchanged"
        } else if replaced {
            "Reimported"
        } else {
            "Imported"
        };
        log::info!("{action} model {} as {}", asset.name, asset.path.display());
        self.status(Some(format!("{action} {}", asset.name)));
        Ok(changed)
    }

    pub(in crate::viewer::editor) fn show_model_revision(
        &mut self,
        asset: &voxel_scene::import::ImportedModel,
    ) {
        if self.docked() {
            self.palette = None;
            self.reveal_dock_model(&asset.name);
            return;
        }
        let Some(palette) = self.palette.as_mut() else {
            return;
        };
        if !palette.names.contains(&asset.name) {
            palette.names.push(asset.name.clone());
        }
        palette.offset = palette.names.iter().position(|n| n == &asset.name).unwrap();
        palette.members.clear();
        palette.revision = Some(asset.path.clone());
        palette.chosen = Some((asset.name.clone(), asset.grid));
        palette.import = None;
        palette.clear_query();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use voxel_scene::{Overrides, Registry};

    fn finish(editor: &mut Editor, scene: &mut Scene) -> Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if let Some(r) = editor.poll_import(scene, None) {
                return r;
            }
            ensure!(Instant::now() < deadline, "timed out loading model");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn procedural_revision_keeps_history_until_install_and_survives_cancellation() -> Result<()> {
        use voxel_scene::package::PackageOptions;
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let dir = std::env::temp_dir().join(format!(
            "lv-arcade-{}-{}",
            std::process::id(),
            voxel_scene::IdText::mint()
        ));
        let reg = Registry::core();
        project.package(
            &dir,
            &reg,
            &PackageOptions {
                scenes: ["arcade".into()].into(),
                sources: true,
                ..Default::default()
            },
        )?;
        let file = Project::find(&dir)?.scene("arcade");
        let mut scene = Scene::read(&file, &reg, &Overrides::default())?;
        let before = scene.model_file("arch")?.unwrap();
        let id = scene.id("entrance");
        let key = scene.cache_key("near", 0.01);
        let recipe = before.with_extension("import.ron");
        let data = std::fs::read_to_string(&recipe)?;
        std::fs::write(&recipe, data.replace(r#"1: "stone""#, r#"1: "tile""#))?;
        let mut e = Editor::default();
        e.toggle(true);
        let plain = ModifiersState::empty();
        e.key(&mut scene, KeyCode::KeyA, plain)?;
        e.key(&mut scene, KeyCode::KeyR, plain)?;
        let submit = |e: &mut Editor, scene: &mut Scene| -> Result<_> {
            e.import_key(scene, KeyCode::Enter, None, plain).unwrap()?;
            assert!(!finish(e, scene)?);
            assert!(e.rebuilding());
            e.take_rebuild().unwrap().run()
        };
        let cancelled = submit(&mut e, &mut scene)?;
        let output = cancelled.scene().model_file("arch")?.unwrap();
        assert_ne!(output, before);
        e.cancel_rebuild("Cancelled".into());
        drop(cancelled);
        assert!(!output.exists());
        assert_eq!(scene.model_file("arch")?.unwrap(), before);
        let staged = submit(&mut e, &mut scene)?;
        let position = [2_000_001., 12., -2_000_001.];
        let original_anchor = staged.scene().anchor();
        let built = staged.scene().build_voxels_at(position, 0.012)?;
        assert_eq!(staged.scene().anchor(), original_anchor);
        assert!(
            built.trees.len() == 2
                && built
                    .trees
                    .iter()
                    .all(|t| t.corner[0] > 0 && t.corner[2] < 0)
        );
        assert!(built.deferred.is_empty());
        let (inverse, model) = staged.install(&mut scene)?;
        e.finish_rebuild(&scene, inverse, model);
        let active = scene.model_file("arch")?.unwrap();
        assert_ne!(active, before);
        assert_ne!(scene.cache_key("near", 0.01), key);
        let action = |e: &mut Editor, scene: &mut Scene, key| -> Result<_> {
            assert!(!e.key(scene, key, ModifiersState::CONTROL)?);
            e.take_rebuild().unwrap().run()
        };
        let retry = action(&mut e, &mut scene, KeyCode::KeyZ)?;
        let err = retry.install_with(&mut scene, || anyhow::bail!("device out of memory"));
        assert!(err.is_err());
        e.cancel_rebuild("Failed".into());
        assert_eq!(scene.model_file("arch")?.unwrap(), active);
        for (cmd, path) in [(KeyCode::KeyZ, &before), (KeyCode::KeyY, &active)] {
            let staged = action(&mut e, &mut scene, cmd)?;
            let (inverse, model) = staged.install(&mut scene)?;
            e.finish_rebuild(&scene, inverse, model);
            assert_eq!(&scene.model_file("arch")?.unwrap(), path);
            assert_eq!(e.palette.as_ref().unwrap().revision.as_ref(), Some(path));
        }
        assert_eq!(scene.id("entrance"), id);
        scene.save()?;
        assert_eq!(
            Scene::read(&file, &reg, &Overrides::default())?
                .model_file("arch")?
                .unwrap(),
            active
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn reimport_refreshes_selected_grid_and_preserves_one_undo_per_revision() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let root = std::env::temp_dir().join(format!("lv-editor-revision-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        let base = project.scene("yard").canonicalize()?;
        let entry = root.join("root.scene.ron");
        std::fs::write(
            &entry,
            format!(r#"(format:1,name:"edit",role:Scene,layers:[File({base:?})])"#),
        )?;
        let mut scene = Scene::read(&entry, &Registry::core(), &Overrides::default())?;
        let mut editor = Editor::default();
        editor.toggle(true);
        let source = root.join("sign.obj");
        let triangle = |width: f64| {
            std::fs::write(
                &source,
                format!("v 0 0 0\nv {width} 0 0\nv 0 0.25 0\nf 1 2 3\n"),
            )
        };
        let submit = |e: &mut Editor, s: &mut Scene| -> Result<bool> {
            e.import_key(s, KeyCode::Enter, None, ModifiersState::empty())
                .unwrap()?;
            finish(e, s)
        };
        let chosen = |e: &Editor| {
            let (name, grid) = e.palette.as_ref().unwrap().chosen.as_ref().unwrap();
            assert_eq!(name, "sign");
            grid.size
        };
        let refresh = |e: &mut Editor, s: &mut Scene| -> Result<()> {
            e.key(s, KeyCode::KeyR, ModifiersState::empty())?;
            let form = e.palette.as_ref().unwrap().import.as_ref().unwrap();
            assert_eq!(form.replace.as_deref(), Some("sign"));
            assert_eq!(Path::new(&form.path.text), source);
            assert_eq!(form.materials[form.material], "stone");
            Ok(())
        };
        triangle(0.25)?;
        editor.import_dropped(&scene, &source)?;
        assert!(submit(&mut editor, &mut scene)?);
        let small = chosen(&editor);
        let first = scene.model_file("sign")?.unwrap();
        let count = editor.palette.as_ref().unwrap().names.len();
        refresh(&mut editor, &mut scene)?;
        assert!(!submit(&mut editor, &mut scene)?);
        refresh(&mut editor, &mut scene)?;
        std::fs::write(&source, "broken")?;
        assert!(submit(&mut editor, &mut scene).is_err());
        assert_eq!(chosen(&editor), small);
        assert_eq!(scene.model_file("sign")?.unwrap(), first);
        triangle(0.875)?;
        assert!(submit(&mut editor, &mut scene)?);
        let large = chosen(&editor);
        assert_ne!(small, large);
        let revision = scene.model_file("sign")?.unwrap();
        assert_ne!(first, revision);
        assert_eq!(editor.palette.as_ref().unwrap().names.len(), count);
        let ctrl = ModifiersState::CONTROL;
        assert!(editor.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert_eq!(scene.model_file("sign")?.unwrap(), first);
        assert_eq!(chosen(&editor), small);
        assert!(editor.key(&mut scene, KeyCode::KeyY, ctrl)?);
        assert_eq!(scene.model_file("sign")?.unwrap(), revision);
        assert_eq!(chosen(&editor), large);
        assert!(editor.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert!(editor.key(&mut scene, KeyCode::KeyZ, ctrl)?);
        assert!(scene.model_file("sign").is_err());
        assert!(first.is_file() && revision.is_file());
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn raw_sources_recipes_target_paths_and_failed_reimport_are_independent() -> Result<()> {
        let project = Project::find(Path::new(env!("CARGO_MANIFEST_DIR")))?;
        let root = std::env::temp_dir().join(format!("lv-editor-import-{}", std::process::id()));
        std::fs::create_dir_all(root.join("author"))?;
        std::fs::write(
            root.join("project.ron"),
            "(format:1,name:\"input\",scenes:\".\",cache:\"cache\")",
        )?;
        let mid = root.join("author/layer.ron");
        let entry = root.join("root.scene.ron");
        let base = project.scene("yard").canonicalize()?;
        std::fs::write(
            &mid,
            format!(r#"(format:1,name:"author",role:Layer,layers:[File({base:?})])"#),
        )?;
        let root_bytes = br#"(format:1,name:"input",role:Scene,layers:[File("author/layer.ron")])"#;
        std::fs::write(&entry, root_bytes)?;
        let open = || Scene::read(&entry, &Registry::core(), &Overrides::default());
        let mut scene = open()?;
        let target = scene
            .stack()
            .layers()
            .iter()
            .position(|l| l.path == mid)
            .unwrap();
        scene.set_target(target)?;
        let mut editor = Editor::default();
        editor.toggle(true);
        let vox = project
            .scene("yard-import")
            .parent()
            .unwrap()
            .join("models/arch.vox");
        std::fs::copy(&vox, root.join("source.vox"))?;
        let obj = project.scene("yard-mesh").parent().unwrap().join("models");
        let text = std::fs::read_to_string(obj.join("buttress.obj"))?.replace("Timber", "oak");
        let mtl = std::fs::read_to_string(obj.join("buttress.mtl"))?.replace("Timber", "oak");
        std::fs::write(root.join("author/source.obj"), text)?;
        std::fs::write(root.join("author/buttress.mtl"), mtl)?;
        std::fs::create_dir_all(root.join("author/imports/source"))?;
        let existing = root.join("author/imports/source/model.lvm");
        std::fs::write(&existing, b"existing asset")?;
        let arm = |editor: &mut Editor, scene: &Scene, path: &Path| -> Result<()> {
            editor.import_dropped(scene, path)?;
            editor
                .import_key(scene, KeyCode::Enter, None, ModifiersState::empty())
                .unwrap()?;
            Ok(())
        };
        arm(&mut editor, &scene, Path::new("project://source.vox"))?;
        assert!(finish(&mut editor, &mut scene)?);
        let model = &editor.palette.as_ref().unwrap().chosen.as_ref().unwrap().0;
        assert_eq!(model, "source-2");
        let asset = root.join("author/imports/source-2/model.lvm");
        let bytes = std::fs::read(&asset)?;
        let read = |file: &Path| {
            voxel_engine::place::VoxelModel::read_lvm(
                std::fs::File::open(file)?,
                scene.materials(),
                64 << 20,
            )
        };
        let raw = read(&asset)?;
        assert!(raw
            .voxels()
            .iter()
            .all(|&v| v == 0 || Some(v) == scene.materials().id("stone")));
        // A broken raw source cannot change an earlier result or the target.
        std::fs::write(root.join("source.vox"), b"bad")?;
        arm(&mut editor, &scene, Path::new("project://source.vox"))?;
        assert!(finish(&mut editor, &mut scene).is_err());
        assert_eq!(std::fs::read(&asset)?, bytes);
        assert!(!root.join("author/imports/source-3").exists());
        arm(&mut editor, &scene, Path::new("source.obj"))?;
        assert!(finish(&mut editor, &mut scene)?);
        let second = root.join("author/imports/source-3/model.lvm");
        let objgrid = voxel_engine::place::VoxelModel::read_lvm(
            std::fs::File::open(&second)?,
            scene.materials(),
            64 << 20,
        )?;
        for name in ["stone", "oak"] {
            assert!(objgrid
                .voxels()
                .contains(&scene.materials().id(name).unwrap()));
        }
        editor.cancel_assets();
        assert!(editor.key(&mut scene, KeyCode::KeyZ, ModifiersState::CONTROL)?);
        assert!(scene.placement_models("source-3").is_err());
        assert!(editor.key(&mut scene, KeyCode::KeyY, ModifiersState::CONTROL)?);
        assert!(scene.placement_models("source-3").is_ok());
        let recipe = project
            .scene("yard-import")
            .parent()
            .unwrap()
            .join("models/arch.import.ron");
        let sibling = std::fs::read(recipe.with_file_name("arch.lvm"))?;
        arm(&mut editor, &scene, &recipe)?;
        assert!(finish(&mut editor, &mut scene)?);
        assert_eq!(
            std::fs::read(root.join("author/imports/arch/model.lvm"))?,
            sibling
        );
        assert_eq!(std::fs::read(recipe.with_file_name("arch.lvm"))?, sibling);
        scene.save()?;
        assert_eq!(std::fs::read(&entry)?, root_bytes);
        assert_eq!(std::fs::read(&existing)?, b"existing asset");
        let saved = std::fs::read_to_string(&mid)?;
        assert!(saved.contains("imports/source-2/model.lvm") && !saved.contains("project://"));
        std::fs::remove_file(root.join("author/source.obj"))?;
        std::fs::remove_file(root.join("source.vox"))?;
        let reopened = open()?;
        for name in ["source-2", "source-3", "arch"] {
            assert_eq!(reopened.placement_models(name)?.len(), 1);
        }
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
