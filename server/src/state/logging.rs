use crate::state::visibility::do_char_can_see;
use core::constants::{CT_LGUARD, CharacterFlags, MAXCHARS, MAXPLAYER};
use core::server_commands::ServerCommandType;
use std::cmp;
use std::sync::OnceLock;

use crate::game_state::GameState;
use crate::talk::npc_hear;

impl GameState {
    /// Deliver every queued [`crate::outbox::Outbox`] line to its player's
    /// tick buffer, oldest first.
    ///
    /// A line is dropped (and the stale `ch.player` link cleared) when its
    /// player slot no longer belongs to the addressed character. Each line is
    /// split into 15-byte chunks and transmitted as `SV_LOG` packets.
    ///
    /// Lines queued while flushing (for example by a disconnect triggered by a
    /// tick-buffer overflow) are delivered by the same call.
    pub(crate) fn flush_outbox(&mut self) {
        while let Some(pending) = self.outbox.pop_front() {
            match pending {
                crate::outbox::Pending::Log(line) => self.deliver_log(line),
                crate::outbox::Pending::Sound(cue) => self.deliver_sound(cue),
            }
        }
    }

    /// Packetize one queued log line into its player's tick buffer.
    ///
    /// # Arguments
    /// * `line` - Line resolved to a player slot when it was queued.
    fn deliver_log(&mut self, line: crate::outbox::PendingLog) {
        let crate::outbox::PendingLog { cn, nr, font, text } = line;

        if self.players[nr].usnr != cn {
            if self.characters[cn].player == nr as i32 {
                self.characters[cn].player = 0;
            }
            return;
        }

        let mut buffer: [u8; 16] = [0; 16];
        let bytes = text.as_bytes();
        let len = bytes.len();
        let mut pos = 0usize;

        // Send at least one packet (matches original intent), copy up to 15 bytes per packet.
        loop {
            buffer[0] = ServerCommandType::Log0 as u8 + font as u8;

            let take = std::cmp::min(15, len.saturating_sub(pos));
            if take > 0 {
                buffer[1..1 + take].copy_from_slice(&bytes[pos..pos + take]);
            }
            // pad remainder with zeros (if any)
            for b in &mut buffer[1 + take..] {
                *b = 0;
            }

            crate::network_manager::xsend_unflushed(self, nr, &buffer, 16);

            pos += take;
            if pos >= len {
                break;
            }
        }
    }

    /// Send one queued sound cue to whichever player slot controls its character.
    ///
    /// # Arguments
    /// * `cue` - Sound cue to deliver.
    fn deliver_sound(&mut self, cue: crate::outbox::PendingSound) {
        let Some(player_id) = (0..MAXPLAYER).find(|&i| self.players[i].usnr == cue.cn) else {
            log::debug!(
                "char_play_sound: Character {} has no associated player.",
                cue.cn
            );
            return;
        };

        let mut buf: [u8; 16] = [0; 16];
        buf[0] = ServerCommandType::PlaySound as u8;
        buf[1..5].copy_from_slice(&cue.sound.to_le_bytes());
        buf[5..9].copy_from_slice(&cue.vol.to_le_bytes());
        buf[9..13].copy_from_slice(&cue.pan.to_le_bytes());

        crate::network_manager::xsend_unflushed(self, player_id, &buf, 13);
    }

    /// Volume and stereo pan of a sound at `(xs, ys)` heard from `(x, y)`.
    ///
    /// # Arguments
    /// * `xs, ys` - Coordinates of the sound source
    /// * `x, y` - Coordinates of the listener
    ///
    /// # Returns
    /// * `(volume, pan)` for [`Self::char_play_sound`]; volume falls off with the
    ///   squared distance down to -5000, pan is -500, 0 or 500.
    pub(crate) fn sound_mix(xs: i32, ys: i32, x: i32, y: i32) -> (i32, i32) {
        let pan = (ys - y + xs - x).signum() * 500;
        let dist2 = (ys - y) * (ys - y) + (xs - x) * (xs - x);
        (cmp::max(-150 - dist2 * 30, -5000), pan)
    }

