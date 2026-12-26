use crate::state::communication::resolve_char_target;
use crate::state::logging::{char_play_sound, do_area_sound, do_character_log};
use core::constants::{CharacterFlags, ItemFlags};
use core::ranks::points2rank;
use core::seyan_runes::{
    RUNE_CORROSION_MAX, RUNE_CORROSION_STEP, RUNE_LIFESTEAL_FLAT, RUNE_PROC_CHANCE_PERCENT,
    SeyanRune,
};
use core::skills::SK_RUNE_CORROSION;
use core::string_operations::c_string_to_str;
use core::talent_trees::{TalentPrimaryHitProcKind, talent_dodge_bonuses, talent_primary_hit_proc};
use core::types::{Class, FontColor};
use core::{skills, traits};

use crate::driver;
use crate::game_state::GameState;
use crate::helpers;
use crate::state::communication::CharTargetKind;
use crate::state::stats::PARRY_BIT;

const MERCENARY_BASE_DODGE_PERCENT: i32 = 10;
const MERCENARY_MAX_DODGE_CHANCE: i32 = 100;
/// Parry chance gained per full 10 points of modified Parry skill.
const PARRY_PERCENT_PER_10_SKILL: i32 = 3;
/// Upper bound on the Parry chance so high-skill gear stacking can't make
/// melee damage reliably halved.
const PARRY_MAX_CHANCE_PERCENT: i32 = 50;

impl GameState {
    /// Returns whether a percent roll succeeds.
    ///
    /// # Arguments
    ///
    /// * `percent` - Chance in percent.
    /// * `roll` - Roll value in `0..100`.
    ///
    /// # Returns
    ///
    /// * `true` when `roll` lands inside the percent chance.
    fn percent_roll_succeeds(percent: i32, roll: i32) -> bool {
        roll < percent.clamp(0, MERCENARY_MAX_DODGE_CHANCE)
    }

    /// Emits the existing miss feedback for a physical attack.
    ///
    /// # Arguments
    ///
    /// * `cn` - Attacker character index.
    /// * `co` - Defender character index.
    fn emit_attack_miss(&mut self, cn: usize, co: usize) {
        let base_sound = i32::from(self.characters[cn].sound);
        do_area_sound(
            &self.map,
            &self.characters,
            &mut self.outbox,
            co,
            0,
            i32::from(self.characters[co].x),
            i32::from(self.characters[co].y),
            base_sound + 5,
        );
        char_play_sound(&mut self.outbox, co, base_sound + 5, -150, 0);

        let ax = i32::from(self.characters[cn].x);
        let ay = i32::from(self.characters[cn].y);
        self.do_area_notify(
            cn as i32,
            co as i32,
            ax,
            ay,
            i32::from(core::constants::NT_SEEMISS),
            cn as i32,
            co as i32,
            0,
            0,
        );
        self.do_notify_character(
            co as u32,
            i32::from(core::constants::NT_GOTMISS),
            cn as i32,
            0,
            0,
            0,
        );
        self.do_notify_character(
            cn as u32,
            i32::from(core::constants::NT_DIDMISS),
            co as i32,
            0,
            0,
            0,
        );
    }

