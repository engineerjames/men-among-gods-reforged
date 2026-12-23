use core::constants::{
    CharacterFlags, PL_ARMS, PL_BELT, PL_BODY, PL_CLOAK, PL_FEET, PL_HEAD, PL_LEGS, PL_NECK,
    PL_RING, PL_SHIELD, PL_TWOHAND, PL_WEAPON, WN_ARMS, WN_BELT, WN_BODY, WN_CLOAK, WN_FEET,
    WN_HEAD, WN_LEGS, WN_LHAND, WN_LRING, WN_NECK, WN_RHAND, WN_RRING,
};
use core::skills;
use core::string_operations::c_string_to_str;
use core::traits;
use core::types::{Character, FontColor, Item};

use crate::driver;
use crate::game_state::GameState;

/// Returns whether `item` may be worn in `ch`'s off-hand (`WN_LHAND`) slot.
///
/// Shields always fit. One-handed weapons fit only when every weapon-type flag
/// on the item is allowed by a learned talent (see
/// [`core::talent_trees::talent_off_hand_weapons`]).
///
/// # Arguments
///
/// * `ch` - Character that would wear the item.
/// * `item` - Item being considered for the off-hand slot.
///
/// # Returns
///
/// * `true` when the item is acceptable off-hand, otherwise `false`.
pub(crate) fn off_hand_accepts(ch: &Character, item: &Item) -> bool {
    if item.placement & PL_SHIELD != 0 {
        return true;
    }
    if item.placement & PL_WEAPON == 0 || item.placement & PL_TWOHAND != 0 {
        return false;
    }
    let weapon_types = core::constants::ItemFlags::from_bits_truncate(item.flags)
        & core::constants::ItemFlags::IF_WEAPON;
    !weapon_types.is_empty()
        && core::talent_trees::talent_off_hand_weapons(traits::Class::from(ch.kindred), &ch.future1)
            .contains(weapon_types)
}

