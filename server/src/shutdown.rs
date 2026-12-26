//! Operator-scheduled shutdown/restart countdown and player announcements.
//!
//! The admin API queues `Shutdown`/`Restart`/`CancelShutdown`/`Announce`
//! world actions; [`execute_world_action`] applies them on the tick thread.
//! Players get a popup ([`core::server_commands::ServerCommandType::Announcement`])
//! plus a chat line when a countdown starts, chat warnings as it passes each
//! [`WARNING_SECS`] mark, and the popup again at [`FINAL_POPUP_SECS`]. The
//! main loop polls [`tick`] and exits when the countdown expires.

use crate::state::logging::do_character_log;
use core::constants::ST_NORMAL;
use core::server_commands::{AnnouncementKind, encode_announcement};
use core::types::FontColor;
use core::world_action_store::WorldActionKind;
use std::time::{Duration, Instant};

use crate::game_state::GameState;
use crate::network_manager;

/// Remaining-time marks (seconds) at which players are warned in chat.
const WARNING_SECS: [u64; 9] = [3600, 1800, 900, 600, 300, 120, 60, 30, 10];

/// Warning mark at which the popup is re-shown to every player.
const FINAL_POPUP_SECS: u64 = 60;

/// A countdown started by a `Shutdown` or `Restart` world action.
pub struct PendingShutdown {
    /// When the server should stop.
    deadline: Instant,
    /// `true` to restart, `false` to stay down.
    restart: bool,
    /// Operator message repeated in every notice.
    message: String,
    /// Index of the next [`WARNING_SECS`] mark not yet announced.
    next_warning: usize,
}

impl PendingShutdown {
    /// Popup kind matching this countdown.
    fn kind(&self) -> AnnouncementKind {
        if self.restart {
            AnnouncementKind::Restart
        } else {
            AnnouncementKind::Shutdown
        }
    }

    /// Chat line describing the countdown.
    ///
    /// # Arguments
    ///
    /// * `secs` - Seconds remaining to report.
    fn chat_line(&self, secs: u64) -> String {
        let verb = if self.restart { "restart" } else { "shut down" };
        let mut line = format!(
            "SERVER NOTICE: The server will {verb} in {}.",
            format_duration(secs)
        );
        if !self.message.is_empty() {
            line.push(' ');
            line.push_str(&self.message);
        }
        line
    }
}

/// Apply a lifecycle/announcement world action.
///
/// # Arguments
///
/// * `gs` - Game state whose players are notified.
/// * `action` - Action drained from the admin queue.
///
/// # Returns
///
/// * `None` when `action` is not handled here (fall through to `populate`).
/// * `Some(Ok(status))` / `Some(Err(reason))` otherwise.
pub fn execute_world_action(
    gs: &mut GameState,
    action: &WorldActionKind,
) -> Option<Result<String, String>> {
    let now = Instant::now();
    Some(match action {
        WorldActionKind::Shutdown {
            delay_secs,
            message,
        } => Ok(schedule(gs, *delay_secs, false, message, now)),
        WorldActionKind::Restart {
            delay_secs,
            message,
        } => Ok(schedule(gs, *delay_secs, true, message, now)),
        WorldActionKind::CancelShutdown => cancel(gs),
        WorldActionKind::Announce { message } => {
            let message = message.trim();
            let sent = broadcast(gs, |gs, nr, cn| {
                do_character_log(
                    &gs.characters,
                    &mut gs.outbox,
                    cn,
                    FontColor::Yellow,
                    &format!("ANNOUNCEMENT: {message}"),
                );
                send_popup(gs, nr, AnnouncementKind::Notice, 0, message);
            });
            Ok(format!("announced to {sent} player(s)"))
        }
        _ => return None,
    })
}

/// Advance the countdown, warning players as marks are crossed.
///
/// # Arguments
///
/// * `gs` - Game state holding the pending countdown.
///
/// # Returns
///
/// * `Some(restart)` once the countdown has expired; `None` otherwise.
pub fn tick(gs: &mut GameState) -> Option<bool> {
    tick_at(gs, Instant::now())
}