    /// Resolves a physical melee attack between two characters.
    ///
    /// Handles attack permission checks, enemy bookkeeping, hit and dodge
    /// rolls, damage calculation, weapon wear, miss notifications, and
    /// optional Surround Hit secondary strikes.
    ///
    /// # Arguments
    ///
    /// * `cn` - Attacker character index.
    /// * `co` - Primary defender character index.
    /// * `is_surround` - Whether learned Surround Hit should be evaluated after the primary strike.
    pub(crate) fn do_attack(
        &mut self,
        attacker_index: usize,
        defender_index: usize,
        is_surround: bool,
    ) {
        if !may_attack_msg(
            &self.map,
            &self.characters,
            &mut self.outbox,
            attacker_index,
            defender_index,
            true,
        ) {
            self.characters[attacker_index].attack_cn = 0;
            self.characters[attacker_index].cerrno = core::constants::ERR_FAILED as u16;
            return;
        }

        let co_stoned = (self.characters[defender_index].flags
            & core::constants::CharacterFlags::Stoned.bits())
            != 0;
        if co_stoned {
            self.characters[attacker_index].attack_cn = 0;
            self.characters[attacker_index].cerrno = core::constants::ERR_FAILED as u16;
            return;
        }

        // Update current_enemy if it changed (for logging purposes in original C)
        let current_enemy = self.characters[attacker_index].current_enemy;
        if current_enemy as usize != defender_index {
            self.characters[attacker_index].current_enemy = defender_index as u16;
            let co_name = self.characters[defender_index].get_name().to_owned();
            log::info!(
                "Character {} attacks {} ({})",
                attacker_index,
                co_name,
                defender_index
            );
        }

        // Port of add_enemy(co, cn) from C - this only updates the enemy array,
        // it does NOT set attack_cn. The fightback behavior is handled in driver_msg
        // when NT_GOTHIT/NT_GOTMISS messages are processed.
        add_enemy(&mut self.characters, defender_index, attacker_index);

        remember_pvp(
            &self.map,
            &mut self.characters,
            &self.globals,
            attacker_index,
            defender_index,
        );

        // Read base fight skills
        let mut s1 = get_fight_skill(&self.characters, attacker_index);
        let mut s2 = get_fight_skill(&self.characters, defender_index);

        let attacker_is_player =
            (self.characters[attacker_index].flags & CharacterFlags::Player.bits()) != 0;

        let defender_is_player =
            (self.characters[defender_index].flags & CharacterFlags::Player.bits()) != 0;

        // Apply negative luck adjustments if present (C++: luck < 0 -> luck/250 - 1)
        // Only applies to players in the original C code
        let attacker_luck = self.characters[attacker_index].luck;
        let defender_luck = self.characters[defender_index].luck;

        if attacker_is_player && attacker_luck < 0 {
            s1 += attacker_luck / 250 - 1;
        }
        if defender_is_player && defender_luck < 0 {
            s2 += defender_luck / 250 - 1;
        }

        // Use canonical helpers for facing/back checks
        if !driver::is_facing(
            &self.characters[defender_index],
            &self.characters[attacker_index],
        ) {
            s2 -= 10;
        }

        if driver::is_back(
            &self.characters[defender_index],
            &self.characters[attacker_index],
        ) {
            s2 -= 10;
        }

        // Reduce defender skill if stunned or not currently attacking
        let def_stunned_or_no_attack = self.characters[defender_index].stunned != 0
            || self.characters[defender_index].attack_cn == 0;
        if def_stunned_or_no_attack {
            s2 -= 10;
        }

        // Now compute diff --> chance/bonus mapping per original C++ table
        let diff = s1 - s2;
        let chance: i32;
        let mut bonus: i32 = 0;

        if diff < -120 {
            chance = 1;
            bonus = -64;
        } else if diff < -80 {
            chance = 1;
            bonus = -32;
        } else if diff < -40 {
            chance = 1;
            bonus = -16;
        } else if diff < -36 {
            chance = 2;
            bonus = -8;
        } else if diff < -32 {
            chance = 3;
            bonus = -4;
        } else if diff < -28 {
            chance = 4;
            bonus = -2;
        } else if diff < -24 {
            chance = 5;
            bonus = -1;
        } else if diff < -20 {
            chance = 6;
        } else if diff < -16 {
            chance = 7;
        } else if diff < -12 {
            chance = 8;
        } else if diff < -8 {
            chance = 9;
        } else if diff < -4 {
            chance = 10;
        } else if diff < 0 {
            chance = 11;
        } else if diff == 0 {
            chance = 12;
        } else if diff < 4 {
            chance = 13;
        } else if diff < 8 {
            chance = 14;
        } else if diff < 12 {
            chance = 15;
        } else if diff < 16 {
            chance = 16;
            bonus = 1;
        } else if diff < 20 {
            chance = 17;
            bonus = 2;
        } else if diff < 24 {
            chance = 18;
            bonus = 3;
        } else if diff < 28 {
            chance = 19;
            bonus = 4;
        } else if diff < 32 {
            chance = 19;
            bonus = 5;
        } else if diff < 36 {
            chance = 19;
            bonus = 10;
        } else if diff < 40 {
            chance = 19;
            bonus = 15;
        } else {
            chance = 19;
            bonus = 20;
        }

        let die = helpers::random_mod_i32(20) + 1;
        let hit = die <= chance;

        if !hit {
            self.emit_attack_miss(attacker_index, defender_index);
            return;
        }

        if dodges_physical_attack(&self.characters, defender_index) {
            self.emit_attack_miss(attacker_index, defender_index);

            log::info!(
                "Character {} dodged the attack from {}!",
                self.characters[defender_index].get_name(),
                self.characters[attacker_index].get_name()
            );
            return;
        }

        let strn = i32::from(
            self.characters[attacker_index].attrib[core::constants::AT_STREN as usize][5],
        );

        let base_weapon = i32::from(self.characters[attacker_index].weapon);
        let mut dam = base_weapon + helpers::random_mod_i32(6) + 1;
        if strn > 3 {
            let extra_max = strn / 2;
            if extra_max > 0 {
                dam += helpers::random_mod_i32(extra_max);
            }
        }
        if die == 2 {
            dam += helpers::random_mod_i32(6) + 1;
        }
        if die == 1 {
            dam += helpers::random_mod_i32(6) + helpers::random_mod_i32(6) + 2;
        }

        let odam = dam;
        dam += bonus;

        let is_critical = rolls_critical_strike(&self.talent_runtime, attacker_index);
        if is_critical {
            let crit_percent = self.talent_runtime[attacker_index]
                .crit_damage_percent
                .max(100);
            dam = dam * crit_percent / 100;
            log::info!(
                "Character {} landed a critical strike on {}!",
                self.characters[attacker_index].get_name(),
                self.characters[defender_index].get_name()
            );
        }

        let triggered_proc = trigger_primary_hit_talent_proc(
            &self.characters,
            &mut self.talent_primary_hit_counts,
            attacker_index,
        );
        if let Some(TalentPrimaryHitProcKind::DamageTarget { damage }) = triggered_proc {
            dam += damage.max(0);
        }

        // Apply weapon wear if wielding (only for players in original)
        if attacker_is_player {
            let rhand = self.characters[attacker_index].worn[core::constants::WN_RHAND] as usize;
            if rhand != 0 {
                driver::item_damage_weapon(
                    &mut self.items,
                    &mut self.characters,
                    &mut self.outbox,
                    attacker_index,
                    dam,
                );
            }
        }

        // Apply damage and capture actual applied damage
        let hurt_type = melee_hurt_type(&self.characters, defender_index);
        let applied = self.do_hurt(attacker_index, defender_index, dam, hurt_type);

        if let Some(TalentPrimaryHitProcKind::HealSelfHp { hp }) = triggered_proc {
            apply_primary_hit_talent_heal(&mut self.characters, attacker_index, hp);
        }

        self.trigger_seyan_rune_proc(attacker_index, defender_index);
        driver::skill::disarm_on_hit(self, attacker_index, defender_index);

        // Play sounds depending on whether damage occurred (match original behaviour)
        let tx = i32::from(self.characters[defender_index].x);
        let ty = i32::from(self.characters[defender_index].y);
        let base_sound = i32::from(self.characters[attacker_index].sound);
        if applied < 1 {
            do_area_sound(
                &self.map,
                &self.characters,
                &mut self.outbox,
                defender_index,
                0,
                tx,
                ty,
                base_sound + 3,
            );
            char_play_sound(&mut self.outbox, defender_index, base_sound + 3, -150, 0);
        } else {
            do_area_sound(
                &self.map,
                &self.characters,
                &mut self.outbox,
                defender_index,
                0,
                tx,
                ty,
                base_sound + 4,
            );
            char_play_sound(&mut self.outbox, defender_index, base_sound + 4, -150, 0);
        }

        // Surrounding strikes grow from the original cross into larger AoE footprints.
        if is_surround {
            // Match original C++ behavior: surround hits only happen if the
            // character actually *has learned* Surround Hit.
            //
            // Note: In this codebase `skill[z][5]` is a derived value and is
            // clamped to at least 1 for *all* skills (see `really_update_char`),
            // so using `[5] > 0` would incorrectly enable surround for everyone.
            let surround_base =
                i32::from(self.characters[attacker_index].skill[skills::SK_SURROUND][0]);
            let surround_eff =
                i32::from(self.characters[attacker_index].skill[skills::SK_SURROUND][5]);
            if surround_base != 0 {
                let aoe_base = if attacker_is_player { surround_base } else { 1 };
                let use_legacy_cross = helpers::skill_aoe_uses_legacy_cross(aoe_base);
                let attacker_x = i32::from(self.characters[attacker_index].x);
                let attacker_y = i32::from(self.characters[attacker_index].y);

                for co2 in helpers::skill_aoe_targets(
                    &self.map,
                    &self.items,
                    &self.characters,
                    &self.globals,
                    &mut self.see_map,
                    &mut self.vis,
                    Some(attacker_index),
                    attacker_x,
                    attacker_y,
                    aoe_base,
                ) {
                    if co2 == attacker_index || co2 == defender_index {
                        continue;
                    }
                    if use_legacy_cross && self.characters[co2].attack_cn as usize != attacker_index
                    {
                        continue;
                    }
                    if !may_aoe_attack(
                        &self.map,
                        &self.characters,
                        &mut self.outbox,
                        attacker_index,
                        co2,
                    ) {
                        continue;
                    }
                    if surround_eff + helpers::random_mod_i32(20)
                        > get_fight_skill(&self.characters, co2)
                    {
                        let base_sdam = odam - odam / 4;
                        // Blade Dance amplifier: if attacker has learned Blade
                        // Dance, every surround strike hits for 3x damage.
                        let sdam = if self.characters[attacker_index].skill[skills::SK_BLADE_DANCE]
                            [0]
                            != 0
                        {
                            base_sdam * 3
                        } else {
                            base_sdam
                        };
                        remember_pvp(
                            &self.map,
                            &mut self.characters,
                            &self.globals,
                            attacker_index,
                            co2,
                        );
                        if dodges_physical_attack(&self.characters, co2) {
                            self.emit_attack_miss(attacker_index, co2);
                        } else {
                            let hurt_type = melee_hurt_type(&self.characters, co2);
                            self.do_hurt(attacker_index, co2, sdam, hurt_type);
                        }
                    }
                }
            }
        }
    }

