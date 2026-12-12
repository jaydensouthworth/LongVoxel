//! Source checks for authoring tools. Take a cheap catalog when definitions
//! change, then keep one scanner on a worker. Runtime scene loads have no
//! dependency on these files or their original authoring paths.
use super::{dependencies::fingerprint, ImportSource, MediaKind};
use crate::{assets::AssetScan, kinds::ModelRef, Scene, Stack, Stage};
use anyhow::Result;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImportFile {
    pub name: String,
    /// None for a voxel model.
    pub media: Option<MediaKind>,
    /// The current LVM, GLB or WAVE revision.
    pub path: PathBuf,
    /// False when a refresh would add a new layer override or fail.
    pub authored_here: bool,
}

impl ImportFile {
    pub fn kind(&self) -> &'static str {
        self.media.map_or("model", MediaKind::definition)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportCatalog(Vec<ImportFile>);

impl Scene {
    /// The composed files, including definitions without any instantiated
    /// users. Generated model sets are omitted. No file reads on this thread.
    pub fn import_catalog(&self) -> Result<ImportCatalog> {
        ImportCatalog::collect(self.stack(), self.stage())
    }
}

impl AssetScan {
    /// Resolve source paths on a worker from the same unsaved layer snapshot
    /// as the project index. Only resident layers participate in hot reload.
    pub fn import_catalog(self) -> Result<ImportCatalog> {
        let stage = self.stack.compose(&self.registry)?;
        ImportCatalog::collect(&self.stack, &stage)
    }
}

impl ImportCatalog {
    fn collect(stack: &Stack, stage: &Stage) -> Result<Self> {
        let mut entries = Vec::new();
        let target = &stack.layers()[stack.target()].path;
        let writable = stack.writable(stack.target()).is_ok() && !stack.playing();
        for media in [None, Some(MediaKind::Mesh), Some(MediaKind::Sound)] {
            let kind = media.map_or("model", MediaKind::definition);
            let field = if media.is_none() { "from" } else { "file" };
            let Some(table) = stage.defs.get(kind) else {
                continue;
            };
            for (name, _) in table.iter() {
                let path = match media {
                    Some(MediaKind::Mesh) => crate::mesh::source_path(stage, name)?,
                    Some(MediaKind::Sound) => crate::audio::source_path(stage, name)?,
                    None => match stage.model_ref(name)? {
                        ModelRef::File(p) => p,
                        ModelRef::Made { .. } => continue,
                    },
                };
                entries.push(ImportFile {
                    name: name.into(),
                    media,
                    path,
                    authored_here: writable
                        && stage.def_field_written_in(kind, name, field) == Some(target),
                });
            }
        }
        Ok(ImportCatalog(entries))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportCheck {
    pub file: ImportFile,
    pub link: Option<ImportSource>,
    /// Parallel to link.inputs. None indicates a missing, unreadable or
    /// still-changing input. A direct file has no input hashes.
    pub observed: Vec<Option<u64>>,
    /// A malformed sidecar is local to its file, so other assets still work.
    pub error: Option<String>,
}

impl ImportCheck {
    pub fn tracked(&self) -> bool {
        self.link.as_ref().is_some_and(|l| !l.inputs.is_empty())
    }

    pub fn changed(&self) -> bool {
        self.error.is_some() || self.differences().next().is_some()
    }

    /// The differing paths, with true for a readable file.
    pub fn differences(&self) -> impl Iterator<Item = (&Path, bool)> + '_ {
        self.link
            .iter()
            .flat_map(|l| &l.inputs)
            .zip(&self.observed)
            .filter(|(old, new)| Some(old.hash) != **new)
            .map(|(old, new)| (old.path.as_path(), new.is_some()))
    }

    pub fn missing(&self) -> bool {
        self.observed.iter().any(Option::is_none)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}
fn stamp(path: &Path) -> Option<Stamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some(Stamp {
        len: m.len(),
        modified: m.modified().ok()?,
        #[cfg(unix)]
        identity: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
    })
}

/// The cache is bounded by the current input set. Shared inputs are
/// fingerprinted once per content change, even across several recipes.
#[derive(Default)]
pub struct ImportScanner {
    inputs: HashMap<PathBuf, Option<(Stamp, u64)>>,
}

impl ImportScanner {
    /// Force for an explicit refresh, e.g. on filesystems with coarse
    /// timestamps. Sidecars are always reread to discover new links.
    pub fn check(&mut self, catalog: &ImportCatalog, force: bool) -> Vec<ImportCheck> {
        let mut old = std::mem::take(&mut self.inputs);
        if force {
            old.clear();
        }
        catalog
            .0
            .iter()
            .map(|entry| {
                let (link, error) = match ImportSource::read(&entry.path) {
                    Ok(l) => (l, None),
                    Err(e) => (None, Some(format!("{e:#}"))),
                };
                let observed = link
                    .iter()
                    .flat_map(|l| &l.inputs)
                    .map(|i| {
                        if !self.inputs.contains_key(&i.path) {
                            let value = stamp(&i.path).and_then(|s| {
                                if let Some(Some((was, hash))) = old.remove(&i.path) {
                                    if was == s {
                                        return Some((was, hash));
                                    }
                                }
                                let hash = fingerprint(&i.path).ok()?;
                                // A save raced the read. Retry on the next check.
                                (stamp(&i.path)? == s).then_some((s, hash))
                            });
                            self.inputs.insert(i.path.clone(), value);
                        }
                        self.inputs[&i.path].as_ref().map(|v| v.1)
                    })
                    .collect();
                ImportCheck {
                    file: entry.clone(),
                    link,
                    observed,
                    error,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::ImportInput;
    use std::io::Write;

    #[test]
    fn rewrites_shared_sources_missing_inputs_and_broken_links_are_isolated() -> Result<()> {
        let root = std::env::temp_dir().join(format!("lv-source-check-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        let obj = root.join("part.obj");
        let colors = root.join("library.mtl");
        fs::write(&obj, b"obj")?;
        fs::write(&colors, b"red")?;
        let mut source = ImportSource::from_bytes(obj.clone(), b"obj");
        source.inputs.push(ImportInput {
            path: colors.clone(),
            hash: fingerprint(&colors)?,
        });
        let reports = ["primary", "alias", "damaged", "direct", "legacy"].map(|name| ImportFile {
            name: name.into(),
            path: root.join(format!("{name}.lvm")),
            media: None,
            authored_here: true,
        });
        for name in ["primary", "alias"] {
            fs::write(
                root.join(format!("{name}.source.ron")),
                ron::to_string(&source)?,
            )?;
        }
        fs::write(root.join("damaged.source.ron"), "(")?;
        fs::write(root.join("legacy.import.ron"), "")?;
        let catalog = ImportCatalog(Vec::from(reports));
        let mut scanner = ImportScanner::default();
        let first = scanner.check(&catalog, false);
        assert_eq!(scanner.inputs.len(), 2);
        assert!(first[0].tracked() && !first[0].changed());
        assert!(first[2].changed() && first[2].error.is_some());
        assert!(!first[3].tracked() && first[3].link.is_none());
        assert!(!first[4].tracked() && first[4].link.is_some());
        let modified = fs::metadata(&colors)?.modified()?;
        let replacement = root.join("swap");
        let mut f = fs::File::create(&replacement)?;
        f.write_all(b"tan")?;
        f.set_modified(modified)?;
        drop(f);
        fs::rename(replacement, &colors)?;
        let second = scanner.check(&catalog, !cfg!(unix));
        for check in &second[..2] {
            assert!(check.changed() && !check.missing());
            assert_eq!(
                check.differences().collect::<Vec<_>>(),
                vec![(colors.as_path(), true)]
            );
        }
        fs::remove_file(&colors)?;
        let third = scanner.check(&catalog, false);
        assert!(third[1].missing());
        fs::write(&colors, "red")?;
        assert_eq!(scanner.check(&catalog, true), first);
        scanner.check(&ImportCatalog::default(), false);
        assert!(scanner.inputs.is_empty());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
