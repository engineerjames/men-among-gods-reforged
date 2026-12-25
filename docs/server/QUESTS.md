# Quest and dialogue authoring

**Quests are not all item turn-ins, and some are repeatable.** Choose the
gameplay event and progress model first. Dialogue presents the result; saying
a line is not proof that a player earned a reward.

## Where to edit

| Change | Source |
| --- | --- |
| Journal steps, coordinates, ranks, item requirements, base skills, XP, ingredients | [Shared catalog](../../core/src/quests.rs) |
| NPC offers, reminders, hand-in responses, class-specific lesson text | [Quest dialogue](../../core/src/quests/dialogue.yaml) |
| Tutorial lines, delays, gates and recovery messages | [Zoetje dialogue](../../core/src/quests/zoetje.yaml) |
| Greetings, combat cries and stop phrases of NPCs without a quest (Managers, Barkeepers, friendly Guards) | [Ambient speech](../../core/src/quests/npc_speech.yaml) |
| Action and exploration completion hooks | [Server progress](../../server/src/quest_completion.rs) |
| Manual and automatic hand-ins | [NPC driver](../../server/src/driver/npc.rs) |
| Message delivery, conditions and encounter lifetime | [Dialogue engine](../../server/src/dialogue.rs) |
| Ambient speech parsing and world checks | [Speech catalog](../../server/src/npc_speech.rs) |
| Suggested, tracked and repeatable objectives | [Client projection](../../client/src/quests.rs) |

The YAML lives next to the shared catalog and is embedded by `core` as
`QUEST_DIALOGUE_YAML`, `ZOETJE_DIALOGUE_YAML` and `NPC_SPEECH_YAML`. Only the server parses it:
at startup, never in the tick loop. Rebuild and restart the server after
editing it. Changes to the shared journal
require rebuilding the client as well. No snapshot re-import, Valkey reset or
protocol change is required for this migration.

## Choose the progress model

- **One-time hand-in:** follow Jamil (quest `1`, NPC `25`). Add a `QuestDef`
  with a unique stable bit ID, `TurnIn`, and journal chain. Use that **bit ID**
  in `quest:`. The catalog overrides template slots 49–51. Sight still accepts
  an item directly from the cursor or inventory, even before a greeting.
  A manual give uses the same acceptance logic. The journal remembers items
  once obtained; dialogue checks actual possession, not that sticky bit.
- **Action:** Light and Protect and Spend Experience have no giver or item.
  Their Rust hooks set completion on the actual event. **Exploration** uses the
  shared target, minimum rank and XP; only the first visit grants XP.
- **Repeatable:** the Cityguard accepts each Black Candle and counts it in
  `data[43]`. The completion bit records the first success, not a lockout.
  A Seyan'Du's second lesson from Ingrid or Gordon is a distinct reward, not
  unlimited XP. Pentagram solves and Underground objectives use the separate
  repeatable list and existing counters or progress masks, not fresh quest bits.
- **Ordered progression:** the tutorial and Labyrinth use their existing step
  counters, not one bit per step. Never reorder saved tutorial indices without
  updating the event hooks and journal thresholds.
- **Untracked interaction:** use `npc:` with a template ID instead of `quest:`.
  This binds a conversation without allocating journal state. The existing
  merchants, riddle invitations and tower greetings are examples. Automatic
  greetings for these NPCs still respect the template's `data[37]` switch.

Do not renumber existing quest or ingredient IDs. Each mask holds 32 bits.
The started, obtained, completed and ingredient masks remain in `future3`
slots 7, 8, 1 and 9 respectively. A repeatable mechanic that needs its own
counter needs a real gameplay hook and storage; do not clear these masks.

## Writing dialogue

Replace an event's list with one or more ordered lines. YAML `>-` folds
source lines into a paragraph. For example:

```yaml
introduction:
  - text: >-
      Welcome, {player}. My sign is hard to read from there.
      Hold Ctrl and right-click me to take a closer look.
    delay_seconds: 5
  - text: "Good. Now I can show you how to use {skill}."
    wait_for: look
    reminder: "Hold Ctrl and right-click me, {player}."
    reminder_seconds: 30
```

