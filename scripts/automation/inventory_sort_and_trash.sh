#!/usr/bin/env bash
# inventory_sort_and_trash.sh — end-to-end UI test for the inventory Sort
# button and shift+click trash can.
#
# Runs inventory_sort_and_trash.uiscript via perf_client.sh (Valkey + API in
# docker, native server, isolated client) and asserts the server confirmed the
# destroyed item. Screenshots land in perf-runs/inventory-<timestamp>/client-*/screens/.
#
# Usage: ./scripts/automation/inventory_sort_and_trash.sh [extra perf_client.sh options]
#   e.g. --skip-build, --skip-stack, --skip-server, --down-stack
#
# Requires a populated .env and a display.

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

OUT_ROOT="perf-runs/inventory-$(date +%Y-%m-%d_%H-%M-%S)"

rc=0
./scripts/perf_client.sh --script scripts/automation/inventory_sort_and_trash.uiscript \
    --no-sample --out-dir "${OUT_ROOT}" "$@" || rc=$?

CLIENT_LOG="$(compgen -G "${OUT_ROOT}/client-*/client-data/mag_client.log" | head -1 || true)"
fail() { echo "FAIL: $*" >&2; rc=1; }
if [[ -z "${CLIENT_LOG}" ]]; then
    fail "no client log found under ${OUT_ROOT}"
else
    grep -q "AUTOMATION_STEP done" "${CLIENT_LOG}" || fail "uiscript did not finish"
    grep -q "AUTOMATION_CHAT You destroyed the" "${CLIENT_LOG}" || fail "server never confirmed the destroyed item"
    echo "Screenshots: $(dirname "$(dirname "${CLIENT_LOG}")")/screens"
fi

[[ "${rc}" -eq 0 ]] && echo "PASS" || echo "FAIL (rc=${rc})"
exit "${rc}"
