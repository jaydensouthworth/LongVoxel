//! Linux joydev supplies calibrated, signed axes and a map from device-specific
//! indices to standard Linux input codes. Reads are nonblocking. The viewer's
//! single player keeps one controller until it disconnects.
use super::{Change, Mode, PadControl};
use glam::Vec2;
use std::fs::{read_dir, File, OpenOptions};
use std::io::{self, Read};
use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

const DEAD_ZONE: f32 = 0.18;
const CONTROL_COUNT: usize = PadControl::RightStickDown as usize + 1;
const ABS_HAT0X: u8 = 16;
const ABS_HAT0Y: u8 = 17;

#[derive(Default)]
pub(in crate::viewer) struct Gamepads {
    device: Option<Device>,
    next_scan: Option<Instant>,
    mode: Option<Mode>,
}

impl Gamepads {
    pub(in crate::viewer) fn invalidate(&mut self) {
        self.mode = None;
    }

    /// Returns true when the action map must release previous pad strengths.
    pub(in crate::viewer) fn poll(&mut self, mode: Mode, changes: &mut Vec<Change>) -> bool {
        changes.clear();
        let switching = self.mode.replace(mode) != Some(mode);
        if self.device.is_none() && mode != Mode::Inactive {
            let now = Instant::now();
            if self.next_scan.is_none_or(|at| now >= at) {
                self.next_scan = Some(now + Duration::from_secs(1));
                self.device = Device::discover(Path::new("/dev/input"));
            }
        }
        if let Some(pad) = &mut self.device {
            // Drain queued events across focus/menu changes while muted. A held
            // button must be released; a held stick must return to its dead zone.
            let muted = switching || mode == Mode::Inactive;
            if pad.read_events(muted, changes).is_err() {
                self.device = None;
                self.next_scan = None;
                changes.clear();
                return true;
            }
            if switching {
                pad.state.block_held();
            }
        }
        switching
    }
}

struct Device {
    fd: File,
    axis_map: Vec<u8>,
    button_map: Vec<u16>,
    state: State,
}

impl Device {
    fn discover(dir: &Path) -> Option<Self> {
        let mut paths = read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let index: u32 = entry
                    .file_name()
                    .to_str()?
                    .strip_prefix("js")?
                    .parse()
                    .ok()?;
                Some((index, entry.path()))
            })
            .collect::<Vec<_>>();
        paths.sort_unstable_by_key(|(index, _)| *index);
        paths.into_iter().find_map(|(_, path)| {
            let pad = Self::open(&path).ok()??;
            log::info!("gamepad connected at {}", path.display());
            Some(pad)
        })
    }

    fn open(path: &Path) -> io::Result<Option<Self>> {
        let fd = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        // joydev.h JSIOCGAXES, JSIOCGBUTTONS, JSIOCGAXMAP and JSIOCGBTNMAP.
        fn get<T>(fd: &File, number: u32, dst: &mut T) -> io::Result<()> {
            let code = libc::_IOR::<T>(u32::from(b'j'), number);
            // Kernel writes a T-sized value to the matching mutable buffer.
            let result = unsafe { libc::ioctl(fd.as_raw_fd(), code, dst as *mut T) };
            if result < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
        let mut axis_count = 0u8;
        let mut button_count = 0u8;
        let mut axes = [0u8; 64];
        let mut buttons = [0u16; 512];
        get(&fd, 0x11, &mut axis_count)?;
        get(&fd, 0x12, &mut button_count)?;
        get(&fd, 0x32, &mut axes)?;
        get(&fd, 0x34, &mut buttons)?;
        let axis_map = axes[..usize::from(axis_count).min(axes.len())].to_vec();
        let button_map = buttons[..usize::from(button_count)].to_vec();
        // Pointing devices and wheels can also expose /dev/input/jsN.
        if !button_map.contains(&0x130) {
            return Ok(None);
        }
        Ok(Some(Self {
            fd,
            axis_map,
            button_map,
            state: State::default(),
        }))
    }

    fn read_events(&mut self, mute: bool, changes: &mut Vec<Change>) -> io::Result<()> {
        let mut buf = [0u8; 8 * 64];
        loop {
            let count = match self.fd.read(&mut buf) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            };
            for event in buf[..count].chunks_exact(8) {
                let value = i16::from_ne_bytes([event[4], event[5]]);
                let kind = event[6] & 0x7f;
                let initial = event[6] & 0x80 != 0;
                let number = usize::from(event[7]);
                if kind == 1 {
                    if let Some(control) =
                        self.button_map.get(number).and_then(|&code| button(code))
                    {
                        self.state
                            .set(control, f32::from(value != 0), mute || initial, changes);
                    }
                } else if kind == 2 {
                    if let Some(&code) = self.axis_map.get(number) {
                        self.state.axis(
                            code,
                            value,
                            &self.axis_map,
                            &self.button_map,
                            mute || initial,
                            changes,
                        );
                    }
                }
            }
            if count < buf.len() {
                return Ok(());
            }
        }
    }
}

