use serde::{Deserialize, Serialize};

/// Modifier key state at the time of a key event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyModifiers {
    /// `true` if Ctrl (or Cmd on macOS) is held.
    pub ctrl: bool,
    /// `true` if Shift is held.
    pub shift: bool,
    /// `true` if Alt (or Option on macOS) is held.
    pub alt: bool,
}

impl KeyModifiers {
    /// Build `KeyModifiers` from SDL2 modifier flags.
    ///
    /// # Arguments
    ///
    /// * `m` - SDL2 key-modifier bitfield.
    ///
    /// # Returns
    ///
    /// A `KeyModifiers` with the corresponding flags set.
    pub fn from_sdl2(m: sdl2::keyboard::Mod) -> Self {
        Self {
            ctrl: m.intersects(sdl2::keyboard::Mod::LCTRLMOD | sdl2::keyboard::Mod::RCTRLMOD),
            shift: m.intersects(sdl2::keyboard::Mod::LSHIFTMOD | sdl2::keyboard::Mod::RSHIFTMOD),
            alt: m.intersects(sdl2::keyboard::Mod::LALTMOD | sdl2::keyboard::Mod::RALTMOD),
        }
    }
}
