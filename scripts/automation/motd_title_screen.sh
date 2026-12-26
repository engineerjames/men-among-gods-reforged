#!/usr/bin/env bash
# motd_title_screen.sh — end-to-end UI test for the title-screen MOTD panel.
#
# Runs motd_title_screen.uiscript via perf_client.sh (Valkey + API in docker,
# native server, isolated client), answers each `AUTOMATION_STEP <name>` the
# script logs with the matching `set-motd` command, then asserts on the public
# API route, the client log, and the screenshots. Screenshots land in
# perf-runs/motd-<timestamp>/client-*/screens/.
#
# Usage: ./scripts/automation/motd_title_screen.sh [extra perf_client.sh options]
#   e.g. --skip-build, --skip-stack, --down-stack
#
# Requires a populated .env (incl. MAG_ADMIN_API_TOKEN) and a display.

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

OUT_ROOT="perf-runs/motd-$(date +%Y-%m-%d_%H-%M-%S)"
mkdir -p "${OUT_ROOT}"
cargo build -q -p server-utils --bin set-motd
SET_MOTD=(target/debug/set-motd --api https://127.0.0.1:5554)
API_MOTD_URL="https://127.0.0.1:5554/world/motd"

LONG_MOTD="${OUT_ROOT}/long_motd.txt"
{
    echo "# Patch Notes"
    for i in $(seq 1 30); do
        echo "- **Change ${i}**: {cyan}a fairly long line of release notes that has to wrap{/}"
    done
    echo "---"
    echo "{red}End of notes.{/}"
} > "${LONG_MOTD}"

./scripts/perf_client.sh --script scripts/automation/motd_title_screen.uiscript \
    --no-sample --out-dir "${OUT_ROOT}" "$@" &
RUNNER_PID=$!

client_log() { compgen -G "${OUT_ROOT}/client-*/client-data/mag_client.log" | head -1; }

step() {
    local name="$1"
    shift
    until [[ -n "$(client_log)" ]] && grep -q "AUTOMATION_STEP ${name}" "$(client_log)"; do
        kill -0 "${RUNNER_PID}" 2>/dev/null || { echo "ERROR: run ended before step '${name}'" >&2; exit 1; }
        sleep 1
    done
    echo "==> step ${name}: set-motd $*"
    "${SET_MOTD[@]}" "$@"
}

rc=0
fail() { echo "FAIL: $*" >&2; rc=1; }

step set_motd server/utils/scripts/motd_example.txt
curl -sk "${API_MOTD_URL}" | grep -q "Welcome to Men Among Gods" \
    || fail "/world/motd did not return the uploaded MOTD"
step set_long_motd "${LONG_MOTD}"
step clear_motd --clear
[[ "$(curl -sk "${API_MOTD_URL}")" == '{"motd":""}' ]] || fail "/world/motd not empty after --clear"

wait "${RUNNER_PID}" || rc=$?

RUN_DIR="$(dirname "$(dirname "$(client_log)")")"
grep -q "AUTOMATION_STEP done" "$(client_log)" || fail "uiscript did not finish"
[[ "$(ls "${RUN_DIR}/screens"/*.png 2>/dev/null | wc -l)" -ge 5 ]] || fail "missing screenshots"

echo "Screenshots: ${RUN_DIR}/screens"
[[ "${rc}" -eq 0 ]] && echo "PASS" || echo "FAIL (rc=${rc})"
exit "${rc}"
