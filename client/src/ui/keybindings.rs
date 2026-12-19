use std::fmt;

use sdl2::keyboard::Keycode;
use serde::{Deserialize, Serialize};

use crate::ui::keymodifiers::KeyModifiers;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeybindAction {
    /// Open / close the skills panel.
    ToggleSkills,
    /// Open / close the inventory panel.
    ToggleInventory,
    /// Open / close the minimap.
    ToggleMinimap,
    /// Open / close the journal panel.
    ToggleJournal,
    /// Open / close the talents panel.
    ToggleTalents,
}

impl KeybindAction {
    /// All defined actions, in display order.
    pub const ALL: &'static [KeybindAction] = &[
        KeybindAction::ToggleSkills,
        KeybindAction::ToggleInventory,
        KeybindAction::ToggleMinimap,
        KeybindAction::ToggleJournal,
        KeybindAction::ToggleTalents,
    ];

    /// Human-readable label for this action.
    ///
    /// # Returns
    ///
    /// * Value returned by `label`.
    pub fn label(self) -> &'static str {
        match self {
            KeybindAction::ToggleSkills => "Toggle Skills Panel",
            KeybindAction::ToggleInventory => "Toggle Inventory Panel",
            KeybindAction::ToggleMinimap => "Toggle Minimap",
            KeybindAction::ToggleJournal => "Toggle Journal Panel",
            KeybindAction::ToggleTalents => "Toggle Talents Panel",
        }
    }
}

/// A keyboard combination: one primary key plus optional modifier flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBinding {
    /// SDL2 keycode stored as `i32` for JSON serialisation stability.
    pub keycode: i32,
    /// Modifier flags that must be held.
    pub modifiers: KeyModifiers,
}

impl KeyBinding {
    /// Create a new binding from an SDL2 `Keycode` and modifier state.
    ///
    /// # Arguments
    ///
    /// * `keycode` - The SDL2 key.
    /// * `modifiers` - Required modifier state.
    ///
    /// # Returns
    ///
    /// A new `KeyBinding`.
    pub fn new(keycode: Keycode, modifiers: KeyModifiers) -> Self {
        Self {
            keycode: i32::from(keycode),
            modifiers,
        }
    }

    /// Returns the SDL2 `Keycode`, if the stored value is still valid.
    ///
    /// # Returns
    ///
    /// * `Some` value when `sdl_keycode` produces one, otherwise `None`.
    pub fn sdl_keycode(self) -> Option<Keycode> {
        Keycode::from_i32(self.keycode)
    }

    /// Returns `true` if `keycode` and `modifiers` match this binding.
    ///
    /// # Arguments
    ///
    /// * `keycode` - The pressed key.
    /// * `modifiers` - Current modifier state.
    ///
    /// # Returns
    ///
    /// * `true` when `matches` succeeds or the condition is met, otherwise `false`.
    pub fn matches(self, keycode: Keycode, modifiers: KeyModifiers) -> bool {
        self.keycode == i32::from(keycode) && self.modifiers == modifiers
    }
}

impl fmt::Display for KeyBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.modifiers.ctrl {
            write!(f, "Ctrl+")?;
        }
        if self.modifiers.alt {
            write!(f, "Alt+")?;
        }
        if self.modifiers.shift {
            write!(f, "Shift+")?;
        }
        // Avoid calling SDL_GetKeyName here: on Linux it requires SDL to be
        // initialised and returns garbage in unit-test contexts.  For printable
        // ASCII keys we can derive a user-friendly name directly from the
        // keycode value.  Letter keys are stored as lowercase ASCII (97-122),
        // so we uppercase them; other printable chars (digits, punctuation)
        // are shown as-is.  Only non-printable / non-ASCII keys (F-keys,
        // arrows, etc.) fall back to the SDL runtime call, which is fine
        // because those are only reachable from a running game with SDL init.
        if let Some(kc) = Keycode::from_i32(self.keycode) {
            let raw = i32::from(kc);
            if (32..=126).contains(&raw) {
                let ch = char::from(raw as u8);
                write!(f, "{}", ch.to_ascii_uppercase())
            } else {
                write!(f, "{}", kc.name())
            }
        } else {
            write!(f, "???")
        }
    }
}

