//! Portable, unpacked distributions of saved project content. Build beside
//! the destination, open the copy using its own paths and publish it only
//! after all selected scenes resolve. The render and tick paths do no work.
use crate::assets::{AssetIndex, FileRole, Scan};
use crate::edit_store::EditStore;
use crate::project::PROJECT_FILE;
use crate::{IdText, Overrides, Project, Registry, Scene};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

pub const MANIFEST: &str = "longvoxel.package.ron";
const FORMAT: u32 = 1;

#[derive(Default, Debug, Clone)]
pub struct PackageOptions {
    /// Empty means all project scenes. Included layers are followed even
    /// when they are scenes themselves.
    pub scenes: BTreeSet<String>,
    /// Startup scene. Defaults to the first selected name in sorted order.
    pub entry: Option<String>,
    /// Include recipes, source files and managed import metadata.
    pub sources: bool,
    /// Project-relative inputs read directly by game code.
    pub include: BTreeSet<PathBuf>,
    /// Optional already-built native game executable. Libraries and system
    /// dependencies remain the responsibility of the game distribution.
    pub player: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Collect,
    Copy,
    Verify,
    Resolve,
    Open,
    Publish,
}

/// Stages operate on whole scenes or files. `completed` counts finished
/// items in this stage, `path` names the next item. Large transfers repeat
/// the same item periodically so the caller can cancel during copying.
#[derive(Clone, Copy, Debug)]
pub struct Progress<'a> {
    pub phase: Phase,
    pub path: &'a Path,
    pub completed: usize,
    pub total: usize,
}
type Report<'a> = dyn FnMut(Progress<'_>) -> Result<()> + 'a;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileDigest {
    pub bytes: u64,
    pub crc32: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub project: String,
    pub scenes: BTreeSet<String>,
    pub entry: String,
    pub sources: bool,
    pub player: Option<PathBuf>,
    pub files: BTreeMap<PathBuf, FileDigest>,
}

#[derive(Default)]
struct Inputs {
    files: BTreeSet<PathBuf>,
    dirs: BTreeSet<PathBuf>,
}

fn relative(path: &Path) -> Result<()> {
    ensure!(
        !path.as_os_str().is_empty()
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "expected a project-relative path, got {}",
        path.display()
    );
    Ok(())
}

fn inside(root: &Path, path: &Path) -> Result<PathBuf> {
    let canonical = path
        .canonicalize()
        .with_context(|| format!("locating {}", path.display()))?;
    let rel = canonical.strip_prefix(root).with_context(|| {
        format!(
            "{} is outside the project at {}",
            path.display(),
            root.display()
        )
    })?;
    relative(rel)?;
    Ok(rel.to_owned())
}

fn add_file(files: &mut BTreeSet<PathBuf>, root: &Path, path: &Path) -> Result<()> {
    let rel = inside(root, path)?;
    ensure!(path.is_file(), "{} is not a regular file", path.display());
    ensure!(
        rel != Path::new(MANIFEST),
        "the project already uses the reserved path {MANIFEST}"
    );
    files.insert(rel);
    Ok(())
}

impl Inputs {
    fn collect(
        project: &Project,
        reg: &Registry,
        scenes: &BTreeSet<String>,
        sources: bool,
        phase: Phase,
        report: &mut Report<'_>,
    ) -> Result<Self> {
        let root = &project.root;
        ensure!(
            project.cache_dir.starts_with(root) && project.scenes_dir.starts_with(root),
            "the cache and scene directory must be relative to the project"
        );
        for dir in [&project.cache_dir, &project.scenes_dir] {
            relative(dir.strip_prefix(root)?)?;
        }
        let known = project.scene_files()?;
        let scan = if sources {
            Scan::Authoring
        } else {
            Scan::Runtime
        };
        let mut stores = BTreeSet::new();
        let mut inputs = Inputs::default();
        add_file(&mut inputs.files, root, &root.join(PROJECT_FILE))?;
        for (completed, name) in scenes.iter().enumerate() {
            let path = known
                .get(name)
                .with_context(|| format!("unknown project scene {name:?}"))?;
            report(Progress {
                phase,
                path: path.strip_prefix(root)?,
                completed,
                total: scenes.len(),
            })?;
            let index = AssetIndex::read_for(path, reg, scan)
                .with_context(|| format!("collecting scene {name:?}"))?;
            for (path, uses) in index.files {
                for item in uses {
                    if !sources && item.role.authoring_only() {
                        continue;
                    }
                    match item.role {
                        FileRole::Edits => {
                            if !path.try_exists()? {
                                continue;
                            }
                            let rel = inside(root, &path)?;
                            ensure!(
                                path.is_dir(),
                                "expected an edit directory at {}",
                                path.display()
                            );
                            inputs.dirs.insert(rel);
                            if !stores.insert(path.clone()) {
                                continue;
                            }
                            let store = EditStore::open(path.clone())?;
                            for file in store.package_files()? {
                                add_file(&mut inputs.files, root, &file)?;
                            }
                        }
                        // Stack::open already identified each place file.
                        // Include the empty directory when there are none.
                        FileRole::Places => {
                            ensure!(path.is_dir(), "missing place directory {}", path.display());
                            inputs.dirs.insert(inside(root, &path)?);
                        }
                        _ => add_file(&mut inputs.files, root, &path).with_context(|| {
                            format!("scene {name:?} needs {:?} {}", item.role, path.display())
                        })?,
                    }
                }
            }
        }
        Ok(inputs)
    }
}

