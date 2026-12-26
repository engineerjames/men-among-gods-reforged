//! Ambient speech of NPCs that give no quest: greetings, combat cries, stop phrases.
//!
//! Loaded from `core/src/quests/npc_speech.yaml`. Greetings join the dialogue engine as
//! ambient scripts (see [`crate::dialogue`]); every other entry overrides a legacy
//! `Character.text` slot, which still speaks for templates the file does not cover.

use crate::dialogue::{Gate, Line, check_text};
use core::constants::{MAXTCHARS, USE_EMPTY};
use core::string_operations::c_string_to_str;
use core::types::Character;
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};

/// `data[]` index of the `npc_see` behaviour; [`SACRED_WEAPON_CHECK`] warns about sacred swords.
const CHD_SEE_BEHAVIOUR: usize = 26;

/// [`CHD_SEE_BEHAVIOUR`] value of guards that warn about sacred weapons on first sight.
pub(crate) const SACRED_WEAPON_CHECK: i32 = 5;

/// One template ID or several sharing the same speech.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Templates {
    One(u16),
    Many(Vec<u16>),
}

impl Templates {
    /// Returns the bound templates.
    ///
    /// # Returns
    /// * Every template ID, in authored order.
    fn ids(&self) -> &[u16] {
        match self {
            Templates::One(id) => std::slice::from_ref(id),
            Templates::Many(ids) => ids,
        }
    }
}

/// Cries said aloud to everyone nearby; each replaces one legacy `Character.text` slot.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Barks {
    /// Slot 0: the NPC killed an enemy.
    killed: Option<String>,
    /// Slot 1: the NPC took on a new enemy.
    new_enemy: Option<String>,
    /// Slot 3: the NPC died; plays with a `data[48]` percent chance.
    dying: Option<String>,
    /// Slot 4: the NPC calls for help; needs a `data[52]` shout code.
    calling_help: Option<String>,
    /// Slot 5: the NPC answers a call for help; needs a `data[53]` shout code.
    answering_help: Option<String>,
    /// Slot 8: an intruder approaches a password-guarded post (`data[95] == 1`).
    intruder_warning: Option<String>,
}

impl Barks {
    /// Lists each cry with its YAML key and the legacy slot it replaces.
    ///
    /// # Returns
    /// * `(key, slot, text)` for every cry, authored or not.
    fn all(&self) -> [(&'static str, usize, Option<&String>); 6] {
        [
            ("killed", 0, self.killed.as_ref()),
            ("new_enemy", 1, self.new_enemy.as_ref()),
            ("dying", 3, self.dying.as_ref()),
            ("calling_help", 4, self.calling_help.as_ref()),
            ("answering_help", 5, self.answering_help.as_ref()),
            ("intruder_warning", 8, self.intruder_warning.as_ref()),
        ]
    }
}

/// Exact phrases that make the NPC stop fighting and reply (legacy slots 6 and 7).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stop {
    phrases: Vec<String>,
    reply: String,
}

/// Everything one or more NPC templates say outside a quest.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Speech {
    npc: Templates,
    /// Private greeting on sight or when greeted; only `pause` lines.
    #[serde(default)]
    pub(crate) introduction: Vec<Line>,
    /// Private reply to a greeting during the same visit.
    #[serde(default)]
    pub(crate) reminder: Vec<Line>,
    #[serde(default)]
    barks: Barks,
    stop: Option<Stop>,
    /// Warning to a player carrying exactly one sacred weapon.
    sacred_weapon_one: Option<String>,
    /// Warning to a player carrying several sacred weapons.
    sacred_weapon_many: Option<String>,
}

impl Speech {
    /// Finds the cry replacing a legacy text slot.
    ///
    /// # Arguments
    /// * `slot` - Legacy `Character.text` index passed to `npc_saytext_n`.
    ///
    /// # Returns
    /// * The authored cry, or `None` to fall back to the legacy slot.
    pub(crate) fn bark(&self, slot: usize) -> Option<&str> {
        self.barks
            .all()
            .into_iter()
            .find(|&(_, s, _)| s == slot)
            .and_then(|(_, _, text)| text.map(String::as_str))
    }

