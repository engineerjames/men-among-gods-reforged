//! Direct Valkey bootstrap and one-time login-ticket minting.
//!
//! Used with `--bootstrap valkey` after `world-snapshot seed-bots` has
//! pre-provisioned mortal, end-game bot accounts and characters in Valkey.
//! This bypasses HTTP API rate limits and Argon2 password hashing completely
//! while still exercising the game server's real `CL_API_LOGIN(ticket)` ->
//! `TickValkeyWorker::resolve_login` -> `plr_login` path.

use std::collections::HashMap;
use std::env;

use anyhow::{Context, anyhow};
use mag_core::account_store::{
    account_characters_set_key, account_username_key, api_character_key, game_login_ticket_key,
};
use mag_core::constants::VERSION;
use mag_core::traits::{Sex, get_race_integer};
use mag_core::types::{CharacterSummary, api::GameLoginTicketMetadata};
use rand::Rng;
use redis::aio::MultiplexedConnection;

use crate::api_bootstrap::BotCharacter;

/// TTL in seconds for Valkey-minted game login tickets.
const LOGIN_TICKET_TTL_SECS: u64 = 60;

/// Pre-resolved bot identity loaded from Valkey before the ramp starts.
#[derive(Debug, Clone)]
pub struct SeededBot {
    /// API account ID owning `character`.
    pub account_id: u64,
    /// Character identity (API character ID, name, class, sex).
    pub character: BotCharacter,
}

/// Resolves the Valkey connection URL from explicit override or environment.
///
/// Resolution order:
/// 1. Explicit CLI/config `override_url` (when non-empty).
/// 2. `MAG_VALKEY_URL` environment variable.
/// 3. `VALKEY_PASSWORD` environment variable (`redis://:<encoded>@127.0.0.1:5556/`).
/// 4. Local unauthenticated fallback `redis://127.0.0.1:5556/`.
///
/// # Arguments
///
/// * `override_url` - Optional explicit URL from CLI or config.
///
/// # Returns
///
/// * The resolved Valkey connection URL.
pub fn resolve_valkey_url(override_url: Option<&str>) -> String {
    if let Some(url) = override_url
        && !url.trim().is_empty()
    {
        return url.trim().to_owned();
    }
    if let Ok(url) = env::var("MAG_VALKEY_URL")
        && !url.trim().is_empty()
    {
        return url;
    }
    if let Ok(password) = env::var("VALKEY_PASSWORD")
        && !password.is_empty()
    {
        let mut encoded = String::with_capacity(password.len());
        for byte in password.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    encoded.push(byte as char);
                }
                b => {
                    use std::fmt::Write;
                    let _ = write!(&mut encoded, "%{b:02X}");
                }
            }
        }
        return format!("redis://:{encoded}@127.0.0.1:5556/");
    }
    "redis://127.0.0.1:5556/".to_owned()
}

/// Shared async Valkey handle used to bulk-load seeded bots and mint tickets.
#[derive(Clone)]
pub struct ValkeyBootstrapper {
    con: MultiplexedConnection,
}

impl ValkeyBootstrapper {
    /// Opens a multiplexed async connection to Valkey.
    ///
    /// # Arguments
    ///
    /// * `valkey_url` - Connection URL (e.g. `redis://:pw@127.0.0.1:5556/`).
    ///
    /// # Returns
    ///
    /// * `Ok(ValkeyBootstrapper)` on success, or an error if connecting fails.
    pub async fn connect(valkey_url: &str) -> anyhow::Result<Self> {
        let client = redis::Client::open(valkey_url).context("open Valkey client")?;
        let con = client
            .get_multiplexed_async_connection()
            .await
            .context("connect to Valkey")?;
        Ok(Self { con })
    }

