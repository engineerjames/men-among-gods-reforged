//! Private, paced NPC conversations. Only quest facts survive leaving the speaker.

use crate::state::logging::{char_play_sound, do_character_log};
use crate::{game_state::GameState, helpers, quest_completion};
use core::constants::{
    CharacterFlags, MAXTCHARS, MF_INDOORS, POTION_TEMPLATE_IDS, SERVER_MAPX, TICKS, USE_ACTIVE,
    USE_EMPTY, WN_BODY, WN_RHAND,
};
use core::quests::{QUEST_DEFS, QuestDef};
use core::{skills, traits, types::Character};
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};

/// Pause after a line that sets no `delay_seconds`.
const DEFAULT_DELAY_SECONDS: u32 = 3;

/// Euclidean tiles within which sight greetings, sight hand-ins and deliberate looks apply.
pub(crate) const TALK_RANGE: f32 = 3.5;

/// Chebyshev radius in which NPCs hear speech (the first 169 `do_sayx` spiral cells).
///
/// Conversations last while the listener stays inside it, so a greeting heard from
/// afar plays to the end, and walking along the talk-range edge does not re-greet.
const HEARING_RADIUS: i16 = 6;

/// Chebyshev radius of an ambient encounter; `char_can_see` sees no farther (distance² > 1000).
const SIGHT_RADIUS: i16 = 32;

/// Reports whether `listener` is still close enough to hear `speaker`.
///
/// # Arguments
/// * `speaker` - NPC delivering the conversation.
/// * `listener` - Player receiving it.
///
/// # Returns
/// * Whether both axes are within [`HEARING_RADIUS`].
fn within_hearing(speaker: &Character, listener: &Character) -> bool {
    (speaker.x - listener.x).abs() <= HEARING_RADIUS
        && (speaker.y - listener.y).abs() <= HEARING_RADIUS
}

/// Condition checked before delivering a line. Event gates require an explicit notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Gate {
    Pause,
    Look,
    Equipped,
    Potion,
    Slain,
}

/// An authored beat, independent of the number of chat messages required to show it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Line {
    pub text: String,
    pub delay_seconds: Option<u32>,
    pub wait_for: Option<Gate>,
    pub reminder: Option<String>,
    pub reminder_seconds: Option<u32>,
    /// Client sound effect (`client/assets/sfx/<n>.wav`) played with the line, not its reminder.
    pub sound: Option<u16>,
}

/// Highest sound effect the client ships (`client/assets/sfx/1.wav` to `18.wav`).
const MAX_SOUND: u16 = 18;

/// Rejects empty text and any brace that is not one of the allowed placeholders.
///
/// # Arguments
/// * `text` - Authored text.
/// * `placeholders` - Allowed names without braces.
///
/// # Returns
/// * An error describing the problem.
pub(crate) fn check_text(text: &str, placeholders: &[&str]) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("empty dialogue".into());
    }
    let mut literal = text.to_owned();
    for name in placeholders {
        literal = literal.replace(&format!("{{{name}}}"), "");
    }
    if literal.contains(['{', '}']) {
        return Err(format!("unknown or malformed placeholder in {text:?}"));
    }
    Ok(())
}

impl Line {
    /// Checks authored timing, text and substitutions.
    ///
    /// # Arguments
    /// * `placeholders` - Allowed names without braces.
    ///
    /// # Returns
    /// * An error describing the first invalid field.
    pub(crate) fn validate(&self, placeholders: &[&str]) -> Result<(), String> {
        for seconds in [self.delay_seconds, self.reminder_seconds]
            .into_iter()
            .flatten()
        {
            if !(1..=86400).contains(&seconds) {
                return Err("dialogue intervals must be 1..=86400 seconds".into());
            }
        }
        if self.reminder_seconds.is_some() && self.reminder.is_none() {
            return Err("reminder_seconds requires reminder text".into());
        }
        if self
            .sound
            .is_some_and(|sound| !(1..=MAX_SOUND).contains(&sound))
        {
            return Err(format!("sound must be 1..={MAX_SOUND}"));
        }
        for text in std::iter::once(&self.text).chain(&self.reminder) {
            check_text(text, placeholders)?;
        }
        Ok(())
    }
}

/// Checks continuously observable gates; look and kill events are delivered separately.
///
/// # Arguments
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `player` - Character index.
/// * `gate` - Condition before the next line.
///
/// # Returns
/// * Whether the next line may play without an event.
pub(crate) fn gate_satisfied(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    player: usize,
    gate: Gate,
) -> bool {
    let ch = &characters[player];
    match gate {
        Gate::Pause => true,
        Gate::Look | Gate::Slain => false,
        Gate::Equipped => ch.worn[WN_BODY] != 0 && ch.worn[WN_RHAND] != 0,
        Gate::Potion => ch.item.iter().chain([&ch.citem]).any(|&id| {
            id != 0
                && items
                    .get(id as usize)
                    .is_some_and(|item| POTION_TEMPLATE_IDS.contains(&usize::from(item.temp)))
        }),
    }
}

/// Prefer a natural break within the tell limit; never split a UTF-8 character.
///
/// # Arguments
/// * `text` - Remaining personalized message.
///
/// # Returns
/// * The next tell and the unconsumed suffix.
fn split_tell(text: &str) -> (&str, &str) {
    let Some((end, _)) = text.char_indices().nth(200) else {
        return (text, "");
    };
    let head = &text[..end];
    let split = head
        .rfind('\n')
        .or_else(|| head.rfind(". ").map(|i| i + 1))
        .or_else(|| head.rfind(char::is_whitespace))
        .filter(|&i| i > 0)
        .unwrap_or(end);
    text.split_at(split)
}

