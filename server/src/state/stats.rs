use crate::state::communication::do_shout;
use crate::state::logging::{do_area_log, do_character_log, do_sayx};
use crate::state::player_actions::do_char_score;
use crate::state::visibility::do_add_light;
use core::constants::{
    CharacterFlags, ItemFlags, MAX_SPEEDTAB_SPEED_INDEX, MAXCHARS, MIN_SPEEDTAB_INDEX, PL_WEAPON,
    WN_LHAND,
};
use core::ranks;
use core::talent_trees::{
    TalentStatBonuses, available_talent_points, grant_talent_points, talent_stat_bonuses,
    total_points_spent,
};
use core::types::FontColor;
use core::{skills, traits};

use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::{driver, helpers, points};

/// Maximum final value for a character attribute or skill.
///
/// Unrelated to `Global.cap`, which gates the player login queue.
const MAX_ATTRIB_SKILL_VALUE: i32 = 500;

/// High bit of `do_hurt`'s `type_hurt` marking a Spectral Pact share: the
/// damage is already mitigated and scaled, and must not be redirected again.
const PACT_REDIRECT_BIT: i32 = 0x4000_0000;

/// Bit of `do_hurt`'s `type_hurt` marking a parried melee hit: the
/// post-armor damage is cut by [`PARRY_MITIGATION_PERCENT`].
pub(crate) const PARRY_BIT: i32 = 0x2000_0000;

/// Percent of post-armor damage a successful Parry prevents.
pub(crate) const PARRY_MITIGATION_PERCENT: i32 = 45;

