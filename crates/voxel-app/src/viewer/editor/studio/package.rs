//! Package saved scenes as a playable project or a data distribution.
mod job;
mod view;

use super::*;
use anyhow::{ensure, Context};
use job::Job;
use std::collections::BTreeSet;
use voxel_scene::{package::PackageOptions, Project};
use winit::keyboard::ModifiersState as Mods;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Control {
    Open,
    Close,
    Highlight(usize),
    Toggle(usize),
    Entry(usize),
    All,
    Player,
    Sources,
    Run,
    Verify,
    Cancel,
    Refresh,
    Handled,
}

pub(super) struct Panel {
    project: Project,
    names: Vec<String>,
    cursor: usize,
    top: usize,
    lines: usize,
    scenes: BTreeSet<String>,
    entry: String,
    player: bool,
    sources: bool,
    pub(super) output: String,
    job: Option<Job>,
    message: Option<(bool, String)>,
}

impl Panel {
    fn open(scene: &Scene) -> Result<Self> {
        let project = Project::find(scene.root_file())?;
        let files = project.scene_files()?;
        let active = scene.root_file().canonicalize()?;
        let entry = files
            .iter()
            .find(|(_, path)| path.canonicalize().as_ref().ok() == Some(&active))
            .map(|(name, _)| name.clone())
            .context("Save the scene in this project first")?;
        let output = available(&project, &entry);
        let cursor = files.keys().position(|n| *n == entry).unwrap_or(0);
        Ok(Self {
            project,
            names: files.into_keys().collect(),
            cursor,
            top: 0,
            lines: 1,
            scenes: BTreeSet::from([entry.clone()]),
            entry,
            player: true,
            sources: false,
            output,
            job: None,
            message: None,
        })
    }
    fn reload(&mut self) -> Result<()> {
        let names: Vec<_> = self.project.scene_files()?.into_keys().collect();
        ensure!(!names.is_empty(), "No saved scenes in this project");
        self.scenes.retain(|n| names.contains(n));
        if self.scenes.is_empty() {
            self.scenes.insert(names[0].clone());
        }
        if !self.scenes.contains(&self.entry) {
            self.entry = self.scenes.first().unwrap().clone();
        }
        self.cursor = names.iter().position(|n| *n == self.entry).unwrap_or(0);
        self.names = names;
        self.scroll(0);
        Ok(())
    }
    pub(super) fn scroll(&mut self, n: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(n)
            .min(self.names.len().saturating_sub(1));
        self.top = self
            .top
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(self.lines))
            .min(self.names.len().saturating_sub(self.lines));
    }
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }
    fn ready(&self) -> Result<()> {
        ensure!(self.job.is_none(), "A package job is running");
        Ok(())
    }
    pub(super) fn edit_path(&mut self, text: &str) -> Result<()> {
        self.ready()?;
        ensure!(!text.trim().is_empty(), "Enter an output directory");
        self.output = text.trim().to_owned();
        self.message = None;
        Ok(())
    }
    pub(super) fn poll(&mut self) -> bool {
        let Some(job) = &mut self.job else {
            return false;
        };
        if !job.finished() {
            return job.poll();
        }
        let job = self.job.take().unwrap();
        let label = if job.verify {
            "verified"
        } else {
            "built + verified"
        };
        let path = job.path.clone();
        let note = match job.finish() {
            Ok(m) => (
                true,
                format!(
                    "{label}   {}   {} scenes   {} files   {:.2} MiB   {}",
                    m.entry,
                    m.scenes.len(),
                    m.files.len(),
                    m.total_bytes() as f64 / 1048576.,
                    if m.player.is_some() { "native" } else { "data" }
                ),
            ),
            Err(e) => (false, format!("{e:#}")),
        };
        if note.0 {
            log::info!("editor package {}  {}", path.display(), note.1);
        } else {
            log::warn!("editor package {}  {}", path.display(), note.1);
        }
        self.message = Some(note);
        true
    }
    fn run(&mut self, scene: &Scene, verify: bool) -> Result<()> {
        self.ready()?;
        let path = self.project.root.join(&self.output);
        let plan = if verify {
            None
        } else {
            ensure!(
                !scene.has_unsaved_changes(),
                "Save the scene with Ctrl+S before packaging"
            );
            ensure!(
                !path.try_exists()?,
                "Choose a new folder. This one already exists"
            );
            ensure!(
                !self.scenes.is_empty() && self.scenes.contains(&self.entry),
                "Select the starting scene"
            );
            Some(PackageOptions {
                scenes: self.scenes.clone(),
                entry: Some(self.entry.clone()),
                sources: self.sources,
                player: self.player.then(std::env::current_exe).transpose()?,
                ..Default::default()
            })
        };
        self.message = None;
        self.job = Some(Job::start(
            self.project.clone(),
            scene.registry().clone(),
            path,
            plan,
        )?);
        Ok(())
    }
    fn edit(&mut self, op: Control) -> Result<()> {
        self.ready()?;
        match op {
            Control::Highlight(i) | Control::Entry(i) | Control::Toggle(i) => {
                let name = self.names.get(i).context("Scene list changed")?.clone();
                self.cursor = i;
                if op == Control::Entry(i) {
                    self.entry = name.clone();
                    self.scenes.insert(name);
                } else if op == Control::Toggle(i) {
                    if self.scenes.contains(&name) {
                        ensure!(
                            self.scenes.len() > 1,
                            "Keep at least one scene in the package"
                        );
                        self.scenes.remove(&name);
                        if self.entry == name {
                            self.entry = self.scenes.first().unwrap().clone();
                        }
                    } else {
                        self.scenes.insert(name);
                    }
                }
                self.scroll(0);
            }
            Control::Player => self.player = !self.player,
            Control::Sources => self.sources = !self.sources,
            Control::All => {
                self.scenes = if self.scenes.len() == self.names.len() {
                    BTreeSet::from([self.entry.clone()])
                } else {
                    self.names.iter().cloned().collect()
                };
            }
            Control::Refresh => self.reload()?,
            _ => unreachable!(),
        }
        if !matches!(op, Control::Highlight(_)) {
            self.message = None;
        }
        Ok(())
    }
}