impl GameState {
    /// Port of `do_swap_item(int cn, int n)` from `svr_do.cpp`
    ///
    /// Equip or swap the carried item (`citem`) with an equipment slot.
    /// Performs various prerequisite checks including attributes, skills, HP/END/MANA requirements,
    /// faction restrictions, rank requirements, and placement validation. A two-handed weapon
    /// replaces occupied hand items by moving them into the inventory atomically.
    ///
    /// # Arguments
    /// * `cn` - Character index
    /// * `n` - Equipment slot index (0-19, but only 0-11 are valid worn slots)
    ///
    /// # Returns
    /// * The slot number on success
    /// * -1 on failure
    pub(crate) fn do_swap_item(&mut self, cn: usize, n: usize) -> i32 {
        const AT_TEXT: [&str; 5] = [
            "not brave enough",
            "not determined enough",
            "not intuitive enough",
            "not agile enough",
            "not strong enough",
        ];

        // Check if citem has high bit set (invalid state)
        if (self.characters[cn].citem & 0x80000000) != 0 {
            return -1;
        }

        // Sanity check slot range
        if n > 19 {
            return -1;
        }

        let tmp = self.characters[cn].citem as usize;

        // Check prerequisites if there's an item to equip
        if tmp != 0 {
            // Driver 52: Personal item with character binding
            if self.items[tmp].driver == 52 && self.items[tmp].data[0] as usize != cn {
                if self.items[tmp].data[0] == 0 {
                    // Bind item to character
                    self.items[tmp].data[0] = cn as u32;

                    // Engrave character name into description
                    let current_desc = c_string_to_str(&self.items[tmp].description);
                    let char_name = self.characters[cn].get_name();
                    let new_desc = format!(
                        "{} Engraved in it are the letters \"{}\".",
                        current_desc, char_name
                    );

                    if new_desc.len() < 200 {
                        let desc_bytes = new_desc.as_bytes();
                        self.items[tmp].description[..desc_bytes.len().min(200)]
                            .copy_from_slice(&desc_bytes[..desc_bytes.len().min(200)]);
                    }
                } else {
                    let item_ref = c_string_to_str(&self.items[tmp].reference).to_owned();
                    self.do_character_log(
                        cn,
                        FontColor::Red,
                        &format!(
                            "The gods frown at your attempt to wear another ones {}.\n",
                            item_ref
                        ),
                    );
                    return -1;
                }
            }

            // Check attribute requirements
            for (m, at_text) in AT_TEXT.iter().enumerate().take(5) {
                if self.items[tmp].attrib[m][2] > self.characters[cn].attrib[m][0] as i16 {
                    self.do_character_log(
                        cn,
                        FontColor::Red,
                        &format!("You're {} to use that.\n", at_text),
                    );
                    return -1;
                }
            }

            // Check skill requirements
            for m in 0..skills::MAX_SKILLS {
                if self.items[tmp].skill[m][2] > self.characters[cn].skill[m][0] as i16 {
                    self.do_character_log(cn, FontColor::Red, "You don't know how to use that.\n");
                    return -1;
                }
                if self.items[tmp].skill[m][2] != 0 && self.characters[cn].skill[m][0] == 0 {
                    self.do_character_log(cn, FontColor::Red, "You don't know how to use that.\n");
                    return -1;
                }
            }

            // Check HP/END/MANA requirements
            if self.items[tmp].hp[2] > self.characters[cn].hp[0] as i16 {
                self.do_character_log(
                    cn,
                    FontColor::Red,
                    "You don't have enough life force to use that.\n",
                );
                return -1;
            }
            if self.items[tmp].end[2] > self.characters[cn].end[0] as i16 {
                self.do_character_log(
                    cn,
                    FontColor::Red,
                    "You don't have enough endurance to use that.\n",
                );
                return -1;
            }
            if self.items[tmp].mana[2] > self.characters[cn].mana[0] as i16 {
                self.do_character_log(
                    cn,
                    FontColor::Red,
                    "You don't have enough mana to use that.\n",
                );
                return -1;
            }

            // Check faction/kindred restrictions
            if (self.items[tmp].driver == 18
                && (self.characters[cn].kindred & traits::KIN_PURPLE as i32) != 0)
                || (self.items[tmp].driver == 39
                    && (self.characters[cn].kindred & traits::KIN_PURPLE as i32) == 0)
                || (self.items[tmp].driver == 40
                    && (self.characters[cn].kindred & traits::KIN_SEYAN_DU as i32) == 0)
            {
                self.do_character_log(cn, FontColor::Red, "Ouch. That hurt.\n");
                return -1;
            }

            // Check rank requirement
            if self.items[tmp].min_rank
                > core::ranks::points2rank(self.characters[cn].points_tot as u32) as i8
            {
                self.do_character_log(
                    cn,
                    FontColor::Red,
                    "You're not experienced enough to use that.\n",
                );
                return -1;
            }

            let item_flags = core::constants::ItemFlags::from_bits_truncate(self.items[tmp].flags);
            // Item 458 is the pickaxe: all classes must be able to equip it for mining
            // regardless of the normal axe restriction on Mercenaries and Harakim.
            let is_pickaxe = self.items[tmp].temp == 458;
            if !is_pickaxe
                && (self.items[tmp].placement & core::constants::PL_WEAPON) != 0
                && !traits::kindred_can_use_weapon(self.characters[cn].kindred, item_flags)
            {
                self.do_character_log(cn, FontColor::Red, "Your class cannot use that weapon.\n");
                return -1;
            }

            // Check for correct placement
            let placement_ok = match n {
                WN_HEAD => (self.items[tmp].placement & PL_HEAD) != 0,
                WN_NECK => (self.items[tmp].placement & PL_NECK) != 0,
                WN_BODY => (self.items[tmp].placement & PL_BODY) != 0,
                WN_ARMS => (self.items[tmp].placement & PL_ARMS) != 0,
                WN_BELT => (self.items[tmp].placement & PL_BELT) != 0,
                WN_LEGS => (self.items[tmp].placement & PL_LEGS) != 0,
                WN_FEET => (self.items[tmp].placement & PL_FEET) != 0,
                WN_LHAND => {
                    if !off_hand_accepts(&self.characters[cn], &self.items[tmp]) {
                        false
                    } else {
                        // Check if right hand has two-handed weapon
                        let rhand_item = self.characters[cn].worn[WN_RHAND] as usize;
                        !(rhand_item != 0 && (self.items[rhand_item].placement & PL_TWOHAND) != 0)
                    }
                }
                WN_RHAND => (self.items[tmp].placement & PL_WEAPON) != 0,
                WN_CLOAK => (self.items[tmp].placement & PL_CLOAK) != 0,
                WN_RRING | WN_LRING => (self.items[tmp].placement & PL_RING) != 0,
                _ => false,
            };

            if !placement_ok {
                self.do_character_log(
                    cn,
                    FontColor::Red,
                    "That item cannot be equipped in that slot.\n",
                );
                return -1;
            }

            if n == WN_RHAND && (self.items[tmp].placement & PL_TWOHAND) != 0 {
                let displaced_items = [
                    self.characters[cn].worn[WN_RHAND],
                    self.characters[cn].worn[WN_LHAND],
                ];
                let displaced_count = displaced_items
                    .iter()
                    .filter(|&&item_id| item_id != 0)
                    .count();
                let mut inventory_slots = [0usize; 2];
                let mut free_slot_count = 0;

                for (slot, &item_id) in self.characters[cn].item.iter().enumerate() {
                    if item_id == 0 && free_slot_count < displaced_count {
                        inventory_slots[free_slot_count] = slot;
                        free_slot_count += 1;
                    }
                }

                if free_slot_count < displaced_count {
                    self.do_character_log(
                        cn,
                        FontColor::Red,
                        "You need more room in your inventory to equip that.\n",
                    );
                    return -1;
                }

                let carried_item = self.characters[cn].citem;
                let ch = &mut self.characters[cn];
                let mut destination = 0;
                for item_id in displaced_items {
                    if item_id != 0 {
                        ch.item[inventory_slots[destination]] = item_id;
                        destination += 1;
                    }
                }
                ch.worn[WN_LHAND] = 0;
                ch.worn[WN_RHAND] = carried_item;
                ch.citem = 0;
                ch.set_do_update_flags();

                return n as i32;
            }
        }

        // Perform the swap
        let ch = &mut self.characters[cn];
        std::mem::swap(&mut ch.citem, &mut ch.worn[n]);

        self.characters[cn].set_do_update_flags();

        n as i32
    }