impl GameState {
    /// Port of `really_update_char(int cn)` from `svr_do.cpp`
    ///
    /// Recalculates all character stats from base values, worn items, and
    /// active spells. This is the central stat computation invoked after
    /// equipment changes, spell effects or any change that affects derived
    /// attributes. It computes:
    /// - Final attributes (strength, agility, etc.)
    /// - HP, endurance, and mana totals
    /// - Skill modifiers from attributes and items
    /// - Armor, weapon and gethit damage values
    /// - Light emission and infra-vision
    /// - Movement speed and temporary flags
    ///
    /// # Arguments
    /// * `cn` - Character id to recompute
    pub(crate) fn really_update_char(&mut self, cn: usize) {
        // Clear regeneration prevention flags and sprite override
        self.characters[cn].flags &= !(CharacterFlags::NoHpReg.bits()
            | CharacterFlags::NoEndReg.bits()
            | CharacterFlags::NoManaReg.bits());
        self.characters[cn].sprite_override = 0;

        // Check for NOMAGIC map flag
        let char_x = self.characters[cn].x;
        let char_y = self.characters[cn].y;
        let wears_466 = char_wears_item(&self.items, &self.characters, cn, 466);
        let wears_481 = char_wears_item(&self.items, &self.characters, cn, 481);

        let map_index = char_x as usize + char_y as usize * core::constants::SERVER_MAPX as usize;
        let has_nomagic_flag =
            self.map[map_index].flags & u64::from(core::constants::MF_NOMAGIC) != 0;

        if has_nomagic_flag && !wears_466 && !wears_481 {
            let already_has_nomagic =
                self.characters[cn].flags & CharacterFlags::NoMagic.bits() != 0;

            if !already_has_nomagic {
                self.characters[cn].flags |= CharacterFlags::NoMagic.bits();
                remove_spells(&mut self.items, &mut self.characters, cn);
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    "You feel your magic fail.\n",
                );
            }
        } else {
            let has_nomagic = self.characters[cn].flags & CharacterFlags::NoMagic.bits() != 0;

            if has_nomagic {
                self.characters[cn].flags &= !CharacterFlags::NoMagic.bits();
                self.characters[cn].set_do_update_flags();
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    "You feel your magic return.\n",
                );
            }
        }

        let old_light = self.characters[cn].light;

        // Initialize stat accumulators
        let mut attrib_bonus = [0i32; 5];
        let mut hp_bonus = 0i32;
        let mut end_bonus = 0i32;
        let mut mana_bonus = 0i32;
        let mut skill_bonus = [0i32; skills::MAX_SKILLS];
        let mut armor = 0i32;
        let mut weapon = 0i32;
        let mut off_hand_weapon = 0i32;
        let mut gethit = 0i32;
        let mut light = 0i32;
        let mut sublight = 0i32;
        let mut infra = 0u8;

        // Reset temp bonuses in character
        for n in 0..5 {
            self.characters[cn].attrib[n][4] = 0;
        }
        self.characters[cn].hp[4] = 0;
        self.characters[cn].end[4] = 0;
        self.characters[cn].mana[4] = 0;
        for n in 0..skills::MAX_SKILLS {
            self.characters[cn].skill[n][4] = 0;
        }
        self.characters[cn].armor = 0;
        self.characters[cn].weapon = 0;
        self.characters[cn].gethit_dam = 0;
        self.characters[cn].stunned = 0;
        self.characters[cn].light = 0;

        let char_has_nomagic = self.characters[cn].flags & CharacterFlags::NoMagic.bits() != 0;

        // Calculate bonuses from worn items
        for n in 0..20 {
            let item_idx = self.characters[cn].worn[n];
            if item_idx == 0 {
                continue;
            }

            let item = &mut self.items[item_idx as usize];

            if !char_has_nomagic {
                // Add magical bonuses
                for (z, bonus) in attrib_bonus.iter_mut().enumerate().take(5) {
                    *bonus += if item.active != 0 {
                        i32::from(item.attrib[z][1])
                    } else {
                        i32::from(item.attrib[z][0])
                    };
                }

                hp_bonus += if item.active != 0 {
                    i32::from(item.hp[1])
                } else {
                    i32::from(item.hp[0])
                };

                end_bonus += if item.active != 0 {
                    i32::from(item.end[1])
                } else {
                    i32::from(item.end[0])
                };

                mana_bonus += if item.active != 0 {
                    i32::from(item.mana[1])
                } else {
                    i32::from(item.mana[0])
                };

                let modifier_idx = if item.active != 0 { 1 } else { 0 };
                for (bonus, s) in skill_bonus.iter_mut().zip(item.skill.iter()) {
                    *bonus += i32::from(s[modifier_idx]);
                }
            }

            // Add physical bonuses (always apply)
            let item_weapon = i32::from(item.weapon[usize::from(item.active != 0)]);
            if n == WN_LHAND && item.placement & PL_WEAPON != 0 {
                // A talent-granted off-hand weapon stacks with the main hand.
                off_hand_weapon = item_weapon.max(0);
            } else if item_weapon > weapon {
                weapon = item_weapon;
            }
            if item.active != 0 {
                armor += i32::from(item.armor[1]);
                gethit += i32::from(item.gethit_dam[1]);
                if i32::from(item.light[1]) > light {
                    light = i32::from(item.light[1]);
                } else if item.light[1] < 0 {
                    sublight -= i32::from(item.light[1]);
                }
            } else {
                armor += i32::from(item.armor[0]);
                gethit += i32::from(item.gethit_dam[0]);
                if i32::from(item.light[0]) > light {
                    light = i32::from(item.light[0]);
                } else if item.light[0] < 0 {
                    sublight -= i32::from(item.light[0]);
                }
            }
        }

        // Add permanent bonuses
        armor += i32::from(self.characters[cn].armor_bonus);
        weapon += off_hand_weapon + i32::from(self.characters[cn].weapon_bonus);
        gethit += i32::from(self.characters[cn].gethit_bonus);
        light += i32::from(self.characters[cn].light_bonus);

        // Calculate bonuses from active spells
        let mut flash_slow = 0i32;
        let mut flash_haste = (0i32, 0i32);
        if !char_has_nomagic {
            for n in 0..20 {
                let spell_idx = self.characters[cn].spell[n];
                if spell_idx == 0 {
                    continue;
                }

                let spell = &mut self.items[spell_idx as usize];

                for (z, bonus) in attrib_bonus.iter_mut().enumerate().take(5) {
                    *bonus += i32::from(spell.attrib[z][1]);
                }

                hp_bonus += i32::from(spell.hp[1]);
                end_bonus += i32::from(spell.end[1]);
                mana_bonus += i32::from(spell.mana[1]);

                for (bonus, s) in skill_bonus.iter_mut().zip(spell.skill.iter()) {
                    *bonus += i32::from(s[1]);
                }

                armor += i32::from(spell.armor[1]);
                weapon += i32::from(spell.weapon[1]);
                if i32::from(spell.light[1]) > light {
                    light = i32::from(spell.light[1]);
                } else if spell.light[1] < 0 {
                    sublight -= i32::from(spell.light[1]);
                }

                // Check for special spell effects
                if spell.temp == skills::SK_STUN as u16 || spell.temp == skills::SK_WARCRY2 as u16 {
                    self.characters[cn].stunned = 1;
                }

                if spell.temp == skills::SK_GUNPOWDER_FLASH as u16 {
                    flash_slow += driver::gunpowder_flash_slow_points(spell.power);
                }
                if spell.temp == skills::SK_GUNPOWDER_FLASH2 as u16 {
                    let (action, movement) = driver::gunpowder_flash_haste_points(spell.power);
                    flash_haste = (flash_haste.0.max(action), flash_haste.1.max(movement));
                }
                if spell.hp[0] < 0 {
                    self.characters[cn].flags |= CharacterFlags::NoHpReg.bits();
                }
                if spell.end[0] < 0 {
                    self.characters[cn].flags |= CharacterFlags::NoEndReg.bits();
                }
                if spell.mana[0] < 0 {
                    self.characters[cn].flags |= CharacterFlags::NoManaReg.bits();
                }

                if spell.sprite_override != 0 {
                    self.characters[cn].sprite_override = spell.sprite_override as i16;
                }

                // Check for infrared vision components (items 635, 637, 639, 641)
                if spell.temp == 635 {
                    infra |= 1;
                }
                if spell.temp == 637 {
                    infra |= 2;
                }
                if spell.temp == 639 {
                    infra |= 4;
                }
                if spell.temp == 641 {
                    infra |= 8;
                }
            }
        }

        // Only resolve talent bonuses for characters whose kindred actually names a
        // class (or the monster catch-all); companions and other NPCs can carry a
        // kindred with no class bits set, which would otherwise make `Class::from`
        // log a spurious error + backtrace.
        let kindred = self.characters[cn].kindred;
        let has_known_kindred = core::traits::class_from_kindred(kindred).is_some()
            || (kindred as u32) & core::traits::KIN_MONSTER != 0;
        let talent_bonuses = if has_known_kindred {
            talent_stat_bonuses(
                kindred,
                &self.characters[cn].future1,
                &self.characters[cn].attrib,
                &self.characters[cn].skill,
            )
        } else {
            TalentStatBonuses::default()
        };
        for (z, bonus) in attrib_bonus.iter_mut().enumerate() {
            *bonus += talent_bonuses.attrib[z];
        }
        for (z, bonus) in skill_bonus.iter_mut().enumerate() {
            *bonus += talent_bonuses.skill[z];
        }
        hp_bonus += talent_bonuses.hp_flat;
        mana_bonus += talent_bonuses.mana_flat;
        end_bonus += talent_bonuses.end_flat;

        // Cache the percent-shaped bonuses that are consumed outside this
        // function (regen, spell penetration, crit) instead of recomputing
        // `talent_stat_bonuses` on every regen tick or attack roll.
        self.talent_runtime[cn] = crate::game_state::TalentRuntimeBonuses {
            hp_regen_percent: talent_bonuses.hp_regen_percent,
            end_regen_percent: talent_bonuses.end_regen_percent,
            mana_regen_percent: talent_bonuses.mana_regen_percent,
            spell_penetration_percent: talent_bonuses.spell_penetration_percent,
            crit_chance_percent: talent_bonuses.crit_chance_percent,
            crit_damage_percent: talent_bonuses.crit_damage_percent,
        };

        // Calculate final attributes
        for (z, &bonus) in attrib_bonus.iter().enumerate().take(5) {
            let mut final_attrib = i32::from(self.characters[cn].attrib[z][0])
                + i32::from(self.characters[cn].attrib[z][1])
                + bonus;

            final_attrib = final_attrib.clamp(1, MAX_ATTRIB_SKILL_VALUE);
            self.characters[cn].attrib[z][5] = final_attrib as u16;
        }

        // Calculate final HP
        let mut final_hp =
            i32::from(self.characters[cn].hp[0]) + i32::from(self.characters[cn].hp[1]) + hp_bonus;
        final_hp = final_hp.clamp(10, 9999);
        self.characters[cn].hp[5] = final_hp as u16;

        // Calculate final endurance
        let mut final_end = i32::from(self.characters[cn].end[0])
            + i32::from(self.characters[cn].end[1])
            + end_bonus;
        final_end = final_end.clamp(10, 9999);
        self.characters[cn].end[5] = final_end as u16;

        // Calculate final mana
        let mut final_mana = i32::from(self.characters[cn].mana[0])
            + i32::from(self.characters[cn].mana[1])
            + mana_bonus;
        final_mana = final_mana.clamp(10, 9999);
        self.characters[cn].mana[5] = final_mana as u16;

        // Handle infrared vision
        let is_player = self.characters[cn].flags & CharacterFlags::Player.bits() != 0;

        if is_player {
            let has_infrared = self.characters[cn].flags & CharacterFlags::Infrared.bits() != 0;

            if infra == 15 && !has_infrared {
                self.characters[cn].flags |= CharacterFlags::Infrared.bits();
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Green,
                    "You can see in the dark!\n",
                );
            } else if infra != 15 && has_infrared {
                let is_god = self.characters[cn].flags & CharacterFlags::God.bits() != 0;

                if !is_god {
                    self.characters[cn].flags &= !CharacterFlags::Infrared.bits();
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Red,
                        "You can no longer see in the dark!\n",
                    );
                }
            }
        }

        // Calculate final skills (with attribute bonuses)
        for (z, &bonus) in skill_bonus
            .iter()
            .enumerate()
            .take(core::skills::MAX_SKILLS)
        {
            let mut final_skill = i32::from(self.characters[cn].skill[z][0])
                + i32::from(self.characters[cn].skill[z][1])
                + bonus;

            // Add attribute bonuses using the proper skill->attribute mapping from `skills`
            let attrs = skills::get_skill_attribs(z);
            let attrib_contribution = (i32::from(self.characters[cn].attrib[attrs[0]][5])
                + i32::from(self.characters[cn].attrib[attrs[1]][5])
                + i32::from(self.characters[cn].attrib[attrs[2]][5]))
                / 5;
            final_skill += attrib_contribution;
            final_skill = final_skill.clamp(1, MAX_ATTRIB_SKILL_VALUE);
            self.characters[cn].skill[z][5] = final_skill as u16;
        }

        // Apply talent-derived armor/weapon percent bonuses to the aggregated
        // (items + permanent + spells) totals before clamping.
        if talent_bonuses.armor_percent != 0 {
            armor += (armor as f32 * (talent_bonuses.armor_percent as f32 / 100.0)).round() as i32;
        }
        if talent_bonuses.weapon_percent != 0 {
            weapon +=
                (weapon as f32 * (talent_bonuses.weapon_percent as f32 / 100.0)).round() as i32;
        }

        // Set final armor
        armor = armor.clamp(0, 250);
        self.characters[cn].armor = armor as i16;

        // Set final weapon
        weapon = weapon.clamp(0, 250);
        self.characters[cn].weapon = weapon as i16;

        // Set final gethit damage
        gethit = gethit.clamp(0, 250);
        self.characters[cn].gethit_dam = gethit as i8;

        // Set final light
        light -= sublight;
        light = light.clamp(0, 250);
        self.characters[cn].light = light as u8;

        // Calculate speed based on mode
        let mut base_speed_calc = 10i32;
        let mode = self.characters[cn].mode;
        let agil = i32::from(self.characters[cn].attrib[core::constants::AT_AGIL as usize][5]);
        let stren = i32::from(self.characters[cn].attrib[core::constants::AT_STREN as usize][5]);
        let speed_mod = i32::from(self.characters[cn].speed_mod);

        if mode == 0 {
            // Sneak mode
            base_speed_calc = (agil + stren) / 50 + speed_mod + 12;
        } else if mode == 1 {
            // Normal mode
            base_speed_calc = (agil + stren) / 50 + speed_mod + 14;
        } else if mode == 2 {
            // Fast mode
            base_speed_calc = (agil + stren) / 50 + speed_mod + 16;
        }

        // Movement speed and attack/action speed are independently derived from the
        // same baseline so a talent bonus to one never affects the other.
        let movement_speed_calc = base_speed_calc
            + (base_speed_calc as f32 * (talent_bonuses.movement_speed_percent as f32 / 100.0))
                .round() as i32
            + flash_haste.1;
        let action_speed_calc = base_speed_calc
            + (base_speed_calc as f32 * (talent_bonuses.attack_speed_percent as f32 / 100.0))
                .round() as i32
            + flash_haste.0
            - flash_slow;

        self.characters[cn].speed = 20 - movement_speed_calc as i16;
        self.characters[cn].speed = self.characters[cn]
            .speed
            .clamp(MIN_SPEEDTAB_INDEX as i16, MAX_SPEEDTAB_SPEED_INDEX as i16);

        // `future3[2]` is a recomputed-every-pass cache of the attack/action speed
        // row (parallel to `speed` but gating `plr_act`'s misc/attack states only).
        self.characters[cn].future3[2] = (20 - action_speed_calc)
            .clamp(MIN_SPEEDTAB_INDEX as i32, MAX_SPEEDTAB_SPEED_INDEX as i32);

        // Cap current stats at their maximums
        if self.characters[cn].a_hp > i32::from(self.characters[cn].hp[5]) * 1000 {
            self.characters[cn].a_hp = i32::from(self.characters[cn].hp[5]) * 1000;
        }
        if self.characters[cn].a_end > i32::from(self.characters[cn].end[5]) * 1000 {
            self.characters[cn].a_end = i32::from(self.characters[cn].end[5]) * 1000;
        }
        if self.characters[cn].a_mana > i32::from(self.characters[cn].mana[5]) * 1000 {
            self.characters[cn].a_mana = i32::from(self.characters[cn].mana[5]) * 1000;
        }

        // Update light if it changed
        let new_light = self.characters[cn].light;
        if old_light != new_light {
            let used = self.characters[cn].used;
            let x = self.characters[cn].x;
            let y = self.characters[cn].y;

            if used == core::constants::USE_ACTIVE
                && x > 0
                && x < core::constants::SERVER_MAPX as i16
                && y > 0
                && y < core::constants::SERVER_MAPY as i16
            {
                let idx = (i32::from(x) + i32::from(y) * core::constants::SERVER_MAPX) as usize;
                let map_char = self.map[idx].ch;

                if map_char == cn as u32 {
                    do_add_light(
                        &mut self.map,
                        &self.items,
                        &self.characters,
                        &self.globals,
                        &mut self.see_map,
                        &mut self.vis,
                        i32::from(x),
                        i32::from(y),
                        i32::from(new_light) - i32::from(old_light),
                    );
                }
            }
        }
    }

    /// Port of `do_regenerate(int cn)` from `svr_do.cpp`
    ///
    /// Handles HP/endurance/mana regeneration and related per-tick updates.
    ///
    /// Responsibilities:
    /// - Apply HP/END/MANA regeneration rules (including moon effects)
    /// - Manage spell durations, shield behavior and active-item wear
    /// - Apply underwater damage and item tear/wear for active players
    /// - Clamp accumulated stats and set timers for low-resource states
    ///
    /// # Arguments
    /// * `cn` - Character id to regenerate (called every tick)
    pub(crate) fn do_regenerate(&mut self, cn: usize) {
        // Check if character is stoned - no regeneration if stoned
        let is_stoned = self.characters[cn].flags & CharacterFlags::Stoned.bits() != 0;

        if is_stoned {
            return;
        }

        // Determine moon multiplier for regen rates
        let mut moonmult = 20;

        let is_player = self.characters[cn].flags & CharacterFlags::Player.bits() != 0;
        let newmoon = self.globals.newmoon != 0;
        let fullmoon = self.globals.fullmoon != 0;

        if newmoon && is_player {
            moonmult = 10; // Slower regen during new moon
        }
        if fullmoon && is_player {
            moonmult = 40; // Faster regen during full moon
        }

        // Check for regeneration prevention flags
        let nohp = self.characters[cn].flags & CharacterFlags::NoHpReg.bits() != 0;
        let noend = self.characters[cn].flags & CharacterFlags::NoEndReg.bits() != 0;
        let nomana = self.characters[cn].flags & CharacterFlags::NoManaReg.bits() != 0;

        // Check if standing in underwater tile
        let x = self.characters[cn].x as usize;
        let y = self.characters[cn].y as usize;
        let map_idx = x + y * core::constants::SERVER_MAPX as usize;
        let uwater = self.map[map_idx].flags & u64::from(core::constants::MF_UWATER) != 0;

        let mut uwater_active = uwater;
        let mut hp_regen = false;
        let mut mana_regen = false;
        let mut gothp = 0i32;

        // Scale factor: convert per-tick values designed for the legacy 18 TPS
        // tick rate to the current tick rate, preserving wall-clock rates.
        let scale = |v: i32| -> i32 { v * core::constants::LEGACY_TICKS / core::constants::TICKS };

        // Process regeneration based on character status (if not stunned)
        let stunned = self.characters[cn].stunned != 0;

        if !stunned {
            let status = self.characters[cn].status;
            let base_status = helpers::ch_base_status(status as u8);

            match base_status {
                // Standing/idle states - regenerate normally
                0..=7 => {
                    let end_pct = self.talent_runtime[cn].end_regen_percent;
                    let hp_pct = self.talent_runtime[cn].hp_regen_percent;
                    let mana_pct = self.talent_runtime[cn].mana_regen_percent;

                    if !noend {
                        let mut end_gain = scale(moonmult * 4);

                        // Add bonus from Rest skill
                        if self.characters[cn].skill[skills::SK_REST][0] != 0 {
                            end_gain += scale(
                                i32::from(self.characters[cn].skill[skills::SK_REST][5]) * moonmult
                                    / 30,
                            );
                        }

                        self.characters[cn].a_end += end_gain * (100 + end_pct) / 100;
                    }

                    if !nohp {
                        hp_regen = true;
                        let mut hp_gain = scale(moonmult * 2);
                        // C original: gothp += moonmult (tracks half the HP regen increment)
                        let mut gothp_gain = scale(moonmult);

                        // Add bonus from Regen skill
                        if self.characters[cn].skill[skills::SK_REGEN][0] != 0 {
                            let regen_bonus = scale(
                                i32::from(self.characters[cn].skill[skills::SK_REGEN][5])
                                    * moonmult
                                    / 30,
                            );
                            hp_gain += regen_bonus;
                            gothp_gain += regen_bonus;
                        }

                        let hp_mult = 100 + hp_pct;
                        self.characters[cn].a_hp += hp_gain * hp_mult / 100;
                        gothp += gothp_gain * hp_mult / 100;
                    }

                    if !nomana {
                        let has_medit = self.characters[cn].skill[skills::SK_MEDIT][0] != 0;

                        if has_medit {
                            mana_regen = true;
                            let mut mana_gain = scale(moonmult);
                            mana_gain += scale(
                                i32::from(self.characters[cn].skill[skills::SK_MEDIT][5])
                                    * moonmult
                                    / 30,
                            );
                            self.characters[cn].a_mana += mana_gain * (100 + mana_pct) / 100;
                        }
                    }
                }

                // Walking/turning states - endurance based on mode
                16 | 24 | 32 | 40 | 48 | 60 | 72 | 84 | 96 | 100 | 104 | 108 | 112 | 116 | 120
                | 124 | 128 | 132 | 136 | 140 | 144 | 148 | 152 => {
                    let mode = self.characters[cn].mode;

                    if mode == 2 {
                        // Fast mode drains endurance
                        self.characters[cn].a_end -= scale(25);
                    } else if mode == 0 {
                        // Sneak mode regenerates endurance
                        if !noend {
                            self.characters[cn].a_end += scale(25);
                        }
                    }
                }

                // Attack states - endurance drain based on status2 and mode
                160 | 168 | 176 | 184 => {
                    let status2 = self.characters[cn].status2;
                    let mode = self.characters[cn].mode;

                    if status2 == 0 || status2 == 5 || status2 == 6 {
                        // Attack action
                        if mode == 1 {
                            self.characters[cn].a_end -= scale(12);
                        } else if mode == 2 {
                            self.characters[cn].a_end -= scale(50);
                        }
                    } else {
                        // Misc action
                        if mode == 2 {
                            self.characters[cn].a_end -= scale(25);
                        } else if mode == 0 && !noend {
                            self.characters[cn].a_end += scale(25);
                        }
                    }
                }

                _ => {
                    log::warn!("do_regenerate(): unknown ch_base_status {}.", base_status);
                }
            }
        }

        // Undead characters get bonus HP regeneration
        let is_undead = self.characters[cn].flags & CharacterFlags::Undead.bits() != 0;

        if is_undead {
            hp_regen = true;
            self.characters[cn].a_hp += scale(650);
            gothp += scale(650);
        }

        // Amulet of Ankh (item 768) provides additional regeneration
        let worn_neck = self.characters[cn].worn[core::constants::WN_NECK];
        if worn_neck != 0 {
            let is_ankh = self.items[worn_neck as usize].temp == 768;

            if is_ankh {
                let has_regen = self.characters[cn].skill[skills::SK_REGEN][0] != 0;
                let has_rest = self.characters[cn].skill[skills::SK_REST][0] != 0;
                let has_medit = self.characters[cn].skill[skills::SK_MEDIT][0] != 0;

                if has_regen {
                    self.characters[cn].a_hp += scale(
                        i32::from(self.characters[cn].skill[skills::SK_REGEN][5]) * moonmult / 60,
                    );
                }
                if has_rest {
                    self.characters[cn].a_end += scale(
                        i32::from(self.characters[cn].skill[skills::SK_REST][5]) * moonmult / 60,
                    );
                }
                if has_medit {
                    self.characters[cn].a_mana += scale(
                        i32::from(self.characters[cn].skill[skills::SK_MEDIT][5]) * moonmult / 60,
                    );
                }
            }
        }

        // Cap accumulated stats at their maximums (max * 1000)
        if self.characters[cn].a_hp > i32::from(self.characters[cn].hp[5]) * 1000 {
            self.characters[cn].a_hp = i32::from(self.characters[cn].hp[5]) * 1000;
        }
        if self.characters[cn].a_end > i32::from(self.characters[cn].end[5]) * 1000 {
            self.characters[cn].a_end = i32::from(self.characters[cn].end[5]) * 1000;
        }
        if self.characters[cn].a_mana > i32::from(self.characters[cn].mana[5]) * 1000 {
            self.characters[cn].a_mana = i32::from(self.characters[cn].mana[5]) * 1000;
        }

        // Set timer when regenerating below 90% of max
        if hp_regen {
            let needs_timer = self.characters[cn].a_hp < i32::from(self.characters[cn].hp[5]) * 900;
            if needs_timer {
                self.characters[cn].data[92] = core::constants::TICKS * 60;
            }
        }

        if mana_regen {
            let needs_timer =
                self.characters[cn].a_mana < i32::from(self.characters[cn].mana[5]) * 900;
            if needs_timer {
                self.characters[cn].data[92] = core::constants::TICKS * 60;
            }
        }

        // Force to sneak mode if exhausted
        let is_exhausted = self.characters[cn].a_end < 1500;
        let mode = self.characters[cn].mode;

        if is_exhausted && mode != 0 {
            self.characters[cn].mode = 0;
            self.characters[cn].set_do_update_flags();

            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                "You're exhausted.\n",
            );
        }

        // Decrement escape timer
        if self.characters[cn].escape_timer > 0 {
            self.characters[cn].escape_timer -= 1;
        }

        // Process spell effects
        for spell_slot in 0..20 {
            let spell_item = self.characters[cn].spell[spell_slot];

            if spell_item == 0 {
                continue;
            }

            let is_permspell =
                self.items[spell_item as usize].flags & ItemFlags::IF_PERMSPELL.bits() != 0;

            if is_permspell {
                // Permanent spell - apply ongoing HP/end/mana drain/gain
                let hp_change = self.items[spell_item as usize].hp[0];
                let end_change = self.items[spell_item as usize].end[0];
                let mana_change = self.items[spell_item as usize].mana[0];

                let mut killed = false;
                let mut end_depleted = false;
                let mut mana_depleted = false;

                if hp_change != -1 {
                    self.characters[cn].a_hp += i32::from(hp_change);
                    if self.characters[cn].a_hp < 500 {
                        killed = true;
                    }
                }
                if end_change != -1 {
                    self.characters[cn].a_end += i32::from(end_change);
                    if self.characters[cn].a_end < 500 {
                        self.characters[cn].a_end = 500;
                        end_depleted = true;
                    }
                }
                if mana_change != -1 {
                    self.characters[cn].a_mana += i32::from(mana_change);
                    if self.characters[cn].a_mana < 500 {
                        self.characters[cn].a_mana = 500;
                        mana_depleted = true;
                    }
                }

                if killed {
                    let spell_name = self.items[spell_item as usize].get_name().to_owned();
                    log::info!("Character {} killed by spell: {}", cn, spell_name);
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Red,
                        &format!("The {} killed you!\n", spell_name),
                    );
                    do_area_log(
                        &self.map,
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        0,
                        0,
                        0,
                        FontColor::Red,
                        &format!("The {} killed {}.\n", spell_name, cn),
                    );
                    self.do_character_killed(cn, 0, false);
                    return;
                }

                if end_depleted {
                    let spell_name = self.items[spell_item as usize].get_name().to_owned();
                    self.items[spell_item as usize].active = 0;
                    log::info!(
                        "{} ran out due to lack of endurance for cn={}",
                        spell_name,
                        cn
                    );
                }

                if mana_depleted {
                    let spell_name = self.items[spell_item as usize].get_name().to_owned();
                    self.items[spell_item as usize].active = 0;
                    log::info!("{} ran out due to lack of mana for cn={}", spell_name, cn);
                }
            } else {
                // Temporary spell - decrement timer
                if self.items[spell_item as usize].active > 0 {
                    self.items[spell_item as usize].active -= 1;
                }

                let mut active = self.items[spell_item as usize].active;

                // Warn when spell is about to run out
                if active == core::constants::TICKS as u32 * 30 {
                    let spell_name = self.items[spell_item as usize].get_name().to_owned();
                    let is_player_or_usurp = self.characters[cn].flags
                        & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits())
                        != 0;
                    let temp = self.characters[cn].temp;
                    let companion_owner = self.characters[cn].data[63];

                    if is_player_or_usurp {
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Red,
                            &format!("{} is about to run out.\n", spell_name),
                        );
                    } else if temp == core::constants::CT_COMPANION as u16 && companion_owner != 0 {
                        let co = companion_owner as usize;
                        if co > 0 && co < MAXCHARS {
                            let is_sane_player = self.characters[co].used
                                == core::constants::USE_ACTIVE
                                && self.characters[co].flags & CharacterFlags::Player.bits() != 0;

                            if is_sane_player {
                                let item_temp = self.items[spell_item as usize].temp;

                                // Only inform owner about certain spell types
                                if item_temp == skills::SK_BLESS as u16
                                    || item_temp == skills::SK_PROTECT as u16
                                    || item_temp == skills::SK_ENHANCE as u16
                                {
                                    let co_name = self.characters[co].get_name().to_owned();

                                    do_sayx(
                                        &self.map,
                                        &mut self.characters,
                                        &mut self.outbox,
                                        cn,
                                        format!(
                                            "My spell {} is running out, {}.",
                                            spell_name, co_name,
                                        )
                                        .as_str(),
                                    );
                                }
                            }
                        }
                    }
                }

                // Check item temp for special handling
                let item_temp = self.items[spell_item as usize].temp;

                // Water breathing spell cancels underwater damage
                if item_temp == 649 {
                    uwater_active = false;
                }

                // Magic Shield spell - update armor based on remaining duration
                if item_temp == skills::SK_MSHIELD as u16 {
                    let old_armor = self.items[spell_item as usize].armor[1];
                    let (new_armor, new_power) = driver::skill::mshield_strength(active);

                    self.items[spell_item as usize].armor[1] = new_armor;
                    self.items[spell_item as usize].power = new_power;

                    if old_armor != new_armor {
                        self.characters[cn].set_do_update_flags();
                    }
                }

                // Parasite / Contagion / Lava Burn damage-over-time.
                // Each spell-item stores the caster in `data[0]` and ticks
                // once per second based on remaining duration. Damage scales
                // with `power`; Parasite-family spells also heal the caster.
                if item_temp == skills::SK_PARASITE as u16
                    || item_temp == skills::SK_CONTAGION as u16
                    || item_temp == skills::SK_LAVA_BLAST as u16
                {
                    let item = &self.items[spell_item as usize];
                    let duration = item.duration as i32;
                    let active_i = active as i32;
                    let power = item.power as i32;
                    let caster = item.data[0] as usize;
                    // Tick once per second of real time.
                    let elapsed = duration - active_i;
                    if elapsed > 0 && elapsed % core::constants::TICKS == 0 {
                        let base_dam = ((power * 3) / 4).max(1);
                        let dam = match item_temp {
                            temp if temp == skills::SK_CONTAGION as u16 => base_dam * 2,
                            temp if temp == skills::SK_LAVA_BLAST as u16 => (base_dam / 2).max(1),
                            _ => base_dam,
                        };
                        let dam_unit = dam * 1000;
                        // Apply DoT directly without going through do_hurt to
                        // avoid amplifying with armor (the parasite eats
                        // flesh from the inside).
                        self.characters[cn].a_hp -= dam_unit;
                        // Lifesteal: Parasite-family spells return 25% of damage dealt, if
                        // still alive and a sane character index. Lava Blast only burns.
                        if item_temp != skills::SK_LAVA_BLAST as u16
                            && core::types::Character::is_sane_character(caster)
                            && caster != cn
                            && self.characters[caster].used == core::constants::USE_ACTIVE
                        {
                            let heal = dam_unit / 4;
                            self.characters[caster].a_hp += heal;
                            let max_hp = i32::from(self.characters[caster].hp[5]) * 1000;
                            if self.characters[caster].a_hp > max_hp {
                                self.characters[caster].a_hp = max_hp;
                            }
                        }
                        if self.characters[cn].a_hp < 500 {
                            self.characters[cn].a_hp = 500;
                            let spell_name = self.items[spell_item as usize].get_name().to_owned();
                            do_character_log(
                                &self.characters,
                                &mut self.outbox,
                                cn,
                                FontColor::Red,
                                &format!("The {} killed you!\n", spell_name),
                            );
                            // A lethal DoT tick still credits the caster with the
                            // kill experience they would have earned in melee.
                            let payout = kill_exp_payout(
                                &self.map,
                                &self.items,
                                &self.characters,
                                caster,
                                cn,
                            );
                            self.do_character_killed(cn, caster, false);
                            if let Some((exp, rank)) = payout {
                                self.do_give_exp(caster, exp, 1, rank);
                            }
                            return;
                        }
                    }
                }

                // Rains of Renewal heal-over-time. Ticks once per second of
                // real time, restoring HP scaled by the caster's skill power.
                if item_temp == skills::SK_RAINS_OF_RENEWAL as u16 {
                    let item = &self.items[spell_item as usize];
                    let duration = item.duration as i32;
                    let active_i = active as i32;
                    let power = item.power as i32;
                    let elapsed = duration - active_i;
                    if elapsed > 0 && elapsed % core::constants::TICKS == 0 {
                        let heal = ((power * 3) / 4).max(1) * 1000;
                        self.characters[cn].a_hp += heal;
                        let max_hp = i32::from(self.characters[cn].hp[5]) * 1000;
                        if self.characters[cn].a_hp > max_hp {
                            self.characters[cn].a_hp = max_hp;
                        }
                    }
                }

                // Revenant Conduit endurance drain. Ticks once per second
                // while the spell is active, costing 1 endurance per live
                // companion (at least 1) so a second companion is not free
                // lifesteal; if the caster runs out of endurance the marker
                // expires early.
                if item_temp == skills::SK_REVENANT_CONDUIT2 as u16 {
                    let item = &self.items[spell_item as usize];
                    let duration = item.duration as i32;
                    let active_i = active as i32;
                    let elapsed = duration - active_i;
                    if elapsed > 0 && elapsed % core::constants::TICKS == 0 {
                        let companions =
                            driver::skill::owned_live_companion_count(&self.characters, cn);
                        let drain = 1000 * companions.max(1);
                        self.characters[cn].a_end -= drain;
                        if self.characters[cn].a_end <= 0 {
                            self.characters[cn].a_end = 0;
                            self.items[spell_item as usize].active = 0;
                            active = 0;
                        }
                    }
                }

                // Handle spell expiration
                if active == 0 {
                    let spell_name = self.items[spell_item as usize].get_name().to_owned();

                    // Recall spell - teleport character
                    if item_temp == skills::SK_RECALL as u16 {
                        let char_used = self.characters[cn].used;

                        if char_used == core::constants::USE_ACTIVE {
                            let old_x = self.characters[cn].x;
                            let old_y = self.characters[cn].y;
                            let dest_x = self.items[spell_item as usize].data[0];
                            let dest_y = self.items[spell_item as usize].data[1];
                            let is_invisible =
                                self.characters[cn].flags & CharacterFlags::Invisible.bits() != 0;

                            if God::transfer_char(self, cn, dest_x as usize, dest_y as usize)
                                && !is_invisible
                            {
                                EffectManager::fx_add_effect(
                                    &mut self.effects,
                                    12,
                                    0,
                                    i32::from(old_x),
                                    i32::from(old_y),
                                    0,
                                );

                                EffectManager::fx_add_effect(
                                    &mut self.effects,
                                    12,
                                    0,
                                    dest_x as i32,
                                    dest_y as i32,
                                    0,
                                );
                            }

                            // Reset character state
                            self.characters[cn].status = 0;
                            self.characters[cn].attack_cn = 0;
                            self.characters[cn].skill_nr = 0;
                            self.characters[cn].goto_x = 0;
                            self.characters[cn].use_nr = 0;
                            self.characters[cn].misc_action = 0;
                            self.characters[cn].dir = core::constants::DX_DOWN;
                        }
                    } else {
                        do_character_log(
                            &self.characters,
                            &mut self.outbox,
                            cn,
                            FontColor::Red,
                            &format!("{} ran out.\n", spell_name),
                        );
                    }

                    if item_temp == skills::SK_REVENANT_CONDUIT2 as u16 {
                        driver::skill::restat_owned_companions(
                            &self.items,
                            &mut self.characters,
                            &self.globals,
                            cn,
                        );
                    }

                    // Remove spell
                    self.items[spell_item as usize].used = core::constants::USE_EMPTY;
                    self.characters[cn].spell[spell_slot] = 0;
                    self.characters[cn].set_do_update_flags();
                }
            }
        }

        // Handle underwater damage for players
        if uwater_active {
            let is_player = self.characters[cn].flags & CharacterFlags::Player.bits() != 0;
            let is_immortal = self.characters[cn].flags & CharacterFlags::Immortal.bits() != 0;

            if is_player && !is_immortal {
                self.characters[cn].a_hp -= scale(250) + gothp;

                let is_dead = self.characters[cn].a_hp < 500;
                if is_dead {
                    self.do_character_killed(cn, 0, false);
                }
            }
        }

        // Handle item tear and wear for active players
        let used = self.characters[cn].used;
        let is_player = self.characters[cn].flags & CharacterFlags::Player.bits() != 0;

        if used == core::constants::USE_ACTIVE && is_player {
            driver::char_item_expire(
                &self.map,
                &mut self.items,
                &mut self.characters,
                &self.globals,
                &mut self.outbox,
                &mut self.ice_cloak_clock,
                cn,
            );
        }
    }

    /// Port of `do_check_new_level(cn)` from `svr_do.cpp`.
    ///
    /// Evaluates whether the character has reached the next rank threshold
    /// and grants the appropriate increases to HP/END/MANA. Also handles
    /// announcements and any herald/NPC notifications required on level up.
    ///
    /// # Arguments
    /// * `cn` - Character id to check for level advancement
    pub(crate) fn do_check_new_level(&mut self, cn: usize) {
        // Only for players
        if (self.characters[cn].flags & CharacterFlags::Player.bits()) == 0 {
            return;
        }

        let rank = core::ranks::points2rank(self.characters[cn].points_tot as u32) as usize;

        // Check if current rank is less than new rank
        if (self.characters[cn].data[45] as usize) < rank {
            let (hp, end, mana) = if (self.characters[cn].kindred
                & ((traits::KIN_TEMPLAR | traits::KIN_ARCHTEMPLAR) as i32))
                != 0
            {
                (15, 10, 5)
            } else if (self.characters[cn].kindred
                & ((traits::KIN_MERCENARY
                    | traits::KIN_SORCERER
                    | traits::KIN_WARRIOR
                    | traits::KIN_SEYAN_DU) as i32))
                != 0
            {
                (10, 10, 10)
            } else if (self.characters[cn].kindred
                & ((traits::KIN_HARAKIM | traits::KIN_ARCHHARAKIM) as i32))
                != 0
            {
                (5, 10, 15)
            } else {
                return; // Unknown kindred, don't proceed
            };

            let old_rank = self.characters[cn].data[45] as usize;
            let diff = rank - old_rank;

            let crossed_milestones =
                u16::from(ranks::talent_points_awarded_between(old_rank, rank));
            let total_entitlement = u16::from(ranks::talent_points_awarded_between(0, rank));
            let current_total_talent_points =
                u16::from(available_talent_points(&self.characters[cn].future1))
                    + (total_points_spent(&self.characters[cn].future1) as u16);

            let remaining_entitlement =
                total_entitlement.saturating_sub(current_total_talent_points);
            let talent_points = crossed_milestones.min(remaining_entitlement) as u8;

            self.characters[cn].data[45] = rank as i32;
            if talent_points > 0 {
                grant_talent_points(&mut self.characters[cn].future1, talent_points);
            }

            // Log level up message
            if diff == 1 {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "You rose a level! Congratulations! You received {} hitpoints, {} endurance and {} mana.\n",
                        hp * diff,
                        end * diff,
                        mana * diff
                    ),
                );
            } else {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "You rose {} levels! Congratulations! You received {} hitpoints, {} endurance and {} mana.\n",
                        diff,
                        hp * diff,
                        end * diff,
                        mana * diff
                    ),
                );
            }

            if talent_points == 1 {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    "You gained 1 talent point. Open the Talents panel to spend it.\n",
                );
            } else if talent_points > 1 {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    core::types::FontColor::Yellow,
                    &format!(
                        "You gained {} talent points. Open the Talents panel to spend them.\n",
                        talent_points
                    ),
                );
            }

            // Find an NPC to announce the rank
            let temp = if (self.characters[cn].kindred & (traits::KIN_PURPLE as i32)) != 0 {
                core::constants::CT_PRIEST
            } else {
                core::constants::CT_LGUARD
            };

            // Find a character with appropriate template
            let mut herald_cn = 0;
            for n in 1..core::constants::MAXCHARS {
                if self.characters[n].used != core::constants::USE_ACTIVE {
                    continue;
                }
                if (self.characters[n].flags & CharacterFlags::Body.bits()) != 0 {
                    continue;
                }
                if self.characters[n].temp == temp as u16 {
                    herald_cn = n;
                    break;
                }
            }

            // Have the herald yell it out
            if herald_cn != 0 {
                let char_name = self.characters[cn].get_name().to_owned();
                let rank_name = ranks::rank_name_by_index(rank);
                let message = format!(
                    "Hear ye, hear ye! {} has attained the rank of {}!",
                    char_name, rank_name
                );

                do_shout(
                    &mut self.characters,
                    &mut self.outbox,
                    &self.god_password,
                    herald_cn,
                    &message,
                );
            }

            // Award stat increases
            self.characters[cn].hp[1] = (hp * rank) as u16;
            self.characters[cn].end[1] = (end * rank) as u16;
            self.characters[cn].mana[1] = (mana * rank) as u16;

            do_update_char(&mut self.characters, cn);

            // Push the new rank to the API-side character record right away so
            // the character-selection screen shows the correct rank sigil
            // instead of whatever rank was current at the last login.
            self.sync_character_selection_metadata(cn);

            let player_id = self.characters[cn].player as usize;
            if player_id > 0 && player_id < self.players.len() && self.players[player_id].usnr == cn
            {
                crate::player::commands::send_set_char_talents(self, player_id);
                crate::player::commands::send_set_char_rune_state(self, player_id);
            }
        }
    }

    /// Spectral Pact: moves `item.power` percent of the victim's post-armor
    /// damage onto their living ghost companions, split evenly.
    ///
    /// Each share is applied through `do_hurt` with [`PACT_REDIRECT_BIT`] set,
    /// so it is neither mitigated again by the companion's armor nor
    /// redirected a second time. The advertised percentage is therefore
    /// exact: the owner keeps `100 - power` percent of what they would have
    /// lost, and the companions lose the rest.
    ///
    /// # Arguments
    /// * `cn` - Attacker character id
    /// * `co` - Victim character id (the pact owner)
    /// * `dam` - Post-armor damage in thousandths of HP
    /// * `type_hurt` - Damage type code, passed through to the companion hits
    ///
    /// # Returns
    /// Damage (thousandths of HP) left for the owner.
    fn apply_spectral_pact_redirect(
        &mut self,
        cn: usize,
        co: usize,
        dam: i32,
        type_hurt: i32,
    ) -> i32 {
        if dam <= 0 {
            return dam;
        }
        let pact_pct = self.characters[co].spell[..20]
            .iter()
            .map(|&spell| spell as usize)
            .find(|&item| item != 0 && self.items[item].temp == skills::SK_SPECTRAL_PACT2 as u16)
            .map(|item| i64::from(self.items[item].power))
            .unwrap_or(0);
        if pact_pct <= 0 {
            return dam;
        }

        let mut companions: Vec<usize> = Vec::new();
        for slot in [
            core::constants::CHD_COMPANION,
            core::constants::CHD_COMPANION2,
        ] {
            let cc = self.characters[co].data[slot] as usize;
            if cc != 0
                && !companions.contains(&cc)
                && core::types::Character::is_sane_character(cc)
                && self.characters[cc].used == core::constants::USE_ACTIVE
                && (self.characters[cc].flags & CharacterFlags::Body.bits()) == 0
                && self.characters[cc].data[63] == co as i32
            {
                companions.push(cc);
            }
        }
        if companions.is_empty() {
            return dam;
        }

        let redirected_total = (i64::from(dam) * pact_pct / 100) as i32;
        let per_companion = redirected_total / companions.len() as i32;
        if per_companion <= 0 {
            return dam;
        }
        let n_companions = companions.len() as i32;
        for cc in companions {
            // Ignore the returned damage figure; the headline number reported
            // back to the attacker reflects only the owner's portion.
            self.do_hurt(cn, cc, per_companion, type_hurt | PACT_REDIRECT_BIT);
        }
        (dam - per_companion * n_companions).max(0)
    }

    /// Port of `do_hurt(cn, co, dam, type)` from `svr_do.cpp`.
    ///
    /// Applies damage to a target character (`co`) inflicted by `cn`.
    /// This routine handles armor degradation, magical shields, damage
    /// scaling by type, experience awards for attackers, death handling,
    /// possible god-saves, and reactive gethit damage.
    ///
    /// # Arguments
    /// * `cn` - Attacker character id
    /// * `co` - Target character id
    /// * `dam` - Raw damage value (scaled internally)
    /// * `type_hurt` - Damage type code (influences scaling/FX)
    ///
    /// # Returns
    /// Actual damage dealt in game units (after internal scaling/truncation)
    pub(crate) fn do_hurt(&mut self, cn: usize, co: usize, dam: i32, type_hurt: i32) -> i32 {
        // Spectral Pact: high bit of `type_hurt` is reserved as a recursion
        // sentinel so a redirected hit on the companion does not itself
        // trigger another redirect. Strip it before any of the existing
        // comparisons run.
        let is_pact_redirect = (type_hurt & PACT_REDIRECT_BIT) != 0;
        let is_parried = (type_hurt & PARRY_BIT) != 0;
        let type_hurt = type_hurt & !(PACT_REDIRECT_BIT | PARRY_BIT);

        // Quick sanity/body check
        let is_body = (self.characters[co].flags & CharacterFlags::Body.bits()) != 0;
        if is_body {
            return 0;
        }

        // A redirected Spectral Pact share is already mitigated by the owner's
        // armor and scaled to thousandths of HP, so the companion's own armor
        // and shields do not apply to it a second time.
        let mut dam = if is_pact_redirect {
            dam
        } else {
            mitigate_hurt(
                &mut self.items,
                &mut self.characters,
                &mut self.outbox,
                co,
                dam,
                type_hurt,
            )
        };
        if is_parried {
            dam = dam * (100 - PARRY_MITIGATION_PERCENT) / 100;
        }

        // Determine noexp conditions
        let mut noexp = 0;
        if cn != 0
            && (self.characters[cn].flags & CharacterFlags::Player.bits()) == 0
            && self.characters[cn].data[63] == co as i32
        {
            noexp = 1;
        }
        if (self.characters[co].flags & CharacterFlags::Player.bits()) != 0 {
            noexp = 1;
        }
        if self.characters[co].temp == core::constants::CT_COMPANION as u16
            && (self.characters[co].flags & CharacterFlags::Thrall.bits()) == 0
        {
            noexp = 1;
        }

        // Immortal characters take no damage
        let is_immortal = (self.characters[co].flags & CharacterFlags::Immortal.bits()) != 0;
        if is_immortal {
            dam = 0;
        }

        // Spectral Pact moves a share of what the victim would actually lose
        // onto their companions.
        if !is_pact_redirect && co != cn {
            dam = self.apply_spectral_pact_redirect(cn, co, dam, type_hurt);
        }

        // Notifications for visible hits
        if type_hurt != 3 {
            let cn_x = self.characters[cn].x;
            let cn_y = self.characters[cn].y;
            self.do_area_notify(
                cn as i32,
                co as i32,
                i32::from(cn_x),
                i32::from(cn_y),
                i32::from(core::constants::NT_SEEHIT),
                cn as i32,
                co as i32,
                0,
                0,
            );
            self.do_notify_character(
                co as u32,
                i32::from(core::constants::NT_GOTHIT),
                cn as i32,
                dam / 1000,
                0,
                0,
            );
            self.do_notify_character(
                cn as u32,
                i32::from(core::constants::NT_DIDHIT),
                co as i32,
                dam / 1000,
                0,
                0,
            );
        }

        if dam < 1 {
            return 0;
        }

        // Award some experience for damaging blows
        if type_hurt != 2 && type_hurt != 3 && noexp == 0 {
            let mut tmp = dam / 4000;
            if tmp > 0 && cn != 0 {
                tmp = helpers::scale_exps(&self.characters[cn], &self.characters[co], tmp);
                if tmp > 0 {
                    self.characters[cn].points += tmp;
                    self.characters[cn].points_tot += tmp;
                    self.do_check_new_level(cn);
                }
            }
        }

        // Set map injury flags and show FX
        if type_hurt != 1 {
            let co_x = self.characters[co].x;
            let co_y = self.characters[co].y;
            let idx = (i32::from(co_x) + i32::from(co_y) * core::constants::SERVER_MAPX) as usize;
            if dam < 10000 {
                self.map[idx].flags |= core::constants::MF_GFX_INJURED;
            } else if dam < 30000 {
                self.map[idx].flags |=
                    core::constants::MF_GFX_INJURED | core::constants::MF_GFX_INJURED1;
            } else if dam < 50000 {
                self.map[idx].flags |=
                    core::constants::MF_GFX_INJURED | core::constants::MF_GFX_INJURED2;
            } else {
                self.map[idx].flags |= core::constants::MF_GFX_INJURED
                    | core::constants::MF_GFX_INJURED1
                    | core::constants::MF_GFX_INJURED2;
            }
            crate::effect::EffectManager::fx_add_effect(
                &mut self.effects,
                i32::from(core::constants::FX_INJURED),
                8,
                i32::from(co_x),
                i32::from(co_y),
                0,
            );
        }

        // Combined map flags for arena checks (C includes both co/cn positions).
        let co_idx = (i32::from(self.characters[co].x)
            + i32::from(self.characters[co].y) * core::constants::SERVER_MAPX)
            as usize;
        let mut mf_flags = self.map[co_idx].flags;
        if cn != 0 {
            let cn_idx = (i32::from(self.characters[cn].x)
                + i32::from(self.characters[cn].y) * core::constants::SERVER_MAPX)
                as usize;
            mf_flags |= self.map[cn_idx].flags;
        }

        // God save check
        let will_die_hp = self.characters[co].a_hp - dam;
        let saved_by_god = (will_die_hp < 500) && (self.characters[co].luck >= 100);

        if saved_by_god
            && (mf_flags & u64::from(core::constants::MF_ARENA)) == 0
            && helpers::random_mod_i32(10000) < 5000 + self.characters[co].luck
        {
            // Save the character
            self.characters[co].a_hp = i32::from(self.characters[co].hp[5]) * 500;
            self.characters[co].luck /= 2;
            self.characters[co].data[44] += 1; // saved counter

            do_character_log(
                &self.characters,
                &mut self.outbox,
                co,
                core::types::FontColor::Yellow,
                "A god reached down and saved you from the killing blow. You must have done the gods a favor sometime in the past!\n",
            );
            let co_x = self.characters[co].x;
            let co_y = self.characters[co].y;
            do_area_log(
                &self.map,
                &self.characters,
                &mut self.outbox,
                co,
                0,
                i32::from(co_x),
                i32::from(co_y),
                core::types::FontColor::Yellow,
                &format!(
                    "A god reached down and saved {} from the killing blow.\n",
                    self.characters[co].get_name().to_owned()
                ),
            );
            crate::effect::EffectManager::fx_add_effect(
                &mut self.effects,
                6,
                0,
                i32::from(co_x),
                i32::from(co_y),
                0,
            );
            let temple_x = self.characters[co].temple_x as usize;
            let temple_y = self.characters[co].temple_y as usize;
            God::transfer_char(self, co, temple_x, temple_y);
            let new_x = self.characters[co].x;
            let new_y = self.characters[co].y;
            crate::effect::EffectManager::fx_add_effect(
                &mut self.effects,
                6,
                0,
                i32::from(new_x),
                i32::from(new_y),
                0,
            );

            self.do_notify_character(
                cn as u32,
                i32::from(core::constants::NT_DIDKILL),
                co as i32,
                0,
                0,
                0,
            );
            let cn_x = i32::from(self.characters[cn].x);
            let cn_y = i32::from(self.characters[cn].y);
            self.do_area_notify(
                cn as i32,
                co as i32,
                cn_x,
                cn_y,
                i32::from(core::constants::NT_SEEKILL),
                cn as i32,
                co as i32,
                0,
                0,
            );
            return dam / 1000;
        }

        // Subtract HP and let an active Revenant Conduit return part of a
        // ghost companion's actual post-mitigation damage to its owner.
        let applied_damage = dam.min(self.characters[co].a_hp.max(0));
        self.characters[co].a_hp -= dam;
        apply_revenant_conduit_heal(&self.items, &mut self.characters, cn, applied_damage);

        // Warn about low HP
        let cur_hp = self.characters[co].a_hp;
        if (500..8000).contains(&cur_hp) {
            do_character_log(
                &self.characters,
                &mut self.outbox,
                co,
                core::types::FontColor::Red,
                "You're almost dead... Give running a try!\n",
            );
        }

        // Handle death
        if cur_hp < 500 {
            let cn_x = i32::from(self.characters[cn].x);
            let cn_y = i32::from(self.characters[cn].y);
            let co_name = self.characters[co].get_name().to_owned();
            do_area_log(
                &self.map,
                &self.characters,
                &mut self.outbox,
                cn,
                co,
                cn_x,
                cn_y,
                core::types::FontColor::Red,
                &format!("{} is dead!\n", co_name),
            );
            let cn_name = self.characters[cn].get_name().to_owned();
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                core::types::FontColor::Red,
                &format!("You killed {}.\n", co_name),
            );

            if (self.characters[cn].flags & CharacterFlags::Invisible.bits()) != 0 {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    co,
                    core::types::FontColor::Red,
                    "Oh dear, that blow was fatal. Somebody killed you...\n",
                );
            } else {
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    co,
                    core::types::FontColor::Red,
                    &format!("Oh dear, that blow was fatal. {} killed you...\n", cn_name),
                );
            }

            self.do_notify_character(
                cn as u32,
                i32::from(core::constants::NT_DIDKILL),
                co as i32,
                0,
                0,
                0,
            );
            let cn_x = i32::from(self.characters[cn].x);
            let cn_y = i32::from(self.characters[cn].y);
            self.do_area_notify(
                cn as i32,
                co as i32,
                cn_x,
                cn_y,
                i32::from(core::constants::NT_SEEKILL),
                cn as i32,
                co as i32,
                0,
                0,
            );

            // Score and EXP handing (defer to helpers/stubs)
            let payout = if type_hurt != 2 {
                kill_exp_payout(&self.map, &self.items, &self.characters, cn, co)
            } else {
                None
            };

            self.do_character_killed(co, cn, false);

            if let Some((exp, rank)) = payout {
                self.do_give_exp(cn, exp, 1, rank);
            }

            self.characters[cn].cerrno = core::constants::ERR_SUCCESS as u16;
        } else {
            // Reactive damage (gethit)
            if type_hurt == 0 {
                let gethit = self.characters[co].gethit_dam;
                if gethit > 0 {
                    let odam = helpers::random_mod_i32(i32::from(gethit)) + 1;
                    // call do_hurt on attacker
                    self.do_hurt(co, cn, odam, 3);
                }
            }
        }

        dam / 1000
    }
}
/// Heals a ghost companion's owner from damage dealt while Revenant Conduit is active.
///
/// The conduit marker stores the ghost-skill boost percentage. Its healing
/// percentage is one third of that value, scaling from 10% to 50% as the
/// boost rises from +30% to +150% over conduit skill 0–100.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `attacker` - Character index that dealt the damage.
/// * `damage` - Post-mitigation damage in internal thousandths-of-HP units.
fn apply_revenant_conduit_heal(
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    attacker: usize,
    damage: i32,
) {
    if damage <= 0 || characters[attacker].temp != core::constants::CT_COMPANION as u16 {
        return;
    }

    let owner = characters[attacker].data[63] as usize;
    if owner == 0
        || !core::types::Character::is_sane_character(owner)
        || characters[owner].used != core::constants::USE_ACTIVE
        || (characters[owner].flags & CharacterFlags::Player.bits()) == 0
    {
        return;
    }

    let conduit_boost = characters[owner].spell[..20]
        .iter()
        .map(|&spell| spell as usize)
        .find(|&item| {
            item != 0
                && items[item].used == core::constants::USE_ACTIVE
                && items[item].active > 0
                && items[item].temp == skills::SK_REVENANT_CONDUIT2 as u16
        })
        .map(|item| items[item].power as i32)
        .unwrap_or(0);
    let heal_percent = (conduit_boost / 3).clamp(0, 50);
    if heal_percent == 0 {
        return;
    }

    let heal = damage.saturating_mul(heal_percent) / 100;
    let max_hp = i32::from(characters[owner].hp[5]) * 1000;
    characters[owner].a_hp = characters[owner].a_hp.saturating_add(heal).min(max_hp);
}