    /// Rolls and applies the attacker's active Seyan'Du rune proc on a landed
    /// primary hit.
    ///
    /// # Arguments
    ///
    /// * `attacker_index` - Attacker character index.
    /// * `defender_index` - Primary defender character index.
    fn trigger_seyan_rune_proc(&mut self, attacker_index: usize, defender_index: usize) {
        let Some(rune) = active_seyan_rune(&self.characters, attacker_index) else {
            return;
        };

        if helpers::random_mod_i32(100) >= RUNE_PROC_CHANCE_PERCENT {
            return;
        }

        match rune {
            SeyanRune::FreeBlast => {
                let (power, dam) = driver::skill::compute_blast_damage(
                    &mut self.items,
                    &self.characters,
                    &self.globals,
                    attacker_index,
                    defender_index,
                );
                driver::skill::cast_blast_effect(self, attacker_index, defender_index, power, dam);
            }
            SeyanRune::FreeCurse => {
                // The player never cast this, so a resisted proc stays silent
                // and never targets a corpse or an immortal.
                let flags = self.characters[defender_index].flags;
                if flags & (CharacterFlags::Body.bits() | CharacterFlags::Immortal.bits()) == 0 {
                    driver::skill::cast_curse_effect(
                        self,
                        attacker_index,
                        defender_index,
                        skills::SK_CURSE,
                        false,
                    );
                }
            }
            SeyanRune::Corrosion => {
                apply_corrosion_stack(
                    &self.map,
                    &mut self.items,
                    &self.item_templates,
                    &mut self.characters,
                    &mut self.effects,
                    attacker_index,
                    defender_index,
                );
            }
            SeyanRune::Lifesteal => {
                let rank = points2rank(self.characters[attacker_index].points.max(0) as u32) as i32;
                apply_primary_hit_talent_heal(
                    &mut self.characters,
                    attacker_index,
                    rank + RUNE_LIFESTEAL_FLAT,
                );
            }
        }
    }
}
/// Port of `get_fight_skill(int cn)` from `svr_do.cpp`
///
/// Calculate effective fighting skill based on character's skills and attributes.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Character index whose fight skill should be read.
///
/// # Returns
///
/// * Effective weapon/fight skill value used by melee combat resolution.
pub(crate) fn get_fight_skill(characters: &[core::types::Character], cn: usize) -> i32 {
    i32::from(characters[cn].skill[skills::SK_WEAPON][5])
}

/// Calculates the physical dodge chance for a defender.
///
/// Only player characters in the Mercenary, Warrior, or Sorcerer lineage
/// receive this short-term dodge chance.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `co` - Defender character index.
///
/// # Returns
///
/// * Dodge chance as a percent in `0..=100`.
fn physical_dodge_percent(characters: &[core::types::Character], co: usize) -> i32 {
    let character = &characters[co];
    let is_player = (character.flags & CharacterFlags::Player.bits()) != 0;
    if !is_player || !traits::is_mercenary_line(character.kindred) {
        return 0;
    }

    let mut percent = MERCENARY_BASE_DODGE_PERCENT;
    let additional_dodge = talent_dodge_bonuses(Class::from(character.kindred), &character.future1);
    percent += additional_dodge;
    percent.clamp(0, MERCENARY_MAX_DODGE_CHANCE)
}

/// Rolls whether a defender dodges a physical attack.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `co` - Defender character index.
///
/// # Returns
///
/// * `true` when the defender's physical dodge chance succeeds.
fn dodges_physical_attack(characters: &[core::types::Character], co: usize) -> bool {
    let percent = physical_dodge_percent(characters, co);
    GameState::percent_roll_succeeds(percent, helpers::random_mod_i32(MERCENARY_MAX_DODGE_CHANCE))
}

/// Calculates the chance for a defender to parry a landed physical attack.
///
/// Only characters that have learned Parry (via the Gunpowder Flash
/// talent) can parry; the chance grows by 3% per full 10 points of the
/// modified Parry skill, capped at [`PARRY_MAX_CHANCE_PERCENT`].
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `co` - Defender character index.
///
/// # Returns
///
/// * Parry chance as a percent in `0..=PARRY_MAX_CHANCE_PERCENT`.
fn parry_percent(characters: &[core::types::Character], co: usize) -> i32 {
    let skill = &characters[co].skill[skills::SK_PARRY];
    // `[5]` is clamped to at least 1 for every skill, so gate on the learned base.
    if skill[0] == 0 {
        return 0;
    }
    (i32::from(skill[5]) / 10 * PARRY_PERCENT_PER_10_SKILL).clamp(0, PARRY_MAX_CHANCE_PERCENT)
}

/// Rolls whether a defender parries a landed physical attack.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `co` - Defender character index.
///
/// # Returns
///
/// * `true` when the defender's Parry chance succeeds.
fn parries_physical_attack(characters: &[core::types::Character], co: usize) -> bool {
    let percent = parry_percent(characters, co);
    percent > 0
        && GameState::percent_roll_succeeds(
            percent,
            helpers::random_mod_i32(MERCENARY_MAX_DODGE_CHANCE),
        )
}

/// Returns the `do_hurt` damage type for a landed physical attack,
/// rolling the defender's Parry.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `co` - Defender character index.
///
/// # Returns
///
/// * `0` (melee) or `0 | PARRY_BIT` when the hit was parried.
fn melee_hurt_type(characters: &[core::types::Character], co: usize) -> i32 {
    if parries_physical_attack(characters, co) {
        log::info!("Character {} parried a blow!", characters[co].get_name());
        PARRY_BIT
    } else {
        0
    }
}

/// Rolls whether an attacker's landed physical attack is a critical strike.
///
/// # Arguments
///
/// * `talent_runtime` - Per-character talent runtime bonuses.
/// * `cn` - Attacker character index.
///
/// # Returns
///
/// * `true` when the attacker's talent-derived crit chance succeeds.
fn rolls_critical_strike(
    talent_runtime: &[crate::game_state::TalentRuntimeBonuses],
    cn: usize,
) -> bool {
    let percent = talent_runtime[cn].crit_chance_percent;
    GameState::percent_roll_succeeds(percent, helpers::random_mod_i32(MERCENARY_MAX_DODGE_CHANCE))
}

