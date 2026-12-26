//! Deferred per-player chat output.
//!
//! Game logic records chat-log lines here instead of writing straight into a
//! player's tick buffer, so code that only produces messages does not need
//! mutable access to the network player slots. Delivery happens in
//! [`GameState::flush_outbox`](crate::game_state::GameState::flush_outbox).
//!
//! # Ordering
//!
//! Queued lines must reach a player's `tbuf` in the same position relative to
//! other packets as an immediate write would have. The outbox is therefore
//! flushed:
//!
//! * before every [`xsend`](crate::network_manager::xsend),
//! * before per-player update contexts write map/stat packets,
//! * before `compress_ticks` reads the tick buffers, and
//! * before a player slot's `usnr` is reassigned, so a line resolved against
//!   the old mapping is not dropped or misrouted.

use std::collections::VecDeque;

use core::constants::CT_LGUARD;
use core::types::{Character, FontColor};

use crate::server::ServerPlayer;

/// A chat-log line resolved to a player slot, waiting to be packetized.
#[derive(Debug, Clone)]
pub struct PendingLog {
    /// Character the line is addressed to.
    pub cn: usize,
    /// Player slot that owned `cn` when the line was queued.
    pub nr: usize,
    /// Font/color of the line.
    pub font: FontColor,
    /// Line text, including its trailing newline when the caller supplied one.
    pub text: String,
}

/// FIFO of chat-log lines produced during game logic.
#[derive(Debug, Default)]
pub struct Outbox {
    pending: VecDeque<PendingLog>,
}

impl Outbox {
    /// Queue a line for a character, mirroring `do_character_log`.
    ///
    /// Lines for characters without a player (other than the Lab 9 guard
    /// template) are discarded, and a trailing newline is added when missing.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character receiving the line.
    /// * `ch` - That character's current state.
    /// * `font` - Font/color of the line.
    /// * `message` - Line text.
    pub fn character_log(&mut self, cn: usize, ch: &Character, font: FontColor, message: &str) {
        if ch.player == 0 && ch.temp != CT_LGUARD as u16 {
            return;
        }

        let text = if message.ends_with('\n') {
            message.to_owned()
        } else {
            format!("{message}\n")
        };
        self.queue(cn, ch, font, text);
    }

    /// Queue a line for a character without the player/newline filtering,
    /// mirroring `do_log`.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character receiving the line.
    /// * `ch` - That character's current state.
    /// * `font` - Font/color of the line.
    /// * `message` - Line text, sent as-is.
    pub fn log(&mut self, cn: usize, ch: &Character, font: FontColor, message: &str) {
        self.queue(cn, ch, font, message.to_owned());
    }

    fn queue(&mut self, cn: usize, ch: &Character, font: FontColor, text: String) {
        log::debug!(
            "do_log: cn={}, font={:?}, message='{}'",
            cn,
            font,
            text.strip_suffix('\n').unwrap_or("")
        );

        let nr = ch.player as usize;
        if !ServerPlayer::is_sane_player(nr) {
            log::error!(
                "do_log: Character {} has invalid player number: {}",
                cn,
                ch.player
            );
            return;
        }

        self.pending.push_back(PendingLog { cn, nr, font, text });
    }

    /// Whether no lines are waiting for delivery.
    ///
    /// # Returns
    ///
    /// * `true` when the queue is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Remove the oldest queued line.
    ///
    /// # Returns
    ///
    /// * The oldest line, or `None` when the queue is empty.
    pub fn pop_front(&mut self) -> Option<PendingLog> {
        self.pending.pop_front()
    }

    /// Iterate over the queued lines, oldest first.
    ///
    /// # Returns
    ///
    /// * An iterator over the pending lines.
    pub fn iter(&self) -> impl Iterator<Item = &PendingLog> {
        self.pending.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player_char(nr: i32) -> Character {
        Character {
            player: nr,
            ..Character::default()
        }
    }

    #[test]
    fn character_log_skips_characters_without_player() {
        let mut out = Outbox::default();
        out.character_log(5, &player_char(0), FontColor::Red, "hi");
        assert!(out.is_empty());
    }

    #[test]
    fn character_log_keeps_lab9_guard_without_player() {
        let mut out = Outbox::default();
        let ch = Character {
            temp: CT_LGUARD as u16,
            ..Character::default()
        };
        out.character_log(5, &ch, FontColor::Red, "hi");
        let line = out.pop_front().expect("guard line queued");
        assert_eq!(line.nr, 0);
    }

    #[test]
    fn character_log_appends_missing_newline_only() {
        let mut out = Outbox::default();
        let ch = player_char(3);
        out.character_log(5, &ch, FontColor::Green, "a");
        out.character_log(5, &ch, FontColor::Green, "b\n");
        let texts: Vec<_> = out.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["a\n", "b\n"]);
    }

    #[test]
    fn log_sends_text_verbatim_and_in_order() {
        let mut out = Outbox::default();
        let ch = player_char(3);
        out.log(5, &ch, FontColor::Blue, "first");
        out.log(6, &ch, FontColor::Blue, "second");
        let first = out.pop_front().unwrap();
        assert_eq!((first.cn, first.nr, first.text.as_str()), (5, 3, "first"));
        assert_eq!(out.pop_front().unwrap().text, "second");
        assert!(out.pop_front().is_none());
    }

    #[test]
    fn log_rejects_insane_player_number() {
        let mut out = Outbox::default();
        out.log(5, &player_char(-1), FontColor::Blue, "x");
        assert!(out.is_empty());
    }
}
