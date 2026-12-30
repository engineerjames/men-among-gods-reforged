//! Synchronous Valkey helpers for durable ban enforcement.

use core::ban_store::{
    BAN_ACTIVE_INDEX_KEY, BAN_EXPIRED_RETENTION_SECS, BAN_VERSION_KEY, BanRecord, BanTarget,
};
use redis::Commands;
use std::sync::LazyLock;

/// Atomically deletes a ban record, removes it from the active index, and
/// increments the ban version counter only when a record was actually deleted.
static REMOVE_BAN_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r"local removed = redis.call('DEL', KEYS[1])
          redis.call('SREM', KEYS[2], KEYS[1])
          if removed > 0 then
              redis.call('INCR', KEYS[3])
          end
          return removed",
    )
});

/// Load the active ban record for a target if one exists and has not expired.
///
/// # Arguments
///
/// * `target` - Canonical ban target.
///
/// # Returns
///
/// * `Ok(Some(record))` when an active ban exists.
/// * `Ok(None)` when no active ban exists or the record is expired.
/// * `Err(message)` on Valkey or decode failure.
pub fn active_ban_for_target(target: &BanTarget) -> Result<Option<BanRecord>, String> {
    let mut con = super::connection::connect()?;
    active_ban_for_target_with_connection(&mut con, target)
}

/// Load an active ban using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `target` - Canonical ban target.
///
/// # Returns
///
/// * `Ok(Some(record))` when an active ban exists.
/// * `Ok(None)` when no active ban exists or the record is expired.
/// * `Err(message)` on Valkey or decode failure.
pub fn active_ban_for_target_with_connection(
    con: &mut redis::Connection,
    target: &BanTarget,
) -> Result<Option<BanRecord>, String> {
    let key = target.active_key();
    let bytes: Option<Vec<u8>> = con
        .get(&key)
        .map_err(|error| format!("failed to read ban {}: {}", key, error))?;
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    let record = BanRecord::from_bytes(&bytes).map_err(|error| error.to_string())?;
    if record.is_active_at(now_secs()) {
        Ok(Some(record))
    } else {
        Ok(None)
    }
}

/// Return whether a target is actively banned.
///
/// # Arguments
///
/// * `target` - Canonical ban target.
///
/// # Returns
///
/// * `Ok(true)` when an active ban exists.
/// * `Ok(false)` when no active ban exists.
/// * `Err(message)` on Valkey or decode failure.
pub fn target_is_banned(target: &BanTarget) -> Result<bool, String> {
    active_ban_for_target(target).map(|record| record.is_some())
}

/// Check multiple ban targets in a single `MGET` round-trip and return the
/// first target with an active ban.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `targets` - Canonical ban targets to check in priority order.
///
/// # Returns
///
/// * `Ok(Some(target))` when an active ban matches that target.
/// * `Ok(None)` when no target has an active ban.
/// * `Err(message)` on Valkey or decode failure.
pub fn any_target_banned_with_connection(
    con: &mut redis::Connection,
    targets: &[BanTarget],
) -> Result<Option<BanTarget>, String> {
    if targets.is_empty() {
        return Ok(None);
    }

    let keys: Vec<String> = targets.iter().map(BanTarget::active_key).collect();
    let entries: Vec<Option<Vec<u8>>> = redis::cmd("MGET")
        .arg(&keys)
        .query(con)
        .map_err(|error| format!("failed to read ban records: {}", error))?;

    let now = now_secs();
    for (target, raw) in targets.iter().zip(entries) {
        let Some(bytes) = raw else {
            continue;
        };
        let record = BanRecord::from_bytes(&bytes).map_err(|error| error.to_string())?;
        if record.is_active_at(now) {
            return Ok(Some(target.clone()));
        }
    }

    Ok(None)
}

/// Store or replace the active durable ban for a target.
///
/// # Arguments
///
/// * `record` - Ban record to persist.
///
/// # Returns
///
/// * `Ok(version)` with the updated ban-store version.
/// * `Err(message)` on Valkey or encode failure.
pub fn upsert_ban_record(record: &BanRecord) -> Result<u64, String> {
    let mut con = super::connection::connect()?;
    upsert_ban_record_with_connection(&mut con, record)
}

/// Store or replace the active durable ban using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `record` - Ban record to persist.
///
/// # Returns
///
/// * `Ok(version)` with the updated ban-store version.
/// * `Err(message)` on Valkey or encode failure.
pub fn upsert_ban_record_with_connection(
    con: &mut redis::Connection,
    record: &BanRecord,
) -> Result<u64, String> {
    let key = record.target.active_key();
    let bytes = record.to_bytes().map_err(|error| error.to_string())?;
    let mut pipe = redis::pipe();
    pipe.atomic();
    if let Some(expires_at) = record.expires_at {
        let prune_at = expires_at.saturating_add(BAN_EXPIRED_RETENTION_SECS);
        pipe.cmd("SET")
            .arg(&key)
            .arg(bytes)
            .arg("EXAT")
            .arg(prune_at)
            .ignore();
    } else {
        pipe.set(&key, bytes).ignore();
    }
    let (version,): (u64,) = pipe
        .sadd(BAN_ACTIVE_INDEX_KEY, &key)
        .ignore()
        .incr(BAN_VERSION_KEY, 1)
        .query(con)
        .map_err(|error| format!("failed to write ban {}: {}", key, error))?;
    Ok(version)
}

/// Remove the active durable ban for a target.
///
/// # Arguments
///
/// * `target` - Canonical ban target to remove.
///
/// # Returns
///
/// * `Ok(true)` when a record was deleted.
/// * `Ok(false)` when no active record existed.
/// * `Err(message)` on Valkey failure.
pub fn remove_ban_target(target: &BanTarget) -> Result<bool, String> {
    let mut con = super::connection::connect()?;
    remove_ban_target_with_connection(&mut con, target)
}

/// Remove the active durable ban using an existing Valkey connection.
///
/// # Arguments
///
/// * `con` - Open Valkey connection.
/// * `target` - Canonical ban target to remove.
///
/// # Returns
///
/// * `Ok(true)` when a record was deleted.
/// * `Ok(false)` when no active record existed.
/// * `Err(message)` on Valkey failure.
pub fn remove_ban_target_with_connection(
    con: &mut redis::Connection,
    target: &BanTarget,
) -> Result<bool, String> {
    let key = target.active_key();
    let removed: usize = REMOVE_BAN_SCRIPT
        .key(&key)
        .key(BAN_ACTIVE_INDEX_KEY)
        .key(BAN_VERSION_KEY)
        .invoke(con)
        .map_err(|error| format!("failed to delete ban {}: {}", key, error))?;
    Ok(removed > 0)
}

/// Return the current Unix timestamp in seconds.
///
/// # Returns
///
/// * Seconds since the Unix epoch, or zero if the system clock is before it.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_record_is_inactive_by_model() {
        let record = BanRecord {
            id: "ban-1".to_owned(),
            target: BanTarget::Account { account_id: 1 },
            reason: String::new(),
            created_by: "test".to_owned(),
            created_at: 1,
            expires_at: Some(2),
            source: "test".to_owned(),
        };

        assert!(!record.is_active_at(2));
    }
}
