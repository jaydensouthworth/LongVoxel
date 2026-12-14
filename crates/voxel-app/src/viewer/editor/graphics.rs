//! Window-resolution graphics menu, shared by play and edit mode.
use super::controls::ControlsMenu;
use super::{area, Editor, Panel, ACCENT, WIDTH};
use crate::viewer::input::{BindingEdit, Control};
use ash::vk;
use voxel_scene::graphics::{Graphics, Presentation, TraceRate};
use voxel_scene::input::Action;
use winit::keyboard::{KeyCode, ModifiersState};

const RATES: [TraceRate; 6] = [
    TraceRate::Adaptive,
    TraceRate::Full,
    TraceRate::Half,
    TraceRate::Quarter,
    TraceRate::Eighth,
    TraceRate::Sixteenth,
];
const MODES: [Presentation; 3] = [
    Presentation::Uncapped,
    Presentation::Mailbox,
    Presentation::VSync,
];
const LINK: [u8; 3] = [145, 214, 222];
const FIRST_ROW: f64 = 44.;
const STEP: f64 = 30.;
const SAVE: usize = 6;

pub(in crate::viewer) enum GraphicsAction {
    Close,
    Save,
    Change(Graphics),
    ControlsPage,
    GraphicsPage,
    Bind(Action, BindingEdit),
    SaveBindings,
}

pub(super) struct GraphicsMenu {
    settings: Graphics,
    row: usize,
    actual: &'static str,
    status: String,
    restore_cursor_grab: bool,
    controls: Option<ControlsMenu>,
}

fn cycle<T: Copy + Eq>(values: &[T], current: T, dir: i32) -> T {
    let i = values.iter().position(|&v| v == current).unwrap();
    values[(i as i32 + dir).rem_euclid(values.len() as i32) as usize]
}

impl GraphicsMenu {
    fn change(&self, dir: i32) -> Option<GraphicsAction> {
        let mut g = self.settings;
        match self.row {
            0 => g.trace_rate = cycle(&RATES, g.trace_rate, dir),
            1 if g.trace_rate == TraceRate::Adaptive => {
                g.target_fps = (g.target_fps + 10. * dir as f32).max(1.);
            }
            2 if g.trace_rate == TraceRate::Adaptive => {
                g.min_trace_rate = cycle(&RATES[1..], g.min_trace_rate, dir);
            }
            1 | 2 => return None,
            3 => g.presentation = cycle(&MODES, g.presentation, dir),
            4 => g.fullscreen = !g.fullscreen,
            5 => g.sharpness = ((20. * g.sharpness).round() + dir as f32).clamp(0., 20.) * 0.05,
            _ => return Some(GraphicsAction::Save),
        }
        Some(GraphicsAction::Change(g))
    }

    pub(super) fn panel(&self, scale: f64) -> Panel {
        if let Some(controls) = &self.controls {
            return controls.panel(scale);
        }
        let size = [WIDTH, 291].map(|s| (f64::from(s) * scale).ceil() as u32);
        let mut p = Panel {
            rgba: [25, 31, 37, 255].repeat((size[0] * size[1]) as usize),
            size,
            scale,
        };
        p.text(15., 9., 20., "Graphics", ACCENT);
        p.text(147., 12., 15., "Controls", LINK);
        p.text(281., 12., 15., "Esc  Close", LINK);
        let g = self.settings;
        let rate = |mode| match mode {
            TraceRate::Adaptive => "Adaptive",
            TraceRate::Full => "Every pixel",
            TraceRate::Half => "1/2",
            TraceRate::Quarter => "1/4",
            TraceRate::Eighth => "1/8",
            TraceRate::Sixteenth => "1/16",
        };
        let target = if g.trace_rate == TraceRate::Adaptive {
            format!("{} fps", g.target_fps)
        } else {
            "Fixed rate".into()
        };
        let sharpness = format!("{:.0}%", 100. * g.sharpness);
        let mode = match g.presentation {
            Presentation::Uncapped => "Uncapped",
            Presentation::Mailbox => "Mailbox",
            Presentation::VSync => "VSync",
        };
        for (i, (label, value)) in [
            ("Pixels traced per frame", rate(g.trace_rate)),
            ("Adaptive target", target.as_str()),
            (
                "Minimum tracing",
                if g.trace_rate == TraceRate::Adaptive {
                    rate(g.min_trace_rate)
                } else {
                    "Fixed rate"
                },
            ),
            ("Presentation", mode),
            (
                "Window",
                if g.fullscreen {
                    "Fullscreen"
                } else {
                    "Windowed"
                },
            ),
            ("Native sharpness", sharpness.as_str()),
            ("Save for next launch", ""),
        ]
        .iter()
        .enumerate()
        {
            let y = (FIRST_ROW + i as f64 * STEP) as f32;
            let editable = !matches!(i, 1 | 2) || g.trace_rate == TraceRate::Adaptive;
            let color = if self.row == i {
                ACCENT
            } else if !editable {
                [145, 156, 164]
            } else {
                [230, 235, 237]
            };
            p.text(15., y, 17., label, color);
            if i != SAVE {
                if editable {
                    p.text(199., y - 2., 20., "‹", LINK);
                    p.text(345., y - 2., 20., "›", LINK);
                }
                p.column(220., 342., y, 16., value, color);
            }
        }
        let status = if self.status.is_empty() {
            format!("Active presentation: {}", self.actual)
        } else {
            self.status.clone()
        };
        p.column(15., 359., 262., 15., &status, LINK);
        p
    }
}