/// Sends private NPC speech directly to the intended character, not via a name lookup.
///
/// # Arguments
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `npc` - Speaker index.
/// * `player` - Listener index.
/// * `message` - Rendered dialogue.
pub(crate) fn tell(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    npc: usize,
    player: usize,
    message: &str,
) {
    let mut rest = message.trim();
    while !rest.is_empty() {
        let (part, tail) = split_tell(rest);
        do_character_log(
            characters,
            outbox,
            player,
            core::types::FontColor::Yellow,
            &format!("{} tells you: \"{}\"\n", characters[npc].get_name(), part),
        );
        rest = tail.trim_start();
    }
}

/// Tell an authored line and play its sound to the listener alone, as heard from the speaker.
///
/// # Arguments
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `npc` - Speaker index.
/// * `player` - Listener index.
/// * `line` - Line being delivered; supplies the optional sound.
/// * `message` - The line's rendered text.
pub(crate) fn tell_line(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    npc: usize,
    player: usize,
    line: &Line,
    message: &str,
) {
    tell(characters, outbox, npc, player, message);
    if let Some(sound) = line.sound {
        let (speaker, listener) = (&characters[npc], &characters[player]);
        let (volume, pan) = GameState::sound_mix(
            i32::from(speaker.x),
            i32::from(speaker.y),
            i32::from(listener.x),
            i32::from(listener.y),
        );
        char_play_sound(outbox, player, i32::from(sound), volume, pan);
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    quest: Option<u8>,
    npc: Option<u16>,
    introduction: Vec<Line>,
    #[serde(default)]
    reminder: Vec<Line>,
    #[serde(default)]
    ready_to_complete: Vec<Line>,
    #[serde(default)]
    completion: Vec<Line>,
    #[serde(default)]
    completed: Vec<Line>,
    #[serde(default)]
    wrong_item: Vec<Line>,
    /// A Seyan'Du's first lesson from a dual trainer; it should announce the second.
    #[serde(default)]
    seyan_first_lesson: Vec<Line>,
    /// Dual trainer's `completion` when teaching the alternate skill (Immunity, Surround Hit).
    #[serde(default)]
    alternate_completion: Vec<Line>,
    /// Greeting from `npc_speech.yaml`: heard at sight range, kept while the NPC could see.
    #[serde(skip)]
    ambient: bool,
}

type Scripts = HashMap<u16, Script>;
static SCRIPTS: LazyLock<Result<Scripts, String>> = LazyLock::new(|| {
    let mut scripts = parse(core::quests::QUEST_DIALOGUE_YAML)
        .map_err(|e| format!("core/src/quests/dialogue.yaml: {e}"))?;
    add_ambient_greetings(&mut scripts, crate::npc_speech::catalog()?)?;
    Ok(scripts)
});

/// Add `npc_speech.yaml` greetings as ambient untracked scripts.
///
/// # Arguments
/// * `scripts` - Validated quest dialogue.
/// * `speech` - Validated ambient speech.
///
/// # Returns
/// * An error if a speaker greets in both files.
fn add_ambient_greetings(
    scripts: &mut Scripts,
    speech: &crate::npc_speech::Catalog,
) -> Result<(), String> {
    for (npc, entry) in speech.speakers() {
        if entry.introduction.is_empty() {
            continue;
        }
        if scripts.contains_key(&npc) {
            return Err(format!(
                "NPC {npc} greets in both dialogue.yaml and npc_speech.yaml"
            ));
        }
        let script = Script {
            npc: Some(npc),
            introduction: entry.introduction.clone(),
            reminder: entry.reminder.clone(),
            ambient: true,
            ..Script::default()
        };
        scripts.insert(npc, script);
    }
    Ok(())
}

/// Resolve stable quest IDs to speakers once, rejecting missing or ambiguous bindings.
///
/// # Arguments
/// * `source` - Embedded YAML.
///
/// # Returns
/// * Validated scripts indexed by NPC template or an authoring error.
fn parse(source: &str) -> Result<Scripts, String> {
    let entries: Vec<Script> = serde_yaml::from_str(source).map_err(|e| e.to_string())?;
    let mut scripts = Scripts::new();
    for script in entries {
        let npc = match (script.quest, script.npc) {
            (Some(id), None) => QUEST_DEFS
                .iter()
                .find(|q| q.id == id)
                .and_then(|q| q.npc_temp)
                .ok_or_else(|| format!("quest {id} has no known speaker"))?,
            (None, Some(npc))
                if npc > 0
                    && usize::from(npc) < MAXTCHARS
                    && quest_completion::find_by_npc_temp(npc).is_none() =>
            {
                npc
            }
            _ => return Err("use one valid quest ID or untracked NPC template".into()),
        };
        if script.introduction.is_empty()
            || !matches!(script.introduction[0].wait_for, None | Some(Gate::Pause))
        {
            return Err(format!(
                "NPC {npc}: introduction needs an immediate opening line"
            ));
        }
        let skill = quest_completion::find_by_npc_temp(npc)
            .and_then(|q| q.turn_in)
            .map_or(0, |turn| turn.skill);
        let names: &[&str] = if skill == 0 {
            &["player", "npc"]
        } else {
            &["player", "npc", "skill"]
        };
        let dual_trainer = matches!(skill, skills::SK_STUN | skills::SK_CURSE);
        if dual_trainer == script.seyan_first_lesson.is_empty()
            || dual_trainer == script.alternate_completion.is_empty()
        {
            return Err(format!(
                "NPC {npc}: seyan_first_lesson and alternate_completion required only for dual trainers"
            ));
        }
        for (event, lines) in [
            ("introduction", &script.introduction),
            ("reminder", &script.reminder),
            ("ready_to_complete", &script.ready_to_complete),
            ("completion", &script.completion),
            ("completed", &script.completed),
            ("wrong_item", &script.wrong_item),
            ("seyan_first_lesson", &script.seyan_first_lesson),
            ("alternate_completion", &script.alternate_completion),
        ] {
            if script.quest.is_some()
                && !matches!(event, "seyan_first_lesson" | "alternate_completion")
                && lines.is_empty()
            {
                return Err(format!("NPC {npc}: missing or empty {event}"));
            }
            for line in lines {
                line.validate(names)
                    .map_err(|e| format!("NPC {npc} {event}: {e}"))?;
                if line.wait_for == Some(Gate::Slain) {
                    return Err(format!(
                        "NPC {npc}: slain requires the tutorial kill handler"
                    ));
                }
                if line.reminder.is_some() && matches!(line.wait_for, None | Some(Gate::Pause)) {
                    return Err(format!(
                        "NPC {npc}: a line reminder requires an action gate"
                    ));
                }
            }
        }
        if scripts.insert(npc, script).is_some() {
            return Err(format!("duplicate speaker {npc}"));
        }
    }
    for quest in QUEST_DEFS {
        if let Some(npc) = quest.npc_temp
            && !scripts.contains_key(&npc)
        {
            return Err(format!("missing dialogue for NPC {npc}"));
        }
    }
    Ok(scripts)
}

/// Force validation of both dialogue files before opening the game world.
///
/// # Returns
/// * A file-qualified error on invalid dialogue.
pub(crate) fn validate() -> Result<(), String> {
    SCRIPTS.as_ref().map(|_| ()).map_err(Clone::clone)
}

/// Check that every template the dialogue and quest catalog rely on exists in the loaded world.
///
/// The YAML and catalog are embedded, but templates come from Valkey or a snapshot, so a
/// custom world can lack a speaker or item that would otherwise silently break a quest.
///
/// # Arguments
/// * `character_templates` - Loaded character templates.
/// * `item_templates` - Loaded item templates.
///
/// # Returns
/// * An error listing every missing template.
pub(crate) fn validate_world(
    character_templates: &[Character],
    item_templates: &[core::types::Item],
) -> Result<(), String> {
    use crate::driver::special::{ZOETJE_FLASK_TEMPLATE, ZOETJE_PRACTICE_ENEMY_TEMPLATE};
    let character_template_used = |t: usize| {
        character_templates
            .get(t)
            .is_some_and(|ch| ch.used != USE_EMPTY)
    };
    let item_template_used =
        |t: usize| item_templates.get(t).is_some_and(|it| it.used != USE_EMPTY);
    let mut missing = Vec::new();
    let mut speakers: Vec<u16> = SCRIPTS
        .as_ref()
        .map_err(Clone::clone)?
        .keys()
        .copied()
        .collect();
    speakers.sort_unstable();
    for npc in speakers {
        if !character_template_used(usize::from(npc)) {
            missing.push(format!("speaker character template {npc}"));
        }
    }
    for quest in QUEST_DEFS {
        if let Some(turn) = quest.turn_in
            && !item_template_used(usize::from(turn.item))
        {
            let name = quest.chain.name;
            missing.push(format!("item template {} wanted by {name}", turn.item));
        }
    }
    for sub in core::quests::QUEST_SUBITEMS {
        if !item_template_used(usize::from(sub.item_temp)) {
            missing.push(format!("quest ingredient item template {}", sub.item_temp));
        }
    }
    if !item_template_used(ZOETJE_FLASK_TEMPLATE) {
        missing.push(format!(
            "Zoetje's flask item template {ZOETJE_FLASK_TEMPLATE}"
        ));
    }
    if !character_template_used(ZOETJE_PRACTICE_ENEMY_TEMPLATE) {
        missing.push(format!(
            "Zoetje's practice enemy character template {ZOETJE_PRACTICE_ENEMY_TEMPLATE}"
        ));
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "world is missing templates used by quests: {}",
            missing.join(", ")
        ))
    }
}

