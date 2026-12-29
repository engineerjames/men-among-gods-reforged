//! Shared Bank Depot multi-tab constants, storage types, and protocol actions.
//!
//! Tab 0 (displayed as Tab 1) is always unlocked and stored in
//! [`crate::types::Character::depot`] for backwards compatibility. Tabs 1..=6
//! (displayed as Tabs 2..=7) are sequentially unlocked with gold and persisted
//! in [`DepotExtraTabs`].

use bincode::{Decode, Encode};

/// Number of item slots in a single bank depot tab.
pub const DEPOT_SLOTS_PER_TAB: usize = 62;

/// Total number of bank depot tabs (Tab 1 free + 6 unlockable tabs).
pub const DEPOT_TAB_COUNT: usize = 7;

/// Number of extra unlockable depot tabs beyond the free initial tab.
pub const DEPOT_EXTRA_TAB_COUNT: usize = DEPOT_TAB_COUNT - 1;

/// Unlock cost (in silver; `1g = 100` silver) for each extra tab (`1..=6`),
/// unlocked sequentially: 1g, 5g, 10g, 100g, 1,000g, 10,000g.
pub const DEPOT_TAB_UNLOCK_COSTS_SILVER: [i32; DEPOT_EXTRA_TAB_COUNT] = [
    100,       // Tab 2: 1g
    500,       // Tab 3: 5g
    1_000,     // Tab 4: 10g
    10_000,    // Tab 5: 100g
    100_000,   // Tab 6: 1,000g
    1_000_000, // Tab 7: 10,000g
];

/// Persistent extra depot storage for one character (Tabs 2..=7).
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct DepotExtraTabs {
    /// Number of extra tabs unlocked beyond the free Tab 1 (`0..=6`).
    /// Total unlocked tabs = `1 + unlocked_extra`.
    pub unlocked_extra: u8,
    /// Item IDs for Tabs 2..=7 (`tabs[0]` is Tab 2, `tabs[5]` is Tab 7).
    pub tabs: [[u32; DEPOT_SLOTS_PER_TAB]; DEPOT_EXTRA_TAB_COUNT],
}

impl Default for DepotExtraTabs {
    fn default() -> Self {
        Self {
            unlocked_extra: 0,
            tabs: [[0; DEPOT_SLOTS_PER_TAB]; DEPOT_EXTRA_TAB_COUNT],
        }
    }
}

impl DepotExtraTabs {
    /// Total number of unlocked depot tabs (`1..=DEPOT_TAB_COUNT`).
    ///
    /// # Returns
    ///
    /// * Unlocked tab count, clamped to `1..=DEPOT_TAB_COUNT`.
    pub fn total_unlocked(&self) -> u8 {
        1 + self.unlocked_extra.min(DEPOT_EXTRA_TAB_COUNT as u8)
    }

    /// Returns `true` when no extra tabs are unlocked and all extra slots are empty.
    ///
    /// # Returns
    ///
    /// * `true` if this record holds no non-default state and can be omitted.
    pub fn is_empty(&self) -> bool {
        self.unlocked_extra == 0
            && self
                .tabs
                .iter()
                .all(|tab| tab.iter().all(|&item_id| item_id == 0))
    }
}

/// Sub-action code carried by [`crate::client_commands::ClientCommandType::CmdDepotAction`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DepotActionKind {
    /// Switch the player's active depot tab to `tab` (`0..unlocked_tabs`).
    SelectTab = 0,
    /// Unlock the next sequential depot tab (`tab` must equal current `unlocked_tabs`).
    UnlockTab = 1,
    /// Merge stacks and sort all items in `tab` using inventory sort order.
    SortTab = 2,
}

impl DepotActionKind {
    /// Decode a wire byte into a [`DepotActionKind`].
    ///
    /// # Arguments
    ///
    /// * `value` - Raw action byte from a `CmdDepotAction` packet.
    ///
    /// # Returns
    ///
    /// * The matching action kind, or `None` for unknown values.
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::SelectTab),
            1 => Some(Self::UnlockTab),
            2 => Some(Self::SortTab),
            _ => None,
        }
    }
}

/// Returns the unlock cost in silver for a 0-based tab index (`1..=6`),
/// or `None` for Tab 0 (free) or out-of-range indices.
///
/// # Arguments
///
/// * `tab_index` - 0-based depot tab index.
///
/// # Returns
///
/// * `Some(cost_in_silver)` for purchasable tabs `1..=6`, `None` otherwise.
pub const fn tab_unlock_cost_silver(tab_index: u8) -> Option<i32> {
    if tab_index == 0 || tab_index as usize >= DEPOT_TAB_COUNT {
        None
    } else {
        Some(DEPOT_TAB_UNLOCK_COSTS_SILVER[tab_index as usize - 1])
    }
}

