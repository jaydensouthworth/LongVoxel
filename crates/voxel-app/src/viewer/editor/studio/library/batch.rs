//! Project selection lives independently of the cursor, pane and current search.
//! A frozen list of new sources goes to the import worker only on confirmation.
use super::super::{Action, Editor};
use super::{Control, Entry, Item, Library, Scope};
use anyhow::{ensure, Context, Result};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};
use voxel_scene::{
    assets::Asset,
    import::{BatchImport, PreparedBatch},
    Scene,
};
use winit::keyboard::KeyCode;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::viewer::editor::studio) enum BatchOp {
    Run,
    Back,
    Step(isize),
    Select(usize),
    Remove(usize),
    Fallback(isize),
}

#[derive(Default)]
struct Progress {
    cancel: AtomicBool,
    done: AtomicUsize,
}

struct Job {
    rx: Receiver<Result<PreparedBatch>>,
    progress: Arc<Progress>,
    shown: usize,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

impl Job {
    fn start(plan: BatchImport) -> Result<Self> {
        let progress = Arc::new(Progress::default());
        let track = progress.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("lv-batch-import".into())
            .spawn(move || {
                let result = plan.run_while(|done, _| {
                    track.done.store(done, Ordering::Relaxed);
                    !track.cancel.load(Ordering::Relaxed)
                });
                let _ = tx.send(result);
            })?;
        Ok(Self {
            progress,
            rx,
            shown: 0,
        })
    }
}

pub(super) struct Review {
    pub entries: Arc<super::index::Entries>,
    pub inputs: Vec<usize>,
    pub skipped: usize,
    pub kinds: std::collections::BTreeMap<String, usize>,
    pub target: String,
    pub selected: usize,
    pub offset: usize,
    pub page: usize,
    pub error: Option<String>,
    materials: Vec<String>,
    fallback: usize,
    job: Option<Job>,
}

impl Review {
    pub fn fallback(&self) -> &str {
        self.materials
            .get(self.fallback)
            .map_or("none", String::as_str)
    }

    pub fn progress(&self) -> Option<(usize, bool)> {
        self.job
            .as_ref()
            .map(|job| (job.shown, job.progress.cancel.load(Ordering::Relaxed)))
    }

    pub fn step(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.inputs.len().saturating_sub(1));
        self.offset = self
            .offset
            .clamp(
                (self.selected + 1).saturating_sub(self.page.max(1)),
                self.selected,
            )
            .min(self.inputs.len().saturating_sub(self.page));
    }
}

impl Library {
    pub(super) fn mark_selection(&mut self, op: Control) {
        let empty = self.marks.is_empty();
        match op {
            Control::Toggle(row) | Control::Range(row) => {
                let Some(&i) = self.result.get(row) else {
                    return;
                };
                if matches!(op, Control::Range(_)) {
                    let start = *self.anchor.get_or_insert(self.view.selected);
                    self.marks
                        .extend(&self.result[start.min(row)..=start.max(row)]);
                } else {
                    self.marks.toggle(i);
                    self.anchor = Some(row);
                }
                self.view.left = false;
                self.view.selected = row;
            }
            Control::MarkAll => {
                self.marks.extend(&self.result);
                self.view.left = false;
            }
            Control::ClearMarks => {
                self.marks.clear();
                self.anchor = None;
            }
            _ => return,
        }
        if self.view.scope == Scope::Marked {
            if self.marks.is_empty() {
                self.navigate(Scope::All, false);
            } else {
                self.filter();
            }
        }
        if empty != self.marks.is_empty() {
            self.sidebar();
        }
        self.bound();
    }

    pub(super) fn review_import(&mut self, scene: &Scene) -> Result<()> {
        ensure!(
            self.worker.is_none(),
            "Project files are being indexed. Retry when the scan finishes"
        );
        let stack = scene.stack();
        stack.writable(stack.target())?;
        let target = &stack.layers()[stack.target()].path;
        let mut inputs = Vec::with_capacity(self.marks.len());
        let mut skipped = 0;
        let cursor = self
            .result
            .get(self.view.selected)
            .filter(|_| self.marks.is_empty());
        let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
        for i in self.marks.iter().chain(cursor.copied()) {
            let row = &self.index.rows[i];
            if self.index.importable.contains(i) {
                *kinds.entry(row.kind.as_str()).or_default() += 1;
                inputs.push(i);
            } else {
                skipped += 1;
            }
        }
        ensure!(
            !inputs.is_empty(),
            "Mark new files with v or search is:unlinked and press Ctrl+A"
        );
        let materials: Vec<_> = (1..=u8::MAX)
            .map(|i| scene.materials().name(i))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let fallback = materials.iter().position(|s| s == "stone").unwrap_or(0);
        self.review = Some(Review {
            entries: self.index.rows.clone(),
            inputs,
            skipped,
            kinds: kinds
                .into_iter()
                .map(|(kind, n)| (kind.to_owned(), n))
                .collect(),
            target: target
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            materials,
            fallback,
            selected: 0,
            offset: 0,
            page: self.page.max(1),
            job: None,
            error: None,
        });
        Ok(())
    }

