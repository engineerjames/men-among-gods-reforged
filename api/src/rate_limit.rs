//! Per-IP rate limiting and login lockout backed by Valkey.
//!
//! Replaces the previous in-process `axum-governor` / `lazy-limit` setup with
//! a shared Valkey-backed implementation that:
//!
//! * is correct under horizontal scale-out (counters live in Valkey, not the
//!   process);
//! * keys on the real client IP from `ConnectInfo<SocketAddr>` (already
//!   populated upstream of all public routes by `real::RealIpLayer`);
//! * exposes a dedicated login-failure counter + temporary lockout, so brute
//!   force attempts against `/login` do not just slow down — they get cut off.
use std::net::{IpAddr, SocketAddr};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use log::{error, warn};
use redis::AsyncCommands;

use crate::ApiState;

/// Per-IP sliding burst: requests allowed in any 1 second window.
const PUBLIC_RATE_PER_SECOND: u32 = 30;

/// Width of the per-IP request counter bucket, in seconds.
const PUBLIC_RATE_WINDOW_SECS: u64 = 1;

/// Atomically increments a fixed-window counter and attaches its TTL on creation.
///
/// Doing both in one script guarantees the counter can never outlive its
/// window, which would otherwise lock the IP out until the key was deleted
/// by hand.
static FIXED_WINDOW_COUNTER_SCRIPT: std::sync::LazyLock<redis::Script> =
    std::sync::LazyLock::new(|| {
        redis::Script::new(
            r"local count = redis.call('INCR', KEYS[1])
              if count == 1 then
                  redis.call('EXPIRE', KEYS[1], ARGV[1])
              end
              return count",
        )
    });

/// Atomically records a failed login attempt, sets the window TTL on first
/// failure, and engages the lockout key (clearing the failure counter) once
/// the threshold is reached.
static LOGIN_FAILURE_SCRIPT: std::sync::LazyLock<redis::Script> = std::sync::LazyLock::new(|| {
    redis::Script::new(
        r"local count = redis.call('INCR', KEYS[1])
          if count == 1 then
              redis.call('EXPIRE', KEYS[1], ARGV[1])
          end
          if count >= tonumber(ARGV[2]) then
              redis.call('SET', KEYS[2], 1, 'EX', ARGV[3])
              redis.call('DEL', KEYS[1])
              return {count, 1}
          end
          return {count, 0}",
    )
});

/// Atomically increments `key` and attaches `window_secs` TTL when created.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `key` - Counter key name.
/// * `window_secs` - Expiry applied on first increment.
///
/// # Returns
///
/// * Updated counter value, or the Valkey error.
pub(crate) async fn increment_fixed_window(
    con: &mut redis::aio::ConnectionManager,
    key: &str,
    window_secs: u64,
) -> redis::RedisResult<u64> {
    FIXED_WINDOW_COUNTER_SCRIPT
        .key(key)
        .arg(window_secs)
        .invoke_async(con)
        .await
}

/// Maximum number of failed login attempts allowed per IP within the
/// observation window before the IP is locked out.
const LOGIN_FAILURE_THRESHOLD: u32 = 10;

/// Sliding window (seconds) over which `LOGIN_FAILURE_THRESHOLD` failures
/// accumulate to trigger a lockout.
const LOGIN_FAILURE_WINDOW_SECS: u64 = 900;

/// Duration (seconds) of the lockout that fires once the threshold is hit.
const LOGIN_LOCKOUT_SECS: u64 = 600;

/// Returns the Valkey key tracking total requests per IP for the current
/// 1-second bucket.
fn public_rate_key(ip: IpAddr) -> String {
    format!("rate:public:{ip}")
}

/// Returns the Valkey key tracking consecutive failed login attempts per IP.
fn login_failure_key(ip: IpAddr) -> String {
    format!("login_attempts:{ip}")
}

/// Returns the Valkey key marking an active login lockout per IP.
fn login_lockout_key(ip: IpAddr) -> String {
    format!("login_lockout:{ip}")
}

