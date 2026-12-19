//! Physical gamepad controls share the project's action bindings with keys and mouse buttons.
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum PadControl {
    South,
    East,
    North,
    West,
    LeftShoulder,
    RightShoulder,
    LeftTrigger,
    RightTrigger,
    Select,
    Start,
    Guide,
    LeftThumb,
    RightThumb,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    LeftStickLeft,
    LeftStickRight,
    LeftStickUp,
    LeftStickDown,
    RightStickLeft,
    RightStickRight,
    RightStickUp,
    RightStickDown,
}

impl PadControl {
    pub(crate) const COUNT: usize = PadControl::RightStickDown as usize + 1;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Play,
    Settings,
    Inactive,
}

pub(super) struct Change {
    pub control: PadControl,
    pub value: f32,
    pub capture: bool,
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(super) use linux::Gamepads;

#[cfg(not(target_os = "linux"))]
#[derive(Default)]
pub(super) struct Gamepads;

#[cfg(not(target_os = "linux"))]
impl Gamepads {
    pub fn invalidate(&mut self) {}
    pub fn poll(&mut self, _: Mode, _: &mut Vec<Change>) -> bool {
        false
    }
}
