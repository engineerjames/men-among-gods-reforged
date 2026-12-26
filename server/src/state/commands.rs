use crate::state::admin::{
    do_look_player_depot, do_look_player_equipment, do_look_player_inventory,
};
use crate::state::combat::{do_enemy, do_spellignore};
use crate::state::communication::{
    do_gtell, do_itell, do_noshout, do_nostaff, do_notell, do_shout, do_stell, do_tell,
    resolve_char_target,
};
use crate::state::economy::{
    do_balance, do_check_pent_count, do_deposit, do_gold, do_lag, do_view_exp_to_rank, do_withdraw,
};
use crate::state::inventory::{do_sort, do_trash_citem};
use crate::state::logging::{do_announce, do_area_log, do_caution, do_character_log};
use crate::state::player_actions::{
    do_afk, do_allow, do_fightback, do_follow, do_group, do_help, do_ignore, do_mark, do_seen,
    resolve_allow_target,
};
use crate::state::stats::do_update_char;
use core::constants::CharacterFlags;
use core::string_operations::c_string_to_str;
use core::talent_trees::{TalentStatBonuses, talent_stat_bonuses};
use core::types::FontColor;
use core::{skills, traits};

use crate::effect::EffectManager;
use crate::game_state::GameState;
use crate::god::God;
use crate::helpers;
use crate::state::communication::CharTargetKind;

fn atoi_i32(s: &str) -> i32 {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }

    let mut sign: i64 = 1;
    if i < bytes.len() {
        if bytes[i] == b'-' {
            sign = -1;
            i += 1;
        } else if bytes[i] == b'+' {
            i += 1;
        }
    }

    let mut acc: i64 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if !b.is_ascii_digit() {
            break;
        }
        acc = acc.saturating_mul(10).saturating_add(i64::from(b - b'0'));
        i += 1;
    }

    let v = acc.saturating_mul(sign);
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn atoi_u32(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }

    // no sign for u32; match common C patterns: leading '-' yields 0
    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
        if bytes[i] == b'-' {
            return 0;
        }
        i += 1;
    }

    let mut acc: u64 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if !b.is_ascii_digit() {
            break;
        }
        acc = acc.saturating_mul(10).saturating_add(u64::from(b - b'0'));
        i += 1;
    }

    acc.min(u64::from(u32::MAX)) as u32
}

fn atoi_usize(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }

    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
        if bytes[i] == b'-' {
            return 0;
        }
        i += 1;
    }

    let mut acc: u128 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if !b.is_ascii_digit() {
            break;
        }
        acc = acc.saturating_mul(10).saturating_add(u128::from(b - b'0'));
        i += 1;
    }

    acc.min(usize::MAX as u128) as usize
}

/// Window in which a destructive creator command must be repeated to take effect.
const CREATOR_CONFIRM_SECONDS: u32 = 5;