The first introduction line must be immediate. A delay applies **after**
delivery (default three seconds). A gate belongs to the line it blocks. A
successful action can advance immediately; otherwise its reminder starts
when due and repeats at the configured interval (default 30 seconds).
Ordinary gates are `pause`, `look`, `equipped` and `potion`; `slain` requires
Zoetje's practice kill callback. A gate controls speech, not item eligibility.

Journal speakers define `introduction`, `reminder`, `ready_to_complete`,
`completion`, `completed` and `wrong_item`. Dual trainers also define
`seyan_first_lesson`, played instead of `completion` when a Seyan'Du learns
the first of the two skills; it should invite them back for the second.
They also define `alternate_completion`, played instead of `completion` when
teaching the alternate skill (Immunity, Surround Hit) to a Templar or a
returning Seyan'Du. The sequence named `reminder` is for a return visit or
explicit greeting, distinct from a waiting line's timed reminder. Untracked
speakers need only `introduction`. Use `{player}` and `{npc}`; trainers also
have `{skill}`. Zoetje uses `{name}` and `{weapon}` with her own class mapping.

Each player/speaker pair advances independently. Sight greetings, sight
hand-ins and deliberate looks need the player within 3.5 tiles
(`TALK_RANGE`); a spoken greeting is heard up to 6 tiles away on each axis.
A conversation lasts until the player leaves the 6-tile `HEARING_RADIUS`
square or logs out, so a greeting heard from afar plays to the end and
walking along the 3.5-tile edge does not restart it.
Leaving drops the transient conversation, not journal progress; the next
approach starts a new encounter.
[Ambient speakers](#ambient-npc-speech) greet at sight range instead.
Quest speech is private. Long lines split at natural boundaries or at most
200 characters per message after substitution. Use separate lines for pacing.

## YAML reference

Both files are parsed with `serde_yaml` and unknown keys are rejected, so a
typo fails server startup instead of being silently ignored.

### `quests.yaml` entries

The file is a list. Each `-` item binds one speaker:

| Key | Required | Meaning |
| --- | --- | --- |
| `quest` | one of `quest`/`npc` | Stable journal bit ID from `QUEST_DEFS`; the speaker comes from its `npc_temp`. |
| `npc` | one of `quest`/`npc` | Untracked NPC template ID (`1..MAXTCHARS`). Must not belong to a journal quest. |
| `introduction` | always | First meeting. Its first line must not have an action gate. |
| `reminder` | `quest` only | Return visit or explicit greeting before the hand-in. |
| `ready_to_complete` | `quest` only | Player greets while carrying or wearing the requested item. An automatic (sight) turn-in also plays it first, then the completion after its delay. |
| `completion` | `quest` only | Item accepted. The reward ("You learned ...", experience) is announced right after its last line, so the story never pushes it out of view; leaving or logging out early still grants it. |
| `completed` | `quest` only | Greeting after the quest is finished. |
| `wrong_item` | `quest` only | Player offers the wrong item. |
| `seyan_first_lesson` | dual trainers only | Seyan'Du's first lesson from a Stun/Curse trainer (Ingrid, Gordon); required there, rejected elsewhere. |
| `alternate_completion` | dual trainers only | `completion` when the trainer teaches Immunity or Surround Hit instead; required there, rejected elsewhere. |

`npc` entries may also use the `quest`-only events, but need only
`introduction`. Each speaker may appear once, and every journal quest with a
speaker must have an entry. A trailing `# comment` after the ID (for example
`quest: 1 # Jamil`) is the convention for naming the NPC.

### Line fields

Every event value is a list of lines. The same line shape is used by Zoetje's
`tutorial`:

| Field | Default | Rules |
| --- | --- | --- |
| `text` | required | Non-empty. Only the speaker's placeholders; any other `{` or `}` is rejected. |
| `delay_seconds` | 3 (Zoetje: required) | `1..=86400`. Wait **after** this line before the next one. |
| `wait_for` | `pause` | `pause`, `look`, `equipped`, `potion` or `slain`. Gate checked **before** this line. |
| `reminder` | none | Repeats while an action gate is unmet. Needs a gate other than `pause`. |
| `reminder_seconds` | 30 | `1..=86400`. Requires `reminder`. |
| `sound` | none | `1..=18`: plays `client/assets/sfx/<n>.wav` to the listener alone, quieter with distance, when the line (not its reminder) is told. Replaces the legacy `#<n>#` text prefix. |

`slain` is only valid at Zoetje's practice-kill step. Placeholders per file:

| File | Placeholders |
| --- | --- |
| `quests.yaml` | `{player}`, `{npc}`; `{skill}` only for speakers whose quest teaches a skill |
| `zoetje.yaml` | `{name}`, `{weapon}` |

### `zoetje.yaml` keys

| Key | Rules |
| --- | --- |
| `weapons.harakim`, `weapons.templar`, `weapons.default` | Non-empty literal text (no placeholders) substituted for `{weapon}` by class. |
| `inventory_full` | Literal text sent when the flask cannot be given. |
| `fallback` | Literal text sent before the Aston fallback teleport. |
| `tutorial` | **Exactly eight** lines. Indices are saved on the character, so do not add, remove or reorder them. Every line needs `delay_seconds`; every gated line needs `reminder_seconds`; step 4 must be gated (flask delivery) and only step 7 waits for `slain`. A pause line (other than steps 4, 6 and 7, which move the player) is skipped when the player already cleared the next line's gate, e.g. step 3's equip how-to for an equipped player. |

### Anchors and aliases (`&name` / `*name`)

`&name` labels a YAML value; `*name` later reuses that exact value. The quest
trainers share their generic responses this way:

```yaml
- quest: 2 # Sirjan
  ready_to_complete: &ready
    - text: "That's just what I need, {player}. Hand it over and we can start your lesson."
  completed: &trained
    - text: "Welcome back, {player}. I've already taught you all I know about {skill}."
  wrong_item: &wrong
    - text: "That's not what I'm looking for, {player}. Ask me again if you need a reminder."

- quest: 3 # Inga
  ready_to_complete: *ready
  completed: *trained
  wrong_item: *wrong
```

| Anchor | Defined on | Reused for |
| --- | --- | --- |
| `&ready` | Sirjan `ready_to_complete` | Every later trainer's `ready_to_complete` |
| `&trained` | Sirjan `completed` | Every later trainer's `completed` |
| `&wrong` | Sirjan `wrong_item` | Every later trainer's `wrong_item` |
| `&tower` | NPC 1067 `introduction` | Tower greeters 1068–1071 |

Each trainer writes its own `introduction` and `completion`; only the generic
responses above are shared.

- An alias copies the **whole list**, including delays, gates and reminders.
- Placeholders are resolved per speaker, so a shared `{skill}` names each
  trainer's own skill. Validation also runs per speaker: an alias containing
  `{skill}` fails on a speaker that teaches no skill.
- An anchor must be defined **above** its first alias (`unknown anchor`
  otherwise) and only works within the same file. Keep anchor names unique.
- To customize one speaker, replace the alias with its own list. Editing an
  anchored value changes every speaker that aliases it.
- Merge keys (`<<: *name`) are **not** supported; they fail as an unknown
  field. Alias a whole event list or write the line out.

### Other YAML syntax used

| Syntax | Use |
| --- | --- |
| `# ...` | Comment, ignored by the parser. |
| `- key: ...` | List item; each quest/NPC entry and each dialogue line. |
| `"..."` | Quoted text. Prefer quotes when text contains `:`, `#`, or starts with `{`, `*`, `&`, `!`, `-` or `'`. |
| `>-` | Folded block: source lines join with spaces into one paragraph; no trailing newline. |
| `\|` | Literal block: keeps newlines. The 200-character split prefers newline boundaries. |

## Ambient NPC speech

[`npc_speech.yaml`](../../core/src/quests/npc_speech.yaml) holds what NPCs
without a quest say: greetings, combat cries and stop phrases. It covers the
bank Managers, Barkeepers and friendly Guards (shop, temple and city guards).
Every other NPC still speaks its legacy `Character.text` slots, which also stay
in the snapshot for covered templates; the YAML takes precedence over them.

```yaml
- npc: [114, 162, 296] # Barkeepers with a backroom
  introduction:
    - text: "May you pass the last gate, {player}. Sit and rest a while."
  barks: &barkeeper
    killed: "May Skua forgive thee, {target}."
    new_enemy: "You'll not rob this house, {target}!"
```

| Key | Replaces | Rules |
| --- | --- | --- |
| `npc` | — | One template ID or a list sharing the entry. Each template appears once in the file. |
| `introduction` | slot 2 greeting | Private lines with `{player}`/`{npc}`; only `pause` (no gates or line reminders). Quest speakers greet in `dialogue.yaml` instead. |
| `reminder` | — | Reply to a greeting during the same visit. Requires `introduction`. |
| `barks.killed` | slot 0 | Said aloud after the NPC kills an enemy. |
| `barks.new_enemy` | slot 1 | Said aloud when the NPC takes on an enemy. |
| `barks.dying` | slot 3 | Said aloud on death, with a `data[48]` percent chance. |
| `barks.calling_help` | slot 4 | Said aloud when the NPC shouts for help (`data[52]`). Keep "Alert" for the Black Stronghold path guards; players are told to wait for it. |
| `barks.answering_help` | slot 5 | Said aloud when answering a matching shout (`data[53]`). |
| `barks.intruder_warning` | slot 8 | Said aloud near a password-guarded post (`data[95] == 1`). |
| `stop.phrases`, `stop.reply` | slots 6, 7 | Saying exactly one phrase (any case) calls the NPC off its fight; it says `reply` aloud with `{player}`/`{npc}`. |
| `sacred_weapon_one`, `sacred_weapon_many` | hard-coded text | Warning from guards with `data[26] == 5` about carried sacred swords. It privately follows the guard's first sight greeting of a visit (or is said aloud after a legacy greeting). Every such guard must have these lines. |

Cries use `{npc}` and `{target}`, which names the victim, attacker or caller
depending on the cry; a cry needing a `{target}` is skipped without one. Cries
are single lines with no delays.

Ambient greetings fire wherever the NPC sees the player (legacy range, up to
about 14 tiles in full light), not within `TALK_RANGE`, still requiring
`data[37]` and both on the same side of a building wall. An NPC without
`data[37]` (the Temple of Skua guards other than the altar guard) greets only
when addressed, as before. The visit lasts while
the player stays within 32 tiles on that same side, so leaving the bank or
tavern and returning greets again; a look from afar does not end it. Spoken
greetings keep the 6-tile hearing range. Quest givers and the untracked
speakers in `dialogue.yaml` keep the talk range.

## Remaining work and limits

- No live overrides, publishing tool or reload endpoint (phase 4).
- Phase 5 has started with Managers, Barkeepers and friendly Guards. Other
  NPCs' ambient speech and combat cries, the shared keyword answers, removal of
  `Character.text`, snapshot migration and player-specific text remain.
- Content is split between shared Rust mechanics and server-only YAML, not
  one file per quest. No generated client-only catalog, general scripting,
  random response selection, arbitrary prerequisite graph or YAML reward code.
- Template-only gift exchanges and Labyrinth riddles keep their existing
  mechanics and item configuration. Scripted invitations do not replace
  the riddle engine, special drivers or keyword answers. Zoetje still owns
  persistent advancement, flask grants, room transfers and practice events.
- One journal quest per speaker. The existing 32-bit masks, delivery buffers
  and journal protocol are unchanged.

## Validation

The server refuses to start, logging the reason, when any of these fail:

1. **Before the world loads:** all three YAML files parse, use only known keys,
   and pass the structural rules in the [YAML reference](#yaml-reference) and
   [Ambient NPC speech](#ambient-npc-speech). No template greets in both
   `dialogue.yaml` and `npc_speech.yaml`.
2. **After the world loads (Valkey):** every scripted speaker's character
   template, every turn-in item and quest ingredient, Zoetje's flask item
   template and her practice enemy character template exist. All missing
   templates are listed in one error. Every `npc_speech.yaml` template exists,
   and every guard with `data[26] == 5` is listed there with sacred-weapon
   lines.

Ambient speech that can never play (for example `calling_help` on an NPC
without a `data[52]` shout code), and legacy text still spoken by a covered
template, only log a warning at startup; the server tests require none for the
seed world.

Journal and repeatable-quest compass coordinates are checked against the map
size by `cargo test -p core --lib quests::`; the server tests also run check 2
against `server/assets/world_seed.wsnap`. NPC *instances* are not checked: a
speaker whose template exists but who is dead or unspawned is not an error.

## Checks

```sh
cargo test -p core --lib quests::
cargo test -p client --lib quests::
cargo test -p server --bin server -- dialogue:: npc_speech:: driver::npc:: driver::special:: quest_completion:: newly_held_quest_item
cargo run -p server-utils --bin template-search -- --quest-items
./scripts/automation/basic_npc_speech.sh
```