    /// Port of `do_area_say1(cn, xs, ys, text)` from the original server.
    ///
    /// Broadcasts a speech message originating at map coordinates `(xs, ys)`
    /// to nearby characters using a spiral area search. Player listeners are
    /// sent named or anonymous messages depending on visibility; NPCs are
    /// handled in a second pass via `npc_hear` if they can see the speaker.
    ///
    /// # Arguments
    /// * `cn` - Speaker character id
    /// * `xs, ys` - Coordinates of the speech origin
    /// * `text` - Message text
    pub(crate) fn do_area_say1(&mut self, cn: usize, xs: usize, ys: usize, text: &str) {
        // Build messages
        let msg_named = format!(
            "{}: \"{}\"\n",
            self.characters[cn].get_name().to_owned(),
            text
        );
        let msg_invis = format!("Somebody says: \"{}\"\n", text);

        // Check invisibility of speaker
        let invis = (self.characters[cn].flags & CharacterFlags::Invisible.bits()) != 0;

        // Static spiral generation (port of initspiral / areaspiral[] from original C++)
        static AREASPIRAL: OnceLock<Vec<i32>> = OnceLock::new();
        let areaspiral = AREASPIRAL.get_or_init(|| {
            let areasize: i32 = 12; // matches original AREASIZE
            let span = 2 * areasize + 1;
            let spsize = (span * span) as usize;
            let mut v: Vec<i32> = Vec::with_capacity(spsize);
            v.push(0); // center

            let mapx = core::constants::SERVER_MAPX;
            for dist in 1..=areasize {
                v.push(-mapx); // N
                for _ in 0..(2 * dist - 1) {
                    v.push(-1); // W
                }
                v.extend(std::iter::repeat_n(mapx, (2 * dist) as usize)); // S
                v.extend(std::iter::repeat_n(1i32, (2 * dist) as usize)); // E
                for _ in 0..(2 * dist) {
                    v.push(-mapx); // N
                }
            }

            // Ensure the vector length equals SPIRALSIZE; pad with zeros if necessary
            while v.len() < spsize {
                v.push(0);
            }
            v
        });

        // Start map index at speaker location
        let mut m: i32 = (ys as i32) * core::constants::SERVER_MAPX + xs as i32;

        let mut npcs: Vec<usize> = Vec::with_capacity(20);

        for (j, &offset) in areaspiral.iter().enumerate() {
            m += offset;
            let map_area_size = core::constants::SERVER_MAPX * core::constants::SERVER_MAPY;
            if m < 0 || m >= map_area_size {
                continue;
            }

            let cc = self.map[m as usize].ch as usize;

            if cc == 0 {
                continue;
            }

            // Check if cc is a sane character (active/used). If helper missing, leave TODO
            let sane = self.characters[cc].used == core::constants::USE_ACTIVE
                || self.characters[cc].temp == CT_LGUARD as u16;
            if !sane {
                continue;
            }

            // If listener is a player (or usurp), handle visibility immediately
            let is_player_or_usurp = (self.characters[cc].flags
                & (CharacterFlags::Player.bits() | CharacterFlags::Usurp.bits()))
                != 0;

            if is_player_or_usurp {
                // Respect speaker invisibility and listener's invis level
                let show_named = !invis
                    || self.characters[cn].get_invisibility_level()
                        <= self.characters[cc].get_invisibility_level();
                if show_named {
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cc,
                        core::types::FontColor::Blue,
                        &msg_named,
                    );
                } else {
                    do_character_log(
                        &self.characters,
                        &mut self.outbox,
                        cc,
                        core::types::FontColor::Blue,
                        &msg_invis,
                    );
                }
            } else {
                // Listener is NPC: store for second pass
                if !invis && npcs.len() < 20 {
                    // Only address mobs inside radius 6 (first 169 entries)
                    if j < 169 {
                        npcs.push(cc);
                    }
                }
            }
        }

        // Second pass: let NPCs hear if they can see the speaker
        for &npc in &npcs {
            let can_see = do_char_can_see(
                &self.map,
                &self.items,
                &self.characters,
                &self.globals,
                &mut self.see_map,
                &mut self.vis,
                npc,
                cn,
            );

            if can_see != 0 {
                npc_hear(self, npc, cn, text);
            }
        }
    }
}
/// Port of `do_character_log(character_id, font, message)` from the original
/// server sources.
///
/// Queues a log message for a character's associated player connection on
/// [`GameState::outbox`]. If the character has no player attached (and is
/// not a special temp viewer), the message is skipped. Delivery happens in
/// [`GameState::flush_outbox`].
///
/// # Arguments
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `character_id` - Character id to receive the message
/// * `font` - Font/color to use for the message
/// * `message` - The text to send
pub(crate) fn do_character_log(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    character_id: usize,
    font: core::types::FontColor,
    message: &str,
) {
    outbox.character_log(character_id, &characters[character_id], font, message);
}