/// Records or consumes a pending confirmation for a destructive creator command.
///
/// # Arguments
///
/// * `pending` - Last unconfirmed command slot (caller, action, tick).
/// * `cn` - Character issuing the command.
/// * `action` - Command name.
/// * `now` - Current server tick.
///
/// # Returns
///
/// * `true` if the same caller repeated the same action within the window; otherwise the
///   request is recorded and `false` is returned.
fn take_creator_confirmation(
    pending: &mut Option<(usize, &'static str, u32)>,
    cn: usize,
    action: &'static str,
    now: u32,
) -> bool {
    let window = core::constants::TICKS as u32 * CREATOR_CONFIRM_SECONDS;
    if let Some((pcn, paction, ptick)) = *pending
        && pcn == cn
        && paction == action
        && now.wrapping_sub(ptick) <= window
    {
        *pending = None;
        return true;
    }
    *pending = Some((cn, action, now));
    false
}

const ALL_COMMANDS: &[&str] = &[
    "addban",
    "afk",
    "allow",
    "announce",
    "balance",
    "ban",
    "bans",
    "black",
    "bling",
    "bow",
    "build",
    "cap",
    "caution",
    "ccp",
    "create",
    "createspecial",
    "creator",
    "delban",
    "deposit",
    "depot",
    "emote",
    "enemy",
    "enter",
    "equip",
    "eras",
    "erase",
    "exit",
    "fightback",
    "follow",
    "force",
    "gargoyle",
    "ggold",
    "give",
    "god",
    "gold",
    "golden",
    "gopent",
    "goto",
    "greatergod",
    "greaterinv",
    "grolm",
    "grolminfo",
    "grolmstart",
    "group",
    "gtell",
    "help",
    "ignore",
    "iignore",
    "iinfo",
    "immortal",
    "imp",
    "info",
    "infra",
    "infrared",
    "init",
    "invisible",
    "ipshow",
    "itell",
    "kick",
    "lag",
    "leave",
    "listban",
    "listblack",
    "listgolden",
    "listimps",
    "look",
    "lookdepot",
    "lookequip",
    "lookinv",
    "lower",
    "luck",
    "mailpass",
    "mark",
    "me",
    "mirror",
    "name",
    "network",
    "nodesc",
    "noluck",
    "nolist",
    "noshout",
    "nostaff",
    "notell",
    "nowho",
    "npclist",
    "password",
    "pent",
    "perase",
    "poh",
    "pol",
    "potion",
    "prof",
    "purple",
    "quest",
    "raise",
    "rank",
    "recall",
    "resetallchars",
    "resetchar",
    "resetlights",
    "respawn",
    "safe",
    "save",
    "seen",
    "send",
    "shout",
    "shutup",
    "skill",
    "skua",
    "slap",
    "soulstone",
    "sort",
    "spellignore",
    "sprite",
    "staff",
    "stat",
    "steal",
    "stell",
    "summon",
    "talents",
    "tavern",
    "tell",
    "temple",
    "thrall",
    "time",
    "tinfo",
    "top",
    "trash",
    "unique",
    "unban",
    "usurp",
    "wave",
    "weather",
    "who",
    "withdraw",
    "write",
];

fn match_command(input: &str) -> Option<&'static str> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    let input_lower = input.to_ascii_lowercase();
    let input_len = input_lower.len();

    // Allow a small number of mismatches for typo-tolerance, scaled by input length.
    // Keep this conservative to avoid returning arbitrary commands.
    let max_mismatches = match input_len {
        0..=4 => 0,
        5..=7 => 1,
        _ => 2,
    };

    let mut best: Option<(&'static str, usize)> = None;

    for &cmd in ALL_COMMANDS {
        if cmd.len() < input_len {
            continue;
        }

        let mut mismatches = 0usize;
        for (a, b) in input_lower.bytes().zip(cmd.bytes()) {
            if a != b {
                mismatches += 1;
                if mismatches > max_mismatches {
                    break;
                }
            }
        }

        if mismatches > max_mismatches {
            continue;
        }

        match best {
            None => best = Some((cmd, mismatches)),
            Some((best_cmd, best_score)) => {
                // Prefer fewer mismatches; tie-break to shorter command (more specific for prefixes).
                if mismatches < best_score
                    || (mismatches == best_score && cmd.len() < best_cmd.len())
                {
                    best = Some((cmd, mismatches));
                }
            }
        }
    }

    best.map(|(cmd, _)| cmd)
}

/// Builds user-visible lines for non-zero talent bonuses.
///
/// # Arguments
///
/// * `bonuses` - Accumulated talent bonuses to format.
///
/// # Returns
///
/// * A list of display lines without trailing newlines.
fn format_talent_bonus_lines(bonuses: &TalentStatBonuses) -> Vec<String> {
    let mut lines = Vec::new();

    for (idx, bonus) in bonuses.attrib.iter().enumerate() {
        if *bonus == 0 {
            continue;
        }
        lines.push(format!("  {}: {:+}", skills::attribute_name(idx), bonus));
    }

    for (idx, bonus) in bonuses.skill.iter().enumerate() {
        if *bonus == 0 {
            continue;
        }
        let name = skills::get_skill_name(idx);
        if name.is_empty() {
            lines.push(format!("  Skill {}: {:+}", idx, bonus));
        } else {
            lines.push(format!("  {}: {:+}", name, bonus));
        }
    }

    if bonuses.dodge != 0 {
        lines.push(format!("  Dodge chance: {:+}%", bonuses.dodge));
    }

    if bonuses.armor_percent != 0 {
        lines.push(format!("  Armor: {:+}%", bonuses.armor_percent));
    }

    if bonuses.weapon_percent != 0 {
        lines.push(format!("  Weapon: {:+}%", bonuses.weapon_percent));
    }

    if bonuses.hp_flat != 0 {
        lines.push(format!("  HP: {:+}", bonuses.hp_flat));
    }

    if bonuses.mana_flat != 0 {
        lines.push(format!("  Mana: {:+}", bonuses.mana_flat));
    }

    if bonuses.end_flat != 0 {
        lines.push(format!("  Endurance: {:+}", bonuses.end_flat));
    }

    if bonuses.hp_regen_percent != 0 {
        lines.push(format!("  HP regen: {:+}%", bonuses.hp_regen_percent));
    }

    if bonuses.end_regen_percent != 0 {
        lines.push(format!(
            "  Endurance regen: {:+}%",
            bonuses.end_regen_percent
        ));
    }

    if bonuses.mana_regen_percent != 0 {
        lines.push(format!("  Mana regen: {:+}%", bonuses.mana_regen_percent));
    }

    if bonuses.spell_penetration_percent != 0 {
        lines.push(format!(
            "  Spell penetration: {:+}%",
            bonuses.spell_penetration_percent
        ));
    }

    if bonuses.crit_chance_percent != 0 {
        lines.push(format!(
            "  Critical strike chance: {:+}%",
            bonuses.crit_chance_percent
        ));
    }

    if bonuses.crit_damage_percent != 0 {
        lines.push(format!(
            "  Critical strike damage: {:+}%",
            bonuses.crit_damage_percent
        ));
    }

    if bonuses.movement_speed_percent != 0 {
        lines.push(format!(
            "  Movement speed: {:+}%",
            bonuses.movement_speed_percent
        ));
    }

    if bonuses.attack_speed_percent != 0 {
        lines.push(format!(
            "  Attack speed: {:+}%",
            bonuses.attack_speed_percent
        ));
    }

    lines
}

impl GameState {
    /// Port of `do_make_soulstone(int cn, int cexp)` from `svr_do.cpp`
    ///
    /// Create a soulstone item.
    pub(crate) fn do_make_soulstone(&mut self, cn: usize, cexp: i32) {
        if let Some(in_idx) = God::create_item(
            &mut self.items,
            &self.item_templates,
            &mut self.characters,
            1146,
        ) {
            let rank = core::ranks::points2rank(cexp as u32);

            let it = &mut self.items[in_idx];

            // set name
            it.name = [0; 40];
            for (i, &b) in b"Soulstone".iter().enumerate() {
                it.name[i] = b;
            }

            // set reference
            it.reference = [0; 40];
            for (i, &b) in b"soulstone".iter().enumerate() {
                it.reference[i] = b;
            }

            // set description
            let desc = format!("Level {} soulstone, holding {} exp.", rank, cexp);
            it.description = [0; 200];
            let desc_bytes = desc.as_bytes();
            let length_to_copy = std::cmp::min(desc_bytes.len(), it.description.len());
            it.description[..length_to_copy].copy_from_slice(&desc_bytes[..length_to_copy]);

            it.data[0] = rank;
            it.data[1] = cexp as u32;
            it.temp = 0;
            it.driver = 68;

            God::give_character_item(self, cn, in_idx);
        }
    }

    /// Creator command: immediately resets one character template and its instances.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character number of the caller (receives feedback).
    /// * `template_id` - Character template id to reset.
    pub(crate) fn do_reset_char_template(&mut self, cn: usize, template_id: usize) {
        if !(1..core::constants::MAXTCHARS).contains(&template_id) {
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                "Usage: /resetchar <template id>\n",
            );
            return;
        }

        let template = &self.character_templates[template_id];
        let resettable = template.used != core::constants::USE_EMPTY
            && (template.flags & CharacterFlags::Respawn.bits()) != 0;
        if !resettable {
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                &format!("Template {} is unused or not respawnable.\n", template_id),
            );
            return;
        }

        crate::populate::reset_char(self, template_id);
        do_character_log(
            &self.characters,
            &mut self.outbox,
            cn,
            FontColor::Green,
            &format!("Character template {} reset.\n", template_id),
        );
    }

    /// Creator command: immediately resets every respawnable character template.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character number of the caller (receives feedback).
    pub(crate) fn do_reset_all_char_templates(&mut self, cn: usize) {
        if !confirm_creator_command(
            &self.characters,
            &self.globals,
            &mut self.outbox,
            &mut self.pending_creator_confirm,
            cn,
            "resetallchars",
        ) {
            return;
        }
        let count = crate::populate::reset_all_char_templates(self);
        do_character_log(
            &self.characters,
            &mut self.outbox,
            cn,
            FontColor::Green,
            &format!("Reset {} character templates.\n", count),
        );
    }

    /// Creator command: recomputes all map lighting from scratch.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character number of the caller (receives feedback).
    pub(crate) fn do_reset_lights(&mut self, cn: usize) {
        if !confirm_creator_command(
            &self.characters,
            &self.globals,
            &mut self.outbox,
            &mut self.pending_creator_confirm,
            cn,
            "resetlights",
        ) {
            return;
        }
        crate::populate::init_lights(
            &mut self.map,
            &self.items,
            &self.characters,
            &self.globals,
            &mut self.see_map,
            &mut self.vis,
        );
        do_character_log(
            &self.characters,
            &mut self.outbox,
            cn,
            FontColor::Green,
            "Map lighting rebuilt.\n",
        );
    }

    /// Port of `do_command(int cn, char* ptr)` from `svr_do.cpp`
    ///
    /// Process a command from a character.
    pub(crate) fn do_command(&mut self, cn: usize, ptr: &str) {
        // Tokenize up to 10 args. Mimics the original C++ behaviour: quoted tokens
        // or alnum tokens, and `args[n]` points to the remainder starting at next token.
        let mut arg: [String; 10] = Default::default();
        let mut args: [Option<&str>; 10] = [None; 10];

        let mut pos = 0usize;
        let bytes = ptr.as_bytes();
        let len = bytes.len();

        for n in 0..10 {
            // skip initial whitespace
            while pos < len && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos >= len {
                break;
            }

            let mut token = String::new();
            if bytes[pos] == b'"' {
                // quoted
                pos += 1;
                while pos < len && bytes[pos] != b'"' && token.len() < 39 {
                    token.push(bytes[pos] as char);
                    pos += 1;
                }
                if pos < len && bytes[pos] == b'"' {
                    pos += 1;
                }
            } else {
                while pos < len && (bytes[pos] as char).is_ascii_alphanumeric() && token.len() < 39
                {
                    token.push(bytes[pos] as char);
                    pos += 1;
                }
            }

            // skip whitespace after token
            while pos < len && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }

            arg[n] = token;

            if pos < len {
                // Point to remainder starting at this position
                args[n] = Some(&ptr[pos..]);
            } else {
                args[n] = None;
            }

            if pos >= len {
                break;
            }
        }

        let cmd = arg[0].to_lowercase();

        // Read flags for this character
        let (f_gg, f_c, f_g, f_i, f_s, f_p, f_u, f_sh, f_pol) = {
            let flags = self.characters[cn].flags;
            (
                (flags & CharacterFlags::GreaterGod.bits()) != 0,
                (flags & CharacterFlags::Creator.bits()) != 0,
                (flags & CharacterFlags::God.bits()) != 0,
                (flags & CharacterFlags::Imp.bits()) != 0,
                (flags & CharacterFlags::Staff.bits()) != 0,
                (flags & CharacterFlags::Player.bits()) != 0,
                (flags & CharacterFlags::Usurp.bits()) != 0,
                (flags & CharacterFlags::ShutUp.bits()) != 0,
                (flags & (CharacterFlags::PohLeader.bits() | CharacterFlags::God.bits())) != 0,
            )
        };

        let f_m = !f_p;
        let f_gi = f_g || f_i;
        let f_giu = f_gi || f_u;
        let f_gius = f_giu || f_s;

        // helper closures
        let arg_get = |i: usize| arg.get(i).map(|s| s.as_str()).unwrap_or("");
        let args_get = |i: usize| args.get(i).and_then(|o| *o).unwrap_or("");
        // Match original C behavior: numeric parsing is atoi-like (stops at first non-digit).
        let parse_usize = |s: &str| atoi_usize(s);
        let parse_i32 = |s: &str| atoi_i32(s);
        let parse_u32 = |s: &str| atoi_u32(s);

        log::debug!("Command received from {}: cmd={} ptr={}", cn, cmd, ptr);

        let matched_cmd = match_command(&cmd);

        match matched_cmd {
            Some("afk") if f_p => {
                log::debug!("Processing afk command for {}", cn);
                do_afk(&mut self.characters, &mut self.outbox, cn, args_get(0));
                return;
            }
            Some("allow") if f_p => {
                log::debug!("Processing allow command for {}", cn);
                match resolve_allow_target(&self.characters, cn, arg_get(1)) {
                    Some(co) => do_allow(&mut self.characters, &mut self.outbox, cn, co),
                    None => do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        core::types::FontColor::Red,
                        &format!("Sorry, I cannot find {}.\n", arg_get(1)),
                    ),
                }
                return;
            }
            Some("announce") if f_gius => {
                log::debug!("Processing announce command for {}", cn);
                do_announce(&self.characters, &mut self.outbox, cn, cn, args_get(0));
                return;
            }
            Some("addban") if f_gi => {
                log::debug!("Processing addban command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    God::add_ban(self, cn, co);
                }
                return;
            }
            Some("ban") if f_gi => {
                log::debug!("Processing ban command for {}", cn);
                God::ban(self, cn, arg_get(1), arg_get(2), args_get(2));
                return;
            }
            Some("bans") if f_giu => {
                log::debug!("Processing bans command for {}", cn);
                God::list_ban(&self.characters, &self.ban_list, &mut self.outbox, cn);
                return;
            }
            Some("bow") if !f_sh => {
                log::debug!("Processing bow command for {}", cn);
                self.characters[cn].misc_action = core::constants::DR_BOW as u16;
                return;
            }
            Some("balance") if !f_m => {
                log::debug!("Processing balance command for {}", cn);
                do_balance(&self.map, &mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("black") if f_g => {
                log::debug!("Processing black command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Black.bits(),
                );
                return;
            }
            Some("cap") if f_g => {
                // TODO: `set_cap(int cn,int nr)` from original C++
                // Original call: set_cap(cn, atoi(arg[1]));
                // Not implemented elsewhere in Rust yet; preserve as TODO.
                log::warn!("TODO: set_cap not implemented - call set_cap({}, arg1)", cn);
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Red,
                    "cap command not implemented\n",
                );
                return;
            }
            Some("caution") if f_gius => {
                log::debug!("Processing caution command for {}", cn);
                do_caution(&self.characters, &mut self.outbox, cn, cn, args_get(0));
                return;
            }
            Some("ccp") if f_i => {
                log::debug!("Processing ccp command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::ComputerControlledPlayer.bits(),
                );
                return;
            }
            Some("create") if f_g => {
                log::debug!("Processing create command for {}", cn);
                God::create(self, cn, parse_i32(arg_get(1)));
                return;
            }
            Some("createspecial") if f_g => {
                log::debug!("Processing createspecial command for {}", cn);
                God::create_special(self, cn, arg_get(1), arg_get(2), arg_get(3));
                return;
            }
            Some("creator") if f_gg => {
                log::debug!("Processing creator command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Creator.bits(),
                );
                return;
            }
            Some("deposit") if !f_m => {
                log::debug!("Processing deposit command for {}", cn);
                do_deposit(
                    &self.map,
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    parse_i32(arg_get(1)),
                    parse_i32(arg_get(2)),
                );
                return;
            }
            Some("depot") if !f_m => {
                log::debug!("Processing depot command for {}", cn);
                self.do_depot(cn);
                return;
            }
            Some("delban") if f_giu => {
                log::debug!("Processing delban command for {}", cn);
                God::del_ban(
                    &self.characters,
                    &mut self.ban_list,
                    &mut self.outbox,
                    cn,
                    parse_usize(arg_get(1)),
                );
                return;
            }
            Some("emote") => {
                log::debug!("Processing emote command for {}", cn);
                do_emote(
                    &self.map,
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    args_get(0),
                );
                return;
            }
            Some("enemy") if f_giu => {
                log::debug!("Processing enemy command for {}", cn);
                do_enemy(
                    &self.map,
                    &mut self.characters,
                    &self.globals,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    arg_get(2),
                );
                return;
            }
            Some("enter") if f_gi => {
                log::debug!("Processing enter command for {}", cn);
                do_enter(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("equip") if f_p && self.playtest_mode => {
                log::debug!("Processing equip command for {}", cn);
                self.do_playtest_equip(cn);
                return;
            }
            Some("bling") if f_p && self.playtest_mode => {
                log::debug!("Processing bling command for {}", cn);
                do_playtest_bling(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("quest") if f_p && self.playtest_mode => {
                log::debug!("Processing quest command for {}", cn);
                self.do_playtest_quest(cn);
                return;
            }
            Some("potion") if f_p && self.playtest_mode => {
                log::debug!("Processing potion command for {}", cn);
                self.do_playtest_potion(cn);
                return;
            }
            Some("gopent") if f_p && self.playtest_mode => {
                log::debug!("Processing gopent command for {}", cn);
                God::goto(self, cn, cn, "410", "460");
                return;
            }
            Some("exit") if f_u => {
                log::debug!("Processing exit command for {}", cn);
                God::exit_usurp(self, cn);
                return;
            }
            Some("eras") if f_g => {
                return;
            }
            Some("erase") if f_g => {
                log::debug!("Processing erase command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    God::erase(self, cn, co, 0);
                }
                return;
            }
            Some("fightback") => {
                log::debug!("Processing fightback command for {}", cn);
                do_fightback(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("follow") if !f_m => {
                log::debug!("Processing follow command for {}", cn);
                do_follow(&mut self.characters, &mut self.outbox, cn, args_get(0));
                return;
            }
            Some("force") if f_giu => {
                log::debug!("Processing force command for {}", cn);
                God::force(self, cn, arg_get(1), args_get(1));
                return;
            }
            Some("gtell") if !f_m => {
                log::debug!("Processing gtell command for {}", cn);
                do_gtell(
                    &mut self.characters,
                    &mut self.outbox,
                    &self.god_password,
                    cn,
                    args_get(0),
                );
                return;
            }
            Some("gold") => {
                log::debug!("Processing gold command for {}", cn);
                do_gold(
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    parse_i32(arg_get(1)),
                );
                return;
            }
            Some("golden") if f_g => {
                log::debug!("Processing golden command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Golden.bits(),
                );
                return;
            }
            Some("group") if !f_m => {
                log::debug!("Processing group command for {}", cn);
                do_group(&mut self.characters, &mut self.outbox, cn, args_get(0));
                return;
            }
            Some("gargoyle") if f_gi => {
                log::debug!("Processing gargoyle command for {}", cn);
                God::gargoyle(self, cn);
                return;
            }
            Some("ggold") if f_g => {
                log::debug!("Processing ggold command for {}", cn);
                God::gold_char(
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    parse_u32(arg_get(2)),
                    parse_u32(arg_get(3)),
                );
                return;
            }
            Some("give") if f_giu => {
                log::debug!("Processing give command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    self.do_god_give(cn, co);
                }
                return;
            }
            Some("goto") if f_giu => {
                log::debug!("Processing goto command for {}", cn);
                God::goto(self, cn, cn, arg_get(1), arg_get(2));
                return;
            }
            Some("god") if f_g => {
                log::debug!("Processing god command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::God.bits(),
                );
                return;
            }
            Some("greatergod") if f_gg => {
                log::debug!("Processing greatergod command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::GreaterGod.bits(),
                );
                return;
            }
            Some("greaterinv") if f_gg => {
                log::debug!("Processing greaterinv command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::GreaterInv.bits(),
                );
                return;
            }
            Some("grolm") if f_gi => {
                log::debug!("Processing grolm command for {}", cn);
                God::grolm(self, cn);
                return;
            }
            Some("grolminfo") if f_gi => {
                log::debug!("Processing grolminfo command for {}", cn);
                God::grolm_info(&self.characters, &self.globals, &mut self.outbox, cn);
                return;
            }
            Some("grolmstart") if f_g => {
                log::debug!("Processing grolmstart command for {}", cn);
                God::grolm_start(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("help") => {
                log::debug!("Processing help command for {}", cn);
                do_help(&self.characters, &mut self.outbox, cn, arg_get(1));
                return;
            }
            Some("ignore") if !f_m => {
                log::debug!("Processing ignore command for {}", cn);
                do_ignore(&mut self.characters, &mut self.outbox, cn, arg_get(1), 0);
                return;
            }
            Some("iignore") if !f_m => {
                log::debug!("Processing iignore command for {}", cn);
                do_ignore(&mut self.characters, &mut self.outbox, cn, arg_get(1), 1);
                return;
            }
            Some("iinfo") if f_g => {
                log::debug!("Processing iinfo command for {}", cn);
                God::iinfo(
                    &self.items,
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    parse_usize(arg_get(1)),
                );
                return;
            }
            Some("immortal") if f_u || f_g => {
                log::debug!("Processing immortal command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Immortal.bits(),
                );
                return;
            }
            Some("imp") if f_g => {
                log::debug!("Processing imp command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Imp.bits(),
                );
                return;
            }
            Some("info") if f_gius => {
                log::debug!("Processing info command for {}", cn);
                let target = if arg_get(1).is_empty() {
                    Some(cn)
                } else {
                    resolve_char_target(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        arg_get(1),
                        CharTargetKind::Any,
                    )
                };
                if let Some(target) = target {
                    God::info(self, cn, target);
                }
                return;
            }
            Some("infra") | Some("infrared") if f_giu => {
                log::debug!("Processing infrared command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Infrared.bits(),
                );
                return;
            }
            Some("invisible") if f_giu => {
                log::debug!("Processing invisible command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Invisible.bits(),
                );
                return;
            }
            Some("ipshow") if f_giu => {
                log::debug!("Processing ipshow command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    do_list_net(&self.characters, &mut self.outbox, cn, co);
                }
                return;
            }
            Some("itell") if f_giu => {
                log::debug!("Processing itell command for {}", cn);
                do_itell(
                    &self.characters,
                    &mut self.outbox,
                    &self.god_password,
                    cn,
                    args_get(0),
                );
                return;
            }
            Some("kick") if f_giu => {
                log::debug!("Processing kick command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    God::kick(self, cn, co);
                }
                return;
            }
            Some("lag") if !f_m => {
                log::debug!("Processing lag command for {}", cn);
                do_lag(
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    parse_i32(arg_get(1)),
                );
                return;
            }
            Some("leave") if f_gi => {
                log::debug!("Processing leave command for {}", cn);
                do_leave(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("look") if f_gius => {
                log::debug!("Processing look command for {}", cn);
                // do_look_char expects numbers in original; use parse
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    self.do_look_char(cn, co, 1, 0, 0);
                }
                return;
            }
            Some("lookdepot") if f_gg => {
                log::debug!("Processing lookdepot command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    do_look_player_depot(&self.items, &self.characters, &mut self.outbox, cn, co);
                }
                return;
            }
            Some("lookinv") if f_gg => {
                log::debug!("Processing lookinv command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    do_look_player_inventory(
                        &self.items,
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        co,
                    );
                }
                return;
            }
            Some("lookequip") if f_gg => {
                log::debug!("Processing lookequip command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    do_look_player_equipment(
                        &self.items,
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        co,
                    );
                }
                return;
            }
            Some("lower") if f_g => {
                log::debug!("Processing lower command for {}", cn);
                God::lower_char(
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    arg_get(2),
                );
                return;
            }
            Some("luck") if f_giu => {
                log::debug!("Processing luck command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    God::luck(self, cn, co, parse_i32(arg_get(2)));
                }
                return;
            }
            Some("listban") if f_giu => {
                log::debug!("Processing listban command for {}", cn);
                God::list_ban(&self.characters, &self.ban_list, &mut self.outbox, cn);
                return;
            }
            Some("listimps") if f_giu => {
                log::debug!("Processing listimps command for {}", cn);
                God::implist(&self.characters, &mut self.outbox, cn);
                return;
            }
            Some("listgolden") if f_giu => {
                log::debug!("Processing listgolden command for {}", cn);
                do_list_all_flags(
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    CharacterFlags::Golden.bits(),
                );
                return;
            }
            Some("listblack") if f_giu => {
                log::debug!("Processing listblack command for {}", cn);
                do_list_all_flags(
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    CharacterFlags::Black.bits(),
                );
                return;
            }
            Some("mark") if f_giu => {
                log::debug!("Processing mark command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    do_mark(&mut self.characters, &mut self.outbox, cn, co, args_get(1));
                }
                return;
            }
            Some("me") => {
                log::debug!("Processing me command for {}", cn);
                do_emote(
                    &self.map,
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    args_get(0),
                );
                return;
            }
            Some("mirror") if f_giu => {
                log::debug!("Processing mirror command for {}", cn);
                God::mirror(self, cn, arg_get(1), arg_get(2));
                return;
            }
            Some("noshout") if !f_m => {
                log::debug!("Processing noshout command for {}", cn);
                do_noshout(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("nostaff") if f_giu => {
                log::debug!("Processing nostaff command for {}", cn);
                do_nostaff(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("notell") if !f_m => {
                log::debug!("Processing notell command for {}", cn);
                do_notell(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("name") if f_giu => {
                log::debug!("Processing name command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    God::set_name(&mut self.characters, &mut self.outbox, cn, co, args_get(1));
                }
                return;
            }
            Some("nodesc") if f_giu => {
                log::debug!("Processing nodesc command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    God::reset_description(&mut self.characters, &mut self.outbox, cn, co);
                }
                return;
            }
            Some("nolist") if f_gi => {
                log::debug!("Processing nolist command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::NoList.bits(),
                );
                return;
            }
            Some("noluck") if f_giu => {
                log::debug!("Processing noluck command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    God::luck(self, cn, co, -parse_i32(arg_get(2)));
                }
                return;
            }
            Some("nowho") if f_gi => {
                log::debug!("Processing nowho command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::NoWho.bits(),
                );
                return;
            }
            Some("npclist") if f_giu => {
                log::debug!("Processing npclist command for {}", cn);
                do_npclist(
                    &mut self.characters,
                    &self.character_templates,
                    &mut self.outbox,
                    cn,
                    args_get(0),
                );
                return;
            }
            Some("password") => {
                if f_g {
                    log::debug!("Processing others-password command for {}", cn);
                    // change another's password
                    if let Some(co) = resolve_char_target(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        arg_get(1),
                        CharTargetKind::Player,
                    ) {
                        God::change_pass(
                            &mut self.characters,
                            &mut self.outbox,
                            cn,
                            co,
                            arg_get(2),
                        );
                    }
                    return;
                }
                log::debug!("Processing own-password command for {}", cn);
                // change own password
                God::change_pass(&mut self.characters, &mut self.outbox, cn, cn, arg_get(1));
                return;
            }
            Some("pent") => {
                log::debug!("Processing pent command for {}", cn);
                do_check_pent_count(
                    &self.items,
                    &self.characters,
                    &mut self.outbox,
                    &self.penta_needed,
                    cn,
                );
                return;
            }
            Some("poh") if f_pol => {
                log::debug!("Processing poh command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Poh.bits(),
                );
                return;
            }
            Some("pol") if f_pol => {
                log::debug!("Processing pol command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::PohLeader.bits(),
                );
                return;
            }
            Some("prof") if f_g => {
                log::debug!("Processing prof command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Profile.bits(),
                );
                return;
            }
            Some("purple") => {
                if !f_g && !f_m {
                    log::debug!("Processing become_purple command for {}", cn);
                    do_become_purple(
                        &mut self.characters,
                        &mut self.effects,
                        &self.globals,
                        &mut self.outbox,
                        cn,
                    );
                    return;
                }

                if f_g {
                    log::debug!("Processing set_purple command for {}", cn);
                    if let Some(co) = resolve_char_target(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        arg_get(1),
                        CharTargetKind::Player,
                    ) {
                        God::set_purple(&mut self.characters, &mut self.outbox, cn, co);
                    }
                    return;
                }
            }
            Some("perase") if f_g => {
                log::debug!("Processing perase command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    God::erase(self, cn, co, 1);
                }
                return;
            }
            Some("rank") => {
                log::debug!("Processing rank command for {}", cn);
                do_view_exp_to_rank(&self.characters, &mut self.outbox, cn);
                return;
            }
            Some("raise") if f_giu => {
                log::debug!("Processing raise command for {}", cn);
                God::raise_char(self, cn, arg_get(1), arg_get(2));
                return;
            }
            Some("raise") if f_p && self.playtest_mode => {
                log::debug!("Processing playtest raise command for {}", cn);
                let amount_arg = arg_get(1);
                if amount_arg.is_empty() {
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Red,
                        "Usage: /raise <exp_amount>\n",
                    );
                    return;
                }
                if !arg_get(2).is_empty() {
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cn,
                        FontColor::Red,
                        "In playtest mode /raise only accepts a single amount for your own character.\n",
                    );
                    return;
                }
                God::raise_char(self, cn, amount_arg, "");
                return;
            }
            Some("recall") if f_giu => {
                log::debug!("Processing recall command for {}", cn);
                God::goto(self, cn, cn, "512", "512");
                return;
            }
            Some("resetchar") if f_c => {
                log::debug!("Processing resetchar command for {}", cn);
                self.do_reset_char_template(cn, parse_usize(arg_get(1)));
                return;
            }
            Some("resetlights") if f_c => {
                log::debug!("Processing resetlights command for {}", cn);
                self.do_reset_lights(cn);
                return;
            }
            Some("resetallchars") if f_c => {
                log::debug!("Processing resetallchars command for {}", cn);
                self.do_reset_all_char_templates(cn);
                return;
            }
            Some("respawn") if f_giu => {
                log::debug!("Processing respawn command for {}", cn);
                do_respawn(
                    &self.characters,
                    &mut self.globals,
                    &mut self.outbox,
                    cn,
                    parse_usize(arg_get(1)),
                );
                return;
            }
            Some("network") if f_gius => {
                log::debug!("Processing network command for {}", cn);
                let target = args_get(0).trim();
                if f_gi && target.is_empty() {
                    God::show_network_info_all(
                        &self.characters,
                        &self.players,
                        &mut self.outbox,
                        cn,
                    );
                } else {
                    God::show_network_info(
                        &self.characters,
                        &self.players,
                        &mut self.outbox,
                        cn,
                        target,
                    );
                }
                return;
            }
            Some("shout") => {
                log::debug!("Processing shout command for {}", cn);
                do_shout(
                    &mut self.characters,
                    &mut self.outbox,
                    &self.god_password,
                    cn,
                    args_get(0),
                );
                return;
            }
            Some("safe") if f_g => {
                log::debug!("Processing safe command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Safe.bits(),
                );
                return;
            }
            Some("save") if f_g => {
                log::debug!("Processing save command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    God::save(self, cn, co);
                }
                return;
            }
            Some("seen") => {
                log::debug!("Processing seen command for {}", cn);
                do_seen(&self.characters, &mut self.outbox, cn, arg_get(1));
                return;
            }
            Some("send") if f_g => {
                log::debug!("Processing send command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    God::goto(self, cn, co, arg_get(2), arg_get(3));
                }
                return;
            }
            Some("shutup") if f_gius => {
                log::debug!("Processing shutup command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Player,
                ) {
                    God::shutup(&mut self.characters, &mut self.outbox, cn, co);
                }
                return;
            }
            Some("skill") if f_g => {
                log::debug!("Processing skill command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    God::skill(
                        self,
                        cn,
                        co,
                        skills::skill_lookup(arg_get(2)),
                        parse_i32(arg_get(3)),
                    );
                }
                return;
            }
            Some("skua") => {
                log::debug!("Processing skua command for {}", cn);
                do_become_skua(
                    &mut self.characters,
                    &mut self.effects,
                    &self.globals,
                    &mut self.outbox,
                    cn,
                );
                return;
            }
            Some("slap") if f_giu => {
                log::debug!("Processing slap command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    God::slap(&mut self.characters, &mut self.outbox, cn, co);
                }
                return;
            }
            Some("sort") => {
                log::debug!("Processing sort command for {}", cn);
                do_sort(
                    &mut self.items,
                    &self.item_templates,
                    &mut self.characters,
                    cn,
                    arg_get(1),
                );
                return;
            }
            Some("trash") => {
                log::debug!("Processing trash command for {}", cn);
                do_trash_citem(&mut self.items, &mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("soulstone") if f_g => {
                log::debug!("Processing soulstone command for {}", cn);
                self.do_make_soulstone(cn, parse_i32(arg_get(1)));
                return;
            }
            Some("spellignore") if !f_m => {
                log::debug!("Processing spellignore command for {}", cn);
                do_spellignore(&mut self.characters, &mut self.outbox, cn);
                return;
            }
            Some("sprite") if f_giu => {
                log::debug!("Processing sprite command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    God::spritechange(
                        &mut self.characters,
                        &mut self.outbox,
                        cn,
                        co,
                        parse_i32(arg_get(2)),
                    );
                }
                return;
            }
            Some("stell") if f_giu => {
                log::debug!("Processing stell command for {}", cn);
                do_stell(
                    &self.characters,
                    &mut self.outbox,
                    &self.god_password,
                    cn,
                    args_get(0),
                );
                return;
            }
            Some("stat") if f_g => {
                log::debug!("Processing stat command for {}", cn);
                do_stat(&self.characters, &self.globals, &mut self.outbox, cn);
                return;
            }
            Some("staff") if f_g => {
                log::debug!("Processing staff command for {}", cn);
                God::set_flag(
                    &mut self.characters,
                    &mut self.effects,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharacterFlags::Staff.bits(),
                );
                return;
            }
            Some("steal") if f_gg => {
                log::debug!("Processing steal command for {}", cn);
                self.do_steal_player(cn, arg_get(1), arg_get(2));
                return;
            }
            Some("summon") if f_g => {
                log::debug!("Processing summon command for {}", cn);
                God::summon(self, cn, arg_get(1), arg_get(2), arg_get(3));
                return;
            }
            Some("talents") => {
                log::debug!("Processing talents command for {}", cn);
                do_talents(&self.characters, &mut self.outbox, cn);
                return;
            }
            Some("tell") => {
                log::debug!("Processing tell command for {}", cn);
                do_tell(
                    &self.characters,
                    &mut self.outbox,
                    &self.god_password,
                    cn,
                    arg_get(1),
                    args_get(1),
                );
                return;
            }
            Some("tavern") if f_g && !f_m => {
                log::debug!("Processing tavern command for {}", cn);
                God::tavern(self, cn);
                return;
            }
            Some("temple") if f_giu => {
                log::debug!("Processing temple command for {}", cn);
                God::goto(self, cn, cn, "800", "800");
                return;
            }
            Some("thrall") if f_giu => {
                log::debug!("Processing thrall command for {}", cn);
                God::thrall(self, cn, arg_get(1), arg_get(2));
                return;
            }
            Some("time") => {
                log::debug!("Processing time command for {}", cn);
                helpers::show_time(&self.characters, &self.globals, &mut self.outbox, cn);
                return;
            }
            Some("tinfo") if f_g => {
                log::debug!("Processing tinfo command for {}", cn);
                God::tinfo(
                    &self.item_templates,
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    parse_usize(arg_get(1)),
                );
                return;
            }
            Some("unban") if f_giu => {
                log::debug!("Processing unban command for {}", cn);
                God::unban(self, cn, arg_get(1), arg_get(2));
                return;
            }
            Some("top") if f_g => {
                log::debug!("Processing top command for {}", cn);
                God::top(&self.characters, &mut self.outbox, cn);
                return;
            }
            Some("unique") if f_g => {
                log::debug!("Processing unique command for {}", cn);
                God::unique(&self.items, &self.characters, &mut self.outbox, cn);
                return;
            }
            Some("usurp") if f_giu => {
                log::debug!("Processing usurp command for {}", cn);
                if let Some(co) = resolve_char_target(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    arg_get(1),
                    CharTargetKind::Any,
                ) {
                    God::usurp(self, cn, co);
                }
                return;
            }
            Some("who") => {
                log::debug!("Processing who command for {}", cn);
                if f_gius {
                    God::who(&self.characters, &mut self.outbox, cn);
                } else {
                    God::user_who(&self.characters, &mut self.outbox, cn);
                }
                return;
            }
            Some("wave") if !f_sh => {
                log::debug!("Processing wave command for {}", cn);
                self.characters[cn].misc_action = core::constants::DR_WAVE as u16;
                return;
            }
            Some("weather") if f_giu => {
                log::debug!("Processing weather command for {}", cn);
                God::weather_cmd(self, cn, arg_get(1), arg_get(2), arg_get(3), arg_get(4));
                return;
            }
            Some("withdraw") if !f_m => {
                log::debug!("Processing withdraw command for {}", cn);
                do_withdraw(
                    &self.map,
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    parse_i32(arg_get(1)),
                    parse_i32(arg_get(2)),
                );
                return;
            }
            Some("write") if f_giu => {
                log::debug!("Processing write command for {}", cn);
                do_create_note(
                    &mut self.items,
                    &self.item_templates,
                    &mut self.characters,
                    &mut self.outbox,
                    cn,
                    args_get(0),
                );
                return;
            }

            _ => {}
        }

        // Unknown command
        do_character_log(
            &self.characters,
            &mut self.outbox,
            cn,
            FontColor::Red,
            &format!("Unknown command #{}\n", cmd),
        );
    }

    /// Give the player a set of quest items when `/quest` is typed in playtest mode.
    ///
    /// Only reachable when `playtest_mode` is `true`.  Iterates
    /// [`PLAYTEST_QUEST_TEMPLATES`], creates a live item from each template, and
    /// places it in the player's inventory.  If the global item pool is
    /// exhausted, or if the player has no free inventory slots, an error
    /// message is displayed and the remaining items are skipped.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index of the player receiving the items.
    fn do_playtest_quest(&mut self, cn: usize) {
        /// Quest item template IDs handed to the player when `/quest` is typed in playtest mode.
        /// Duplicated items are intentional as some classes
        /// require multiple of the same item to complete their quests.
        const PLAYTEST_QUEST_TEMPLATES: &[usize] = &[
            105, // Jamil's amulet
            107, // Ruby amulet
            113, // Belt from haunted mansion
            115, // Ruby from skeleton house
            118, // Joe's armor
            127, // Greater healing potion
            127, // Greater healing potion
            129, // Barbarian's sword
            131, // GMana potion
            136, // Sword of stealth
            148, // Potion of life
            148, // Potion of life
            191, // Resistance amulet
            255, // Ratling fighter's eye
            348, // Silver ring with small ruby
        ];

        log::info!(
            "do_playtest_quest: character {} used /quest command",
            c_string_to_str(&self.characters[cn].name)
        );

        for &template_id in PLAYTEST_QUEST_TEMPLATES {
            let Some(item_id) = God::create_item(
                &mut self.items,
                &self.item_templates,
                &mut self.characters,
                template_id,
            ) else {
                log::warn!(
                    "do_playtest_quest: could not create item from template {} for character {}",
                    template_id,
                    cn
                );
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Red,
                    "Could not create item (server item pool full).\n",
                );
                continue;
            };

            if !God::give_character_item(self, cn, item_id) {
                // Destroy the orphaned item so it doesn't leak.
                self.items[item_id].used = core::constants::USE_EMPTY;
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Red,
                    "Not enough inventory space.\n",
                );
            }
        }

        do_character_log(
            &self.characters,
            &mut self.outbox,
            cn,
            FontColor::Green,
            "You have been given a full set of quest items.\n",
        );
    }

    /// Give the player the hard-coded playtest loadout when `/equip` is typed.
    ///
    /// Only reachable when `playtest_mode` is `true`.  Iterates
    /// [`PLAYTEST_EQUIP_TEMPLATES`], creates a live item from each template, and
    /// places it in the player's inventory.  If the global item pool is
    /// exhausted, or if the player has no free inventory slots, an error
    /// message is displayed and the remaining items are skipped.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character index of the player receiving the items.
    fn do_playtest_equip(&mut self, cn: usize) {
        /// Template IDs handed to the player when `/equip` is typed in playtest mode.
        const PLAYTEST_EQUIP_TEMPLATES: &[usize] = &[
            125, // Titanium two-handed
            492, // Golden ring with huge sapphires
            492, // Golden ring with huge sapphires
            523, // Titanium dagger
            524, // Titanium sword
            768, // Ankh amulet
            781, // Golden belt with silver buckle
            782, // Golden belt with red buckle
        ];

        log::info!(
            "do_playtest_equip: character {} used /equip command",
            c_string_to_str(&self.characters[cn].name)
        );

        for &template_id in PLAYTEST_EQUIP_TEMPLATES {
            let Some(item_id) = God::create_item(
                &mut self.items,
                &self.item_templates,
                &mut self.characters,
                template_id,
            ) else {
                log::warn!(
                    "do_playtest_equip: could not create item from template {} for character {}",
                    template_id,
                    cn
                );
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Red,
                    "Could not create item (server item pool full).\n",
                );
                continue;
            };

            if !God::give_character_item(self, cn, item_id) {
                // Destroy the orphaned item so it doesn't leak.
                self.items[item_id].used = core::constants::USE_EMPTY;
                do_character_log(
                    &self.characters,
                    &mut self.outbox,
                    cn,
                    FontColor::Red,
                    "Not enough inventory space.\n",
                );
            }
        }

        do_character_log(
            &self.characters,
            &mut self.outbox,
            cn,
            FontColor::Green,
            "You have been given a full set of playtest equipment.\n",
        );
    }

    fn do_playtest_potion(&mut self, cn: usize) {
        log::info!(
            "do_playtest_potion: character {} used /potion command",
            c_string_to_str(&self.characters[cn].name)
        );

        let potion_template_id = 148; // Potion of life
        let Some(item_id) = God::create_item(
            &mut self.items,
            &self.item_templates,
            &mut self.characters,
            potion_template_id,
        ) else {
            log::warn!(
                "do_playtest_potion: could not create item from template {} for character {}",
                potion_template_id,
                cn
            );
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                "Could not create item (server item pool full).\n",
            );
            return;
        };

        if !God::give_character_item(self, cn, item_id) {
            // Destroy the orphaned item so it doesn't leak.
            self.items[item_id].used = core::constants::USE_EMPTY;
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Red,
                "Not enough inventory space.\n",
            );
        } else {
            do_character_log(
                &self.characters,
                &mut self.outbox,
                cn,
                FontColor::Green,
                "You have been given a potion of life.\n",
            );
        }
    }
}
/// Creates a note item with custom text for the character.
///
/// # Arguments
///
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character number (index)
/// * `text` - The note text to create
pub(crate) fn do_create_note(
    items: &mut [core::types::Item],
    item_templates: &[core::types::Item],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    text: &str,
) {
    if text.is_empty() {
        return;
    }
    if text.len() >= 199 {
        return;
    }

    log::info!("created note: {}.", text);

    for m in 0..40 {
        let slot = characters[cn].item[m];
        if slot == 0
            && let Some(in_idx) = God::create_item(items, item_templates, characters, 132)
        {
            items[in_idx].temp = 0;
            items[in_idx].description = [0; 200];
            let bytes = text.as_bytes();
            let length_to_copy = std::cmp::min(bytes.len(), items[in_idx].description.len());
            items[in_idx].description[..length_to_copy].copy_from_slice(&bytes[..length_to_copy]);

            items[in_idx].flags |= core::constants::ItemFlags::IF_NOEXPIRE.bits();
            items[in_idx].carried = cn as u16;

            characters[cn].item[m] = in_idx as u32;
            characters[cn].set_do_update_flags();

            do_update_char(characters, cn);
            return;
        }
    }

    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Red,
        "You failed to create a note. Inventory is full!\n",
    );
}

/// Performs an emote action for the character, broadcasting to the area.
///
/// # Arguments
///
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character number (index)
/// * `text` - The emote text
pub(crate) fn do_emote(
    map: &[core::types::Map],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    text: &str,
) {
    if text.is_empty() {
        return;
    }
    if text.contains('%') {
        return;
    }

    let shutup = (characters[cn].flags & CharacterFlags::ShutUp.bits()) != 0;
    let invis = (characters[cn].flags & CharacterFlags::Invisible.bits()) != 0;

    if shutup {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Red,
            "You feel guilty.\n",
        );
        log::info!("emote: feels guilty ({})", text);
    } else if invis {
        do_area_log(
            map,
            characters,
            outbox,
            0,
            0,
            i32::from(characters[cn].x),
            i32::from(characters[cn].y),
            core::types::FontColor::Green,
            &format!("Somebody {}.\n", text),
        );
        log::info!("emote(inv): {}", text);
    } else {
        let name = characters[cn].get_name().to_owned();
        do_area_log(
            map,
            characters,
            outbox,
            0,
            0,
            i32::from(characters[cn].x),
            i32::from(characters[cn].y),
            core::types::FontColor::Green,
            &format!("{} {}.\n", name, text),
        );
        log::info!("emote: {}", text);
    }
}

/// Port of `do_become_skua(int cn)` from `svr_do.cpp`
///
/// Transform character into a Skua.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_become_skua(
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    // Ported from svr_do.cpp
    let is_purple = (characters[cn].kindred & traits::KIN_PURPLE as i32) != 0;

    if !is_purple {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "Hmm. Nothing happened.\n",
        );
        return;
    }

    let ticker = globals.ticker;
    let attack_time = characters[cn].data[core::constants::CHD_ATTACKTIME];

    let days = (ticker - attack_time) / (60 * core::constants::TICKS) / 60 / 24;
    if days < 30 {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            &format!("You have {} days of penance left.\n", 30 - days),
        );
        return;
    }

    do_character_log(characters, outbox, cn, FontColor::Red, " \n");
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Red,
        "You feel the presence of a god again. You feel protected.  Your desire to kill subsides.\n",
    );
    do_character_log(characters, outbox, cn, FontColor::Red, " \n");
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Red,
        "\"THE GOD SKUA WELCOMES YOU, MORTAL! YOUR BONDS OF SLAVERY ARE BROKEN!\"\n",
    );
    do_character_log(characters, outbox, cn, FontColor::Red, " \n");
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Green,
        "Player killing flag cleared.\n",
    );
    do_character_log(characters, outbox, cn, FontColor::Red, " \n");

    let (x, y) = (characters[cn].x, characters[cn].y);

    characters[cn].kindred &= !(traits::KIN_PURPLE as i32);
    characters[cn].data[core::constants::CHD_ATTACKTIME] = 0;
    characters[cn].data[core::constants::CHD_ATTACKVICT] = 0;
    characters[cn].temple_x = 512;
    characters[cn].temple_y = 512;

    chlog!(cn, "Converted to skua. ({} days elapsed)", days);

    EffectManager::fx_add_effect(effects, 5, 0, i32::from(x), i32::from(y), 0);
}