/// How far away a scripted NPC notices a player for a sight greeting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// Quest dialogue: within [`TALK_RANGE`].
    Talk,
    /// Ambient greeting: wherever the NPC can see the player.
    Sight,
}

/// Check whether an NPC uses per-player rather than template greeting suppression.
///
/// # Arguments
/// * `npc` - Speaker template.
///
/// # Returns
/// * The sight-greeting reach of its validated script, or `None` without one.
///
/// # Panics
/// * Panics if dialogue failed validation, which stops the server at startup.
pub(crate) fn scripted(npc: u16) -> Option<Reach> {
    SCRIPTS
        .as_ref()
        .expect("validated dialogue")
        .get(&npc)
        .map(|script| {
            if script.ambient {
                Reach::Sight
            } else {
                Reach::Talk
            }
        })
}

/// Resolve class variants once for both speech and the actual reward.
///
/// # Arguments
/// * `player` - Recipient of the teaching.
/// * `skill` - Base skill configured on the quest.
///
/// # Returns
/// * The skill offered for this turn-in.
pub(crate) fn offered_skill(player: &Character, skill: usize) -> usize {
    if !matches!(skill, skills::SK_STUN | skills::SK_CURSE) {
        return skill;
    }
    let class = player.kindred as u32;
    let alternate = class & (traits::KIN_TEMPLAR | traits::KIN_ARCHTEMPLAR) != 0
        || (class & traits::KIN_SEYAN_DU != 0 && player.skill[skill][0] != 0);
    match skill {
        skills::SK_STUN if alternate => skills::SK_IMMUN,
        skills::SK_CURSE if alternate => skills::SK_SURROUND,
        _ => skill,
    }
}