/// Builds a `429 Too Many Requests` response with a `Retry-After` header.
fn rate_limited_response(retry_after_secs: u64) -> Response {
    let mut response = (StatusCode::TOO_MANY_REQUESTS, "rate limited").into_response();
    if let Ok(value) = HeaderValue::from_str(&retry_after_secs.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

/// Axum middleware enforcing a per-IP throughput cap on public routes.
///
/// Fails open: if Valkey is unreachable the request is allowed through. This
/// matches the priority of keeping the public API available even when the
/// counter backend is degraded; raw correctness of the limit is recovered as
/// soon as Valkey comes back.
///
/// # Arguments
///
/// * `state` - Shared API state (provides the Valkey connection).
/// * `connect_info` - Peer socket info (real IP is populated upstream).
/// * `request` - Incoming HTTP request.
/// * `next` - Downstream service.
///
/// # Returns
///
/// * The downstream response when allowed.
/// * `429 Too Many Requests` (with `Retry-After: 1`) when the per-IP cap is
///   exceeded.
pub(crate) async fn per_ip_rate_limit(
    State(state): State<ApiState>,
    ConnectInfo(connect): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let ip = connect.ip();
    let mut con = state.con.clone();
    let key = public_rate_key(ip);

    let count = match increment_fixed_window(&mut con, &key, PUBLIC_RATE_WINDOW_SECS).await {
        Ok(value) => value,
        Err(err) => {
            warn!("rate-limit counter failed for {ip}: {err}");
            return next.run(request).await;
        }
    };

    if count > u64::from(PUBLIC_RATE_PER_SECOND) {
        warn!("per-IP rate limit exceeded for {ip} (count={count})");
        return rate_limited_response(1);
    }

    next.run(request).await
}

/// Outcome of checking whether an IP is currently allowed to attempt login.
pub(crate) enum LoginGateOutcome {
    /// Caller may proceed with credential verification.
    Allow,
    /// Caller must reject the request with the included `Retry-After` value.
    LockedOut { retry_after_secs: u64 },
}

/// Checks whether an IP is currently locked out from `/login`.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `ip` - Client IP.
///
/// # Returns
///
/// * `LoginGateOutcome::Allow` when the IP is below the failure threshold.
/// * `LoginGateOutcome::LockedOut` while the lockout key is present.
pub(crate) async fn check_login_lockout(
    con: &mut redis::aio::ConnectionManager,
    ip: IpAddr,
) -> LoginGateOutcome {
    let key = login_lockout_key(ip);

    // Single TTL call: `-2` means key absent, `-1` means present with no TTL,
    // `> 0` means remaining seconds. On any Valkey error we fail open so a
    // degraded counter does not lock everyone out of the world.
    match con.ttl::<_, i64>(&key).await {
        Ok(secs) if secs > 0 => LoginGateOutcome::LockedOut {
            retry_after_secs: secs as u64,
        },
        Ok(-1) => LoginGateOutcome::LockedOut {
            retry_after_secs: LOGIN_LOCKOUT_SECS,
        },
        Ok(_) => LoginGateOutcome::Allow,
        Err(err) => {
            warn!("login-lockout TTL failed for {ip}: {err}");
            LoginGateOutcome::Allow
        }
    }
}

/// Records a failed login attempt and possibly engages the lockout.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `ip` - Client IP that just submitted a bad credential.
pub(crate) async fn record_login_failure(con: &mut redis::aio::ConnectionManager, ip: IpAddr) {
    let counter_key = login_failure_key(ip);
    let lockout_key = login_lockout_key(ip);

    let result: redis::RedisResult<(u32, u8)> = LOGIN_FAILURE_SCRIPT
        .key(&counter_key)
        .key(&lockout_key)
        .arg(LOGIN_FAILURE_WINDOW_SECS)
        .arg(LOGIN_FAILURE_THRESHOLD)
        .arg(LOGIN_LOCKOUT_SECS)
        .invoke_async(con)
        .await;

    match result {
        Ok((count, 1)) => {
            warn!(
                "login lockout engaged for {ip} after {count} failures (duration={}s)",
                LOGIN_LOCKOUT_SECS
            );
        }
        Ok(_) => {}
        Err(err) => {
            error!("login-failure script failed for {ip}: {err}");
        }
    }
}

/// Clears the per-IP failed login counter after a successful authentication.
///
/// # Arguments
///
/// * `con` - Valkey connection.
/// * `ip` - Client IP that just succeeded.
pub(crate) async fn clear_login_failures(con: &mut redis::aio::ConnectionManager, ip: IpAddr) {
    let key = login_failure_key(ip);
    if let Err(err) = con.del::<_, ()>(&key).await {
        warn!("login-failure DEL failed for {ip}: {err}");
    }
}

/// Renders a lockout response.
pub(crate) fn login_locked_out_response(retry_after_secs: u64) -> Response {
    rate_limited_response(retry_after_secs)
}
