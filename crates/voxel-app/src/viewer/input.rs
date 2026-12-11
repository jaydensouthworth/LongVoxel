//! Translate the project's physical controls at the window boundary.
use super::gamepad::PadControl;
use anyhow::{bail, Context, Result};
use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;
use voxel_scene::input::{Action, ActionInput, Bindings};
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

/// X11 can report the first auto-repeat after focus restoration as an
/// ordinary key-down. Suppress the entire restored hold until physical key-up.
pub(super) fn restored_press(keys: &mut BTreeSet<KeyCode>, key: KeyCode, synthetic: bool) -> bool {
    if synthetic {
        keys.insert(key);
    }
    keys.contains(&key)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Control {
    Key(KeyCode),
    Mouse(MouseButton),
    Pad(PadControl),
}

impl fmt::Display for Control {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pad(control) => write!(f, "Pad{control:?}"),
            Self::Key(code) => write!(f, "{code:?}"),
            Self::Mouse(MouseButton::Other(n)) => write!(f, "MouseOther{n}"),
            Self::Mouse(button) => write!(f, "Mouse{button:?}"),
        }
    }
}

impl Control {
    fn parse(name: &str) -> Result<Self> {
        use serde::de::value::StrDeserializer;
        use serde::Deserialize;
        if let Some(pad) = name.strip_prefix("Pad") {
            let control =
                PadControl::deserialize(StrDeserializer::<serde::de::value::Error>::new(pad))
                    .map_err(|_| anyhow::anyhow!("unknown gamepad control {name:?}"))?;
            return Ok(Self::Pad(control));
        }
        if let Some(mouse) = name.strip_prefix("Mouse") {
            let button = match mouse {
                "Left" => MouseButton::Left,
                "Right" => MouseButton::Right,
                "Middle" => MouseButton::Middle,
                "Back" => MouseButton::Back,
                "Forward" => MouseButton::Forward,
                other => MouseButton::Other(
                    other
                        .strip_prefix("Other")
                        .and_then(|n| n.parse().ok())
                        .with_context(|| format!("unknown mouse button {name:?}"))?,
                ),
            };
            return Ok(Self::Mouse(button));
        }
        let code = KeyCode::deserialize(StrDeserializer::<serde::de::value::Error>::new(name))
            .map_err(|_| anyhow::anyhow!("unknown physical key {name:?}"))?;
        let control = Self::Key(code);
        control.check_bindable()?;
        Ok(control)
    }

    pub fn check_bindable(self) -> Result<()> {
        if matches!(
            self,
            Self::Key(KeyCode::Tab | KeyCode::Escape | KeyCode::F11)
        ) {
            bail!("{self} is reserved for the viewer");
        }
        Ok(())
    }
}

pub(super) const CONTROLS: [(Action, &str); 14] = [
    (Action::MoveForward, "Move forward"),
    (Action::MoveBackward, "Move backward"),
    (Action::MoveLeft, "Move left"),
    (Action::MoveRight, "Move right"),
    (Action::FlyUp, "Fly up"),
    (Action::FlyDown, "Fly down"),
    (Action::ToggleWalk, "Toggle walk"),
    (Action::Jump, "Jump"),
    (Action::Fast, "Fast"),
    (Action::Slow, "Slow"),
    (Action::LookLeft, "Look left"),
    (Action::LookRight, "Look right"),
    (Action::LookUp, "Look up"),
    (Action::LookDown, "Look down"),
];

pub(super) enum BindingEdit {
    Replace(Option<Control>, Control),
    Add(Control),
    Remove(Control),
    Restore,
}

pub struct GameplayInput {
    pub state: ActionInput<Control>,
    project: ActionInput<Control>,
    player: Bindings,
    path: Option<PathBuf>,
}

pub fn gameplay_bindings(
    settings: &Bindings,
    path: Option<PathBuf>,
    use_player: bool,
) -> Result<GameplayInput> {
    let project = settings.resolve(Control::parse)?;
    let mut input = GameplayInput {
        state: project.clone(),
        project,
        player: Bindings::default(),
        path,
    };
    if use_player {
        if let Err(error) = input.load_overrides() {
            log::warn!("ignoring saved controls: {error:#}");
        }
    }
    Ok(input)
}