/// Helper function to check if character wears a specific item
/// Port of part of `really_update_char`
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
pub(crate) fn char_wears_item(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    cn: usize,
    item_template: u16,
) -> bool {
    for n in 0..20 {
        let item_idx = characters[cn].worn[n];
        if item_idx != 0 && items[item_idx as usize].temp == item_template {
            return true;
        }
    }
    false
}

/// Set the update/save flags for a character (port of `do_update_char`)
///
/// # Arguments
///
/// * `characters` - Character table.
pub(crate) fn do_update_char(characters: &mut [core::types::Character], cn: usize) {
    characters[cn].set_do_update_flags();
}

/// Remove all active spell items from a character (port of `remove_spells`)
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
pub(crate) fn remove_spells(
    items: &mut [core::types::Item],
    characters: &mut [core::types::Character],
    cn: usize,
) {
    for n in 0..20 {
        let spell_item = characters[cn].spell[n];
        if spell_item == 0 {
            continue;
        }
        let in_idx = spell_item as usize;
        if in_idx < items.len() {
            items[in_idx].used = core::constants::USE_EMPTY;
        }
        characters[cn].spell[n] = 0;
    }
    do_update_char(characters, cn);
}

/// Port of `do_raise_attrib(cn, nr)` from `svr_do.cpp`.
///
/// Attempts to raise a base attribute using available character points.
/// Validates bounds and point cost before incrementing the attribute and
/// deducting points.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character id
/// * `attrib` - Attribute index (0..4)
///
/// # Returns
/// * `true` if the attribute was raised, `false` otherwise
pub(crate) fn do_raise_attrib(
    characters: &mut [core::types::Character],
    cn: usize,
    attrib: i32,
) -> bool {
    let attrib_idx = attrib as usize;
    if attrib_idx >= 5 {
        return false;
    }

    let current_val = characters[cn].attrib[attrib_idx][0];
    let max_val = characters[cn].attrib[attrib_idx][2];
    let diff = characters[cn].attrib[attrib_idx][3];
    let available_points = characters[cn].points;

    // Can't raise if current value is 0 or already at max
    if current_val == 0 || current_val >= max_val {
        return false;
    }

    // Calculate points needed to raise this attribute
    let points_needed = points::attrib_needed(i32::from(current_val), i32::from(diff));

    if points_needed > available_points {
        return false;
    }

    // Spend points and raise attribute
    characters[cn].points -= points_needed;
    characters[cn].attrib[attrib_idx][0] += 1;

    true
}

