//! Both monitors fit the lower dock and remain usable during Play.
//! Sampling is independent of how often the panel paints.
mod console;
mod frames;
mod plot;

use super::{draw::*, Action, Detail, Editor, Focus, KeyCode, Prompt, Request, State, STATUS};
use anyhow::{ensure, Context, Result};
use console::{Console, Filter};
use frames::Capture;
pub(super) use frames::History;
use std::time::{Duration, Instant};
use winit::keyboard::ModifiersState as Mods;

const DECK: u8 = 1 << 4;

#[derive(PartialEq, Eq, Clone, Copy, Default)]
pub(super) enum Mode {
    #[default]
    Console,
    Profile,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Control {
    Open(Mode),
    Close,
    Select(usize),
    Step(isize),
    Pan(isize),
    Toggle,
    Copy,
    Clear,
    Search,
    Filter(Filter),
    Slowest,
    Cpu,
    Handled,
}
impl Control {
    pub fn shortcut(key: KeyCode, mods: Mods) -> Option<Self> {
        if mods != Mods::CONTROL {
            return None;
        }
        match key {
            KeyCode::Digit5 => Some(Self::Open(Mode::Console)),
            KeyCode::Digit6 => Some(Self::Open(Mode::Profile)),
            _ => None,
        }
    }
}
#[derive(Default)]
pub(super) struct Panel {
    pub mode: Mode,
    pub log: Console,
    capture: Capture,
    updated: Option<Instant>,
}

impl State {
    pub(super) fn monitor(&self) -> Option<&Panel> {
        match &self.detail {
            Some(Detail::Diagnostic(p)) => Some(p),
            _ => None,
        }
    }
    pub(super) fn update_monitor(&mut self) -> bool {
        let Some(Detail::Diagnostic(panel)) = self.detail.as_mut() else {
            return false;
        };
        if panel
            .updated
            .is_some_and(|t| t.elapsed() < Duration::from_millis(200))
        {
            return false;
        }
        panel.updated = Some(Instant::now());
        if panel.mode == Mode::Console {
            let h = self.layout.assets.h as f32 / self.layout.scale as f32;
            return panel.log.poll(h);
        }
        if panel.capture.frozen {
            return false;
        }
        panel.capture.refresh(&self.history);
        true
    }
    pub(super) fn snapshot_game(&mut self) {
        if let Some(Detail::Diagnostic(p)) = self.detail.as_mut() {
            if p.mode == Mode::Profile && !p.capture.frozen {
                p.capture.refresh(&self.history);
                p.capture.frozen = !p.capture.rows.is_empty();
            }
        }
    }
}

impl Panel {
    pub fn scroll(&mut self, by: isize) {
        if self.mode == Mode::Console {
            self.log.step(by);
        } else {
            self.capture
                .select(self.capture.index.saturating_add_signed(by));
        }
    }
    fn frozen(&self) -> bool {
        match self.mode {
            Mode::Console => self.log.hold,
            Mode::Profile => self.capture.frozen,
        }
    }
    pub fn hint(&self) -> &'static str {
        if self.mode == Mode::Console {
            "/  Filter   j k  Select    h l  Read line    w  Level    y  Copy    Space  Hold/live    Esc  Close"
        } else {
            "j k  Frame    f  Slowest    d  CPU/GPU    y  Copy CSV    Space  Hold/live    Esc  Close    Gold  4 ms    Blue  GPU"
        }
    }

    pub fn draw(&self, ui: &mut Ui, state: &State) {
        let w = ui.w;
        ui.bar(state.focus == Focus::Assets);
        let x = tabs(ui, 7., state, w > 475.);
        let right = w - 43.;
        if w > x + 127. {
            let live = !self.frozen();
            button(
                ui,
                right - 95.,
                91.,
                if live { "* live" } else { "|| hold" },
                if live { ACCENT } else { GOLD },
                true,
                Control::Toggle,
            );
        }
        if w > x + 38. {
            button(ui, right, 36., "x", MUTED, false, Control::Close);
        }
        let end = right - 100.;
        match self.mode {
            Mode::Console => {
                self.log.header(ui, x + 8., end);
                self.log.draw(ui, state);
            }
            Mode::Profile => {
                self.capture.header(ui, x + 8., end);
                self.capture.draw(ui);
            }
        }
    }
}