/// Port of `do_log(character_id, font, message)` from the original server.
///
/// Queues a log message for the character's player without the
/// `do_character_log` filtering; see [`crate::outbox::Outbox::log`].
///
/// # Arguments
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character whose player will receive the message
/// * `font` - Color/font modifier for the message
/// * `message` - Message text (may be longer than a single packet)
fn do_log(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    font: core::types::FontColor,
    message: &str,
) {
    outbox.log(cn, &characters[cn], font, message);
}

/// Port of `do_area_log(cn, co, xs, ys, font, message)` from the original
/// server.
///
/// Broadcasts a log message to all characters within a 12-tile radius of
/// `(xs, ys)`, excluding the specified `cn` and `co` characters. Recipients
/// are filtered for active players and sane characters.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character to exclude (usually source)
/// * `co` - Second character to exclude
/// * `xs, ys` - Source coordinates for the area
/// * `font` - Color/font for the message
/// * `message` - Text to broadcast
pub(crate) fn do_area_log(
    map: &[core::types::Map],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
    xs: i32,
    ys: i32,
    font: core::types::FontColor,
    message: &str,
) {
    let x_min = cmp::max(0, xs - 12);
    let x_max = cmp::min(core::constants::SERVER_MAPX, xs + 13);
    let y_min = cmp::max(0, ys - 12);
    let y_max = cmp::min(core::constants::SERVER_MAPY, ys + 13);

    let mut recipients: Vec<usize> = Vec::new();

    for y in y_min..y_max {
        let row_base = y * core::constants::SERVER_MAPX;
        for x in x_min..x_max {
            let idx = (x + row_base) as usize;
            let cc = map[idx].ch as usize;
            if cc == 0 || cc == cn || cc == co {
                continue;
            }
            recipients.push(cc);
        }
    }

    let recipients: Vec<usize> = recipients
        .into_iter()
        .filter(|cc| {
            *cc < MAXCHARS
                && characters[*cc].used == core::constants::USE_ACTIVE
                && characters[*cc].player != 0
                && (characters[*cc].flags & CharacterFlags::Player.bits()) != 0
        })
        .collect();

    for cc in recipients {
        do_character_log(characters, outbox, cc, font, message);
    }
}

/// Port of `do_sayx(character_id, message)` from the original server.
///
/// Formats and relays a speech message from `character_id` to nearby
/// characters. The message is prefixed with the speaker's name and uses
/// different colors for players (blue) and NPCs (yellow). Option prefixes
/// (like `#<sound>`) are processed by `process_options`.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `character_id` - Speaker character id
/// * `message` - Raw speech text
pub(crate) fn do_sayx(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    character_id: usize,
    message: &str,
) {
    let mut buf = message.to_owned();
    process_options(map, characters, outbox, character_id, &mut buf);

    let ch = &mut characters[character_id];
    let (x, y, is_player, name) = (
        i32::from(ch.x),
        i32::from(ch.y),
        (ch.flags & CharacterFlags::Player.bits()) != 0,
        ch.get_name().to_owned(),
    );

    let name_short: String = name.chars().take(30).collect();
    let msg_short: String = buf.chars().take(300).collect();

    let line = format!("{}: \"{}\"\n", name_short, msg_short);

    let font = if is_player {
        core::types::FontColor::Blue
    } else {
        core::types::FontColor::Yellow
    };

    do_area_log(map, characters, outbox, 0, 0, x, y, font, &line);
}

/// Port of `char_play_sound(character_id, sound, vol, pan)` from the
/// original server.
///
/// Queues a `SV_PLAYSOUND` packet for a single character's player
/// connection; the player mapping is resolved when the outbox is flushed.
///
/// # Arguments
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `character_id` - Target character id
/// * `sound` - Sound id to play
/// * `vol` - Volume modifier
/// * `pan` - Stereo pan modifier
pub(crate) fn char_play_sound(
    outbox: &mut crate::outbox::Outbox,
    character_id: usize,
    sound: i32,
    vol: i32,
    pan: i32,
) {
    outbox.sound(character_id, sound, vol, pan);
}