/// Show the pending countdown to a player who just logged in.
///
/// # Arguments
///
/// * `gs` - Game state holding the pending countdown.
/// * `nr` - Player slot that logged in.
/// * `cn` - Character controlled by that player.
pub fn notify_login(gs: &mut GameState, nr: usize, cn: usize) {
    let Some(pending) = gs.pending_shutdown.as_ref() else {
        return;
    };
    let secs = pending
        .deadline
        .saturating_duration_since(Instant::now())
        .as_secs();
    let (kind, line, message) = (
        pending.kind(),
        pending.chat_line(secs),
        pending.message.clone(),
    );
    do_character_log(&gs.characters, &mut gs.outbox, cn, FontColor::Red, &line);
    send_popup(gs, nr, kind, secs, &message);
}

fn schedule(
    gs: &mut GameState,
    delay_secs: u64,
    restart: bool,
    message: &str,
    now: Instant,
) -> String {
    let pending = PendingShutdown {
        deadline: now + Duration::from_secs(delay_secs),
        restart,
        message: message.trim().to_owned(),
        next_warning: WARNING_SECS
            .iter()
            .position(|&mark| mark < delay_secs)
            .unwrap_or(WARNING_SECS.len()),
    };
    let (kind, line) = (pending.kind(), pending.chat_line(delay_secs));
    let popup_message = pending.message.clone();
    gs.pending_shutdown = Some(pending);
    let sent = broadcast(gs, |gs, nr, cn| {
        do_character_log(&gs.characters, &mut gs.outbox, cn, FontColor::Red, &line);
        send_popup(gs, nr, kind, delay_secs, &popup_message);
    });
    let verb = if restart { "restart" } else { "shutdown" };
    log::warn!("{verb} scheduled in {delay_secs}s: {popup_message}");
    format!(
        "{verb} scheduled in {}; {sent} player(s) notified",
        format_duration(delay_secs)
    )
}

fn cancel(gs: &mut GameState) -> Result<String, String> {
    if gs.pending_shutdown.take().is_none() {
        return Err("no shutdown or restart is pending".to_owned());
    }
    let message = "The scheduled server shutdown has been cancelled.";
    broadcast(gs, |gs, nr, cn| {
        do_character_log(
            &gs.characters,
            &mut gs.outbox,
            cn,
            FontColor::Green,
            &format!("SERVER NOTICE: {message}"),
        );
        send_popup(gs, nr, AnnouncementKind::Cancelled, 0, message);
    });
    log::warn!("pending shutdown cancelled");
    Ok("pending shutdown cancelled".to_owned())
}

fn tick_at(gs: &mut GameState, now: Instant) -> Option<bool> {
    let pending = gs.pending_shutdown.as_mut()?;
    let remaining = pending.deadline.saturating_duration_since(now);
    if remaining.is_zero() {
        return gs.pending_shutdown.take().map(|p| p.restart);
    }
    // Ceil so "60 seconds" is announced when 60s (not 59.x) remain.
    let secs = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
    let mut crossed = None;
    while pending.next_warning < WARNING_SECS.len() && secs <= WARNING_SECS[pending.next_warning] {
        crossed = Some(WARNING_SECS[pending.next_warning]);
        pending.next_warning += 1;
    }
    let mark = crossed?;
    let (kind, line, message) = (
        pending.kind(),
        pending.chat_line(mark),
        pending.message.clone(),
    );
    broadcast(gs, |gs, nr, cn| {
        do_character_log(&gs.characters, &mut gs.outbox, cn, FontColor::Red, &line);
        if mark == FINAL_POPUP_SECS {
            send_popup(gs, nr, kind, mark, &message);
        }
    });
    None
}

/// Run `notify(gs, player_nr, character_nr)` for every logged-in player.
///
/// # Returns
///
/// * Number of players notified.
fn broadcast(gs: &mut GameState, mut notify: impl FnMut(&mut GameState, usize, usize)) -> usize {
    let mut sent = 0;
    for nr in 1..gs.players.len() {
        let cn = gs.players[nr].usnr;
        if gs.players[nr].state != ST_NORMAL
            || gs.players[nr].sock.is_none()
            || cn == 0
            || cn >= gs.characters.len()
            || gs.characters[cn].player as usize != nr
        {
            continue;
        }
        notify(gs, nr, cn);
        sent += 1;
    }
    sent
}

fn send_popup(gs: &mut GameState, nr: usize, kind: AnnouncementKind, secs: u64, message: &str) {
    let packet = encode_announcement(kind, secs.min(u64::from(u32::MAX)) as u32, message);
    network_manager::xsend(gs, nr, &packet, packet.len());
}

