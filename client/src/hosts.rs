/// Returns the base URL for the account/auth API.
///
/// Reads the `MAG_API_URL` environment variable. If unset or empty, falls
/// back to `<server_url>:5554`.
///
/// # Returns
/// * A `String` such as `"https://127.0.0.1:5554"`.
pub fn get_api_base_url() -> String {
    std::env::var("MAG_API_URL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| get_server_url() + ":5554")
}

/// Builds an API base URL from a raw server IP or hostname.
///
/// Accepts values already prefixed with `https://` (trailing slash and port
/// are normalized) or bare hostnames/IPs, to which `:5554` is appended.
/// Rejects `http://` because the client requires TLS.
///
/// # Arguments
/// * `host` - Server IP/hostname, with or without `https://` scheme.
///
/// # Returns
/// * `Some(url)` when the input is valid.
/// * `None` when the input uses `http://` or is empty.
pub fn build_api_base_url(host: &str) -> Option<String> {
    let host = host.trim();
    if host.is_empty() {
        return None;
    }

    if let Some(rest) = host.strip_prefix("https://") {
        return Some(format!("https://{}", rest.trim_end_matches('/')));
    }

    if host.starts_with("http://") {
        return None;
    }

    let trimmed = host.trim_end_matches('/');
    if reqwest::Url::parse(&format!("https://{trimmed}"))
        .ok()
        .is_some_and(|url| url.port().is_some())
    {
        return Some(format!("https://{trimmed}"));
    }

    Some(format!("https://{trimmed}:5554"))
}

/// Extracts the hostname from an API base URL.
///
/// # Arguments
/// * `base_url` - API base URL such as `https://127.0.0.1:5554`.
///
/// # Returns
/// * `Some(host)` when parsing succeeds.
/// * `None` when the URL cannot be parsed or has no host.
pub fn get_host_from_api_base_url(base_url: &str) -> Option<String> {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
}

/// Builds the server base URL from `MAG_BASE_URL`, falling back to
/// `https://<server_ip>` when the variable is unset.
///
/// # Returns
/// * A `String` like `"https://127.0.0.1"`.
fn get_server_url() -> String {
    std::env::var("MAG_BASE_URL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("https://{}", get_server_ip()))
}

/// Returns whether the client was launched via `cargo run`.
///
/// Cargo sets `CARGO_MANIFEST_DIR` for the child process at runtime, so this
/// is `false` for installed/packaged binaries regardless of build profile.
///
/// # Returns
///
/// * `true` when running under cargo.
pub fn is_cargo_run() -> bool {
    std::env::var_os("CARGO_MANIFEST_DIR").is_some()
}

/// Returns the raw server IP address or hostname.
///
/// Reads `MAG_SERVER_IP`, falling back to [`default_server_ip`].
///
/// # Returns
/// * A `String` containing the IP or hostname.
pub fn get_server_ip() -> String {
    std::env::var("MAG_SERVER_IP")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default_server_ip().to_owned())
}

/// Returns the default server hostname.
///
/// `cargo run` defaults to localhost for local development; everything else
/// defaults to the public game host.
///
/// # Returns
///
/// * The default server IP or hostname.
pub fn default_server_ip() -> &'static str {
    if is_cargo_run() {
        "127.0.0.1"
    } else {
        "menamonggods.ddns.net"
    }
}

/// Returns server host choices for the login-screen combo box.
///
/// The first entry is always [`get_server_ip`], so `MAG_SERVER_IP` and the
/// cargo/production default remain the initial login value. Local and production
/// hosts are also included as alternate choices, with duplicates removed.
///
/// # Returns
///
/// * A non-empty list of server IP or hostname choices.
pub fn server_ip_options() -> Vec<String> {
    let mut options = Vec::new();

    for candidate in [
        get_server_ip(),
        "127.0.0.1".to_owned(),
        "menamonggods.ddns.net".to_owned(),
    ] {
        if !options.iter().any(|option| option == &candidate) {
            options.push(candidate);
        }
    }

    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_api_base_url_handles_hosts_ports_and_schemes() {
        assert_eq!(
            build_api_base_url("127.0.0.1"),
            Some("https://127.0.0.1:5554".to_owned())
        );
        assert_eq!(
            build_api_base_url("127.0.0.1:8443"),
            Some("https://127.0.0.1:8443".to_owned())
        );
        assert_eq!(
            build_api_base_url("https://example.com:8443/"),
            Some("https://example.com:8443".to_owned())
        );
        assert_eq!(build_api_base_url("http://127.0.0.1:5554"), None);
        assert_eq!(build_api_base_url("   "), None);
    }
}