/// Port of `do_raise_hp(cn)` from `svr_do.cpp`.
///
/// Attempts to increase the character's base HP at the cost of
/// character points. Performs validation and updates derived stats.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character id
///
/// # Returns
/// * `true` on success, `false` on failure
pub(crate) fn do_raise_hp(characters: &mut [core::types::Character], cn: usize) -> bool {
    let current_val = characters[cn].hp[0];
    let max_val = characters[cn].hp[2];
    let diff = characters[cn].hp[3];
    let available_points = characters[cn].points;

    if current_val == 0 || current_val >= max_val {
        return false;
    }

    let points_needed = points::hp_needed(i32::from(current_val), i32::from(diff));

    if points_needed > available_points {
        return false;
    }

    characters[cn].points -= points_needed;
    characters[cn].hp[0] += 1;

    true
}

/// Port of `do_raise_end(cn)` from `svr_do.cpp`.
///
/// Attempts to increase the character's base endurance using available
/// character points. Updates derived stats on success.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character id
///
/// # Returns
/// * `true` on success, `false` on failure
pub(crate) fn do_raise_end(characters: &mut [core::types::Character], cn: usize) -> bool {
    let current_val = characters[cn].end[0];
    let max_val = characters[cn].end[2];
    let diff = characters[cn].end[3];
    let available_points = characters[cn].points;

    if current_val == 0 || current_val >= max_val {
        return false;
    }

    let points_needed = points::end_needed(i32::from(current_val), i32::from(diff));

    if points_needed > available_points {
        return false;
    }

    characters[cn].points -= points_needed;
    characters[cn].end[0] += 1;

    do_update_char(characters, cn);

    true
}

