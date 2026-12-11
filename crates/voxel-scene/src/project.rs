//! The project: the folder that holds `project.ron`.
//!
//! Scenes are found by name under it and its cache is kept in it, so
//! nothing depends on which directory a program happens to be run from.
//! A project is found from a place inside it - a scene's file, the
//! program's own - by going up until a folder has the file.

use anyhow::{anyhow, ensure, Context as _, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The file whose folder is the project's root.
pub const PROJECT_FILE: &str = "project.ron";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectFile {
    format: u32,
    name: String,
    /// The folder built worlds are kept in.
    cache: PathBuf,
    /// The folder its scenes are in, each in a folder of its name.
    scenes: PathBuf,
    #[serde(default)]
    input: crate::input::Bindings,
    #[serde(default)]
    graphics: crate::graphics::Graphics,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub root: PathBuf,
    pub name: String,
    pub cache_dir: PathBuf,
    pub scenes_dir: PathBuf,
    pub input: crate::input::Bindings,
    pub graphics: crate::graphics::Graphics,
}

impl Project {
    /// The project `from` is in: `from` itself, or the nearest folder
    /// above it, that holds [`PROJECT_FILE`].
    pub fn find(from: &Path) -> Result<Project> {
        let from = from.canonicalize().with_context(|| format!("looking for the project {} is in", from.display()))?;
        let root = from
            .ancestors()
            .find(|dir| dir.join(PROJECT_FILE).is_file())
            .ok_or_else(|| anyhow!("no {PROJECT_FILE} in {} or any folder above it", from.display()))?;
        let file = root.join(PROJECT_FILE);
        let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        let read: ProjectFile = ron::from_str(&text).map_err(|e| anyhow!("{}:{e}", file.display()))?;
        ensure!(read.format == crate::file::FORMAT, "{}: format {}", file.display(), read.format);
        read.graphics.validate().with_context(|| file.display().to_string())?;
        Ok(Project { root: root.to_path_buf(), name: read.name, cache_dir: root.join(read.cache), scenes_dir: root.join(read.scenes), input: read.input, graphics: read.graphics })
    }

    /// The file of the scene of this name.
    pub fn scene(&self, name: &str) -> PathBuf {
        self.scenes_dir.join(name).join(format!("{name}.scene.ron"))
    }
}