fn button(code: u16) -> Option<PadControl> {
    use PadControl::*;
    Some(match code {
        0x130 => South,
        0x131 => East,
        0x133 => North,
        0x134 => West,
        0x136 => LeftShoulder,
        0x137 => RightShoulder,
        0x138 => LeftTrigger,
        0x139 => RightTrigger,
        0x13a => Select,
        0x13b => Start,
        0x13c => Guide,
        0x13d => LeftThumb,
        0x13e => RightThumb,
        0x220 => DpadUp,
        0x221 => DpadDown,
        0x222 => DpadLeft,
        0x223 => DpadRight,
        _ => return None,
    })
}

#[derive(Default)]
struct State {
    raw: [f32; CONTROL_COUNT],
    blocked: [bool; CONTROL_COUNT],
    sticks: [Vec2; 2],
    stick_blocked: [bool; 2],
}

impl State {
    fn block_held(&mut self) {
        for (block, &value) in self.blocked.iter_mut().zip(&self.raw) {
            *block = value > 0.;
        }
        self.stick_blocked = self.sticks.map(|stick| stick.length() > DEAD_ZONE);
    }

    fn set(&mut self, control: PadControl, value: f32, mute: bool, changes: &mut Vec<Change>) {
        let i = control as usize;
        let old = if self.blocked[i] { 0. } else { self.raw[i] };
        self.raw[i] = value;
        self.blocked[i] = (mute || self.blocked[i]) && value > 0.;
        let new = if self.blocked[i] { 0. } else { value };
        if new != old {
            changes.push(Change {
                control,
                value: new,
                capture: old < 0.5 && new >= 0.5,
            });
        }
    }