/// Decide whether an existing completion closes this offer. Seyan'Du can still
/// return to a dual trainer for the second, distinct reward.
///
/// # Arguments
/// * `quest` - Shared journal entry.
/// * `player` - Recipient, including saved completion and current skills.
/// * `skill` - Class-adjusted reward.
///
/// # Returns
/// * Whether the speaker should decline further hand-ins.
pub(crate) fn finished(quest: &QuestDef, player: &Character, skill: usize) -> bool {
    let completed = player.future3[1] & (1 << quest.id) != 0;
    let Some(turn) = quest.turn_in else {
        return completed;
    };
    if turn.repeatable {
        return false;
    }
    let second_lesson = player.kindred as u32 & traits::KIN_SEYAN_DU != 0 && skill != turn.skill;
    (completed && !second_lesson) || (skill != 0 && player.skill[skill][0] != 0)
}

/// What an accepted turn-in grants, announced after the speaker's completion speech.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reward {
    /// Skill to teach; `0` for none.
    pub skill: usize,
    /// Experience to award; `0` for none.
    pub exp: i32,
}

/// Teach a reward's skill and award its experience, announcing both to the player.
///
/// # Arguments
/// * `gs` - Active world.
/// * `player` - Recipient.
/// * `reward` - Skill and experience to grant.
pub(crate) fn grant(gs: &mut GameState, player: usize, reward: Reward) {
    if reward.skill != 0 {
        gs.characters[player].skill[reward.skill][0] = 1;
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            player,
            core::types::FontColor::Green,
            &format!("You learned {}!\n", skills::get_skill_name(reward.skill)),
        );
        gs.characters[player].set_do_update_flags();
    }
    if reward.exp != 0 {
        gs.do_give_exp(player, reward.exp, 0, -1);
    }
}

/// Grant `reward` once `npc` has finished speaking to `player`.
///
/// A sighted turn-in queues the completion story behind the ready line; holding
/// the reward until it is told keeps "You learned ..." and the experience below
/// the story in the chat log instead of scrolled away by it.
///
/// # Arguments
/// * `gs` - Active world.
/// * `npc` - Speaker that accepted the item.
/// * `player` - Recipient.
/// * `reward` - Skill and experience to grant.
pub(crate) fn grant_after_speech(gs: &mut GameState, npc: usize, player: usize, reward: Reward) {
    match gs.conversations.get_mut(&(player, npc)) {
        Some(active) if active.next < active.lines.len() && active.reward.is_none() => {
            active.reward = Some(reward);
        }
        _ => grant(gs, player, reward),
    }
}

/// Discard a conversation, still granting any reward its unfinished speech was holding.
///
/// # Arguments
/// * `gs` - Active world.
/// * `player` - Listener.
/// * `conversation` - Conversation being dropped.
fn close(gs: &mut GameState, player: usize, conversation: Conversation) {
    if let Some(reward) = conversation.reward {
        grant(gs, player, reward);
    }
}

/// End every conversation `player` is part of, e.g. on logout, granting held rewards.
///
/// # Arguments
/// * `gs` - Active world.
/// * `player` - Departing listener.
pub(crate) fn leave(gs: &mut GameState, player: usize) {
    let mut rewards = Vec::new();
    gs.conversations.retain(|&(listener, _), conversation| {
        if listener != player {
            return true;
        }
        rewards.extend(conversation.reward.take());
        false
    });
    for reward in rewards {
        grant(gs, player, reward);
    }
}

/// Pending sequence or, after the last line, a per-encounter greeting suppression marker.
pub(crate) struct Conversation {
    speaker: u16,
    lines: &'static [Line],
    /// Sequence that continues after `lines`, swapped in as their last line is delivered.
    then: &'static [Line],
    next: usize,
    due: i32,
    skill: usize,
    /// Turn-in reward granted right after the final line is told.
    reward: Option<Reward>,
    /// Ambient greeting, kept while the NPC could still see the listener.
    ambient: bool,
}

