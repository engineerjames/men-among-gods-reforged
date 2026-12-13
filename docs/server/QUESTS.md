# Quest and dialogue authoring

**Quests are not all item turn-ins, and some are repeatable.** Choose the
gameplay event and progress model first. Dialogue presents the result; saying
a line is not proof that a player earned a reward.

## Where to edit

| Change | Source |
| --- | --- |
| Journal steps, coordinates, ranks, item requirements, base skills, XP, ingredients | [Shared catalog](../../core/src/quests.rs) |
| NPC offers, reminders, hand-in responses, class-specific lesson text | [Quest dialogue](../../server/assets/dialogue/quests.yaml) |
| Tutorial lines, delays, gates and recovery messages | [Zoetje dialogue](../../server/assets/dialogue/zoetje.yaml) |
| Action and exploration completion hooks | [Server progress](../../server/src/quest_completion.rs) |
| Manual and automatic hand-ins | [NPC driver](../../server/src/driver/npc.rs) |
| Message delivery, conditions and encounter lifetime | [Dialogue engine](../../server/src/dialogue.rs) |
| Suggested, tracked and repeatable objectives | [Client projection](../../client/src/quests.rs) |

YAML is embedded, checked at server startup and never parsed in the tick loop.
Rebuild and restart the server after editing it. Changes to the shared journal
require rebuilding the client as well. No snapshot re-import, KeyDB reset or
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
delivery (default six seconds). A gate belongs to the line it blocks. A
successful action can advance immediately; otherwise its reminder starts
when due and repeats at the configured interval (default 30 seconds).
Ordinary gates are `pause`, `look`, `equipped` and `potion`; `slain` requires
Zoetje's practice kill callback. A gate controls speech, not item eligibility.

Journal speakers define `introduction`, `reminder`, `ready_to_complete`,
`completion`, `completed` and `wrong_item`. Dual trainers also define
`second_lesson`. The sequence named `reminder` is for a return visit or
explicit greeting, distinct from a waiting line's timed reminder. Untracked
speakers need only `introduction`. Use `{player}` and `{npc}`; trainers also
have `{skill}`. Zoetje uses `{name}` and `{weapon}` with her own class mapping.

Each player/speaker pair advances independently. Leaving interaction range
or logging out drops the transient conversation, not journal progress.
Quest speech is private. Long lines split at natural boundaries or at most
200 characters per message after substitution. Use separate lines for pacing.

## Remaining work and limits

- No live overrides, publishing tool or reload endpoint (phase 4).
- No removal of `Character.text`, snapshot migration or general migration of
  ambient speech, combat cries, keywords and player-specific text (phase 5).
- Content is split between shared Rust mechanics and server-only YAML, not
  one file per quest. No generated client-only catalog, general scripting,
  random response selection, arbitrary prerequisite graph or YAML reward code.
- Template-only gift exchanges and Labyrinth riddles keep their existing
  mechanics and item configuration. Scripted invitations do not replace
  the riddle engine, special drivers or keyword answers. Zoetje still owns
  persistent advancement, flask grants, room transfers and practice events.
- One journal quest per speaker. The existing 32-bit masks, delivery buffers
  and journal protocol are unchanged. Validation checks structure and bindings,
  not that every referenced item or coordinate exists in a custom live world.

## Checks

```sh
cargo test -p core --lib quests::
cargo test -p client --lib quests::
cargo test -p server --bin server -- dialogue:: driver::npc:: driver::special:: quest_completion:: newly_held_quest_item
cargo run -p server-utils --bin template-search -- --quest-items
```
