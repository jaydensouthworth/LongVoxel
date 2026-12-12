//! Passive source refresh is the default. Automatic reimport is opt-in per
//! document and only follows saves seen after enabling it. The watcher has no
//! timer, thread or dep checks in standalone games.
mod dock;
#[cfg(test)]
mod tests;
use super::super::assets::{Import, Prepared};
use super::{Action, Detail, Editor, Focus, Live, Request, Scene, State, STATUS};
use anyhow::{ensure, Context, Result};
pub(super) use dock::{Control, Panel};
use std::collections::HashMap;
use std::sync::{
    mpsc::{self, Receiver, Sender, TryRecvError},
    Arc,
};
use std::time::{Duration, Instant};
use voxel_scene::import::{ImportCatalog, ImportCheck, ImportFile, ImportScanner};

const INTERVAL: Duration = Duration::from_millis(850);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    Off,
    #[default]
    Notify,
    Auto,
}

type Changes = HashMap<&'static str, std::collections::HashSet<String>>;

enum Work {
    Check {
        catalog: Option<voxel_scene::assets::AssetScan>,
        previous: Arc<Vec<Row>>,
        force: bool,
        auto: bool,
    },
    Retire(Arc<Vec<Row>>, Changes),
}

struct Report {
    rows: Vec<Row>,
    changes: Changes,
    ready: bool,
}

struct Checked {
    previous: Arc<Vec<Row>>,
    report: Result<Option<Report>>,
    auto: bool,
}