    /// Matches spoken text against the stop phrases, ignoring case and outer whitespace.
    ///
    /// # Arguments
    /// * `said` - Everything the player said.
    ///
    /// # Returns
    /// * `None` without stop phrases (use the legacy slots), otherwise the reply when
    ///   the whole text is one of the phrases.
    pub(crate) fn stop_reply(&self, said: &str) -> Option<Option<&str>> {
        let stop = self.stop.as_ref()?;
        let said = said.trim();
        Some(
            stop.phrases
                .iter()
                .any(|phrase| phrase.eq_ignore_ascii_case(said))
                .then_some(stop.reply.as_str()),
        )
    }

    /// Picks the sacred weapon warning for a count of carried sacred weapons.
    ///
    /// # Arguments
    /// * `count` - Sacred weapons the player carries.
    ///
    /// # Returns
    /// * The warning, or `None` when there is nothing to say.
    pub(crate) fn sacred_weapon(&self, count: usize) -> Option<&str> {
        match count {
            0 => None,
            1 => self.sacred_weapon_one.as_deref(),
            _ => self.sacred_weapon_many.as_deref(),
        }
    }

    /// Checks authored text and the structural rules of one entry.
    ///
    /// # Returns
    /// * An error describing the first invalid field.
    fn validate(&self) -> Result<(), String> {
        if self.introduction.is_empty() && !self.reminder.is_empty() {
            return Err("reminder requires an introduction".into());
        }
        for (event, lines) in [
            ("introduction", &self.introduction),
            ("reminder", &self.reminder),
        ] {
            for line in lines {
                line.validate(&["player", "npc"])
                    .map_err(|e| format!("{event}: {e}"))?;
                if !matches!(line.wait_for, None | Some(Gate::Pause)) || line.reminder.is_some() {
                    return Err(format!("{event}: ambient lines may only pause"));
                }
            }
        }
        for (key, _, text) in self.barks.all() {
            if let Some(text) = text {
                check_text(text, &["npc", "target"]).map_err(|e| format!("barks.{key}: {e}"))?;
            }
        }
        if let Some(stop) = &self.stop {
            if stop.phrases.is_empty() {
                return Err("stop needs at least one phrase".into());
            }
            for phrase in &stop.phrases {
                check_text(phrase, &[]).map_err(|e| format!("stop phrase: {e}"))?;
            }
            check_text(&stop.reply, &["player", "npc"]).map_err(|e| format!("stop reply: {e}"))?;
        }
        match (&self.sacred_weapon_one, &self.sacred_weapon_many) {
            (Some(one), Some(many)) => {
                for text in [one, many] {
                    check_text(text, &["player", "npc"])
                        .map_err(|e| format!("sacred_weapon: {e}"))?;
                }
            }
            (None, None) => {}
            _ => return Err("sacred_weapon_one and sacred_weapon_many go together".into()),
        }
        let silent = self.introduction.is_empty()
            && self.barks.all().iter().all(|(_, _, text)| text.is_none())
            && self.stop.is_none()
            && self.sacred_weapon_one.is_none();
        if silent {
            return Err("defines no speech".into());
        }
        Ok(())
    }
}

/// Validated speech indexed by NPC template.
pub(crate) struct Catalog {
    entries: Vec<Speech>,
    by_template: HashMap<u16, usize>,
}

impl Catalog {
    /// Lists every bound template with its speech.
    ///
    /// # Returns
    /// * `(template, speech)` pairs in no particular order.
    pub(crate) fn speakers(&self) -> impl Iterator<Item = (u16, &Speech)> {
        self.by_template
            .iter()
            .map(|(&npc, &index)| (npc, &self.entries[index]))
    }
}

static CATALOG: LazyLock<Result<Catalog, String>> =
    LazyLock::new(|| parse(core::quests::NPC_SPEECH_YAML));