    pub(super) fn batch_control(&mut self, scene: &Scene, op: BatchOp) -> Result<()> {
        let review = self
            .review
            .as_mut()
            .context("Select files before importing")?;
        if let Some(job) = &review.job {
            if op == BatchOp::Back {
                job.progress.cancel.store(true, Ordering::Relaxed);
            }
            return Ok(());
        }
        match op {
            BatchOp::Back => self.review = None,
            BatchOp::Run => {
                let paths = review
                    .inputs
                    .iter()
                    .map(|&i| review.entries[i].file.clone())
                    .collect();
                review.error = None;
                review.job = Some(Job::start(
                    scene.plan_import_batch(paths, review.fallback())?,
                )?);
            }
            BatchOp::Step(n) => review.step(n),
            BatchOp::Select(i) => {
                review.selected = i;
                review.step(0);
            }
            BatchOp::Remove(i) if i < review.inputs.len() => {
                let excluded = review.inputs.remove(i);
                if let Some(count) = review.kinds.get_mut(&review.entries[excluded].kind) {
                    *count -= 1;
                }
                review.error = None;
                if review.inputs.is_empty() {
                    self.review = None;
                } else {
                    review.step(0);
                }
            }
            BatchOp::Remove(_) => {}
            BatchOp::Fallback(n) => {
                let count = review.materials.len().max(1) as isize;
                review.fallback = (review.fallback as isize + n).rem_euclid(count) as usize;
            }
        }
        Ok(())
    }

    pub(in crate::viewer::editor::studio) fn reviewing(&self) -> bool {
        self.review.is_some()
    }

    pub(in crate::viewer::editor::studio) fn importable_marks(&self) -> usize {
        self.marks.intersection_len(&self.index.importable)
    }

    pub(in crate::viewer::editor::studio) fn marked(&self) -> bool {
        !self.marks.is_empty()
    }

    pub(in crate::viewer::editor::studio) fn batch_key(
        &self,
        key: KeyCode,
        repeat: bool,
    ) -> Option<Action> {
        use KeyCode::*;
        let panel = self.review.as_ref()?;
        let page = panel.page as isize;
        let op = match key {
            KeyJ | ArrowDown => BatchOp::Step(1),
            KeyK | ArrowUp => BatchOp::Step(-1),
            KeyL | ArrowRight => BatchOp::Fallback(1),
            KeyH | ArrowLeft => BatchOp::Fallback(-1),
            PageUp => BatchOp::Step(-page),
            PageDown => BatchOp::Step(page),
            Home => BatchOp::Step(isize::MIN),
            End => BatchOp::Step(isize::MAX),
            KeyX | Delete if !repeat => BatchOp::Remove(panel.selected),
            Escape if !repeat => BatchOp::Back,
            Enter | NumpadEnter if !repeat => BatchOp::Run,
            _ => return None,
        };
        Some(Action::Project(Control::Batch(op)))
    }

    pub(super) fn was_imported(imported: &[Asset], entry: &Entry) -> bool {
        if !entry.current {
            return false;
        }
        let Item::Definition { kind, .. } = &entry.item else {
            return false;
        };
        imported
            .binary_search_by(|a| a.kind.cmp(kind).then_with(|| a.name.cmp(&entry.name)))
            .is_ok()
    }
}

impl Editor {
    pub(in crate::viewer) fn poll_batch(&mut self, scene: &mut Scene) -> Option<Result<bool>> {
        let state = &mut self.studio.state;
        let library = &mut state.library;
        let panel = library.review.as_mut()?;
        let job = panel.job.as_mut()?;
        let n = job.progress.done.load(Ordering::Relaxed);
        if n != job.shown {
            job.shown = n;
            state.repaint |= 1 << 4;
        }
        let result = match job.rx.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Import worker stopped")),
            Ok(result) => result,
        };
        state.dirty = true;
        let cancelled = job.progress.cancel.load(Ordering::Relaxed);
        if cancelled {
            // A fast final conversion can race Esc. Even when the worker
            // finished, leave the prepared batch unpublished and drop it.
            if let Ok(staged) = result {
                // A retry must wait for the old revision directories to
                // disappear or it may acquire different suffixes.
                let (tx, rx) = mpsc::channel();
                job.rx = rx;
                let _ = std::thread::Builder::new()
                    .name("lv-import-rollback".into())
                    .spawn(move || {
                        drop(staged);
                        let _ = tx.send(Err(anyhow::anyhow!("Cancelled")));
                    });
                return None;
            }
            panel.job = None;
            panel.error = Some("Cancelled / no assets added".into());
            return Some(Ok(false));
        }
        panel.job = None;
        match result.and_then(|job| scene.commit_import_batch(job)) {
            Ok(mut group) => {
                let count = group.assets.len();
                group.assets.sort();
                library.imported = group.assets;
                library.review = None;
                library.marks.clear();
                library.navigate(Scope::Imported, false);
                library.populate(None);
                state.gallery.invalidate();
                self.remember_edit(group.undo);
                self.status(Some(format!(
                    "Imported {count} / one undo group   [ back to search"
                )));
                Some(Ok(true))
            }
            Err(e) => {
                log::warn!("batch import failed: {e:#}");
                panel.error = Some(format!("{e:#}"));
                self.status(Some(format!("Nothing imported / {}", e.root_cause())));
                Some(Ok(false))
            }
        }
    }
}