struct Scanner {
    request: Sender<Work>,
    results: Receiver<Checked>,
}
impl Scanner {
    fn spawn() -> Result<Self> {
        let (request, work) = mpsc::channel::<Work>();
        let (result, results) = mpsc::channel();
        std::thread::Builder::new()
            .name("source-check".into())
            .spawn(move || {
                voxel_engine::stream::background_priority();
                let mut scanner = ImportScanner::default();
                let mut active = ImportCatalog::default();
                while let Ok(job) = work.recv() {
                    match job {
                        Work::Retire(rows, changes) => drop((rows, changes)),
                        Work::Check {
                            catalog,
                            previous,
                            force,
                            auto,
                        } => {
                            let report = (|| {
                                if let Some(snapshot) = catalog {
                                    active = snapshot.import_catalog()?;
                                }
                                let checks = scanner.check(&active, force);
                                Ok(Report::build(&previous, checks, auto))
                            })();
                            if result
                                .send(Checked {
                                    previous,
                                    report,
                                    auto,
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            })?;
        Ok(Self { request, results })
    }
}

#[derive(PartialEq, Eq, Default, Clone, Copy, Debug)]
enum Follow {
    #[default]
    Idle,
    Confirm,
    Ready,
}

#[derive(Clone, PartialEq, Eq)]
struct Row {
    check: ImportCheck,
    follow: Follow,
    failure: Option<String>,
}

impl Row {
    fn observe(check: ImportCheck, prior: Option<&Self>, auto: bool) -> Self {
        let mut next = Self {
            check,
            follow: Follow::Idle,
            failure: None,
        };
        if let Some(old) = prior {
            if next.check == old.check {
                next.failure = old.failure.clone();
            }
            if auto
                && next.check.file.authored_here
                && next.check.tracked()
                && next.check.changed()
                && !next.check.missing()
                && old.check.tracked()
            {
                // New revision files (including Undo), opening a project with
                // old imports and changing the write layer set a baseline.
                // Externally edited input bytes have to settle for two polls.
                next.follow = if old.check.observed != next.check.observed {
                    Follow::Confirm
                } else if old.follow != Follow::Idle && next.check == old.check {
                    Follow::Ready
                } else {
                    Follow::Idle
                };
            }
        }
        next
    }
}

struct Refresh {
    check: ImportCheck,
    worker: Receiver<Result<Prepared>>,
    auto: bool,
}

#[derive(Default)]
pub(super) struct Watch {
    mode: Mode,
    worker: Option<Scanner>,
    definition: Option<(u64, usize)>,
    waiting: bool,
    checked: bool,
    ready: bool,
    force: bool,
    due: Option<Instant>,
    rows: Arc<Vec<Row>>,
    changes: Changes,
    refresh: Option<Refresh>,
}
impl Watch {
    fn set_mode(&mut self, mode: Mode) {
        if mode != self.mode {
            // Dropping a pending conversion rolls back its unpublished files.
            *self = Self {
                mode,
                ..Self::default()
            };
        }
        self.check_now();
    }

    fn check_now(&mut self) {
        self.force = true;
        self.due = None;
    }

    pub(super) fn count(&self) -> usize {
        self.changes.values().map(|set| set.len()).sum()
    }

    pub(super) fn changed(&self, kind: &str, name: &str) -> bool {
        self.changes.get(kind).is_some_and(|set| set.contains(name))
    }

    fn scan(&mut self, scene: &Scene, can_follow: bool) -> Result<bool> {
        if self.mode == Mode::Off {
            return Ok(false);
        }
        let now = Instant::now();
        let current = (scene.definitions_revision(), scene.stack().target());
        let auto = self.mode == Mode::Auto && can_follow;
        if self.waiting {
            let worker = self.worker.as_ref().unwrap();
            let checked = match worker.results.try_recv() {
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => anyhow::bail!("source checker stopped"),
                Ok(checked) => checked,
            };
            self.waiting = false;
            // A user action can switch write layers, edit the stack, create
            // a redo branch or start a manual refresh during a background pass.
            if self.definition == Some(current)
                && auto == checked.auto
                && Arc::ptr_eq(&checked.previous, &self.rows)
            {
                drop(checked.previous);
                // Even if a very large project takes longer than a normal
                // interval to scan, leave I/O headroom between passes.
                if !self.force {
                    self.due = Some(now + INTERVAL);
                }
                let first = !std::mem::replace(&mut self.checked, true);
                let Some(report) = checked.report? else {
                    return Ok(first);
                };
                let old = std::mem::replace(&mut self.rows, Arc::new(report.rows));
                let changes = std::mem::replace(&mut self.changes, report.changes);
                self.ready = report.ready;
                let _ = worker.request.send(Work::Retire(old, changes));
                return Ok(true);
            }
            if checked.report.is_err() {
                self.definition = None;
            }
            if let Ok(Some(old)) = checked.report {
                let _ = worker
                    .request
                    .send(Work::Retire(Arc::new(old.rows), old.changes));
            }
            self.due = None;
        }
        let changed = self.definition != Some(current);
        if !changed && self.due.is_some_and(|t| t > now) {
            return Ok(false);
        }
        if self.worker.is_none() {
            self.worker = Some(Scanner::spawn()?);
        }
        self.worker
            .as_ref()
            .unwrap()
            .request
            .send(Work::Check {
                catalog: changed.then(|| scene.plan_asset_index()),
                previous: self.rows.clone(),
                auto,
                force: std::mem::take(&mut self.force),
            })
            .context("source checker stopped")?;
        self.definition = Some(current);
        self.waiting = true;
        Ok(false)
    }

    fn start(&mut self, scene: &Scene, index: usize, auto: bool) -> Result<()> {
        ensure!(self.refresh.is_none(), "An asset is already converting");
        Arc::make_mut(&mut self.rows)
            .get_mut(index)
            .context("Choose a linked asset")?
            .follow = Follow::Idle;
        self.ready = self.rows.iter().any(|r| r.follow == Follow::Ready);
        let row = &mut Arc::make_mut(&mut self.rows)[index];
        let c = &row.check;
        let source = c.link.as_ref().context("Use R to choose a source file")?;
        if auto {
            // A changed writer can still reference the same file. Never add
            // a surprise override to an unrelated layer.
            let f = &c.file;
            let field = if f.media.is_some() { "file" } else { "from" };
            ensure!(
                scene.stage().def_field_written_in(f.kind(), &f.name, field)
                    == Some(&scene.stack().layers()[scene.stack().target()].path),
                "Write layer changed"
            );
            if f.media.is_none() && !scene.model_rule_layers(&f.name)?.is_empty() {
                row.failure = Some("Baked into terrain   Enter to rebuild the world".into());
                return Ok(());
            }
        }
        let worker = Import::refresh(scene, &c.file, source)?;
        row.failure = None;
        self.refresh = Some(Refresh {
            worker,
            check: c.clone(),
            auto,
        });
        Ok(())
    }

    fn remember_failure(&mut self, check: &ImportCheck, msg: String) {
        if let Some(r) = Arc::make_mut(&mut self.rows)
            .iter_mut()
            .find(|r| r.check == *check)
        {
            r.failure = Some(msg);
        }
    }
}

impl Editor {
    fn refresh_safe(&self) -> bool {
        let s = &self.studio.state;
        self.drag.is_none()
            && self.drag_preview.is_none()
            && self.pose_job.is_none()
            && self.marquee.is_none()
            && self.palette.is_none()
            && self.brush.is_none()
            && self.brush_worker.is_none()
            && self.graphics.is_none()
            && self.browser.is_none()
            && s.input.is_none()
            && !s.library.reviewing()
            && s.files.is_none()
            && s.menu.is_none()
            && s.route.is_none()
            && s.material.is_none()
            && s.row_drag.is_none()
            && s.asset_drag.is_none()
            && s.scrub.is_none()
            && s.control.is_none()
            && s.resize.is_none()
            && s.timeline.is_none()
            && s.listening.is_none()
    }

    pub(in crate::viewer) fn poll_sources(
        &mut self,
        scene: &mut Scene,
        live: Option<&Live>,
    ) -> Option<Result<bool>> {
        if !self.docked() || !self.active || self.rebuilding() || self.playing() {
            return None;
        }
        let can_follow = self.history_depth().1 == 0;
        let state = &mut self.studio.state;
        match state.watch.scan(scene, can_follow) {
            Ok(true) => {
                state.repaint |= (1 << 4) | STATUS;
                if let Some(Detail::Sources(p)) = &mut state.detail {
                    p.update(&state.watch);
                }
            }
            Err(error) => {
                state.watch.set_mode(Mode::Off);
                state.dirty = true;
                return Some(Err(error));
            }
            Ok(false) => {}
        }
        if state.watch.refresh.is_none() && !state.watch.ready {
            return None;
        }
        if !self.refresh_safe() {
            return None;
        }
        let state = &mut self.studio.state;
        let watch = &mut state.watch;
        let Some(job) = watch.refresh.as_ref() else {
            if watch.mode == Mode::Auto
                && can_follow
                && watch.definition == Some((scene.definitions_revision(), scene.stack().target()))
                && !watch.waiting
            {
                if let Some(index) = watch.rows.iter().position(|r| r.follow == Follow::Ready) {
                    state.repaint |= (1 << 4) | STATUS;
                    if let Err(error) = watch.start(scene, index, true) {
                        Arc::make_mut(&mut watch.rows)[index].failure = Some(error.to_string());
                        return Some(Err(error));
                    }
                }
            }
            return None;
        };
        let ready = match job.worker.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("source refresh worker stopped"))
            }
            Ok(r) => r,
        };
        let job = watch.refresh.take().unwrap();
        state.repaint |= (1 << 4) | STATUS;
        watch.check_now();
        if job.auto && (!can_follow || !watch.rows.iter().any(|r| r.check == job.check)) {
            // A newer save or an Undo superseded the staged revision.
            return None;
        }
        let outcome =
            ready.and_then(|prepared| self.commit_import(scene, live, prepared, true, false));
        match &outcome {
            Err(e) => {
                log::warn!("refresh of {} failed: {e:#}", job.check.file.name);
                self.studio
                    .state
                    .watch
                    .remember_failure(&job.check, e.root_cause().to_string());
            }
            Ok(true) => self.studio.state.gallery.invalidate(),
            _ => {}
        }
        Some(outcome.map_err(|e| anyhow::anyhow!("{}   {}", job.check.file.name, e.root_cause())))
    }
}

impl Report {
    /// The common unchanged case also stays on the worker. Play and the
    /// docked viewport never have to compare or free a table of source paths.
    fn build(previous: &[Row], checks: Vec<ImportCheck>, auto: bool) -> Option<Self> {
        if previous.len() == checks.len()
            && previous.iter().zip(&checks).all(|(r, c)| {
                r.check == *c && (r.follow == Follow::Idle || (r.follow == Follow::Ready && auto))
            })
        {
            return None;
        }
        let prior: HashMap<&ImportFile, &Row> =
            previous.iter().map(|r| (&r.check.file, r)).collect();
        let mut changes = Changes::new();
        let mut ready = false;
        let rows = checks
            .into_iter()
            .map(|c| {
                if c.changed() {
                    changes
                        .entry(c.file.kind())
                        .or_default()
                        .insert(c.file.name.clone());
                }
                let old = prior.get(&c.file).copied();
                let row = Row::observe(c, old, auto);
                ready |= row.follow == Follow::Ready;
                row
            })
            .collect();
        Some(Report {
            rows,
            changes,
            ready,
        })
    }
}