/// Port of `do_list_all_flags(int cn, u64 flag)` from `svr_do.cpp`
///
/// List all characters with a specific flag.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_list_all_flags(
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    flag: u64,
) {
    for n in 1..core::constants::MAXCHARS {
        let ch = &mut characters[n];
        let show = {
            if ch.used == core::constants::USE_EMPTY
                || (ch.flags & CharacterFlags::Player.bits()) == 0
            {
                false
            } else {
                (ch.flags & flag) != 0
            }
        };

        if show {
            let name = characters[n].get_name().to_owned();
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!("{:04} {}\n", n, name),
            );
        }
    }
}

/// Port of `do_list_net(int cn, int co)` from `svr_do.cpp`
///
/// List network information for a character.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_list_net(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    let header = format!(
        "{} is know to log on from the following addresses:\n",
        characters[co].get_name()
    );
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Yellow,
        &header,
    );

    for n in 80..90 {
        let ip = characters[co].data[n];
        let a = (ip & 255) as u8;
        let b = ((ip >> 8) & 255) as u8;
        let c = ((ip >> 16) & 255) as u8;
        let d = ((ip >> 24) & 255) as u8;
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            &format!("{}.{}.{}.{}\n", a, b, c, d),
        );
    }
}

/// Shows the caller's currently active talent-derived bonuses.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character number requesting the talent bonus report.
pub(crate) fn do_talents(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    let character = &characters[cn];

    if (character.flags & CharacterFlags::Player.bits()) == 0 {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "Only players have talents, dude.\n",
        );
        return;
    }

    let bonuses = talent_stat_bonuses(
        character.kindred,
        &character.future1,
        &character.attrib,
        &character.skill,
    );
    let lines = format_talent_bonus_lines(&bonuses);

    if lines.is_empty() {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            "You have no active talent bonuses.\n",
        );
        return;
    }

    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Green,
        "Active talent bonuses:\n",
    );
    for line in lines {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            &format!("{}\n", line),
        );
    }
}