/// Port of `do_enemy(int cn, char* npc, char* victim)` from `svr_do.cpp`.
///
/// Adds or removes an NPC enemy relationship from the god command flow.
/// When `victim` is empty, the NPC's current enemy list is shown instead.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index of the caller issuing the command.
/// * `npc` - Character id or partial name of the NPC whose enemy list is being changed.
/// * `victim` - Character id or partial name of the target to add or remove.
pub(crate) fn do_enemy(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    npc: &str,
    victim: &str,
) {
    if npc.is_empty() {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "Make whom the enemy of whom?\n",
        );
        return;
    }

    let Some(co) = resolve_char_target(characters, outbox, cn, npc, CharTargetKind::Npc) else {
        return;
    };

    // Only works on NPCs
    let is_player = (characters[co].flags & CharacterFlags::Player.bits()) != 0;
    if is_player {
        let name = characters[co].get_name().to_owned();
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            &format!("#ENEMY only works on NPCs; {} is a player.\n", name),
        );
        return;
    }

    if victim.is_empty() {
        // list enemies
        driver::npc_list_enemies(characters, outbox, co, cn);
        return;
    }

    let Some(cv) = resolve_char_target(characters, outbox, cn, victim, CharTargetKind::Any) else {
        return;
    };

    if driver::npc_is_enemy(&characters[co], &characters[cv], cv) {
        if !driver::npc_remove_enemy(characters, co, cv) {
            let vname = characters[cv].get_name().to_owned();
            let cname = characters[co].get_name().to_owned();
            do_character_log(
                characters,
                outbox,
                cn,
                FontColor::Red,
                &format!("Can't remove {} from {}'s enemy list!\n", vname, cname),
            );
            log::error!(
                "#ENEMY failed to remove {} from {}'s enemy list.",
                vname,
                cname
            );
        } else {
            let vname = characters[cv].get_name().to_owned();
            let cname = characters[co].get_name().to_owned();
            do_character_log(
                characters,
                outbox,
                cn,
                FontColor::Yellow,
                &format!("Removed {} from {}'s enemy list.\n", vname, cname),
            );
            log::info!("IMP: Removed {} from {}'s enemy list.", vname, cname);
        }
        return;
    }

    // Refuse if same group
    let same_group = characters[co].data[core::constants::CHD_GROUP]
        == characters[cv].data[core::constants::CHD_GROUP];
    if same_group {
        let cname = characters[co].get_name().to_owned();
        let vname = characters[cv].get_name().to_owned();
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            &format!("{} refuses to fight {}.\n", cname, vname),
        );
        return;
    }

    if !driver::npc_add_enemy(characters, globals, co, cv, true) {
        let cname = characters[co].get_name().to_owned();
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            &format!("{} can't handle any more enemies.\n", cname),
        );
        return;
    }

    // If caller has text[1], make NPC say its text[1] with victim name substitution
    let caller_has_text1 = !c_string_to_str(&characters[cn].text[1]).is_empty();
    if caller_has_text1 {
        let victim_name = characters[cv].get_name().to_owned();
        driver::npc_saytext_n(map, characters, outbox, co, 1, Some(&victim_name));
    }

    // Log chlogs via info for now
    let vname = characters[cv].get_name().to_owned();
    let cname = characters[co].get_name().to_owned();
    log::info!("IMP: Made {} an enemy of {}", vname, cname);
    log::info!(
        "Added {} to kill list (#ENEMY by {})",
        vname,
        characters[cn].get_name().to_owned()
    );

    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("{} is now an enemy of {}.\n", vname, cname),
    );
}

/// Advances a landed primary-hit talent counter and returns a proc when due.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `talent_primary_hit_counts` - Per-character primary-hit counters for talents.
/// * `attacker_index` - Character index whose landed attack should count.
///
/// # Returns
///
/// * `Some(kind)` on the hit that triggers the passive.
/// * `None` when no proc is learned or the counter has not reached its threshold.
fn trigger_primary_hit_talent_proc(
    characters: &[core::types::Character],
    talent_primary_hit_counts: &mut [u8],
    attacker_index: usize,
) -> Option<TalentPrimaryHitProcKind> {
    let character = &characters[attacker_index];
    let is_player = (character.flags & CharacterFlags::Player.bits()) != 0;
    if !is_player {
        return None;
    }

    let proc = talent_primary_hit_proc(Class::from(character.kindred), &character.future1)?;
    if proc.every_hits == 0 {
        return None;
    }

    let count = &mut talent_primary_hit_counts[attacker_index];
    *count = count.saturating_add(1);
    if *count < proc.every_hits {
        return None;
    }

    *count = 0;
    Some(proc.kind)
}

/// Applies the heal side of a landed primary-hit talent proc.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `attacker_index` - Character index to heal.
/// * `hp` - Whole HP to restore.
fn apply_primary_hit_talent_heal(
    characters: &mut [core::types::Character],
    attacker_index: usize,
    hp: i32,
) {
    if hp <= 0 {
        return;
    }

    characters[attacker_index].a_hp += hp.saturating_mul(1000);
    let max_hp = i32::from(characters[attacker_index].hp[5]) * 1000;
    if characters[attacker_index].a_hp > max_hp {
        characters[attacker_index].a_hp = max_hp;
    }
}

/// Returns the attacker's active Seyan'Du rune, if applicable.
///
/// Only Seyan'Du players have an active rune loadout.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Character index to check.
///
/// # Returns
///
/// * `Some(rune)` when `cn` is a Seyan'Du player with a rune active.
fn active_seyan_rune(characters: &[core::types::Character], cn: usize) -> Option<SeyanRune> {
    let character = &characters[cn];
    let is_player = (character.flags & CharacterFlags::Player.bits()) != 0;
    if !is_player || Class::from(character.kindred) != Class::SeyanDu {
        return None;
    }
    crate::player::seyan_runes::active_rune(character)
}

/// Returns the current Corrosion rune stack magnitude on `co`, if any.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `co` - Character index to inspect.
///
/// # Returns
///
/// * The stacked WV/AV reduction magnitude, or `0` if not present.
fn corrosion_magnitude(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    co: usize,
) -> i32 {
    for n in 0..20 {
        let idx = characters[co].spell[n] as usize;
        if idx != 0 && items[idx].temp == SK_RUNE_CORROSION as u16 {
            return items[idx].power as i32;
        }
    }
    0
}

/// Applies or refreshes the Corrosion rune's stacking WV/AV debuff on `co`.
///
/// Re-attaching with the same `temp` marker relies on `add_spell`'s
/// existing same-source overwrite behavior to replace the prior stack
/// instead of occupying an extra spell slot per hit.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `cn` - Attacker character index.
/// * `co` - Defender character index.
fn apply_corrosion_stack(
    map: &[core::types::Map],
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    cn: usize,
    co: usize,
) {
    let magnitude =
        (corrosion_magnitude(items, characters, co) + RUNE_CORROSION_STEP).min(RUNE_CORROSION_MAX);

    let Some(in_idx) = crate::god::God::create_item(items, item_templates, characters, 1) else {
        log::error!("god_create_item failed in apply_corrosion_stack");
        return;
    };

    {
        let item = &mut items[in_idx];
        let mut name_bytes = [0u8; 40];
        let name = b"Corrosion";
        let len = name.len().min(40);
        name_bytes[..len].copy_from_slice(&name[..len]);
        item.name = name_bytes;
        item.flags |= ItemFlags::IF_SPELL.bits();
        item.sprite[1] = 89;
        item.duration = (core::constants::TICKS * 10) as u32;
        item.active = (core::constants::TICKS * 10) as u32;
        item.temp = SK_RUNE_CORROSION as u16;
        item.power = magnitude.max(1) as u32;
        item.armor[1] = -(magnitude as i8);
        item.weapon[1] = -(magnitude as i8);
        item.data[0] = cn as u32;
    }

    driver::skill::add_spell(map, items, characters, co, in_idx);
    crate::effect::EffectManager::fx_add_effect(
        effects,
        5,
        0,
        i32::from(characters[co].x),
        i32::from(characters[co].y),
        0,
    );
}