    /// Bulk-resolves `count` pre-seeded bot accounts and characters in pipelined
    /// round-trips.
    ///
    /// Fails fast with an actionable message if any bot `0..count` is missing
    /// from Valkey so the user knows to run `world-snapshot seed-bots`.
    ///
    /// # Arguments
    ///
    /// * `prefix` - Account username prefix (bot `i` -> `{prefix}-{i}`).
    /// * `count` - Number of bots to load.
    ///
    /// # Returns
    ///
    /// * A `Vec<SeededBot>` indexed by bot index `0..count`.
    pub async fn load_seeded_bots(
        &self,
        prefix: &str,
        count: usize,
    ) -> anyhow::Result<Vec<SeededBot>> {
        if count == 0 {
            return Ok(Vec::new());
        }

        let mut con = self.con.clone();

        // 1. Resolve username -> account_id in pipelined batches.
        let mut account_ids: Vec<u64> = Vec::with_capacity(count);
        for chunk_start in (0..count).step_by(500) {
            let chunk_end = (chunk_start + 500).min(count);
            let mut pipe = redis::pipe();
            for i in chunk_start..chunk_end {
                let uname = format!("{prefix}-{i}").to_ascii_lowercase();
                pipe.cmd("GET").arg(account_username_key(&uname));
            }
            let raw_ids: Vec<Option<u64>> = pipe
                .query_async(&mut con)
                .await
                .context("Valkey GET account:username:* pipeline")?;
            for (offset, maybe_id) in raw_ids.into_iter().enumerate() {
                let idx = chunk_start + offset;
                let account_id = maybe_id.ok_or_else(|| {
                    anyhow!(
                        "Pre-seeded bot account '{prefix}-{idx}' not found in Valkey. \
                         Run `world-snapshot seed-bots --count {count} --prefix {prefix}` first, \
                         or run with `--bootstrap api`."
                    )
                })?;
                account_ids.push(account_id);
            }
        }

        // 2. Resolve account_id -> first character_id from `account:{id}:characters`.
        let mut char_ids: Vec<u64> = Vec::with_capacity(count);
        for chunk_start in (0..count).step_by(500) {
            let chunk_end = (chunk_start + 500).min(count);
            let mut pipe = redis::pipe();
            for &aid in &account_ids[chunk_start..chunk_end] {
                pipe.cmd("SMEMBERS").arg(account_characters_set_key(aid));
            }
            let sets: Vec<Vec<u64>> = pipe
                .query_async(&mut con)
                .await
                .context("Valkey SMEMBERS account:*:characters pipeline")?;
            for (offset, mut set) in sets.into_iter().enumerate() {
                let idx = chunk_start + offset;
                set.sort_unstable();
                let cid = set.into_iter().next().ok_or_else(|| {
                    anyhow!(
                        "Account '{prefix}-{idx}' (id={}) has no seeded characters in Valkey.",
                        account_ids[idx]
                    )
                })?;
                char_ids.push(cid);
            }
        }

        // 3. Load character hashes (`HGETALL character:{cid}`).
        let mut bots = Vec::with_capacity(count);
        for chunk_start in (0..count).step_by(500) {
            let chunk_end = (chunk_start + 500).min(count);
            let mut pipe = redis::pipe();
            for &cid in &char_ids[chunk_start..chunk_end] {
                pipe.cmd("HGETALL").arg(api_character_key(cid));
            }
            let hashes: Vec<HashMap<String, String>> = pipe
                .query_async(&mut con)
                .await
                .context("Valkey HGETALL character:* pipeline")?;
            for (offset, map) in hashes.into_iter().enumerate() {
                let idx = chunk_start + offset;
                let cid = char_ids[idx];
                let summary = CharacterSummary::from_hash_map(cid, &map)
                    .map_err(|e| anyhow!("Invalid character:{cid} hash: {e}"))?
                    .ok_or_else(|| anyhow!("character:{cid} hash missing for bot {idx}"))?;
                bots.push(SeededBot {
                    account_id: account_ids[idx],
                    character: BotCharacter::from(summary),
                });
            }
        }

        Ok(bots)
    }

    /// Writes a one-time [`GameLoginTicketMetadata`] key directly into Valkey
    /// so the game server consumes it during `CL_API_LOGIN`.
    ///
    /// # Arguments
    ///
    /// * `bot` - Pre-resolved bot identity.
    ///
    /// # Returns
    ///
    /// * `Ok(ticket)` containing the random non-zero 64-bit ticket ID.
    pub async fn mint_ticket(&self, bot: &SeededBot) -> anyhow::Result<u64> {
        let race = get_race_integer(bot.character.sex == Sex::Male, bot.character.class);
        let metadata = GameLoginTicketMetadata {
            account_id: bot.account_id,
            character_id: bot.character.id,
            client_version: VERSION,
            race,
        };
        let bytes = metadata
            .to_bytes()
            .map_err(|e| anyhow!("encode GameLoginTicketMetadata: {e}"))?;

        let mut con = self.con.clone();
        for _ in 0..10 {
            let mut ticket: u64 = rand::rng().random();
            if ticket == 0 {
                ticket = 1;
            }
            let key = game_login_ticket_key(ticket);
            let set_ok: Option<String> = redis::cmd("SET")
                .arg(&key)
                .arg(&bytes)
                .arg("EX")
                .arg(LOGIN_TICKET_TTL_SECS)
                .arg("NX")
                .query_async(&mut con)
                .await
                .context("Valkey SET game_login_ticket")?;
            if set_ok.is_some() {
                return Ok(ticket);
            }
        }

        Err(anyhow!("failed to allocate unique login ticket in Valkey"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_valkey_url_prefers_explicit_override() {
        let url = resolve_valkey_url(Some("redis://:secret@10.0.0.5:6379/"));
        assert_eq!(url, "redis://:secret@10.0.0.5:6379/");
    }
}