/// Port of `do_respawn(int cn, int co)` from `svr_do.cpp`
///
/// Admin command to respawn a character.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_respawn(
    characters: &[core::types::Character],
    globals: &mut core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    if !(1..core::constants::MAXTCHARS).contains(&co) {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Red,
            "That template number is a bit strange, don't you think so, dude?\n",
        );
        return;
    }
    globals.reset_char = co as i32;
}

/// Requires a destructive creator command to be issued twice in quick succession.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `pending_creator_confirm` - `GameState::pending_creator_confirm`.
/// * `cn` - Character number issuing the command.
/// * `action` - Command name, used to match the repeat and in the prompt.
///
/// # Returns
///
/// * `true` when this is the confirming repeat and the action should run.
fn confirm_creator_command(
    characters: &[core::types::Character],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    pending_creator_confirm: &mut Option<(usize, &'static str, u32)>,
    cn: usize,
    action: &'static str,
) -> bool {
    let now = globals.ticker as u32;
    if take_creator_confirmation(pending_creator_confirm, cn, action, now) {
        return true;
    }
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!(
            "/{} is a serious command. Type it again within {} seconds to confirm.\n",
            action, CREATOR_CONFIRM_SECONDS
        ),
    );
    false
}

/// Port of `do_npclist(int cn, char* name)` from `svr_do.cpp`
///
/// List NPCs matching a name pattern.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `character_templates` - Character template table.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_npclist(
    characters: &mut [core::types::Character],
    character_templates: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    name: &str,
) {
    if name.is_empty() {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Red,
            "Gimme a name to work with, dude!\n",
        );
        return;
    }
    if name.len() < 3 || name.len() > 35 {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Red,
            "What kind of name is that, dude?\n",
        );
        return;
    }

    let mut foundalive = 0;
    let mut foundtemp = 0;

    for n in 1..core::constants::MAXCHARS {
        let ch = &mut characters[n];
        let matched = {
            if ch.used == core::constants::USE_EMPTY
                || (ch.flags & CharacterFlags::Player.bits()) != 0
            {
                false
            } else {
                ch.get_name().to_lowercase().contains(&name.to_lowercase())
            }
        };

        if matched {
            foundalive += 1;
            let n_name = characters[n].get_name().to_owned();
            let n_desc = c_string_to_str(&characters[n].description).to_owned();
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!("C{:4} {:20.20} {:.20}\n", n, n_name, n_desc),
            );
        }
    }

    for n in 1..core::constants::MAXTCHARS {
        let matched = {
            if character_templates[n].used == core::constants::USE_EMPTY
                || (character_templates[n].flags & CharacterFlags::Player.bits()) != 0
            {
                false
            } else {
                let name_s = c_string_to_str(&character_templates[n].name);
                name_s.to_lowercase().contains(&name.to_lowercase())
            }
        };

        if matched {
            foundtemp += 1;
            let t_name = character_templates[n].get_name().to_owned();
            let t_desc = c_string_to_str(&character_templates[n].description).to_owned();
            do_character_log(
                characters,
                outbox,
                cn,
                core::types::FontColor::Yellow,
                &format!("T{:4} {:20.20} {:.20}\n", n, t_name, t_desc),
            );
        }
    }

    if foundalive != 0 || foundtemp != 0 {
        do_character_log(
            characters,
            outbox,
            cn,
            core::types::FontColor::Yellow,
            " \n",
        );
    }
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Yellow,
        &format!(
            "{} characters, {} templates by that name\n",
            foundalive, foundtemp
        ),
    );
}

