//! Translate the project's physical keyboard names at the window boundary.
use anyhow::Result;
use std::collections::BTreeSet;
use voxel_scene::input::{Action, ActionInput, Bindings};
use winit::keyboard::KeyCode;

/// X11 can report the first auto-repeat after focus restoration as an
/// ordinary key-down. Suppress the entire restored hold until physical key-up.
pub(super) fn restored_press(keys: &mut BTreeSet<KeyCode>, key: KeyCode, synthetic: bool) -> bool {
    if synthetic {
        keys.insert(key);
    }
    keys.contains(&key)
}

pub fn gameplay_bindings(settings: &Bindings) -> Result<ActionInput<KeyCode>> {
    use serde::de::value::StrDeserializer;
    use serde::Deserialize;
    settings.resolve(|name| {
        let key = KeyCode::deserialize(StrDeserializer::<serde::de::value::Error>::new(name))
            .map_err(|_| anyhow::anyhow!("unknown physical key {name:?}"))?;
        anyhow::ensure!(
            !matches!(key, KeyCode::Tab | KeyCode::Escape | KeyCode::F11),
            "{name} is reserved for the viewer"
        );
        Ok(key)
    })
}

pub(super) fn control_labels(input: &ActionInput<KeyCode>) -> String {
    let controls = [
        (Action::MoveForward, "forward"),
        (Action::MoveBackward, "backward"),
        (Action::MoveLeft, "left"),
        (Action::MoveRight, "right"),
        (Action::FlyUp, "fly up"),
        (Action::FlyDown, "fly down"),
        (Action::ToggleWalk, "toggle walk"),
        (Action::Jump, "jump"),
        (Action::Fast, "fast"),
        (Action::Slow, "slow"),
    ];
    controls
        .iter()
        .map(|&(action, label)| {
            let keys = input
                .keys_for(action)
                .map(|key| format!("{key:?}"))
                .collect::<Vec<_>>()
                .join(" or ");
            format!(
                "{label} {}",
                if keys.is_empty() { "unbound" } else { &keys }
            )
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
    fn defaults_and_project_overrides_resolve_to_real_physical_keys() {
        let mut project = Bindings::default();
        let defaults = gameplay_bindings(&project).unwrap();
        assert_eq!(
            defaults.keys_for(Action::MoveForward).collect::<Vec<_>>(),
            [KeyCode::KeyW]
        );
        assert_eq!(
            defaults.keys_for(Action::ToggleWalk).collect::<Vec<_>>(),
            [KeyCode::F6]
        );

        project
            .0
            .insert(Action::MoveForward, vec!["KeyI".into(), "ArrowUp".into()]);
        project.0.insert(Action::FlyDown, vec![]);
        let mut custom = gameplay_bindings(&project).unwrap();
        assert!(custom.press(KeyCode::KeyW, false).is_none());
        assert!(custom
            .press(KeyCode::KeyI, false)
            .unwrap()
            .contains(Action::MoveForward));
        assert!(!custom
            .press(KeyCode::ArrowUp, false)
            .unwrap()
            .contains(Action::MoveForward));
        custom.release(KeyCode::KeyI);
        assert!(custom.held(Action::MoveForward));
        assert!(control_labels(&custom).contains("fly down unbound"));

        for bad in ["KeyDoesNotExist", "Tab", "F11", "Escape"] {
            project.0.insert(Action::Jump, vec![bad.into()]);
            let error = format!("{:#}", gameplay_bindings(&project).err().unwrap());
            assert!(error.contains(bad) && error.contains("Jump"), "{error}");
        }
    }
}
