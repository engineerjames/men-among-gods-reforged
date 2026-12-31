#!/usr/bin/env bash
# perf_loadtest.sh — orchestrate an instrumented server performance run.
#
# What it does, end to end:
#   1. Brings up Valkey (plus the account API when `--bootstrap api` is used)
#      via docker compose, wiping Valkey cleanly by default (`--keep-world`
#      opts out).
#   2. Builds the game server + `world-snapshot` with `--features measure-time`
#      on the `profiling` cargo profile and `mag-loadtest` on `release`.
#   3. Imports `world_seed.wsnap` into Valkey and (in `valkey` bootstrap mode)
#      pre-seeds end-game mortal bot characters/accounts via
#      `world-snapshot seed-bots` so ramp-up takes seconds instead of minutes.
#   4. Starts the game server natively on the host so profilers can attach.
#   5. Runs `mag-loadtest` with the requested client count and duration.
#   6. Samples server and load-test process resources (CPU/RSS), then captures
#      a macOS `sample` call-tree profile in a dedicated tail window so `sample`
#      overhead never contaminates the primary steady-state tick percentiles.
#   7. Shuts the server down cleanly and runs `analyze_perf_log.py` over the
#      collected `server_perf.log` to produce a bottleneck report.
#
# Everything for a single run lands in `perf-runs/<timestamp>/`.
#
# Usage:
#   ./scripts/perf_loadtest.sh [options]
#
# Common examples:
#   ./scripts/perf_loadtest.sh
#   ./scripts/perf_loadtest.sh --clients 1000 --duration 210
#   ./scripts/perf_loadtest.sh --clients 2000 --duration 240 --skip-build
#   ./scripts/perf_loadtest.sh --clients 300 --bootstrap api --keep-world
#   ./scripts/perf_loadtest.sh --analyze-only perf-runs/2026-12-30_10-00-00
#
# Requirements:
#   - A populated `.env` at the repo root (VALKEY_PASSWORD, API_JWT_SECRET,
#     MAG_GOD_PASSWORD at minimum).
#   - docker + docker compose, cargo, python3.
#   - macOS `sample` is optional; the run continues without it.

set -euo pipefail

# ---------------------------------------------------------------------------
# Defaults
# ---------------------------------------------------------------------------

CLIENTS=1000
DURATION=210
RAMP_UP=""
LOGIN_STAGGER=""
SETTLE_SECS=20
SAMPLE_SECS=45
BOOTSTRAP_MODE="valkey"
BOT_PREFIX="loadtest"
BOT_CLASS="random"
BOT_SEX="male"
API_RPS=20
API_CONCURRENCY=16
CARGO_PROFILE="profiling"
OUT_ROOT="perf-runs"
LOADTEST_CONFIG="loadtest/loadtest.toml"
SKIP_BUILD=0
KEEP_STACK=1
SKIP_STACK=0
RESET_WORLD=1
RUN_SAMPLE=1
ANALYZE_ONLY=""