/// Port of `do_char_can_flee(int cn)` from `svr_do.cpp`
///
/// Check if a character can flee from combat.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index attempting to flee.
///
/// # Returns
///
/// * `true` if the character can flee and enemies were cleared.
/// * `false` if combat pressure or the escape timer prevents fleeing.
pub(crate) fn do_char_can_flee(
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) -> bool {
    // First, remove stale enemy entries where the relation is not mutual
    for m in 0..4 {
        let co = characters[cn].enemy[m] as usize;
        if co != 0 && characters[co].current_enemy as usize != cn {
            characters[cn].enemy[m] = 0;
        }
    }
    for m in 0..4 {
        let co = characters[cn].enemy[m] as usize;
        if co != 0 && characters[co].attack_cn as usize != cn {
            characters[cn].enemy[m] = 0;
        }
    }

    // If no enemies remain, fleeing succeeds
    let no_enemies = {
        let e0 = characters[cn].enemy[0];
        let e1 = characters[cn].enemy[1];
        let e2 = characters[cn].enemy[2];
        let e3 = characters[cn].enemy[3];
        e0 == 0 && e1 == 0 && e2 == 0 && e3 == 0
    };
    if no_enemies {
        return true;
    }

    // If escape timer active, can't flee
    let escape_timer = characters[cn].escape_timer;
    if escape_timer != 0 {
        return false;
    }

    // Sum perception of enemies
    let per = {
        let mut per = 0i32;
        for m in 0..4 {
            let co = characters[cn].enemy[m] as usize;
            if co != 0 {
                per += i32::from(characters[co].skill[skills::SK_PERCEPT][5]);
            }
        }
        per
    };

    let ste = i32::from(characters[cn].skill[skills::SK_STEALTH][5]);

    let mut chance = if per == 0 { 0 } else { ste * 15 / per };

    chance = chance.clamp(0, 18);

    if helpers::random_mod_i32(20) <= chance {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Green,
            "You manage to escape!\n",
        );
        for m in 0..4 {
            characters[cn].enemy[m] = 0;
        }
        remove_enemy(characters, cn);
        return true;
    }

    characters[cn].escape_timer = core::constants::TICKS as u16;
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Red,
        "You cannot escape!\n",
    );

    false
}

/// Port of `do_ransack_corpse(int cn, int co, char *msg)` from `svr_do.cpp`
///
/// Handle looting a corpse.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index inspecting the corpse.
/// * `co` - Corpse owner character index whose inventory is being inspected.
/// * `msg` - Message template used when reporting discovered loot hints.
pub(crate) fn do_ransack_corpse(
    items: &mut [core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
    msg: &str,
) {
    let sense_skill = i32::from(characters[cn].skill[skills::SK_SENSE][5]);

    // Check for unique weapon in right hand
    let rhand = characters[co].worn[core::constants::WN_RHAND];
    if rhand != 0 {
        let unique = if (rhand as usize) < items.len() {
            items[rhand as usize].is_unique()
        } else {
            false
        };
        if unique && sense_skill > helpers::random_mod_i32(200) {
            let message = msg.replacen("%s", "a rare weapon", 1);
            do_character_log(characters, outbox, cn, FontColor::Yellow, &message);
        }
    }

    // Iterate inventory slots
    for n in 0..40 {
        let in_idx = characters[co].item[n];
        if in_idx == 0 {
            continue;
        }

        let (flags, temp, placement, unique) = if (in_idx as usize) < items.len() {
            let it = &mut items[in_idx as usize];
            (it.flags, it.temp, it.placement, it.is_unique())
        } else {
            (0u64, 0u16, 0u16, false)
        };

        if (flags & ItemFlags::IF_MAGIC.bits()) == 0 {
            continue;
        }

        if unique && sense_skill > helpers::random_mod_i32(200) {
            let message = msg.replacen("%s", "a rare weapon", 1);
            do_character_log(characters, outbox, cn, FontColor::Yellow, &message);
            continue;
        }

        // scrolls: ranges 699-716, 175-178, 181-189
        let is_scroll = (699..=716).contains(&i32::from(temp))
            || (175..=178).contains(&i32::from(temp))
            || (181..=189).contains(&i32::from(temp));
        if is_scroll && sense_skill > helpers::random_mod_i32(200) {
            let message = msg.replacen("%s", "a magical scroll", 1);
            do_character_log(characters, outbox, cn, FontColor::Yellow, &message);
            continue;
        }

        // potions: explicit list
        let is_potion = matches!(
            i32::from(temp),
            101 | 102 | 127 | 131 | 135 | 148 | 224 | 273 | 274 | 449
        );
        if is_potion && sense_skill > helpers::random_mod_i32(200) {
            let message = msg.replacen("%s", "a magical potion", 1);
            do_character_log(characters, outbox, cn, FontColor::Yellow, &message);
            continue;
        }

        // belt / placement check
        if (placement & core::constants::PL_BELT) != 0 && sense_skill > helpers::random_mod_i32(200)
        {
            let message = msg.replacen("%s", "a magical belt", 1);
            do_character_log(characters, outbox, cn, FontColor::Yellow, &message);
            continue;
        }
    }
}

/// Port of `add_enemy(int cn, int co)` from `svr_do.c`
///
/// Simple function to add `co` to `cn`'s enemy array (NOT the same as npc_add_enemy).
/// This does NOT set attack_cn or any other state - just tracks who is fighting whom.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Character index receiving the enemy entry.
/// * `co` - Character index to add as an enemy.
pub(crate) fn add_enemy(characters: &mut [core::types::Character], cn: usize, co: usize) {
    // Check if co is already in the enemy list
    if characters[cn].enemy[0] as usize != co
        && characters[cn].enemy[1] as usize != co
        && characters[cn].enemy[2] as usize != co
        && characters[cn].enemy[3] as usize != co
    {
        // Add to first empty slot
        if characters[cn].enemy[0] == 0 {
            characters[cn].enemy[0] = co as u16;
        } else if characters[cn].enemy[1] == 0 {
            characters[cn].enemy[1] = co as u16;
        } else if characters[cn].enemy[2] == 0 {
            characters[cn].enemy[2] = co as u16;
        } else if characters[cn].enemy[3] == 0 {
            characters[cn].enemy[3] = co as u16;
        }
    }
}

/// Removes a character from every enemy list in the world.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `co` - Character index to remove from all enemy arrays.
pub(crate) fn remove_enemy(characters: &mut [core::types::Character], co: usize) {
    for n in 1..core::constants::MAXCHARS {
        for m in 0..4 {
            if characters[n].enemy[m] as usize == co {
                characters[n].enemy[m] = 0;
            }
        }
    }
}

/// Port of `may_attack_msg(int cn, int co, int msg)` from `svr_do.cpp`
///
/// Check if character cn may attack character co.
/// If msg is true, tell cn why they can't attack (if applicable).
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Attacker character index
/// * `co` - Target character index  
/// * `msg` - Whether to display messages explaining why attack is not allowed
///
/// # Returns
///
/// * `true` if the attack is allowed.
/// * `false` if PvP, safety, map, or rank rules block the attack.
pub(crate) fn may_attack_msg(
    map: &[core::types::Map],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
    msg: bool,
) -> bool {
    may_attack_impl(map, characters, outbox, cn, co, msg, true)
}

/// Checks whether an area-of-effect splash from `cn` may hit `co`.
///
/// Same rules as [`Self::may_attack_msg`] without the unsafe-god bypass, so
/// a god's splash (or splash onto a god) never catches characters a
/// regular player could not attack. Explicitly targeted attacks keep the
/// god override.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Caster/attacker character index.
/// * `co` - Character caught in the area.
///
/// # Returns
///
/// * `true` if the splash may affect `co`.
pub(crate) fn may_aoe_attack(
    map: &[core::types::Map],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) -> bool {
    may_attack_impl(map, characters, outbox, cn, co, false, false)
}

/// Shared implementation of [`Self::may_attack_msg`] and [`Self::may_aoe_attack`].
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Attacker character index.
/// * `co` - Target character index.
/// * `msg` - Whether to display messages explaining why attack is not allowed.
/// * `god_override` - Whether unsafe gods bypass all attack rules.
///
/// # Returns
///
/// * `true` if the attack is allowed.
fn may_attack_impl(
    map: &[core::types::Map],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
    msg: bool,
    god_override: bool,
) -> bool {
    use core::constants::*;

    // Sanity checks
    if cn == 0 || cn >= MAXCHARS || co == 0 || co >= MAXCHARS {
        return true;
    }
    if characters[cn].used == 0 || characters[co].used == 0 {
        return true;
    }

    // Unsafe gods may attack anyone
    if god_override
        && (characters[cn].flags & CharacterFlags::God.bits()) != 0
        && (characters[cn].flags & CharacterFlags::Safe.bits()) == 0
    {
        return true;
    }

    // Unsafe gods may be attacked by anyone
    if god_override
        && (characters[co].flags & CharacterFlags::God.bits()) != 0
        && (characters[co].flags & CharacterFlags::Safe.bits()) == 0
    {
        return true;
    }

    let mut cn_actual = cn;
    let mut co_actual = co;

    // Player companion? Act as if trying to attack the master instead
    if i32::from(characters[cn].temp) == CT_COMPANION && characters[cn].data[CHD_COMPANION] == 0 {
        cn_actual = characters[cn].data[CHD_MASTER] as usize;
        if cn_actual == 0 || cn_actual >= MAXCHARS || characters[cn_actual].used == 0 {
            return true;
        }
    }

    // NPCs may attack anyone, anywhere
    if (characters[cn_actual].flags & CharacterFlags::Player.bits()) == 0 {
        return true;
    }

    // Zoetje (special driver 4) runs the starting-area tutorial.
    if characters[co].data[25] == 4 && (characters[co].flags & CharacterFlags::Player.bits()) == 0 {
        if msg {
            let co_name = characters[co].get_name().to_owned();
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!("{co_name} is under the protection of the gods.\n"),
            );
        }
        return false;
    }

    // Check for NOFIGHT
    let m1 = (i32::from(characters[cn_actual].x) + i32::from(characters[cn_actual].y) * SERVER_MAPX)
        as usize;
    let m2 = (i32::from(characters[co_actual].x) + i32::from(characters[co_actual].y) * SERVER_MAPX)
        as usize;

    if ((map[m1].flags | map[m2].flags) & MF_NOFIGHT) != 0 {
        if msg {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                "You can't attack anyone here!\n",
            );
        }
        return false;
    }

    // Player companion target? Act as if trying to attack the master instead
    if i32::from(characters[co_actual].temp) == CT_COMPANION
        && characters[co_actual].data[CHD_COMPANION] == 0
    {
        co_actual = characters[co_actual].data[CHD_MASTER] as usize;
        if co_actual == 0 || co_actual >= MAXCHARS || characters[co_actual].used == 0 {
            return true;
        }
    }

    // Check for player-npc (OK)
    if (characters[cn_actual].flags & CharacterFlags::Player.bits()) == 0
        || (characters[co_actual].flags & CharacterFlags::Player.bits()) == 0
    {
        return true;
    }

    // Both are players. Check for Arena (OK)
    if ((map[m1].flags & map[m2].flags) & u64::from(MF_ARENA)) != 0 {
        return true;
    }

    // Check if aggressor is purple
    if (characters[cn_actual].kindred & traits::KIN_PURPLE as i32) == 0 {
        if msg {
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                "You can't attack other players! You're not a follower of the Purple One.\n",
            );
        }
        return false;
    }

    // Check if victim is purple
    if (characters[co_actual].kindred & traits::KIN_PURPLE as i32) == 0 {
        if msg {
            let co_name = characters[co_actual].get_name();
            let pronoun = if (characters[co_actual].kindred & traits::KIN_MALE as i32) != 0 {
                "He"
            } else {
                "She"
            };
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!(
                    "{} is not a follower of the Purple One. {} is protected.\n",
                    co_name, pronoun
                ),
            );
        }
        return false;
    }

    if helpers::absrankdiff(&characters[cn_actual], &characters[co_actual])
        > core::constants::ATTACK_RANGE as u32
    {
        if msg {
            let co_name = characters[co_actual].get_name();
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Red,
                &format!(
                    "You're not allowed to attack {}. The rank difference is too large.\n",
                    co_name
                ),
            );
        }
        return false;
    }

    true
}