impl GameplayInput {
    fn load_overrides(&mut self) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).with_context(|| path.display().to_string()),
        };
        let overrides: Bindings =
            ron::de::from_bytes(&bytes).with_context(|| path.display().to_string())?;
        let mut combined = self.project.clone();
        for (action, names) in &overrides.0 {
            let keys = names
                .iter()
                .map(|name| Control::parse(name))
                .collect::<Result<Vec<_>>>()
                .with_context(|| format!("binding {action:?} in {}", path.display()))?;
            combined.rebind(*action, keys);
        }
        self.state = combined;
        self.player = overrides;
        Ok(())
    }

    pub(super) fn bindings(&self) -> Vec<Vec<Control>> {
        CONTROLS
            .iter()
            .map(|&(action, _)| self.state.keys_for(action).collect())
            .collect()
    }

    pub(super) fn edit(&mut self, action: Action, edit: BindingEdit) -> Result<()> {
        let mut keys: Vec<_> = self.state.keys_for(action).collect();
        match edit {
            BindingEdit::Replace(old, key) => {
                key.check_bindable()?;
                keys.retain(|value| Some(*value) != old);
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            BindingEdit::Add(key) => {
                key.check_bindable()?;
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            BindingEdit::Remove(key) => keys.retain(|value| *value != key),
            BindingEdit::Restore => {
                self.player.0.remove(&action);
                self.state.rebind(action, self.project.keys_for(action));
                return Ok(());
            }
        }
        self.player
            .0
            .insert(action, keys.iter().map(ToString::to_string).collect());
        self.state.rebind(action, keys);
        Ok(())
    }

    pub(super) fn save(&self) -> Result<()> {
        let path = self
            .path
            .as_ref()
            .context("No user configuration directory")?;
        std::fs::create_dir_all(
            path.parent()
                .context("input preferences need a directory")?,
        )?;
        let text = ron::ser::to_string_pretty(&self.player, Default::default())?;
        voxel_scene::write::write_file(path, &(text + "\n"))?;
        log::info!("saved control preferences to {}", path.display());
        Ok(())
    }
}

pub(super) fn control_labels(input: &GameplayInput) -> String {
    CONTROLS
        .iter()
        .map(|&(action, label)| {
            let keys: Vec<_> = input
                .state
                .keys_for(action)
                .map(|key| key.to_string())
                .collect();
            let text = if keys.is_empty() {
                "Unbound".into()
            } else {
                keys.join(" or ")
            };
            format!("{} {}", label.to_lowercase(), text)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restored_hold_stays_inactive_through_an_unmarked_repeat() {
        let mut restored = BTreeSet::new();
        assert!(restored_press(&mut restored, KeyCode::KeyI, true));
        assert!(restored_press(&mut restored, KeyCode::KeyI, false));
        assert!(!restored_press(&mut restored, KeyCode::KeyW, false));
        restored.remove(&KeyCode::KeyI);
        assert!(!restored_press(&mut restored, KeyCode::KeyI, false));
    }

    #[test]
    fn saved_button_overrides_preserve_alternates_and_follow_project_resets() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("lv-game-controls-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("preferences/controls.ron");
        let w = Control::Key(KeyCode::KeyW);
        let i = Control::Key(KeyCode::KeyI);
        let right = Control::Mouse(MouseButton::Right);
        let side = Control::Mouse(MouseButton::Other(17));
        let stick = Control::Pad(PadControl::RightStickUp);
        let project: Bindings = ron::from_str(r#"{move_forward: ["KeyI", "MouseRight"]}"#)?;
        let mut input = gameplay_bindings(&project, Some(path.clone()), true)?;
        input.edit(Action::MoveForward, BindingEdit::Replace(Some(i), w))?;
        input.edit(Action::MoveForward, BindingEdit::Add(side))?;
        input.edit(Action::MoveForward, BindingEdit::Add(stick))?;
        input.edit(
            Action::FlyUp,
            BindingEdit::Remove(Control::Key(KeyCode::Space)),
        )?;
        assert!(input
            .edit(Action::Jump, BindingEdit::Add(Control::Key(KeyCode::Tab)))
            .is_err());
        input.save()?;
        let mut saved = gameplay_bindings(&project, Some(path.clone()), true)?;
        assert_eq!(
            saved
                .state
                .keys_for(Action::MoveForward)
                .collect::<Vec<_>>(),
            [w, right, side, stick]
        );
        assert_eq!(
            saved.state.keys_for(Action::FlyUp).collect::<Vec<_>>(),
            [Control::Pad(PadControl::South)]
        );
        assert!(saved
            .state
            .press(right, false)
            .unwrap()
            .contains(Action::MoveForward));
        assert!(!saved
            .state
            .press(w, false)
            .unwrap()
            .contains(Action::MoveForward));
        saved
            .state
            .release_where(|c| matches!(c, Control::Mouse(_)));
        assert!(saved.state.held(Action::MoveForward));
        saved.state.release(w);
        assert!(!saved.state.held(Action::MoveForward));
        assert!(saved
            .state
            .set_strength(stick, 0.4)
            .unwrap()
            .contains(Action::MoveForward));
        assert_eq!(saved.state.strength(Action::MoveForward), 0.4);
        saved.state.release_where(|c| matches!(c, Control::Pad(_)));
        assert!(!saved.state.held(Action::MoveForward));
        saved.edit(Action::MoveForward, BindingEdit::Restore)?;
        saved.save()?;
        let bytes = std::fs::read(&path)?;
        let overrides: Bindings = ron::de::from_bytes(&bytes)?;
        assert!(!overrides.0.contains_key(&Action::MoveForward));
        assert_eq!(
            saved
                .state
                .keys_for(Action::MoveForward)
                .collect::<Vec<_>>(),
            [i, right]
        );
        let benchmark = gameplay_bindings(&project, Some(path.clone()), false)?;
        assert_eq!(benchmark.state.keys_for(Action::FlyUp).count(), 2);
        std::fs::write(&path, r#"{jump:["MouseOther999999"]}"#)?;
        let recovered = gameplay_bindings(&project, Some(path), true)?;
        assert_eq!(
            recovered.state.keys_for(Action::Jump).collect::<Vec<_>>(),
            [
                Control::Key(KeyCode::Space),
                Control::Pad(PadControl::South)
            ]
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn defaults_and_project_overrides_resolve_to_real_physical_keys() {
        let mut project = Bindings::default();
        let defaults = gameplay_bindings(&project, None, true).unwrap();
        assert_eq!(
            defaults
                .state
                .keys_for(Action::MoveForward)
                .collect::<Vec<_>>(),
            [
                Control::Key(KeyCode::KeyW),
                Control::Pad(PadControl::LeftStickUp)
            ]
        );
        assert_eq!(
            defaults
                .state
                .keys_for(Action::ToggleWalk)
                .collect::<Vec<_>>(),
            [Control::Key(KeyCode::F6), Control::Pad(PadControl::Start)]
        );

        project
            .0
            .insert(Action::MoveForward, vec!["KeyI".into(), "ArrowUp".into()]);
        project.0.insert(Action::FlyDown, vec![]);
        let mut custom = gameplay_bindings(&project, None, true).unwrap();
        assert!(custom
            .state
            .press(Control::Key(KeyCode::KeyW), false)
            .is_none());
        assert!(custom
            .state
            .press(Control::Key(KeyCode::KeyI), false)
            .unwrap()
            .contains(Action::MoveForward));
        assert!(!custom
            .state
            .press(Control::Key(KeyCode::ArrowUp), false)
            .unwrap()
            .contains(Action::MoveForward));
        custom.state.release(Control::Key(KeyCode::KeyI));
        assert!(custom.state.held(Action::MoveForward));
        assert!(control_labels(&custom).contains("fly down Unbound"));

        for bad in ["KeyDoesNotExist", "PadDoesNotExist", "Tab", "F11", "Escape"] {
            project.0.insert(Action::Jump, vec![bad.into()]);
            let error = format!(
                "{:#}",
                gameplay_bindings(&project, None, true).err().unwrap()
            );
            assert!(error.contains(bad) && error.contains("Jump"), "{error}");
        }
    }
}
