#!/usr/bin/env bash
# god_commands.sh — end-to-end UI test for god commands with partial-name targets.
#
# Runs god_commands.uiscript via perf_client.sh (Valkey + API in docker, native
# server, isolated client): a new character says the god password, goes to
# 512 512 and walks through most god commands by partial name, including bad
# inputs. Afterwards this asserts on the chat replies the client echoed to its
# log (`AUTOMATION_CHAT <line>`) and prints PASS/FAIL per expectation.
#
# Usage: ./scripts/automation/god_commands.sh [extra perf_client.sh options]
#   e.g. --skip-build, --skip-stack, --skip-server, --down-stack
#
# Requires a populated .env (incl. MAG_GOD_PASSWORD) and a display.
# Screenshots: perf-runs/god-<timestamp>/client-*/screens/

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

OUT_ROOT="perf-runs/god-$(date +%Y-%m-%d_%H-%M-%S)"

# Consonant-only names pass the API's letters-only rule and avoid banned words.
SUFFIX="$(head -c 2048 /dev/urandom | LC_ALL=C tr -dc 'bcdfghjklmnpqrstvwxz' | head -c 8 || true)"
CHARACTER="Gt${SUFFIX}"
# A lowercase substring from the middle of the name exercises non-prefix matching.
export MAG_AUTO_CHAR_PARTIAL="${SUFFIX:1:5}"

echo "==> Character ${CHARACTER}, partial name '${MAG_AUTO_CHAR_PARTIAL}'"

rc=0
./scripts/perf_client.sh --script scripts/automation/god_commands.uiscript \
    --character "${CHARACTER}" --no-sample --out-dir "${OUT_ROOT}" "$@" || rc=$?

CLIENT_LOG="$(compgen -G "${OUT_ROOT}/client-*/client-data/mag_client.log" | head -1 || true)"
[[ -n "${CLIENT_LOG}" ]] || { echo "FAIL: no client log under ${OUT_ROOT}" >&2; exit 1; }
RUN_DIR="$(dirname "$(dirname "${CLIENT_LOG}")")"
CHAT="${RUN_DIR}/chat.log"
grep -F 'AUTOMATION_CHAT ' "${CLIENT_LOG}" | sed 's/.*AUTOMATION_CHAT //' > "${CHAT}" || true

passed=0
failed=0
expect() {
    local what="$1" needle="$2"
    if grep -qF -- "${needle}" "${CHAT}"; then
        passed=$((passed + 1))
    else
        failed=$((failed + 1))
        echo "FAIL: ${what} — expected chat line containing: ${needle}" >&2
    fi
}
expect_count() {
    local what="$1" needle="$2" min="$3" n
    n="$(grep -cF -- "${needle}" "${CHAT}" || true)"
    if [[ "${n}" -ge "${min}" ]]; then
        passed=$((passed + 1))
    else
        failed=$((failed + 1))
        echo "FAIL: ${what} — expected >= ${min} lines containing '${needle}', got ${n}" >&2
    fi
}

P="${MAG_AUTO_CHAR_PARTIAL}"

# Mortals are refused, then the password grants god powers.
expect "mortal /summon rejected"     "Unknown command #summon"
expect "mortal /send rejected"       "Unknown command #send"
expect "mortal /info rejected"       "Unknown command #info"
expect "mortal /goto rejected"       "Unknown command #goto"
expect "god password accepted"      "Yes, Sire, I recognise you!"
expect_count "goto teleports"       "You teleported to (" 3

# Lookups by partial name and their failure modes.
expect "unknown name"                "No such character: 'zzqx'."
expect "one-letter name rejected"    "No such character: 's'."
expect "player-only rejects NPC"     "No such player: 'sandr'."
expect "NPC-only rejects player"     "No such NPC: '${P}'."
expect "missing target"              "You must specify a character (name or id)."
expect "npclist"                     "templates by that name"
expect "tinfo"                       "Template Info: ID=11"
expect "unknown command"             "Unknown command #qqqqqqq"
expect "goto off-map"                "GOTO failed."

# Summon / send, including the invisible non-god regression.
expect_count "summon Sandra (visible + invisible)" "Sandra was summoned." 2
expect "summon without target"       "summon whom?"
expect "cannot summon self"          "You can't summon yourself!"
expect "send Sandra"                 "Sandra teleported to ("

# Flag toggles: on and off again, on an NPC and on self.
expect_count "flags added to Sandra"     "to character 'Sandra'" 15
expect_count "flags removed from Sandra" "from character Sandra" 15
expect_count "flags toggled on self"     "to character '${CHARACTER}'" 2

# Stats and discipline by partial name.
expect "raise self"                  "You receive 1000 experience points."
expect "lower self"                  "You lose 400 experience points."
expect "ggold self"                  "Gave 1050 silver to character ${CHARACTER}"
expect "raise bad amount"            "Invalid raise value: abc"
expect "lower bad amount"            "Invalid lower value: lots"
expect "luck self"                   "Set luck of character ${CHARACTER} to"
expect "skill self"                  "for character ${CHARACTER}"
expect "slap self"                   "Slapped character ${CHARACTER} for"
expect "shutup on"                   "Added shutup to character ${CHARACTER}"
expect "shutup off"                  "Removed shutup from character ${CHARACTER}"
expect "mark self"                   "Marked ${CHARACTER} with \"automated god test\""
expect "save self"                   "Saving character ${CHARACTER}"

# NPC control.
expect "force Sandra"                "Sandra was forced."
expect "force without text"          "#FORCE Sandra to what?"
expect "thrall a thief"              "Thief was enthralled."
expect "thrall without target"       "enthrall whom?"

# Items and weather.
expect "create item"                 "Created one Healing Potion."
expect "create item 0"               "No such item."
expect "create bad template"         "Bad item number: 999999."
expect "give with empty cursor"      "You have nothing under your mouse cursor!"
expect "weather bad kind"            "Unknown weather kind 'blizzardx'."
expect "weather bad target"          "No such player: 'zzqx'."

grep -q "AUTOMATION_STEP done" "${CLIENT_LOG}" || { failed=$((failed + 1)); echo "FAIL: uiscript did not finish" >&2; }
shots="$(find "${RUN_DIR}/screens" -name '*.png' | wc -l | tr -d ' ')"
[[ "${shots}" -ge 40 ]] || { failed=$((failed + 1)); echo "FAIL: only ${shots} screenshots" >&2; }

echo "Chat transcript: ${CHAT}"
echo "Screenshots:     ${RUN_DIR}/screens (${shots})"
echo "Expectations:    ${passed} passed, ${failed} failed"
if [[ "${rc}" -eq 0 && "${failed}" -eq 0 ]]; then
    echo "PASS"
else
    echo "FAIL (perf_client rc=${rc})"
    exit 1
fi