/// Port of `remember_pvp(int cn, int co)` from `svr_do.cpp`
///
/// Remember PvP attacks for tracking purposes.
/// Stores the victim and time of attack in the attacker's data fields.
/// Arena attacks don't count.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `cn` - Attacker character index
/// * `co` - Victim character index
pub fn remember_pvp(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    cn: usize,
    co: usize,
) {
    let m = (i32::from(characters[cn].x)
        + i32::from(characters[cn].y) * core::constants::SERVER_MAPX) as usize;

    // Arena attacks don't count
    if (map[m].flags & u64::from(core::constants::MF_ARENA)) != 0 {
        return;
    }

    // Sanity checks for cn
    if cn == 0 || cn >= core::constants::MAXCHARS || characters[cn].used == 0 {
        return;
    }

    let mut cn_actual = cn;

    // Substitute master for companion
    if (characters[cn].flags & CharacterFlags::Body.bits()) != 0 {
        cn_actual = characters[cn].data[core::constants::CHD_MASTER] as usize;
    }

    // Must be a valid player
    if cn_actual == 0 || cn_actual >= core::constants::MAXCHARS {
        return;
    }
    if (characters[cn_actual].flags & CharacterFlags::Player.bits()) == 0 {
        return;
    }
    if (characters[cn_actual].kindred & traits::KIN_PURPLE as i32) == 0 {
        return;
    }

    // Sanity checks for co
    if co == 0 || co >= core::constants::MAXCHARS || characters[co].used == 0 {
        return;
    }

    let mut co_actual = co;

    // Substitute master for companion
    if (characters[co].flags & CharacterFlags::Body.bits()) != 0 {
        co_actual = characters[co].data[core::constants::CHD_MASTER] as usize;
    }

    // Must be a valid player
    if co_actual == 0 || co_actual >= core::constants::MAXCHARS {
        return;
    }
    if (characters[co_actual].flags & CharacterFlags::Player.bits()) == 0 {
        return;
    }

    // Can't attack self
    if cn_actual == co_actual {
        return;
    }

    // Record the attack
    let ticker = globals.ticker;
    characters[cn_actual].data[core::constants::CHD_ATTACKTIME] = ticker;
    characters[cn_actual].data[core::constants::CHD_ATTACKVICT] = co_actual as i32;
}

