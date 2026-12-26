use core::{
    constants::{CharacterFlags, ST_NORMAL, USE_ACTIVE},
    server_commands::ServerCommandType,
    string_operations::write_ascii_into_fixed,
};
use std::net::{TcpListener, TcpStream};

use crate::game_state::GameState;
use crate::tls::GameStream;

/// Run a test closure with a freshly initialized in-memory `GameState`.
///
/// `GameState` owns large fixed-size visibility buffers, so tests create it on
/// a dedicated 8 MiB stack to avoid stack overflows on the default test stack.
///
/// # Arguments
///
/// * `f` - Closure that receives mutable access to a fresh `GameState`.
///
/// # Returns
///
/// * The closure's return value.
pub(crate) fn with_test_gs<F, R>(f: F) -> R
where
    F: FnOnce(&mut GameState) -> R + Send + 'static,
    R: Send + 'static,
{
    std::thread::Builder::new()
        .name("server-test-gamestate".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let mut gs = GameState::new();
            f(&mut gs)
        })
        .expect("failed to spawn GameState test thread")
        .join()
        .expect("GameState test thread panicked")
}

/// Create a linked player slot and character slot for command-handler tests.
///
/// # Arguments
///
/// * `gs` - Active test game state.
///
/// # Returns
///
/// * `(character_id, player_id)` for the linked test entities.
pub(crate) fn add_test_player(gs: &mut GameState) -> (usize, usize) {
    let cn = 1;
    let nr = 1;

    gs.players[nr].state = ST_NORMAL;
    gs.players[nr].usnr = cn;
    gs.players[nr].lasttick = 0;
    gs.players[nr].lasttick2 = 0;
    gs.players[nr].ltick = 0;
    gs.players[nr].rtick = 0;

    let ch = &mut gs.characters[cn];
    *ch = core::types::Character::default();
    ch.used = USE_ACTIVE;
    ch.flags = CharacterFlags::Player.bits();
    ch.player = nr as i32;
    ch.x = 10;
    ch.y = 10;
    ch.tox = 10;
    ch.toy = 10;
    ch.frx = 10;
    ch.fry = 10;
    write_ascii_into_fixed(&mut ch.name, "Tester");
    write_ascii_into_fixed(&mut ch.reference, "Tester");

    (cn, nr)
}

/// Attach a connected loopback socket so `xsend` buffers log packets for a player.
///
/// # Arguments
///
/// * `gs` - Active test game state.
/// * `nr` - Player slot receiving the socket.
///
/// # Panics
///
/// * Panics if the loopback listener or connection cannot be created.
pub(crate) fn attach_test_socket(gs: &mut GameState, nr: usize) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let addr = listener.local_addr().expect("listener addr");
    let client = TcpStream::connect(addr).expect("connect client");
    let (server, _) = listener.accept().expect("accept client");
    drop(client);
    gs.players[nr].sock = Some(GameStream::Plain(server));
}

/// Split a player's queued tick buffer into packets, sized by their command byte.
///
/// Sound packets are 13 bytes; every other packet is treated as 16 bytes.
///
/// # Arguments
///
/// * `gs` - Active test game state.
/// * `nr` - Player slot whose outgoing buffer is inspected.
///
/// # Returns
///
/// * The queued packets in order.
fn queued_packets(gs: &GameState, nr: usize) -> Vec<&[u8]> {
    let mut rest = &gs.players[nr].tbuf[..gs.players[nr].tptr];
    let mut packets = Vec::new();
    while !rest.is_empty() {
        let len = if rest[0] == ServerCommandType::PlaySound as u8 {
            13
        } else {
            16
        };
        let (packet, tail) = rest.split_at(len.min(rest.len()));
        packets.push(packet);
        rest = tail;
    }
    packets
}

/// Collect the chat-log text queued for a player since the last tick flush.
///
/// Delivers pending outbox lines first so they appear in the tick buffer.
///
/// # Arguments
///
/// * `gs` - Active test game state.
/// * `nr` - Player slot whose outgoing buffer is inspected.
///
/// # Returns
///
/// * Concatenated text of all queued `Log*` packets.
pub(crate) fn logged_text(gs: &mut GameState, nr: usize) -> String {
    gs.flush_outbox();
    let mut bytes = Vec::new();
    for packet in queued_packets(gs, nr) {
        let log_start = ServerCommandType::Log0 as u8;
        if (log_start..=log_start + 3).contains(&packet[0]) {
            bytes.extend(packet[1..].iter().copied().filter(|b| *b != 0));
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Collect the sound effects queued for a player since the last tick flush,
/// delivering any outbox entries first.
///
/// # Arguments
///
/// * `gs` - Active test game state.
/// * `nr` - Player slot whose outgoing buffer is inspected.
///
/// # Returns
///
/// * The sound number of every queued `PlaySound` packet, in order.
pub(crate) fn played_sounds(gs: &mut GameState, nr: usize) -> Vec<i32> {
    gs.flush_outbox();
    queued_packets(gs, nr)
        .into_iter()
        .filter(|packet| packet[0] == ServerCommandType::PlaySound as u8 && packet.len() >= 5)
        .map(|packet| i32::from_le_bytes(packet[1..5].try_into().expect("four bytes")))
        .collect()
}

/// Discard everything sent to a player so far, including outbox lines that
/// have not been delivered to the tick buffer yet.
///
/// # Arguments
///
/// * `gs` - Active test game state.
/// * `nr` - Player slot whose outgoing buffer is cleared.
pub(crate) fn clear_sent(gs: &mut GameState, nr: usize) {
    gs.flush_outbox();
    gs.players[nr].tptr = 0;
}

/// Number of tick-buffer bytes sent to a player, after delivering pending
/// outbox lines.
///
/// # Arguments
///
/// * `gs` - Active test game state.
/// * `nr` - Player slot whose outgoing buffer is inspected.
///
/// # Returns
///
/// * The player's `tptr` once the outbox has been flushed.
pub(crate) fn sent_len(gs: &mut GameState, nr: usize) -> usize {
    gs.flush_outbox();
    gs.players[nr].tptr
}

/// Overwrite a player's incoming packet buffer for a direct handler call.
///
/// # Arguments
///
/// * `gs` - Active test game state.
/// * `nr` - Player slot receiving the packet bytes.
/// * `data` - Raw command payload to copy into `inbuf`.
pub(crate) fn write_inbuf(gs: &mut GameState, nr: usize, data: &[u8]) {
    gs.players[nr].inbuf.fill(0);
    let len = data.len().min(gs.players[nr].inbuf.len());
    gs.players[nr].inbuf[..len].copy_from_slice(&data[..len]);
    gs.players[nr].in_len = len;
}
