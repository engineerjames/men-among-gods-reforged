//! Trust-On-First-Use (TOFU) certificate verification for self-signed servers.
//!
//! On the first connection to a given `host:port`, the SHA-256 fingerprint of
//! the server's leaf certificate is saved to a JSON file
//! (`mag_known_hosts.json`).  Subsequent connections accept a certificate only
//! if its fingerprint matches the stored value.  If the fingerprint changes,
//! the connection is rejected with an explanatory error.
//!
//! This module provides:
//! - [`TofuVerifier`] — a [`rustls::client::danger::ServerCertVerifier`] impl
//! - [`build_rustls_client_config`] — returns a `rustls::ClientConfig` using TOFU
//! - [`build_reqwest_client`] — returns a `reqwest::blocking::Client` using TOFU
//! - [`build_game_tls_connector`] — returns a `rustls::ClientConfig` for the game TCP

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use sha2::{Digest, Sha256};

use crate::automation::AutomationCapability;
use crate::preferences;

/// Captures details for a TLS fingerprint mismatch detected by TOFU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FingerprintMismatch {
    /// Host key used in `mag_known_hosts.json` (e.g. `127.0.0.1`).
    pub host: String,
    /// Previously trusted SHA-256 fingerprint (hex).
    pub expected_fingerprint: String,
    /// Newly presented SHA-256 fingerprint (hex).
    pub received_fingerprint: String,
}

/// Per-client slot for capturing a TLS fingerprint mismatch without racing
/// with concurrent background requests (such as server status or MOTD polls).
#[derive(Debug, Clone, Default)]
pub struct MismatchCapture {
    slot: Arc<Mutex<Option<FingerprintMismatch>>>,
}

impl MismatchCapture {
    /// Creates an empty mismatch capture slot.
    ///
    /// # Returns
    ///
    /// * A new empty [`MismatchCapture`].
    pub fn new() -> Self {
        Self {
            slot: Arc::new(Mutex::new(None)),
        }
    }

    /// Stores a newly detected fingerprint mismatch in this slot.
    fn store(&self, mismatch: FingerprintMismatch) {
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(mismatch);
        }
    }

    /// Clears any previously captured mismatch in this slot.
    fn clear(&self) {
        if let Ok(mut slot) = self.slot.lock() {
            *slot = None;
        }
    }

    /// Returns and clears the captured fingerprint mismatch, if any.
    ///
    /// # Returns
    ///
    /// * `Some(FingerprintMismatch)` when the associated verifier rejected a
    ///   changed certificate, or `None` otherwise.
    pub fn take(&self) -> Option<FingerprintMismatch> {
        self.slot.lock().ok().and_then(|mut slot| slot.take())
    }
}

/// Process-wide in-memory cache of `known_hosts.json`, serialized across all
/// concurrent TOFU verifiers and explicit `trust_fingerprint` updates.
fn shared_known_hosts() -> &'static Mutex<KnownHostsStore> {
    static STORE: OnceLock<Mutex<KnownHostsStore>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(KnownHostsStore::load()))
}

#[cfg(test)]
fn test_known_hosts_path() -> &'static Mutex<Option<PathBuf>> {
    static PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    PATH.get_or_init(|| Mutex::new(None))
}

/// Monotonic counter used to give temporary known-hosts files unique names.
static NEXT_KNOWN_HOSTS_TMP_ID: AtomicU64 = AtomicU64::new(0);

fn mismatch_slot() -> &'static Mutex<Option<FingerprintMismatch>> {
    static SLOT: OnceLock<Mutex<Option<FingerprintMismatch>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn store_fingerprint_mismatch(mismatch: FingerprintMismatch) {
    if let Ok(mut slot) = mismatch_slot().lock() {
        *slot = Some(mismatch);
    }
}

fn clear_fingerprint_mismatch() {
    if let Ok(mut slot) = mismatch_slot().lock() {
        *slot = None;
    }
}

/// Returns and clears the last captured TLS fingerprint mismatch.
///
/// # Returns
///
/// * `Some(FingerprintMismatch)` if a mismatch was captured on the most
///   recent failed TLS handshake.
/// * `None` when no mismatch is pending.
pub fn take_last_fingerprint_mismatch() -> Option<FingerprintMismatch> {
    mismatch_slot().lock().ok().and_then(|mut slot| slot.take())
}