/// Returns the unlock cost in silver for the next sequential tab given the
/// character's current `unlocked_tabs` (`1..=7`), or `None` when all tabs
/// are unlocked.
///
/// # Arguments
///
/// * `unlocked_tabs` - Number of currently unlocked tabs (`1..=7`).
///
/// # Returns
///
/// * `Some(cost_in_silver)` for the next locked tab, or `None` if maxed.
pub const fn next_tab_unlock_cost_silver(unlocked_tabs: u8) -> Option<i32> {
    if unlocked_tabs == 0 || unlocked_tabs as usize >= DEPOT_TAB_COUNT {
        None
    } else {
        Some(DEPOT_TAB_UNLOCK_COSTS_SILVER[unlocked_tabs as usize - 1])
    }
}

/// Formats an unlock cost (in silver) as a compact tab-button label
/// (e.g. `"+1g"`, `"+5g"`, `"+10g"`, `"+100g"`, `"+1k"`, `"+10k"`).
///
/// # Arguments
///
/// * `silver` - Cost in silver (`100` = 1g).
///
/// # Returns
///
/// * Compact string suitable for a narrow tab button.
pub fn format_tab_cost_short(silver: i32) -> String {
    let gold = silver / 100;
    if gold >= 1_000 && gold % 1_000 == 0 {
        format!("+{}k", gold / 1_000)
    } else {
        format!("+{gold}g")
    }
}

/// Formats an unlock cost (in silver) as a full readable gold label with
/// comma grouping (e.g. `"1g"`, `"1,000g"`, `"10,000g"`).
///
/// # Arguments
///
/// * `silver` - Cost in silver (`100` = 1g).
///
/// # Returns
///
/// * Human-readable gold string.
pub fn format_gold_with_commas(silver: i32) -> String {
    let gold = silver.max(0) / 100;
    let digits = gold.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (i, ch) in digits.chars().enumerate() {
        let rem = digits.len() - i;
        if i > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out.push('g');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlock_costs_match_progression() {
        assert_eq!(tab_unlock_cost_silver(0), None);
        assert_eq!(tab_unlock_cost_silver(1), Some(100));
        assert_eq!(tab_unlock_cost_silver(2), Some(500));
        assert_eq!(tab_unlock_cost_silver(3), Some(1_000));
        assert_eq!(tab_unlock_cost_silver(4), Some(10_000));
        assert_eq!(tab_unlock_cost_silver(5), Some(100_000));
        assert_eq!(tab_unlock_cost_silver(6), Some(1_000_000));
        assert_eq!(tab_unlock_cost_silver(7), None);

        assert_eq!(next_tab_unlock_cost_silver(1), Some(100));
        assert_eq!(next_tab_unlock_cost_silver(6), Some(1_000_000));
        assert_eq!(next_tab_unlock_cost_silver(7), None);
    }

    #[test]
    fn format_helpers_produce_expected_labels() {
        assert_eq!(format_tab_cost_short(100), "+1g");
        assert_eq!(format_tab_cost_short(500), "+5g");
        assert_eq!(format_tab_cost_short(1_000), "+10g");
        assert_eq!(format_tab_cost_short(10_000), "+100g");
        assert_eq!(format_tab_cost_short(100_000), "+1k");
        assert_eq!(format_tab_cost_short(1_000_000), "+10k");

        assert_eq!(format_gold_with_commas(100), "1g");
        assert_eq!(format_gold_with_commas(10_000), "100g");
        assert_eq!(format_gold_with_commas(100_000), "1,000g");
        assert_eq!(format_gold_with_commas(1_000_000), "10,000g");
    }

    #[test]
    fn extra_tabs_bincode_roundtrip() {
        let mut extra = DepotExtraTabs {
            unlocked_extra: 3,
            ..Default::default()
        };
        extra.tabs[2][61] = 4242;
        assert_eq!(extra.total_unlocked(), 4);
        assert!(!extra.is_empty());

        let bytes = bincode::encode_to_vec(&extra, bincode::config::standard()).unwrap();
        let (decoded, _): (DepotExtraTabs, _) =
            bincode::decode_from_slice(&bytes, bincode::config::standard()).unwrap();
        assert_eq!(decoded, extra);
    }
}