impl Editor {
    pub(in crate::viewer) fn graphics_open(&self) -> bool {
        self.graphics.is_some()
    }

    pub(in crate::viewer) fn show_graphics(
        &mut self,
        settings: Graphics,
        locked: bool,
        actual: &'static str,
    ) {
        self.graphics = Some(GraphicsMenu {
            settings,
            row: 0,
            status: String::new(),
            actual,
            restore_cursor_grab: locked,
            controls: None,
        });
        self.picture = None;
    }

    pub(in crate::viewer) fn close_graphics(&mut self) -> bool {
        self.picture = None;
        self.graphics.take().is_some_and(|m| m.restore_cursor_grab)
    }

    pub(in crate::viewer) fn graphics_lost_focus(&mut self) {
        if let Some(m) = &mut self.graphics {
            m.restore_cursor_grab = false;
            if let Some(controls) = &mut m.controls {
                controls.stop_capture();
                self.picture = None;
            }
        }
    }

    pub(in crate::viewer) fn graphics_mode(&mut self, mode: &'static str) {
        if let Some(m) = &mut self.graphics {
            if m.actual != mode {
                m.actual = mode;
                self.picture = None;
            }
        }
    }

    pub(in crate::viewer) fn graphics_changed(&mut self, settings: Graphics) {
        if let Some(m) = &mut self.graphics {
            m.settings = settings;
            m.status.clear();
            self.picture = None;
        }
    }

    pub(in crate::viewer) fn graphics_status(&mut self, message: String) {
        if let Some(m) = &mut self.graphics {
            if let Some(c) = &mut m.controls {
                c.notice(message);
            } else {
                m.status = message;
            }
            self.picture = None;
        }
    }

    pub(in crate::viewer) fn controls_page(&mut self, bindings: Option<Vec<Vec<Control>>>) {
        if let Some(m) = &mut self.graphics {
            m.controls = bindings.map(ControlsMenu::new);
            self.picture = None;
        }
    }

    pub(in crate::viewer) fn controls_updated(&mut self, bindings: Vec<Vec<Control>>) {
        if let Some(c) = self.graphics.as_mut().and_then(|m| m.controls.as_mut()) {
            c.updated(bindings);
            self.picture = None;
        }
    }

    pub(in crate::viewer) fn capture_control(
        &mut self,
        control: Control,
    ) -> Option<GraphicsAction> {
        let event = self.graphics.as_mut()?.controls.as_mut()?.assign(control)?;
        self.picture = None;
        Some(event)
    }

    pub(in crate::viewer) fn graphics_key(
        &mut self,
        key: KeyCode,
        mods: ModifiersState,
    ) -> Option<GraphicsAction> {
        let m = self.graphics.as_mut()?;
        if let Some(c) = &mut m.controls {
            self.picture = None;
            return c.key(key, mods);
        }
        if key == KeyCode::Tab {
            return Some(GraphicsAction::ControlsPage);
        }
        match key {
            KeyCode::Escape | KeyCode::F2 => Some(GraphicsAction::Close),
            KeyCode::ArrowDown | KeyCode::ArrowUp | KeyCode::Tab => {
                let dir = if key == KeyCode::ArrowUp { -1 } else { 1 };
                m.row = (m.row as i32 + dir).rem_euclid(SAVE as i32 + 1) as usize;
                self.picture = None;
                None
            }
            KeyCode::ArrowLeft if m.row != SAVE => m.change(-1),
            KeyCode::ArrowRight if m.row != SAVE => m.change(1),
            KeyCode::Enter | KeyCode::Space => m.change(1),
            _ => None,
        }
    }