fn available(project: &Project, entry: &str) -> String {
    let base = format!("builds/{entry}");
    let mut path = base.clone();
    for i in 2..=1000 {
        if !project.root.join(&path).exists() {
            break;
        }
        path = format!("{base}-{i}");
    }
    path
}

impl State {
    pub(super) fn package_open(&self) -> bool {
        matches!(self.detail, Some(Detail::Package))
    }
    pub(super) fn package_mut(&mut self) -> Result<&mut Panel> {
        self.package.as_deref_mut().context("Open Build Project")
    }
}

impl Editor {
    pub(super) fn open_package(
        &mut self,
        scene: &Scene,
        arg: &str,
        verify: bool,
    ) -> Result<Request> {
        ensure!(!self.playing(), "Stop play to package scenes");
        self.guard_material()?;
        if self.studio.state.package.is_none() {
            self.studio.state.package = Some(Box::new(Panel::open(scene)?));
        }
        if !arg.is_empty() {
            self.studio.state.package_mut()?.edit_path(arg)?;
        }
        self.close_brush();
        self.close_browser();
        self.cancel_assets();
        self.studio.state.timeline = None;
        self.studio.state.detail = Some(Detail::Package);
        self.focus_dock(Focus::Assets);
        self.status(None);
        if verify {
            self.studio.state.package_mut()?.run(scene, true)?;
        }
        Ok(Request::Handled)
    }
    pub(super) fn package_control(&mut self, scene: &mut Scene, op: Control) -> Result<Request> {
        if op == Control::Open {
            return self.open_package(scene, "", false);
        }
        if op == Control::Handled {
            return Ok(Request::Handled);
        }
        self.focus_dock(Focus::Assets);
        self.status(None);
        if self.studio.state.package_mut()?.busy()
            && !matches!(op, Control::Close | Control::Cancel)
        {
            return Ok(Request::Handled);
        }
        match op {
            Control::Close => self.studio.state.detail = None,
            Control::Cancel => {
                if let Some(job) = &self.studio.state.package_mut()?.job {
                    job.cancel()
                }
            }
            Control::Run | Control::Verify => {
                if op == Control::Run {
                    self.guard_material()?;
                    self.check_routes("Build")?;
                }
                let panel = self.studio.state.package_mut()?;
                if let Err(e) = panel.run(scene, op == Control::Verify) {
                    panel.message = Some((false, format!("{e:#}")));
                }
            }
            _ => {
                let panel = self.studio.state.package_mut()?;
                if let Err(e) = panel.edit(op) {
                    panel.message = Some((false, e.to_string()));
                }
            }
        }
        Ok(Request::Handled)
    }
    pub(super) fn package_key(
        &mut self,
        key: KeyCode,
        mods: Mods,
        first: bool,
        count: Option<usize>,
        repeat: bool,
    ) -> Option<Action> {
        use KeyCode::*;
        let state = &mut self.studio.state;
        if state.focus != Focus::Assets || !state.package_open() {
            return None;
        }
        let panel = state.package.as_mut()?;
        let n = count.unwrap_or(1) as isize;
        let movement = match key {
            KeyJ | ArrowDown if mods.is_empty() => Some(n),
            KeyK | ArrowUp if mods.is_empty() => Some(-n),
            PageUp => Some(-(panel.lines as isize)),
            PageDown => Some(panel.lines as isize),
            Home => Some(-(panel.cursor as isize)),
            End => Some(isize::MAX),
            KeyG if first || mods.shift_key() => Some(if first || count.is_some() {
                n - 1 - panel.cursor as isize
            } else {
                isize::MAX
            }),
            _ => None,
        };
        if let Some(by) = movement {
            panel.scroll(by);
            state.repaint |= (1 << 4) | STATUS;
            self.status(None);
            return Some(Action::Package(Control::Handled));
        }
        let op = match key {
            Enter | NumpadEnter if mods == Mods::CONTROL => Control::Run,
            _ if !mods.is_empty() => return None,
            Escape => Control::Close,
            KeyO | KeyI if panel.job.is_none() => return Some(Action::Prompt(Prompt::Output)),
            KeyX if panel.job.is_some() => Control::Cancel,
            KeyX | Space => Control::Toggle(panel.cursor),
            Enter | NumpadEnter | KeyL | ArrowRight => Control::Entry(panel.cursor),
            KeyA => Control::All,
            KeyP => Control::Player,
            KeyS => Control::Sources,
            KeyV => Control::Verify,
            KeyR => Control::Refresh,
            KeyH | ArrowLeft | Delete | KeyD | KeyI | KeyO => Control::Handled,
            _ => return None,
        };
        Some(Action::Package(if repeat { Control::Handled } else { op }))
    }
}
