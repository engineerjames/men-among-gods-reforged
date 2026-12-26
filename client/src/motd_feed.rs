//! Background polling of the API's message of the day for the title screen.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// How often the MOTD is re-fetched after a successful fetch.
const REFRESH_INTERVAL: Duration = Duration::from_secs(300);

/// How soon a failed fetch is retried.
const RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// Keeps the latest MOTD markup for an API base URL.
///
/// Fetches run on a background thread so the UI never blocks on HTTP. A
/// failed fetch keeps the last good text for the same URL.
pub struct MotdFeed {
    /// API base URL the current text belongs to.
    base_url: String,
    /// Last fetched markup (empty until a fetch succeeds).
    markup: String,
    /// Receiver for the in-flight fetch, if any.
    pending: Option<Receiver<Result<String, String>>>,
    /// Earliest time the next fetch may start.
    next_fetch: Instant,
}

impl Default for MotdFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl MotdFeed {
    /// Creates a feed that fetches on its first [`MotdFeed::update`].
    ///
    /// # Returns
    ///
    /// * A feed with no MOTD text.
    pub fn new() -> Self {
        Self {
            base_url: String::new(),
            markup: String::new(),
            pending: None,
            next_fetch: Instant::now(),
        }
    }

    /// Returns the latest MOTD markup.
    ///
    /// # Returns
    ///
    /// * The raw markup, or an empty string when none is known.
    pub fn markup(&self) -> &str {
        &self.markup
    }

    /// Fetches again on the next [`MotdFeed::update`], keeping the current
    /// text until the new fetch finishes (e.g. when the title screen reopens).
    pub fn refresh(&mut self) {
        if self.pending.is_none() {
            self.next_fetch = Instant::now();
        }
    }

    /// Collects a finished fetch and starts a new one when `base_url` changed
    /// or the refresh interval elapsed.
    ///
    /// # Arguments
    ///
    /// * `base_url` - API base URL to fetch from.
    /// * `fetch` - Blocking fetch run on a background thread.
    pub fn update(&mut self, base_url: &str, fetch: fn(&str) -> Result<String, String>) {
        if base_url != self.base_url {
            self.base_url = base_url.to_owned();
            self.markup.clear();
            // Abandon any fetch for the previous URL; its send just fails.
            self.pending = None;
            self.next_fetch = Instant::now();
        }

        if let Some(rx) = &self.pending {
            let retry_at = match rx.try_recv() {
                Ok(Ok(markup)) => {
                    self.markup = markup;
                    REFRESH_INTERVAL
                }
                Ok(Err(err)) => {
                    log::debug!("MOTD fetch from {} failed: {}", self.base_url, err);
                    RETRY_INTERVAL
                }
                Err(TryRecvError::Disconnected) => RETRY_INTERVAL,
                Err(TryRecvError::Empty) => return,
            };
            self.pending = None;
            self.next_fetch = Instant::now() + retry_at;
        }

        if self.base_url.is_empty() || Instant::now() < self.next_fetch {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let url = self.base_url.clone();
        std::thread::spawn(move || {
            let _ = tx.send(fetch(&url));
        });
        self.pending = Some(rx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Calls `update` until no fetch is in flight, failing after one second.
    fn settle(feed: &mut MotdFeed, url: &str, fetch: fn(&str) -> Result<String, String>) {
        let deadline = Instant::now() + Duration::from_secs(1);
        feed.update(url, fetch);
        while feed.pending.is_some() {
            assert!(Instant::now() < deadline, "MOTD fetch did not complete");
            std::thread::sleep(Duration::from_millis(1));
            feed.update(url, fetch);
        }
    }

    /// Returns a URL-specific MOTD, failing for `https://down`.
    fn motd_for(url: &str) -> Result<String, String> {
        if url == "https://down" {
            Err("offline".to_owned())
        } else {
            Ok(format!("news from {url}"))
        }
    }

    #[test]
    fn stores_fetched_markup() {
        let mut feed = MotdFeed::new();
        settle(&mut feed, "https://a", motd_for);
        assert_eq!(feed.markup(), "news from https://a");
    }

    #[test]
    fn url_change_clears_and_refetches() {
        let mut feed = MotdFeed::new();
        settle(&mut feed, "https://a", motd_for);
        feed.update("https://down", motd_for);
        assert_eq!(feed.markup(), "");
        settle(&mut feed, "https://down", motd_for);
        assert_eq!(feed.markup(), "");
        settle(&mut feed, "https://b", motd_for);
        assert_eq!(feed.markup(), "news from https://b");
    }

    #[test]
    fn empty_url_never_fetches() {
        let mut feed = MotdFeed::new();
        feed.update("", motd_for);
        assert!(feed.pending.is_none());
        assert_eq!(feed.markup(), "");
    }

    #[test]
    fn refresh_refetches_before_interval() {
        let mut feed = MotdFeed::new();
        settle(&mut feed, "https://a", motd_for);
        settle(&mut feed, "https://a", |_| Ok("updated".to_owned()));
        assert_eq!(feed.markup(), "news from https://a");
        feed.refresh();
        settle(&mut feed, "https://a", |_| Ok("updated".to_owned()));
        assert_eq!(feed.markup(), "updated");
    }

    #[test]
    fn failed_refetch_keeps_previous_markup() {
        let mut feed = MotdFeed::new();
        settle(&mut feed, "https://a", motd_for);
        feed.next_fetch = Instant::now();
        settle(&mut feed, "https://a", |_| Err("boom".to_owned()));
        assert_eq!(feed.markup(), "news from https://a");
    }
}
