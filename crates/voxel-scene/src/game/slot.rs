//! Atomic generation storage shared by game hosts. A recovery file
//! carries the owner's full basename and a separate format marker.
mod lock;
use crate::SessionEdits;
use anyhow::{bail, ensure, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
};

/// Low-level adapter for a custom on-disk manifest. Formats have their own
/// pair of eight-byte magic values. Most games should use the typed game
/// checkpoint interface instead. Version 1 is a standalone RON manifest,
/// version 2 adds a length and an optional paged voxel payload.
pub trait SlotData: Serialize + DeserializeOwned {
    const MAGIC: [u8; 8];
    const PREVIOUS: [u8; 8];
    const NAME: &'static str;
    fn version(&self) -> u32 {
        2
    }
    fn terrain(&self) -> &SessionEdits;
    fn terrain_mut(&mut self) -> &mut SessionEdits;
    /// Validate game identity and semantic invariants before rotation
    /// and after decoding. A foreign format must never be overwritten.
    fn validate(&self, version: u32) -> Result<()>;
}

/// A successful read, including whether it used the previous generation.
pub struct Loaded<T> {
    pub value: T,
    pub recovered: bool,
}

const VERSION: u32 = 1;
const HEADER: usize = 20;
const MAX_SLOT: usize = 64 * 1024 * 1024;

fn hash(body: &[u8]) -> [u8; 8] {
    let mut h = crate::key::KeyHasher::new();
    h.bytes(body);
    h.finish().to_le_bytes()
}

fn previous(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().context("game slot needs a filename")?;
    // Keep the normal human-readable suffix while the basename still fits.
    // The full owner is checked inside either spelling.
    if name.as_encoded_bytes().len() + ".previous".len() > 255 {
        let id = u64::from_le_bytes(hash(name.as_encoded_bytes()));
        return Ok(path.with_file_name(format!(".lv-walk-{id:016x}.previous")));
    }
    let mut sibling = OsString::from(name);
    sibling.push(".previous");
    Ok(path.with_file_name(sibling))
}

// A separate marker keeps an independently saved v1 file or an unrelated
// neighbour at the recovery name safe from our rotation. The slot filename
// binds the sidecar while allowing an entire save directory to move.
fn previous_header<T: SlotData>(path: &Path) -> Result<Vec<u8>> {
    let name = path
        .file_name()
        .context("game slot needs a filename")?
        .as_encoded_bytes();
    let mut header = Vec::new();
    header.extend_from_slice(&T::PREVIOUS);
    header.extend_from_slice(&VERSION.to_le_bytes());
    header.extend_from_slice(&u32::try_from(name.len())?.to_le_bytes());
    header.extend_from_slice(name);
    Ok(header)
}

enum State<T> {
    Missing,
    Damaged(&'static str),
    Valid(T, Vec<u8>),
}

fn contents<T: SlotData>(path: &Path, recovery_for: Option<&Path>) -> Result<State<T>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(State::Missing),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_file(),
        "{} is not a regular save file",
        path.display()
    );
    let mut file = File::open(path)?;
    if let Some(owner) = recovery_for {
        let expected = previous_header::<T>(owner)?;
        let mut prefix = [0; 12];
        ensure!(
            file.read_exact(&mut prefix).is_ok() && prefix[..8] == T::PREVIOUS,
            "{} contains another kind of file, not a {} recovery generation",
            path.display(),
            T::NAME
        );
        let version = u32::from_le_bytes(prefix[8..].try_into()?);
        ensure!(
            version == VERSION,
            "unsupported {} recovery version {version}",
            T::NAME
        );
        let mut rest = vec![0; expected.len() - 12];
        ensure!(
            file.read_exact(&mut rest).is_ok() && rest == expected[12..],
            "{} belongs to a different game slot",
            path.display()
        );
    }
    let mut prefix = [0; 12];
    ensure!(
        file.read_exact(&mut prefix).is_ok() && prefix[..8] == T::MAGIC,
        "unrecognized game slot: {} contains another kind of file or a truncated header",
        path.display()
    );
    let version = u32::from_le_bytes(prefix[8..].try_into()?);
    ensure!(
        matches!(version, 1 | 2),
        "unsupported {} save version {version}",
        T::NAME
    );
    let mut checksum = [0; 8];
    if file.read_exact(&mut checksum).is_err() {
        return Ok(State::Damaged("truncated game slot checksum"));
    }
    let mut bytes = prefix.to_vec();
    bytes.extend(checksum);
    let mut body = Vec::new();
    if version == 1 {
        Read::by_ref(&mut file)
            .take((MAX_SLOT - HEADER + 1) as u64)
            .read_to_end(&mut body)?;
        ensure!(body.len() <= MAX_SLOT - HEADER, "game slot exceeds 64 MiB");
    } else {
        let mut len = [0; 4];
        if file.read_exact(&mut len).is_err() {
            return Ok(State::Damaged("truncated game slot manifest"));
        }
        let size = u32::from_le_bytes(len) as usize;
        ensure!(
            size <= MAX_SLOT - HEADER - 4,
            "game slot manifest exceeds 64 MiB"
        );
        bytes.extend(len);
        Read::by_ref(&mut file)
            .take(size as u64)
            .read_to_end(&mut body)?;
        if body.len() != size {
            return Ok(State::Damaged("truncated game slot manifest"));
        }
    }
    if hash(&body) != checksum {
        return Ok(State::Damaged("game slot checksum mismatch"));
    }
    let mut slot: T = ron::de::from_bytes(&body)?;
    slot.validate(version)?;
    if version == 2 {
        let start = file.stream_position()?;
        if slot.terrain_mut().bind(file, start).is_err() {
            return Ok(State::Damaged(
                "invalid session voxel payload directory or length",
            ));
        }
    } else {
        ensure!(slot.terrain().is_empty(), "v1 slots cannot contain terrain");
    }
    bytes.extend(body);
    Ok(State::Valid(slot, bytes))
}

