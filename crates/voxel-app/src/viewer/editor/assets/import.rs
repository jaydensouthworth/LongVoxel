//! Source-file entry, background conversion, and scene-relative asset registration.
use super::{Editor, ModelDef, Panel, Scene, ACCENT, WIDTH};
use anyhow::{ensure, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use voxel_scene::{kinds::ModelRef, Change, Fields, Part, Project};
use winit::keyboard::{KeyCode, ModifiersState};

pub(super) struct Import {
    path: String,
    replace_path: bool,
    materials: Vec<String>,
    material: usize,
    worker: Option<Receiver<Result<Prepared>>>,
}

struct Prepared {
    layer: PathBuf,
    name: String,
    relative: PathBuf,
    grid: voxel_engine::source::PrefabGrid,
    keep: bool,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.keep {
            if let Some(dir) = self.layer.parent() {
                let path = dir.join(&self.relative);
                let _ = std::fs::remove_file(&path);
                if let Some(parent) = path.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
            }
        }
    }
}

fn filename(source: &Path) -> String {
    let stem = source
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    let stem = stem.strip_suffix(".import.ron").unwrap_or_else(|| {
        source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("model")
    });
    let safe: String = stem
        .chars()
        .take(80)
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let safe = safe.trim_matches('-');
    if safe.is_empty() {
        "model".into()
    } else {
        safe.into()
    }
}

fn publish(
    layer: PathBuf,
    stem: &str,
    known: &[String],
    bytes: &[u8],
    grid: voxel_engine::source::PrefabGrid,
) -> Result<Prepared> {
    let parent = layer.parent().context("authoring layer has no directory")?;
    let imports = parent.join("imports");
    match std::fs::create_dir(&imports) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                std::fs::symlink_metadata(&imports)?.is_dir(),
                "{} is not a local imports directory",
                imports.display()
            );
        }
        Err(e) => return Err(e).with_context(|| format!("creating {}", imports.display())),
    }
    for i in 1u64.. {
        let name = if i == 1 {
            stem.to_owned()
        } else {
            format!("{stem}-{i}")
        };
        if known.contains(&name) {
            continue;
        }
        let folder = imports.join(&name);
        match std::fs::create_dir(&folder) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            result => result.with_context(|| format!("creating {}", folder.display()))?,
        }
        let relative = Path::new("imports").join(&name).join("model.lvm");
        let asset = Prepared {
            layer,
            relative,
            name,
            grid,
            keep: false,
        };
        // This new directory belongs exclusively to this import. A failed
        // write or rejected definition releases it through Prepared::drop.
        voxel_scene::write::write_bytes(&folder.join("model.lvm"), bytes)?;
        return Ok(asset);
    }
    unreachable!()
}

impl Import {
    pub(super) fn new(scene: &Scene) -> Self {
        let materials: Vec<String> = (1..=u8::MAX)
            .map(|i| scene.materials().name(i))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let material = materials.iter().position(|s| s == "stone").unwrap_or(0);
        Self {
            path: String::new(),
            replace_path: false,
            materials,
            material,
            worker: None,
        }
    }

