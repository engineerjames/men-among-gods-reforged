//! Builds the public [`LiveStatus`] snapshot from in-memory game state.
//!
//! The snapshot applies the same visibility rules as the in-game `#who`
//! command for normal players ([`crate::god::God::user_who`]): invisible or
//! `NoWho` players are omitted entirely, and the area is withheld for gods
//! and purple-kindred characters.

use core::constants::{CharacterFlags, MAXCHARS, USE_ACTIVE};
use core::live_status_store::{CharacterRoles, LiveStatus, OnlinePlayer, WorldTime};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use server::valkey::{connection, store};

use crate::area;
use crate::game_state::GameState;

/// Shared latest-wins mailbox between the tick thread and the live-status
/// publisher thread.
struct PublisherState {
    /// Most recent snapshot waiting to be published (`None` when idle).
    pending: Option<LiveStatus>,
    /// Set once [`LiveStatusPublisher::shutdown`] is requested.
    shutdown: bool,
}

/// Dedicated background thread that publishes [`LiveStatus`] snapshots to
/// Valkey independently of bulk world persistence.
///
/// Using a latest-wins slot on its own thread ensures heavy character/map
/// saves can never head-of-line block or drop the live-status heartbeat, and
/// clean shutdown immediately deletes the live-status key.
pub struct LiveStatusPublisher {
    state: Arc<(Mutex<PublisherState>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl LiveStatusPublisher {
    /// Spawn the dedicated live-status publisher thread backed by Valkey.
    ///
    /// # Returns
    ///
    /// * A [`LiveStatusPublisher`] handle for publishing snapshots and shutting
    ///   down cleanly.
    ///
    /// # Panics
    ///
    /// * Panics if the OS thread cannot be spawned.
    pub fn spawn() -> Self {
        Self::spawn_with_hooks_inner(
            |con, status| {
                let Some(connection) = ensure_valkey_connection(con) else {
                    log::warn!("Live status publish skipped: Valkey unavailable");
                    return;
                };
                if let Err(err) = store::save_live_status(connection, status) {
                    log::error!("Live status publish failed: {err}");
                    *con = None;
                }
            },
            |con| {
                if let Some(connection) = ensure_valkey_connection(con)
                    && let Err(err) = store::clear_live_status(connection)
                {
                    log::warn!("Failed to clear live status key on shutdown: {err}");
                    *con = None;
                }
            },
        )
    }

    /// Spawn a publisher thread with injectable publish and clear callbacks
    /// (used directly by unit tests without a live Valkey instance).
    ///
    /// # Arguments
    ///
    /// * `on_publish` - Callback invoked for each coalesced snapshot.
    /// * `on_shutdown` - Callback invoked once right before the thread exits.
    ///
    /// # Returns
    ///
    /// * A [`LiveStatusPublisher`] driving the spawned worker thread.
    #[cfg(test)]
    pub(crate) fn spawn_with_hooks<S, P, C>(on_publish: P, on_shutdown: C) -> Self
    where
        S: Default + Send + 'static,
        P: FnMut(&mut S, &LiveStatus) + Send + 'static,
        C: FnMut(&mut S) + Send + 'static,
    {
        Self::spawn_with_hooks_inner(on_publish, on_shutdown)
    }

    fn spawn_with_hooks_inner<S, P, C>(mut on_publish: P, mut on_shutdown: C) -> Self
    where
        S: Default + Send + 'static,
        P: FnMut(&mut S, &LiveStatus) + Send + 'static,
        C: FnMut(&mut S) + Send + 'static,
    {
        let state = Arc::new((
            Mutex::new(PublisherState {
                pending: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let worker_state = Arc::clone(&state);

        let handle = thread::Builder::new()
            .name("live-status".into())
            .spawn(move || {
                let mut conn_state = S::default();
                let (lock, cvar) = &*worker_state;

                loop {
                    let next_status = {
                        let mut guard =
                            lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        while guard.pending.is_none() && !guard.shutdown {
                            guard = cvar
                                .wait(guard)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                        }
                        if guard.shutdown {
                            break;
                        }
                        guard.pending.take()
                    };

                    if let Some(status) = next_status {
                        on_publish(&mut conn_state, &status);
                    }
                }

                on_shutdown(&mut conn_state);
            })
            .expect("Failed to spawn live-status publisher thread");

        Self {
            state,
            handle: Some(handle),
        }
    }

    /// Enqueue a new [`LiveStatus`] snapshot without blocking on Valkey I/O.
    ///
    /// If a previous snapshot has not been written yet, it is replaced so the
    /// worker always publishes the freshest view.
    ///
    /// # Arguments
    ///
    /// * `status` - Snapshot to publish.
    pub fn publish(&self, status: LiveStatus) {
        let (lock, cvar) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.shutdown {
            return;
        }
        guard.pending = Some(status);
        cvar.notify_one();
    }

    /// Signal the publisher thread to stop, delete `game:live:status` from
    /// Valkey, and block until the thread exits.
    ///
    /// Safe to call multiple times.
    pub fn shutdown(&mut self) {
        {
            let (lock, cvar) = &*self.state;
            let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.shutdown = true;
            guard.pending = None;
            cvar.notify_one();
        }
        if let Some(handle) = self.handle.take()
            && let Err(err) = handle.join()
        {
            log::error!("Live status publisher thread panicked: {err:?}");
        }
    }
}

impl Drop for LiveStatusPublisher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Lazily connect to Valkey with a small bounded retry budget.
fn ensure_valkey_connection(con: &mut Option<redis::Connection>) -> Option<&mut redis::Connection> {
    if con.is_none() {
        for attempt in 1..=3 {
            match connection::connect() {
                Ok(c) => {
                    *con = Some(c);
                    break;
                }
                Err(err) => {
                    log::error!(
                        "Live status publisher: Valkey connect attempt {attempt}/3 failed: {err}"
                    );
                    if attempt < 3 {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        }
    }
    con.as_mut()
}

/// Build the live status snapshot for the current tick.
///
/// # Arguments
///
/// * `gs` - Active game state (read only).
///
/// # Returns
///
/// * A [`LiveStatus`] ready to be published to Valkey.
pub fn build(gs: &GameState) -> LiveStatus {
    let hidden = (CharacterFlags::Invisible | CharacterFlags::NoWho).bits();
    let online = (1..MAXCHARS)
        .map(|cn| &gs.characters[cn])
        .filter(|c| {
            c.used == USE_ACTIVE
                && c.flags & CharacterFlags::Player.bits() != 0
                && c.flags & hidden == 0
        })
        .map(|c| {
            let roles = CharacterRoles::from_flags(c.flags, c.kindred);
            let area = (!roles.god && !roles.purple)
                .then(|| area::get_area_m(i32::from(c.x), i32::from(c.y), false));
            OnlinePlayer {
                name: c.get_name().to_owned(),
                points: c.points_tot,
                rank: core::ranks::rank_name(c.points_tot.unsigned_abs()).to_owned(),
                area,
                roles,
            }
        })
        .collect();

    LiveStatus {
        published_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        uptime_ticks: gs.globals.uptime,
        players_online: gs.globals.players_online,
        max_online: gs.globals.max_online,
        time: WorldTime::from_global(&gs.globals),
        online,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::constants::USE_NONACTIVE;
    use core::traits::KIN_PURPLE;

    fn player(gs: &mut GameState, cn: usize, name: &str, flags: CharacterFlags) {
        let c = &mut gs.characters[cn];
        c.used = USE_ACTIVE;
        c.flags = (CharacterFlags::Player | flags).bits();
        c.set_name(name);
        c.x = 512;
        c.y = 512;
    }

    #[test]
    fn build_applies_who_visibility_rules() {
        crate::test_helpers::with_test_gs(|gs| {
            player(gs, 1, "Alice", CharacterFlags::empty());
            player(gs, 2, "Bob", CharacterFlags::Invisible);
            player(gs, 3, "Carol", CharacterFlags::NoWho);
            player(gs, 4, "Dave", CharacterFlags::God);
            player(gs, 5, "Eve", CharacterFlags::empty());
            gs.characters[5].kindred = KIN_PURPLE as i32;
            player(gs, 6, "Frank", CharacterFlags::empty());
            gs.characters[6].used = USE_NONACTIVE;
            // NPC: active but not a player.
            gs.characters[7].used = USE_ACTIVE;
            gs.characters[7].set_name("Guard");

            let status = build(gs);
            let names: Vec<&str> = status.online.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, ["Alice", "Dave", "Eve"]);
            assert!(status.online[0].area.is_some());
            assert!(status.online[1].roles.god && status.online[1].area.is_none());
            assert!(status.online[2].roles.purple && status.online[2].area.is_none());
            assert!(status.published_at > 0);
        });
    }

    #[test]
    fn publisher_publishes_and_clears_on_shutdown() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let published = Arc::new(Mutex::new(Vec::<LiveStatus>::new()));
        let cleared = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();

        let pub_clone = Arc::clone(&published);
        let clear_clone = Arc::clone(&cleared);
        let mut publisher = LiveStatusPublisher::spawn_with_hooks::<(), _, _>(
            move |(), status| {
                pub_clone.lock().unwrap().push(status.clone());
                let _ = tx.send(());
            },
            move |()| {
                clear_clone.store(true, Ordering::SeqCst);
            },
        );

        let snapshot = LiveStatus {
            players_online: 3,
            ..LiveStatus::default()
        };
        publisher.publish(snapshot.clone());
        rx.recv_timeout(Duration::from_secs(2))
            .expect("publisher should process snapshot promptly");

        assert_eq!(published.lock().unwrap().as_slice(), &[snapshot]);
        assert!(!cleared.load(Ordering::SeqCst));

        publisher.shutdown();
        assert!(cleared.load(Ordering::SeqCst));
        // Double shutdown is a safe no-op.
        publisher.shutdown();
    }
}