usage() {
    sed -n '2,36p' "$0" | sed 's/^# \{0,1\}//'
    cat <<'EOF'

Options:
  --clients N            Simulated bot clients                (default 1000)
  --duration SECS        Load-test wall-clock duration        (default 210)
  --ramp-up SECS         Loadtest connection ramp-up window   (default: auto)
  --login-stagger SECS   Seconds between successive logins    (default: 0 for valkey, 0.1 for api)
  --settle SECS          Settle time after ramp before steady
                         measurement opens                    (default 20)
  --sample-secs SECS     Length of the tail `sample` capture  (default 45)
  --bootstrap MODE       `valkey` (fast pre-seeded, default)
                         or `api` (full HTTPS API flow)
  --bot-prefix STR       Bot username prefix                  (default loadtest)
  --bot-class STR        Bot class: random|mercenary|templar|harakim (default random)
  --bot-sex STR          Bot sex: male|female                 (default male)
  --api-rps N            Account-API request starts/sec       (default 20, api mode)
  --api-concurrency N    Concurrent API requests              (default 16, api mode)
  --no-sample            Skip the macOS `sample` capture
  --profile NAME         Cargo profile for the server build   (default profiling)
  --config PATH          Loadtest TOML config                 (default loadtest/loadtest.toml)
  --out-dir DIR          Root directory for run artifacts     (default perf-runs)
  --skip-build           Reuse already-built server/loadtest binaries
  --skip-stack           Assume Valkey (and API in api mode) are already up
  --keep-world           Preserve existing Valkey world/bot data instead of
                         wiping and re-seeding before the run
  --reset-world          Wipe and re-seed Valkey before running (now the default)
  --down-stack           Run `docker compose down` when finished
  --analyze-only DIR     Skip the run; just re-analyze an existing run dir
  -h, --help             Show this help
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --clients)         CLIENTS="${2:?}";         shift 2 ;;
        --duration)        DURATION="${2:?}";        shift 2 ;;
        --ramp-up)         RAMP_UP="${2:?}";         shift 2 ;;
        --login-stagger)   LOGIN_STAGGER="${2:?}";   shift 2 ;;
        --settle)          SETTLE_SECS="${2:?}";     shift 2 ;;
        --sample-secs)     SAMPLE_SECS="${2:?}";     shift 2 ;;
        --bootstrap)       BOOTSTRAP_MODE="${2:?}";  shift 2 ;;
        --bot-prefix)      BOT_PREFIX="${2:?}";      shift 2 ;;
        --bot-class)       BOT_CLASS="${2:?}";       shift 2 ;;
        --bot-sex)         BOT_SEX="${2:?}";         shift 2 ;;
        --api-rps)         API_RPS="${2:?}";         shift 2 ;;
        --api-concurrency) API_CONCURRENCY="${2:?}"; shift 2 ;;
        --no-sample)       RUN_SAMPLE=0;             shift   ;;
        --profile)         CARGO_PROFILE="${2:?}";   shift 2 ;;
        --config)          LOADTEST_CONFIG="${2:?}"; shift 2 ;;
        --out-dir)         OUT_ROOT="${2:?}";        shift 2 ;;
        --skip-build)      SKIP_BUILD=1;             shift   ;;
        --skip-stack)      SKIP_STACK=1;             shift   ;;
        --keep-world)      RESET_WORLD=0;            shift   ;;
        --reset-world)     RESET_WORLD=1;            shift   ;;
        --down-stack)      KEEP_STACK=0;             shift   ;;
        --analyze-only)    ANALYZE_ONLY="${2:?}";    shift 2 ;;
        -h|--help)         usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage >&2; exit 1 ;;
    esac
done

case "${BOOTSTRAP_MODE}" in
    valkey|api) ;;
    *) echo "ERROR: --bootstrap must be 'valkey' or 'api' (got '${BOOTSTRAP_MODE}')" >&2; exit 1 ;;
esac

# Resolve mode-appropriate defaults for ramp-up and login stagger.
if [[ -z "${RAMP_UP}" ]]; then
    if [[ "${BOOTSTRAP_MODE}" == "valkey" ]]; then
        RAMP_UP="$(python3 -c "print(max(15, int(${CLIENTS} / 60)))")"
    else
        RAMP_UP="30"
    fi
fi
if [[ -z "${LOGIN_STAGGER}" ]]; then
    if [[ "${BOOTSTRAP_MODE}" == "valkey" ]]; then
        LOGIN_STAGGER="0"
    else
        LOGIN_STAGGER="0.1"
    fi
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${REPO_ROOT}"

ANALYZER="${SCRIPT_DIR}/analyze_perf_log.py"

# ---------------------------------------------------------------------------
# Analyze-only shortcut
# ---------------------------------------------------------------------------

if [[ -n "${ANALYZE_ONLY}" ]]; then
    exec python3 "${ANALYZER}" --run-dir "${ANALYZE_ONLY}"
fi

# ---------------------------------------------------------------------------
# Preflight
# ---------------------------------------------------------------------------

log() { printf '==> %s\n' "$*"; }
die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

command -v cargo   >/dev/null || die "cargo not found on PATH"
command -v python3 >/dev/null || die "python3 not found on PATH"
[[ -f "${LOADTEST_CONFIG}" ]] || die "loadtest config not found: ${LOADTEST_CONFIG}"

if [[ ! -f .env ]]; then
    die ".env not found at repo root. Copy .env.example to .env and fill it in."
fi

# Export every key in .env so cargo-run children inherit them.
set -a
# shellcheck disable=SC1091
source .env
set +a

: "${VALKEY_PASSWORD:?VALKEY_PASSWORD must be set in .env}"
: "${MAG_GOD_PASSWORD:?MAG_GOD_PASSWORD must be set in .env}"