/// Port of `do_raise_mana(cn)` from `svr_do.cpp`.
///
/// Attempts to increase the character's base mana using available
/// character points. Validates and updates derived statistics.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character id
///
/// # Returns
/// * `true` on success, `false` on failure
pub(crate) fn do_raise_mana(characters: &mut [core::types::Character], cn: usize) -> bool {
    let current_val = characters[cn].mana[0];
    let max_val = characters[cn].mana[2];
    let diff = characters[cn].mana[3];
    let available_points = characters[cn].points;

    if current_val == 0 || current_val >= max_val {
        return false;
    }

    let points_needed = points::mana_needed(i32::from(current_val), i32::from(diff));

    if points_needed > available_points {
        return false;
    }

    characters[cn].points -= points_needed;
    characters[cn].mana[0] += 1;

    do_update_char(characters, cn);

    true
}

/// Port of `do_raise_skill(cn, nr)` from `svr_do.cpp`.
///
/// Attempts to raise a skill for the character using available points.
/// Validates bounds, costs and updates the character on success.
///
/// # Arguments
/// * `characters` - Character table.
/// * `cn` - Character id
/// * `skill` - Skill index (0..49)
///
/// # Returns
/// * `true` when the skill was increased, `false` otherwise
pub(crate) fn do_raise_skill(
    characters: &mut [core::types::Character],
    cn: usize,
    skill: i32,
) -> bool {
    let skill_idx = skill as usize;
    if skill_idx >= skills::MAX_SKILLS {
        return false;
    }

    let current_val = characters[cn].skill[skill_idx][0];
    let max_val = characters[cn].skill[skill_idx][2];
    let diff = characters[cn].skill[skill_idx][3];
    let available_points = characters[cn].points;

    if current_val == 0 || current_val >= max_val {
        return false;
    }

    let points_needed = points::skill_needed(i32::from(current_val), i32::from(diff));

    if points_needed > available_points {
        return false;
    }

    characters[cn].points -= points_needed;
    characters[cn].skill[skill_idx][0] += 1;
    characters[cn].set_do_update_flags();

    true
}

