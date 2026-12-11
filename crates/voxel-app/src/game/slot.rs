//! A walking checkpoint remains a standalone v1 file. Its recovery sibling
//! stores the preceding verified v1 bytes and identifies their owning slot.
mod lock;
use super::{walking_action, Slot};
use anyhow::{bail, ensure, Context, Result};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"LVWALKS\0";
const PREVIOUS_MAGIC: &[u8; 8] = b"LVWPREV\0";
const VERSION: u32 = 1;
const HEADER: usize = 20;
const MAX_SLOT: usize = 64 * 1024 * 1024;

fn hash(body: &[u8]) -> [u8; 8] {
    let mut h = voxel_scene::key::KeyHasher::new();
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
fn previous_header(path: &Path) -> Result<Vec<u8>> {
    let name = path
        .file_name()
        .context("game slot needs a filename")?
        .as_encoded_bytes();
    let mut header = Vec::new();
    header.extend_from_slice(PREVIOUS_MAGIC);
    header.extend_from_slice(&VERSION.to_le_bytes());
    header.extend_from_slice(&u32::try_from(name.len())?.to_le_bytes());
    header.extend_from_slice(name);
    Ok(header)
}

enum State {
    Missing,
    Damaged(&'static str),
    Valid(Slot, Vec<u8>),
}

fn contents(path: &Path, recovery_for: Option<&Path>) -> Result<State> {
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
        let expected = previous_header(owner)?;
        let mut prefix = [0; 12];
        ensure!(
            file.read_exact(&mut prefix).is_ok() && &prefix[..8] == PREVIOUS_MAGIC,
            "{} contains another kind of file, not a walking recovery generation",
            path.display()
        );
        let version = u32::from_le_bytes(prefix[8..].try_into()?);
        ensure!(
            version == VERSION,
            "unsupported walking recovery version {version}"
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
        file.read_exact(&mut prefix).is_ok() && &prefix[..8] == MAGIC,
        "unrecognized game slot: {} contains another kind of file or a truncated header",
        path.display()
    );
    let version = u32::from_le_bytes(prefix[8..].try_into()?);
    ensure!(
        matches!(version, 1 | 2),
        "unsupported walking save version {version}"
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
    let mut slot: Slot = ron::de::from_bytes(&body)?;
    ensure!(
        version == 2 || (slot.terrain.is_empty() && slot.events.is_empty()),
        "invalid v1 game slot extensions"
    );
    if version == 2 {
        let start = file.stream_position()?;
        if slot.terrain.bind(file, start).is_err() {
            return Ok(State::Damaged(
                "invalid session voxel payload directory or length",
            ));
        }
    }
    bytes.extend(body);
    let player = &slot.player;
    ensure!(
        player.centre_m.is_finite()
            && player.half_m.is_finite()
            && player.half_m.min_element() > 0.
            && player.max_step_m.is_finite()
            && player.max_step_m >= 0.
            && player.vertical_speed.is_finite()
            && slot.peak.is_finite(),
        "invalid saved character state"
    );
    ensure!(
        slot.held.iter().copied().all(walking_action)
            && slot
                .clock
                .pending()
                .all(|(tick, input)| tick == input.tick && walking_action(input.action)),
        "invalid saved walking input"
    );
    Ok(State::Valid(slot, bytes))
}

impl Slot {
    pub(crate) fn load(path: &Path) -> Result<Self> {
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
        let reason = match contents(path, None)? {
            State::Missing => "latest generation is missing",
            State::Damaged(reason) => reason,
            State::Valid(slot, _) => return Ok(slot),
        };
        Self::read_previous(path, reason)
    }

    pub(crate) fn previous(path: &Path, reason: &str) -> Result<Self> {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let _guard = lock::directory(&resolved, false)?;
        Self::read_previous(&resolved, reason)
    }

    fn read_previous(path: &Path, reason: &str) -> Result<Self> {
        let backup = previous(path)?;
        match contents(&backup, Some(path))
            .with_context(|| format!("{reason}; checking {}", backup.display()))?
        {
            State::Valid(mut slot, _) => {
                slot.recovered = true;
                eprintln!(
                    "Recovered game slot {} from previous generation {} ({reason})",
                    path.display(),
                    backup.display()
                );
                Ok(slot)
            }
            State::Missing => bail!("{reason}; no previous generation at {}", backup.display()),
            State::Damaged(other) => bail!(
                "{reason}; previous generation {}: {other}",
                backup.display()
            ),
        }
    }

    pub(super) fn write(&self, path: &Path) -> Result<()> {
        let body = ron::to_string(self)?;
        ensure!(body.len() <= MAX_SLOT - HEADER, "game slot exceeds 64 MiB");
        let version = if self.terrain.is_empty() && self.events.is_empty() {
            1u32
        } else {
            2
        };
        let mut bytes = Vec::with_capacity(HEADER + 4 + body.len());
        bytes.extend_from_slice(MAGIC);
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
        let current = contents(path, None)?;
        let previous_state = contents(&backup, Some(path))?;
        match current {
            State::Valid(prior, old) => {
                // Re-saving unchanged bytes should preserve the last distinct state.
                if old == bytes && prior.terrain.write_payload(&mut std::io::sink()).is_ok() {
                    return Ok(());
                }
                let mut record = previous_header(path)?;
                record.extend(old);
                let rotation = voxel_scene::write::write_checkpoint_with(&backup, |out| {
                    out.write_all(&record)?;
                    prior.terrain.write_payload(out)
                });
                if let Err(error) = rotation {
                    if !error.is::<voxel_scene::SessionVoxelRead>() {
                        return Err(error);
                    }
                    let State::Valid(previous, _) = &previous_state else {
                        anyhow::bail!("latest voxel payload failed and no usable previous generation: {error:#}");
                    };
                    previous
                        .terrain
                        .write_payload(&mut std::io::sink())
                        .context(
                            "checking recovery generation before repairing the damaged latest",
                        )?;
                    eprintln!("Keeping previous generation {} after latest voxel payload failed: {error:#}", backup.display());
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
        voxel_scene::write::write_checkpoint_with(path, |out| {
            out.write_all(&bytes)?;
            self.terrain.write_payload(out)
        })
    }
}