export MAG_VALKEY_URL="${MAG_VALKEY_URL:-redis://:${VALKEY_PASSWORD}@127.0.0.1:5556/}"

# Each bot holds a persistent socket; raise the soft fd limit when we can.
if [[ "$(ulimit -Sn)" -lt 8192 ]]; then
    ulimit -Sn 8192 2>/dev/null || ulimit -Sn 4096 2>/dev/null \
        || log "WARNING: could not raise open-file limit above $(ulimit -Sn)"
fi

RUN_STAMP="$(date +%Y-%m-%d_%H-%M-%S)"
RUN_DIR="${OUT_ROOT%/}/${RUN_STAMP}"
SERVER_LOG_DIR="${RUN_DIR}/server-logs"
mkdir -p "${SERVER_LOG_DIR}"
RUN_DIR_ABS="$(cd "${RUN_DIR}" && pwd)"

log "Run directory: ${RUN_DIR}"

# ---------------------------------------------------------------------------
# Cleanup wiring
# ---------------------------------------------------------------------------

SERVER_PID=""
RESOURCE_SAMPLER_PID=""
LOADTEST_SAMPLER_PID=""
SAMPLE_PID=""

cleanup() {
    local exit_code=$?
    set +e
    for pid in "${RESOURCE_SAMPLER_PID}" "${LOADTEST_SAMPLER_PID}" "${SAMPLE_PID}"; do
        if [[ -n "${pid}" ]] && kill -0 "${pid}" 2>/dev/null; then
            kill "${pid}" 2>/dev/null
        fi
    done
    if [[ -n "${SERVER_PID}" ]] && kill -0 "${SERVER_PID}" 2>/dev/null; then
        log "Stopping game server (pid ${SERVER_PID})..."
        kill -INT "${SERVER_PID}" 2>/dev/null
        for _ in $(seq 1 120); do
            kill -0 "${SERVER_PID}" 2>/dev/null || break
            sleep 1
        done
        if kill -0 "${SERVER_PID}" 2>/dev/null; then
            log "Server did not exit gracefully; sending SIGKILL."
            kill -9 "${SERVER_PID}" 2>/dev/null
        fi
    fi
    if [[ "${KEEP_STACK}" -eq 0 && "${SKIP_STACK}" -eq 0 ]]; then
        log "Tearing down docker compose stack..."
        docker compose down >/dev/null 2>&1
    fi
    exit "${exit_code}"
}
trap cleanup EXIT INT TERM

# ---------------------------------------------------------------------------
# 1. Supporting stack (Valkey, plus account API when in `api` bootstrap mode)
# ---------------------------------------------------------------------------

if [[ "${SKIP_STACK}" -eq 0 ]]; then
    command -v docker >/dev/null || die "docker not found on PATH (use --skip-stack to bypass)"

    if [[ "${BOOTSTRAP_MODE}" == "api" ]]; then
        log "Starting Valkey + account API (docker compose)..."
        docker compose up -d --build --wait valkey api > "${RUN_DIR}/compose.log" 2>&1 \
            || { tail -30 "${RUN_DIR}/compose.log" >&2; die "docker compose failed to start valkey/api"; }
    else
        log "Starting Valkey (docker compose)..."
        docker compose up -d --wait valkey > "${RUN_DIR}/compose.log" 2>&1 \
            || { tail -30 "${RUN_DIR}/compose.log" >&2; die "docker compose failed to start valkey"; }
    fi
fi

if [[ "${RESET_WORLD}" -eq 1 ]]; then
    log "Flushing Valkey for a clean world (pass --keep-world to preserve state)..."
    docker compose exec -T valkey valkey-cli -p 5556 FLUSHALL >/dev/null 2>&1 \
        || die "Failed to FLUSHALL Valkey (is the valkey container running?)"
elif [[ "${BOOTSTRAP_MODE}" == "api" && "${SKIP_STACK}" -eq 0 ]]; then
    docker compose exec -T valkey sh -c \
        "valkey-cli -p 5556 --scan --pattern 'rate:public:*' | xargs -r valkey-cli -p 5556 del" \
        >/dev/null 2>&1 || true
fi

# ---------------------------------------------------------------------------
# 2. Host TLS certificates for the natively-run game server
# ---------------------------------------------------------------------------