/// Computes the experience payout owed to `killer` for slaying `victim`.
///
/// Must be called *before* [`GameState::do_character_killed`] because the
/// payout depends on the victim's pre-death state. Used by melee/spell
/// kills and by damage-over-time effects that finish a target off.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `killer` - Character credited with the kill (`0` when there is none).
/// * `victim` - Character that is about to die.
///
/// # Returns
///
/// * `Some((exp, rank))` to hand to [`GameState::do_give_exp`], or `None`
///   when the kill pays nothing (self kills, players, companions, arena
///   duels, or a follower killing its owner's target).
pub(crate) fn kill_exp_payout(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &[core::types::Character],
    killer: usize,
    victim: usize,
) -> Option<(i32, i32)> {
    if killer == 0
        || killer == victim
        || !core::types::Character::is_sane_character(killer)
        || !core::types::Character::is_sane_character(victim)
    {
        return None;
    }

    // A follower gets nothing for finishing off its owner's target.
    if (characters[killer].flags & CharacterFlags::Player.bits()) == 0
        && characters[killer].data[63] == victim as i32
    {
        return None;
    }
    // Killing players or (non-thrall) companions never pays out.
    if (characters[victim].flags & CharacterFlags::Player.bits()) != 0 {
        return None;
    }
    if characters[victim].temp == core::constants::CT_COMPANION as u16
        && (characters[victim].flags & CharacterFlags::Thrall.bits()) == 0
    {
        return None;
    }

    // Combined map flags for arena checks (C includes both co/cn positions).
    let victim_idx = (i32::from(characters[victim].x)
        + i32::from(characters[victim].y) * core::constants::SERVER_MAPX)
        as usize;
    let killer_idx = (i32::from(characters[killer].x)
        + i32::from(characters[killer].y) * core::constants::SERVER_MAPX)
        as usize;
    let mf_flags = map[victim_idx].flags | map[killer_idx].flags;
    if (mf_flags & u64::from(core::constants::MF_ARENA)) != 0 {
        return None;
    }

    let mut exp = do_char_score(characters, victim);
    let rank = core::ranks::points2rank(characters[victim].points_tot as u32) as i32;

    // Buffed victims are worth more, unless they meditate.
    let has_medit = characters[victim].skill[skills::SK_MEDIT][0] != 0;
    if !has_medit {
        let spells = characters[victim].spell;
        for &spell_ref in &spells[..20] {
            let in_idx = spell_ref as usize;
            if in_idx == 0 {
                continue;
            }
            let item_temp = items[in_idx].temp;
            if item_temp == skills::SK_PROTECT as u16
                || item_temp == skills::SK_ENHANCE as u16
                || item_temp == skills::SK_BLESS as u16
            {
                exp += exp / 5;
            }
        }
    }

    Some((exp, rank))
}

/// Mitigation half of `do_hurt`: wears the victim's armor pieces, drains
/// any Magic Shield, then subtracts armor and scales the result by damage
/// type into thousandths of HP.
///
/// # Arguments
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `co` - Target character id
/// * `dam` - Raw damage value
/// * `type_hurt` - Damage type code (0 melee, 1/2 spell, 3 true damage)
///
/// # Returns
/// Post-armor damage in thousandths of HP (never negative).
fn mitigate_hurt(
    items: &mut [core::types::Item],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    co: usize,
    dam: i32,
    type_hurt: i32,
) -> i32 {
    let mut dam = dam;

    // If a real player got hit, damage armour pieces
    let co_is_player = (characters[co].flags & CharacterFlags::Player.bits()) != 0;
    if co_is_player {
        driver::item_damage_armor(items, characters, outbox, co, dam);
    }

    // Handle magical shields (SK_MSHIELD)
    let co_armor = characters[co].armor;
    let spells = characters[co].spell;
    let mut shield_updates: Vec<(usize, usize, i32, bool)> = Vec::new(); // (slot, item_idx, new_active, kill)

    for (n, &spell_ref) in spells[..20].iter().enumerate() {
        let in_idx = spell_ref as usize;
        if in_idx == 0 {
            continue;
        }

        let (item_temp, item_active) = if in_idx < items.len() {
            (items[in_idx].temp, items[in_idx].active)
        } else {
            (0u16, 0u32)
        };

        if item_temp == skills::SK_MSHIELD as u16 {
            let active = item_active as i32;
            let (shield_armor, _) = driver::skill::mshield_strength(item_active);
            // Each point of damage drains 5 legacy (18 TPS) ticks of shield.
            let tmp = core::constants::scale_legacy_ticks(
                (dam + i32::from(shield_armor) - i32::from(co_armor)) * 5,
            );

            if tmp > 0 {
                if tmp >= active {
                    shield_updates.push((n, in_idx, 0, true));
                } else {
                    shield_updates.push((n, in_idx, active - tmp, false));
                }
            }
        }
    }

    // Apply shield updates
    if !shield_updates.is_empty() {
        for (slot, in_idx, new_active, kill) in shield_updates {
            if kill {
                characters[co].spell[slot] = 0;
                if in_idx < items.len() {
                    items[in_idx].used = core::constants::USE_EMPTY;
                }
                do_update_char(characters, co);
            } else {
                if in_idx < items.len() {
                    items[in_idx].active = new_active as u32;
                    (items[in_idx].armor[1], items[in_idx].power) =
                        driver::skill::mshield_strength(new_active as u32);
                }
                do_update_char(characters, co);
            }
        }
    }

    // Re-read armor after shield updates, matching C behavior.
    let co_armor = characters[co].armor;

    // Compute damage scaling by type
    if type_hurt == 0 {
        dam -= i32::from(co_armor);
        if dam < 0 {
            dam = 0;
        } else {
            dam *= 250;
        }
    } else if type_hurt == 3 {
        dam *= 1000;
    } else {
        dam -= i32::from(co_armor);
        if dam < 0 {
            dam = 0;
        } else {
            dam *= 750;
        }
    }

    dam
}