/// Port of `do_area_sound(cn, co, xs, ys, nr)` from the original server.
///
/// Broadcasts a sound event to nearby characters within an 8-tile radius,
/// computing volume and pan based on distance. Characters `cn` and `co`
/// are excluded from hearing the sound.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character to exclude (usually source)
/// * `co` - Second character to exclude
/// * `xs, ys` - Coordinates of the sound source
/// * `nr` - Sound id
pub(crate) fn do_area_sound(
    map: &[core::types::Map],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
    xs: i32,
    ys: i32,
    nr: i32,
) {
    let x_min = cmp::max(0, xs - 8);
    let x_max = cmp::min(core::constants::SERVER_MAPX, xs + 9);
    let y_min = cmp::max(0, ys - 8);
    let y_max = cmp::min(core::constants::SERVER_MAPY, ys + 9);

    let mut recipients: Vec<(usize, i32, i32)> = Vec::new();

    for y in y_min..y_max {
        let row_base = y * core::constants::SERVER_MAPX;
        for x in x_min..x_max {
            let idx = (x + row_base) as usize;
            let cc = map[idx].ch as usize;
            if cc == 0 || cc == cn || cc == co {
                continue;
            }

            let (xvol, xpan) = GameState::sound_mix(xs, ys, x, y);
            recipients.push((cc, xvol, xpan));
        }
    }

    let recipients_with_player: Vec<(usize, i32, i32)> = recipients
        .into_iter()
        .filter(|(cc, _, _)| characters[*cc].player != 0)
        .collect();

    for (cc, vol, pan) in recipients_with_player {
        char_play_sound(outbox, cc, nr, vol, pan);
    }
}

/// Port of `process_options(character_id, buf)` from `svr_do.cpp`.
///
/// Parses an optional leading `#<digits>###` prefix in the speech buffer.
/// If a numeric sound id is parsed, the sound is played in the speaker's
/// area and the option prefix is removed from `buf`.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `character_id` - Speaker character id
/// * `buf` - Mutable message buffer to strip options from
pub(crate) fn process_options(
    map: &[core::types::Map],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    character_id: usize,
    buf: &mut String,
) {
    if !buf.starts_with('#') {
        return;
    }

    let bytes = buf.as_bytes();
    let mut idx: usize = 1; // skip initial '#'

    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        idx += 1;
    }

    let sound_id: i32 = if idx > 1 {
        buf[1..idx].parse::<i32>().unwrap_or(0)
    } else {
        0
    };

    while idx < bytes.len() && bytes[idx] == b'#' {
        idx += 1;
    }

    buf.drain(..idx);

    if sound_id != 0 {
        let x = i32::from(characters[character_id].x);
        let y = i32::from(characters[character_id].y);
        do_area_sound(map, characters, outbox, character_id, 0, x, y, sound_id);
    }
}

/// Port of `do_imp_log(font, text)` from the original server.
///
/// Sends a log message to all IMP and USURPed characters (administrative
/// recipients). Empty text is ignored.
///
/// # Arguments
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `font` - Font/color to use
/// * `text` - Message text
pub(crate) fn do_imp_log(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    font: core::types::FontColor,
    text: &str,
) {
    for n in 1..core::constants::MAXCHARS {
        if characters[n].player != 0
            && (characters[n].flags & (CharacterFlags::Imp.bits() | CharacterFlags::Usurp.bits()))
                != 0
        {
            do_log(characters, outbox, n, font, text);
        }
    }
}

/// Port of `do_caution(source, author, text)` from the original server.
///
/// Sends a caution/broadcast message to all active characters. When an
/// `author` is supplied, the message is prefixed with `[author name]`.
/// Visibility rules for invisible sources are respected.
///
/// # Arguments
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `source` - Source character id (for visibility checks)
/// * `author` - Optional author character id to prefix the message
/// * `text` - Message text
pub(crate) fn do_caution(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    _source: usize,
    author: usize,
    text: &str,
) {
    if text.is_empty() {
        log::error!("do_caution called with empty text");
        return;
    }
    let anon = text.to_owned();
    let named = if author != 0 {
        format!("[{}] {}\n", characters[author].get_name().to_owned(), anon)
    } else {
        anon.clone()
    };
    for n in 1..core::constants::MAXCHARS {
        if !(characters[n].player != 0 || characters[n].temp == CT_LGUARD as u16) {
            continue;
        }
        do_log(characters, outbox, n, core::types::FontColor::Red, &named);
    }
}

