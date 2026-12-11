//! Project-authored gameplay actions. The host translates physical key names
//! once. The held state and key transitions are independent of the window API.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    MoveForward,
    MoveBackward,
    MoveLeft,
    MoveRight,
    FlyUp,
    FlyDown,
    Fast,
    Slow,
    Jump,
    ToggleWalk,
}

impl Action {
    const DEFAULTS: [(Self, &'static str); 10] = [
        (Self::MoveForward, "KeyW"),
        (Self::MoveBackward, "KeyS"),
        (Self::MoveLeft, "KeyA"),
        (Self::MoveRight, "KeyD"),
        (Self::FlyUp, "Space"),
        (Self::FlyDown, "KeyC"),
        (Self::Fast, "ShiftLeft"),
        (Self::Slow, "ControlLeft"),
        (Self::Jump, "Space"),
        (Self::ToggleWalk, "F6"),
    ];

    fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// Only specified actions override the defaults. An empty list unbinds one.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Bindings(pub BTreeMap<Action, Vec<String>>);

impl Bindings {
    pub fn resolve<K: Ord + Copy>(
        &self,
        mut key: impl FnMut(&str) -> Result<K>,
    ) -> Result<ActionInput<K>> {
        let mut input = ActionInput {
            bindings: BTreeMap::new(),
            held: BTreeSet::new(),
            active: Actions(0),
        };
        for (action, default) in Action::DEFAULTS {
            let mut bind = |name: &str| -> Result<()> {
                let code = key(name).with_context(|| format!("binding {action:?} to {name:?}"))?;
                input.bindings.entry(code).or_default().0 |= action.bit();
                Ok(())
            };
            if let Some(names) = self.0.get(&action) {
                for name in names {
                    bind(name)?;
                }
            } else {
                bind(default)?;
            }
        }
        Ok(input)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Actions(u16);

impl Actions {
    pub fn contains(self, action: Action) -> bool {
        self.0 & action.bit() != 0
    }
}

/// A physical press can activate several actions. Alternate keys keep an
/// action held until its last physical key is released.
#[derive(Clone)]
pub struct ActionInput<K> {
    bindings: BTreeMap<K, Actions>,
    held: BTreeSet<K>,
    active: Actions,
}

impl<K: Ord + Copy> ActionInput<K> {
    pub fn held(&self, action: Action) -> bool {
        self.active.contains(action)
    }

    pub fn keys_for(&self, action: Action) -> impl Iterator<Item = K> + '_ {
        self.bindings
            .iter()
            .filter(move |(_, set)| set.contains(action))
            .map(|(key, _)| *key)
    }

    /// None leaves the key available to the host's other commands. For a
    /// bound key, return only actions that transitioned from up to down.
    pub fn press(&mut self, key: K, repeat: bool) -> Option<Actions> {
        let actions = *self.bindings.get(&key)?;
        if repeat || !self.held.insert(key) {
            return Some(Actions::default());
        }
        let pressed = Actions(actions.0 & !self.active.0);
        self.active.0 |= actions.0;
        Some(pressed)
    }

    pub fn release(&mut self, key: K) {
        if self.held.remove(&key) {
            self.refresh();
        }
    }

    /// Release one device's buttons when its capture ends. Other held devices
    /// keep driving shared actions.
    pub fn release_where(&mut self, release: impl Fn(K) -> bool) {
        self.held.retain(|key| !release(*key));
        self.refresh();
    }

    /// Replace one action's physical keys at runtime. Retain other held
    /// controls, and produce no synthetic press edges when the mapping changes.
    pub fn rebind(&mut self, action: Action, keys: impl IntoIterator<Item = K>) {
        self.bindings.retain(|_, set| {
            set.0 &= !action.bit();
            set.0 != 0
        });
        for key in keys {
            self.bindings.entry(key).or_default().0 |= action.bit();
        }
        self.held.retain(|key| self.bindings.contains_key(key));
        self.refresh();
    }

    fn refresh(&mut self) {
        self.active = Actions(
            self.held
                .iter()
                .fold(0, |mask, key| mask | self.bindings[key].0),
        );
    }

    pub fn clear(&mut self) {
        self.held.clear();
        self.active = Actions::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternate_keys_repeat_and_focus_reset_keep_each_action_edge_exact() {
        let b: Bindings =
            ron::from_str(r#"{jump: ["Space", "KeyJ"], fly_down: [], fast: ["KeyJ"]}"#).unwrap();
        let decode = |name: &str| {
            Ok(match name {
                "Space" => 1,
                "KeyJ" => 2,
                "KeyW" => 3,
                _ => 4,
            })
        };
        let mut input = b.resolve(decode).unwrap();
        assert!(input.keys_for(Action::FlyDown).next().is_none());
        let space = input.press(1, false).unwrap();
        assert!(space.contains(Action::Jump) && space.contains(Action::FlyUp));
        assert!(!input.press(2, false).unwrap().contains(Action::Jump));
        assert!(input.held(Action::Fast));
        input.release(1);
        assert!(input.held(Action::Jump));
        assert!(!input.held(Action::FlyUp));
        assert!(!input.press(2, true).unwrap().contains(Action::Jump));
        input.clear();
        assert!(!input.held(Action::Jump));
        assert!(!input.press(2, true).unwrap().contains(Action::Jump));
        assert!(!input.held(Action::Fast));
        input.release(2);
        assert!(input.press(2, false).unwrap().contains(Action::Jump));
        assert!(input.press(10, false).is_none());
        assert!(input.press(3, false).unwrap().contains(Action::MoveForward));
        input.rebind(Action::Jump, [1, 5]);
        assert!(!input.held(Action::Jump));
        assert!(input.held(Action::Fast) && input.held(Action::MoveForward));
        assert!(input.press(5, false).unwrap().contains(Action::Jump));
    }
}