#[cfg(test)]
mod tests {
    use core::{
        constants::USE_ACTIVE,
        skills::{self, SkillIndex},
        traits,
    };

    use super::PARRY_BIT;
    use crate::test_helpers::{add_test_player, with_test_gs};
    use crate::{driver, game_state::GameState};

    fn seed_weapon_skill_baseline(gs: &mut GameState, cn: usize) {
        for attrib_idx in 0..5 {
            gs.characters[cn].attrib[attrib_idx][SkillIndex::BaseValue as usize] = 30;
        }

        gs.characters[cn].skill[skills::SK_WEAPON][SkillIndex::BaseValue as usize] = 50;
        gs.characters[cn].skill[skills::SK_WEAPON][SkillIndex::MaxValue as usize] = 100;
    }

    fn weapon_skill_total(gs: &GameState, cn: usize) -> i32 {
        i32::from(gs.characters[cn].skill[skills::SK_WEAPON][SkillIndex::TotalValue as usize])
    }

    fn weapon_skill_attribute_contribution(gs: &GameState, cn: usize) -> i32 {
        let attrs = skills::get_skill_attribs(skills::SK_WEAPON);
        (i32::from(gs.characters[cn].attrib[attrs[0]][SkillIndex::TotalValue as usize])
            + i32::from(gs.characters[cn].attrib[attrs[1]][SkillIndex::TotalValue as usize])
            + i32::from(gs.characters[cn].attrib[attrs[2]][SkillIndex::TotalValue as usize]))
            / 5
    }

    fn add_revenant_conduit_marker(gs: &mut GameState, owner: usize, boost_percent: u32) {
        let item_idx = 10;
        gs.items[item_idx] = core::types::Item::default();
        gs.items[item_idx].used = USE_ACTIVE;
        gs.items[item_idx].active = 100;
        gs.items[item_idx].temp = skills::SK_REVENANT_CONDUIT2 as u16;
        gs.items[item_idx].power = boost_percent;
        gs.characters[owner].spell[0] = item_idx as u32;
    }