impl Conversation {
    /// Reports whether the listener is still part of this encounter.
    ///
    /// Quest dialogue lasts while the listener can hear. An ambient greeting starts
    /// wherever the NPC sees the player, so it lasts while the listener stays within
    /// sight distance on the speaker's side of a building wall; otherwise it would
    /// end on the next tick and the NPC would greet again on every sight.
    ///
    /// # Arguments
    /// * `map` - World map tiles.
    /// * `speaker` - NPC delivering the conversation.
    /// * `listener` - Player receiving it.
    ///
    /// # Returns
    /// * Whether to keep the conversation.
    fn in_range(
        &self,
        map: &[core::types::Map],
        speaker: &Character,
        listener: &Character,
    ) -> bool {
        if !self.ambient {
            return within_hearing(speaker, listener);
        }
        let indoors = |ch: &Character| {
            map.get(ch.x as usize + ch.y as usize * SERVER_MAPX as usize)
                .is_some_and(|tile| tile.flags & u64::from(MF_INDOORS) != 0)
        };
        (speaker.x - listener.x).abs() <= SIGHT_RADIUS
            && (speaker.y - listener.y).abs() <= SIGHT_RADIUS
            && indoors(speaker) == indoors(listener)
    }
    /// Deliver at most one beat, allowing a satisfied action to bypass the reminder timer.
    ///
    /// # Arguments
    /// * `gs` - Live world and clock.
    /// * `npc` - Speaker index.
    /// * `player` - Listener index.
    /// * `looked` - Whether this call came from a manual look at the speaker.
    fn advance(&mut self, gs: &mut GameState, npc: usize, player: usize, looked: bool) {
        let Some(line) = self.lines.get(self.next) else {
            return;
        };
        let gate = line.wait_for.unwrap_or(Gate::Pause);
        let now = gs.globals.ticker;
        let due = now.wrapping_sub(self.due) >= 0;
        let ready = gate_satisfied(&gs.items, &gs.characters, player, gate)
            || (looked && gate == Gate::Look);
        let text = if ready {
            if gate == Gate::Pause && !due {
                return;
            }
            self.next += 1;
            self.due = now
                .wrapping_add(line.delay_seconds.unwrap_or(DEFAULT_DELAY_SECONDS) as i32 * TICKS);
            if self.next == self.lines.len() && !self.then.is_empty() {
                self.lines = std::mem::take(&mut self.then);
                self.next = 0;
            }
            &line.text
        } else {
            if !due {
                return;
            }
            let Some(reminder) = &line.reminder else {
                return;
            };
            self.due = now.wrapping_add(line.reminder_seconds.unwrap_or(30) as i32 * TICKS);
            reminder
        };
        let rendered = text
            .replace("{skill}", skills::get_skill_name(self.skill))
            .replace("{npc}", gs.characters[npc].get_name())
            .replace("{player}", gs.characters[player].get_name());
        if ready {
            tell_line(&gs.characters, &mut gs.outbox, npc, player, line, &rendered);
        } else {
            tell(&gs.characters, &mut gs.outbox, npc, player, &rendered);
        }
        if self.next == self.lines.len()
            && let Some(reward) = self.reward.take()
        {
            grant(gs, player, reward);
        }
    }
}

/// Dialogue triggers shared by automatic sight, explicit speech and item transfers.
pub(crate) enum Event {
    Sight,
    Greeting,
    /// Item accepted; `sighted` turn-ins open with `ready_to_complete` before the reward speech.
    Accepted {
        skill: usize,
        sighted: bool,
    },
    WrongItem,
}

/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
fn holding(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    player: usize,
    wanted: i32,
) -> bool {
    let ch = &characters[player];
    wanted > 0
        && ch
            .item
            .iter()
            .chain(&ch.worn)
            .chain([&ch.citem])
            .any(|&id| {
                id != 0
                    && items
                        .get(id as usize)
                        .is_some_and(|item| i32::from(item.temp) == wanted)
            })
}

fn greeting(
    script: &'static Script,
    quest: &QuestDef,
    gs: &GameState,
    player: usize,
    skill: usize,
) -> &'static [Line] {
    let ch = &gs.characters[player];
    let bit = 1 << quest.id;
    if finished(quest, ch, skill) {
        return &script.completed;
    }
    if quest
        .turn_in
        .is_some_and(|turn| holding(&gs.items, &gs.characters, player, i32::from(turn.item)))
    {
        return &script.ready_to_complete;
    }
    if ch.future3[quest_completion::QUEST_STARTED_IDX] & bit == 0 {
        &script.introduction
    } else {
        &script.reminder
    }
}