fn button(ui: &mut Ui, x: f32, w: f32, text: &str, color: Color, on: bool, op: Control) {
    let hot = ui.target(x, 4., w, 32., Action::Diagnostic(op));
    if hot {
        ui.box_at(x, 6., w, 28., HOVER);
    }
    if on {
        ui.box_at(x + 7., 38., w - 14., 2., color);
    }
    ui.center(x, 20., w, Mono, 14., text, if hot { WHITE } else { color });
}

/// Reserve the same right edge for the file path and the title tabs.
/// At narrower sizes View and the keyboard shortcuts remain available.
pub(super) fn title_tabs(w: f32, state: &State) -> Option<(f32, bool)> {
    if state.playing.is_some() {
        return (w > 940.).then_some((w - 260., true));
    }
    if state.route.is_some() || state.files.is_some() || state.material.is_some() {
        return None;
    }
    if w >= 1630. {
        Some((w - 548., true))
    } else if w >= 1370. {
        Some((w - 468., false))
    } else {
        None
    }
}

pub(super) fn tabs(ui: &mut Ui, mut x: f32, state: &State, wide: bool) -> f32 {
    let w = if wide { 124. } else { 84. };
    for (name, hint, mode) in [
        ("console", "^5", Mode::Console),
        ("profiler", "^6", Mode::Profile),
    ] {
        let active = state.monitor().is_some_and(|p| p.mode == mode);
        let title = if wide {
            format!("{name}  {hint}")
        } else {
            name.into()
        };
        let y = if ui.h < 70. { ui.h * 0.5 } else { 20. };
        let hot = ui.target(
            x,
            3.,
            w,
            2. * y - 6.,
            Action::Diagnostic(Control::Open(mode)),
        );
        if hot {
            ui.box_at(x, y - 14., w, 28., HOVER);
        }
        if active {
            ui.box_at(x + 7., 2. * y - 2., w - 14., 2., ACCENT);
        }
        ui.center(
            x,
            y,
            w,
            Mono,
            14.,
            &title,
            if active {
                ACCENT
            } else if hot {
                WHITE
            } else {
                TEXT
            },
        );
        x += w;
    }
    x
}

