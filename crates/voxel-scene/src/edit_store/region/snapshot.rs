//! Pin region revisions without keeping an open descriptor for each region.
//! A private hard link survives replacement/deletion of the original name.
//! Where the source cannot be linked, copy and verify it one buffer at a time.
use crate::place::{hash_more, hash_of};
use anyhow::{ensure, Context, Result};
use std::fs::{DirBuilder, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub(in crate::edit_store) struct SnapshotDir(PathBuf);

impl SnapshotDir {
    pub(in crate::edit_store) fn new() -> Result<Arc<Self>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = std::env::temp_dir();
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        loop {
            let path = parent.join(format!(
                "longvoxel-edit-snapshot-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match builder.create(&path) {
                Ok(()) => return Ok(Arc::new(Self(path))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(e)
                        .with_context(|| format!("creating edit snapshot in {}", parent.display()))
                }
            }
        }
    }

    /// One process-private spill file. Closed pages reopen by name inside
    /// the owned directory and consume no idle descriptor.
    pub(super) fn spill() -> Result<(SnapshotFile, File)> {
        let dir = Self::new()?;
        let private = dir.0.join("session.blocks");
        let out = File::create_new(&private)?;
        Ok((SnapshotFile { private, copied: false, _dir: dir }, out))
    }

    pub(super) fn pin(self: &Arc<Self>, source: &Path, revision: u64) -> Result<SnapshotFile> {
        let private = self
            .0
            .join(source.file_name().context("edit region without filename")?);
        let linked = match std::fs::hard_link(source, &private) {
            Ok(()) if std::fs::symlink_metadata(&private)?.is_file() => true,
            Ok(()) => {
                // A link to a symlink would still follow a replaceable path.
                std::fs::remove_file(&private)?;
                false
            }
            Err(_) => false,
        };
        if !linked {
            let mut input = File::open(source)?;
            let mut output = File::create_new(&private)
                .with_context(|| format!("creating private edit revision {}", private.display()))?;
            let mut digest = hash_of(&[]);
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let n = input.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                digest = hash_more(digest, &buffer[..n]);
                output.write_all(&buffer[..n])?;
            }
            ensure!(
                digest == revision,
                "damaged edit region while copying its private snapshot"
            );
        }
        Ok(SnapshotFile {
            private,
            copied: !linked,
            _dir: self.clone(),
        })
    }
}

impl Drop for SnapshotDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            log::debug!("removing edit snapshot {}: {e}", self.0.display());
        }
    }
}

pub(super) struct SnapshotFile {
    private: PathBuf,
    pub copied: bool,
    _dir: Arc<SnapshotDir>,
}

impl SnapshotFile {
    pub fn open(&self) -> Result<File> {
        File::open(&self.private)
            .with_context(|| format!("opening private edit revision {}", self.private.display()))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    #[test]
    fn pinned_files_keep_their_identity_and_release_their_private_directory() -> Result<()> {
        let source = SnapshotDir::new()?;
        let target = source.0.join("target.lvr");
        let alias = source.0.join("alias.lvr");
        let bytes = b"the initially captured source";
        std::fs::write(&target, bytes)?;
        symlink(&target, &alias)?;
        let snapshot = SnapshotDir::new()?;
        let dir = snapshot.0.clone();
        assert_eq!(dir.metadata()?.permissions().mode() & 0o077, 0);
        let linked = snapshot.pin(&target, hash_of(bytes))?;
        assert_eq!(linked.open()?.metadata()?.ino(), target.metadata()?.ino());
        let from_alias = snapshot.pin(&alias, hash_of(bytes))?;
        std::fs::remove_file(&target)?;
        std::fs::write(target, b"new target under its previous name")?;
        drop(snapshot);
        for pinned in [&linked, &from_alias] {
            let mut original = Vec::new();
            pinned.open()?.read_to_end(&mut original)?;
            assert_eq!(original, bytes);
        }
        drop(from_alias);
        assert!(dir.is_dir());
        drop(linked);
        assert!(!dir.exists());
        Ok(())
    }
}