/// A complete set of keyboard bindings mapping [`GameAction`]s to
/// [`KeyBinding`]s.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KeyBindings {
    /// One entry per bindable action.
    entries: Vec<(KeybindAction, KeyBinding)>,
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            entries: vec![
                (
                    KeybindAction::ToggleSkills,
                    KeyBinding::new(Keycode::S, KeyModifiers::default()),
                ),
                (
                    KeybindAction::ToggleInventory,
                    KeyBinding::new(Keycode::I, KeyModifiers::default()),
                ), // Journal, Talents, Map
                (
                    KeybindAction::ToggleMinimap,
                    KeyBinding::new(Keycode::M, KeyModifiers::default()),
                ),
                (
                    KeybindAction::ToggleJournal,
                    KeyBinding::new(Keycode::J, KeyModifiers::default()),
                ),
                (
                    KeybindAction::ToggleTalents,
                    KeyBinding::new(Keycode::T, KeyModifiers::default()),
                ),
            ],
        }
    }
}

impl KeyBindings {
    /// Look up which action (if any) is bound to the given key + modifiers.
    ///
    /// # Arguments
    ///
    /// * `keycode` - The pressed key.
    /// * `modifiers` - Current modifier state.
    ///
    /// # Returns
    ///
    /// The matching `GameAction`, or `None`.
    pub fn action_for_key(
        &self,
        keycode: Keycode,
        modifiers: KeyModifiers,
    ) -> Option<KeybindAction> {
        self.entries
            .iter()
            .find(|(_, kb)| kb.matches(keycode, modifiers))
            .map(|(action, _)| *action)
    }

    /// Returns the current binding for `action`, if one exists.
    ///
    /// # Arguments
    ///
    /// * `action` - The action to look up.
    ///
    /// # Returns
    ///
    /// The binding, or `None` if unbound.
    pub fn binding_for(&self, action: KeybindAction) -> Option<KeyBinding> {
        self.entries
            .iter()
            .find(|(a, _)| *a == action)
            .map(|(_, kb)| *kb)
    }

    /// Sets (or inserts) the binding for `action`.
    ///
    /// # Arguments
    ///
    /// * `action` - The action to bind.
    /// * `binding` - The new key combination.
    pub fn set_binding(&mut self, action: KeybindAction, binding: KeyBinding) {
        if let Some(entry) = self.entries.iter_mut().find(|(a, _)| *a == action) {
            entry.1 = binding;
        } else {
            self.entries.push((action, binding));
        }
    }

    /// Returns a slice of all `(action, binding)` pairs.
    pub fn entries(&self) -> &[(KeybindAction, KeyBinding)] {
        &self.entries
    }
}

mod tests {
    use sdl2::keyboard::Keycode;

    use crate::ui::{
        keybindings::{KeyBinding, KeyBindings, KeybindAction},
        keymodifiers::KeyModifiers,
    };

    #[test]
    fn keybindings_default_has_two_entries() {
        let kb = KeyBindings::default();
        assert_eq!(kb.entries().len(), 5);
    }

    #[test]
    fn keybindings_action_for_key_found() {
        let kb = KeyBindings::default();
        assert_eq!(
            kb.action_for_key(Keycode::S, KeyModifiers::default()),
            Some(KeybindAction::ToggleSkills),
        );
    }

    #[test]
    fn keybindings_action_for_key_not_found() {
        let kb = KeyBindings::default();
        assert_eq!(kb.action_for_key(Keycode::Z, KeyModifiers::default()), None);
    }

    #[test]
    fn keybindings_set_binding_update() {
        let mut kb = KeyBindings::default();
        let new_binding = KeyBinding::new(
            Keycode::K,
            KeyModifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        );
        kb.set_binding(KeybindAction::ToggleSkills, new_binding);
        assert_eq!(
            kb.binding_for(KeybindAction::ToggleSkills),
            Some(new_binding)
        );
        // Old key should no longer match.
        assert_eq!(kb.action_for_key(Keycode::S, KeyModifiers::default()), None);
    }

    #[test]
    fn keybindings_serde_roundtrip() {
        let kb = KeyBindings::default();
        let json = serde_json::to_string(&kb).unwrap();
        let kb2: KeyBindings = serde_json::from_str(&json).unwrap();
        assert_eq!(kb.entries().len(), kb2.entries().len());
        for (a, b) in kb.entries().iter().zip(kb2.entries().iter()) {
            assert_eq!(a.0, b.0);
            assert_eq!(a.1, b.1);
        }
    }
}
