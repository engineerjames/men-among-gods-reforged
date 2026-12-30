# Server performance harness

`scripts/perf_loadtest.sh` runs the whole "measure the server under load" loop in
one command, and `scripts/analyze_perf_log.py` turns the collected data into a
bottleneck report.

## What a run does

1. Brings up Valkey (and the account API when `--bootstrap api` is used) with
   `docker compose`, flushing Valkey cleanly by default so every run starts
   from a reproducible world (pass `--keep-world` to reuse existing state).
2. Generates host TLS certificates if `certs/` is empty.
3. Builds `server` + `world-snapshot` on the `profiling` cargo profile with
   `--features measure-time` (turning every `core::measure!` site into a timed
   entry in `server_perf.log`), and builds `mag-loadtest` on `release`.
4. Imports `world_seed.wsnap` into Valkey and, in the default `valkey`
   bootstrap mode, runs `world-snapshot seed-bots` to pre-provision end-game
   mortal bot characters, items, and accounts directly into Valkey across
   verified walkable town, dungeon, and wilderness anchors (no Argon2 wait, no
   API rate-limit wait, and no `MAG_GOD_PASSWORD` / `God` / `Invisible` flag
   contamination).
5. Starts the game server natively (which detects no NPCs on a fresh seed,
   rebuilds lighting, spawns all respawnable NPCs, and opens `127.0.0.1:5555`).
6. Runs `mag-loadtest` with realistic player personas (55% PvE Hunters doing
   dungeon combat, buffs/auras, offensive skills, and grave auto-looting; 20%
   Town Socializers; 15% Explorers; 10% Town Idlers; rare background `/who` and
   `/rank`).
7. Samples both `server` and `mag-loadtest` CPU/RSS throughout, and captures a
   macOS `sample` call-tree in a dedicated tail window so `sample`'s 1 kHz
   thread-suspension overhead is automatically excluded from the steady-state
   tick percentiles.
8. Stops the server with `SIGINT` so it flushes its logs, then analyses
   everything.

All artifacts land in `perf-runs/<timestamp>/`:

| File | Contents |
| --- | --- |
| `perf_report.md` | Human-readable bottleneck report |
| `perf_summary.json` | Machine-readable summary (tick health, net I/O, phases, resources) |
| `server-logs/server_perf.log` | Raw `measure!` timings, tick times, net I/O & I/O-worker batch times |
| `sample.txt` | macOS `sample` call-graph capture (tail window) |
| `server_resources.csv` | Server CPU % and RSS over time |
| `loadtest_resources.csv` | Load-test generator CPU % and RSS over time |
| `loadtest.log` | Client-side metrics |
| `run_meta.json` | Run parameters, steady-state window, and excluded `sample` window |

## Usage

```bash
# Default: 1,000 clients, 210s, clean world + Valkey pre-seeded bots
./scripts/perf_loadtest.sh

# 2,000-player run reusing already-built binaries
./scripts/perf_loadtest.sh --clients 2000 --duration 240 --skip-build

# Preserve existing Valkey state instead of wiping and re-seeding
./scripts/perf_loadtest.sh --clients 500 --duration 150 --skip-build --keep-world

# Exercise the full HTTPS account API bootstrap path instead of Valkey seeding
./scripts/perf_loadtest.sh --clients 300 --duration 420 --bootstrap api

# Re-analyse an existing run (e.g. after improving the analyzer)
./scripts/perf_loadtest.sh --analyze-only perf-runs/2026-12-30_10-37-56
```

Run `./scripts/perf_loadtest.sh --help` for the full option list.

## Prerequisites

* A populated `.env` at the repo root (`VALKEY_PASSWORD`, `API_JWT_SECRET`,
  `MAG_GOD_PASSWORD`).
* `docker`, `cargo`, `python3`. The macOS `sample` capture is optional.

## Reading the report

* **Tick health** — clean steady-state tick time and load vs. the 27.78 ms
  (36 TPS) budget, with the tail macOS `sample` window automatically excluded.
* **Network I/O** — reports both tick-thread handoff time and background `mio`
  I/O worker batch time.
* **Headroom** — busy time vs. wall time on the *tick thread*. Only the
  per-player view pass and tick compression are parallel (see `DESIGN.md`), so
  "100% of one core" still means the tick thread is saturated.
* **`player.getmap` / `player.change`** are summed per-player CPU totals across
  the rayon tick workers and can exceed 100% of tick-thread busy time;
  `player.send_normal_state_updates` is the wall-clock cost of the whole pass.
* **Sampled self time** — per-thread from `sample`, with `tick-worker-*`
  threads aggregated so `com.apple.main-thread`, `tick-workers`, `network-io`,
  and `player-logger` are all surfaced together.

## Caveats

* `measure-time` writes a line per instrumented site per tick. That logging is
  itself measurable overhead (a few percent), so treat absolute numbers as
  slightly pessimistic; the *relative* attribution is what matters.
* In `--bootstrap api` mode, all bots share one source IP and hit the API's
  30 req/s per-IP limiter plus Argon2 password hashing. Use the default
  `--bootstrap valkey` mode for fast, deterministic game-server profiling.