if [[ ! -f certs/server.crt || ! -f certs/server.key ]]; then
    log "Generating host TLS certificates..."
    ./scripts/generate_certs.sh --out ./certs > "${RUN_DIR}/certgen.log" 2>&1 \
        || { tail -20 "${RUN_DIR}/certgen.log" >&2; die "certificate generation failed"; }
fi
export SERVER_TLS_CERT="${REPO_ROOT}/certs/server.crt"
export SERVER_TLS_KEY="${REPO_ROOT}/certs/server.key"

# ---------------------------------------------------------------------------
# 3. Build
# ---------------------------------------------------------------------------

SERVER_BIN="target/${CARGO_PROFILE}/server"
SNAPSHOT_BIN="target/${CARGO_PROFILE}/world-snapshot"
LOADTEST_BIN="target/release/mag-loadtest"

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
    log "Building server + world-snapshot (profile=${CARGO_PROFILE}, features=measure-time)..."
    cargo build --profile "${CARGO_PROFILE}" -p server --bins --features measure-time

    log "Building loadtest (profile=release)..."
    cargo build --release -p mag-loadtest
fi

[[ -x "${SERVER_BIN}" ]]   || die "server binary missing: ${SERVER_BIN} (drop --skip-build)"
[[ -x "${SNAPSHOT_BIN}" ]] || die "world-snapshot binary missing: ${SNAPSHOT_BIN}"
[[ -x "${LOADTEST_BIN}" ]] || die "loadtest binary missing: ${LOADTEST_BIN} (drop --skip-build)"

MEASURE_MARKERS="$(strings -a "${SERVER_BIN}" 2>/dev/null | grep -c 'measure-time' || true)"
if [[ "${MEASURE_MARKERS}" -eq 0 ]]; then
    die "${SERVER_BIN} was not built with --features measure-time"
fi

# ---------------------------------------------------------------------------
# 4. Seed the world (+ pre-provision end-game bots in `valkey` mode)
# ---------------------------------------------------------------------------

log "Importing world snapshot into Valkey..."
if [[ "${RESET_WORLD}" -eq 1 ]]; then
    "${SNAPSHOT_BIN}" import --force --input server/assets/world_seed.wsnap \
        > "${RUN_DIR}/world-seed.log" 2>&1 \
        || { tail -20 "${RUN_DIR}/world-seed.log" >&2; die "world seeding failed"; }
else
    "${SNAPSHOT_BIN}" import --skip-if-seeded --input server/assets/world_seed.wsnap \
        > "${RUN_DIR}/world-seed.log" 2>&1 \
        || { tail -20 "${RUN_DIR}/world-seed.log" >&2; die "world seeding failed"; }
fi

if [[ "${BOOTSTRAP_MODE}" == "valkey" ]]; then
    log "Pre-seeding ${CLIENTS} end-game mortal bots into Valkey..."
    "${SNAPSHOT_BIN}" seed-bots \
        --count "${CLIENTS}" \
        --prefix "${BOT_PREFIX}" \
        --class "${BOT_CLASS}" \
        --sex "${BOT_SEX}" \
        >> "${RUN_DIR}/world-seed.log" 2>&1 \
        || { tail -30 "${RUN_DIR}/world-seed.log" >&2; die "bot seeding failed"; }
    tail -3 "${RUN_DIR}/world-seed.log"
fi

# ---------------------------------------------------------------------------
# 5. Start the instrumented server
# ---------------------------------------------------------------------------

log "Starting instrumented game server..."
MAG_LOG_DIR="${RUN_DIR_ABS}/server-logs" \
    "${SERVER_BIN}" > "${RUN_DIR}/server.stdout.log" 2>&1 &
SERVER_PID=$!
log "Server pid: ${SERVER_PID}"

wait_for_port() {
    local host="$1" port="$2" tries="$3"
    for _ in $(seq 1 "${tries}"); do
        if (exec 3<>"/dev/tcp/${host}/${port}") 2>/dev/null; then
            exec 3<&- 3>&-
            return 0
        fi
        kill -0 "${SERVER_PID}" 2>/dev/null || return 1
        sleep 1
    done
    return 1
}

if ! wait_for_port 127.0.0.1 5555 180; then
    tail -40 "${RUN_DIR}/server.stdout.log" >&2
    die "game server did not start listening on 127.0.0.1:5555"
fi
log "Game server is listening on 127.0.0.1:5555"

# ---------------------------------------------------------------------------
# 6. Background samplers & tail `sample` scheduling
# ---------------------------------------------------------------------------

