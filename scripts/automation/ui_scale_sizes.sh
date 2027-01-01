#!/usr/bin/env bash
# ui_scale_sizes.sh — end-to-end UI test for the decoupled HUD rendering
# resolution (Settings → Display → UI Scale).
#
# Runs ui_scale_sizes.uiscript via perf_client.sh (Valkey + API in docker,
# native server, isolated client) and asserts that the HUD switched to the
# 1920x1080 UI viewport (50%) and back to 960x540 (100%), and that the
# shift+click trash done at 50% reached the server. Screenshots land in
# perf-runs/ui-scale-<timestamp>/client-*/screens/.
#
# Usage: ./scripts/automation/ui_scale_sizes.sh [extra perf_client.sh options]
#   e.g. --skip-build, --skip-stack, --skip-server, --down-stack
#
# Requires a populated .env and a display whose drawable size is at least
# 1920x1080 for the default window (e.g. Retina/HiDPI).

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

OUT_ROOT="perf-runs/ui-scale-$(date +%Y-%m-%d_%H-%M-%S)"

rc=0
./scripts/perf_client.sh --script scripts/automation/ui_scale_sizes.uiscript \
    --no-sample --out-dir "${OUT_ROOT}" "$@" || rc=$?

CLIENT_LOG="$(compgen -G "${OUT_ROOT}/client-*/client-data/mag_client.log" | head -1 || true)"
fail() { echo "FAIL: $*" >&2; rc=1; }
if [[ -z "${CLIENT_LOG}" ]]; then
    fail "no client log found under ${OUT_ROOT}"
else
    grep -q "AUTOMATION_STEP done" "${CLIENT_LOG}" || fail "uiscript did not finish"
    grep -q "UI viewport 960x540 -> 1920x1080" "${CLIENT_LOG}" || fail "UI never switched to 50% (1920x1080)"
    grep -q "UI viewport 1920x1080 -> 960x540" "${CLIENT_LOG}" || fail "UI never switched back to 100% (960x540)"
    grep -q "AUTOMATION_CHAT You destroyed the" "${CLIENT_LOG}" || fail "trash click at 50% never reached the server"
    echo "Screenshots: $(dirname "$(dirname "${CLIENT_LOG}")")/screens"
fi

[[ "${rc}" -eq 0 ]] && echo "PASS" || echo "FAIL (rc=${rc})"
exit "${rc}"