/// Port of `do_leave(int cn)` from `svr_do.cpp`
///
/// Make character leave current location/mode.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_leave(
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    let name = characters[cn].get_name().to_owned();
    do_announce(
        characters,
        outbox,
        cn,
        0,
        &format!("{} left the game.\n", name),
    );
    characters[cn].flags |= CharacterFlags::NoWho.bits() | CharacterFlags::Invisible.bits();
}

/// Port of `do_enter(int cn)` from `svr_do.cpp`
///
/// Make character enter a location/mode.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_enter(
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    characters[cn].flags &= !(CharacterFlags::NoWho.bits() | CharacterFlags::Invisible.bits());
    let name = characters[cn].get_name().to_owned();
    do_announce(
        characters,
        outbox,
        cn,
        0,
        &format!("{} entered the game.\n", name),
    );
}

/// Port of `do_stat(int cn)` from `svr_do.cpp`
///
/// Display character statistics.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_stat(
    characters: &[core::types::Character],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Blue,
        &format!("items: {}/{}\n", globals.item_cnt, core::constants::MAXITEM),
    );
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Blue,
        &format!(
            "chars: {}/{}\n",
            globals.character_cnt,
            core::constants::MAXCHARS
        ),
    );
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Blue,
        &format!(
            "effes: {}/{}\n",
            globals.effect_cnt,
            core::constants::MAXEFFECT
        ),
    );

    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Blue,
        &format!("newmoon={}\n", globals.newmoon),
    );
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Blue,
        &format!("fullmoon={}\n", globals.fullmoon),
    );
    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Blue,
        &format!("mdday={} (%28={})\n", globals.mdday, globals.mdday % 28),
    );

    do_character_log(
        characters,
        outbox,
        cn,
        core::types::FontColor::Blue,
        &format!(
            "cap={}\n",
            if (globals.flags & core::constants::GF_CAP) != 0 {
                "yes"
            } else {
                "no"
            }
        ),
    );
}