/// Number of fingerprints trusted via [`trust_fingerprint`] this session.
static TRUST_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Returns a counter that increases each time the user trusts a new
/// fingerprint, so background pollers can retry requests that failed TOFU.
///
/// # Returns
///
/// * The current trust generation.
pub fn trust_generation() -> u64 {
    TRUST_GENERATION.load(Ordering::Relaxed)
}

/// When set, a changed certificate for a loopback host is trusted (and
/// persisted) instead of rejected. Only enabled by UI automation scripts
/// (`auto_accept_certs`).
static AUTO_TRUST_CHANGED_CERTS: AtomicBool = AtomicBool::new(false);

/// Enables automatic trust of changed loopback server certificates for the
/// rest of the process.
///
/// Intended for unattended UI automation runs only, where the local test
/// stack serves different self-signed certificates for the API and the game
/// server on the same host. Requiring an [`AutomationCapability`] (which only
/// the automation module can construct) keeps other code from calling this,
/// and the verifier only honours it for loopback hosts, so remote servers
/// always get the normal TOFU mismatch dialog. Every auto-trusted change is
/// logged as a warning.
///
/// # Arguments
///
/// * `_capability` - Proof that the caller is the UI automation driver.
pub(crate) fn enable_auto_trust_changed_certs(_capability: &AutomationCapability) {
    AUTO_TRUST_CHANGED_CERTS.store(true, Ordering::Relaxed);
}

