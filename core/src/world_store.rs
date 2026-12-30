//! Shared Valkey key constants for world-level runtime entities.
//!
//! Centralises keys that do not belong to a dedicated patch/template store
//! (`game:global`, `game:effect:*`, `game:depot_tabs`) so the server, API, and
//! tooling agree on exact key names.

/// Valkey key holding the bincode-encoded [`crate::types::Global`] state.
pub const GLOBALS_KEY: &str = "game:global";

/// Valkey key prefix for individual world effect slots (`game:effect:{idx}`).
pub const EFFECT_KEY_PREFIX: &str = "game:effect:";

/// Valkey key holding per-character extra bank depot tabs (Tabs 2..=7).
pub const DEPOT_TABS_KEY: &str = "game:depot_tabs";

/// Build the Valkey key for a single world effect slot.
///
/// # Arguments
///
/// * `index` - Zero-based effect slot index.
///
/// # Returns
///
/// * The formatted key (e.g. `"game:effect:12"`).
pub fn effect_key(index: usize) -> String {
    format!("{EFFECT_KEY_PREFIX}{index}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_key_formats_index() {
        assert_eq!(effect_key(0), "game:effect:0");
        assert_eq!(effect_key(4095), "game:effect:4095");
    }
}