    fn axis(
        &mut self,
        code: u8,
        raw: i16,
        axes: &[u8],
        buttons: &[u16],
        mute: bool,
        changes: &mut Vec<Change>,
    ) {
        use PadControl::*;
        let v = (f32::from(raw) / 32767.).clamp(-1., 1.);
        let alternate_right =
            !axes.contains(&3) && !axes.contains(&4) && axes.contains(&2) && axes.contains(&5);
        let (stick, coord) = match code {
            0 => (0, 0),
            1 => (0, 1),
            3 => (1, 0),
            4 => (1, 1),
            2 if alternate_right => (1, 0),
            5 if alternate_right => (1, 1),
            ABS_HAT0X | ABS_HAT0Y => {
                let (low, high, key) = if code == ABS_HAT0X {
                    (DpadLeft, DpadRight, 0x222)
                } else {
                    (DpadUp, DpadDown, 0x220)
                };
                if !buttons.contains(&key) {
                    self.set(low, f32::from(raw < 0), mute, changes);
                }
                if !buttons.contains(&(key + 1)) {
                    self.set(high, f32::from(raw > 0), mute, changes);
                }
                return;
            }
            // Z/RZ or brake/gas, calibrated by joydev from -32767 to +32767.
            2 | 5 | 9 | 10 => {
                let (control, key) = if code == 2 || code == 10 {
                    (LeftTrigger, 0x138)
                } else {
                    (RightTrigger, 0x139)
                };
                if !buttons.contains(&key) {
                    let level = ((1. + v) * 0.5 - 0.05).max(0.) / 0.95;
                    self.set(control, level, mute, changes);
                }
                return;
            }
            _ => return,
        };
        self.sticks[stick][coord] = v;
        let axis = self.sticks[stick];
        let radius = axis.length();
        let dir = if radius > DEAD_ZONE {
            axis / radius * ((radius.min(1.) - DEAD_ZONE) / (1. - DEAD_ZONE))
        } else {
            Vec2::ZERO
        };
        self.stick_blocked[stick] = (self.stick_blocked[stick] || mute) && dir != Vec2::ZERO;
        let mute = mute || self.stick_blocked[stick];
        let controls = if stick == 0 {
            [LeftStickLeft, LeftStickRight, LeftStickUp, LeftStickDown]
        } else {
            [
                RightStickLeft,
                RightStickRight,
                RightStickUp,
                RightStickDown,
            ]
        };
        for (control, value) in controls.into_iter().zip([-dir.x, dir.x, -dir.y, dir.y]) {
            self.set(control, value.max(0.), mute, changes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PadControl::*;

    #[test]
    fn stick_dead_zone_capture_and_focus_require_recentering() {
        let mut state = State::default();
        let mut changes = Vec::new();
        let axes = [0, 1, 3, 4];
        state.axis(0, 4000, &axes, &[], false, &mut changes);
        assert!(changes.is_empty());
        state.axis(0, 16384, &axes, &[], false, &mut changes);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].control, LeftStickRight);
        assert!((changes[0].value - 0.39).abs() < 0.01);
        assert!(!changes[0].capture);
        state.axis(0, i16::MAX, &axes, &[], false, &mut changes);
        assert!(changes.last().unwrap().capture);
        state.axis(1, i16::MIN, &axes, &[], false, &mut changes);
        for control in [LeftStickRight, LeftStickUp] {
            assert!((state.raw[control as usize] - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.001);
        }
        state.block_held();
        changes.clear();
        state.axis(1, 0, &axes, &[], false, &mut changes);
        state.axis(1, i16::MAX, &axes, &[], false, &mut changes);
        assert!(changes.is_empty());
        state.axis(0, 0, &axes, &[], false, &mut changes);
        state.axis(1, 0, &axes, &[], false, &mut changes);
        state.axis(1, i16::MIN, &axes, &[], false, &mut changes);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].control, LeftStickUp);
        assert_eq!(changes[0].value, 1.);
        assert!(changes[0].capture);
    }

    #[test]
    fn initialization_triggers_dpad_and_alternate_right_stick() {
        let mut state = State::default();
        let mut changes = Vec::new();
        state.set(South, 1., true, &mut changes);
        state.set(South, 1., false, &mut changes);
        state.set(South, 0., false, &mut changes);
        assert!(changes.is_empty());
        state.set(South, 1., false, &mut changes);
        assert!(changes.pop().unwrap().capture);
        let axes = [0, 1, 2, 3, 4, 5, ABS_HAT0X];
        state.axis(2, i16::MIN, &axes, &[], false, &mut changes);
        state.axis(2, i16::MAX, &axes, &[], false, &mut changes);
        assert_eq!(changes.pop().unwrap().control, LeftTrigger);
        state.axis(ABS_HAT0X, -1, &axes, &[], false, &mut changes);
        assert_eq!(changes.pop().unwrap().control, DpadLeft);
        state.axis(2, i16::MAX, &[0, 1, 2, 5], &[], false, &mut changes);
        assert_eq!(changes.pop().unwrap().control, RightStickRight);
        assert!(changes.is_empty());
    }
}