/// Port of `do_become_purple(int cn)` from `svr_do.cpp`
///
/// Transform character into Purple faction.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `effects` - Effect table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
pub(crate) fn do_become_purple(
    characters: &mut [core::types::Character],
    effects: &mut [core::types::Effect],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    // Ported from svr_do.cpp
    let ticker = globals.ticker;
    let last = characters[cn].data[core::constants::CHD_RIDDLER];
    let is_purple = (characters[cn].kindred & traits::KIN_PURPLE as i32) != 0;

    if ticker - last < core::constants::TICKS * 60 && !is_purple {
        do_character_log(characters, outbox, cn, FontColor::Red, " \n");
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "You feel a god leave you. You feel alone. Scared. Unprotected.\n",
        );
        do_character_log(characters, outbox, cn, FontColor::Red, " \n");
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "Another presence enters your mind. You feel hate. Lust. Rage. A Purple Cloud engulfs you.\n",
        );
        do_character_log(characters, outbox, cn, FontColor::Red, " \n");
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "\"THE GOD OF THE PURPLE WELCOMES YOU, MORTAL! MAY YOU BE A GOOD SLAVE!\"\n",
        );
        do_character_log(characters, outbox, cn, FontColor::Red, " \n");
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Green,
            "Player killing flag set. May you enjoy the killing.\n",
        );
        do_character_log(characters, outbox, cn, FontColor::Red, " \n");

        let (x, y) = (characters[cn].x, characters[cn].y);

        characters[cn].kindred |= traits::KIN_PURPLE as i32;
        characters[cn].temple_x = 558;
        characters[cn].temple_y = 542;

        do_update_char(characters, cn);

        chlog!(cn, "Converted to purple. ({} days elapsed)", 0);

        EffectManager::fx_add_effect(effects, 5, 0, i32::from(x), i32::from(y), 0);
    } else {
        do_character_log(
            characters,
            outbox,
            cn,
            FontColor::Red,
            "Hmm. Nothing happened.\n",
        );
    }
}