RESOURCE_CSV="${RUN_DIR}/server_resources.csv"
echo "epoch_utc,cpu_pct,rss_kb" > "${RESOURCE_CSV}"
(
    while kill -0 "${SERVER_PID}" 2>/dev/null; do
        line="$(ps -o %cpu=,rss= -p "${SERVER_PID}" 2>/dev/null | tr -s ' ' | sed 's/^ //;s/ /,/')"
        [[ -n "${line}" ]] && echo "$(date -u +%s),${line}" >> "${RESOURCE_CSV}"
        sleep 2
    done
) &
RESOURCE_SAMPLER_PID=$!

# Schedule macOS `sample` in a dedicated tail window (`DURATION - SAMPLE_SECS - 5`)
# so the preceding steady-state window has zero profiler-suspension overhead.
SAMPLE_DELAY="$(python3 -c "
ramp = max(${RAMP_UP}, ${CLIENTS} * ${LOGIN_STAGGER}) + ${SETTLE_SECS}
tail = max(ramp, ${DURATION} - ${SAMPLE_SECS} - 5)
print(int(tail))
")"

SAMPLE_META_FILE="${RUN_DIR_ABS}/.sample_window"
if [[ "${RUN_SAMPLE}" -eq 1 ]] && command -v sample >/dev/null && [[ "${SAMPLE_DELAY}" -lt "${DURATION}" ]]; then
    (
        sleep "${SAMPLE_DELAY}"
        kill -0 "${SERVER_PID}" 2>/dev/null || exit 0
        s_start="$(date -u +%s)"
        sample "${SERVER_PID}" "${SAMPLE_SECS}" -f "${RUN_DIR_ABS}/sample.txt" >/dev/null 2>&1 || true
        s_end="$(date -u +%s)"
        printf '%s,%s\n' "${s_start}" "${s_end}" > "${SAMPLE_META_FILE}"
    ) &
    SAMPLE_PID=$!
    log "Call-tree sample scheduled in tail window at T+${SAMPLE_DELAY}s for ${SAMPLE_SECS}s"
fi

# ---------------------------------------------------------------------------
# 7. Run the load test (and sample its CPU/RSS alongside the server)
# ---------------------------------------------------------------------------

LOADTEST_START_UTC="$(date -u +%s)"
log "Running load test: ${CLIENTS} clients, ${DURATION}s, ramp ${RAMP_UP}s, stagger ${LOGIN_STAGGER}s, bootstrap=${BOOTSTRAP_MODE}"

LOADTEST_CSV="${RUN_DIR}/loadtest_resources.csv"
echo "epoch_utc,cpu_pct,rss_kb" > "${LOADTEST_CSV}"

set +e
RUST_LOG="${RUST_LOG:-info}" "${LOADTEST_BIN}" \
    --config "${LOADTEST_CONFIG}" \
    --clients "${CLIENTS}" \
    --duration "${DURATION}" \
    --ramp-up "${RAMP_UP}" \
    --login-stagger "${LOGIN_STAGGER}" \
    --bootstrap "${BOOTSTRAP_MODE}" \
    --server-host 127.0.0.1 \
    --server-port 5555 \
    --api-url "https://127.0.0.1:5554" \
    --api-rps "${API_RPS}" \
    --api-concurrency "${API_CONCURRENCY}" \
    > >(tee "${RUN_DIR}/loadtest.log") 2>&1 &
LOADTEST_PID=$!

(
    while kill -0 "${LOADTEST_PID}" 2>/dev/null; do
        line="$(ps -o %cpu=,rss= -p "${LOADTEST_PID}" 2>/dev/null | tr -s ' ' | sed 's/^ //;s/ /,/')"
        [[ -n "${line}" ]] && echo "$(date -u +%s),${line}" >> "${LOADTEST_CSV}"
        sleep 2
    done
) &
LOADTEST_SAMPLER_PID=$!

wait "${LOADTEST_PID}"
LOADTEST_RC=$?
set -e
LOADTEST_END_UTC="$(date -u +%s)"

if [[ -n "${LOADTEST_SAMPLER_PID}" ]]; then
    kill "${LOADTEST_SAMPLER_PID}" 2>/dev/null || true
    LOADTEST_SAMPLER_PID=""
