//! TLS configuration and stream abstraction for the game server.
//!
//! Live connections are owned by [`crate::network_io::NetworkIoWorker`] and
//! referenced from `ServerPlayer` via [`GameStream::Offloaded`]. Unit tests
//! continue to construct [`GameStream::Plain`] directly without spinning up
//! the background worker.

#[cfg(test)]
use socket2::SockRef;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;

#[cfg(test)]
const GAME_SOCKET_BUFFER_BYTES: usize = 65_536;

/// Applies game TCP options to an accepted client stream.
///
/// These options mirror the meaningful legacy server socket flags while keeping
/// failures non-fatal, matching the old unchecked `setsockopt` behavior.
///
/// # Arguments
///
/// * `stream` - Accepted TCP stream before TLS wrapping.
#[cfg(test)]
pub(crate) fn configure_accepted_tcp_stream(stream: &TcpStream) {
    if let Err(err) = stream.set_nodelay(true) {
        log::warn!("Failed to set TCP_NODELAY on game socket: {err}");
    }

    let socket = SockRef::from(stream);
    if let Err(err) = socket.set_send_buffer_size(GAME_SOCKET_BUFFER_BYTES) {
        log::warn!("Failed to set SO_SNDBUF on game socket: {err}");
    }
    if let Err(err) = socket.set_recv_buffer_size(GAME_SOCKET_BUFFER_BYTES) {
        log::warn!("Failed to set SO_RCVBUF on game socket: {err}");
    }
    if let Err(err) = socket.set_keepalive(true) {
        log::warn!("Failed to set SO_KEEPALIVE on game socket: {err}");
    }
}

/// A game-server connection handle stored on `ServerPlayer`.
pub enum GameStream {
    /// Unencrypted TCP connection (used in unit tests).
    #[cfg_attr(not(test), allow(dead_code))]
    Plain(TcpStream),
    /// Connection owned by the background [`crate::network_io::NetworkIoWorker`],
    /// identified by a monotonically increasing session connection ID.
    Offloaded(u64),
}

impl GameStream {
    /// Returns the background I/O connection ID when this stream is offloaded.
    pub fn offloaded_conn_id(&self) -> Option<u64> {
        match self {
            GameStream::Offloaded(id) => Some(*id),
            GameStream::Plain(_) => None,
        }
    }

    /// Shuts down the underlying game connection.
    ///
    /// # Arguments
    ///
    /// * `how` - Value passed to `shutdown`.
    pub fn shutdown(&mut self, how: Shutdown) -> io::Result<()> {
        match self {
            GameStream::Plain(s) => s.shutdown(how),
            GameStream::Offloaded(_) => Ok(()),
        }
    }
}

impl Read for GameStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            GameStream::Plain(s) => s.read(buf),
            GameStream::Offloaded(_) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "offloaded stream I/O is handled by the network worker",
            )),
        }
    }
}

impl Write for GameStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            GameStream::Plain(s) => s.write(buf),
            GameStream::Offloaded(_) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "offloaded stream I/O is handled by the network worker",
            )),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            GameStream::Plain(s) => s.flush(),
            GameStream::Offloaded(_) => Ok(()),
        }
    }
}

/// Loads a TLS `ServerConfig` from PEM cert-chain and private-key files.
///
/// Both `SERVER_TLS_CERT` and `SERVER_TLS_KEY` environment variables are
/// required; the server refuses to start without them.
///
/// # Returns
///
/// * `Ok` when `load_tls_config` succeeds, or `Err` with failure details.
pub fn load_tls_config() -> Result<Arc<rustls::ServerConfig>, String> {
    let cert_path = std::env::var("SERVER_TLS_CERT")
        .ok()
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| {
            "SERVER_TLS_CERT environment variable is required (TLS is mandatory)".to_owned()
        })?;
    let key_path = std::env::var("SERVER_TLS_KEY")
        .ok()
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| {
            "SERVER_TLS_KEY environment variable is required (TLS is mandatory)".to_owned()
        })?;

    let cert_file = std::fs::File::open(&cert_path)
        .map_err(|e| format!("Cannot open TLS cert file '{cert_path}': {e}"))?;
    let key_file = std::fs::File::open(&key_path)
        .map_err(|e| format!("Cannot open TLS key file '{key_path}': {e}"))?;

    let certs: Vec<rustls::pki_types::CertificateDer<'static>> =
        rustls_pemfile::certs(&mut std::io::BufReader::new(cert_file))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to parse TLS cert '{cert_path}': {e}"))?;

    let key = rustls_pemfile::private_key(&mut std::io::BufReader::new(key_file))
        .map_err(|e| format!("Failed to parse TLS key '{key_path}': {e}"))?
        .ok_or_else(|| format!("No private key found in '{key_path}'"))?;

    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("Invalid TLS protocol configuration: {e}"))?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .map_err(|e| format!("Invalid TLS configuration: {e}"))?;

    Ok(Arc::new(config))
}