    /// Port of `use_labtransfer2(cn, co)` from the original server sources.
    ///
    /// Helper used when a labkeeper corpse is looted and a lab transfer should
    /// be completed. Performs companion/master notifications and teleports
    /// involved characters when appropriate.
    ///
    /// # Arguments
    /// * `cn` - Character id performing the lab transfer action
    /// * `co` - Corpse character id associated with the lab transfer
    pub fn use_labtransfer2(&mut self, cn: usize, co: usize) {
        // Port of use_labtransfer2 from helper.cpp
        // If cn is a companion and its master matches the corpse owner, notify master and teleport them.
        let maybe_cc = self.characters[cn].data[63] as usize;
        let is_companion = self.characters[cn].temp == core::constants::CT_COMPANION as u16;

        if is_companion && maybe_cc == self.characters[co].data[0] as usize {
            let cc = maybe_cc;
            self.do_character_log(
                cc,
                core::types::FontColor::Yellow,
                "Your Companion killed your enemy.\n",
            );
            // `finish_laby_teleport` transfers the master (`cc`), which in turn
            // brings along any live Ghost Companion(s) it owns (including `cn`)
            // via `God::transfer_char`'s companion-follow logic.
            driver::finish_laby_teleport(
                self,
                cc,
                self.characters[co].data[1] as usize,
                self.characters[co].data[2] as usize,
            );
            log::info!("Labkeeper room solved by GC: cc={}", cc);
            return;
        }

        // If the corpse's designated killer isn't cn, inform and bail out
        let corpse_owner = self.characters[co].data[0] as usize;
        if corpse_owner != cn {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                "Sorry, this killing does not count, as you're not the designated killer.\n",
            );
            log::info!(
                "Sorry, this killing does not count, as you're not the designated killer (cn={})",
                cn
            );
            return;
        }