fi
if [[ -n "${SAMPLE_PID}" ]]; then
    if [[ "${LOADTEST_RC}" -ne 0 ]]; then
        kill "${SAMPLE_PID}" 2>/dev/null || true
    else
        wait "${SAMPLE_PID}" 2>/dev/null || true
    fi
    SAMPLE_PID=""
fi

log "Load test finished (exit ${LOADTEST_RC})"

# ---------------------------------------------------------------------------
# 8. Stop the server so it flushes its perf log
# ---------------------------------------------------------------------------

if [[ -n "${RESOURCE_SAMPLER_PID}" ]]; then
    kill "${RESOURCE_SAMPLER_PID}" 2>/dev/null || true
    RESOURCE_SAMPLER_PID=""
fi

log "Stopping game server..."
kill -INT "${SERVER_PID}" 2>/dev/null || true
for _ in $(seq 1 180); do
    kill -0 "${SERVER_PID}" 2>/dev/null || break
    sleep 1
done
if kill -0 "${SERVER_PID}" 2>/dev/null; then
    log "Server still running after 180s; forcing termination."
    kill -9 "${SERVER_PID}" 2>/dev/null || true
fi
SERVER_PID=""

# ---------------------------------------------------------------------------
# 9. Metadata + analysis
# ---------------------------------------------------------------------------

RAMP_COMPLETE_SECS="$(
    sed -n "s/^\[ *\([0-9]*\)\.[0-9]*s\] clients=${CLIENTS}\/.*/\1/p" \
        "${RUN_DIR}/loadtest.log" 2>/dev/null | head -1
)" || true

STEADY_DELAY_EST="$(python3 -c "print(int(max(${RAMP_UP}, ${CLIENTS} * ${LOGIN_STAGGER}) + ${SETTLE_SECS}))")"
if [[ -n "${RAMP_COMPLETE_SECS}" ]]; then
    log "All ${CLIENTS} clients were connected by T+${RAMP_COMPLETE_SECS}s"
    STEADY_START_UTC=$((LOADTEST_START_UTC + RAMP_COMPLETE_SECS + SETTLE_SECS))
else
    log "WARNING: never observed ${CLIENTS}/${CLIENTS} connected clients; \
using estimated ramp+settle of ${STEADY_DELAY_EST}s"
    STEADY_START_UTC=$((LOADTEST_START_UTC + STEADY_DELAY_EST))
fi

if [[ "${STEADY_START_UTC}" -ge "${LOADTEST_END_UTC}" ]]; then
    STEADY_START_UTC=$(( LOADTEST_END_UTC - (LOADTEST_END_UTC - LOADTEST_START_UTC) / 3 ))
fi

SAMPLE_START_JSON="null"
SAMPLE_END_JSON="null"
if [[ -f "${SAMPLE_META_FILE}" ]]; then
    IFS=, read -r s_start s_end < "${SAMPLE_META_FILE}"
    [[ -n "${s_start}" ]] && SAMPLE_START_JSON="${s_start}"
    [[ -n "${s_end}" ]] && SAMPLE_END_JSON="${s_end}"
    rm -f "${SAMPLE_META_FILE}"
fi

cat > "${RUN_DIR}/run_meta.json" <<EOF
{
  "run_stamp": "${RUN_STAMP}",
  "clients": ${CLIENTS},
  "duration_secs": ${DURATION},
  "ramp_up_secs": ${RAMP_UP},
  "login_stagger_secs": ${LOGIN_STAGGER},
  "settle_secs": ${SETTLE_SECS},
  "bootstrap_mode": "${BOOTSTRAP_MODE}",
  "reset_world": ${RESET_WORLD},
  "api_rps": ${API_RPS},
  "api_concurrency": ${API_CONCURRENCY},
  "cargo_profile": "${CARGO_PROFILE}",
  "loadtest_config": "${LOADTEST_CONFIG}",
  "loadtest_exit_code": ${LOADTEST_RC},
  "loadtest_start_utc": ${LOADTEST_START_UTC},
  "loadtest_end_utc": ${LOADTEST_END_UTC},
  "steady_start_utc": ${STEADY_START_UTC},
  "steady_end_utc": ${LOADTEST_END_UTC},
  "sample_start_utc": ${SAMPLE_START_JSON},
  "sample_end_utc": ${SAMPLE_END_JSON}
}
EOF

log "Analyzing collected perf data..."
python3 "${ANALYZER}" --run-dir "${RUN_DIR}"

log "Done. Artifacts in ${RUN_DIR}"
