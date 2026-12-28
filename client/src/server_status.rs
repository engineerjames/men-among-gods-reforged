//! Background polling of the game server's live status for the pre-game screens.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::cert_trust::FingerprintMismatch;

/// How often the status is re-checked after a `Live` or `CertMismatch` result.
const LIVE_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

/// How soon a `Down` result is retried so the UI recovers promptly once the
/// server comes online.
const DOWN_RETRY_INTERVAL: Duration = Duration::from_secs(3);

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
    /// Poll interval used after a `Live` or `CertMismatch` check completes.
    refresh_interval: Duration,
    /// Poll interval used after a `Down` check completes.
    retry_interval: Duration,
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
        Self::with_intervals(LIVE_REFRESH_INTERVAL, DOWN_RETRY_INTERVAL)
    }

    /// Creates a tracker with custom refresh and down-retry intervals.
    ///
    /// # Arguments
    ///
    /// * `refresh_interval` - Wait time after a `Live` or `CertMismatch` check.
    /// * `retry_interval` - Wait time after a `Down` check.
    ///
    /// # Returns
    ///
    /// * A tracker configured with the given polling intervals.
    fn with_intervals(refresh_interval: Duration, retry_interval: Duration) -> Self {
        Self {
            base_url: String::new(),
            status: None,
            pending: None,
            next_check: Instant::now(),
            refresh_interval,
            retry_interval,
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

    /// Requests an immediate check on the next [`ServerStatus::update`] while
    /// keeping the current status visible until the new result arrives.
    ///
    /// If a check is already in flight, this is a no-op so the active request
    /// is allowed to finish.
    pub fn refresh(&mut self) {
        if self.pending.is_none() {
            self.next_check = Instant::now();
        }
    }

    /// Resumes polling after a pause (such as leaving the in-game scene).
    ///
    /// Discards any stale in-flight check that started before the pause and
    /// schedules an immediate probe while keeping the last status visible until
    /// the fresh check finishes.
    pub fn on_resume(&mut self) {
        self.pending = None;
        self.next_check = Instant::now();
    }

    /// Collects a finished check and starts a new one when `base_url` changed
    /// or the appropriate polling interval elapsed.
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
            let next_delay = match rx.try_recv() {
                Ok(status) => {
                    let delay = match status {
                        ServerLiveStatus::Down => self.retry_interval,
                        ServerLiveStatus::Live | ServerLiveStatus::CertMismatch(_) => {
                            self.refresh_interval
                        }
                    };
                    self.status = Some(status);
                    delay
                }
                Err(TryRecvError::Disconnected) => {
                    self.status = Some(ServerLiveStatus::Down);
                    self.retry_interval
                }
                Err(TryRecvError::Empty) => return,
            };
            self.pending = None;
            self.next_check = Instant::now() + next_delay;
        }

        if self.base_url.is_empty() || Instant::now() < self.next_check {
            return;
        }

        let (tx, rx) = mpsc::channel();
        let url = self.base_url.clone();
        std::thread::spawn(move || {
            let _ = tx.send(check(&url));
        });
        self.pending = Some(rx);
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

    #[test]
    fn empty_url_never_checks() {
        let mut status = ServerStatus::new();
        status.update("", |_| ServerLiveStatus::Live);
        assert!(status.pending.is_none());
        assert_eq!(status.status(), None);
    }

    #[test]
    fn down_status_retries_faster_than_live_refresh() {
        let mut status =
            ServerStatus::with_intervals(Duration::from_secs(60), Duration::from_millis(15));
        assert_eq!(
            settle(&mut status, "https://a", |_| ServerLiveStatus::Down),
            ServerLiveStatus::Down
        );

        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            status.update("https://a", |_| ServerLiveStatus::Live);
            if status.status() == Some(&ServerLiveStatus::Live) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("down status did not recover on the shorter retry interval");
    }

    #[test]
    fn refresh_preserves_status_and_rechecks_immediately() {
        let mut status =
            ServerStatus::with_intervals(Duration::from_secs(60), Duration::from_secs(60));
        assert_eq!(
            settle(&mut status, "https://a", |_| ServerLiveStatus::Down),
            ServerLiveStatus::Down
        );

        status.refresh();
        assert_eq!(status.status(), Some(&ServerLiveStatus::Down));

        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            status.update("https://a", |_| ServerLiveStatus::Live);
            if status.status() == Some(&ServerLiveStatus::Live) {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("refresh did not trigger an immediate recheck");
    }

    #[test]
    fn on_resume_discards_stale_pending_and_rechecks() {
        let mut status =
            ServerStatus::with_intervals(Duration::from_secs(60), Duration::from_secs(60));
        assert_eq!(
            settle(&mut status, "https://a", |_| ServerLiveStatus::Live),
            ServerLiveStatus::Live
        );

        // Simulate a stale in-flight check that completed while in-game.
        let (tx, rx) = mpsc::channel();
        tx.send(ServerLiveStatus::Live).unwrap();
        status.pending = Some(rx);

        status.on_resume();
        assert!(status.pending.is_none());
        assert_eq!(status.status(), Some(&ServerLiveStatus::Live));

        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            status.update("https://a", |_| ServerLiveStatus::Down);
            if status.status() == Some(&ServerLiveStatus::Down) {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("on_resume did not replace stale pending check with a fresh probe");
    }
}