/// Dispatch an interaction without resetting active dialogue on repeated sight notifications.
///
/// # Arguments
/// * `gs` - Active world.
/// * `npc` - Speaker index.
/// * `player` - Listener index.
/// * `event` - Interaction that selected the sequence.
///
/// # Returns
/// * Whether this speaker replaces the legacy greeting.
pub(crate) fn interact(gs: &mut GameState, npc: usize, player: usize, event: Event) -> bool {
    let speaker = gs.characters[npc].temp;
    let Some(script) = SCRIPTS.as_ref().expect("validated dialogue").get(&speaker) else {
        return false;
    };
    let quest = quest_completion::find_by_npc_temp(speaker);
    let key = (player, npc);
    if !gs.characters[player].is_player() {
        return true;
    }
    if let Some(active) = gs.conversations.get(&key)
        && active.speaker == speaker
        && (matches!(event, Event::Sight)
            || (matches!(event, Event::Greeting) && active.next < active.lines.len()))
    {
        return true;
    }
    let skill = match event {
        Event::Accepted { skill, .. } => skill,
        _ => quest
            .and_then(|q| q.turn_in)
            .map_or(0, |t| offered_skill(&gs.characters[player], t.skill)),
    };
    let lines = match event {
        Event::Accepted {
            skill: skills::SK_STUN | skills::SK_CURSE,
            ..
        } if gs.characters[player].kindred as u32 & traits::KIN_SEYAN_DU != 0 => {
            &script.seyan_first_lesson[..]
        }
        Event::Accepted {
            skill: skills::SK_IMMUN | skills::SK_SURROUND,
            ..
        } if !script.alternate_completion.is_empty() => &script.alternate_completion[..],
        Event::Accepted { .. } => &script.completion[..],
        Event::WrongItem => &script.wrong_item,
        Event::Sight | Event::Greeting => {
            if let Some(quest) = quest {
                greeting(script, quest, gs, player, skill)
            } else if speaker == 180
                && gs.characters[player].kindred as u32 & traits::KIN_PURPLE != 0
            {
                &script.completed
            } else if !script.ready_to_complete.is_empty()
                && holding(
                    &gs.items,
                    &gs.characters,
                    player,
                    gs.characters[npc].data[49],
                )
            {
                &script.ready_to_complete
            } else if gs.conversations.contains_key(&key) && !script.reminder.is_empty() {
                &script.reminder
            } else {
                &script.introduction
            }
        }
    };
    if lines.is_empty() {
        if matches!(event, Event::Accepted { .. })
            && let Some(active) = gs.conversations.get_mut(&key)
        {
            active.next = active.lines.len();
            active.then = &[];
            if let Some(reward) = active.reward.take() {
                grant(gs, player, reward);
            }
        }
        return false;
    }
    let (lines, then) = match event {
        Event::Accepted { sighted: true, .. } if !script.ready_to_complete.is_empty() => {
            (&script.ready_to_complete[..], lines)
        }
        _ => (lines, &[][..]),
    };
    let mut conversation = Conversation {
        speaker,
        lines,
        then,
        next: 0,
        due: gs.globals.ticker,
        skill,
        reward: None,
        ambient: script.ambient,
    };
    if let Some(replaced) = gs.conversations.remove(&key) {
        close(gs, player, replaced);
    }
    conversation.advance(gs, npc, player, false);
    gs.conversations.insert(key, conversation);
    if quest.is_some() && matches!(event, Event::Sight | Event::Greeting) {
        quest_completion::record_quest_started(gs, npc, player);
    }
    true
}

/// Deliver a deliberate look only to the matching speaker's waiting sequence.
///
/// # Arguments
/// * `gs` - Active world.
/// * `npc` - Character being looked at.
/// * `player` - Observer.
pub(crate) fn look(gs: &mut GameState, npc: usize, player: usize) {
    let key = (player, npc);
    if let Some(mut conversation) = gs.conversations.remove(&key) {
        if conversation.speaker == gs.characters[npc].temp
            && (conversation.ambient
                || helpers::get_distance(&gs.characters, npc, player) < TALK_RANGE)
        {
            conversation.advance(gs, npc, player, true);
            gs.conversations.insert(key, conversation);
        } else {
            close(gs, player, conversation);
        }
    }
}