/// Give the player 10,000 gold when `/bling` is typed in playtest mode.
///
/// Only reachable when `playtest_mode` is `true`.  Adds
/// `PLAYTEST_BLING_GOLD` gold (stored internally as silver × 100) directly
/// to the character's purse and triggers a stat update so the client sees
/// the new balance immediately.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index of the player receiving the gold.
fn do_playtest_bling(
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
) {
    /// Gold awarded by `/bling` in playtest mode (1 gold = 100 silver).
    const PLAYTEST_BLING_GOLD: i32 = 10_000;

    log::info!(
        "do_playtest_bling: character {} used /bling command",
        c_string_to_str(&characters[cn].name)
    );

    characters[cn].gold += PLAYTEST_BLING_GOLD * 100;
    characters[cn].set_do_update_flags();
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Green,
        &format!("You receive {}G. Bling!\n", PLAYTEST_BLING_GOLD),
    );
}

#[cfg(test)]
mod tests {
    use super::{
        ALL_COMMANDS, format_talent_bonus_lines, match_command, take_creator_confirmation,
    };
    use crate::test_helpers::{add_test_player, attach_test_socket, logged_text, with_test_gs};
    use core::{
        skills::{Attribute, SK_WEAPON, SkillIndex},
        talent_trees::{TalentStatBonuses, mercenary},
        traits,
    };

    #[test]
    fn creator_confirmation_requires_repeat_from_same_caller_within_window() {
        let window = core::constants::TICKS as u32 * 5;
        let mut pending = None;

        assert!(!take_creator_confirmation(
            &mut pending,
            1,
            "resetlights",
            100
        ));
        assert!(take_creator_confirmation(
            &mut pending,
            1,
            "resetlights",
            100 + window
        ));
        assert!(pending.is_none());

        assert!(!take_creator_confirmation(
            &mut pending,
            1,
            "resetlights",
            100
        ));
        assert!(!take_creator_confirmation(
            &mut pending,
            2,
            "resetlights",
            101
        ));
        assert!(!take_creator_confirmation(
            &mut pending,
            2,
            "resetallchars",
            102
        ));
        assert!(!take_creator_confirmation(
            &mut pending,
            2,
            "resetallchars",
            102 + window + 1
        ));
    }

    #[test]
    fn match_command_empty_is_none() {
        assert_eq!(match_command(""), None);
        assert_eq!(match_command("   "), None);
    }

    #[test]
    fn match_command_common_commands() {
        assert_eq!(match_command("wh"), Some("who"));
        assert_eq!(match_command("ra"), Some("rank"));
        assert_eq!(match_command("gt"), Some("gtell"));
    }

    #[test]
    fn match_command_exact_match() {
        assert_eq!(match_command("afk"), Some("afk"));
        assert_eq!(match_command("talents"), Some("talents"));
        assert_eq!(match_command("withdraw"), Some("withdraw"));
    }

    #[test]
    fn match_command_case_insensitive() {
        assert_eq!(match_command("AFK"), Some("afk"));
        assert_eq!(match_command("WiThDrAw"), Some("withdraw"));
    }

    #[test]
    fn match_command_trims_input() {
        assert_eq!(match_command("  afk  "), Some("afk"));
    }

    #[test]
    fn match_command_aliases_are_supported_when_present() {
        // These are intentionally in ALL_COMMANDS because do_command supports them explicitly.
        assert_eq!(match_command("imm"), Some("immortal"));
        assert_eq!(match_command("lookd"), Some("lookdepot"));
        assert_eq!(match_command("looke"), Some("lookequip"));
        assert_eq!(match_command("looki"), Some("lookinv"));
    }

    #[test]
    fn match_command_typo_tolerance() {
        // One mismatch allowed for len 5..=7.
        assert_eq!(match_command("follaw"), Some("follow"));

        // Two mismatches allowed for len >= 8.
        assert_eq!(match_command("withdrqw"), Some("withdraw"));
    }

    #[test]
    fn match_command_rejects_totally_unrelated_inputs() {
        assert_eq!(match_command("zzzzzz"), None);
        assert_eq!(match_command("thisisnotacommand"), None);
    }

    #[test]
    fn match_command_returns_none_when_input_longer_than_any_command() {
        // Make sure we don't accidentally return the first entry when no candidate can match.
        let longest = ALL_COMMANDS.iter().map(|c| c.len()).max().unwrap_or(0);
        let input = "x".repeat(longest + 1);
        assert_eq!(match_command(&input), None);
    }

    #[test]
    fn format_talent_bonus_lines_includes_all_bonus_types() {
        let mut bonuses = TalentStatBonuses::default();
        bonuses.attrib[Attribute::Strength as usize] = 5;
        bonuses.skill[SK_WEAPON] = 3;
        bonuses.dodge = 10;
        bonuses.armor_percent = 7;
        bonuses.weapon_percent = -4;
        bonuses.hp_flat = 12;
        bonuses.mana_flat = -3;
        bonuses.end_flat = 8;
        bonuses.movement_speed_percent = 15;
        bonuses.attack_speed_percent = -5;

        assert_eq!(
            format_talent_bonus_lines(&bonuses),
            vec![
                "  Strength: +5".to_owned(),
                "  Weapon Skill: +3".to_owned(),
                "  Dodge chance: +10%".to_owned(),
                "  Armor: +7%".to_owned(),
                "  Weapon: -4%".to_owned(),
                "  HP: +12".to_owned(),
                "  Mana: -3".to_owned(),
                "  Endurance: +8".to_owned(),
                "  Movement speed: +15%".to_owned(),
                "  Attack speed: -5%".to_owned(),
            ]
        );
    }

