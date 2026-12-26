//! Background polling of the game server's live status for the pre-game screens.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::cert_trust::FingerprintMismatch;

/// How often the status is re-checked while the API URL stays the same.
const REFRESH_INTERVAL: Duration = Duration::from_secs(30);

/// Result of a single game server status check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerLiveStatus {
    /// The API reports the game server as live.
    Live,
    /// The API or game server is unreachable or reports the server offline.
    Down,
    /// The API presented a certificate whose fingerprint differs from the
    /// trusted one, so its status is unknown until the user decides.
    CertMismatch(FingerprintMismatch),
}

/// Tracks whether the game server behind an API base URL is live.
///
/// Checks run on a background thread so the UI never blocks on HTTP.
pub struct ServerStatus {
    /// API base URL the current status belongs to.
    base_url: String,
    /// Last known status; `None` until the first check for `base_url` finishes.
    status: Option<ServerLiveStatus>,
    /// Receiver for the in-flight check, if any.
    pending: Option<Receiver<ServerLiveStatus>>,
    /// Earliest time the next check may start.
    next_check: Instant,
}

impl Default for ServerStatus {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerStatus {
    /// Creates a tracker that will check on its first [`ServerStatus::update`].
    ///
    /// # Returns
    ///
    /// * A tracker with unknown status.
    pub fn new() -> Self {
        Self {
            base_url: String::new(),
            status: None,
            pending: None,
            next_check: Instant::now(),
        }
    }

    /// Returns the last known status.
    ///
    /// # Returns
    ///
    /// * `None` while the first check for the current URL is running,
    ///   otherwise the result of the latest check.
    pub fn status(&self) -> Option<&ServerLiveStatus> {
        self.status.as_ref()
    }

    /// Discards the current status and checks again on the next
    /// [`ServerStatus::update`] (e.g. after trusting a new certificate).
    pub fn recheck(&mut self) {
        self.status = None;
        self.pending = None;
        self.next_check = Instant::now();
    }

    /// Collects a finished check and starts a new one when `base_url` changed
    /// or the refresh interval elapsed.
    ///
    /// # Arguments
    ///
    /// * `base_url` - API base URL that should be checked.
    /// * `check` - Blocking check run on a background thread.
    pub fn update(&mut self, base_url: &str, check: fn(&str) -> ServerLiveStatus) {
        if base_url != self.base_url {
            self.base_url = base_url.to_owned();
            self.status = None;
            // Abandon any check for the previous URL; its send just fails.
            self.pending = None;
            self.next_check = Instant::now();
        }

        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(status) => self.status = Some(status),
                Err(TryRecvError::Disconnected) => self.status = Some(ServerLiveStatus::Down),
                Err(TryRecvError::Empty) => return,
            }
            self.pending = None;
        }

        let now = Instant::now();
        if now >= self.next_check {
            let (tx, rx) = mpsc::channel();
            let url = self.base_url.clone();
            std::thread::spawn(move || {
                let _ = tx.send(check(&url));
            });
            self.pending = Some(rx);
            self.next_check = now + REFRESH_INTERVAL;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Calls `update` until a status is known, failing after one second.
    fn settle(
        status: &mut ServerStatus,
        url: &str,
        check: fn(&str) -> ServerLiveStatus,
    ) -> ServerLiveStatus {
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            status.update(url, check);
            if let Some(result) = status.status() {
                return result.clone();
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("status check did not complete");
    }

    #[test]
    fn reports_check_result() {
        let mut status = ServerStatus::new();
        assert_eq!(
            settle(&mut status, "https://a", |_| ServerLiveStatus::Live),
            ServerLiveStatus::Live
        );
    }

    /// Reports `Live` only for `https://a`.
    fn live_only_for_a(url: &str) -> ServerLiveStatus {
        if url == "https://a" {
            ServerLiveStatus::Live
        } else {
            ServerLiveStatus::Down
        }
    }

    #[test]
    fn url_change_resets_and_rechecks() {
        let mut status = ServerStatus::new();
        assert_eq!(
            settle(&mut status, "https://a", live_only_for_a),
            ServerLiveStatus::Live
        );

        status.update("https://b", live_only_for_a);
        assert_eq!(status.status(), None);
        assert_eq!(
            settle(&mut status, "https://b", live_only_for_a),
            ServerLiveStatus::Down
        );
    }

    #[test]
    fn recheck_runs_again_before_refresh_interval() {
        let mut status = ServerStatus::new();
        assert_eq!(
            settle(&mut status, "https://a", live_only_for_a),
            ServerLiveStatus::Live
        );

        status.recheck();
        assert_eq!(status.status(), None);
        assert_eq!(
            settle(&mut status, "https://a", live_only_for_a),
            ServerLiveStatus::Live
        );
    }
}