    #[test]
    fn off_hand_weapon_adds_weapon_value_and_modifiers() {
        use core::constants::{PL_SHIELD, PL_WEAPON, WN_LHAND, WN_RHAND};

        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            seed_weapon_skill_baseline(gs, cn);
            for (idx, slot, placement, value) in
                [(20, WN_RHAND, PL_WEAPON, 10), (21, WN_LHAND, PL_WEAPON, 6)]
            {
                gs.items[idx].used = USE_ACTIVE;
                gs.items[idx].placement = placement;
                gs.items[idx].weapon[0] = value;
                gs.characters[cn].worn[slot] = idx as u32;
            }
            gs.really_update_char(cn);
            assert_eq!(gs.characters[cn].weapon, 16, "off-hand weapon stacks");

            let skill_before = weapon_skill_total(gs, cn);
            gs.items[21].skill[skills::SK_WEAPON][0] = 4;
            gs.really_update_char(cn);
            assert_eq!(weapon_skill_total(gs, cn), skill_before + 4);

            // A shield keeps the legacy max-of-slots weapon behaviour.
            gs.items[21].placement = PL_SHIELD;
            gs.really_update_char(cn);
            assert_eq!(gs.characters[cn].weapon, 10);
        });
    }

    #[test]
    fn revenant_conduit_heals_owner_by_scaled_damage_percentage() {
        with_test_gs(|gs| {
            let (owner, _nr) = add_test_player(gs);
            let companion = owner + 1;
            gs.characters[companion] = core::types::Character::default();
            gs.characters[companion].used = USE_ACTIVE;
            gs.characters[companion].temp = core::constants::CT_COMPANION as u16;
            gs.characters[companion].data[63] = owner as i32;
            gs.characters[owner].hp[5] = 100;
            gs.characters[owner].a_hp = 10_000;

            add_revenant_conduit_marker(gs, owner, 30);
            super::apply_revenant_conduit_heal(&gs.items, &mut gs.characters, companion, 20_000);
            assert_eq!(gs.characters[owner].a_hp, 12_000);

            gs.items[10].power = 150;
            super::apply_revenant_conduit_heal(&gs.items, &mut gs.characters, companion, 20_000);
            assert_eq!(gs.characters[owner].a_hp, 22_000);
        });
    }

    #[test]
    fn revenant_conduit_heal_requires_active_marker_and_caps_at_max_hp() {
        with_test_gs(|gs| {
            let (owner, _nr) = add_test_player(gs);
            let companion = owner + 1;
            gs.characters[companion] = core::types::Character::default();
            gs.characters[companion].used = USE_ACTIVE;
            gs.characters[companion].temp = core::constants::CT_COMPANION as u16;
            gs.characters[companion].data[63] = owner as i32;
            gs.characters[owner].hp[5] = 100;
            gs.characters[owner].a_hp = 90_000;

            super::apply_revenant_conduit_heal(&gs.items, &mut gs.characters, companion, 20_000);
            assert_eq!(gs.characters[owner].a_hp, 90_000);

            add_revenant_conduit_marker(gs, owner, 150);
            super::apply_revenant_conduit_heal(&gs.items, &mut gs.characters, companion, 40_000);
            assert_eq!(gs.characters[owner].a_hp, 100_000);

            gs.items[10].active = 0;
            gs.characters[owner].a_hp = 50_000;
            super::apply_revenant_conduit_heal(&gs.items, &mut gs.characters, companion, 40_000);
            assert_eq!(gs.characters[owner].a_hp, 50_000);
        });
    }

    #[test]
    fn revenant_conduit_closes_immediately_when_endurance_runs_out() {
        with_test_gs(|gs| {
            let (owner, _nr) = add_test_player(gs);
            add_revenant_conduit_marker(gs, owner, 30);
            gs.items[10].duration = (core::constants::TICKS * 2) as u32;
            gs.items[10].active = (core::constants::TICKS + 1) as u32;
            gs.characters[owner].a_end = 1;

            gs.do_regenerate(owner);

            assert_eq!(gs.characters[owner].spell[0], 0);
            assert_eq!(gs.items[10].used, core::constants::USE_EMPTY);
        });
    }

    /// Runs one conduit drain tick for an owner with `companions` live ghost
    /// companions and returns the owner's endurance afterwards.
    fn endurance_after_conduit_tick(companions: usize) -> i32 {
        with_test_gs(move |gs| {
            let (owner, _nr) = add_test_player(gs);
            add_revenant_conduit_marker(gs, owner, 30);
            gs.items[10].duration = (core::constants::TICKS * 2) as u32;
            gs.items[10].active = (core::constants::TICKS + 1) as u32;
            gs.characters[owner].end[5] = 100;
            gs.characters[owner].a_end = 50_000;

            let slots = [
                core::constants::CHD_COMPANION,
                core::constants::CHD_COMPANION2,
            ];
            for (n, slot) in slots.into_iter().take(companions).enumerate() {
                let cc = owner + 1 + n;
                gs.characters[cc] = core::types::Character::default();
                gs.characters[cc].used = USE_ACTIVE;
                gs.characters[cc].temp = core::constants::CT_COMPANION as u16;
                gs.characters[cc].data[63] = owner as i32;
                gs.characters[owner].data[slot] = cc as i32;
            }

            gs.do_regenerate(owner);
            gs.characters[owner].a_end
        })
    }

    #[test]
    fn revenant_conduit_drain_scales_with_companion_count() {
        let none = endurance_after_conduit_tick(0);
        let one = endurance_after_conduit_tick(1);
        let two = endurance_after_conduit_tick(2);

        // With no companion the conduit still drains 1 endurance per second.
        assert_eq!(none, one);
        assert_eq!(one - two, 1000);
    }

    /// Owner with armor 20 and a Spectral Pact of `pact_pct`, plus `companions`
    /// armor-30 ghost companions and an NPC attacker. Returns
    /// `(attacker, owner, companion ids)`.
    fn spectral_pact_setup(
        gs: &mut GameState,
        pact_pct: u32,
        companions: usize,
    ) -> (usize, usize, Vec<usize>) {
        let (owner, _nr) = add_test_player(gs);
        gs.characters[owner].armor = 20;
        gs.characters[owner].a_hp = 1_000_000;

        let attacker = 10;
        gs.characters[attacker] = core::types::Character::default();
        gs.characters[attacker].used = USE_ACTIVE;

        let item_idx = 20;
        gs.items[item_idx] = core::types::Item::default();
        gs.items[item_idx].used = USE_ACTIVE;
        gs.items[item_idx].active = 100;
        gs.items[item_idx].temp = skills::SK_SPECTRAL_PACT2 as u16;
        gs.items[item_idx].power = pact_pct;
        gs.characters[owner].spell[0] = item_idx as u32;

        let slots = [
            core::constants::CHD_COMPANION,
            core::constants::CHD_COMPANION2,
        ];
        let ids: Vec<usize> = slots
            .into_iter()
            .take(companions)
            .enumerate()
            .map(|(n, slot)| {
                let cc = 11 + n;
                gs.characters[cc] = core::types::Character::default();
                gs.characters[cc].used = USE_ACTIVE;
                gs.characters[cc].temp = core::constants::CT_COMPANION as u16;
                gs.characters[cc].data[63] = owner as i32;
                gs.characters[cc].armor = 30;
                gs.characters[cc].a_hp = 1_000_000;
                gs.characters[owner].data[slot] = cc as i32;
                cc
            })
            .collect();
        (attacker, owner, ids)
    }

    #[test]
    fn spectral_pact_redirects_share_of_post_armor_damage() {
        with_test_gs(|gs| {
            let (attacker, owner, ids) = spectral_pact_setup(gs, 75, 1);

            // Melee 100 raw against armor 20: 80 * 250 = 20,000 post-armor.
            // 75% of that moves to the companion; its own armor 30 does not
            // apply to the share.
            gs.do_hurt(attacker, owner, 100, 0);

            assert_eq!(gs.characters[owner].a_hp, 1_000_000 - 5_000);
            assert_eq!(gs.characters[ids[0]].a_hp, 1_000_000 - 15_000);
        });
    }

    #[test]
    fn spectral_pact_splits_share_evenly_between_two_companions() {
        with_test_gs(|gs| {
            let (attacker, owner, ids) = spectral_pact_setup(gs, 75, 2);

            gs.do_hurt(attacker, owner, 100, 0);

            assert_eq!(gs.characters[owner].a_hp, 1_000_000 - 5_000);
            assert_eq!(gs.characters[ids[0]].a_hp, 1_000_000 - 7_500);
            assert_eq!(gs.characters[ids[1]].a_hp, 1_000_000 - 7_500);
        });
    }

    #[test]
    fn spectral_pact_redirects_nothing_from_a_fully_armored_hit() {
        with_test_gs(|gs| {
            let (attacker, owner, ids) = spectral_pact_setup(gs, 75, 1);

            // Raw 20 against armor 20 is fully absorbed before the split.
            gs.do_hurt(attacker, owner, 20, 0);

            assert_eq!(gs.characters[owner].a_hp, 1_000_000);
            assert_eq!(gs.characters[ids[0]].a_hp, 1_000_000);
        });
    }

    #[test]
    fn spectral_pact_without_companions_leaves_damage_on_owner() {
        with_test_gs(|gs| {
            let (attacker, owner, _ids) = spectral_pact_setup(gs, 75, 0);

            gs.do_hurt(attacker, owner, 100, 0);

            assert_eq!(gs.characters[owner].a_hp, 1_000_000 - 20_000);
        });
    }

    #[test]
    fn parried_hit_cuts_post_armor_damage_by_mitigation_percent() {
        with_test_gs(|gs| {
            let (attacker, owner, _ids) = spectral_pact_setup(gs, 0, 0);

            // Raw 100 against armor 20: 20,000 post-armor, 45% parried away.
            gs.do_hurt(attacker, owner, 100, PARRY_BIT);

            assert_eq!(gs.characters[owner].a_hp, 1_000_000 - 11_000);
        });
    }

    #[test]
    fn recompute_updates_harakim_talent_skill_slots() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            for attrib_idx in 0..5 {
                gs.characters[cn].attrib[attrib_idx][SkillIndex::BaseValue as usize] = 30;
            }
            gs.characters[cn].skill[skills::SK_LAVA_BLAST][SkillIndex::BaseValue as usize] = 1;
            gs.characters[cn].skill[skills::SK_LAVA_BLAST][SkillIndex::MaxValue as usize] = 100;

            gs.really_update_char(cn);

            assert!(
                gs.characters[cn].skill[skills::SK_LAVA_BLAST][SkillIndex::TotalValue as usize] > 1,
                "slot 56 should receive attribute contribution during recompute"
            );
        });
    }

    #[test]
    fn do_raise_skill_allows_harakim_talent_skill() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            // Revenant Conduit (slot 50) was previously blocked by a stale
            // `>= 50` bound; raising it now succeeds.
            let idx = skills::SK_REVENANT_CONDUIT;
            gs.characters[cn].skill[idx][SkillIndex::BaseValue as usize] = 1;
            gs.characters[cn].skill[idx][SkillIndex::MaxValue as usize] = 100;
            gs.characters[cn].skill[idx][SkillIndex::RaiseDifficulty as usize] = 5;
            gs.characters[cn].points = 1_000_000;

            assert!(super::do_raise_skill(&mut gs.characters, cn, idx as i32));
            assert_eq!(
                gs.characters[cn].skill[idx][SkillIndex::BaseValue as usize],
                2
            );
        });
    }

    #[test]
    fn do_raise_skill_rejects_out_of_range_skill() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].points = 1_000_000;
            assert!(!super::do_raise_skill(
                &mut gs.characters,
                cn,
                skills::MAX_SKILLS as i32
            ));
        });
    }

    #[test]
    fn bless_spell_does_not_add_direct_weapon_skill_bonuses() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            seed_weapon_skill_baseline(gs, cn);
            gs.item_templates[1].used = USE_ACTIVE;
            gs.really_update_char(cn);
            let baseline_total = weapon_skill_total(gs, cn);
            let baseline_attribute_contribution = weapon_skill_attribute_contribution(gs, cn);

            assert!(driver::spell_bless(gs, cn, cn, 50));

            let spell_idx = gs.characters[cn].spell[0] as usize;
            assert_ne!(spell_idx, 0);
            assert_eq!(gs.items[spell_idx].skill[skills::SK_WEAPON][1], 0);

            let blessed_total = weapon_skill_total(gs, cn);
            let blessed_attribute_contribution = weapon_skill_attribute_contribution(gs, cn);

            assert_eq!(
                blessed_total - baseline_total,
                blessed_attribute_contribution - baseline_attribute_contribution
            );
        });
    }

    #[test]
    fn suns_blessing_recast_does_not_feed_back_into_its_own_power() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.item_templates[1].used = USE_ACTIVE;
            gs.characters[cn].skill[skills::SK_SUNS_BLESSING][0] = 100;
            gs.really_update_char(cn);

            let mut powers = Vec::new();
            for _ in 0..3 {
                // Drop the cooldown marker so the recast is allowed.
                for n in 0..20 {
                    let i = gs.characters[cn].spell[n] as usize;
                    if i != 0 && gs.items[i].temp == skills::SK_SUNS_BLESSING as u16 {
                        gs.items[i].used = core::constants::USE_EMPTY;
                        gs.characters[cn].spell[n] = 0;
                    }
                }
                driver::skill_suns_blessing(
                    &gs.map,
                    &mut gs.items,
                    &gs.item_templates,
                    &mut gs.characters,
                    &mut gs.effects,
                    &mut gs.outbox,
                    cn,
                );
                gs.really_update_char(cn);
                let buff = (0..20)
                    .map(|n| gs.characters[cn].spell[n] as usize)
                    .find(|&i| i != 0 && gs.items[i].temp == skills::SK_SUNS_BLESSING2 as u16)
                    .expect("buff attached");
                powers.push(gs.items[buff].power);
            }
            assert_eq!(powers[0], powers[1]);
            assert_eq!(powers[1], powers[2]);
        });
    }

    #[test]
    fn rank_up_grants_talent_points_only_for_milestone_ranks() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].kindred = traits::KIN_MERCENARY as i32;
            gs.characters[cn].used = USE_ACTIVE;
            gs.characters[cn].data[45] = 0;
            gs.characters[cn].points_tot = core::ranks::RANK_THRESHOLDS[3] as i32;

            gs.do_check_new_level(cn);

            assert_eq!(gs.characters[cn].future1[0], 2);
            assert_eq!(gs.characters[cn].data[45], 3);
        });
    }

    #[test]
    fn rank_up_to_non_milestone_does_not_grant_talent_point() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].kindred = traits::KIN_MERCENARY as i32;
            gs.characters[cn].used = USE_ACTIVE;
            gs.characters[cn].data[45] = 1;
            gs.characters[cn].points_tot = core::ranks::RANK_THRESHOLDS[2] as i32;

            gs.do_check_new_level(cn);

            assert_eq!(gs.characters[cn].future1[0], 0);
            assert_eq!(gs.characters[cn].data[45], 2);
        });
    }

    #[test]
    fn rank_check_without_new_rank_does_not_grant_talent_points() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].kindred = traits::KIN_MERCENARY as i32;
            gs.characters[cn].used = USE_ACTIVE;
            gs.characters[cn].data[45] = 3;
            gs.characters[cn].points_tot = core::ranks::RANK_THRESHOLDS[3] as i32;

            gs.do_check_new_level(cn);

            assert_eq!(gs.characters[cn].future1[0], 0);
        });
    }

    #[test]
    fn rank_up_does_not_over_grant_when_entitlement_already_met() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].kindred = traits::KIN_MERCENARY as i32;
            gs.characters[cn].used = USE_ACTIVE;
            gs.characters[cn].data[45] = 0;
            gs.characters[cn].points_tot = core::ranks::RANK_THRESHOLDS[3] as i32;
            gs.characters[cn].future1[0] = 2;

            gs.do_check_new_level(cn);

            assert_eq!(gs.characters[cn].future1[0], 2);
            assert_eq!(gs.characters[cn].data[45], 3);
        });
    }

    #[test]
    fn rank_up_grants_only_missing_entitlement_points() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].kindred = traits::KIN_MERCENARY as i32;
            gs.characters[cn].used = USE_ACTIVE;
            gs.characters[cn].data[45] = 0;
            gs.characters[cn].points_tot = core::ranks::RANK_THRESHOLDS[3] as i32;
            gs.characters[cn].future1[0] = 1;

            gs.do_check_new_level(cn);

            assert_eq!(gs.characters[cn].future1[0], 2);
            assert_eq!(gs.characters[cn].data[45], 3);
        });
    }

    #[test]
    fn regen_percent_talent_doubles_mana_gain_when_medit_known() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].skill[skills::SK_MEDIT][SkillIndex::BaseValue as usize] = 1;
            gs.characters[cn].mana[SkillIndex::TotalValue as usize] = 50;
            gs.characters[cn].status = 0;

            gs.do_regenerate(cn);
            let baseline_mana = gs.characters[cn].a_mana;
            assert!(baseline_mana > 0, "expected some baseline mana regen");

            gs.characters[cn].a_mana = 0;
            gs.talent_runtime[cn].mana_regen_percent = 100;
            gs.do_regenerate(cn);

            assert_eq!(gs.characters[cn].a_mana, baseline_mana * 2);
        });
    }

    #[test]
    fn attack_speed_talent_changes_action_speed_only() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].kindred = traits::KIN_SEYAN_DU as i32;

            gs.really_update_char(cn);
            let baseline_speed = gs.characters[cn].speed;
            let baseline_action_speed = gs.characters[cn].future3[2];

            // Seyan'Du "Fleet Hands" (layer 2, mask 0b10): AttackSpeedPercent { percent: 10 }.
            gs.characters[cn].future1[2] |= 0b0000_0010;
            gs.really_update_char(cn);

            assert_eq!(
                gs.characters[cn].speed, baseline_speed,
                "attack speed talent must not change movement speed"
            );
            assert!(
                gs.characters[cn].future3[2] < baseline_action_speed,
                "attack speed row must decrease (faster) when the talent is learned"
            );
        });
    }

    #[test]
    fn movement_speed_talent_changes_movement_speed_only() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.characters[cn].kindred = traits::KIN_SEYAN_DU as i32;

            gs.really_update_char(cn);
            let baseline_speed = gs.characters[cn].speed;
            let baseline_action_speed = gs.characters[cn].future3[2];

            // Seyan'Du "Windstep" (layer 4, mask 0b1): MovementSpeedPercent { percent: 15 }.
            gs.characters[cn].future1[4] |= 0b0000_0001;
            gs.really_update_char(cn);

            assert!(
                gs.characters[cn].speed < baseline_speed,
                "movement speed row must decrease (faster) when the talent is learned"
            );
            assert_eq!(
                gs.characters[cn].future3[2], baseline_action_speed,
                "movement speed talent must not change attack speed"
            );
        });
    }

    fn attach_test_spell(gs: &mut GameState, cn: usize, slot: usize, temp: usize, power: u32) {
        gs.items[slot].used = USE_ACTIVE;
        gs.items[slot].flags |= core::constants::ItemFlags::IF_SPELL.bits();
        gs.items[slot].temp = temp as u16;
        gs.items[slot].power = power;
        gs.characters[cn].spell[0] = slot as u32;
    }

    #[test]
    fn gunpowder_flash_debuff_slows_action_speed_only() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.really_update_char(cn);
            let baseline_speed = gs.characters[cn].speed;
            let baseline_action_speed = gs.characters[cn].future3[2];

            attach_test_spell(gs, cn, 5, skills::SK_GUNPOWDER_FLASH, 80);
            gs.really_update_char(cn);

            assert_eq!(gs.characters[cn].speed, baseline_speed);
            assert!(gs.characters[cn].future3[2] > baseline_action_speed);
        });
    }

    #[test]
    fn gunpowder_flash_buff_quickens_action_and_movement() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            gs.really_update_char(cn);
            let baseline_speed = gs.characters[cn].speed;
            let baseline_action_speed = gs.characters[cn].future3[2];

            attach_test_spell(gs, cn, 5, skills::SK_GUNPOWDER_FLASH2, 80);
            gs.really_update_char(cn);

            assert!(gs.characters[cn].speed < baseline_speed);
            assert!(gs.characters[cn].future3[2] < baseline_action_speed);
        });
    }

    #[test]
    fn gunpowder_flash_buff_grows_with_power() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            attach_test_spell(gs, cn, 5, skills::SK_GUNPOWDER_FLASH2, 1);
            gs.really_update_char(cn);
            let low_speed = gs.characters[cn].speed;
            let low_action_speed = gs.characters[cn].future3[2];

            gs.items[5].power = 300;
            gs.really_update_char(cn);

            assert!(gs.characters[cn].speed < low_speed);
            assert!(gs.characters[cn].future3[2] < low_action_speed);
        });
    }
}