    #[test]
    fn do_talents_reports_no_active_bonuses() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].kindred = traits::KIN_MERCENARY as i32;

            gs.do_command(cn, "talents");

            assert!(logged_text(gs, nr).contains("You have no active talent bonuses."));
        });
    }

    #[test]
    fn do_talents_reports_active_attribute_and_dodge_bonuses() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].kindred = traits::KIN_MERCENARY as i32;
            gs.characters[cn].attrib[Attribute::Strength as usize]
                [SkillIndex::BaseValue as usize] = 50;
            gs.characters[cn].future1[10] |= 0b0000_0010;
            gs.characters[cn].future1[mercenary::DODGE_BOOST_1.layer as usize] |=
                mercenary::DODGE_BOOST_1.mask;

            gs.do_command(cn, "talents");

            let text = logged_text(gs, nr);
            assert!(text.contains("Active talent bonuses:"));
            assert!(text.contains("Strength: +5"));
            assert!(text.contains("Dodge chance: +5%"));
        });
    }

    #[test]
    fn trash_command_destroys_carried_item() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.items[10] = core::types::Item::default();
            gs.items[10].used = core::constants::USE_ACTIVE;
            core::string_operations::write_ascii_into_fixed(&mut gs.items[10].name, "Junk");
            gs.characters[cn].citem = 10;

            gs.do_command(cn, "trash");

            assert_eq!(gs.characters[cn].citem, 0);
            assert_eq!(gs.items[10].used, core::constants::USE_EMPTY);
            assert!(logged_text(gs, nr).contains("You destroyed the Junk."));
        });
    }

    #[test]
    fn trash_command_refuses_gold_and_empty_hand() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].citem = 0x8000_0000 | 250;
            gs.do_command(cn, "trash");
            assert_eq!(gs.characters[cn].citem, 0x8000_0000 | 250);
            assert!(logged_text(gs, nr).contains("You cannot trash gold."));

            gs.characters[cn].citem = 0;
            gs.do_command(cn, "trash");
            assert!(logged_text(gs, nr).contains("You are not holding anything to trash."));
        });
    }

    #[test]
    fn allow_command_resolves_character_name() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let target = 2usize;
            gs.characters[target] = core::types::Character::default();
            gs.characters[target].used = core::constants::USE_ACTIVE;
            gs.characters[target].flags = core::constants::CharacterFlags::Player.bits();
            gs.characters[target].set_name("Grave Friend");

            gs.do_command(cn, "allow Grave");

            assert_eq!(
                gs.characters[cn].data[core::constants::CHD_ALLOW],
                target as i32
            );
            assert!(logged_text(gs, nr).contains("Grave Friend is now allowed"));
        });
    }

    #[test]
    fn allow_command_preserves_numeric_target() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let target = 42usize;
            gs.characters[target] = core::types::Character::default();
            gs.characters[target].used = core::constants::USE_ACTIVE;
            gs.characters[target].flags = core::constants::CharacterFlags::Player.bits();
            gs.characters[target].set_name("Numeric Friend");

            gs.do_command(cn, "allow 42");

            assert_eq!(
                gs.characters[cn].data[core::constants::CHD_ALLOW],
                target as i32
            );
            assert!(logged_text(gs, nr).contains("Numeric Friend is now allowed"));
        });
    }

    #[test]
    fn allow_command_toggles_off_when_repeated() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let target = 2usize;
            gs.characters[target] = core::types::Character::default();
            gs.characters[target].used = core::constants::USE_ACTIVE;
            gs.characters[target].flags = core::constants::CharacterFlags::Player.bits();
            gs.characters[target].set_name("Grave Friend");

            gs.do_command(cn, "allow Grave");
            assert_eq!(
                gs.characters[cn].data[core::constants::CHD_ALLOW],
                target as i32
            );

            gs.do_command(cn, "allow Grave");
            assert_eq!(gs.characters[cn].data[core::constants::CHD_ALLOW], 0);
            assert!(logged_text(gs, nr).contains("Nobody may now access your grave."));

            gs.do_command(cn, "allow Grave");
            assert_eq!(
                gs.characters[cn].data[core::constants::CHD_ALLOW],
                target as i32
            );
        });
    }

    #[test]
    fn allow_command_reports_unknown_name_and_keeps_current_allow() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[cn].data[core::constants::CHD_ALLOW] = 42;

            gs.do_command(cn, "allow Nobodyhere");

            assert_eq!(gs.characters[cn].data[core::constants::CHD_ALLOW], 42);
            let text = logged_text(gs, nr);
            assert!(text.contains("Sorry, I cannot find Nobodyhere."));
            assert!(!text.contains("Nobody may now access your grave."));
        });
    }

    #[test]
    fn follow_command_toggles_off_when_repeated() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let target = 2usize;
            gs.characters[target] = core::types::Character::default();
            gs.characters[target].used = core::constants::USE_ACTIVE;
            gs.characters[target].flags = core::constants::CharacterFlags::Player.bits();
            gs.characters[target].set_name("Leader");

            gs.do_command(cn, "follow Leader");
            assert_eq!(gs.characters[cn].data[10], target as i32);
            assert!(logged_text(gs, nr).contains("Now following Leader."));

            gs.do_command(cn, "follow Leader");
            assert_eq!(gs.characters[cn].data[10], 0);
            assert!(logged_text(gs, nr).contains("Now following no one."));
        });
    }

    #[test]
    fn raise_command_in_playtest_mode_applies_to_self() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.playtest_mode = true;
            gs.characters[cn].points = 50;
            gs.characters[cn].points_tot = 50;

            gs.do_command(cn, "raise 100");

            assert_eq!(gs.characters[cn].points, 150);
            assert_eq!(gs.characters[cn].points_tot, 150);
            assert!(logged_text(gs, nr).contains("experience points"));
        });
    }

    #[test]
    fn raise_command_in_playtest_mode_rejects_extra_arguments() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.playtest_mode = true;
            gs.characters[cn].points = 50;
            gs.characters[cn].points_tot = 50;

            gs.do_command(cn, "raise Tester 100");

            assert_eq!(gs.characters[cn].points, 50);
            assert_eq!(gs.characters[cn].points_tot, 50);
            assert!(logged_text(gs, nr).contains("only accepts a single amount"));
        });
    }

    #[test]
    fn raise_command_ignored_by_players_outside_playtest_mode() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.playtest_mode = false;
            gs.characters[cn].points = 50;
            gs.characters[cn].points_tot = 50;

            gs.do_command(cn, "raise 100");

            assert_eq!(gs.characters[cn].points, 50);
            assert_eq!(gs.characters[cn].points_tot, 50);
            assert!(logged_text(gs, nr).contains("Unknown command"));
        });
    }

    #[test]
    fn match_command_equip_recognized() {
        assert_eq!(match_command("equip"), Some("equip"));
        assert_eq!(match_command("EQUIP"), Some("equip"));
        assert_eq!(match_command("eq"), Some("equip"));
    }

    #[test]
    fn match_command_bling_recognized() {
        assert_eq!(match_command("bling"), Some("bling"));
        assert_eq!(match_command("BLING"), Some("bling"));
        assert_eq!(match_command("bli"), Some("bling"));
    }

    #[test]
    fn match_command_quest_recognized() {
        assert_eq!(match_command("quest"), Some("quest"));
        assert_eq!(match_command("QUEST"), Some("quest"));
    }

    /// Turns the default test player into a god standing at (100, 100).
    fn make_test_god(gs: &mut crate::game_state::GameState) -> (usize, usize) {
        let (cn, nr) = add_test_player(gs);
        attach_test_socket(gs, nr);
        gs.characters[cn].flags |= core::constants::CharacterFlags::God.bits();
        gs.characters[cn].x = 100;
        gs.characters[cn].y = 100;
        (cn, nr)
    }

    /// Places a living character named `name` in slot `co` at (200, 200).
    fn put_char(gs: &mut crate::game_state::GameState, co: usize, name: &str, flags: u64) {
        let ch = &mut gs.characters[co];
        *ch = core::types::Character::default();
        ch.used = core::constants::USE_ACTIVE;
        ch.flags = flags;
        ch.x = 200;
        ch.y = 200;
        ch.set_name(name);
    }

    #[test]
    fn summon_finds_invisible_mortal_by_partial_name() {
        use core::constants::CharacterFlags;
        with_test_gs(|gs| {
            let (cn, nr) = make_test_god(gs);
            put_char(
                gs,
                2,
                "Sneaky Pete",
                CharacterFlags::Player.bits() | CharacterFlags::Invisible.bits(),
            );

            gs.do_command(cn, "summon sneak");

            assert!(logged_text(gs, nr).contains("Sneaky Pete was summoned."));
            let (x, y) = (gs.characters[2].x, gs.characters[2].y);
            assert!((x - 100).abs() <= 4 && (y - 100).abs() <= 4);
        });
    }

    #[test]
    fn summon_by_name_and_rank_skips_self_without_hanging() {
        with_test_gs(|gs| {
            let (cn, nr) = make_test_god(gs);

            gs.do_command(cn, "summon tes ter");

            assert!(logged_text(gs, nr).contains("Couldn't find a tes ter."));
        });
    }

    #[test]
    fn god_commands_accept_partial_player_names() {
        use core::constants::CharacterFlags;
        with_test_gs(|gs| {
            let (cn, nr) = make_test_god(gs);
            put_char(gs, 2, "Aragorn", CharacterFlags::Player.bits());

            gs.do_command(cn, "slap ara");
            gs.do_command(cn, "nowho arag");
            gs.do_command(cn, "raise ara 5");

            let text = logged_text(gs, nr);
            assert!(text.contains("Aragorn"), "{text}");
            assert_ne!(gs.characters[2].flags & CharacterFlags::NoWho.bits(), 0);
            assert_eq!(gs.characters[2].points_tot, 5);
        });
    }

    #[test]
    fn enemy_command_accepts_npc_and_victim_names() {
        use core::constants::CharacterFlags;
        with_test_gs(|gs| {
            let (cn, _nr) = make_test_god(gs);
            put_char(gs, 2, "Aragorn", CharacterFlags::Player.bits());
            put_char(gs, 3, "Cave Troll", 0);
            gs.characters[3].data[core::constants::CHD_GROUP] = 7;

            gs.do_command(cn, "enemy troll ara");

            assert!(crate::driver::npc_is_enemy(
                &gs.characters[3],
                &gs.characters[2],
                2
            ));
        });
    }

    #[test]
    fn send_command_is_god_only() {
        with_test_gs(|gs| {
            let (cn, _nr) = add_test_player(gs);
            put_char(
                gs,
                2,
                "Victim",
                core::constants::CharacterFlags::Player.bits(),
            );

            gs.do_command(cn, "send victim 50 50");

            assert_eq!((gs.characters[2].x, gs.characters[2].y), (200, 200));
        });
    }

    #[test]
    fn requested_commands_accept_partial_names() {
        use core::constants::{CHD_ALLOW, CharacterFlags, USE_ACTIVE};
        with_test_gs(|gs| {
            let (cn, nr) = make_test_god(gs);
            gs.characters[cn].flags |= CharacterFlags::GreaterGod.bits();
            put_char(gs, 2, "Aragorn", CharacterFlags::Player.bits());
            put_char(gs, 3, "Boromir", CharacterFlags::Player.bits());
            put_char(gs, 4, "Cave Troll", 0);

            gs.characters[2].points_tot = 100;
            gs.do_command(cn, "lower ragorn 30");
            assert_eq!(gs.characters[2].points_tot, 70);

            gs.items[1].used = USE_ACTIVE;
            gs.characters[cn].citem = 1;
            gs.do_command(cn, "give ragorn");
            assert!(gs.characters[2].item.contains(&1));

            gs.do_command(cn, "force troll hello");
            assert!(logged_text(gs, nr).contains("Cave Troll was forced."));

            gs.do_command(cn, "follow ara");
            assert_eq!(gs.characters[cn].data[10], 2);

            gs.do_command(cn, "allow ara");
            assert_eq!(gs.characters[cn].data[CHD_ALLOW], 2);

            gs.do_command(cn, "goto ragorn");
            let (x, y) = (gs.characters[cn].x, gs.characters[cn].y);
            assert!((x - 200).abs() <= 4 && (y - 200).abs() <= 4);

            for (cmd, flag) in [
                ("invisible", CharacterFlags::Invisible),
                ("infra", CharacterFlags::Infrared),
                ("imp", CharacterFlags::Imp),
                ("immortal", CharacterFlags::Immortal),
                ("greaterinv", CharacterFlags::GreaterInv),
                ("greatergod", CharacterFlags::GreaterGod),
                ("god", CharacterFlags::God),
                ("creator", CharacterFlags::Creator),
            ] {
                gs.do_command(cn, &format!("{cmd} romi"));
                assert_ne!(gs.characters[3].flags & flag.bits(), 0, "/{cmd}");
            }
            gs.do_command(cn, "infrared romi");
            assert_eq!(
                gs.characters[3].flags & CharacterFlags::Infrared.bits(),
                0,
                "/infrared"
            );
        });
    }
}
