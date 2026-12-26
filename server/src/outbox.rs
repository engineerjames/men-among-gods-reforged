//! Deferred per-player chat and sound output.
//!
//! Game logic records chat-log lines and sound cues here instead of writing
//! straight into a player's tick buffer, so code that only produces messages
//! does not need mutable access to the network player slots. Delivery happens in
//! [`GameState::flush_outbox`](crate::game_state::GameState::flush_outbox).
//!
//! # Ordering
//!
//! Queued entries must reach a player's `tbuf` in the same position relative to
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

/// A sound cue for a character, resolved to a player slot on delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingSound {
    /// Character that should hear the sound.
    pub cn: usize,
    /// Sound id.
    pub sound: i32,
    /// Volume (0 = loudest, down to -5000).
    pub vol: i32,
    /// Stereo pan (-500 left, 0 centre, 500 right).
    pub pan: i32,
}

/// One queued piece of player output.
#[derive(Debug, Clone)]
pub enum Pending {
    /// A chat-log line.
    Log(PendingLog),
    /// A sound cue.
    Sound(PendingSound),
}

/// FIFO of chat-log lines and sound cues produced during game logic.
#[derive(Debug, Default)]
pub struct Outbox {
    pending: VecDeque<Pending>,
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

        self.pending
            .push_back(Pending::Log(PendingLog { cn, nr, font, text }));
    }

    /// Queue a sound cue for character `cn`, mirroring `char_play_sound`.
    ///
    /// The player slot is looked up on delivery, so cues for characters
    /// without a connected player are dropped then.
    ///
    /// # Arguments
    ///
    /// * `cn` - Character that should hear the sound.
    /// * `sound` - Sound id.
    /// * `vol` - Volume (0 = loudest, down to -5000).
    /// * `pan` - Stereo pan (-500 left, 0 centre, 500 right).
    pub fn sound(&mut self, cn: usize, sound: i32, vol: i32, pan: i32) {
        self.pending.push_back(Pending::Sound(PendingSound {
            cn,
            sound,
            vol,
            pan,
        }));
    }

    /// Whether nothing is waiting for delivery.
    ///
    /// # Returns
    ///
    /// * `true` when the queue is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Remove the oldest queued entry.
    ///
    /// # Returns
    ///
    /// * The oldest entry, or `None` when the queue is empty.
    pub fn pop_front(&mut self) -> Option<Pending> {
        self.pending.pop_front()
    }

    /// Iterate over the queued chat-log lines, oldest first.
    ///
    /// # Returns
    ///
    /// * An iterator over the pending lines, skipping sound cues.
    pub fn lines(&self) -> impl Iterator<Item = &PendingLog> {
        self.pending.iter().filter_map(|p| match p {
            Pending::Log(line) => Some(line),
            Pending::Sound(_) => None,
        })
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
        let line = out.lines().next().expect("guard line queued");
        assert_eq!(line.nr, 0);
    }

    #[test]
    fn character_log_appends_missing_newline_only() {
        let mut out = Outbox::default();
        let ch = player_char(3);
        out.character_log(5, &ch, FontColor::Green, "a");
        out.character_log(5, &ch, FontColor::Green, "b\n");
        let texts: Vec<_> = out.lines().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["a\n", "b\n"]);
    }

    #[test]
    fn log_sends_text_verbatim_and_in_order() {
        let mut out = Outbox::default();
        let ch = player_char(3);
        out.log(5, &ch, FontColor::Blue, "first");
        out.log(6, &ch, FontColor::Blue, "second");
        let lines: Vec<_> = out.lines().map(|l| (l.cn, l.nr, l.text.as_str())).collect();
        assert_eq!(lines, [(5, 3, "first"), (6, 3, "second")]);
    }

    #[test]
    fn log_rejects_insane_player_number() {
        let mut out = Outbox::default();
        out.log(5, &player_char(-1), FontColor::Blue, "x");
        assert!(out.is_empty());
    }

    #[test]
    fn sounds_and_lines_share_one_fifo() {
        let mut out = Outbox::default();
        out.sound(5, 7, -100, 500);
        out.log(5, &player_char(3), FontColor::Blue, "x");
        assert!(matches!(
            out.pop_front(),
            Some(Pending::Sound(PendingSound {
                cn: 5,
                sound: 7,
                vol: -100,
                pan: 500
            }))
        ));
        assert!(matches!(out.pop_front(), Some(Pending::Log(_))));
        assert!(out.pop_front().is_none());
    }
}