    fn start(&mut self, scene: &Scene, names: Vec<String>) -> Result<()> {
        ensure!(
            !scene.stack().playing(),
            "stop Play before importing an authored asset"
        );
        ensure!(self.worker.is_none(), "an import is already in progress");
        let layer = scene.stack().layers()[scene.stack().target()].path.clone();
        let text = self.path.trim();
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
            None => layer.parent().context("layer has no directory")?.join(text),
        };
        let fallback = self
            .materials
            .get(self.material)
            .cloned()
            .unwrap_or_default();
        let palette = scene.materials().clone();
        let (block, voxel_m) = (scene.frame().block, scene.frame().voxel_m);
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("model-import".into())
            .spawn(move || {
                voxel_engine::stream::background_priority();
                let result =
                    voxel_scene::import::source_model(&source, &palette, block, voxel_m, &fallback)
                        .with_context(|| format!("importing {}", source.display()))
                        .and_then(|model| {
                            let mut bytes = Vec::new();
                            model.write_lvm(&palette, &mut bytes)?;
                            publish(layer, &filename(&source), &names, &bytes, model.grid())
                        });
                let _ = tx.send(result);
            })?;
        self.worker = Some(rx);
        Ok(())
    }

    pub(super) fn panel(&self, scale: f64, notice: Option<&str>) -> Panel {
        let size = [WIDTH, 180].map(|x| (x as f64 * scale).ceil() as u32);
        let mut p = Panel {
            rgba: [25, 31, 37, 255u8].repeat((size[0] * size[1]) as usize),
            size,
            scale,
        };
        p.text(15., 8., 17., "Import model", [239, 244, 242]);
        p.text(270., 8., 13., "Esc  Back", ACCENT);
        p.text(
            15.,
            36.,
            13.,
            "Source path or dropped .vox, .obj, .import.ron",
            [190, 205, 211],
        );
        let tail: String = self
            .path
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
            &format!(
                "Fallback material   ‹  {}  ›",
                self.materials
                    .get(self.material)
                    .map_or("none", String::as_str)
            ),
            ACCENT,
        );
        p.text(
            15.,
            113.,
            15.,
            if self.worker.is_some() {
                "Converting model…"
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
        if !self.active || self.graphics.is_some() || self.drag.is_some()
            || self.browser.as_ref().is_some_and(|browser| browser.editing_text()) {
            return Ok(false);
        }
        if self.palette.is_none() {
            self.toggle_assets(scene)?;
        }
        let palette = self.palette.as_mut().unwrap();
        palette.clear_query();
        let ui = palette.import.get_or_insert_with(|| Import::new(scene));
        ensure!(ui.worker.is_none(), "wait for the current import");
        ui.path = path
            .to_str()
            .context("source path contains invalid Unicode")?
            .to_owned();
        ui.replace_path = true;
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
        let p = self.palette.as_mut()?;
        let ui = p.import.as_mut()?;
        match code {
            KeyCode::Escape => {
                p.import = None;
            }
            _ if ui.worker.is_some() => return Some(Ok(false)),
            KeyCode::Enter | KeyCode::NumpadEnter => {
                if let Err(e) = ui.start(scene, p.names.clone()) {
                    return Some(Err(e));
                }
            }
            KeyCode::ArrowLeft | KeyCode::ArrowRight if !ui.materials.is_empty() => {
                let len = ui.materials.len();
                ui.material = (ui.material
                    + if code == KeyCode::ArrowLeft {
                        len - 1
                    } else {
                        1
                    })
                    % len;
            }
            KeyCode::Backspace => {
                if std::mem::take(&mut ui.replace_path) {
                    ui.path.clear();
                } else {
                    ui.path.pop();
                }
            }
            KeyCode::KeyA if mods.control_key() => ui.replace_path = true,
            _ if !mods.control_key() && !mods.super_key() => {
                if let Some(text) = text {
                    if !text.is_empty() && text.chars().all(|c| !c.is_control()) {
                        if std::mem::take(&mut ui.replace_path) {
                            ui.path.clear();
                        }
                        ui.path.push_str(text);
                    }
                }
            }
            _ => {}
        }
        self.status(None);
        Some(Ok(false))
    }

    pub fn poll_import(&mut self, scene: &mut Scene) -> Option<Result<bool>> {
        let ui = self.palette.as_mut()?.import.as_mut()?;
        let result = match ui.worker.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("import thread stopped")),
            Ok(r) => r,
        };
        ui.worker = None;
        let outcome = result.and_then(|mut asset| {
            ensure!(
                scene.stack().layers()[scene.stack().target()].path == asset.layer
                    && !scene.playing(),
                "authoring target changed during import"
            );
            ensure!(
                scene
                    .stage()
                    .defs_of::<ModelDef>()?
                    .iter()
                    .all(|(n, _)| *n != asset.name),
                "model name was taken during import"
            );
            let fields = Fields::of(&ModelDef {
                from: ModelRef::File(asset.relative.clone()),
            })?;
            self.apply_edit(
                scene,
                Change::Define {
                    kind: ModelDef::NAME.into(),
                    name: asset.name.clone(),
                    fields,
                },
            )?;
            asset.keep = true;
            let palette = self.palette.as_mut().expect("the active import palette");
            palette.names.push(asset.name.clone());
            palette.names.sort_unstable();
            palette.members.clear();
            palette.chosen = Some((asset.name.clone(), asset.grid));
            palette.import = None;
            palette.clear_query();
            log::info!(
                "imported model {} as {}",
                asset.name,
                asset.relative.display()
            );
            self.status(Some(format!("Imported {}", asset.name)));
            Ok(true)
        });
        Some(outcome.map_err(|e| {
            log::warn!("import failed: {e:#}");
            anyhow::anyhow!("{}", e.root_cause())
        }))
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
            if let Some(r) = editor.poll_import(scene) {
                return r;
            }
            ensure!(Instant::now() < deadline, "timed out loading model");
            std::thread::sleep(Duration::from_millis(2));
        }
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