    pub(in crate::viewer) fn graphics_click(
        &mut self,
        shown: vk::Rect2D,
    ) -> Option<GraphicsAction> {
        let pos = self.cursor?;
        let panel = self.picture.as_ref()?;
        let rect = panel.rect(area(shown));
        if !rect.holds(pos) {
            return None;
        }
        let x = (pos[0] - f64::from(rect.x)) / panel.scale;
        let y = (pos[1] - f64::from(rect.y)) / panel.scale;
        if let Some(c) = self.graphics.as_mut()?.controls.as_mut() {
            self.picture = None;
            return c.click(x, y);
        }
        if (130. ..260.).contains(&x) && y < 36. {
            return Some(GraphicsAction::ControlsPage);
        }
        if x >= 271. && y < 36. {
            return Some(GraphicsAction::Close);
        }
        if !(FIRST_ROW - 4. ..FIRST_ROW - 4. + (SAVE + 1) as f64 * STEP).contains(&y) {
            return None;
        }
        let m = self.graphics.as_mut()?;
        m.row = ((y - FIRST_ROW + 4.) / STEP) as usize;
        self.picture = None;
        if m.row == SAVE || x >= 185. {
            m.change(if x < 216. { -1 } else { 1 })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimum_sampling_cycles_only_through_fixed_rates() {
        let mut editor = Editor::default();
        editor.show_graphics(Graphics::default(), false, "Mailbox");
        let keys = ModifiersState::empty();
        editor.graphics_key(KeyCode::ArrowDown, keys);
        editor.graphics_key(KeyCode::ArrowDown, keys);
        for rate in &RATES[1..] {
            let Some(GraphicsAction::Change(next)) = editor.graphics_key(KeyCode::ArrowRight, keys)
            else {
                panic!("missing rate");
            };
            assert_eq!(next.min_trace_rate, *rate);
            assert_eq!(next.trace_rate, TraceRate::Adaptive);
            editor.graphics_changed(next);
        }
    }

    #[test]
    fn controls_use_the_visible_letterboxed_dpi_scaled_panel() {
        let mut editor = Editor::default();
        let settings = Graphics::default();
        let shown = vk::Rect2D {
            offset: vk::Offset2D { x: 63, y: 180 },
            extent: vk::Extent2D {
                width: 950,
                height: 550,
            },
        };
        editor.show_graphics(settings, true, "Mailbox");
        editor.update_scale(1.75);
        editor.cursor = Some([200., 150.]);
        assert!(editor.graphics_click(shown).is_none());
        let panel = editor.picture.as_ref().unwrap().rect(area(shown));
        editor.cursor = Some([panel.x as f64 + 349. * 1.75, panel.y as f64 + 50. * 1.75]);
        let Some(GraphicsAction::Change(next)) = editor.graphics_click(shown) else {
            panic!("next rate")
        };
        assert_eq!(next.trace_rate, TraceRate::Full);
        editor.graphics_changed(next);
        editor.graphics_key(KeyCode::ArrowDown, ModifiersState::empty());
        assert!(editor
            .graphics_key(KeyCode::ArrowRight, ModifiersState::empty())
            .is_none());
        editor.graphics_key(KeyCode::ArrowDown, ModifiersState::empty());
        assert!(editor
            .graphics_key(KeyCode::ArrowLeft, ModifiersState::empty())
            .is_none());
        editor.graphics_key(KeyCode::ArrowDown, ModifiersState::empty());
        let Some(GraphicsAction::Change(next)) =
            editor.graphics_key(KeyCode::ArrowLeft, ModifiersState::empty())
        else {
            panic!("previous mode")
        };
        assert_eq!(next.presentation, Presentation::VSync);
        editor.graphics_key(KeyCode::ArrowDown, ModifiersState::empty());
        editor.graphics_key(KeyCode::ArrowDown, ModifiersState::empty());
        let Some(GraphicsAction::Change(raised)) =
            editor.graphics_key(KeyCode::ArrowRight, ModifiersState::empty())
        else {
            panic!("sharpness")
        };
        assert_eq!(raised.sharpness, 0.05);
        editor.graphics_key(KeyCode::ArrowDown, ModifiersState::empty());
        assert!(matches!(
            editor.graphics_key(KeyCode::Enter, ModifiersState::empty()),
            Some(GraphicsAction::Save)
        ));
        editor.graphics_lost_focus();
        assert!(!editor.close_graphics());
        assert!(!editor.graphics_open());
    }
}
