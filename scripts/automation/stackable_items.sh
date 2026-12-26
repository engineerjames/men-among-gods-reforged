#!/usr/bin/env bash
# stackable_items.sh — end-to-end UI test for stackable items.
#
# Runs stackable_items.uiscript via perf_client.sh (KeyDB + API in docker,
# native server, isolated client): a new god character creates a stack of
# Healing Potions, then looks at, splits, merges and uses it from the
# inventory. Afterwards this asserts on the chat replies the client echoed to
# its log (`AUTOMATION_CHAT <line>`) and prints PASS/FAIL per expectation.
#
# Usage: ./scripts/automation/stackable_items.sh [extra perf_client.sh options]
#   e.g. --skip-build, --skip-stack, --skip-server, --down-stack
#
# Requires a populated .env (incl. MAG_GOD_PASSWORD), a display, and a KeyDB
# seeded from a world_seed.wsnap with stackable templates (or
# `template-sync --items` after server/utils/scripts/stackable_items.sh).
# Screenshots: perf-runs/stack-<timestamp>/client-*/screens/

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

OUT_ROOT="perf-runs/stack-$(date +%Y-%m-%d_%H-%M-%S)"

# Consonant-only names pass the API's letters-only rule and avoid banned words.
SUFFIX="$(head -c 2048 /dev/urandom | LC_ALL=C tr -dc 'bcdfghjklmnpqrstvwxz' | head -c 8 || true)"
CHARACTER="St${SUFFIX}"
echo "==> Character ${CHARACTER}"

rc=0
./scripts/perf_client.sh --script scripts/automation/stackable_items.uiscript \
    --character "${CHARACTER}" --no-sample --out-dir "${OUT_ROOT}" "$@" || rc=$?

CLIENT_LOG="$(compgen -G "${OUT_ROOT}/client-*/client-data/mag_client.log" | head -1 || true)"
[[ -n "${CLIENT_LOG}" ]] || { echo "FAIL: no client log under ${OUT_ROOT}" >&2; exit 1; }
RUN_DIR="$(dirname "$(dirname "${CLIENT_LOG}")")"
CHAT="${RUN_DIR}/chat.log"
grep -F 'AUTOMATION_CHAT ' "${CLIENT_LOG}" | sed 's/.*AUTOMATION_CHAT //' > "${CHAT}" || true

passed=0
failed=0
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

expect_count "god password accepted"  "Yes, Sire, I recognise you!" 1
expect_count "potions created"        "Created one Healing Potion." 4
expect_count "mana potion created"    "Created one Mana Potion." 1
expect_count "look shows stack of 4"  "There are 4 in this stack (at most 10)." 1
# Split half of 4 -> two stacks of 2 (looked at once after the split, once after using one).
expect_count "look shows stacks of 2" "There are 2 in this stack (at most 10)." 2
# Drinking one from a stack leaves the empty flask (template 100) in a free cell.
expect_count "flask left over"        "Temp=100," 1

grep -q "AUTOMATION_STEP done" "${CLIENT_LOG}" || { failed=$((failed + 1)); echo "FAIL: uiscript did not finish" >&2; }

echo "Chat transcript: ${CHAT}"
echo "Screenshots:     ${RUN_DIR}/screens"
echo "Expectations:    ${passed} passed, ${failed} failed"
if [[ "${rc}" -eq 0 && "${failed}" -eq 0 ]]; then
    echo "PASS"
else
    echo "FAIL (perf_client rc=${rc})"
    exit 1
fi