impl Editor {
    pub(in crate::viewer) fn open_profiler(&mut self) -> Result<()> {
        self.diagnostic(Control::Open(Mode::Profile))?;
        Ok(())
    }
    pub(super) fn diagnostic(&mut self, control: Control) -> Result<Request> {
        use Control::*;
        if matches!(control, Handled) {
            return Ok(Request::Handled);
        }
        if let Open(mode) = control {
            ensure!(
                self.studio.state.route.is_none(),
                "Finish editing the patrol first"
            );
            self.studio.state.timeline = None;
            self.focus_dock(Focus::Assets);
            let state = &mut self.studio.state;
            if state.monitor().is_none() {
                state.detail = Some(Detail::Diagnostic(state.post_game.take().unwrap_or_default()));
            }
            if let Some(Detail::Diagnostic(p)) = &mut state.detail {
                p.mode = mode;
                p.updated = None;
            }
            state.update_monitor();
            self.status(None);
            return Ok(Request::Handled);
        }
        if matches!(control, Close) {
            self.studio.state.detail = None;
            self.focus_dock(if self.playing() {
                Focus::Viewport
            } else {
                Focus::Assets
            });
            self.status(None);
            return Ok(Request::Handled);
        }
        if matches!(control, Search) {
            self.prompt(Prompt::Log, "")?;
            return Ok(Request::Handled);
        }
        let state = &mut self.studio.state;
        let Some(Detail::Diagnostic(p)) = state.detail.as_mut() else {
            return Ok(Request::Handled);
        };
        state.repaint |= DECK | STATUS;
        let log = p.mode == Mode::Console;
        let mut notice = None;
        match control {
            Select(i) => {
                if log {
                    p.log.select(i)
                } else {
                    p.capture.select(i)
                }
            }
            Step(by) => p.scroll(by),
            Pan(by) => p.log.pan(by),
            Toggle => {
                if log {
                    p.log.toggle()
                } else if !p.capture.rows.is_empty() {
                    p.capture.frozen = !p.capture.frozen;
                }
            }
            Copy => {
                let value = if log {
                    p.log.copy().context("Select a log entry first")?
                } else {
                    ensure!(!p.capture.rows.is_empty(), "No frames to copy");
                    p.capture.csv()
                };
                super::super::text::copy_text(value)?;
                notice = Some(if log {
                    "Copied message".into()
                } else {
                    format!("Copied {} frames as CSV", p.capture.rows.len())
                });
            }
            Clear => {
                if log {
                    p.log.clear()
                } else {
                    state.history.clear();
                    p.capture = Capture::default()
                }
            }
            Filter(level) => {
                p.log.filter = level;
                p.log.filter();
            }
            Slowest => p.capture.slowest(),
            Cpu => p.capture.cpu = !p.capture.cpu,
            _ => (),
        }
        p.updated = None;
        if state.focus != Focus::Assets {
            self.focus_dock(Focus::Assets);
        }
        self.status(notice);
        Ok(Request::Handled)
    }

    pub(super) fn diagnostic_key(
        &self,
        key: KeyCode,
        mods: Mods,
        gg: bool,
        count: Option<usize>,
        repeat: bool,
    ) -> Option<Control> {
        use Control::*;
        use Control::{Copy, Select};
        use KeyCode::*;
        let state = &self.studio.state;
        if let Some(op) = Control::shortcut(key, mods) {
            return Some(if repeat { Handled } else { op });
        }
        let p = state.monitor()?;
        if mods == Mods::CONTROL && key == Digit4 {
            return Some(Close);
        }
        if state.focus != Focus::Assets {
            return None;
        }
        let log = p.mode == Mode::Console;
        let n = count.unwrap_or(1) as isize;
        let page = if log { p.log.page as isize } else { 60 };
        let shift = mods.shift_key();
        let op = match key {
            KeyC if mods == Mods::CONTROL => Copy,
            _ if mods.control_key() || mods.alt_key() || mods.super_key() => return None,
            ArrowDown | KeyJ => Step(n),
            ArrowUp | KeyK => Step(-n),
            PageDown => Step(page * n),
            PageUp => Step(-page * n),
            KeyL | ArrowRight if log => Pan(n * 12),
            KeyH | ArrowLeft if log => Pan(-n * 12),
            KeyL | ArrowRight => Step(n),
            KeyH | ArrowLeft => Step(-n),
            KeyG if shift || gg => {
                Select(count.map_or(if shift { usize::MAX } else { 0 }, |x| x.saturating_sub(1)))
            }
            Home => Select(0),
            End => Select(usize::MAX),
            KeyG if state.playing.is_some() => Select(0),
            KeyG => return None,
            KeyW if log => Filter(p.log.filter.next()),
            Slash if log => Search,
            KeyY => Copy,
            KeyF if !log => Slowest,
            KeyD if !log => Cpu,
            Space => Toggle,
            Escape => Close,
            Semicolon | F5 | F6 | F7 | F10 | Tab => return None,
            _ if state.playing.is_some() => return None,
            _ => Handled,
        };
        Some(if repeat && !matches!(op, Step(_) | Pan(_)) {
            Handled
        } else {
            op
        })
    }
}
