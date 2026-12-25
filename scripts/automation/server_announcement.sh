#!/usr/bin/env bash
# server_announcement.sh — end-to-end UI test for admin shutdown/restart/announce.
#
# Runs server_announcement.uiscript via perf_client.sh (Valkey + API in docker,
# native server, isolated client), answers each `AUTOMATION_STEP <name>` the
# script logs with the matching `mag-admin --auto server ...` command, then
# asserts on the client/server logs. Screenshots land in
# perf-runs/announce-<timestamp>/client-*/screens/.
#
# Usage: ./scripts/automation/server_announcement.sh [extra perf_client.sh options]
#   e.g. --skip-build, --skip-stack, --down-stack
#
# Requires a populated .env (incl. MAG_ADMIN_API_TOKEN) and a display.

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

OUT_ROOT="perf-runs/announce-$(date +%Y-%m-%d_%H-%M-%S)"
cargo build -q -p server-utils --bin mag-admin
ADMIN=(target/debug/mag-admin --auto --quiet)

./scripts/perf_client.sh --script scripts/automation/server_announcement.uiscript \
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
    echo "==> step ${name}: mag-admin $*"
    "${ADMIN[@]}" "$@"
}

step restart server restart --in 10m -m "Patch rollout. Expected downtime about 15 minutes." --wait
step cancel server cancel --wait
step announce server announce "Double XP this weekend! See the forums for details." --wait
step shutdown server shutdown --in 15s -m "Maintenance. Back in about 30 minutes." --wait

rc=0
wait "${RUNNER_PID}" || rc=$?

RUN_DIR="$(dirname "$(dirname "$(client_log)")")"
fail() { echo "FAIL: $*" >&2; rc=1; }
for kind in Restart Cancelled Notice Shutdown; do
    grep -q "Server announcement (${kind}" "$(client_log)" || fail "client never received ${kind} popup"
done
grep -q "AUTOMATION_STEP done" "$(client_log)" || fail "uiscript did not finish"
grep -rq "Scheduled shutdown countdown expired" "${RUN_DIR}/server-logs" "${RUN_DIR}/server.stdout.log" \
    || fail "server did not shut down on schedule"
[[ "$(ls "${RUN_DIR}/screens"/*.png 2>/dev/null | wc -l)" -ge 7 ]] || fail "missing screenshots"

echo "Screenshots: ${RUN_DIR}/screens"
[[ "${rc}" -eq 0 ]] && echo "PASS" || echo "FAIL (rc=${rc})"
exit "${rc}"