impl<T: SlotData> Loaded<T> {
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_generation(path).with_context(|| format!("loading game slot {}", path.display()))
    }

    fn load_generation(path: &Path) -> Result<Self> {
        // Existing read-only symlinks to valid v1 slots still work. Resolve
        // them before locking so fallback uses the actual slot's sibling.
        let resolved;
        let path = if fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
            resolved = fs::canonicalize(path)?;
            resolved.as_path()
        } else {
            path
        };
        let _guard = lock::directory(path, false)?;
        let reason = match contents::<T>(path, None)? {
            State::Missing => "latest generation is missing",
            State::Damaged(reason) => reason,
            State::Valid(value, _) => {
                return Ok(Self {
                    value,
                    recovered: false,
                })
            }
        };
        Self::read_previous(path, reason)
    }

    pub fn previous(path: &Path, reason: &str) -> Result<Self> {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let _guard = lock::directory(&resolved, false)?;
        Self::read_previous(&resolved, reason)
    }

    fn read_previous(path: &Path, reason: &str) -> Result<Self> {
        let backup = previous(path)?;
        match contents::<T>(&backup, Some(path))
            .with_context(|| format!("{reason}; checking {}", backup.display()))?
        {
            State::Valid(value, _) => {
                eprintln!(
                    "Recovered game slot {} from previous generation {} ({reason})",
                    path.display(),
                    backup.display()
                );
                Ok(Self {
                    value,
                    recovered: true,
                })
            }
            State::Missing => bail!("{reason}; no previous generation at {}", backup.display()),
            State::Damaged(other) => bail!(
                "{reason}; previous generation {}: {other}",
                backup.display()
            ),
        }
    }
}
/// Atomically publish a new generation, preserving the preceding distinct
/// verified one. The save directory must exist.
pub fn write<T: SlotData>(path: &Path, slot: &T) -> Result<()> {
    let version = slot.version();
    ensure!(
        matches!(version, 1 | 2),
        "unsupported {} save version {version}",
        T::NAME
    );
    slot.validate(version)?;
    ensure!(
        version == 2 || slot.terrain().is_empty(),
        "v1 slots cannot contain terrain"
    );
    let body = ron::to_string(slot)?;
    ensure!(body.len() <= MAX_SLOT - HEADER, "game slot exceeds 64 MiB");
    let mut bytes = Vec::with_capacity(HEADER + 4 + body.len());
    bytes.extend_from_slice(&T::MAGIC);
    bytes.extend_from_slice(&version.to_le_bytes());
    bytes.extend_from_slice(&hash(body.as_bytes()));
    if version == 2 {
        ensure!(
            body.len() <= MAX_SLOT - HEADER - 4,
            "game slot manifest exceeds 64 MiB"
        );
        bytes.extend_from_slice(&u32::try_from(body.len())?.to_le_bytes());
    }
    bytes.extend_from_slice(body.as_bytes());
    let _guard = lock::directory(path, true)?;
    let backup = previous(path)?;
    let current = contents::<T>(path, None)?;
    let previous_state = contents::<T>(&backup, Some(path))?;
    match current {
        State::Valid(prior, old) => {
            // Re-saving unchanged bytes should preserve the last distinct state.
            if old == bytes && prior.terrain().write_payload(&mut std::io::sink()).is_ok() {
                return Ok(());
            }
            let mut record = previous_header::<T>(path)?;
            record.extend(old);
            let rotation = crate::write::write_checkpoint_with(&backup, |out| {
                out.write_all(&record)?;
                prior.terrain().write_payload(out)
            });
            if let Err(error) = rotation {
                if !error.is::<crate::SessionVoxelRead>() {
                    return Err(error);
                }
                let State::Valid(previous, _) = &previous_state else {
                    anyhow::bail!(
                        "latest voxel payload failed and no usable previous generation: {error:#}"
                    );
                };
                previous
                    .terrain()
                    .write_payload(&mut std::io::sink())
                    .context("checking recovery generation before repairing the damaged latest")?;
                eprintln!(
                    "Keeping previous generation {} after latest voxel payload failed: {error:#}",
                    backup.display()
                );
            }
        }
        State::Damaged(reason) if !matches!(&previous_state, State::Valid(..)) => {
            bail!(
                "cannot replace {}: {reason} and no usable previous generation",
                path.display()
            );
        }
        State::Missing if matches!(&previous_state, State::Damaged(_)) => {
            bail!(
                "no primary or usable previous generation for {}",
                path.display()
            );
        }
        // Recovered a missing or checksum-damaged primary. Keep the only
        // good generation intact throughout publication of the new one.
        State::Missing | State::Damaged(_) => {}
    }
    crate::write::write_checkpoint_with(path, |out| {
        out.write_all(&bytes)?;
        slot.terrain().write_payload(out)
    })
}
