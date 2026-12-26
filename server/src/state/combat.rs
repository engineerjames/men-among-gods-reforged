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
    /// Port of `get_fight_skill(int cn)` from `svr_do.cpp`
    ///
    /// Calculate effective fighting skill based on character's skills and attributes.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index whose fight skill should be read.
    ///
    /// # Returns
    ///
    /// * Effective weapon/fight skill value used by melee combat resolution.
    pub(crate) fn get_fight_skill(&mut self, cn: usize) -> i32 {
        i32::from(self.characters[cn].skill[skills::SK_WEAPON][5])
    }

    /// Calculates the physical dodge chance for a defender.
    ///
    /// Only player characters in the Mercenary, Warrior, or Sorcerer lineage
    /// receive this short-term dodge chance.
    ///
    /// # Arguments
    ///
    /// * `co` - Defender character index.
    ///
    /// # Returns
    ///
    /// * Dodge chance as a percent in `0..=100`.
    fn physical_dodge_percent(&self, co: usize) -> i32 {
        let character = &self.characters[co];
        let is_player = (character.flags & CharacterFlags::Player.bits()) != 0;
        if !is_player || !traits::is_mercenary_line(character.kindred) {
            return 0;
        }

        let mut percent = MERCENARY_BASE_DODGE_PERCENT;
        let additional_dodge =
            talent_dodge_bonuses(Class::from(character.kindred), &character.future1);
        percent += additional_dodge;
        percent.clamp(0, MERCENARY_MAX_DODGE_CHANCE)
    }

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

    /// Rolls whether a defender dodges a physical attack.
    ///
    /// # Arguments
    ///
    /// * `co` - Defender character index.
    ///
    /// # Returns
    ///
    /// * `true` when the defender's physical dodge chance succeeds.
    fn dodges_physical_attack(&self, co: usize) -> bool {
        let percent = self.physical_dodge_percent(co);
        Self::percent_roll_succeeds(percent, helpers::random_mod_i32(MERCENARY_MAX_DODGE_CHANCE))
    }

    /// Calculates the chance for a defender to parry a landed physical attack.
    ///
    /// Only characters that have learned Parry (via the Gunpowder Flash
    /// talent) can parry; the chance grows by 3% per full 10 points of the
    /// modified Parry skill, capped at [`PARRY_MAX_CHANCE_PERCENT`].
    ///
    /// # Arguments
    ///
    /// * `co` - Defender character index.
    ///
    /// # Returns
    ///
    /// * Parry chance as a percent in `0..=PARRY_MAX_CHANCE_PERCENT`.
    fn parry_percent(&self, co: usize) -> i32 {
        let skill = &self.characters[co].skill[skills::SK_PARRY];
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
    /// * `co` - Defender character index.
    ///
    /// # Returns
    ///
    /// * `true` when the defender's Parry chance succeeds.
    fn parries_physical_attack(&self, co: usize) -> bool {
        let percent = self.parry_percent(co);
        percent > 0
            && Self::percent_roll_succeeds(
                percent,
                helpers::random_mod_i32(MERCENARY_MAX_DODGE_CHANCE),
            )
    }

    /// Returns the `do_hurt` damage type for a landed physical attack,
    /// rolling the defender's Parry.
    ///
    /// # Arguments
    ///
    /// * `co` - Defender character index.
    ///
    /// # Returns
    ///
    /// * `0` (melee) or `0 | PARRY_BIT` when the hit was parried.
    fn melee_hurt_type(&self, co: usize) -> i32 {
        if self.parries_physical_attack(co) {
            log::info!(
                "Character {} parried a blow!",
                self.characters[co].get_name()
            );
            PARRY_BIT
        } else {
            0
        }
    }

    /// Rolls whether an attacker's landed physical attack is a critical strike.
    ///
    /// # Arguments
    ///
    /// * `cn` - Attacker character index.
    ///
    /// # Returns
    ///
    /// * `true` when the attacker's talent-derived crit chance succeeds.
    fn rolls_critical_strike(&self, cn: usize) -> bool {
        let percent = self.talent_runtime[cn].crit_chance_percent;
        Self::percent_roll_succeeds(percent, helpers::random_mod_i32(MERCENARY_MAX_DODGE_CHANCE))
    }

    /// Emits the existing miss feedback for a physical attack.
    ///
    /// # Arguments
    ///
    /// * `cn` - Attacker character index.
    /// * `co` - Defender character index.
    fn emit_attack_miss(&mut self, cn: usize, co: usize) {
        let base_sound = i32::from(self.characters[cn].sound);
        self.do_area_sound(
            co,
            0,
            i32::from(self.characters[co].x),
            i32::from(self.characters[co].y),
            base_sound + 5,
        );
        Self::char_play_sound(self, co, base_sound + 5, -150, 0);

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

    /// Port of `do_enemy(int cn, char* npc, char* victim)` from `svr_do.cpp`.
    ///
    /// Adds or removes an NPC enemy relationship from the god command flow.
    /// When `victim` is empty, the NPC's current enemy list is shown instead.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index of the caller issuing the command.
    /// * `npc` - Character id or partial name of the NPC whose enemy list is being changed.
    /// * `victim` - Character id or partial name of the target to add or remove.
    pub(crate) fn do_enemy(&mut self, cn: usize, npc: &str, victim: &str) {
        if npc.is_empty() {
            self.do_character_log(cn, FontColor::Red, "Make whom the enemy of whom?\n");
            return;
        }

        let Some(co) = self.resolve_char_target(cn, npc, CharTargetKind::Npc) else {
            return;
        };

        // Only works on NPCs
        let is_player = (self.characters[co].flags & CharacterFlags::Player.bits()) != 0;
        if is_player {
            let name = self.characters[co].get_name().to_owned();
            self.do_character_log(
                cn,
                FontColor::Red,
                &format!("#ENEMY only works on NPCs; {} is a player.\n", name),
            );
            return;
        }

        if victim.is_empty() {
            // list enemies
            driver::npc_list_enemies(self, co, cn);
            return;
        }

        let Some(cv) = self.resolve_char_target(cn, victim, CharTargetKind::Any) else {
            return;
        };

        if driver::npc_is_enemy(&self.characters[co], &self.characters[cv], cv) {
            if !driver::npc_remove_enemy(self, co, cv) {
                let vname = self.characters[cv].get_name().to_owned();
                let cname = self.characters[co].get_name().to_owned();
                self.do_character_log(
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
                let vname = self.characters[cv].get_name().to_owned();
                let cname = self.characters[co].get_name().to_owned();
                self.do_character_log(
                    cn,
                    FontColor::Yellow,
                    &format!("Removed {} from {}'s enemy list.\n", vname, cname),
                );
                log::info!("IMP: Removed {} from {}'s enemy list.", vname, cname);
            }
            return;
        }

        // Refuse if same group
        let same_group = self.characters[co].data[core::constants::CHD_GROUP]
            == self.characters[cv].data[core::constants::CHD_GROUP];
        if same_group {
            let cname = self.characters[co].get_name().to_owned();
            let vname = self.characters[cv].get_name().to_owned();
            self.do_character_log(
                cn,
                FontColor::Red,
                &format!("{} refuses to fight {}.\n", cname, vname),
            );
            return;
        }

        if !driver::npc_add_enemy(self, co, cv, true) {
            let cname = self.characters[co].get_name().to_owned();
            self.do_character_log(
                cn,
                FontColor::Red,
                &format!("{} can't handle any more enemies.\n", cname),
            );
            return;
        }

        // If caller has text[1], make NPC say its text[1] with victim name substitution
        let caller_has_text1 = !c_string_to_str(&self.characters[cn].text[1]).is_empty();
        if caller_has_text1 {
            let victim_name = self.characters[cv].get_name().to_owned();
            driver::npc_saytext_n(self, co, 1, Some(&victim_name));
        }

        // Log chlogs via info for now
        let vname = self.characters[cv].get_name().to_owned();
        let cname = self.characters[co].get_name().to_owned();
        log::info!("IMP: Made {} an enemy of {}", vname, cname);
        log::info!(
            "Added {} to kill list (#ENEMY by {})",
            vname,
            self.characters[cn].get_name().to_owned()
        );

        self.do_character_log(
            cn,
            FontColor::Yellow,
            &format!("{} is now an enemy of {}.\n", vname, cname),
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
        if !self.may_attack_msg(attacker_index, defender_index, true) {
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
        self.add_enemy(defender_index, attacker_index);

        self.remember_pvp(attacker_index, defender_index);

        // Read base fight skills
        let mut s1 = self.get_fight_skill(attacker_index);
        let mut s2 = self.get_fight_skill(defender_index);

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

        if self.dodges_physical_attack(defender_index) {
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

        let is_critical = self.rolls_critical_strike(attacker_index);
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

        let triggered_proc = self.trigger_primary_hit_talent_proc(attacker_index);
        if let Some(TalentPrimaryHitProcKind::DamageTarget { damage }) = triggered_proc {
            dam += damage.max(0);
        }

        // Apply weapon wear if wielding (only for players in original)
        if attacker_is_player {
            let rhand = self.characters[attacker_index].worn[core::constants::WN_RHAND] as usize;
            if rhand != 0 {
                driver::item_damage_weapon(self, attacker_index, dam);
            }
        }

        // Apply damage and capture actual applied damage
        let hurt_type = self.melee_hurt_type(defender_index);
        let applied = self.do_hurt(attacker_index, defender_index, dam, hurt_type);

        if let Some(TalentPrimaryHitProcKind::HealSelfHp { hp }) = triggered_proc {
            self.apply_primary_hit_talent_heal(attacker_index, hp);
        }

        self.trigger_seyan_rune_proc(attacker_index, defender_index);
        driver::skill::disarm_on_hit(self, attacker_index, defender_index);

        // Play sounds depending on whether damage occurred (match original behaviour)
        let tx = i32::from(self.characters[defender_index].x);
        let ty = i32::from(self.characters[defender_index].y);
        let base_sound = i32::from(self.characters[attacker_index].sound);
        if applied < 1 {
            self.do_area_sound(defender_index, 0, tx, ty, base_sound + 3);
            Self::char_play_sound(self, defender_index, base_sound + 3, -150, 0);
        } else {
            self.do_area_sound(defender_index, 0, tx, ty, base_sound + 4);
            Self::char_play_sound(self, defender_index, base_sound + 4, -150, 0);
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
                    self,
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
                    if !self.may_aoe_attack(attacker_index, co2) {
                        continue;
                    }
                    if surround_eff + helpers::random_mod_i32(20) > self.get_fight_skill(co2) {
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
                        self.remember_pvp(attacker_index, co2);
                        if self.dodges_physical_attack(co2) {
                            self.emit_attack_miss(attacker_index, co2);
                        } else {
                            let hurt_type = self.melee_hurt_type(co2);
                            self.do_hurt(attacker_index, co2, sdam, hurt_type);
                        }
                    }
                }
            }
        }
    }

    /// Advances a landed primary-hit talent counter and returns a proc when due.
    ///
    /// # Arguments
    ///
    /// * `attacker_index` - Character index whose landed attack should count.
    ///
    /// # Returns
    ///
    /// * `Some(kind)` on the hit that triggers the passive.
    /// * `None` when no proc is learned or the counter has not reached its threshold.
    fn trigger_primary_hit_talent_proc(
        &mut self,
        attacker_index: usize,
    ) -> Option<TalentPrimaryHitProcKind> {
        let character = &self.characters[attacker_index];
        let is_player = (character.flags & CharacterFlags::Player.bits()) != 0;
        if !is_player {
            return None;
        }

        let proc = talent_primary_hit_proc(Class::from(character.kindred), &character.future1)?;
        if proc.every_hits == 0 {
            return None;
        }

        let count = &mut self.talent_primary_hit_counts[attacker_index];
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
    /// * `attacker_index` - Character index to heal.
    /// * `hp` - Whole HP to restore.
    fn apply_primary_hit_talent_heal(&mut self, attacker_index: usize, hp: i32) {
        if hp <= 0 {
            return;
        }

        self.characters[attacker_index].a_hp += hp.saturating_mul(1000);
        let max_hp = i32::from(self.characters[attacker_index].hp[5]) * 1000;
        if self.characters[attacker_index].a_hp > max_hp {
            self.characters[attacker_index].a_hp = max_hp;
        }
    }

    /// Returns the attacker's active Seyan'Du rune, if applicable.
    ///
    /// Only Seyan'Du players have an active rune loadout.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index to check.
    ///
    /// # Returns
    ///
    /// * `Some(rune)` when `cn` is a Seyan'Du player with a rune active.
    fn active_seyan_rune(&self, cn: usize) -> Option<SeyanRune> {
        let character = &self.characters[cn];
        let is_player = (character.flags & CharacterFlags::Player.bits()) != 0;
        if !is_player || Class::from(character.kindred) != Class::SeyanDu {
            return None;
        }
        crate::player::seyan_runes::active_rune(character)
    }

    /// Rolls and applies the attacker's active Seyan'Du rune proc on a landed
    /// primary hit.
    ///
    /// # Arguments
    ///
    /// * `attacker_index` - Attacker character index.
    /// * `defender_index` - Primary defender character index.
    fn trigger_seyan_rune_proc(&mut self, attacker_index: usize, defender_index: usize) {
        let Some(rune) = self.active_seyan_rune(attacker_index) else {
            return;
        };

        if helpers::random_mod_i32(100) >= RUNE_PROC_CHANCE_PERCENT {
            return;
        }

        match rune {
            SeyanRune::FreeBlast => {
                let (power, dam) =
                    driver::skill::compute_blast_damage(self, attacker_index, defender_index);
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
                self.apply_corrosion_stack(attacker_index, defender_index);
            }
            SeyanRune::Lifesteal => {
                let rank = points2rank(self.characters[attacker_index].points.max(0) as u32) as i32;
                self.apply_primary_hit_talent_heal(attacker_index, rank + RUNE_LIFESTEAL_FLAT);
            }
        }
    }

    /// Returns the current Corrosion rune stack magnitude on `co`, if any.
    ///
    /// # Arguments
    ///
    /// * `co` - Character index to inspect.
    ///
    /// # Returns
    ///
    /// * The stacked WV/AV reduction magnitude, or `0` if not present.
    fn corrosion_magnitude(&self, co: usize) -> i32 {
        for n in 0..20 {
            let idx = self.characters[co].spell[n] as usize;
            if idx != 0 && self.items[idx].temp == SK_RUNE_CORROSION as u16 {
                return self.items[idx].power as i32;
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
    /// * `cn` - Attacker character index.
    /// * `co` - Defender character index.
    fn apply_corrosion_stack(&mut self, cn: usize, co: usize) {
        let magnitude =
            (self.corrosion_magnitude(co) + RUNE_CORROSION_STEP).min(RUNE_CORROSION_MAX);

        let Some(in_idx) = crate::god::God::create_item(self, 1) else {
            log::error!("god_create_item failed in apply_corrosion_stack");
            return;
        };

        {
            let item = &mut self.items[in_idx];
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

        driver::skill::add_spell(self, co, in_idx);
        crate::effect::EffectManager::fx_add_effect(
            self,
            5,
            0,
            i32::from(self.characters[co].x),
            i32::from(self.characters[co].y),
            0,
        );
    }

    /// Port of `do_char_can_flee(int cn)` from `svr_do.cpp`
    ///
    /// Check if a character can flee from combat.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index attempting to flee.
    ///
    /// # Returns
    ///
    /// * `true` if the character can flee and enemies were cleared.
    /// * `false` if combat pressure or the escape timer prevents fleeing.
    pub(crate) fn do_char_can_flee(&mut self, cn: usize) -> bool {
        // First, remove stale enemy entries where the relation is not mutual
        for m in 0..4 {
            let co = self.characters[cn].enemy[m] as usize;
            if co != 0 && self.characters[co].current_enemy as usize != cn {
                self.characters[cn].enemy[m] = 0;
            }
        }
        for m in 0..4 {
            let co = self.characters[cn].enemy[m] as usize;
            if co != 0 && self.characters[co].attack_cn as usize != cn {
                self.characters[cn].enemy[m] = 0;
            }
        }

        // If no enemies remain, fleeing succeeds
        let no_enemies = {
            let e0 = self.characters[cn].enemy[0];
            let e1 = self.characters[cn].enemy[1];
            let e2 = self.characters[cn].enemy[2];
            let e3 = self.characters[cn].enemy[3];
            e0 == 0 && e1 == 0 && e2 == 0 && e3 == 0
        };
        if no_enemies {
            return true;
        }

        // If escape timer active, can't flee
        let escape_timer = self.characters[cn].escape_timer;
        if escape_timer != 0 {
            return false;
        }

        // Sum perception of enemies
        let per = {
            let mut per = 0i32;
            for m in 0..4 {
                let co = self.characters[cn].enemy[m] as usize;
                if co != 0 {
                    per += i32::from(self.characters[co].skill[skills::SK_PERCEPT][5]);
                }
            }
            per
        };

        let ste = i32::from(self.characters[cn].skill[skills::SK_STEALTH][5]);

        let mut chance = if per == 0 { 0 } else { ste * 15 / per };

        chance = chance.clamp(0, 18);

        if helpers::random_mod_i32(20) <= chance {
            self.do_character_log(cn, core::types::FontColor::Green, "You manage to escape!\n");
            for m in 0..4 {
                self.characters[cn].enemy[m] = 0;
            }
            self.remove_enemy(cn);
            return true;
        }

        self.characters[cn].escape_timer = core::constants::TICKS as u16;
        self.do_character_log(cn, core::types::FontColor::Red, "You cannot escape!\n");

        false
    }

    /// Port of `do_ransack_corpse(int cn, int co, char *msg)` from `svr_do.cpp`
    ///
    /// Handle looting a corpse.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index inspecting the corpse.
    /// * `co` - Corpse owner character index whose inventory is being inspected.
    /// * `msg` - Message template used when reporting discovered loot hints.
    pub(crate) fn do_ransack_corpse(&mut self, cn: usize, co: usize, msg: &str) {
        let sense_skill = i32::from(self.characters[cn].skill[skills::SK_SENSE][5]);

        // Check for unique weapon in right hand
        let rhand = self.characters[co].worn[core::constants::WN_RHAND];
        if rhand != 0 {
            let unique = if (rhand as usize) < self.items.len() {
                self.items[rhand as usize].is_unique()
            } else {
                false
            };
            if unique && sense_skill > helpers::random_mod_i32(200) {
                let message = msg.replacen("%s", "a rare weapon", 1);
                self.do_character_log(cn, FontColor::Yellow, &message);
            }
        }

        // Iterate inventory slots
        for n in 0..40 {
            let in_idx = self.characters[co].item[n];
            if in_idx == 0 {
                continue;
            }

            let (flags, temp, placement, unique) = if (in_idx as usize) < self.items.len() {
                let it = &mut self.items[in_idx as usize];
                (it.flags, it.temp, it.placement, it.is_unique())
            } else {
                (0u64, 0u16, 0u16, false)
            };

            if (flags & ItemFlags::IF_MAGIC.bits()) == 0 {
                continue;
            }

            if unique && sense_skill > helpers::random_mod_i32(200) {
                let message = msg.replacen("%s", "a rare weapon", 1);
                self.do_character_log(cn, FontColor::Yellow, &message);
                continue;
            }

            // scrolls: ranges 699-716, 175-178, 181-189
            let is_scroll = (699..=716).contains(&i32::from(temp))
                || (175..=178).contains(&i32::from(temp))
                || (181..=189).contains(&i32::from(temp));
            if is_scroll && sense_skill > helpers::random_mod_i32(200) {
                let message = msg.replacen("%s", "a magical scroll", 1);
                self.do_character_log(cn, FontColor::Yellow, &message);
                continue;
            }

            // potions: explicit list
            let is_potion = matches!(
                i32::from(temp),
                101 | 102 | 127 | 131 | 135 | 148 | 224 | 273 | 274 | 449
            );
            if is_potion && sense_skill > helpers::random_mod_i32(200) {
                let message = msg.replacen("%s", "a magical potion", 1);
                self.do_character_log(cn, FontColor::Yellow, &message);
                continue;
            }

            // belt / placement check
            if (placement & core::constants::PL_BELT) != 0
                && sense_skill > helpers::random_mod_i32(200)
            {
                let message = msg.replacen("%s", "a magical belt", 1);
                self.do_character_log(cn, FontColor::Yellow, &message);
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
    /// * `cn` - Character index receiving the enemy entry.
    /// * `co` - Character index to add as an enemy.
    pub(crate) fn add_enemy(&mut self, cn: usize, co: usize) {
        // Check if co is already in the enemy list
        if self.characters[cn].enemy[0] as usize != co
            && self.characters[cn].enemy[1] as usize != co
            && self.characters[cn].enemy[2] as usize != co
            && self.characters[cn].enemy[3] as usize != co
        {
            // Add to first empty slot
            if self.characters[cn].enemy[0] == 0 {
                self.characters[cn].enemy[0] = co as u16;
            } else if self.characters[cn].enemy[1] == 0 {
                self.characters[cn].enemy[1] = co as u16;
            } else if self.characters[cn].enemy[2] == 0 {
                self.characters[cn].enemy[2] = co as u16;
            } else if self.characters[cn].enemy[3] == 0 {
                self.characters[cn].enemy[3] = co as u16;
            }
        }
    }

    /// Removes a character from every enemy list in the world.
    ///
    /// # Arguments
    ///
    /// * `co` - Character index to remove from all enemy arrays.
    pub(crate) fn remove_enemy(&mut self, co: usize) {
        for n in 1..core::constants::MAXCHARS {
            for m in 0..4 {
                if self.characters[n].enemy[m] as usize == co {
                    self.characters[n].enemy[m] = 0;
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
    /// * `cn` - Attacker character index
    /// * `co` - Target character index  
    /// * `msg` - Whether to display messages explaining why attack is not allowed
    ///
    /// # Returns
    ///
    /// * `true` if the attack is allowed.
    /// * `false` if PvP, safety, map, or rank rules block the attack.
    pub(crate) fn may_attack_msg(&mut self, cn: usize, co: usize, msg: bool) -> bool {
        self.may_attack_impl(cn, co, msg, true)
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
    /// * `cn` - Caster/attacker character index.
    /// * `co` - Character caught in the area.
    ///
    /// # Returns
    ///
    /// * `true` if the splash may affect `co`.
    pub(crate) fn may_aoe_attack(&mut self, cn: usize, co: usize) -> bool {
        self.may_attack_impl(cn, co, false, false)
    }

    /// Shared implementation of [`Self::may_attack_msg`] and [`Self::may_aoe_attack`].
    ///
    /// # Arguments
    ///
    /// * `cn` - Attacker character index.
    /// * `co` - Target character index.
    /// * `msg` - Whether to display messages explaining why attack is not allowed.
    /// * `god_override` - Whether unsafe gods bypass all attack rules.
    ///
    /// # Returns
    ///
    /// * `true` if the attack is allowed.
    fn may_attack_impl(&mut self, cn: usize, co: usize, msg: bool, god_override: bool) -> bool {
        use core::constants::*;

        // Sanity checks
        if cn == 0 || cn >= MAXCHARS || co == 0 || co >= MAXCHARS {
            return true;
        }
        if self.characters[cn].used == 0 || self.characters[co].used == 0 {
            return true;
        }

        // Unsafe gods may attack anyone
        if god_override
            && (self.characters[cn].flags & CharacterFlags::God.bits()) != 0
            && (self.characters[cn].flags & CharacterFlags::Safe.bits()) == 0
        {
            return true;
        }

        // Unsafe gods may be attacked by anyone
        if god_override
            && (self.characters[co].flags & CharacterFlags::God.bits()) != 0
            && (self.characters[co].flags & CharacterFlags::Safe.bits()) == 0
        {
            return true;
        }

        let mut cn_actual = cn;
        let mut co_actual = co;

        // Player companion? Act as if trying to attack the master instead
        if i32::from(self.characters[cn].temp) == CT_COMPANION
            && self.characters[cn].data[CHD_COMPANION] == 0
        {
            cn_actual = self.characters[cn].data[CHD_MASTER] as usize;
            if cn_actual == 0 || cn_actual >= MAXCHARS || self.characters[cn_actual].used == 0 {
                return true;
            }
        }

        // NPCs may attack anyone, anywhere
        if (self.characters[cn_actual].flags & CharacterFlags::Player.bits()) == 0 {
            return true;
        }

        // Zoetje (special driver 4) runs the starting-area tutorial.
        if self.characters[co].data[25] == 4
            && (self.characters[co].flags & CharacterFlags::Player.bits()) == 0
        {
            if msg {
                let co_name = self.characters[co].get_name().to_owned();
                self.do_character_log(
                    cn,
                    core::types::FontColor::Red,
                    &format!("{co_name} is under the protection of the gods.\n"),
                );
            }
            return false;
        }

        // Check for NOFIGHT
        let m1 = (i32::from(self.characters[cn_actual].x)
            + i32::from(self.characters[cn_actual].y) * SERVER_MAPX) as usize;
        let m2 = (i32::from(self.characters[co_actual].x)
            + i32::from(self.characters[co_actual].y) * SERVER_MAPX) as usize;

        if ((self.map[m1].flags | self.map[m2].flags) & MF_NOFIGHT) != 0 {
            if msg {
                self.do_character_log(
                    cn,
                    core::types::FontColor::Red,
                    "You can't attack anyone here!\n",
                );
            }
            return false;
        }

        // Player companion target? Act as if trying to attack the master instead
        if i32::from(self.characters[co_actual].temp) == CT_COMPANION
            && self.characters[co_actual].data[CHD_COMPANION] == 0
        {
            co_actual = self.characters[co_actual].data[CHD_MASTER] as usize;
            if co_actual == 0 || co_actual >= MAXCHARS || self.characters[co_actual].used == 0 {
                return true;
            }
        }

        // Check for player-npc (OK)
        if (self.characters[cn_actual].flags & CharacterFlags::Player.bits()) == 0
            || (self.characters[co_actual].flags & CharacterFlags::Player.bits()) == 0
        {
            return true;
        }

        // Both are players. Check for Arena (OK)
        if ((self.map[m1].flags & self.map[m2].flags) & u64::from(MF_ARENA)) != 0 {
            return true;
        }

        // Check if aggressor is purple
        if (self.characters[cn_actual].kindred & traits::KIN_PURPLE as i32) == 0 {
            if msg {
                self.do_character_log(
                    cn,
                    core::types::FontColor::Red,
                    "You can't attack other players! You're not a follower of the Purple One.\n",
                );
            }
            return false;
        }

        // Check if victim is purple
        if (self.characters[co_actual].kindred & traits::KIN_PURPLE as i32) == 0 {
            if msg {
                let co_name = self.characters[co_actual].get_name();
                let pronoun = if (self.characters[co_actual].kindred & traits::KIN_MALE as i32) != 0
                {
                    "He"
                } else {
                    "She"
                };
                self.do_character_log(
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

        if helpers::absrankdiff(&self.characters[cn_actual], &self.characters[co_actual])
            > core::constants::ATTACK_RANGE as u32
        {
            if msg {
                let co_name = self.characters[co_actual].get_name();
                self.do_character_log(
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
    /// * `cn` - Attacker character index
    /// * `co` - Victim character index
    pub fn remember_pvp(&mut self, cn: usize, co: usize) {
        let m = (i32::from(self.characters[cn].x)
            + i32::from(self.characters[cn].y) * core::constants::SERVER_MAPX)
            as usize;

        // Arena attacks don't count
        if (self.map[m].flags & u64::from(core::constants::MF_ARENA)) != 0 {
            return;
        }

        // Sanity checks for cn
        if cn == 0 || cn >= core::constants::MAXCHARS || self.characters[cn].used == 0 {
            return;
        }

        let mut cn_actual = cn;

        // Substitute master for companion
        if (self.characters[cn].flags & CharacterFlags::Body.bits()) != 0 {
            cn_actual = self.characters[cn].data[core::constants::CHD_MASTER] as usize;
        }

        // Must be a valid player
        if cn_actual == 0 || cn_actual >= core::constants::MAXCHARS {
            return;
        }
        if (self.characters[cn_actual].flags & CharacterFlags::Player.bits()) == 0 {
            return;
        }
        if (self.characters[cn_actual].kindred & traits::KIN_PURPLE as i32) == 0 {
            return;
        }

        // Sanity checks for co
        if co == 0 || co >= core::constants::MAXCHARS || self.characters[co].used == 0 {
            return;
        }

        let mut co_actual = co;

        // Substitute master for companion
        if (self.characters[co].flags & CharacterFlags::Body.bits()) != 0 {
            co_actual = self.characters[co].data[core::constants::CHD_MASTER] as usize;
        }

        // Must be a valid player
        if co_actual == 0 || co_actual >= core::constants::MAXCHARS {
            return;
        }
        if (self.characters[co_actual].flags & CharacterFlags::Player.bits()) == 0 {
            return;
        }

        // Can't attack self
        if cn_actual == co_actual {
            return;
        }

        // Record the attack
        let ticker = self.globals.ticker;
        self.characters[cn_actual].data[core::constants::CHD_ATTACKTIME] = ticker;
        self.characters[cn_actual].data[core::constants::CHD_ATTACKVICT] = co_actual as i32;
    }

    /// Port of `do_spellignore(int cn)` from `svr_do.cpp`
    ///
    /// Toggle the CF_SPELLIGNORE flag for a character.
    /// When set, the character will not fight back if spelled.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index
    pub(crate) fn do_spellignore(&mut self, cn: usize) {
        if (self.characters[cn].flags & CharacterFlags::SpellIgnore.bits()) != 0 {
            self.characters[cn].flags &= !CharacterFlags::SpellIgnore.bits();
            self.do_character_log(
                cn,
                FontColor::Green,
                "You will now fight back if someone attacks you with a spell.\n",
            );
        } else {
            self.characters[cn].flags |= CharacterFlags::SpellIgnore.bits();
            self.do_character_log(
                cn,
                FontColor::Green,
                "You will no longer fight back if someone attacks you with a spell.\n",
            );
        }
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

            assert!(!gs.may_attack_msg(1, 2, false));
            assert!(gs.may_attack_msg(1, 3, false));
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
                gs.may_attack_msg(1, 2, false),
                "direct god attack keeps override"
            );
            assert!(!gs.may_aoe_attack(1, 2), "god splash must spare players");
            assert!(gs.may_aoe_attack(1, 3), "god splash still hits NPCs");
            assert!(!gs.may_aoe_attack(2, 1), "player splash must spare gods");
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

            assert_eq!(gs.physical_dodge_percent(1), 10);
            assert_eq!(gs.physical_dodge_percent(2), 10);
            assert_eq!(gs.physical_dodge_percent(3), 10);
            assert_eq!(gs.physical_dodge_percent(4), 0);
            assert_eq!(gs.physical_dodge_percent(5), 0);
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

            assert_eq!(gs.physical_dodge_percent(1), 10);

            spend_talent(gs, 1, mercenary::DODGE_BOOST_1);
            assert_eq!(gs.physical_dodge_percent(1), 15);

            spend_talent(gs, 1, mercenary::DODGE_BOOST_2);
            assert_eq!(gs.physical_dodge_percent(1), 20);
        });
    }

    #[test]
    fn physical_dodge_percent_ignores_npc_talent_bits() {
        with_test_gs(|gs| {
            seed_character(gs, 1, 0, traits::KIN_SORCERER as i32);
            spend_talent(gs, 1, mercenary::DODGE_BOOST_1);
            spend_talent(gs, 1, mercenary::DODGE_BOOST_2);

            assert_eq!(gs.physical_dodge_percent(1), 0);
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
            assert_eq!(gs.parry_percent(1), 0, "unlearned Parry never triggers");

            gs.characters[1].skill[skills::SK_PARRY][0] = 1;
            for (modified, percent) in [(1, 0), (10, 3), (19, 3), (100, 30), (105, 30), (110, 33)] {
                gs.characters[1].skill[skills::SK_PARRY][5] = modified;
                assert_eq!(gs.parry_percent(1), percent, "modified skill {modified}");
            }

            gs.characters[1].skill[skills::SK_PARRY][5] = 400;
            assert_eq!(gs.parry_percent(1), PARRY_MAX_CHANCE_PERCENT);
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
                assert_eq!(gs.trigger_primary_hit_talent_proc(1), None);
            }
            assert_eq!(
                gs.trigger_primary_hit_talent_proc(1),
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
                gs.trigger_primary_hit_talent_proc(1),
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

            assert_eq!(gs.trigger_primary_hit_talent_proc(1), None);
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

            gs.apply_primary_hit_talent_heal(1, 50);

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
            assert!(!gs.rolls_critical_strike(1));

            gs.talent_runtime[1].crit_chance_percent = 100;
            assert!(gs.rolls_critical_strike(1));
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
            assert_eq!(gs.active_seyan_rune(1), Some(SeyanRune::Corrosion));

            // NPC with the same kindred: no rune (player-only mechanic).
            seed_character(gs, 2, 0, traits::KIN_SEYAN_DU as i32);
            gs.characters[2].future3[3] = 2;
            assert_eq!(gs.active_seyan_rune(2), None);

            // Player of a different class: no rune.
            seed_character(
                gs,
                3,
                CharacterFlags::Player.bits(),
                traits::KIN_MERCENARY as i32,
            );
            gs.characters[3].future3[3] = 2;
            assert_eq!(gs.active_seyan_rune(3), None);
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

            assert_eq!(gs.corrosion_magnitude(2), 0);
            gs.apply_corrosion_stack(1, 2);
            assert_eq!(gs.corrosion_magnitude(2), 1);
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
                gs.apply_corrosion_stack(1, 2);
            }

            assert_eq!(gs.corrosion_magnitude(2), RUNE_CORROSION_MAX);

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