/// Parse and structurally validate the speech file.
///
/// # Arguments
/// * `source` - YAML text.
///
/// # Returns
/// * The catalog, or an authoring error naming the offending templates.
fn parse(source: &str) -> Result<Catalog, String> {
    let entries: Vec<Speech> = serde_yaml::from_str(source).map_err(|e| e.to_string())?;
    let mut by_template = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let ids = entry.npc.ids();
        if ids.is_empty() {
            return Err("empty npc list".into());
        }
        for &npc in ids {
            if npc == 0 || usize::from(npc) >= MAXTCHARS {
                return Err(format!("NPC {npc}: template out of range"));
            }
            if by_template.insert(npc, index).is_some() {
                return Err(format!("duplicate speaker {npc}"));
            }
            if !entry.introduction.is_empty()
                && crate::quest_completion::find_by_npc_temp(npc).is_some()
            {
                return Err(format!("NPC {npc}: quest speakers greet in dialogue.yaml"));
            }
        }
        entry.validate().map_err(|e| format!("NPC {ids:?}: {e}"))?;
    }
    Ok(Catalog {
        entries,
        by_template,
    })
}

/// Returns the validated catalog, parsing it on first use.
///
/// # Returns
/// * The catalog, or the file-qualified authoring error.
pub(crate) fn catalog() -> Result<&'static Catalog, String> {
    CATALOG
        .as_ref()
        .map_err(|e| format!("core/src/quests/npc_speech.yaml: {e}"))
}

/// Looks up a template's ambient speech.
///
/// # Arguments
/// * `npc` - NPC template.
///
/// # Returns
/// * Its speech, or `None` when the template still uses only legacy text.
///
/// # Panics
/// * Panics if the catalog failed validation, which stops the server at startup.
pub(crate) fn speech(npc: u16) -> Option<&'static Speech> {
    let catalog = CATALOG.as_ref().expect("validated npc speech");
    catalog
        .by_template
        .get(&npc)
        .map(|&index| &catalog.entries[index])
}

