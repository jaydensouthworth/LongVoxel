//! Collections use compact row numbers while an index is alive. Stable
//! identities only cross the disk boundary, on a worker in both directions.
use super::{save_cache, Id, Index};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;

#[derive(Clone)]
pub(super) enum Saved {
    Items {
        resolved: Arc<Vec<usize>>,
        missing: Arc<Vec<Id>>,
    },
    Search {
        folder: Option<String>,
        query: String,
        order: super::Order,
    },
}

pub(super) type Collections = BTreeMap<String, Saved>;

#[derive(Serialize, Deserialize)]
enum Record {
    Items {
        ids: Vec<Id>,
    },
    Search {
        folder: Option<String>,
        query: String,
        #[serde(default)]
        order: super::Order,
    },
}

impl Saved {
    pub fn rows(&self) -> &[usize] {
        match self {
            Self::Items { resolved, .. } => resolved,
            Self::Search { .. } => &[],
        }
    }
}

impl Record {
    fn resolve(self, index: &Index) -> Saved {
        match self {
            Self::Search {
                folder,
                query,
                order,
            } => Saved::Search {
                folder,
                query,
                order,
            },
            Self::Items { ids } => {
                let mut resolved = Vec::with_capacity(ids.len());
                let mut missing = Vec::new();
                for id in ids {
                    if let Some(i) = index.find(&id) {
                        resolved.push(i)
                    } else {
                        missing.push(id)
                    }
                }
                resolved.sort_unstable();
                resolved.dedup();
                missing.sort_unstable();
                missing.dedup();
                Saved::Items {
                    resolved: Arc::new(resolved),
                    missing: Arc::new(missing),
                }
            }
        }
    }
}

pub(super) struct Write {
    previous: Arc<Collections>,
    snapshot: Arc<Collections>,
    task: JoinHandle<Result<()>>,
}

impl Index {
    pub(super) fn set_path(&self) -> Result<PathBuf> {
        Ok(self
            .preferences
            .as_ref()
            .context("Open a project to save collections")?
            .with_file_name("project-collections.ron"))
    }
    pub(super) fn load_sets(&mut self) -> Result<()> {
        if self.preferences.is_none() {
            return Ok(());
        }
        let raw = match std::fs::read_to_string(self.set_path()?) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let records: BTreeMap<String, Record> = ron::from_str(&raw)?;
        self.saved = Arc::new(
            records
                .into_iter()
                .map(|(k, r)| (k, r.resolve(self)))
                .collect(),
        );
        Ok(())
    }

    /// Keep at most one active write and the most recent queued revision.
    /// The UI can immediately open a new set or keep editing another.
    pub(super) fn replace_set(
        &mut self,
        old: Option<&str>,
        new: Option<(String, Saved)>,
    ) -> Result<()> {
        if let Some(err) = &self.saved_error {
            bail!("{err}")
        }
        self.set_path()?;
        if let Some((name, _)) = &new {
            ensure!(
                !name.is_empty() && name.chars().count() <= 96 && !name.contains(char::is_control),
                "Use a name of 1 to 96 characters"
            );
            let lower = name.to_lowercase();
            ensure!(
                !self
                    .saved
                    .keys()
                    .any(|n| Some(n.as_str()) != old && n.to_lowercase() == lower),
                "That name is already used"
            );
        }
        let previous = self.saved.clone();
        let map = Arc::make_mut(&mut self.saved);
        if let Some(key) = old {
            map.remove(key);
        }
        if let Some((key, data)) = new {
            map.insert(key, data);
        }
        if self.saving.is_none() {
            self.write_sets(previous)?;
        }
        self.write_error = None;
        Ok(())
    }

    fn write_sets(&mut self, previous: Arc<Collections>) -> Result<()> {
        let path = self.set_path()?;
        let rows = self.rows.clone();
        let values = self.saved.clone();
        let task = std::thread::Builder::new()
            .name("lv-save-collections".into())
            .spawn(move || {
                let records: BTreeMap<_, _> = values
                    .iter()
                    .map(|(key, entry)| {
                        let record = match entry {
                            Saved::Items { resolved, missing } => Record::Items {
                                ids: resolved
                                    .iter()
                                    .map(|&i| rows[i].id())
                                    .chain(missing.iter().cloned())
                                    .collect(),
                            },
                            Saved::Search {
                                folder,
                                query,
                                order,
                            } => Record::Search {
                                order: *order,
                                folder: folder.clone(),
                                query: query.clone(),
                            },
                        };
                        (key, record)
                    })
                    .collect();
                save_cache(&path, &records)
            });
        match task {
            Ok(task) => {
                self.saving = Some(Write {
                    previous,
                    snapshot: self.saved.clone(),
                    task,
                });
                Ok(())
            }
            Err(e) => {
                self.saved = previous;
                Err(e.into())
            }
        }
    }

    pub(super) fn save_ready(&self) -> bool {
        self.saving.as_ref().is_some_and(|w| w.task.is_finished())
    }

    /// Join finished jobs from the frame loop. On document close also wait
    /// for the most recent snapshot to reach disk before its index goes away.
    pub(super) fn finish_save(&mut self) -> Result<()> {
        let Some(Write {
            previous,
            snapshot,
            task,
        }) = self.saving.take()
        else {
            return Ok(());
        };
        let result = task
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Collection writer stopped")));
        if !Arc::ptr_eq(&self.saved, &snapshot) {
            return self.write_sets(if result.is_ok() { snapshot } else { previous });
        }
        if let Err(error) = result {
            self.saved = previous;
            return Err(error);
        }
        Ok(())
    }
}
