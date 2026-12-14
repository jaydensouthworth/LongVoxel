//! Project display defaults and the player's saved viewer preferences.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TraceRate {
    #[default]
    Adaptive,
    Full,
    Half,
    Quarter,
    Eighth,
    Sixteenth,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Presentation {
    #[default]
    Uncapped,
    Mailbox,
    VSync,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Graphics {
    pub trace_rate: TraceRate,
    /// Least frequent fresh samples allowed in adaptive mode. A fixed
    /// trace rate always takes precedence.
    pub min_trace_rate: TraceRate,
    pub target_fps: f32,
    pub presentation: Presentation,
    pub fullscreen: bool,
    /// Native display detail, after temporal resolve and before overlays.
    pub sharpness: f32,
}

impl Default for Graphics {
    fn default() -> Self {
        Self {
            trace_rate: TraceRate::Adaptive,
            min_trace_rate: TraceRate::Sixteenth,
            target_fps: 280.,
            presentation: Presentation::Uncapped,
            fullscreen: false,
            sharpness: 0.,
        }
    }
}

impl Graphics {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.min_trace_rate != TraceRate::Adaptive,
            "graphics min_trace_rate must be a fixed rate"
        );
        ensure!(
            self.target_fps.is_finite() && self.target_fps >= 1.,
            "graphics target_fps must be finite and at least 1"
        );
        ensure!((0.0..=1.0).contains(&self.sharpness), "graphics sharpness must be in 0..1");
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Option<Self>> {
        let read = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let settings: Self = ron::de::from_bytes(&read)
            .with_context(|| format!("reading graphics preferences {}", path.display()))?;
        settings
            .validate()
            .with_context(|| path.display().to_string())?;
        Ok(Some(settings))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let text = ron::ser::to_string_pretty(self, Default::default())?;
        let dir = path
            .parent()
            .context("graphics preferences need a directory")?;
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        crate::write::write_file(path, &(text + "\n"))
    }
}

/// Per-user, per-project. A packaged project can remain read-only.
pub fn preferences_path(project_root: &Path) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config"))
        })?;
    let key = crate::place::hash_of(project_root.as_os_str().as_encoded_bytes());
    Some(
        dir.join("longvoxel")
            .join(format!("{key:016x}"))
            .join("graphics.ron"),
    )
}
