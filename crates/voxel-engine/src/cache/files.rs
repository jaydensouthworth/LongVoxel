//! File names and atomic publication for built voxel worlds.
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// Keep ordinary scene names readable and encode every byte that could
/// change their path or collide with the escape character.
fn component(name: &str) -> String {
    use std::fmt::Write as _;
    if name.is_empty() {
        return "%".into();
    }
    let mut out = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') {
            out.push(byte as char);
        } else {
            write!(out, "%{byte:02X}").expect("writing into a string");
        }
    }
    out
}

/// The location of one resolved build in its scene's cache.
pub fn slot_path(dir: &Path, scene: &str, kind: &str, key: u64) -> PathBuf {
    let name = component(scene);
    let mut dir = dir.to_owned();
    if name.len() <= 180 {
        dir.push(name);
    } else {
        // Avoid exceeding the filesystem's single-component name limit.
        dir.push("~long");
        for part in name.as_bytes().chunks(180) {
            dir.push(std::str::from_utf8(part).expect("ASCII escape"));
        }
    }
    dir.join(format!("{}_{key:016x}.lvw", component(kind)))
}

/// A separate temporary inode for every writer, even across processes and
/// process-id reuse. Failures clean up the file when the writer is dropped.
pub(super) struct Pending(PathBuf);

impl Pending {
    pub(super) fn new(path: &Path) -> Result<(Self, File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let seq = NEXT.fetch_add(1, Ordering::Relaxed);
            let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), seq));
            match File::options().write(true).create_new(true).open(&tmp) {
                Ok(file) => {
                    let pending = Self(tmp);
                    file.lock()?;
                    return Ok((pending, file));
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }

    pub(super) fn publish(self, file: File, destination: &Path) -> Result<u64> {
        let dir = destination
            .parent()
            .context("world cache has no directory")?;
        // Compression and disk I/O run in parallel. Only the rename and
        // selection of the most recently used files need a directory lock.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".retention.lock"))?;
        lock.lock()?;
        file.set_modified(SystemTime::now())?;
        let size = file.metadata()?.len();
        drop(file);
        std::fs::rename(&self.0, destination)?;
        keep_last(dir, destination);
        Ok(size)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn kind(name: &str) -> Option<&str> {
    let (kind, key) = name.strip_suffix(".lvw")?.rsplit_once('_')?;
    (key.len() == 16 && key.bytes().all(|c| c.is_ascii_hexdigit())).then_some(kind)
}

fn keep_last(dir: &Path, destination: &Path) {
    let Some(want) = destination
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(kind)
    else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut older = Vec::new();
    let prefix = format!("{want}_");
    for e in entries.flatten() {
        // A process can exit while writing. Reclaim its old temporary file
        // only after acquiring the writer lock on that same inode.
        let name = e.file_name();
        if name
            .to_str()
            .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".tmp"))
            && e.metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > 600)
        {
            if let Ok(file) = File::open(e.path()) {
                if file.try_lock().is_ok() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        if e.path() != destination && e.file_name().to_str().and_then(kind) == Some(want) {
            if let Ok(when) = e.metadata().and_then(|m| m.modified()) {
                older.push((when, e.path()));
            }
        }
    }
    older.sort_unstable_by(|a, b| b.cmp(a));
    for (_, old) in older.into_iter().skip(super::KEEP - 1) {
        if std::fs::remove_file(&old).is_ok() {
            log::info!("world cache: dropped {}", old.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{load, save};
    use crate::world::{GpuNode, World};

    #[test]
    fn namespaces_encode_components_without_collisions_or_traversal() {
        let root = Path::new("root");
        let names = [
            "yard", "", ".", "..", "a/b", "a_b", "a%2Fb", "a🌲b", "/tmp/a", "~long",
        ];
        let paths: std::collections::HashSet<_> = names
            .iter()
            .map(|scene| slot_path(root, scene, "../near", 19))
            .collect();
        assert_eq!(paths.len(), names.len());
        for path in paths {
            assert_eq!(path.components().count(), 3);
            assert!(path.starts_with(root));
            assert!(path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))));
        }
        assert_eq!(
            slot_path(root, "yard", "near", 19),
            root.join("yard/near_0000000000000013.lvw")
        );
        for c in slot_path(root, &"界".repeat(256), "far", 9).components() {
            assert!(c.as_os_str().len() <= 255);
        }
    }

    fn world(marker: u32) -> World {
        World {
            material_pairs: false,
            nodes: vec![
                GpuNode {
                    mask: [marker, marker],
                    base: marker,
                    meta: marker
                };
                137
            ],
            materials_packed: vec![marker; 137],
            normals_packed: vec![marker; 137],
            root_size_vox: 4,
            material_count: 4,
            prefabs: None,
        }
    }

    #[test]
    fn concurrent_writers_publish_whole_files_and_keep_two_per_kind_per_scene() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("longvoxel-concurrent-cache-{}", std::process::id()));
        let slot = |scene: &str, kind: &str, key| slot_path(&dir, scene, kind, key);
        let shared = slot("yard", "near", 1);
        save(&world(1), &shared, 1)?;
        std::thread::scope(|scope| {
            for i in 2..12 {
                let shared = &shared;
                scope.spawn(move || save(&world(i), shared, 1).unwrap());
            }
            for _ in 0..25 {
                let w = load(&shared, 1).unwrap();
                let marker = w.nodes[0].meta;
                assert!(w
                    .materials_packed
                    .iter()
                    .chain(&w.normals_packed)
                    .all(|m| *m == marker));
                assert!(w.nodes.iter().all(|n| n.mask == [marker; 2]));
            }
        });
        let other = slot("yard/other", "near", 1);
        let far = slot("yard", "far", 1);
        for path in [&other, &far] {
            save(&world(9), path, 1)?;
        }
        std::thread::scope(|scope| {
            for key in 2..13 {
                let path = slot("yard", "near", key);
                scope.spawn(move || save(&world(key as u32), &path, key).unwrap());
            }
        });
        let present: Vec<_> = (1..13)
            .filter(|key| slot("yard", "near", *key).is_file())
            .collect();
        assert_eq!(present.len(), super::super::KEEP);
        for key in present {
            assert!(load(&slot("yard", "near", key), key).is_ok());
        }
        assert!(load(&other, 1).is_ok() && load(&far, 1).is_ok());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