/// Human-readable countdown such as `10 minutes`, `1 minute 30 seconds`, `now`.
fn format_duration(secs: u64) -> String {
    fn unit(n: u64, name: &str) -> String {
        format!("{n} {name}{}", if n == 1 { "" } else { "s" })
    }
    let (hours, minutes, seconds) = (secs / 3600, secs % 3600 / 60, secs % 60);
    let parts: Vec<String> = [(hours, "hour"), (minutes, "minute"), (seconds, "second")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, name)| unit(n, name))
        .collect();
    if parts.is_empty() {
        "now".to_owned()
    } else {
        parts.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{add_test_player, attach_test_socket, with_test_gs};
    use core::server_commands::{ServerCommand, ServerCommandData, ServerCommandType};

    /// Decode a player's queued tick buffer into (chat text, popups).
    fn sent(gs: &mut GameState, nr: usize) -> (String, Vec<(AnnouncementKind, u32, String)>) {
        gs.flush_outbox();
        let buf = &gs.players[nr].tbuf[..gs.players[nr].tptr];
        let (mut chat, mut popups, mut off, mut last) = (Vec::new(), Vec::new(), 0, -1);
        while off < buf.len() {
            let len = ServerCommandType::get_expected_length(&buf[off..], &mut last).unwrap();
            match ServerCommand::from_bytes(&buf[off..off + len]).map(|c| c.structured_data) {
                Some(ServerCommandData::Log { chunk, .. }) => chat.push(chunk),
                Some(ServerCommandData::Announcement {
                    kind,
                    seconds_remaining,
                    message,
                }) => popups.push((kind, seconds_remaining, message)),
                _ => {}
            }
            off += len;
        }
        (chat.concat(), popups)
    }

    fn clear(gs: &mut GameState, nr: usize) {
        crate::test_helpers::clear_sent(gs, nr);
    }

    #[test]
    fn restart_countdown_warns_then_expires() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            let start = Instant::now();

            schedule(gs, 600, true, "Patch day", start);
            let (chat, popups) = sent(gs, nr);
            assert!(chat.contains("restart in 10 minutes. Patch day"), "{chat}");
            assert_eq!(
                popups,
                vec![(AnnouncementKind::Restart, 600, "Patch day".to_owned())]
            );

            clear(gs, nr);
            assert_eq!(tick_at(gs, start + Duration::from_secs(1)), None);
            assert_eq!(
                sent(gs, nr),
                (String::new(), vec![]),
                "no repeat of the 10 min mark"
            );

            // Jumping past several marks announces only the latest one.
            assert_eq!(tick_at(gs, start + Duration::from_secs(540)), None);
            let (chat, popups) = sent(gs, nr);
            assert!(chat.contains("in 1 minute."), "{chat}");
            assert!(!chat.contains("5 minutes"), "{chat}");
            assert_eq!(popups.len(), 1, "final-minute popup");

            assert_eq!(tick_at(gs, start + Duration::from_secs(600)), Some(true));
            assert!(gs.pending_shutdown.is_none());
        });
    }

    #[test]
    fn cancel_and_announce_notify_players() {
        with_test_gs(|gs| {
            let (_, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);
            assert!(cancel(gs).is_err(), "nothing pending");

            schedule(gs, 30, false, "", Instant::now());
            clear(gs, nr);
            assert!(cancel(gs).is_ok());
            assert!(gs.pending_shutdown.is_none());
            let (chat, popups) = sent(gs, nr);
            assert!(chat.contains("cancelled"), "{chat}");
            assert_eq!(popups[0].0, AnnouncementKind::Cancelled);

            clear(gs, nr);
            let result = execute_world_action(
                gs,
                &WorldActionKind::Announce {
                    message: "Double XP!".to_owned(),
                },
            );
            assert_eq!(result, Some(Ok("announced to 1 player(s)".to_owned())));
            let (chat, popups) = sent(gs, nr);
            assert!(chat.contains("ANNOUNCEMENT: Double XP!"), "{chat}");
            assert_eq!(
                popups,
                vec![(AnnouncementKind::Notice, 0, "Double XP!".to_owned())]
            );
        });
    }

    #[test]
    fn format_duration_reads_naturally() {
        assert_eq!(format_duration(0), "now");
        assert_eq!(format_duration(1), "1 second");
        assert_eq!(format_duration(90), "1 minute 30 seconds");
        assert_eq!(format_duration(3600), "1 hour");
    }
}