/// Drop departed listeners and advance timed beats without scanning the character array.
///
/// # Arguments
/// * `gs` - World after the clock advances.
pub(crate) fn tick(gs: &mut GameState) {
    if gs.conversations.is_empty() {
        return;
    }
    let mut active = std::mem::take(&mut gs.conversations);
    active.retain(|&(player, npc), conversation| {
        let speaker = &gs.characters[npc];
        let listener = &gs.characters[player];
        if speaker.used != USE_ACTIVE
            || speaker.temp != conversation.speaker
            || listener.used != USE_ACTIVE
            || !listener.is_player()
            || (speaker.flags | listener.flags) & CharacterFlags::Body.bits() != 0
            || !conversation.in_range(&gs.map, speaker, listener)
        {
            if let Some(reward) = conversation.reward.take() {
                grant(gs, player, reward);
            }
            return false;
        }
        conversation.advance(gs, npc, player, false);
        true
    });
    gs.conversations = active;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{add_test_player, attach_test_socket, logged_text, with_test_gs};
    use core::string_operations::write_ascii_into_fixed;

    #[test]
    fn embedded_scripts_reject_missing_bindings_typos_and_bad_placeholders() {
        validate().unwrap();
        let source = core::quests::QUEST_DIALOGUE_YAML;
        for (from, to) in [
            ("quest: 1 ", "quest: 0 "),
            ("reminder:", "remidner:"),
            ("{player}", "{playername}"),
            (
                "reminder:\n    - text:",
                "reminder:\n    - delay_seconds: 0\n      text:",
            ),
        ] {
            assert!(parse(&source.replacen(from, to, 1)).is_err(), "{to}");
        }
    }

    #[test]
    fn seed_world_has_every_template_quests_need() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/world_seed.wsnap");
        let seed = server::valkey::snapshot::WorldSnapshot::from_file(&path).unwrap();
        validate_world(&seed.character_templates, &seed.item_templates).unwrap();

        let mut items = seed.item_templates.clone();
        items[crate::driver::special::ZOETJE_FLASK_TEMPLATE].used = USE_EMPTY;
        let without_jamil = &seed.character_templates[..25];
        let error = validate_world(without_jamil, &items).unwrap_err();
        assert!(error.contains("Zoetje's flask"), "{error}");
        assert!(error.contains("speaker character template 25"), "{error}");
    }

    #[test]
    fn split_tell_never_truncates_even_a_long_unicode_word() {
        let text = format!(
            "First sentence. {}. {}",
            "é".repeat(407),
            "last ".repeat(45)
        );
        let mut rest = text.as_str();
        assert_eq!(split_tell(rest).0, "First sentence.");
        let mut joined = String::new();
        while !rest.is_empty() {
            let (part, tail) = split_tell(rest);
            assert!((1..=200).contains(&part.chars().count()));
            joined.push_str(part);
            rest = tail;
        }
        assert_eq!(joined, text);
    }

    #[test]
    fn inga_paces_each_player_independently_and_remembers_the_offer() {
        with_test_gs(|gs| {
            let (player, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[2].used = USE_ACTIVE;
            gs.characters[2].temp = 50;
            write_ascii_into_fixed(&mut gs.characters[2].name, "Inga");
            gs.characters[3] = gs.characters[player];
            gs.characters[3].player = 0;
            for id in 1..=3 {
                gs.characters[id].x = 400 + id as i16;
                gs.characters[id].y = 400;
                gs.characters[id].skill[skills::SK_PERCEPT][5] = 10;
                gs.map[400 + id + 400 * core::constants::SERVER_MAPX as usize].light = 64;
            }
            crate::talk::answer_greeting(gs, 2, player);
            let first = logged_text(gs, nr);
            assert!(first.contains("big as a man's fist"));
            assert!(first.contains("safety in an instant."));
            assert!(!first.contains("catacombs"));
            crate::test_helpers::clear_sent(gs, nr);
            gs.globals.ticker += DEFAULT_DELAY_SECONDS as i32 * TICKS - 1;
            crate::driver::npc_see(gs, 2, player);
            crate::driver::npc_see(gs, 2, 3);
            tick(gs);
            assert!(logged_text(gs, nr).is_empty());
            gs.globals.ticker += 1;
            tick(gs);
            assert!(logged_text(gs, nr).contains("catacombs"));
            assert_eq!(gs.conversations[&(3, 2)].next, 1);
            gs.characters[player].x += HEARING_RADIUS + 2;
            tick(gs);
            assert!(!gs.conversations.contains_key(&(player, 2)));
            gs.characters[player].x -= HEARING_RADIUS + 2;
            gs.characters[player].future3[quest_completion::QUEST_ITEM_OBTAINED_IDX] |= 1 << 3;
            interact(gs, 2, player, Event::Sight);
            assert!(logged_text(gs, nr).contains("still waiting for that ruby"));
            gs.items[20].temp = core::constants::IT_RUBY as u16;
            gs.characters[player].citem = 20;
            crate::talk::answer_greeting(gs, 2, player);
            assert!(logged_text(gs, nr).contains("That's just what I need"));
        });
    }

    #[test]
    fn greeting_heard_from_afar_finishes_and_the_talk_range_edge_does_not_regreet() {
        with_test_gs(|gs| {
            let (player, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[2].used = USE_ACTIVE;
            gs.characters[2].temp = 50; // Inga
            (gs.characters[2].x, gs.characters[2].y) = (400, 400);
            (gs.characters[player].x, gs.characters[player].y) = (400 + HEARING_RADIUS - 1, 400);

            crate::talk::answer_greeting(gs, 2, player);
            crate::test_helpers::clear_sent(gs, nr);
            gs.globals.ticker += DEFAULT_DELAY_SECONDS as i32 * TICKS;
            tick(gs);
            assert!(logged_text(gs, nr).contains("catacombs"));

            crate::test_helpers::clear_sent(gs, nr);
            // Cross the talk-range edge without leaving the hearing square.
            let (inside, outside) = (400 + TALK_RANGE as i16, 400 + HEARING_RADIUS);
            for x in [inside, outside, inside] {
                gs.characters[player].x = x;
                tick(gs);
                interact(gs, 2, player, Event::Sight);
            }
            assert!(logged_text(gs, nr).is_empty());
        });
    }

    #[test]
    fn ambient_greeting_reaches_sight_range_and_lasts_while_the_npc_could_see() {
        with_test_gs(|gs| {
            let (player, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            for (npc, temp, y) in [(2, 322, 400), (3, 50, 401)] {
                // Bank manager (ambient) and Inga (quest giver), ten tiles away.
                gs.characters[npc].used = USE_ACTIVE;
                gs.characters[npc].temp = temp;
                gs.characters[npc].data[37] = 1;
                gs.characters[npc].flags |= CharacterFlags::Infrared.bits();
                (gs.characters[npc].x, gs.characters[npc].y) = (400, y);
            }
            (gs.characters[player].x, gs.characters[player].y) = (410, 400);

            crate::driver::npc_see(gs, 3, player);
            assert!(gs.conversations.is_empty());
            crate::driver::npc_see(gs, 2, player);
            assert!(logged_text(gs, nr).contains("First Bank of Aston"));

            crate::test_helpers::clear_sent(gs, nr);
            look(gs, 2, player);
            tick(gs);
            crate::driver::npc_see(gs, 2, player);
            assert!(logged_text(gs, nr).is_empty());

            let tile = 410 + 400 * SERVER_MAPX as usize;
            gs.map[tile].flags |= u64::from(MF_INDOORS);
            tick(gs);
            assert!(!gs.conversations.contains_key(&(player, 2)));
            gs.map[tile].flags &= !u64::from(MF_INDOORS);
            crate::driver::npc_see(gs, 2, player);
            assert!(logged_text(gs, nr).contains("First Bank of Aston"));

            gs.characters[player].x = 400 + SIGHT_RADIUS + 1;
            tick(gs);
            assert!(!gs.conversations.contains_key(&(player, 2)));
        });
    }

    #[test]
    fn sight_turn_in_says_ready_before_the_completion() {
        with_test_gs(|gs| {
            let (player, _) = add_test_player(gs);
            gs.characters[2].used = USE_ACTIVE;
            gs.characters[2].temp = 25; // Jamil
            for (id, x) in [(2, 400), (player, 401)] {
                gs.characters[id].x = x;
                gs.characters[id].y = 400;
                gs.characters[id].skill[skills::SK_PERCEPT][5] = 10;
                gs.map[x as usize + 400 * core::constants::SERVER_MAPX as usize].light = 64;
            }
            gs.items[20].used = USE_ACTIVE;
            gs.items[20].temp = core::constants::IT_AMULET as u16;
            gs.items[20].carried = player as u16;
            gs.characters[player].item[0] = 20;

            crate::driver::npc_see(gs, 2, player);
            // The ready line was delivered and the completion is queued behind its delay.
            let line = |gs: &GameState| {
                let c = &gs.conversations[&(player, 2)];
                (c.lines[0].text.starts_with("Thank you, truly"), c.next)
            };
            assert_eq!(line(gs), (true, 0));
            gs.globals.ticker += DEFAULT_DELAY_SECONDS as i32 * TICKS - 1;
            tick(gs);
            assert_eq!(line(gs), (true, 0));
            gs.globals.ticker += 1;
            tick(gs);
            assert_eq!(line(gs), (true, 1));
        });
    }

    /// Serena (NPC 2) stands next to a socketed player carrying her Sword of Stealth.
    fn serena_and_player_with_sword(gs: &mut GameState) -> (usize, usize) {
        let (player, nr) = add_test_player(gs);
        attach_test_socket(gs, nr);
        gs.characters[2].used = USE_ACTIVE;
        gs.characters[2].temp = 109;
        (gs.characters[2].x, gs.characters[2].y) = (400, 400);
        (gs.characters[player].x, gs.characters[player].y) = (401, 400);
        gs.items[20].used = USE_ACTIVE;
        gs.items[20].temp = core::constants::IT_SWORD_OF_STEALTH as u16;
        gs.items[20].carried = player as u16;
        gs.characters[player].item[0] = 20;
        (player, nr)
    }

    #[test]
    fn sighted_turn_in_announces_the_lesson_after_the_story() {
        with_test_gs(|gs| {
            let (player, nr) = serena_and_player_with_sword(gs);
            assert!(crate::driver::npc_sight_turn_in(gs, 2, player, 20));
            assert_eq!(gs.characters[player].skill[skills::SK_RESIST][0], 0);

            // The hand-in queues non-log packets, so inspect only the delayed beat.
            crate::test_helpers::clear_sent(gs, nr);
            gs.globals.ticker += DEFAULT_DELAY_SECONDS as i32 * TICKS;
            tick(gs);
            let log = logged_text(gs, nr);
            let story = log.find("What an incredible show").unwrap();
            let lesson = log.find("You learned Resistance!").unwrap();
            assert!(story < lesson, "{log}");
            assert_eq!(gs.characters[player].skill[skills::SK_RESIST][0], 1);
        });
    }

    #[test]
    fn leaving_before_the_story_ends_still_grants_the_lesson() {
        with_test_gs(|gs| {
            let (player, nr) = serena_and_player_with_sword(gs);
            assert!(crate::driver::npc_sight_turn_in(gs, 2, player, 20));
            crate::test_helpers::clear_sent(gs, nr);
            gs.characters[player].x += HEARING_RADIUS + 1;
            tick(gs);
            let log = logged_text(gs, nr);
            assert!(log.contains("You learned Resistance!"), "{log}");
            assert!(!log.contains("What an incredible show"), "{log}");
            assert_eq!(gs.characters[player].skill[skills::SK_RESIST][0], 1);
            assert!(!gs.conversations.contains_key(&(player, 2)));
        });
    }

    #[test]
    fn dual_trainer_completion_depends_on_the_taught_skill() {
        with_test_gs(|gs| {
            let (player, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[2].used = USE_ACTIVE;
            gs.characters[2].temp = 90; // Ingrid
            for (skill, expected) in [
                (skills::SK_STUN, "complete revitalization"),
                (skills::SK_IMMUN, "grants immunity at a cost"),
            ] {
                crate::test_helpers::clear_sent(gs, nr);
                interact(
                    gs,
                    2,
                    player,
                    Event::Accepted {
                        skill,
                        sighted: false,
                    },
                );
                assert!(logged_text(gs, nr).contains(expected), "{expected}");
            }
        });
    }

    #[test]
    fn action_gate_repeats_only_when_due_and_accepts_only_the_speakers_look() {
        static LINES: LazyLock<Vec<Line>> = LazyLock::new(|| {
            serde_yaml::from_str(
                "- text: Done\n  wait_for: look\n  reminder: Look here\n  reminder_seconds: 2",
            )
            .unwrap()
        });
        with_test_gs(|gs| {
            let (player, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            gs.characters[2].used = USE_ACTIVE;
            gs.characters[2].x = 10;
            gs.characters[2].y = 10;
            gs.conversations.insert(
                (player, 2),
                Conversation {
                    speaker: gs.characters[2].temp,
                    lines: &LINES,
                    then: &[],
                    next: 0,
                    due: gs.globals.ticker,
                    skill: 0,
                    reward: None,
                    ambient: false,
                },
            );
            tick(gs);
            look(gs, 3, player);
            gs.globals.ticker += 2 * TICKS - 1;
            tick(gs);
            assert_eq!(logged_text(gs, nr).matches("Look here").count(), 1);
            gs.globals.ticker += 1;
            tick(gs);
            assert_eq!(logged_text(gs, nr).matches("Look here").count(), 2);
            look(gs, 2, player);
            assert!(logged_text(gs, nr).contains("Done"));
        });
    }
}
