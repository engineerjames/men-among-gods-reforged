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
//! * [`template_reload`], [`text_reload`], [`map_patch`], [`item_patch`],
//!   [`character_patch`] — pub/sub watchers that ingest live patches
//!   published to Valkey by the admin tooling.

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

/// Valkey watcher for live ban enforcement actions.
pub mod ban_action;

/// Valkey pub/sub watcher for character-template hot reloads.
pub mod character_patch;

/// Valkey pub/sub watcher for item-template hot reloads.
pub mod item_patch;

/// Valkey pub/sub watcher for static-map hot patches.
pub mod map_patch;

/// Valkey pub/sub watcher for template (item + character) reload requests.
pub mod template_reload;

/// Valkey watcher for externally managed text-data reload requests.
pub mod text_reload;

/// Valkey watcher for admin-issued world actions.
pub mod world_action;

/// Background worker for Valkey operations initiated by the game tick loop.
pub mod tick_worker;