impl Project {
    /// Package the saved content, never unsaved previews or live simulation.
    /// The destination must be new. Returns the manifest stored with the copy.
    pub fn package(
        &self,
        output: &Path,
        reg: &Registry,
        options: &PackageOptions,
    ) -> Result<Manifest> {
        self.package_with(output, reg, options, |_| Ok(()))
    }

    /// Build and verify a package. Returning an error from the callback
    /// aborts the build and removes staging files before publication.
    pub fn package_with(
        &self,
        output: &Path,
        reg: &Registry,
        options: &PackageOptions,
        mut report: impl FnMut(Progress<'_>) -> Result<()>,
    ) -> Result<Manifest> {
        ensure_new(output)?;
        let scenes = if options.scenes.is_empty() {
            self.scene_files()?.into_keys().collect()
        } else {
            options.scenes.clone()
        };
        let first = scenes
            .first()
            .context("this project has no scenes to package")?;
        let entry = options.entry.as_ref().unwrap_or(first).clone();
        ensure!(
            scenes.contains(&entry),
            "entry scene {entry:?} is outside the package"
        );
        let mut inputs = Inputs::collect(
            self,
            reg,
            &scenes,
            options.sources,
            Phase::Collect,
            &mut report,
        )?;
        for file in &options.include {
            relative(file)?;
            add_file(&mut inputs.files, &self.root, &self.root.join(file))?;
        }
        let player = options
            .player
            .as_ref()
            .map(|_| PathBuf::from(if cfg!(windows) { "voxel.exe" } else { "voxel" }));
        if let Some(name) = &player {
            ensure!(
                !inputs.files.contains(name),
                "the player name {} is already in use",
                name.display()
            );
        }
        let stage = Staging::new(output)?;
        for dir in &inputs.dirs {
            fs::create_dir_all(stage.path.join(dir))?;
        }
        let mut manifest = Manifest {
            format: FORMAT,
            project: self.name.clone(),
            scenes,
            entry,
            sources: options.sources,
            player,
            files: BTreeMap::new(),
        };
        let total = inputs.files.len() + usize::from(manifest.player.is_some());
        for (completed, rel) in inputs.files.into_iter().enumerate() {
            let step = Progress {
                phase: Phase::Copy,
                path: &rel,
                completed,
                total,
            };
            let source = self.root.join(&rel);
            let digest = copy(&source, &stage.path.join(&rel), step, &mut report)?;
            manifest.files.insert(rel, digest);
        }
        if let (Some(rel), Some(binary)) = (&manifest.player, &options.player) {
            let dest = stage.path.join(rel);
            let step = Progress {
                phase: Phase::Copy,
                path: rel,
                completed: manifest.files.len(),
                total,
            };
            let digest = copy(binary, &dest, step, &mut report)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))?;
            }
            manifest.files.insert(rel.clone(), digest);
        }
        let text = ron::ser::to_string_pretty(&manifest, ron::ser::PrettyConfig::default())?;
        fs::write(stage.path.join(MANIFEST), text)?;
        let verified = Manifest::verify_with(&stage.path, reg, &mut report)
            .context("opening the packaged copy")?;
        ensure!(
            manifest == verified,
            "the staged manifest changed before publication"
        );
        report(Progress {
            phase: Phase::Publish,
            path: output,
            completed: 0,
            total: 1,
        })?;
        stage.publish(output)?;
        Ok(manifest)
    }
}

