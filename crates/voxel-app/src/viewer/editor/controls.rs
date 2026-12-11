//! Keyboard and mouse binding editor inside the viewer settings panel.
use super::graphics::GraphicsAction;
use super::{Panel, ACCENT, WIDTH};
use crate::viewer::input::{BindingEdit, Control, CONTROLS};
use winit::keyboard::{KeyCode, ModifiersState};

const INK: [u8; 3] = [230, 235, 237];
const LINK: [u8; 3] = [145, 214, 222];

#[derive(Clone, Copy)]
enum Capture {
    Replace,
    Add,
}

pub(super) struct ControlsMenu {
    bindings: Vec<Vec<Control>>,
    selected: usize,
    focus: Option<Control>,
    row: usize,
    capture: Option<Capture>,
    status: String,
}

impl ControlsMenu {
    pub(super) fn new(bindings: Vec<Vec<Control>>) -> Self {
        Self {
            bindings,
            selected: 0,
            focus: None,
            row: 0,
            capture: None,
            status: String::new(),
        }
    }

    pub(super) fn updated(&mut self, bindings: Vec<Vec<Control>>) {
        self.bindings = bindings;
        let keys = &self.bindings[self.row];
        self.selected = self
            .focus
            .take()
            .and_then(|key| keys.iter().position(|&k| k == key))
            .unwrap_or_else(|| self.selected.min(keys.len().saturating_sub(1)));
        self.status.clear();
    }

    pub(super) fn notice(&mut self, text: String) {
        self.status = text;
    }

    pub(super) fn stop_capture(&mut self) {
        self.capture = None;
        self.status.clear();
    }

    fn select(&mut self, dir: isize) {
        self.row = (self.row as isize + dir).rem_euclid(CONTROLS.len() as isize) as usize;
        self.selected = 0;
        self.status.clear();
    }

    fn select_binding(&mut self, dir: isize) {
        if !self.bindings[self.row].is_empty() {
            self.selected = (self.selected as isize + dir)
                .rem_euclid(self.bindings[self.row].len() as isize)
                as usize;
        }
    }

    fn current(&self) -> Option<Control> {
        self.bindings[self.row].get(self.selected).copied()
    }

    fn remove(&self) -> Option<GraphicsAction> {
        self.current()
            .map(|key| self.edit(BindingEdit::Remove(key)))
    }

    fn edit(&self, change: BindingEdit) -> GraphicsAction {
        GraphicsAction::Bind(CONTROLS[self.row].0, change)
    }

    fn assign(&mut self, control: Control) -> Option<GraphicsAction> {
        let mode = self.capture?;
        if let Err(error) = control.check_bindable() {
            self.status = error.to_string();
            return None;
        }
        self.stop_capture();
        self.focus = Some(control);
        Some(self.edit(match mode {
            Capture::Replace => BindingEdit::Replace(self.current(), control),
            Capture::Add => BindingEdit::Add(control),
        }))
    }

    /// Capture a mouse button even if the pointer is outside the panel.
    pub(super) fn mouse(&mut self, button: winit::event::MouseButton) -> Option<GraphicsAction> {
        self.assign(Control::Mouse(button))
    }

    pub(super) fn key(&mut self, key: KeyCode, mods: ModifiersState) -> Option<GraphicsAction> {
        if self.capture.is_some() {
            if key == KeyCode::Escape {
                self.stop_capture();
                return None;
            }
            return self.assign(Control::Key(key));
        }
        self.status.clear();
        match key {
            KeyCode::Escape | KeyCode::F2 => return Some(GraphicsAction::Close),
            KeyCode::Tab => return Some(GraphicsAction::GraphicsPage),
            KeyCode::ArrowUp => self.select(-1),
            KeyCode::ArrowLeft => self.select_binding(-1),
            KeyCode::ArrowDown => self.select(1),
            KeyCode::ArrowRight => self.select_binding(1),
            KeyCode::Enter | KeyCode::NumpadEnter => self.capture = Some(Capture::Replace),
            KeyCode::Insert => self.capture = Some(Capture::Add),
            KeyCode::Delete => return self.remove(),
            KeyCode::Backspace => return Some(self.edit(BindingEdit::Restore)),
            KeyCode::KeyS if mods.control_key() => return Some(GraphicsAction::SaveBindings),
            _ => {}
        }
        None
    }

