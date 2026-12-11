//! The walking sample keeps its historical v1 and v2 representations.
use super::{walking_action, Slot};
use anyhow::{ensure, Result};
use std::path::Path;
use voxel_scene::{
    game::slot::{self, Loaded, SlotData},
    SessionEdits,
};

impl SlotData for Slot {
    const MAGIC: [u8; 8] = *b"LVWALKS\0";
    const PREVIOUS: [u8; 8] = *b"LVWPREV\0";
    const NAME: &'static str = "walking";

    fn version(&self) -> u32 {
        if self.terrain.is_empty() && self.events.is_empty() {
            1
        } else {
            2
        }
    }

    fn terrain(&self) -> &SessionEdits {
        &self.terrain
    }
    fn terrain_mut(&mut self) -> &mut SessionEdits {
        &mut self.terrain
    }

    fn validate(&self, version: u32) -> Result<()> {
        ensure!(
            version == 2 || self.version() == 1,
            "invalid v1 game slot extensions"
        );
        let player = &self.player;
        ensure!(
            player.centre_m.is_finite()
                && player.half_m.is_finite()
                && player.half_m.min_element() > 0.
                && player.max_step_m.is_finite()
                && player.max_step_m >= 0.
                && player.vertical_speed.is_finite()
                && self.peak.is_finite(),
            "invalid saved character state"
        );
        ensure!(
            self.held.iter().copied().all(walking_action)
                && self
                    .clock
                    .pending()
                    .all(|(tick, input)| tick == input.tick && walking_action(input.action)),
            "invalid saved walking input"
        );

        Ok(())
    }
}

impl Slot {
    fn generation(loaded: Loaded<Self>) -> Self {
        Self {
            recovered: loaded.recovered,
            ..loaded.value
        }
    }

    pub(crate) fn load(path: &Path) -> Result<Self> {
        Loaded::load(path).map(Self::generation)
    }

    pub(crate) fn previous(path: &Path, reason: &str) -> Result<Self> {
        Loaded::previous(path, reason).map(Self::generation)
    }

    pub(super) fn write(&self, path: &Path) -> Result<()> {
        slot::write(path, self)
    }
}