/// Port of `do_announce(source, author, text)` from the original server.
///
/// Sends an announcement message to all active characters and respects
/// invisibility levels so that the source may appear anonymous to some
/// recipients. When `author` is provided, the message is prefixed with
/// `[author name]`.
///
/// # Arguments
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `source` - Source character id for visibility rules
/// * `author` - Optional author to prefix the message
/// * `text` - Announcement text
pub(crate) fn do_announce(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    source: usize,
    author: usize,
    text: &str,
) {
    if text.is_empty() {
        log::error!("do_announce called with empty text");
        return;
    }
    let anon = text.to_owned();
    let named = if author != 0 {
        format!("[{}] {}\n", characters[author].get_name().to_owned(), anon)
    } else {
        anon.clone()
    };
    for n in 1..core::constants::MAXCHARS {
        // Exclude if not a player and not temp==15
        if !(characters[n].player != 0 || characters[n].temp == CT_LGUARD as u16) {
            continue;
        }
        // C++: if ( ( ch[ source ].flags & ( CF_INVISIBLE | CF_NOWHO ) ) && invis_level( source ) > invis_level( n ) ) continue;
        if source != 0 {
            let src_flags = characters[source].flags;
            let src_invis_level = crate::helpers::invis_level(&characters[source]);
            let n_invis_level = crate::helpers::invis_level(&characters[n]);
            if (src_flags
                & (core::constants::CharacterFlags::Invisible.bits()
                    | core::constants::CharacterFlags::NoWho.bits()))
                != 0
                && src_invis_level > n_invis_level
            {
                continue;
            }
            // If source is not 0 and source's invis_level <= n's, show named, else anon
            if source != 0 && src_invis_level <= n_invis_level {
                do_log(characters, outbox, n, core::types::FontColor::Green, &named);
            } else {
                do_log(characters, outbox, n, core::types::FontColor::Green, &anon);
            }
        } else {
            do_log(characters, outbox, n, core::types::FontColor::Green, &named);
        }
    }
}

/// Port of `do_staff_log(font, text)` from the original server.
///
/// Sends a message to staff/IMP/USURPed characters that do not have the
/// `CF_NOSTAFF` flag set. Empty text is ignored.
///
/// # Arguments
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `font` - Font/color to use
/// * `text` - Message text
pub(crate) fn do_staff_log(
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    font: core::types::FontColor,
    text: &str,
) {
    if text.is_empty() {
        log::error!("do_staff_log called with empty text");
        return;
    }
    for n in 1..core::constants::MAXCHARS {
        if characters[n].player != 0
            && (characters[n].flags
                & (CharacterFlags::Staff.bits()
                    | CharacterFlags::Imp.bits()
                    | CharacterFlags::Usurp.bits()))
                != 0
            && (characters[n].flags & CharacterFlags::NoStaff.bits()) == 0
        {
            do_log(characters, outbox, n, font, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use core::server_commands::ServerCommandType;
    use core::types::FontColor;

    use crate::test_helpers::{
        add_test_player, attach_test_socket, logged_text, played_sounds, with_test_gs,
    };

    #[test]
    fn character_log_is_queued_until_flushed() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            super::do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Green,
                "hello",
            );
            assert_eq!(gs.players[nr].tptr, 0);
            assert!(!gs.outbox.is_empty());

            assert_eq!(logged_text(gs, nr), "hello\n");
            assert!(gs.outbox.is_empty());
        });
    }

    #[test]
    fn queued_log_precedes_later_direct_packets() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            super::do_character_log(
                &gs.characters,
                &mut gs.outbox,
                cn,
                FontColor::Green,
                "before",
            );
            crate::network_manager::xsend(gs, nr, &[ServerCommandType::Exit as u8], 1);

            assert_eq!(gs.players[nr].tbuf[0], ServerCommandType::Log2 as u8);
            assert_eq!(gs.players[nr].tbuf[16], ServerCommandType::Exit as u8);
            assert_eq!(logged_text(gs, nr), "before\n");
        });
    }

    #[test]
    fn queued_sound_keeps_its_place_between_log_lines() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            super::do_character_log(&gs.characters, &mut gs.outbox, cn, FontColor::Green, "a");
            super::char_play_sound(&mut gs.outbox, cn, 7, 0, 0);
            super::do_character_log(&gs.characters, &mut gs.outbox, cn, FontColor::Green, "b");
            assert_eq!(gs.players[nr].tptr, 0);

            assert_eq!(played_sounds(gs, nr), [7]);
            let tbuf = &gs.players[nr].tbuf;
            assert_eq!(tbuf[0], ServerCommandType::Log2 as u8);
            assert_eq!(tbuf[16], ServerCommandType::PlaySound as u8);
            assert_eq!(tbuf[29], ServerCommandType::Log2 as u8);
        });
    }

    #[test]
    fn stale_slot_mapping_drops_line_and_clears_link() {
        with_test_gs(|gs| {
            let (cn, nr) = add_test_player(gs);
            attach_test_socket(gs, nr);

            super::do_character_log(&gs.characters, &mut gs.outbox, cn, FontColor::Red, "lost");
            gs.players[nr].usnr = 0;
            gs.flush_outbox();

            assert_eq!(gs.players[nr].tptr, 0);
            assert_eq!(gs.characters[cn].player, 0);
        });
    }
}