/// Port of `do_spellignore(int cn)` from `svr_do.cpp`
///
/// Toggle the CF_SPELLIGNORE flag for a character.
/// When set, the character will not fight back if spelled.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index
pub(crate) fn do_spellignore(
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    if (characters[cn].flags & CharacterFlags::SpellIgnore.bits()) != 0 {
        characters[cn].flags &= !CharacterFlags::SpellIgnore.bits();
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            "You will now fight back if someone attacks you with a spell.\n",
        );
    } else {
        characters[cn].flags |= CharacterFlags::SpellIgnore.bits();
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            "You will no longer fight back if someone attacks you with a spell.\n",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{add_test_player, with_test_gs};
    use core::constants::{CharacterFlags, SERVER_MAPX, USE_ACTIVE};
    use core::talent_trees::mercenary;
    use core::talent_trees::{TalentRef, tree_for};

    fn named_slot(class: Class, name: &str) -> TalentRef {
        tree_for(class)
            .unwrap()
            .nodes
            .iter()
            .find(|node| node.name == name)
            .unwrap_or_else(|| panic!("missing talent node '{name}'"))
            .slot
    }

    fn seed_character(gs: &mut GameState, cn: usize, flags: u64, kindred: i32) {
        gs.characters[cn] = core::types::Character::default();
        gs.characters[cn].used = USE_ACTIVE;
        gs.characters[cn].flags = flags;
        gs.characters[cn].kindred = kindred;
    }

    fn spend_talent(gs: &mut GameState, cn: usize, slot: core::talent_trees::TalentRef) {
        gs.characters[cn].future1[slot.layer as usize] |= slot.mask;
    }

    #[test]
    fn blade_dance_passive_triples_surround_damage_only_when_learned() {
        with_test_gs(|gs| {
            let (cn, _) = add_test_player(gs);
            gs.characters[cn].flags |= CharacterFlags::Infrared.bits();
            gs.characters[cn].weapon = 20;
            gs.characters[cn].skill[skills::SK_WEAPON][5] = 100;
            gs.characters[cn].skill[skills::SK_SURROUND][0] = 1;
            gs.characters[cn].skill[skills::SK_SURROUND][5] = 100;

            for (co, x, y) in [(2, 11, 10), (3, 10, 11)] {
                seed_character(gs, co, 0, 0);
                gs.characters[co].x = x;
                gs.characters[co].y = y;
                gs.characters[co].attack_cn = cn as u16;
                gs.map[x as usize + y as usize * SERVER_MAPX as usize].ch = co as u32;
            }

            for (learned, multiplier) in [(0, 1), (1, 3)] {
                gs.characters[cn].skill[skills::SK_BLADE_DANCE][0] = learned;
                let mut hit = false;
                for _ in 0..100 {
                    gs.characters[2].a_hp = 1_000_000;
                    gs.characters[3].a_hp = 1_000_000;
                    gs.do_attack(cn, 2, true);
                    let splash_damage = 1_000_000 - gs.characters[3].a_hp;
                    if splash_damage > 0 {
                        let primary_damage = (1_000_000 - gs.characters[2].a_hp) / 250;
                        let base_damage = primary_damage - 20;
                        assert_eq!(
                            splash_damage,
                            (base_damage - base_damage / 4) * multiplier * 250
                        );
                        hit = true;
                        break;
                    }
                }
                assert!(hit, "expected a successful Surround Hit");
            }
        });
    }

    #[test]
    fn players_may_not_attack_zoetje() {
        with_test_gs(|gs| {
            seed_character(gs, 1, CharacterFlags::Player.bits(), 0);
            seed_character(gs, 2, 0, 0);
            seed_character(gs, 3, 0, 0);
            gs.characters[2].data[25] = 4;

            assert!(!super::may_attack_msg(
                &gs.map,
                &gs.characters,
                &mut gs.outbox,
                1,
                2,
                false
            ));
            assert!(super::may_attack_msg(
                &gs.map,
                &gs.characters,
                &mut gs.outbox,
                1,
                3,
                false
            ));
        });
    }

    #[test]
    fn god_aoe_spares_players_but_hits_npcs() {
        with_test_gs(|gs| {
            let god = CharacterFlags::Player.bits() | CharacterFlags::God.bits();
            seed_character(gs, 1, god, 0);
            seed_character(gs, 2, CharacterFlags::Player.bits(), 0);
            seed_character(gs, 3, 0, 0);

            assert!(
                super::may_attack_msg(&gs.map, &gs.characters, &mut gs.outbox, 1, 2, false),
                "direct god attack keeps override"
            );
            assert!(
                !super::may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, 1, 2),
                "god splash must spare players"
            );
            assert!(
                super::may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, 1, 3),
                "god splash still hits NPCs"
            );
            assert!(
                !super::may_aoe_attack(&gs.map, &gs.characters, &mut gs.outbox, 2, 1),
                "player splash must spare gods"
            );
        });
    }

    #[test]
    fn physical_dodge_percent_applies_to_player_mercenary_line_only() {
        with_test_gs(|gs| {
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_MERCENARY as i32,
            );
            seed_character(
                gs,
                2,
                CharacterFlags::Player.bits(),
                traits::KIN_WARRIOR as i32,
            );
            seed_character(
                gs,
                3,
                CharacterFlags::Player.bits(),
                traits::KIN_SORCERER as i32,
            );
            seed_character(
                gs,
                4,
                CharacterFlags::Player.bits(),
                traits::KIN_TEMPLAR as i32,
            );
            seed_character(gs, 5, 0, traits::KIN_MERCENARY as i32);

            assert_eq!(super::physical_dodge_percent(&gs.characters, 1), 10);
            assert_eq!(super::physical_dodge_percent(&gs.characters, 2), 10);
            assert_eq!(super::physical_dodge_percent(&gs.characters, 3), 10);
            assert_eq!(super::physical_dodge_percent(&gs.characters, 4), 0);
            assert_eq!(super::physical_dodge_percent(&gs.characters, 5), 0);
        });
    }

    #[test]
    fn physical_dodge_percent_includes_dodge_boost_talents() {
        with_test_gs(|gs| {
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_MERCENARY as i32,
            );

            assert_eq!(super::physical_dodge_percent(&gs.characters, 1), 10);

            spend_talent(gs, 1, mercenary::DODGE_BOOST_1);
            assert_eq!(super::physical_dodge_percent(&gs.characters, 1), 15);

            spend_talent(gs, 1, mercenary::DODGE_BOOST_2);
            assert_eq!(super::physical_dodge_percent(&gs.characters, 1), 20);
        });
    }

    #[test]
    fn physical_dodge_percent_ignores_npc_talent_bits() {
        with_test_gs(|gs| {
            seed_character(gs, 1, 0, traits::KIN_SORCERER as i32);
            spend_talent(gs, 1, mercenary::DODGE_BOOST_1);
            spend_talent(gs, 1, mercenary::DODGE_BOOST_2);

            assert_eq!(super::physical_dodge_percent(&gs.characters, 1), 0);
        });
    }

    #[test]
    fn parry_percent_grows_three_per_ten_skill_once_learned() {
        with_test_gs(|gs| {
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_WARRIOR as i32,
            );
            gs.characters[1].skill[skills::SK_PARRY][5] = 100;
            assert_eq!(
                super::parry_percent(&gs.characters, 1),
                0,
                "unlearned Parry never triggers"
            );

            gs.characters[1].skill[skills::SK_PARRY][0] = 1;
            for (modified, percent) in [(1, 0), (10, 3), (19, 3), (100, 30), (105, 30), (110, 33)] {
                gs.characters[1].skill[skills::SK_PARRY][5] = modified;
                assert_eq!(
                    super::parry_percent(&gs.characters, 1),
                    percent,
                    "modified skill {modified}"
                );
            }

            gs.characters[1].skill[skills::SK_PARRY][5] = 400;
            assert_eq!(
                super::parry_percent(&gs.characters, 1),
                PARRY_MAX_CHANCE_PERCENT
            );
        });
    }

    #[test]
    fn primary_hit_proc_triggers_on_fifth_landed_hit() {
        with_test_gs(|gs| {
            let renewing = named_slot(Class::Templar, "Renewing Strikes");
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_TEMPLAR as i32,
            );
            spend_talent(gs, 1, renewing);

            for _ in 0..4 {
                assert_eq!(
                    super::trigger_primary_hit_talent_proc(
                        &gs.characters,
                        &mut gs.talent_primary_hit_counts,
                        1
                    ),
                    None
                );
            }
            assert_eq!(
                super::trigger_primary_hit_talent_proc(
                    &gs.characters,
                    &mut gs.talent_primary_hit_counts,
                    1
                ),
                Some(TalentPrimaryHitProcKind::HealSelfHp { hp: 50 })
            );
            assert_eq!(gs.talent_primary_hit_counts[1], 0);
        });
    }

    #[test]
    fn primary_hit_proc_returns_damage_choice() {
        with_test_gs(|gs| {
            let judgment = named_slot(Class::Templar, "Judgment Strikes");
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_TEMPLAR as i32,
            );
            spend_talent(gs, 1, judgment);
            gs.talent_primary_hit_counts[1] = 4;

            assert_eq!(
                super::trigger_primary_hit_talent_proc(
                    &gs.characters,
                    &mut gs.talent_primary_hit_counts,
                    1
                ),
                Some(TalentPrimaryHitProcKind::DamageTarget { damage: 25 })
            );
        });
    }

    #[test]
    fn primary_hit_proc_ignores_npc_talent_bits() {
        with_test_gs(|gs| {
            let renewing = named_slot(Class::Templar, "Renewing Strikes");
            seed_character(gs, 1, 0, traits::KIN_TEMPLAR as i32);
            spend_talent(gs, 1, renewing);
            gs.talent_primary_hit_counts[1] = 4;

            assert_eq!(
                super::trigger_primary_hit_talent_proc(
                    &gs.characters,
                    &mut gs.talent_primary_hit_counts,
                    1
                ),
                None
            );
        });
    }

    #[test]
    fn primary_hit_proc_heal_clamps_to_max_hp() {
        with_test_gs(|gs| {
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_TEMPLAR as i32,
            );
            gs.characters[1].hp[5] = 100;
            gs.characters[1].a_hp = 90_000;

            super::apply_primary_hit_talent_heal(&mut gs.characters, 1, 50);

            assert_eq!(gs.characters[1].a_hp, 100_000);
        });
    }

    #[test]
    fn percent_roll_succeeds_inside_percent_boundary() {
        assert!(GameState::percent_roll_succeeds(10, 0));
        assert!(GameState::percent_roll_succeeds(10, 9));
        assert!(!GameState::percent_roll_succeeds(10, 10));
        assert!(!GameState::percent_roll_succeeds(0, 0));
        assert!(GameState::percent_roll_succeeds(100, 99));
    }

    #[test]
    fn rolls_critical_strike_respects_talent_runtime_chance() {
        with_test_gs(|gs| {
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_MERCENARY as i32,
            );

            gs.talent_runtime[1].crit_chance_percent = 0;
            assert!(!super::rolls_critical_strike(&gs.talent_runtime, 1));

            gs.talent_runtime[1].crit_chance_percent = 100;
            assert!(super::rolls_critical_strike(&gs.talent_runtime, 1));
        });
    }

    #[test]
    fn active_seyan_rune_requires_player_and_seyan_du_class() {
        with_test_gs(|gs| {
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_SEYAN_DU as i32,
            );
            gs.characters[1].future3[3] = 2;
            assert_eq!(
                super::active_seyan_rune(&gs.characters, 1),
                Some(SeyanRune::Corrosion)
            );

            // NPC with the same kindred: no rune (player-only mechanic).
            seed_character(gs, 2, 0, traits::KIN_SEYAN_DU as i32);
            gs.characters[2].future3[3] = 2;
            assert_eq!(super::active_seyan_rune(&gs.characters, 2), None);

            // Player of a different class: no rune.
            seed_character(
                gs,
                3,
                CharacterFlags::Player.bits(),
                traits::KIN_MERCENARY as i32,
            );
            gs.characters[3].future3[3] = 2;
            assert_eq!(super::active_seyan_rune(&gs.characters, 3), None);
        });
    }

    #[test]
    fn corrosion_magnitude_reads_existing_stack() {
        with_test_gs(|gs| {
            gs.item_templates[1].used = USE_ACTIVE;
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_SEYAN_DU as i32,
            );
            seed_character(gs, 2, 0, traits::KIN_MONSTER as i32);

            assert_eq!(super::corrosion_magnitude(&gs.items, &gs.characters, 2), 0);
            super::apply_corrosion_stack(
                &gs.map,
                &mut gs.items,
                &gs.item_templates,
                &mut gs.characters,
                &mut gs.effects,
                1,
                2,
            );
            assert_eq!(super::corrosion_magnitude(&gs.items, &gs.characters, 2), 1);
        });
    }

    #[test]
    fn apply_corrosion_stack_stacks_and_caps_without_filling_spell_slots() {
        with_test_gs(|gs| {
            gs.item_templates[1].used = USE_ACTIVE;
            seed_character(
                gs,
                1,
                CharacterFlags::Player.bits(),
                traits::KIN_SEYAN_DU as i32,
            );
            seed_character(gs, 2, 0, traits::KIN_MONSTER as i32);

            for _ in 0..(RUNE_CORROSION_MAX + 10) {
                super::apply_corrosion_stack(
                    &gs.map,
                    &mut gs.items,
                    &gs.item_templates,
                    &mut gs.characters,
                    &mut gs.effects,
                    1,
                    2,
                );
            }

            assert_eq!(
                super::corrosion_magnitude(&gs.items, &gs.characters, 2),
                RUNE_CORROSION_MAX
            );

            let occupied_slots = gs.characters[2].spell.iter().filter(|&&s| s != 0).count();
            assert_eq!(
                occupied_slots, 1,
                "repeated procs must refresh one stack, not fill every spell slot"
            );

            let in_idx = gs.characters[2]
                .spell
                .iter()
                .find(|&&s| s != 0)
                .copied()
                .unwrap() as usize;
            assert_eq!(gs.items[in_idx].armor[1], -(RUNE_CORROSION_MAX as i8));
            assert_eq!(gs.items[in_idx].weapon[1], -(RUNE_CORROSION_MAX as i8));
        });
    }
}
