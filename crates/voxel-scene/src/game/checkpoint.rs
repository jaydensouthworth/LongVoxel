//! Versioned game state, pending commands and Play-layer changes.
//!
//! The game decides which domain objects to persist. A snapshot is an
//! owned value, so the host may write it on a worker. Simulation plugins
//! capture their data in that value and restore it through
//! [Checkpoint::resume_with] before their first tick.
use super::{slot, slot::SlotData, GameClock, GameLoop, State, TimePolicy};
use crate::{RawValue, Scene, SessionEdits, Simulation};
use anyhow::{bail, ensure, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::Path;

/// A game's persistent state. Give each game its own stable ID and advance
/// VERSION when changing the persisted representation.
pub trait GameState: Serialize + DeserializeOwned {
    type Command: Serialize + DeserializeOwned + Clone;
    const ID: &'static str;
    const VERSION: u32;

    /// Convert an older representation. The incoming version is always
    /// positive and less than VERSION. Newer saves are protected.
    fn migrate(version: u32, _state: &RawValue) -> Result<Self> {
        bail!("unsupported {} state version {version}", Self::ID)
    }

    /// Check domain constraints before writing or accepting a save.
    fn validate(&self, _clock: &GameClock<Self::Command>) -> Result<()> {
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(bound(serialize = ""))]
pub struct Checkpoint<S: GameState> {
    game: String,
    schema: u32,
    scene: String,
    basis: u64,
    clock: GameClock<S::Command>,
    state: S,
    terrain: SessionEdits,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest<C> {
    game: String,
    schema: u32,
    scene: String,
    basis: u64,
    clock: GameClock<C>,
    state: Box<RawValue>,
    terrain: SessionEdits,
}

impl<'de, S: GameState> Deserialize<'de> for Checkpoint<S> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let m = Manifest::<S::Command>::deserialize(deserializer)?;
        if m.game != S::ID {
            return Err(D::Error::custom(format!(
                "save belongs to game {:?}",
                m.game
            )));
        }
        if m.schema == 0 || m.schema > S::VERSION {
            return Err(D::Error::custom(format!(
                "unsupported {} state version {}",
                m.game, m.schema
            )));
        }
        let state = if m.schema == S::VERSION {
            ron::from_str(m.state.get_ron()).map_err(D::Error::custom)?
        } else {
            S::migrate(m.schema, &m.state).map_err(D::Error::custom)?
        };
        Ok(Self {
            game: m.game,
            schema: S::VERSION,
            scene: m.scene,
            basis: m.basis,
            clock: m.clock,
            state,
            terrain: m.terrain,
        })
    }
}

impl<S: GameState> slot::SlotData for Checkpoint<S> {
    const MAGIC: [u8; 8] = *b"LVGAMES\0";
    const PREVIOUS: [u8; 8] = *b"LVGPREV\0";
    const NAME: &'static str = "game";

    fn terrain(&self) -> &SessionEdits {
        &self.terrain
    }
    fn terrain_mut(&mut self) -> &mut SessionEdits {
        &mut self.terrain
    }
    fn validate(&self, version: u32) -> Result<()> {
        ensure!(version == 2, "invalid game slot layout");
        ensure!(
            !S::ID.trim().is_empty() && self.game == S::ID,
            "invalid game ID"
        );
        ensure!(
            S::VERSION > 0 && self.schema == S::VERSION,
            "invalid game schema"
        );
        self.clock.validate()?;
        self.state.validate(&self.clock)
    }
}

impl<S: GameState> Checkpoint<S> {
    pub fn scene(&self) -> &str {
        &self.scene
    }
    pub fn state(&self) -> &S {
        &self.state
    }
    pub fn clock(&self) -> &GameClock<S::Command> {
        &self.clock
    }
    pub fn load(path: &Path) -> Result<slot::Loaded<Self>> {
        slot::Loaded::load(path)
    }
    pub fn write(&self, path: &Path) -> Result<()> {
        slot::write(path, self)
    }

    /// Resume a game with no simulation plugins.
    pub fn resume(
        self,
        scene: &mut Scene,
        policy: TimePolicy,
    ) -> Result<(GameLoop<'_, S::Command>, S)> {
        ensure!(
            !scene.simulates(),
            "restore simulation data with resume_with"
        );
        self.resume_with(scene, policy, |_, _, _| Ok(()))
    }

    /// Restore terrain before any simulation plugin consumes the world.
    /// The callback runs for simulated scenes only. It must restore the
    /// simulation to the saved tick, checked by GameLoop::restore_clock.
    pub fn resume_with(
        mut self,
        scene: &mut Scene,
        policy: TimePolicy,
        restore: impl FnOnce(&Scene, &mut Simulation, &mut S) -> Result<()>,
    ) -> Result<(GameLoop<'_, S::Command>, S)> {
        self.validate(2)?;
        ensure!(
            scene.name() == self.scene,
            "save belongs to scene {:?}",
            self.scene
        );
        let basis = scene.check_game_save_basis(Some(self.basis))?;
        let simulated = scene.simulates();
        let mut game = GameLoop::start_with(scene, policy, |scene, sim| {
            if !self.terrain.is_empty() {
                scene.restore_session_edits(&self.terrain)?;
            }
            restore(scene, sim, &mut self.state)
        })?;
        if !simulated && !self.terrain.is_empty() {
            game.scene.restore_session_edits(&self.terrain)?;
        }
        game.restore_clock(self.clock)?;
        game.save = Some(Box::new((basis, self.terrain)));
        Ok((game, self.state))
    }
}

impl<'a, C> GameLoop<'a, C> {
    /// Capture the compatibility key once, before Play. Ordinary unsaved
    /// games never read model files for this purpose.
    pub fn start_saveable(scene: &'a mut Scene, policy: TimePolicy) -> Result<Self> {
        Self::start_saveable_with(scene, policy, |_, _| Ok(()))
    }

    pub fn start_saveable_with(
        scene: &'a mut Scene,
        policy: TimePolicy,
        prepare: impl FnOnce(&Scene, &mut Simulation) -> Result<()>,
    ) -> Result<Self> {
        let basis = scene.game_save_basis()?;
        let mut game = Self::start_with(scene, policy, prepare)?;
        game.save = Some(Box::new((basis, SessionEdits::default())));
        Ok(game)
    }

    /// Synchronously back changed Play terrain with private temporary
    /// pages. The host chooses when to spend this I/O, for example while
    /// travelling. Existing snapshots continue to own their original pages.
    pub fn spill_terrain(&mut self) -> Result<()> {
        ensure!(self.state != State::Failed, "cannot spill a failed game");
        let (_, base) = self
            .save
            .as_deref_mut()
            .ok_or_else(|| anyhow::anyhow!("start a saveable game to spill terrain"))?;
        self.scene.edit_storage_status()?;
        *base = self.scene.spill_session_edits(base)?;
        Ok(())
    }

    /// Capture between frames. State is supplied by the game and can
    /// include its own simulation checkpoint. No disk publication occurs.
    pub fn checkpoint<S: GameState<Command = C>>(&self, state: S) -> Result<Checkpoint<S>>
    where
        C: Clone,
    {
        let (basis, base) = self
            .save
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("start a saveable game to capture a checkpoint"))?;
        let clock = self.clock()?;
        self.scene.edit_storage_status()?;
        let snapshot = Checkpoint {
            game: S::ID.into(),
            schema: S::VERSION,
            scene: self.scene.name().into(),
            basis: *basis,
            clock,
            state,
            terrain: self
                .scene
                .capture_session_edits((!base.is_empty()).then_some(base))?,
        };
        snapshot.validate(2)?;
        Ok(snapshot)
    }
}
