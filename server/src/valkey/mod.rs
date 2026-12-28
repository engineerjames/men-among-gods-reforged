//! Valkey integration for the server.
//!
//! Consolidates everything that talks to the Valkey/Redis instance backing
//! the game world:
//!
//! * [`connection`] — synchronous client connection helper.
//! * [`store`] — load/save functions for every persisted entity type.
//! * [`snapshot`] — portable, versioned `.wsnap` world-snapshot format.
//! * [`background_saver`] — rotating saver thread that flushes dirty
//!   game data back to Valkey on the ~12 minute schedule documented in
//!   `docs/server/DESIGN.md`.
//! * [`admin_watcher`] — unified background watcher that polls Valkey for
//!   admin reloads, live patches, world actions, and live ban actions.
//! * [`tick_worker`] — background worker for latency-sensitive Valkey
//!   operations initiated by the game tick loop (logins, metadata sync,
//!   ban writes, and admin status writes).

/// Synchronous Valkey/Redis connection helper.
pub mod connection;

/// Load and save functions for every persisted game-data entity type.
pub mod store;

/// Portable, versioned world-snapshot format (`.wsnap`).
pub mod snapshot;

/// Background saver thread that flushes dirty data to Valkey on a rotating
/// schedule for crash resilience.
pub mod background_saver;

/// Durable ban lookup helpers.
pub mod ban;

/// Unified Valkey watcher for admin reloads, live patches, and actions.
pub mod admin_watcher;

/// Background worker for Valkey operations initiated by the game tick loop.
pub mod tick_worker;