    pub(super) fn click(&mut self, x: f64, y: f64) -> Option<GraphicsAction> {
        self.status.clear();
        if y < 36. {
            if x >= 271. {
                return Some(GraphicsAction::Close);
            }
            if (130. ..260.).contains(&x) {
                return Some(GraphicsAction::GraphicsPage);
            }
        } else if (43. ..76.).contains(&y) {
            if x < 52. {
                self.select(-1);
            }
            if x >= 318. {
                self.select(1);
            }
        } else if (77. ..107.).contains(&y) {
            if x < 52. {
                self.select_binding(-1);
            }
            if x >= 318. {
                self.select_binding(1);
            }
        } else if (109. ..140.).contains(&y) {
            match x {
                x if x < 125. => self.capture = Some(Capture::Replace),
                x if x < 246. => self.capture = Some(Capture::Add),
                _ => return self.remove(),
            }
        } else if (146. ..178.).contains(&y) && x < 229. {
            return Some(self.edit(BindingEdit::Restore));
        } else if (180. ..211.).contains(&y) && x < 229. {
            return Some(GraphicsAction::SaveBindings);
        }
        None
    }

    pub(super) fn panel(&self, scale: f64) -> Panel {
        let size = [WIDTH, 245].map(|s| (f64::from(s) * scale).ceil() as u32);
        let mut p = Panel {
            rgba: [25, 31, 37, 255].repeat((size[0] * size[1]) as usize),
            size,
            scale,
        };
        p.text(15., 9., 20., "Controls", ACCENT);
        p.text(147., 12., 15., "Graphics", LINK);
        p.text(281., 12., 15., "Esc  Close", LINK);
        p.text(17., 47., 21., "‹", LINK);
        p.text(57., 48., 19., CONTROLS[self.row].1, INK);
        p.text(340., 47., 21., "›", LINK);
        let label = match self.current() {
            Some(key) if self.bindings[self.row].len() > 1 => {
                p.text(17., 76., 20., "‹", LINK);
                p.text(340., 76., 20., "›", LINK);
                format!(
                    "{key}   ({} of {})",
                    self.selected + 1,
                    self.bindings[self.row].len()
                )
            }
            Some(key) => key.to_string(),
            None => "Unbound".to_string(),
        };
        p.column(57., 317., 80., 16., &label, INK);
        p.text(16., 114., 16., "Replace", LINK);
        p.text(138., 114., 16., "Add", LINK);
        p.text(260., 114., 16., "Remove", LINK);
        p.text(16., 151., 16., "Use project binding", LINK);
        p.text(16., 185., 16., "Save for next launch", LINK);
        let help = if !self.status.is_empty() {
            &self.status
        } else if self.capture.is_some() {
            "Press a key or mouse button. Esc cancels."
        } else {
            "Up/down select action   Left/right select binding"
        };
        p.column(
            16.,
            360.,
            219.,
            14.,
            help,
            if self.capture.is_some() { ACCENT } else { LINK },
        );
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_capture_and_recovery_operate_on_one_physical_binding() {
        let first = Control::Key(KeyCode::KeyI);
        let second = Control::Mouse(winit::event::MouseButton::Right);
        let mut bindings = vec![Vec::new(); CONTROLS.len()];
        bindings[0] = vec![first, second];
        let mut menu = ControlsMenu::new(bindings);
        menu.click(344., 86.);
        assert_eq!(menu.current(), Some(second));
        menu.click(35., 124.);
        assert!(menu.key(KeyCode::F11, ModifiersState::empty()).is_none());
        assert!(menu.capture.is_some());
        assert!(menu.status.contains("reserved"));
        let Some(GraphicsAction::Bind(action, BindingEdit::Replace(Some(old), next))) =
            menu.mouse(winit::event::MouseButton::Middle)
        else {
            panic!("expected a replacement")
        };
        assert_eq!(action, CONTROLS[0].0);
        assert_eq!(
            (old, next),
            (second, Control::Mouse(winit::event::MouseButton::Middle))
        );
        let mut bindings = menu.bindings.clone();
        bindings[0] = vec![first, next];
        menu.updated(bindings);
        assert_eq!(menu.current(), Some(next));
        assert!(
            matches!(menu.click(285., 124.), Some(GraphicsAction::Bind(_, BindingEdit::Remove(c))) if c == next)
        );
        menu.key(KeyCode::Insert, ModifiersState::empty());
        menu.key(KeyCode::Escape, ModifiersState::empty());
        assert!(menu.mouse(winit::event::MouseButton::Left).is_none());
        assert!(matches!(
            menu.key(KeyCode::Tab, ModifiersState::empty()),
            Some(GraphicsAction::GraphicsPage)
        ));
    }
}
