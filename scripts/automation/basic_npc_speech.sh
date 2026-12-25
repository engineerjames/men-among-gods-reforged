#!/usr/bin/env bash
# basic_npc_speech.sh — end-to-end UI test for ambient NPC speech.
#
# Runs basic_npc_speech.uiscript via perf_client.sh (Valkey + API in docker,
# native server, isolated client): a new god character visits bank Managers,
# Barkeepers and Guards. Afterwards this asserts on the chat lines the
# client echoed to its log (`AUTOMATION_CHAT <line>`): each greeting comes from
# core/src/quests/npc_speech.yaml as a private tell, the legacy public greetings
# are gone, and stop phrases are answered from the YAML.
#
# Usage: ./scripts/automation/basic_npc_speech.sh [extra perf_client.sh options]
#   e.g. --skip-build, --skip-stack, --skip-server, --down-stack
#
# Requires a populated .env (incl. MAG_GOD_PASSWORD) and a display.
# Screenshots: perf-runs/npc-speech-<timestamp>/client-*/screens/

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

OUT_ROOT="perf-runs/npc-speech-$(date +%Y-%m-%d_%H-%M-%S)"

# Consonant-only names pass the API's letters-only rule and avoid banned words.
SUFFIX="$(head -c 2048 /dev/urandom | LC_ALL=C tr -dc 'bcdfghjklmnpqrstvwxz' | head -c 8 || true)"
CHARACTER="Sp${SUFFIX}"

echo "==> Character ${CHARACTER}"

rc=0
./scripts/perf_client.sh --script scripts/automation/basic_npc_speech.uiscript \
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
expect_absent() {
    local what="$1" needle="$2"
    if grep -qF -- "${needle}" "${CHAT}"; then
        failed=$((failed + 1))
        echo "FAIL: ${what} — unexpected chat line containing: ${needle}" >&2
    else
        passed=$((passed + 1))
    fi
}

expect "god password accepted"        "Yes, Sire, I recognise you!"

# Temple of Skua: the altar guard greets once with its chime; the others stay
# silent on sight (they answer only when addressed).
expect "temple altar guard greets"    "Guard tells you: \"Mayest thou pass the last gate, ${CHARACTER}.\""
temple_greetings="$(grep -cF "Mayest thou pass the last gate" "${CHAT}" || true)"
if [[ "${temple_greetings}" -eq 1 ]]; then
    passed=$((passed + 1))
else
    failed=$((failed + 1))
    echo "FAIL: expected exactly 1 temple guard greeting, got ${temple_greetings}" >&2
fi
if grep -qF "PlaySound: nr=15 " "${CLIENT_LOG}"; then
    passed=$((passed + 1))
else
    failed=$((failed + 1))
    echo "FAIL: temple guard greeting did not play 15.wav" >&2
fi

# Private YAML greetings on sight.
expect "bank manager greets"          "Manager tells you: \"Welcome to the First Bank of Aston, ${CHARACTER}."
expect "Aston barkeeper greets"       "Barkeeper tells you: \"Welcome to the tavern, ${CHARACTER}."
expect "path cityguard greets"        "Cityguard tells you: \"Be careful here, ${CHARACTER}."
expect "small branch manager greets"  "Manager tells you: \"Welcome to this small branch"
expect "Mages of Time barkeeper greets" "Barkeeper tells you: \"The Mages of Time wander these parts"

# Stop phrases answer aloud from the YAML.
expect "bank stop phrase"             "Manager: \"Welcome to this small branch of the First Bank of Aston. Have a peachy day.\""
expect "mages stop phrase"            "Barkeeper: \"The Mages of Time are said to bend time and space"

# Legacy public greetings no longer play for covered templates.
expect_absent "legacy bank greeting"     "Use #deposit, #withdraw, #balance and #depot."
expect_absent "legacy tavern greeting"   "Enter the room to the right to leave the game"
expect_absent "legacy guard greeting"    "There are monsters on this path!"

grep -q "AUTOMATION_STEP done" "${CLIENT_LOG}" || { failed=$((failed + 1)); echo "FAIL: uiscript did not finish" >&2; }
shots="$(find "${RUN_DIR}/screens" -name '*.png' | wc -l | tr -d ' ')"
[[ "${shots}" -ge 6 ]] || { failed=$((failed + 1)); echo "FAIL: only ${shots} screenshots" >&2; }

echo "Chat transcript: ${CHAT}"
echo "Screenshots:     ${RUN_DIR}/screens (${shots})"
echo "Expectations:    ${passed} passed, ${failed} failed"
if [[ "${rc}" -eq 0 && "${failed}" -eq 0 ]]; then
    echo "PASS"
else
    echo "FAIL (perf_client rc=${rc})"
    exit 1
fi