/// Check the catalog against the loaded character templates.
///
/// Missing templates and sacred-weapon guards that would lose their warning are
/// errors. Text that can never play, and legacy text that still speaks for a
/// covered template, are returned as warnings.
///
/// # Arguments
/// * `templates` - Loaded character templates.
///
/// # Returns
/// * Warnings to log, or an error listing every fatal problem.
pub(crate) fn validate_world(templates: &[Character]) -> Result<Vec<String>, String> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let catalog = catalog()?;
    for (npc, t) in templates.iter().enumerate() {
        if t.used != USE_EMPTY
            && t.data[CHD_SEE_BEHAVIOUR] == SACRED_WEAPON_CHECK
            && !u16::try_from(npc).is_ok_and(|npc| catalog.by_template.contains_key(&npc))
        {
            errors.push(format!(
                "NPC {npc} warns about sacred weapons but has no speech"
            ));
        }
    }
    let mut speakers: Vec<_> = catalog.speakers().collect();
    speakers.sort_unstable_by_key(|&(npc, _)| npc);
    for (npc, speech) in speakers {
        let Some(t) = templates
            .get(usize::from(npc))
            .filter(|t| t.used != USE_EMPTY)
        else {
            errors.push(format!("speech character template {npc} is missing"));
            continue;
        };
        let greets = !speech.introduction.is_empty();
        if t.data[CHD_SEE_BEHAVIOUR] == SACRED_WEAPON_CHECK {
            if speech.sacred_weapon_one.is_none() {
                errors.push(format!("NPC {npc} needs sacred_weapon_one and _many"));
            }
        } else if speech.sacred_weapon_one.is_some() {
            warnings.push(format!("NPC {npc}: sacred_weapon lines never play"));
        }
        let talkative = t.data[core::constants::CHD_TALKATIVE];
        // Greeted by speech needs talkativeness plus one for saying the NPC's name.
        if greets && t.data[37] == 0 && talkative + 1 <= 0 {
            warnings.push(format!("NPC {npc}: introduction never plays"));
        }
        let quest_speaker = crate::quest_completion::find_by_npc_temp(npc).is_some();
        let legacy_greeting = c_string_to_str(&t.text[2]);
        if !greets
            && !quest_speaker
            && !legacy_greeting.is_empty()
            && !legacy_greeting.starts_with('#')
        {
            warnings.push(format!("NPC {npc}: legacy greeting still speaks"));
        }
        if speech.stop.is_none() && !c_string_to_str(&t.text[6]).is_empty() {
            warnings.push(format!("NPC {npc}: legacy stop phrase still speaks"));
        }
        for (key, slot, text) in speech.barks.all() {
            let reachable = match slot {
                3 => t.data[48] != 0,
                4 => t.data[52] != 0,
                5 => t.data[53] != 0,
                8 => t.data[95] == 1,
                _ => true,
            };
            match (text.is_some(), reachable) {
                (true, false) => warnings.push(format!("NPC {npc}: barks.{key} never plays")),
                (false, true) if !c_string_to_str(&t.text[slot]).is_empty() => warnings.push(
                    format!("NPC {npc}: legacy text slot {slot} still speaks; add barks.{key}"),
                ),
                _ => {}
            }
        }
    }
    if errors.is_empty() {
        Ok(warnings)
    } else {
        Err(format!("npc_speech.yaml: {}", errors.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{
        add_test_player, attach_test_socket, logged_text, played_sounds, with_test_gs,
    };
    use core::constants::USE_ACTIVE;
    use core::string_operations::write_ascii_into_fixed;

    #[test]
    fn embedded_speech_rejects_typos_bad_placeholders_and_duplicates() {
        let source = core::quests::NPC_SPEECH_YAML;
        parse(source).unwrap();
        for (from, to) in [
            ("killed:", "kiled:"),
            ("{target} won't", "{player} won't"),
            ("- npc: 836", "- npc: 9"),
            ("- npc: 836", "- npc: 0"),
            ("phrases: [\"bank\"]", "phrases: []"),
            (
                "  reminder:\n    - text: \"Anything else, {player}? Have",
                "  reminder:\n    - wait_for: look\n      text: \"Anything else, {player}? Have",
            ),
            ("  sacred_weapon_one:", "  sacred_weapon_uno:"),
            ("sound: 15", "sound: 19"),
            ("- npc: 518", "- npc: 518\n  introduction:\n    - text: Hi"),
        ] {
            assert!(source.contains(from), "{from}");
            assert!(parse(&source.replacen(from, to, 1)).is_err(), "{to}");
        }
        assert!(parse("- npc: [7, 9]\n  reminder:\n    - text: Hi").is_err());
        assert!(parse("- npc: 7").is_err());
    }

    #[test]
    fn list_bindings_share_one_entry_and_stop_phrases_match_whole_text() {
        let catalog = parse(
            "- npc: [7, 9]\n  barks:\n    new_enemy: Halt!\n  stop:\n    phrases: [peace]\n    reply: Fine.",
        )
        .unwrap();
        let speech = |npc| &catalog.entries[catalog.by_template[&npc]];
        assert_eq!(speech(9).bark(1), Some("Halt!"));
        assert_eq!(speech(7).bark(0), None);
        assert_eq!(speech(7).stop_reply(" PEACE "), Some(Some("Fine.")));
        assert_eq!(speech(7).stop_reply("peace now"), Some(None));
    }

    #[test]
    fn seed_world_speaks_only_yaml_text_for_covered_templates() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/world_seed.wsnap");
        let seed = server::valkey::snapshot::WorldSnapshot::from_file(&path).unwrap();
        let warnings = validate_world(&seed.character_templates).unwrap();
        assert!(warnings.is_empty(), "{warnings:#?}");

        let mut templates = seed.character_templates.clone();
        templates[9].used = USE_EMPTY;
        let error = validate_world(&templates[..1000]).unwrap_err();
        assert!(error.contains("template 9 is missing"), "{error}");
        assert!(error.contains("template 1083 is missing"), "{error}");
        templates[9] = seed.character_templates[9];
        templates[9].data[CHD_SEE_BEHAVIOUR] = SACRED_WEAPON_CHECK;
        templates[1093].data[CHD_SEE_BEHAVIOUR] = SACRED_WEAPON_CHECK;
        let error = validate_world(&templates).unwrap_err();
        assert!(error.contains("NPC 9 needs sacred_weapon_one"), "{error}");
        assert!(
            error.contains("NPC 1093 warns about sacred weapons but has no speech"),
            "{error}"
        );
    }

    /// An NPC (index 2) of `temp` next to a socketed player, returning the player.
    fn npc_beside_player(gs: &mut crate::game_state::GameState, temp: u16) -> (usize, usize) {
        let (player, nr) = add_test_player(gs);
        attach_test_socket(gs, nr);
        gs.characters[2].used = USE_ACTIVE;
        gs.characters[2].temp = temp;
        (gs.characters[2].x, gs.characters[2].y) = (400, 400);
        (gs.characters[player].x, gs.characters[player].y) = (401, 400);
        // Spoken lines reach the players standing on nearby map tiles.
        gs.map[401 + 400 * core::constants::SERVER_MAPX as usize].ch = player as _;
        (player, nr)
    }

    #[test]
    fn yaml_cries_replace_legacy_slots_only_for_covered_templates() {
        with_test_gs(|gs| {
            let (_, nr) = npc_beside_player(gs, 9); // Aston barkeeper
            write_ascii_into_fixed(&mut gs.characters[2].text[1], "Charge!");
            crate::driver::npc_saytext_n(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                2,
                1,
                Some("Bob"),
            );
            let log = logged_text(gs, nr);
            assert!(log.contains("Not in my tavern, Bob!"), "{log}");
            assert!(!log.contains("Charge!"), "{log}");

            crate::test_helpers::clear_sent(gs, nr);
            gs.characters[2].temp = 99;
            write_ascii_into_fixed(&mut gs.characters[2].text[1], "Charge, %s!");
            crate::driver::npc_saytext_n(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                2,
                1,
                Some("Bob"),
            );
            assert!(logged_text(gs, nr).contains("Charge, Bob!"));

            crate::test_helpers::clear_sent(gs, nr);
            gs.characters[2].temp = 7; // shop guard; its cry names the target
            crate::driver::npc_saytext_n(&gs.map, &mut gs.characters, &mut gs.outbox, 2, 0, None);
            assert!(logged_text(gs, nr).is_empty());
        });
    }

    #[test]
    fn yaml_stop_phrase_calls_off_the_fight_and_replies() {
        with_test_gs(|gs| {
            let (player, nr) = npc_beside_player(gs, 963); // small-branch manager
            gs.characters[2].data[80] = player as i32;
            crate::talk::npc_hear(gs, 2, player, "bank please");
            assert_eq!(gs.characters[2].data[80], player as i32);
            crate::talk::npc_hear(gs, 2, player, "Bank");
            assert_eq!(gs.characters[2].data[80], 0);
            assert!(logged_text(gs, nr).contains("Have a peachy day."));
        });
    }

    #[test]
    fn temple_altar_guard_greets_on_sight_with_its_chime_then_warns_about_sacred_weapons() {
        with_test_gs(|gs| {
            let (player, nr) = npc_beside_player(gs, 14);
            gs.characters[2].data[CHD_SEE_BEHAVIOUR] = SACRED_WEAPON_CHECK;
            gs.characters[2].data[37] = 1;
            gs.characters[2].flags |= core::constants::CharacterFlags::Infrared.bits();
            for (slot, id) in [(0, 20), (1, 21)] {
                gs.items[id].used = USE_ACTIVE;
                gs.items[id].temp = 280;
                gs.characters[player].item[slot] = id as u32;
            }
            crate::driver::npc_see(gs, 2, player);
            let log = logged_text(gs, nr);
            let greeting = log
                .find("tells you: \"Mayest thou pass the last gate")
                .unwrap();
            let warning = log.find("several swords dedicated to the gods").unwrap();
            assert!(greeting < warning, "{log}");
            assert_eq!(played_sounds(gs, nr), [15]);

            // Seeing the player again during the same visit neither greets nor warns.
            crate::test_helpers::clear_sent(gs, nr);
            crate::driver::npc_see(gs, 2, player);
            assert!(logged_text(gs, nr).is_empty());
            assert!(played_sounds(gs, nr).is_empty());
        });
    }

    #[test]
    fn temple_guards_without_the_greeting_switch_stay_silent_on_sight() {
        with_test_gs(|gs| {
            let (player, nr) = npc_beside_player(gs, 15);
            gs.characters[2].flags |= core::constants::CharacterFlags::Infrared.bits();
            crate::driver::npc_see(gs, 2, player);
            assert!(logged_text(gs, nr).is_empty());
            crate::talk::answer_greeting(gs, 2, player);
            assert!(logged_text(gs, nr).contains("Mayest thou pass the last gate"));
            assert!(played_sounds(gs, nr).is_empty());
        });
    }
}
