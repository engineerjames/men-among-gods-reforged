# Copilot Instructions for men-among-gods-reforged

## Big picture architecture
- This is a Rust workspace with seven crates: `core`, `server`, `server/utils`, `client`, `client/utils`, `api`, and `loadtest`.
- `core` is the shared protocol/types layer used by both `server` and `client`.
- `server` is the real-time game loop (target 36 TPS) and loads world data into memory. Persistence is via Valkey; the background saver thread writes data back on a rotating ~12 minute schedule for crash resilience.
- `api` is a separate Axum auth/account service backed by Valkey/Redis.
- `client` is an SDL2 app; account/character flows go through `api`, gameplay TCP goes to `server`.
- Read first for boundaries and flow: `docs/server/DESIGN.md`, `api/README.md`, `server/src/server.rs`, `client/src/account_api.rs`.

## Service boundaries and data flow
- API (`:5554`) stores account/character metadata in Valkey via keys like `account:*`, `character:*`.
- Server (`:5555`) loads gameplay state into memory from Valkey. A background saver thread writes data back on a rotating ~12 minute schedule for crash resilience.
- Integration bridge is login tickets: API writes one-time `game_login_ticket:{ticket}` keys; server consumes them atomically (`server/src/valkey/connection.rs`).
- Game server liveness: the server publishes `game:live:status` with a 60s TTL; the API's public `/world/*` routes (e.g. `GET /world/time`) return `503 server_offline` when it has expired. The client uses this for the pre-game server status (`account_api::check_server_status`).
- Character ownership/management is enforced in API routes; game world state persistence is via `server/src/valkey/store.rs`.

## Required runtime assumptions
- Server always uses Valkey (9.0+, `docker-compose.yml` service `valkey`) for persistence. No `MAG_STORAGE_BACKEND` env var is needed.
- The world map is stored as 64×64 chunk keys `game:map_chunk:{cx}:{cy}`; use the `core::map_store` chunk helpers (`chunk_location`, `gather_chunk`/`scatter_chunk`, `encode_map_chunk`/`decode_map_chunk`) rather than per-tile keys.
- Valkey mode: game data must be seeded first via `cargo run -p server --bin world-snapshot -- import --input server/assets/world_seed.wsnap`. The background saver runs one save job every ~2 minutes, rotating through six data slices, so each data type is written once per ~12 minute rotation (`server/src/valkey/background_saver.rs`).
- Key env vars:
  - `MAG_VALKEY_URL` (used by both API and server)
  - API: `API_JWT_SECRET` and `API_TLS_CERT`/`API_TLS_KEY` (API refuses to start without them; TLS is mandatory), `API_BIND_ADDR`, `API_PORT`
  - Server: `MAG_LOG_DIR`, `MAG_TICK_WORKERS` (per-player update worker threads, default = available CPUs - 1 capped at 8, `1` = serial)
  - Client: `MAG_SERVER_IP`, `MAG_BASE_URL`, `MAG_API_URL` (`client/src/hosts.rs`)

## Code patterns to preserve
- Networking split is intentional: `csend` for immediate control packets vs `xsend` for batched tick payloads (`compress_ticks` flow in `server/src/server.rs` and `docs/server/DESIGN.md`).
- API rate limiting is per client IP and Valkey-backed (`api/src/rate_limit.rs`): 30 req/sec on public routes, plus a `/login` lockout (10 failures in 15 min → 10 min lockout). Client helpers in `client/src/account_api.rs` retry 429s with a short backoff; preserve this behavior.
- Account passwords sent to API are Argon2 PHC strings produced client-side (deterministic salt from username), not plaintext (`client/src/account_api.rs`).

## Code quality standards

### Documentation strings
Every public function, struct, enum, trait, and constant **must** have a `///` doc comment. Non-trivial private functions should also be documented. Follow this format:

```rust
/// One-line summary of what this item does.
///
/// Optional extended description providing context, invariants, or
/// implementation notes.
///
/// # Arguments
///
/// * `param_name` - What this parameter represents.
/// * `other_param` - What this parameter represents.
///
/// # Returns
///
/// * Description of the return value or `Result` semantics.
///
/// # Panics (if applicable)
///
/// * Conditions under which this function panics.
```

- Include `# Arguments` whenever the function takes parameters.
- Include `# Returns` whenever the function returns a value (other than `()`).
- Include `# Panics` when the function can panic (e.g. `.unwrap()`, `.expect()`).
- Use backtick-wrapped parameter names in the arguments list: `` * `param` - ... ``.
- Reference from `client/src/gfx_cache.rs` for a working example.

### Unit tests
- Every module that contains testable logic **must** include a `#[cfg(test)] mod tests` block.
- Test encode/decode roundtrips, boundary conditions, default values, and error paths where possible.
- Tests that require external services (Valkey, network) should be skipped in the default `cargo test` run using `#[ignore]` or feature gates.
- Prefer small, focused tests with descriptive names (e.g. `encode_decode_roundtrip_item`, `double_shutdown_does_not_panic`).

## High-value files by area
- Tick loop and network batching: `server/src/server.rs`, `docs/server/DESIGN.md`
- Persistence and dirty-flag lifecycle: `server/src/game_state.rs`, `server/src/main.rs`, `server/src/valkey/mod.rs`
- Valkey game-data persistence: `server/src/valkey/store.rs`, `server/src/valkey/background_saver.rs`
- Auth/account routes and key schema assumptions: `api/src/routes.rs`, `api/src/pipelines.rs`, `api/README.md`
- Client state machine and scene management: `client/src/main.rs`, `client/src/network/mod.rs`
- Client text rendering (legacy bitmap + TrueType `TextEngine`): `client/src/font_cache.rs`
- Release packaging/CI: `.github/workflows/rust.yml`, `.github/workflows/release.yml`, `pipelines/README.md`
- World snapshot tool: `server/src/bin/world_snapshot.rs`, `server/src/valkey/snapshot.rs`