        // Finish teleport for the player
        let tx = self.characters[co].data[1] as usize;
        let ty = self.characters[co].data[2] as usize;
        driver::finish_laby_teleport(self, cn, tx, ty);
        log::info!("Solved Labkeeper Room: cn={}", cn);
        // Any live Ghost Companion(s) owned by `cn` (both the base slot and
        // the Kindred Spirit second slot) are brought along automatically by
        // `God::transfer_char`'s companion-follow logic inside `finish_laby_teleport`.
    }

    /// Port of `do_char_score(cn)` from `svr_do.cpp`.
    ///
    /// Computes a derived score value from a character's total points used
    /// for ranking/music or display. Formula: `(sqrt(points_tot) / 7) + 7`.
    ///
    /// # Arguments
    /// * `cn` - Character id to compute score for
    ///
    /// # Returns
    /// Calculated integer score
    pub fn do_char_score(&mut self, cn: usize) -> i32 {
        let pts = self.characters[cn].points_tot;
        let pts = f64::from(if pts < 0 { 0 } else { pts });
        ((pts.sqrt() as i32) / 7) + 7
    }

    /// Port of `do_seen(cn, cco)` from `svr_do.cpp`.
    ///
    /// Lookup when a target character was last seen or logged in. For gods
    /// and staff the output is a detailed timestamp; for normal players a
    /// relative day count is provided. Rejects invisible/god-only targets for
    /// regular players.
    ///
    /// # Arguments
    /// * `cn` - Querying character id
    /// * `target_name` - Name or numeric id string of the target
    pub fn do_seen(&mut self, cn: usize, target_name: &str) {
        if target_name.is_empty() {
            self.do_character_log(cn, core::types::FontColor::Red, "When was WHO last seen?\n");
            return;
        }

        // Numeric lookup only for deities
        let co = if target_name.chars().next().unwrap_or('a').is_ascii_digit() {
            if (self.characters[cn].flags
                & (CharacterFlags::Imp | CharacterFlags::God | CharacterFlags::Usurp).bits())
                == 0
            {
                0
            } else {
                target_name.parse::<usize>().unwrap_or(0)
            }
        } else {
            // Named lookup (supports "self")
            self.do_lookup_char_self(target_name, cn) as usize
        };

        if co == 0 {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("I've never heard of {}.\n", target_name),
            );
            return;
        }

        if (self.characters[co].flags & CharacterFlags::Player.bits()) == 0 {
            let co_name = self.characters[co].get_name();
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("{} is not a player.\n", co_name),
            );
            return;
        }

        if (self.characters[cn].flags & CharacterFlags::God.bits()) == 0
            && (self.characters[co].flags & CharacterFlags::God.bits()) != 0
        {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                "No one knows when the gods were last seen.\n",
            );
            return;
        }

        if (self.characters[cn].flags & (CharacterFlags::Imp | CharacterFlags::God).bits()) != 0 {
            // God view: detailed timestamp
            let last = std::cmp::max(
                self.characters[co].login_date,
                self.characters[co].logout_date,
            );
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i32;

            let co_name = self.characters[co].get_name().to_owned();

            // Format timestamps
            use chrono::{TimeZone, Utc};
            let last_dt = Utc.timestamp_opt(i64::from(last), 0).unwrap();
            let now_dt = Utc.timestamp_opt(i64::from(now), 0).unwrap();

            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                &format!(
                    "{} was last seen on {} (time now: {})\n",
                    co_name,
                    last_dt.format("%Y-%m-%d %H:%M:%S"),
                    now_dt.format("%Y-%m-%d %H:%M:%S")
                ),
            );

            if self.characters[co].used == core::constants::USE_ACTIVE
                && (self.characters[co].flags & CharacterFlags::Invisible.bits()) == 0
            {
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    &format!("PS: {} is online right now!\n", co_name),
                );
            }
        } else {
            // Normal player view: relative time
            let last_date = (std::cmp::max(
                self.characters[co].login_date,
                self.characters[co].logout_date,
            ) / (24 * 3600)) as i32;
            let current_date = (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i32)
                / (24 * 3600);
            let days = current_date - last_date;

            let when = match days {
                0 => "earlier today".to_owned(),
                1 => "yesterday".to_owned(),
                2 => "the day before yesterday".to_owned(),
                _ => format!("{} days ago", days),
            };

            let co_name = self.characters[co].get_name();
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                &format!("{} was last seen {}.\n", co_name, when),
            );
        }
    }

    /// Port of `do_follow(cn, name)` from `svr_do.cpp`.
    ///
    /// Sets or clears the follow target for the character `cn`. When called
    /// with an empty `name` it reports the current follow target. Visibility
    /// and sanity checks are performed when resolving the target name.
    /// Following the character who is already being followed toggles
    /// following off.
    ///
    /// # Arguments
    /// * `cn` - Character setting follow
    /// * `name` - Name of player to follow (empty to report)
    pub(crate) fn do_follow(&mut self, cn: usize, name: &str) {
        if name.is_empty() {
            let co = self.characters[cn].data[10] as usize;
            if co != 0 {
                let target = self.characters[co].get_name().to_owned();
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "You're following {}; type '#follow self' to stop.\n",
                        target
                    ),
                );
            } else {
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    "You're not following anyone.\n",
                );
            }
            return;
        }

        let co = self.do_lookup_char_self(name, cn) as usize;
        if co == 0 {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("Sorry, I cannot find {}.\n", name),
            );
            return;
        }
        // Following yourself, or repeating the current target, stops following.
        if co == cn || self.characters[cn].data[10] == co as i32 {
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "Now following no one.\n",
            );
            self.characters[cn].data[10] = 0;
            self.characters[cn].goto_x = 0;
            return;
        }

        let invis_src = self.characters[co].flags
            & (CharacterFlags::Invisible.bits() | CharacterFlags::NoWho.bits())
            != 0;
        if invis_src {
            // approximate invis_level checks skipped
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("Sorry, I cannot find {}.\n", name),
            );
            return;
        }

        self.characters[cn].data[10] = co as i32;
        let target = self.characters[co].get_name().to_owned();
        self.do_character_log(
            cn,
            core::types::FontColor::Yellow,
            &format!("Now following {}.\n", target),
        );
    }

    /// Port of `do_ignore(cn, name, flag)` from `svr_do.cpp`.
    ///
    /// Adds or removes a player from the caller's ignore group. When `name`
    /// is empty the current ignore list is displayed. The `flag` selects
    /// between two ignore groups (different bases).
    ///
    /// # Arguments
    /// * `cn` - Character modifying their ignore list
    /// * `name` - Player name to add/remove (empty to display)
    /// * `flag` - Selector for ignore group (0 or 1)
    pub(crate) fn do_ignore(&mut self, cn: usize, name: &str, flag: i32) {
        let base = if flag == 0 { 30 } else { 50 };
        if name.is_empty() {
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "Your ignore group consists of:\n",
            );
            for n in base..(base + 10) {
                let co = self.characters[cn].data[n] as usize;
                if co == 0 {
                    continue;
                }
                let nm = self.characters[co].get_name().to_owned();
                self.do_character_log(cn, core::types::FontColor::Yellow, &format!("{}\n", nm));
            }
            return;
        }

        let co = self.do_lookup_char(name) as usize;
        if co == 0 {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("Sorry, I cannot find \"{}\".\n", name),
            );
            return;
        }
        if co == cn {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                "Ignoring yourself won't do you much good.\n",
            );
            return;
        }

        for n in base..(base + 10) {
            if self.characters[cn].data[n] as usize == co {
                self.characters[cn].data[n] = 0;
                let nm = self.characters[co].get_name().to_owned();
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    &format!("{} removed from your ignore group.\n", nm),
                );
                return;
            }
        }

        if (self.characters[co].flags & CharacterFlags::Player.bits()) == 0 {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("Sorry, {} is not a player.\n", name),
            );
            return;
        }

        for n in base..(base + 10) {
            if self.characters[cn].data[n] == 0 {
                self.characters[cn].data[n] = co as i32;
                let nm = self.characters[co].get_name().to_owned();
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    &format!("{} added to your ignore group.\n", nm),
                );
                return;
            }
        }
        self.do_character_log(
            cn,
            core::types::FontColor::Red,
            "Sorry, I can only handle ten ignore group members.\n",
        );
    }

    /// Port of `do_group(cn, name)` from `svr_do.cpp`.
    ///
    /// Invite/remove a player from the caller's group, or display group
    /// membership when `name` is empty. Performs sanity and player checks.
    ///
    /// # Arguments
    /// * `cn` - Caller character id
    /// * `name` - Name of player to add/remove (empty to display)
    pub(crate) fn do_group(&mut self, cn: usize, name: &str) {
        let is_group_member =
            |characters: &Vec<core::types::Character>, owner: usize, member: usize| -> bool {
                for n in core::constants::CHD_MINGROUP..=core::constants::CHD_MAXGROUP {
                    if characters[owner].data[n] as usize == member {
                        return true;
                    }
                }
                false
            };

        let format_name_15 = |name: &str| -> String {
            let mut trimmed = String::new();
            for ch in name.chars().take(15) {
                trimmed.push(ch);
            }
            let len = trimmed.len();
            if len < 15 {
                trimmed.push_str(&" ".repeat(15 - len));
            }
            trimmed
        };

        let format_group_stats = |characters: &Vec<core::types::Character>, idx: usize| -> String {
            let name = format_name_15(characters[idx].get_name());
            let hp = (characters[idx].a_hp + 500) / 1000;
            let end = (characters[idx].a_end + 500) / 1000;
            let mana = (characters[idx].a_mana + 500) / 1000;

            let ch_hp = characters[idx].hp[5];
            let ch_end = characters[idx].end[5];
            let ch_mana = characters[idx].mana[5];

            format!(
                "{} {}/{}H, {}/{}E, {}/{}M\n",
                name, hp, ch_hp, end, ch_end, mana, ch_mana
            )
        };

        if name.is_empty() {
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "Your group consists of:\n",
            );
            let stats_str = format_group_stats(&mut self.characters, cn);
            self.do_character_log(cn, core::types::FontColor::Yellow, &stats_str);

            for n in core::constants::CHD_MINGROUP..=core::constants::CHD_MAXGROUP {
                let co = self.characters[cn].data[n] as usize;
                if co == 0 {
                    continue;
                }
                if is_group_member(&mut self.characters, co, cn) {
                    let stats_str = format_group_stats(&mut self.characters, co);
                    self.do_character_log(cn, core::types::FontColor::Yellow, &stats_str);
                } else {
                    let name = format_name_15(self.characters[co].get_name());
                    self.do_character_log(
                        cn,
                        core::types::FontColor::Yellow,
                        &format!("{} (not acknowledged)\n", name),
                    );
                }
            }
            return;
        }

        let co = self.do_lookup_char(name) as usize;
        if co == 0 {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("Sorry, I cannot find \"{}\".\n", name),
            );
            return;
        }
        if co == cn {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                "You're automatically part of your own group.\n",
            );
            return;
        }
        if (self.characters[co].flags & CharacterFlags::Player.bits()) == 0 {
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("Sorry, {} is not a player.\n", name),
            );
            return;
        }

        let (co_used, co_flags) = (self.characters[co].used, self.characters[co].flags);
        let co_invis = (co_flags & CharacterFlags::Invisible.bits()) != 0;
        let cn_invis_level = crate::helpers::invis_level(&self.characters[cn]);
        let co_invis_level = crate::helpers::invis_level(&self.characters[co]);
        if co_used != core::constants::USE_ACTIVE || (co_invis && cn_invis_level < co_invis_level) {
            let nm = self.characters[co].get_name().to_owned();
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!("Sorry, {} seems not to be online.\n", nm),
            );
            for n in core::constants::CHD_MINGROUP..=core::constants::CHD_MAXGROUP {
                if self.characters[cn].data[n] as usize == co {
                    self.characters[cn].data[n] = 0;
                    self.do_character_log(
                        cn,
                        core::types::FontColor::Red,
                        "Inactive player removed from your group.\n",
                    );
                }
            }
            return;
        }

        for n in core::constants::CHD_MINGROUP..=core::constants::CHD_MAXGROUP {
            if self.characters[cn].data[n] as usize == co {
                self.characters[cn].data[n] = 0;
                let nm = self.characters[co].get_name().to_owned();
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    &format!("{} removed from your group.\n", nm),
                );
                let cn_name = self.characters[cn].get_name().to_owned();
                self.do_character_log(
                    co,
                    core::types::FontColor::Red,
                    &format!("You are no longer part of {}'s group.\n", cn_name),
                );
                return;
            }
        }

        let (cn_rank, co_rank) = (
            core::ranks::points2rank(self.characters[cn].points_tot as u32) as i32,
            core::ranks::points2rank(self.characters[co].points_tot as u32) as i32,
        );
        let max_rank = cn_rank.max(co_rank);
        let allow = match max_rank {
            21 => 4,
            22 => 5,
            23 => 6,
            _ => 3,
        };
        let diff = crate::helpers::rankdiff(&self.characters[cn], &self.characters[co]);
        if diff.abs() > allow {
            let nm = self.characters[co].get_name().to_owned();
            let relation = if diff > 0 { "above" } else { "below" };
            self.do_character_log(
                cn,
                core::types::FontColor::Red,
                &format!(
                    "Sorry, you cannot group with {}; he is {} ranks {} you. Maximum distance is {}.\n",
                    nm,
                    diff.abs(),
                    relation,
                    allow
                ),
            );
            return;
        }

        for n in core::constants::CHD_MINGROUP..=core::constants::CHD_MAXGROUP {
            if self.characters[cn].data[n] == 0 {
                self.characters[cn].data[n] = co as i32;
                let nm = self.characters[co].get_name().to_owned();
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    &format!("{} added to your group.\n", nm),
                );
                let cn_name = self.characters[cn].get_name().to_owned();
                self.do_character_log(
                    co,
                    core::types::FontColor::Red,
                    &format!("You are now part of {}'s group.\n", cn_name),
                );

                if is_group_member(&mut self.characters, co, cn) {
                    self.do_character_log(
                        cn,
                        core::types::FontColor::Yellow,
                        "Two way group established.\n",
                    );
                    self.do_character_log(
                        co,
                        core::types::FontColor::Yellow,
                        "Two way group established.\n",
                    );
                } else {
                    let nm = self.characters[cn].get_name().to_owned();
                    self.do_character_log(
                        co,
                        core::types::FontColor::Red,
                        &format!("Use \"#group {}\" to add her/him to your group.\n", nm),
                    );
                }
                return;
            }
        }
        self.do_character_log(
            cn,
            core::types::FontColor::Red,
            "Sorry, I can only handle ten group members.\n",
        );
    }

    /// Port of `do_allow(cn, co)` from `svr_do.cpp`.
    ///
    /// Grants or revokes permission for `co` to access `cn`'s grave/corpse
    /// items. Updates the appropriate CHD_ALLOW data field and informs the
    /// player. Allowing the character who is already allowed toggles the
    /// permission off.
    ///
    /// # Arguments
    /// * `cn` - Owner character id
    /// * `co` - Character id to allow (0 to revoke)
    pub(crate) fn do_allow(&mut self, cn: usize, co: usize) {
        let co = if co != 0 && self.characters[cn].data[core::constants::CHD_ALLOW] == co as i32 {
            0
        } else {
            co
        };
        self.characters[cn].data[core::constants::CHD_ALLOW] = co as i32;
        if co != 0 {
            let name = self.characters[co].get_name().to_owned();
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                &format!("{} is now allowed to access your grave.\n", name),
            );
        } else {
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "Nobody may now access your grave.\n",
            );
        }
    }

    /// Resolves a `/allow` argument to a character id.
    ///
    /// Numeric arguments preserve the legacy slot-id behavior. Non-numeric
    /// arguments use the standard player-name lookup so `/allow Name` grants
    /// access to that character instead of parsing as zero.
    ///
    /// # Arguments
    ///
    /// * `cn` - Owner character id.
    /// * `target` - Name or numeric character id from the command.
    ///
    /// # Returns
    ///
    /// * `Some(co)` - Character id to allow, or `Some(0)` to revoke when no
    ///   target was given.
    /// * `None` - A name was given but no matching character was found.
    pub(crate) fn resolve_allow_target(&mut self, cn: usize, target: &str) -> Option<usize> {
        let target = target.trim();
        if target.is_empty() {
            return Some(0);
        }
        if target.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            return Some(target.parse::<usize>().unwrap_or(0));
        }
        match self.do_lookup_char_self(target, cn) {
            co if co > 0 => Some(co as usize),
            _ => None,
        }
    }

    /// Port of `do_mark(cn, co, msg)` from `svr_do.cpp`.
    ///
    /// Sets or clears a short marker text for the given character. When
    /// `msg` is empty the current mark is cleared and the old value shown to
    /// the caller.
    ///
    /// # Arguments
    /// * `cn` - Caller character id
    /// * `co` - Target character id
    /// * `msg` - Marker text (empty to clear)
    pub(crate) fn do_mark(&mut self, cn: usize, co: usize, msg: &str) {
        if !core::types::Character::is_sane_character(co) {
            self.do_character_log(cn, core::types::FontColor::Red, "That's not a player\n");
            return;
        }
        if msg.is_empty() {
            self.characters[co].text[3] = [0; 160];
            let old = c_string_to_str(&self.characters[co].text[3]).to_owned();
            let co_name = self.characters[co].get_name().to_owned();
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                &format!("Removed mark \"{}\" from {}\n", old, co_name),
            );
            return;
        }
        let mut buf = [0u8; 160];
        let bytes = msg.as_bytes();
        let len_to_copy = std::cmp::min(bytes.len(), 159);
        buf[..len_to_copy].copy_from_slice(&bytes[..len_to_copy]);

        self.characters[co].text[3] = buf;
        let co_name = self.characters[co].get_name().to_owned();
        self.do_character_log(
            cn,
            core::types::FontColor::Yellow,
            &format!("Marked {} with \"{}\"\n", co_name, msg),
        );
    }

    /// Port of `do_afk(cn, msg)` from `svr_do.cpp`.
    ///
    /// Toggles AFK status for the caller and optionally sets a short AFK
    /// message which is stored in the character data field.
    ///
    /// # Arguments
    /// * `cn` - Caller character id
    /// * `msg` - AFK message (optional)
    pub(crate) fn do_afk(&mut self, cn: usize, msg: &str) {
        if self.characters[cn].data[core::constants::CHD_AFK] != 0 {
            self.characters[cn].data[core::constants::CHD_AFK] = 0;
            self.do_character_log(cn, core::types::FontColor::Yellow, "Back.\n");
        } else {
            self.characters[cn].data[core::constants::CHD_AFK] = 1;
            if !msg.is_empty() {
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    "Away. Use #afk again to show you're back. Message:\n",
                );
                let bytes = msg.as_bytes();
                let len_to_copy = std::cmp::min(bytes.len(), 48);
                self.characters[cn].text[0][..len_to_copy].copy_from_slice(&bytes[..len_to_copy]);
                self.characters[cn].text[0][len_to_copy] = b'\0';

                let afk_text = c_string_to_str(&self.characters[cn].text[0]).to_owned();
                self.do_character_log(
                    cn,
                    core::types::FontColor::Blue,
                    &format!("  \"{}\"\n", afk_text),
                );
            } else {
                self.do_character_log(
                    cn,
                    core::types::FontColor::Yellow,
                    "Away. Use #afk again to show you're back.\n",
                );
                self.characters[cn].text[0][0] = 0;
            }
        }
    }

    /// Port of `do_help(cn, topic)` from `svr_do.cpp`.
    ///
    /// Sends a short help list of available commands to the caller.
    ///
    /// # Arguments
    /// * `cn` - Caller character id
    /// * `topic` - Help topic (currently unused)
    pub(crate) fn do_help(&mut self, cn: usize, _topic: &str) {
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "The following commands are available:\n",
        );
        self.do_character_log(cn, core::types::FontColor::Green, " \n");
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#afk <message>         away from keyboard.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#allow <player>        toggle access to your grave.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#bow                   you'll bow.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#fightback             toggle auto-figtback.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#follow <player>|self  toggle following player.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#gold <amount>         get X gold coins.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#group <player>        group with player.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#gtell <message>       tell to your group.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#ignore <player>       ignore that player.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#iignore <player>      ignore normal talk too.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#lag <seconds>         lag control.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#noshout               you won't hear shouts.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#notell                you won't hear tells.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#seen <player>         when last seen here?.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#shout <text>          to all players.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#skua                  leave purple.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#sort <order>          sort inventory.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#spellignore           don't attack if spelled.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#tell <player> <text>  tells player text.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#talents               show active talent bonuses.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#trash                 destroy carried item.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#wave                  you'll wave.\n",
        );
        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "#who                   see who's online.\n",
        );
        self.do_character_log(cn, core::types::FontColor::Green, " \n");

        if (self.characters[cn].flags & CharacterFlags::PohLeader.bits()) != 0 {
            self.do_character_log(
                cn,
                core::types::FontColor::Green,
                "#poh <player>          add player to POH.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Green,
                "#pol <player>          make plr POH leader.\n",
            );
        }

        self.do_character_log(
            cn,
            core::types::FontColor::Green,
            "Most of the commands are toggles. That is, use the same command again to turn off the effect. You can replace the '#' with '/'.\n",
        );
        self.do_character_log(cn, core::types::FontColor::Green, " \n");

        if (self.characters[cn].flags
            & (CharacterFlags::Staff | CharacterFlags::Imp | CharacterFlags::Usurp).bits())
            != 0
        {
            self.do_character_log(cn, core::types::FontColor::Yellow, "Staff Commands:\n");
            self.do_character_log(cn, core::types::FontColor::Yellow, " \n");
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "#announce <message>    broadcast IMPORTANT msg.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "#caution <text>        warn the population.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "#info <player>         identify player.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "#look <player>         look at player.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "#stell <text>          tell all staff members.\n",
            );
            self.do_character_log(cn, core::types::FontColor::Yellow, " \n");
        }

        if (self.characters[cn].flags & (CharacterFlags::Imp | CharacterFlags::Usurp).bits()) != 0 {
            self.do_character_log(cn, core::types::FontColor::Blue, "Imp Commands:\n");
            self.do_character_log(cn, core::types::FontColor::Blue, " \n");
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#addban <player>       add plr to ban list.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#delban <lineno>       del plr from ban list.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#enemy <NPC><char>     make NPC fight char.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#enter                 fake enter the game.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#exit                  return from #USURP.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#force <char><text>    make him act.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#goto <char>           go to char.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#goto <x> <y>          goto x,y.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#goto n|e|s|w <nnn>    goto <nnn> in dir.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#itell <text>          tell all imps.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#kick <player>         kick player out.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#leave                 fake leave the game.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#listban               show ban list.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#look <player>         look at player.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#luck <player> <val>   set players luck.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#mark <player> <text>  mark a player with notes.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#name <name> <N.Name>  change chars(npcs) names.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#nodesc <player>       remove description.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#nolist <player>       exempt from top 10.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#nostaff               you won't hear #stell.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#nowho <player>        not listed in who.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#npclist <search>      display list of NPCs.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#raise <player> <exp>  give player exps.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#respawn <temp-id>     make npcs id respawn.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#shutup <player>       make unable to talk.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#slap <player>         slap in face.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#sprite <player>       change a player's sprite.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#thrall <name> [<rank>] clone slave.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#usurp <char>          turn self into char.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#write <text>          make scrolls with text.\n",
            );
            self.do_character_log(cn, core::types::FontColor::Blue, " \n");
        }

        if (self.characters[cn].flags & CharacterFlags::God.bits()) != 0 {
            self.do_character_log(cn, core::types::FontColor::Blue, "God Commands:\n");
            self.do_character_log(cn, core::types::FontColor::Blue, " \n");
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#create <item template> creating items.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#ggold <plr> <gold>     give money to a player.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#god <player>           make player a God.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#imp <player> <amount>  make player an Imp.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#mailpass <player>      send passwd to admin.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#password <name>        change a plr's passwd.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#perase <player>        total player erase.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#pol <player>           make player POH leader.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#send <player> <target> teleport player to target.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#staff <player>         make a player staffer.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#summon <name> [<rank> [<which>]]\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#tavern                 log off quickly.\n",
            );
            self.do_character_log(cn, core::types::FontColor::Blue, " \n");
        }

        if (self.characters[cn].flags & CharacterFlags::GreaterGod.bits()) != 0 {
            self.do_character_log(cn, core::types::FontColor::Blue, "Greater God Commands:\n");
            self.do_character_log(cn, core::types::FontColor::Blue, " \n");
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#build <template>       build mode.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#creator <player>       make player a Creator.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#greatergod <player>    make player a G-God.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#lookinv <player>       look for items.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#lookdepot <player>     look for items.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#lookequip <player>     look for items.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#steal <player> <item>  Steal item from player.\n",
            );
            self.do_character_log(cn, core::types::FontColor::Blue, " \n");
        }

        if (self.characters[cn].flags & CharacterFlags::Creator.bits()) != 0 {
            self.do_character_log(cn, core::types::FontColor::Blue, "Creator Commands:\n");
            self.do_character_log(cn, core::types::FontColor::Blue, " \n");
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#resetchar <template>   reset a character template now.\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#resetallchars          reset all character templates (repeat to confirm).\n",
            );
            self.do_character_log(
                cn,
                core::types::FontColor::Blue,
                "#resetlights            rebuild all map lighting (repeat to confirm).\n",
            );
            self.do_character_log(cn, core::types::FontColor::Blue, " \n");
        }
    }

    /// Port of `do_fightback(cn)` from `svr_do.cpp`.
    ///
    /// Toggles the player's automatic fight-back setting. When enabled the
    /// character will automatically retaliate when attacked (game logic for
    /// auto-attack handled elsewhere).
    ///
    /// # Arguments
    /// * `cn` - Character id toggling the setting
    pub(crate) fn do_fightback(&mut self, cn: usize) {
        if self.characters[cn].data[11] != 0 {
            self.characters[cn].data[11] = 0;
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "Auto-Fightback enabled.\n",
            );
        } else {
            self.characters[cn].data[11] = 1;
            self.do_character_log(
                cn,
                core::types::FontColor::Yellow,
                "Auto-Fightback disabled.\n",
            );
        }
    }
}
