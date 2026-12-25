//! Server library crate — exposes modules needed by downstream utilities.
//!
//! The `server` crate is primarily a binary (the game server), but this
//! `lib.rs` exposes a small set of modules so that the `server-utils` crate
//! (template viewer, map viewer) can reuse Valkey connectivity and the
//! points-calculation logic without duplicating code.

/// Valkey integration: connection helper, persistence layer, snapshot I/O,
/// background saver, and pub/sub patch watchers.
///
/// See [`valkey`] for the full submodule layout. Common entry points:
/// [`valkey::connection::connect`], [`valkey::store::load_all`],
/// [`valkey::snapshot::WorldSnapshot`].
pub mod valkey;

/// Pure functions for calculating character experience points.
///
/// Provides [`points::calculate_points_tot`] for computing the total
/// experience a character template is worth, based on its attributes, HP,
/// endurance, mana, and skills.
pub mod points;