/// Returns whether `host` (a known-hosts key) refers to this machine.
///
/// # Arguments
///
/// * `host` - IP address or DNS name the certificate was presented for.
///
/// # Returns
///
/// * `true` for `localhost` and any loopback IPv4/IPv6 address.
fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Persists a trusted fingerprint for `host` in `mag_known_hosts.json`.
///
/// # Arguments
///
/// * `host` - Host key used by TOFU (e.g. `127.0.0.1`).
/// * `fingerprint` - New SHA-256 fingerprint (hex) to trust.
///
/// # Returns
///
/// * `Ok(())` on success.
/// * `Err(String)` if the known-hosts file cannot be updated.
pub fn trust_fingerprint(host: &str, fingerprint: &str) -> Result<(), String> {
    let host = host.trim();
    let fingerprint = fingerprint.trim().to_ascii_lowercase();

    if host.is_empty() {
        return Err("Host is empty".to_owned());
    }
    if fingerprint.is_empty() {
        return Err("Fingerprint is empty".to_owned());
    }

    let mut store = shared_known_hosts()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut updated = store.clone();
    updated.hosts.insert(host.to_owned(), fingerprint);
    updated.save()?;
    *store = updated;
    TRUST_GENERATION.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

fn ensure_crypto_provider_installed() -> Result<(), String> {
    if rustls::crypto::CryptoProvider::get_default().is_some() {
        return Ok(());
    }

    if rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .is_ok()
    {
        return Ok(());
    }

    if rustls::crypto::CryptoProvider::get_default().is_some() {
        return Ok(());
    }

    Err("Failed to initialize rustls crypto provider".to_owned())
}

// ---------------------------------------------------------------------------
// Fingerprint store
// ---------------------------------------------------------------------------

/// Persistent mapping of `"host:port"` --> SHA-256 hex fingerprint.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
struct KnownHostsStore {
    hosts: HashMap<String, String>,
}

impl KnownHostsStore {
    fn path() -> PathBuf {
        #[cfg(test)]
        if let Some(override_path) = test_known_hosts_path()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return override_path;
        }
        crate::preferences::known_hosts_file_path()
    }

    fn load() -> Self {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(data) => serde_json::from_str(&data).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    fn save(&self) -> Result<(), String> {
        let path = Self::path();
        let data = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialise known-hosts: {e}"))?;
        let tmp_id = NEXT_KNOWN_HOSTS_TMP_ID.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.{}.{tmp_id}.tmp", std::process::id()));
        fs::write(&tmp, &data).map_err(|e| {
            format!(
                "Failed to write known-hosts tmp file '{}': {e}",
                tmp.display()
            )
        })?;
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "Failed to update known-hosts file '{}': {e}",
                path.display()
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// TOFU verifier
// ---------------------------------------------------------------------------

/// A [`ServerCertVerifier`] that implements Trust-On-First-Use.
#[derive(Debug)]
pub struct TofuVerifier {
    /// Optional per-client mismatch capture; when `None`, mismatches are
    /// reported via the process-wide slot for backwards compatibility.
    capture: Option<MismatchCapture>,
}

impl Default for TofuVerifier {
    fn default() -> Self {
        Self::new()
    }
}

impl TofuVerifier {
    /// Create a new verifier that reports mismatches to the process-wide slot.
    ///
    /// # Returns
    ///
    /// * A new instance configured by `new`.
    pub fn new() -> Self {
        Self { capture: None }
    }

    /// Create a new verifier that reports mismatches only to `capture`.
    ///
    /// # Arguments
    ///
    /// * `capture` - Per-client slot receiving any detected mismatch.
    ///
    /// # Returns
    ///
    /// * A new [`TofuVerifier`] bound to `capture`.
    pub fn with_mismatch_capture(capture: MismatchCapture) -> Self {
        Self {
            capture: Some(capture),
        }
    }

    /// Record a mismatch in either the per-client slot or the process-wide slot.
    fn record_mismatch(&self, mismatch: FingerprintMismatch) {
        if let Some(capture) = &self.capture {
            capture.store(mismatch);
        } else {
            store_fingerprint_mismatch(mismatch);
        }
    }

    /// Clear any previous mismatch in either the per-client slot or the
    /// process-wide slot.
    fn clear_mismatch(&self) {
        if let Some(capture) = &self.capture {
            capture.clear();
        } else {
            clear_fingerprint_mismatch();
        }
    }

    /// Compute the SHA-256 fingerprint (hex-encoded) of a DER certificate.
    fn fingerprint(cert: &CertificateDer<'_>) -> String {
        let mut hasher = Sha256::new();
        hasher.update(cert.as_ref());
        hex_encode(&hasher.finalize())
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl ServerCertVerifier for TofuVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let fp = Self::fingerprint(end_entity);
        let key = match server_name {
            ServerName::DnsName(dns) => dns.as_ref().to_owned(),
            ServerName::IpAddress(ip) => format!("{}", std::net::IpAddr::from(*ip)),
            _ => "unknown".to_owned(),
        };

        let mut store = shared_known_hosts()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(saved) = store.hosts.get(&key) {
            if *saved == fp {
                self.clear_mismatch();
                log::debug!("TOFU: fingerprint match for {key}");
                return Ok(ServerCertVerified::assertion());
            }

            let auto_trust = AUTO_TRUST_CHANGED_CERTS.load(Ordering::Relaxed);
            let loopback = is_loopback_host(&key);
            if auto_trust && !loopback {
                log::warn!("TOFU: auto-trust ignored for non-loopback host {key}");
            }
            if auto_trust && loopback {
                log::warn!(
                    "TOFU: fingerprint changed for {key} (stored={saved}, received={fp}); \
                     auto-trusting it for UI automation"
                );
                let mut updated = store.clone();
                updated.hosts.insert(key, fp);
                if let Err(e) = updated.save() {
                    log::error!("TOFU: failed to persist known-hosts: {e}");
                }
                *store = updated;
                self.clear_mismatch();
                return Ok(ServerCertVerified::assertion());
            }

            self.record_mismatch(FingerprintMismatch {
                host: key.clone(),
                expected_fingerprint: saved.clone(),
                received_fingerprint: fp.clone(),
            });

            log::error!(
                "TOFU: fingerprint MISMATCH for {key}! \
                 stored={saved}, received={fp}"
            );
            return Err(Error::General(format!(
                "Server certificate for '{key}' has changed!\n\
                 Expected fingerprint: {saved}\n\
                 Received fingerprint: {fp}\n\
                 This may indicate a man-in-the-middle attack.\n\
                 If the server certificate was intentionally rotated, \
                 delete '{}' and reconnect.",
                preferences::known_hosts_file_path().display()
            )));
        }

        // First connection — trust and save
        log::info!("TOFU: first connection to {key}, saving fingerprint {fp}");
        store.hosts.insert(key, fp);
        if let Err(e) = store.save() {
            log::error!("TOFU: failed to persist known-hosts: {e}");
        }
        self.clear_mismatch();

        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        // We trust the certificate via TOFU; accept signature as-is.
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::ECDSA_NISTP521_SHA512,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
            SignatureScheme::ED448,
        ]
    }
}

// ---------------------------------------------------------------------------
// Public helpers
// ---------------------------------------------------------------------------

fn build_rustls_client_config_with_verifier(verifier: Arc<TofuVerifier>) -> ClientConfig {
    if let Err(err) = ensure_crypto_provider_installed() {
        panic!("{err}");
    }

    ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs supports the default TLS protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth()
}

/// Build a `rustls::ClientConfig` that uses the shared TOFU verifier.
///
/// # Returns
///
/// * Value returned by `build_rustls_client_config`.
///
/// # Panics
///
/// * If the rustls crypto provider cannot be installed or does not support
///   the safe default protocol versions.
pub fn build_rustls_client_config() -> ClientConfig {
    build_rustls_client_config_with_verifier(Arc::new(TofuVerifier::new()))
}

/// Build a `rustls::ClientConfig` whose TOFU verifier records certificate
/// mismatches into an isolated [`MismatchCapture`] instead of the process-wide
/// slot.
///
/// # Returns
///
/// * `(ClientConfig, MismatchCapture)` pair for the caller's exclusive use.
///
/// # Panics
///
/// * If the rustls crypto provider cannot be installed or does not support
///   the safe default protocol versions.
pub fn build_rustls_client_config_with_mismatch_capture() -> (ClientConfig, MismatchCapture) {
    let capture = MismatchCapture::new();
    let verifier = Arc::new(TofuVerifier::with_mismatch_capture(capture.clone()));
    (build_rustls_client_config_with_verifier(verifier), capture)
}

/// Build a `reqwest::blocking::Client` that uses TOFU for HTTPS and captures
/// any certificate mismatch into an isolated [`MismatchCapture`].
///
/// # Arguments
///
/// * `timeout` - Per-request timeout applied to the constructed client.
///
/// # Returns
///
/// * `Ok((client, capture))` on success, or `Err` with failure details.
pub fn build_reqwest_client_with_mismatch_capture(
    timeout: std::time::Duration,
) -> Result<(reqwest::blocking::Client, MismatchCapture), String> {
    let (tls_config, capture) = build_rustls_client_config_with_mismatch_capture();
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .use_preconfigured_tls(tls_config)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
    Ok((client, capture))
}

/// Build a `reqwest::blocking::Client` that uses TOFU for HTTPS.
///
/// # Arguments
///
/// * `timeout` - Per-request timeout applied to the constructed client.
///
/// # Returns
///
/// * `Ok` when `build_reqwest_client_with_timeout` succeeds, or `Err` with failure details.
pub fn build_reqwest_client_with_timeout(
    timeout: std::time::Duration,
) -> Result<reqwest::blocking::Client, String> {
    let tls_config = build_rustls_client_config();
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .use_preconfigured_tls(tls_config)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

/// Build a `reqwest::blocking::Client` that uses TOFU for HTTPS.
///
/// # Returns
///
/// * `Ok` when `build_reqwest_client` succeeds, or `Err` with failure details.
pub fn build_reqwest_client() -> Result<reqwest::blocking::Client, String> {
    build_reqwest_client_with_timeout(std::time::Duration::from_secs(10))
}

/// Build a `rustls::ClientConnection` for wrapping a game-server TCP stream.
///
/// # Arguments
///
/// * `host` - Value passed to `build_game_tls_connector`.
///
/// # Returns
///
/// * `Ok` when `build_game_tls_connector` succeeds, or `Err` with failure details.
pub fn build_game_tls_connector(host: &str) -> Result<rustls::ClientConnection, String> {
    let config = Arc::new(build_rustls_client_config());
    let server_name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|e| format!("Invalid server name '{host}': {e}"))?;
    rustls::ClientConnection::new(config, server_name)
        .map_err(|e| format!("TLS ClientConnection::new failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn cwd_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn unique_test_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::from_secs(0))
            .as_nanos();
        std::env::temp_dir().join(format!(
            "mag-reforged-{prefix}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn unique_test_host(prefix: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::from_secs(0))
            .as_nanos();
        format!("{prefix}-{}-{nanos}.local", std::process::id())
    }

    fn with_temp_cwd<F>(prefix: &str, f: F)
    where
        F: FnOnce(&Path),
    {
        let _guard = cwd_test_lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let original_cwd = std::env::current_dir().unwrap();
        let test_dir = unique_test_dir(prefix);
        std::fs::create_dir_all(&test_dir).unwrap();
        std::env::set_current_dir(&test_dir).unwrap();
        {
            let mut override_path = test_known_hosts_path()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *override_path = Some(test_dir.join("known_hosts.json"));
        }
        {
            let mut store = shared_known_hosts()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *store = KnownHostsStore::default();
        }

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&test_dir)));

        {
            let mut override_path = test_known_hosts_path()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *override_path = None;
        }
        std::env::set_current_dir(original_cwd).unwrap();
        let _ = std::fs::remove_dir_all(&test_dir);

        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    #[test]
    fn installs_crypto_provider_idempotently() {
        ensure_crypto_provider_installed().unwrap();
        ensure_crypto_provider_installed().unwrap();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    #[test]
    fn hex_encode_outputs_lowercase_hex() {
        assert_eq!(hex_encode(&[0x00, 0x0f, 0xab, 0xff]), "000fabff");
    }

    #[test]
    fn tofu_verifier_accepts_first_seen_and_matching_cert() {
        with_temp_cwd("tofu-match", |_| {
            let verifier = TofuVerifier::new();
            let cert = CertificateDer::from(vec![1, 2, 3, 4, 5]);
            let server_name = ServerName::try_from(unique_test_host("tofu-accept")).unwrap();

            let first = verifier.verify_server_cert(
                &cert,
                &[],
                &server_name,
                &[],
                UnixTime::since_unix_epoch(Duration::from_secs(0)),
            );
            assert!(first.is_ok());

            let second = verifier.verify_server_cert(
                &cert,
                &[],
                &server_name,
                &[],
                UnixTime::since_unix_epoch(Duration::from_secs(1)),
            );
            assert!(second.is_ok());
        });
    }

    #[test]
    fn tofu_verifier_rejects_changed_cert_for_same_host() {
        with_temp_cwd("tofu-mismatch", |_| {
            let verifier = TofuVerifier::new();
            let cert_a = CertificateDer::from(vec![10, 20, 30]);
            let cert_b = CertificateDer::from(vec![40, 50, 60]);
            let server_name = ServerName::try_from(unique_test_host("tofu-mismatch")).unwrap();

            verifier
                .verify_server_cert(
                    &cert_a,
                    &[],
                    &server_name,
                    &[],
                    UnixTime::since_unix_epoch(Duration::from_secs(0)),
                )
                .unwrap();

            let changed = verifier.verify_server_cert(
                &cert_b,
                &[],
                &server_name,
                &[],
                UnixTime::since_unix_epoch(Duration::from_secs(1)),
            );
            assert!(changed.is_err());
        });
    }

    /// Enables auto-trust for the lifetime of the guard (tests only).
    struct AutoTrustGuard;

    impl AutoTrustGuard {
        fn enable() -> Self {
            enable_auto_trust_changed_certs(&AutomationCapability::for_tests());
            Self
        }
    }

    impl Drop for AutoTrustGuard {
        fn drop(&mut self) {
            AUTO_TRUST_CHANGED_CERTS.store(false, Ordering::Relaxed);
        }
    }

    /// A loopback address unique to this test run, so the process-wide
    /// known-hosts store never collides with real `127.0.0.1` entries.
    fn unique_loopback_host() -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::from_secs(0))
            .as_nanos();
        format!(
            "127.{}.{}.{}",
            std::process::id() % 250 + 1,
            (nanos >> 8) % 250 + 1,
            nanos % 250 + 1
        )
    }

    #[test]
    fn auto_trust_accepts_and_persists_changed_loopback_cert() {
        with_temp_cwd("tofu-auto-trust", |_| {
            let verifier = TofuVerifier::new();
            let cert_a = CertificateDer::from(vec![7, 8, 9]);
            let cert_b = CertificateDer::from(vec![9, 8, 7]);
            let host = unique_loopback_host();
            let server_name = ServerName::try_from(host.clone()).unwrap();
            let now = UnixTime::since_unix_epoch(Duration::from_secs(0));

            verifier
                .verify_server_cert(&cert_a, &[], &server_name, &[], now)
                .unwrap();

            {
                let _auto_trust = AutoTrustGuard::enable();
                assert!(
                    verifier
                        .verify_server_cert(&cert_b, &[], &server_name, &[], now)
                        .is_ok()
                );
            }

            // The new fingerprint was persisted: it now passes normal TOFU
            // checks and the original certificate is the one rejected.
            assert!(
                verifier
                    .verify_server_cert(&cert_b, &[], &server_name, &[], now)
                    .is_ok()
            );
            assert!(
                verifier
                    .verify_server_cert(&cert_a, &[], &server_name, &[], now)
                    .is_err()
            );
            let saved = KnownHostsStore::load();
            assert_eq!(
                saved.hosts.get(&host),
                Some(&TofuVerifier::fingerprint(&cert_b))
            );
        });
    }

    #[test]
    fn auto_trust_still_rejects_changed_remote_cert() {
        with_temp_cwd("tofu-auto-trust-remote", |_| {
            let _auto_trust = AutoTrustGuard::enable();
            let verifier = TofuVerifier::new();
            let cert_a = CertificateDer::from(vec![4, 5, 6]);
            let cert_b = CertificateDer::from(vec![6, 5, 4]);
            let host = unique_test_host("tofu-auto-trust-remote");
            let server_name = ServerName::try_from(host).unwrap();
            let now = UnixTime::since_unix_epoch(Duration::from_secs(0));

            verifier
                .verify_server_cert(&cert_a, &[], &server_name, &[], now)
                .unwrap();
            assert!(
                verifier
                    .verify_server_cert(&cert_b, &[], &server_name, &[], now)
                    .is_err()
            );
        });
    }

    #[test]
    fn is_loopback_host_only_matches_this_machine() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.44.3.9"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("LocalHost"));
        assert!(!is_loopback_host("10.0.0.5"));
        assert!(!is_loopback_host("play.example.com"));
        assert!(!is_loopback_host("localhost.example.com"));
    }

    #[test]
    fn scoped_mismatch_capture_does_not_clobber_global_slot() {
        with_temp_cwd("tofu-scoped-capture", |_| {
            let _ = take_last_fingerprint_mismatch();
            let host = unique_test_host("tofu-scoped");
            let server_name = ServerName::try_from(host.clone()).unwrap();
            let cert_a = CertificateDer::from(vec![1, 3, 5]);
            let cert_b = CertificateDer::from(vec![2, 4, 6]);

            let capture = MismatchCapture::new();
            let verifier = TofuVerifier::with_mismatch_capture(capture.clone());

            verifier
                .verify_server_cert(
                    &cert_a,
                    &[],
                    &server_name,
                    &[],
                    UnixTime::since_unix_epoch(Duration::from_secs(0)),
                )
                .unwrap();

            assert!(
                verifier
                    .verify_server_cert(
                        &cert_b,
                        &[],
                        &server_name,
                        &[],
                        UnixTime::since_unix_epoch(Duration::from_secs(1)),
                    )
                    .is_err()
            );

            // Global slot remains untouched; scoped capture holds the mismatch.
            assert!(take_last_fingerprint_mismatch().is_none());
            let mismatch = capture.take().expect("scoped mismatch should be captured");
            assert_eq!(mismatch.host, host);
            assert!(capture.take().is_none());

            // Trusting the new fingerprint is immediately visible to the
            // existing verifier without restarting or rebuilding it.
            trust_fingerprint(&mismatch.host, &mismatch.received_fingerprint).unwrap();
            assert!(
                verifier
                    .verify_server_cert(
                        &cert_b,
                        &[],
                        &server_name,
                        &[],
                        UnixTime::since_unix_epoch(Duration::from_secs(2)),
                    )
                    .is_ok()
            );
        });
    }
}