fn ensure_new(output: &Path) -> Result<()> {
    ensure!(output.file_name().is_some(), "choose a new directory");
    match fs::symlink_metadata(output) {
        Ok(_) => bail!(
            "{} already exists, choose a new directory",
            output.display()
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) struct Staging {
    pub(crate) path: PathBuf,
    published: bool,
}
impl Staging {
    pub(crate) fn publish(mut self, output: &Path) -> Result<()> {
        ensure_new(output)?;
        fs::rename(&self.path, output)
            .with_context(|| format!("publishing {}", output.display()))?;
        self.published = true;
        Ok(())
    }

    pub(crate) fn new(output: &Path) -> Result<Self> {
        ensure_new(output)?;
        let parent = output.parent().context("destination has no parent")?;
        fs::create_dir_all(parent)?;
        let temp = parent.join(format!(
            ".longvoxel-{}-{}.building",
            std::process::id(),
            IdText::mint()
        ));
        fs::create_dir(&temp)?;
        Ok(Self {
            path: temp,
            published: false,
        })
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn transfer(
    src: &Path,
    mut target: impl Write,
    step: Progress<'_>,
    report: &mut Report<'_>,
) -> Result<FileDigest> {
    report(step)?;
    let mut file = File::open(src).with_context(|| format!("opening {}", src.display()))?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "expected a file at {}", src.display());
    let mut chunk = vec![0; 128 * 1024];
    let mut bytes = 0;
    let mut crc = flate2::Crc::new();
    loop {
        let len = file.read(&mut chunk)?;
        if len == 0 {
            break;
        }
        target.write_all(&chunk[..len])?;
        crc.update(&chunk[..len]);
        let before = bytes;
        bytes += len as u64;
        if before >> 22 != bytes >> 22 {
            report(step)?;
        }
    }
    ensure!(
        meta.len() == bytes,
        "{} changed size while being read",
        src.display()
    );
    Ok(FileDigest {
        bytes,
        crc32: crc.sum(),
    })
}

fn copy(
    src: &Path,
    dest: &Path,
    step: Progress<'_>,
    report: &mut Report<'_>,
) -> Result<FileDigest> {
    fs::create_dir_all(dest.parent().context("no parent for package input")?)?;
    let target = File::create_new(dest).with_context(|| format!("creating {}", dest.display()))?;
    transfer(src, target, step, report).with_context(|| format!("copying {}", src.display()))
}

impl Manifest {
    pub fn total_bytes(&self) -> u64 {
        self.files.values().map(|f| f.bytes).sum()
    }

    /// Read just the startup metadata. Use `verify` to check the files.
    pub fn read(directory: &Path) -> Result<Self> {
        let file = directory.join(MANIFEST);
        let manifest: Self =
            ron::de::from_bytes(&fs::read(&file).with_context(|| file.display().to_string())?)?;
        ensure!(
            manifest.format == FORMAT,
            "unknown package format {}",
            manifest.format
        );
        ensure!(
            manifest.scenes.contains(&manifest.entry),
            "package has no such entry scene"
        );
        for name in &manifest.scenes {
            ensure!(
                Path::new(name)
                    .file_name()
                    .is_some_and(|n| n == name.as_str()),
                "invalid package scene name {name:?}"
            );
        }
        ensure!(
            manifest.files.contains_key(Path::new(PROJECT_FILE)),
            "no project in the manifest"
        );
        if let Some(path) = &manifest.player {
            ensure!(
                manifest.files.contains_key(path),
                "player is missing from the manifest"
            );
        }
        Ok(manifest)
    }

    /// Check every packaged file and reopen all entry scenes from the
    /// supplied directory. CRC32 detects accidental damage during copying.
    pub fn verify(directory: &Path, reg: &Registry) -> Result<Self> {
        Self::verify_with(directory, reg, |_| Ok(()))
    }

    /// Check a package with the same progress and cancellation contract as
    /// [`Project::package_with`]. Verification never publishes a directory.
    pub fn verify_with(
        directory: &Path,
        reg: &Registry,
        mut report: impl FnMut(Progress<'_>) -> Result<()>,
    ) -> Result<Self> {
        let root = directory.canonicalize()?;
        let manifest = Self::read(&root)?;
        for (completed, (path, expected)) in manifest.files.iter().enumerate() {
            relative(path)?;
            let local = root.join(path);
            ensure!(
                inside(&root, &local)? == *path,
                "{} resolves to a different input",
                path.display()
            );
            let step = Progress {
                phase: Phase::Verify,
                path,
                completed,
                total: manifest.files.len(),
            };
            let actual = transfer(&local, io::sink(), step, &mut report)?;
            ensure!(
                &actual == expected,
                "package checksum mismatch for {}",
                path.display()
            );
        }
        let project = Project::find(&root)?;
        ensure!(
            project.root == root && project.name == manifest.project,
            "package project identity changed"
        );
        let resolved = Inputs::collect(
            &project,
            reg,
            &manifest.scenes,
            manifest.sources,
            Phase::Resolve,
            &mut report,
        )?;
        for input in resolved.files {
            ensure!(
                manifest.files.contains_key(&input),
                "missing runtime dependency {}",
                input.display()
            );
        }
        for (completed, name) in manifest.scenes.iter().enumerate() {
            let path = project.scene(name);
            report(Progress {
                phase: Phase::Open,
                path: path.strip_prefix(&root)?,
                completed,
                total: manifest.scenes.len(),
            })?;
            Scene::read(&path, reg, &Overrides::default())
                .with_context(|| format!("opening scene {name:?}"))?;
        }
        Ok(manifest)
    }
}
