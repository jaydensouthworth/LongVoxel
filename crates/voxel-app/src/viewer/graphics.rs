//! Apply display choices to the live renderer and swapchain.
use super::{editor, App, FRAMES_IN_FLIGHT};
use crate::governor::Governor;
use anyhow::{Context, Result};
use ash::vk;
use voxel_scene::graphics::{Graphics, Presentation, TraceRate};
use winit::window::Fullscreen;

pub(super) fn governor(settings: Graphics) -> Option<Governor> {
    (settings.trace_rate == TraceRate::Adaptive).then(|| {
        let mode = match settings.min_trace_rate {
            TraceRate::Full => 0,
            TraceRate::Half => 1,
            TraceRate::Quarter => 2,
            TraceRate::Eighth => 3,
            TraceRate::Sixteenth | TraceRate::Adaptive => 4,
        };
        Governor::new(settings.target_fps).with_slowest(mode)
    })
}

/// FIFO waits on the display even when the GPU has finished. A missing
/// refresh lets the governor measure the interval between presents.
pub(super) fn fifo_period(mode: vk::PresentModeKHR, window: &winit::window::Window) -> Option<f32> {
    (mode == vk::PresentModeKHR::FIFO).then(|| {
        window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .filter(|hz| *hz > 0)
            .map_or(0., |hz| 1e6 / hz as f32)
    })
}

pub(super) fn present_mode(
    setting: Presentation,
    diagnostic: Option<&str>,
    supported: &[vk::PresentModeKHR],
) -> vk::PresentModeKHR {
    use vk::PresentModeKHR as Mode;
    let setting = match diagnostic {
        Some("fifo") => Presentation::VSync,
        Some("mailbox") => Presentation::Mailbox,
        Some("immediate") => Presentation::Uncapped,
        _ => setting,
    };
    if setting == Presentation::Uncapped && supported.contains(&Mode::IMMEDIATE) {
        Mode::IMMEDIATE
    } else if setting != Presentation::VSync && supported.contains(&Mode::MAILBOX) {
        Mode::MAILBOX
    } else {
        Mode::FIFO
    }
}

pub(super) fn actual_mode(mode: vk::PresentModeKHR) -> &'static str {
    match mode {
        vk::PresentModeKHR::IMMEDIATE => "Immediate",
        vk::PresentModeKHR::MAILBOX => "Mailbox",
        _ => "FIFO",
    }
}

impl App {
    pub(super) fn open_graphics(&mut self) -> Result<()> {
        let swap = self
            .swap
            .as_ref()
            .context("graphics settings need an open window")?;
        anyhow::ensure!(
            editor::supports_format(swap.surface.format),
            "unsupported graphics menu format {:?}",
            swap.surface.format
        );
        self.editor
            .allocate(self.gpu.as_mut().unwrap(), FRAMES_IN_FLIGHT)?;
        self.editor.cancel_drag();
        self.input.state.clear();
        self.gamepads.invalidate();
        self.jump_pressed = false;
        if let Some(w) = &self.window {
            self.cfg.display.settings.fullscreen = w.fullscreen().is_some();
        }
        self.editor.show_graphics(
            self.cfg.display.settings,
            self.locked,
            actual_mode(swap.surface.present_mode),
        );
        self.set_locked(false);
        Ok(())
    }

    pub(super) fn graphics_action(&mut self, action: editor::GraphicsAction) {
        use editor::GraphicsAction::*;
        match action {
            ControlsPage => self.editor.controls_page(Some(self.input.bindings())),
            GraphicsPage => self.editor.controls_page(None),
            Bind(action, binding) => {
                match self.input.edit(action, binding) {
                    Ok(()) => self.editor.controls_updated(self.input.bindings()),
                    Err(error) => self.editor.graphics_status(error.to_string()),
                }
            }
            SaveBindings => {
                let message = match self.input.save() {
                    Ok(()) => "Saved for next launch".to_owned(),
                    Err(error) => format!("Save failed: {error}"),
                };
                self.editor.graphics_status(message);
            }
            Close => {
                self.gamepads.invalidate();
                let locked = self.editor.close_graphics();
                self.set_locked(locked);
            }
            Save => {
                let result = self
                    .cfg
                    .display
                    .preferences
                    .as_ref()
                    .context("No user configuration directory")
                    .and_then(|path| self.cfg.display.settings.save(path).map(|()| path));
                let message = match result {
                    Ok(path) => {
                        log::info!("saved graphics preferences to {}", path.display());
                        "Saved for next launch".to_owned()
                    }
                    Err(e) => {
                        log::warn!("graphics settings: {e:#}");
                        format!("Save failed: {e}")
                    }
                };
                self.editor.graphics_status(message);
            }
            Change(settings) => {
                if settings.trace_rate != self.cfg.display.settings.trace_rate {
                    self.cycle_adaptive = settings.trace_rate == TraceRate::Adaptive;
                }
                self.apply_graphics(settings);
            }
        }
    }

    pub(super) fn apply_graphics(&mut self, settings: Graphics) {
        let previous = self.cfg.display.settings;
        if previous.trace_rate != settings.trace_rate
            || previous.target_fps != settings.target_fps
            || previous.min_trace_rate != settings.min_trace_rate
            || previous.presentation != settings.presentation
        {
            self.governor = governor(settings);
        }
        if previous.fullscreen != settings.fullscreen {
            if let Some(w) = &self.window {
                let target = settings
                    .fullscreen
                    .then(|| Fullscreen::Borderless(w.current_monitor()));
                w.set_fullscreen(target);
            }
        }
        if previous.presentation != settings.presentation {
            self.needs_recreate = true;
        }
        self.cfg.display.settings = settings;
        self.editor.graphics_changed(settings);
        log::info!("graphics settings: {settings:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vk::PresentModeKHR as Mode;

    #[test]
    fn selects_available_modes_and_keeps_explicit_profiler_overrides() {
        let all = [Mode::FIFO, Mode::MAILBOX, Mode::IMMEDIATE];
        assert_eq!(
            present_mode(Presentation::Uncapped, None, &all),
            Mode::IMMEDIATE
        );
        assert_eq!(
            present_mode(Presentation::Uncapped, None, &all[..2]),
            Mode::MAILBOX
        );
        assert_eq!(present_mode(Presentation::VSync, None, &all), Mode::FIFO);
        assert_eq!(
            present_mode(Presentation::Mailbox, None, &all[..1]),
            Mode::FIFO
        );
        assert_eq!(
            present_mode(Presentation::Mailbox, Some("immediate"), &all),
            Mode::IMMEDIATE
        );
        assert_eq!(
            present_mode(Presentation::Uncapped, Some("fifo"), &all),
            Mode::FIFO
        );
    }
}
