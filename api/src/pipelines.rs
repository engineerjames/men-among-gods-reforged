use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use log::info;
use mag_core::account_store::{
    API_CHARACTER_KEY_PREFIX, CHAR_INDEX_MIGRATION_KEY, CHARACTER_NEXT_ID_KEY,
    account_characters_set_key, account_email_key, account_key, account_username_key,
    api_character_key, character_name_claim_key, character_slot_owner_key, password_reset_key,
};
use mag_core::ban_store::{BanRecord, BanTarget};
use mag_core::character_store::character_key;
use mag_core::text_store::BADNAMES_KEY;
use mag_core::traits::{self, Class, Sex};
use mag_core::types::CharacterSummary;
use mag_core::{constants, template_store};
use redis::AsyncCommands;

/// Batch size for pipelined/MGET Valkey operations inside `pipelines`.
const PIPELINE_BATCH_SIZE: usize = 1024;

/// How long `game:badnames` is cached in API process memory before re-reading.
const BAD_NAMES_CACHE_TTL: Duration = Duration::from_secs(60);

type StagedCharacterNameMatch = (bool, u64, String, Option<u64>, Option<u32>);

/// Cached character-template name set (invalidated via
/// `CHARACTER_TEMPLATE_VERSION_KEY`) and `game:badnames` patterns (TTL-based).
#[derive(Default)]
pub struct NameValidationCacheState {
    template_version: Option<u64>,
    template_names_lc: HashSet<String>,
    bad_names_fetched: Option<Instant>,
    bad_names: Vec<String>,
}

/// Shared process-local cache for character name validation.
pub type NameValidationCache = Arc<tokio::sync::Mutex<NameValidationCacheState>>;

/// Create an empty [`NameValidationCache`].
pub fn new_name_validation_cache() -> NameValidationCache {
    Arc::new(tokio::sync::Mutex::new(NameValidationCacheState::default()))
}

/// Atomically claims username & email and writes the account hash in one script
/// so partial failures never orphan username/email claims.
static CREATE_ACCOUNT_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r"if redis.call('EXISTS', KEYS[2]) == 1 then
              return -1
          end
          if redis.call('EXISTS', KEYS[3]) == 1 then
              return -2
          end
          redis.call('SET', KEYS[2], ARGV[1])
          redis.call('SET', KEYS[3], ARGV[1])
          redis.call('HSET', KEYS[1],
              'id', ARGV[1],
              'email', ARGV[2],
              'username', ARGV[3],
              'password', ARGV[4])
          return 1",
    )
});

/// Atomically enforces per-account character cap and global name uniqueness,
/// creates the character hash, updates the per-account set, and claims the name.
static CREATE_CHARACTER_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r"if redis.call('SCARD', KEYS[2]) >= tonumber(ARGV[1]) then
              return -1
          end
          if redis.call('EXISTS', KEYS[3]) == 1 then
              return -2
          end
          redis.call('SET', KEYS[3], ARGV[2])
          redis.call('HSET', KEYS[1],
              'account_id', ARGV[3],
              'name', ARGV[4],
              'description', ARGV[5],
              'sex', ARGV[6],
              'class', ARGV[7],
              'selection_sprite_id', ARGV[8])
          redis.call('SADD', KEYS[2], ARGV[2])
          return 1",
    )
});

/// Atomically swaps a character's name claim (if changing) and updates the
/// character hash fields without releasing the old claim unless the new claim
/// succeeds.
static UPDATE_CHARACTER_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r"local char_id = ARGV[1]
          local has_name = tonumber(ARGV[2]) == 1
          local new_name = ARGV[3]
          local has_desc = tonumber(ARGV[4]) == 1
          local new_desc = ARGV[5]
          local claim_changed = tonumber(ARGV[6]) == 1

          if has_name and claim_changed then
              local existing = redis.call('GET', KEYS[3])
              if existing and existing ~= char_id then
                  return -1
              end
              redis.call('SET', KEYS[3], char_id)
              if KEYS[2] ~= '' then
                  local old_owner = redis.call('GET', KEYS[2])
                  if old_owner == char_id then
                      redis.call('DEL', KEYS[2])
                  end
              end
          end

          if has_name and has_desc then
              redis.call('HSET', KEYS[1], 'name', new_name, 'description', new_desc)
          elseif has_name then
              redis.call('HSET', KEYS[1], 'name', new_name)
          elseif has_desc then
              redis.call('HSET', KEYS[1], 'description', new_desc)
          end
          return 1",
    )
});

/// Atomically increments a password reset code's failed verification attempt
/// counter and deletes the code once the limit is reached.
static RECORD_RESET_FAILURE_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r"if redis.call('EXISTS', KEYS[1]) == 0 then
              return 0
          end
          local attempts = redis.call('HINCRBY', KEYS[1], 'attempts', 1)
          if attempts >= tonumber(ARGV[1]) then
              redis.call('DEL', KEYS[1])
          end
          return attempts",
    )
});

/// Atomically verifies the reset code still matches, updates the account
/// password hash, and deletes the reset key so a code can only be used once.
static CONSUME_RESET_SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| {
    redis::Script::new(
        r"local stored = redis.call('HGET', KEYS[1], 'code')
          if not stored or stored ~= ARGV[1] then
              return 0
          end
          redis.call('HSET', KEYS[2], 'password', ARGV[2])
          redis.call('DEL', KEYS[1])
          return 1",
    )
});

/// Outcome of [`create_account_atomic`].
pub(crate) enum CreateAccountOutcome {
    /// Account hash and claim keys were created.
    Created,
    /// Username is already claimed.
    DuplicateUsername,
    /// Email is already claimed.
    DuplicateEmail,
}

/// Outcome of [`insert_new_character_atomic`].
pub(crate) enum CreateCharacterOutcome {
    /// Character hash, set membership, and name claim were created.
    Created(u64),
    /// Owning account already has at least `max_characters` characters.
    AccountLimitReached,
    /// Character name is already claimed by another character.
    NameTaken,
}

/// Outcome of [`update_character_atomic`].
pub(crate) enum UpdateCharacterOutcome {
    /// Character fields (and any name claim) were updated.
    Updated,
    /// Target name was claimed concurrently by another character.
    NameTaken,
}

/// Character hash fields fetched together for `PUT /characters/{id}`.
pub(crate) struct CharacterUpdateFields {
    pub account_id: Option<u64>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub server_id: Option<u32>,
}

/// Character ownership, login traits, and ban status fetched in a single
/// pipeline for `POST /game/login_ticket`.
pub(crate) struct LoginTicketPrereqs {
    pub owner_id: Option<u64>,
    pub traits: Option<(Sex, Class)>,
    pub account_banned: bool,
    pub character_banned: bool,
}

/// Parses a numeric ID from a Valkey key suffix.
///
/// This is used to distinguish real object keys like `account:{id}` from metadata keys
/// like `account:next_id`.
///
/// # Arguments
/// * `prefix` - Required key prefix (e.g. `"account:"`).
/// * `key` - Full Valkey key name to parse.
///
/// # Returns
/// * `Some(id)` when `key` starts with `prefix` and the remainder is all digits.
/// * `None` otherwise.
fn parse_numeric_id(prefix: &str, key: &str) -> Option<u64> {
    let rest = key.strip_prefix(prefix)?;
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    rest.parse::<u64>().ok()
}

/// Scans Valkey for keys matching a glob-style pattern.
///
/// Uses `SCAN` to avoid blocking the server like `KEYS` would.
///
/// # Arguments
/// * `con` - Multiplexed Valkey connection.
/// * `pattern` - Glob-style match pattern (e.g. `character:*`).
/// * `count` - SCAN count hint per iteration.
///
/// # Returns
/// * `Ok(Vec<String>)` of matching key names.
/// * `Err(redis::RedisError)` on Valkey failure.
async fn scan_keys_matching(
    con: &mut redis::aio::ConnectionManager,
    pattern: &str,
    count: u32,
) -> Result<Vec<String>, redis::RedisError> {
    let mut cursor: u64 = 0;
    let mut out: Vec<String> = Vec::new();

    loop {
        let (next_cursor, keys): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pattern)
            .arg("COUNT")
            .arg(count)
            .query_async(&mut *con)
            .await?;
        out.extend(keys);
        cursor = next_cursor;
        if cursor == 0 {
            break;
        }
    }

    Ok(out)
}

/// Checks whether username and email claim keys are both free in one `MGET`
/// round-trip (used as a fast pre-check before running Argon2).
pub(crate) async fn check_account_claims_available(
    con: &mut redis::aio::ConnectionManager,
    username_lc: &str,
    email_lc: &str,
) -> Result<(bool, bool), redis::RedisError> {
    let keys = [
        account_username_key(username_lc),
        account_email_key(email_lc),
    ];
    let existing: Vec<Option<String>> =
        redis::cmd("MGET").arg(&keys).query_async(&mut *con).await?;
    let username_free = existing.first().and_then(|v| v.as_ref()).is_none();
    let email_free = existing.get(1).and_then(|v| v.as_ref()).is_none();
    Ok((username_free, email_free))
}

/// Atomically claims username & email and writes the account hash.
pub(crate) async fn create_account_atomic(
    con: &mut redis::aio::ConnectionManager,
    id: u64,
    email_lc: &str,
    username_lc: &str,
    password: &str,
) -> Result<CreateAccountOutcome, redis::RedisError> {
    let acc_key = account_key(id);
    let user_key = account_username_key(username_lc);
    let mail_key = account_email_key(email_lc);
    let code: i64 = CREATE_ACCOUNT_SCRIPT
        .key(&acc_key)
        .key(&user_key)
        .key(&mail_key)
        .arg(id)
        .arg(email_lc)
        .arg(username_lc)
        .arg(password)
        .invoke_async(&mut *con)
        .await?;
    match code {
        1 => {
            info!(
                "Inserted account hash: account_key={}, id={}, username={}",
                acc_key, id, username_lc
            );
            Ok(CreateAccountOutcome::Created)
        }
        -1 => Ok(CreateAccountOutcome::DuplicateUsername),
        _ => Ok(CreateAccountOutcome::DuplicateEmail),
    }
}

/// Atomically releases a claim key only when its stored ID matches `expected`
/// using Valkey 9 `DELIFEQ`.
pub(crate) async fn release_claim_if_matches(
    con: &mut redis::aio::ConnectionManager,
    key: &str,
    expected: u64,
) -> Result<bool, redis::RedisError> {
    let deleted: i64 = redis::cmd("DELIFEQ")
        .arg(key)
        .arg(expected)
        .query_async(&mut *con)
        .await?;
    Ok(deleted > 0)
}

/// Stores a password reset code and resets its attempt counter atomically.
pub(crate) async fn store_password_reset_code(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
    code: &str,
    created_at: u64,
    ttl_secs: u64,
) -> Result<(), redis::RedisError> {
    let key = password_reset_key(account_id);
    redis::pipe()
        .atomic()
        .del(&key)
        .ignore()
        .cmd("HSET")
        .arg(&key)
        .arg("code")
        .arg(code)
        .arg("created_at")
        .arg(created_at)
        .arg("attempts")
        .arg(0u32)
        .ignore()
        .expire(&key, ttl_secs as i64)
        .ignore()
        .query_async::<()>(&mut *con)
        .await
}

/// Records a failed password-reset code guess and invalidates the code once
/// `max_attempts` is reached.
pub(crate) async fn record_password_reset_failure(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
    max_attempts: u32,
) -> Result<u32, redis::RedisError> {
    let key = password_reset_key(account_id);
    RECORD_RESET_FAILURE_SCRIPT
        .key(&key)
        .arg(max_attempts)
        .invoke_async(&mut *con)
        .await
}

/// Atomically verifies the reset code still matches, updates the account's
/// stored password hash, and deletes the reset key.
pub(crate) async fn consume_password_reset_and_update_password(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
    expected_code: &str,
    new_password: &str,
) -> Result<bool, redis::RedisError> {
    let reset_key = password_reset_key(account_id);
    let acc_key = account_key(account_id);
    let applied: i64 = CONSUME_RESET_SCRIPT
        .key(&reset_key)
        .key(&acc_key)
        .arg(expected_code)
        .arg(new_password)
        .invoke_async(&mut *con)
        .await?;
    Ok(applied == 1)
}

/// Resolves an account ID by username using the username claim key.
///
/// # Arguments
/// * `con` - Multiplexed Valkey connection.
/// * `username_lc` - Lowercased username to resolve.
///
/// # Returns
/// * `Ok(Some(account_id))` if the username is claimed.
/// * `Ok(None)` if the username is not found.
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn get_account_id_by_username(
    con: &mut redis::aio::ConnectionManager,
    username_lc: &str,
) -> Result<Option<u64>, redis::RedisError> {
    let key = account_username_key(username_lc);
    con.get(key).await
}

/// Retrieves the stored password credential for an account.
///
/// # Arguments
/// * `con` - Multiplexed Valkey connection.
/// * `account_id` - Account ID whose password field should be read.
///
/// # Returns
/// * `Ok(Some(password))` if present.
/// * `Ok(None)` if missing.
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn get_account_password_hash(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
) -> Result<Option<String>, redis::RedisError> {
    let account_key = account_key(account_id);
    con.hget(&account_key, "password").await
}

/// Retrieves the stored email for an account.
///
/// # Arguments
/// * `con` - Multiplexed Valkey connection.
/// * `account_id` - Account ID whose email field should be read.
///
/// # Returns
/// * `Ok(Some(email))` if present.
/// * `Ok(None)` if missing.
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn get_account_email(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
) -> Result<Option<String>, redis::RedisError> {
    let account_key = account_key(account_id);
    con.hget(&account_key, "email").await
}

/// Atomically enforces per-account character cap and global name uniqueness,
/// creates the character hash, adds it to `account:{id}:characters`, and claims
/// `character:name:{lc}`.
pub(crate) async fn insert_new_character_atomic(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
    max_characters: usize,
    name: &str,
    description: Option<&str>,
    sex: traits::Sex,
    class: traits::Class,
) -> Result<CreateCharacterOutcome, redis::RedisError> {
    let character_id: u64 = con.incr(CHARACTER_NEXT_ID_KEY, 1).await?;
    let character_key = api_character_key(character_id);
    let set_key = account_characters_set_key(account_id);
    let claim_key = character_name_claim_key(&name.to_ascii_lowercase());
    let selection_sprite_id = traits::get_sprite_id_for_class_and_sex(class, sex) as u16;

    let code: i64 = CREATE_CHARACTER_SCRIPT
        .key(&character_key)
        .key(&set_key)
        .key(&claim_key)
        .arg(max_characters)
        .arg(character_id)
        .arg(account_id)
        .arg(name)
        .arg(description.unwrap_or(""))
        .arg(sex as u32)
        .arg(class as u32)
        .arg(selection_sprite_id)
        .invoke_async(&mut *con)
        .await?;

    match code {
        1 => Ok(CreateCharacterOutcome::Created(character_id)),
        -1 => Ok(CreateCharacterOutcome::AccountLimitReached),
        _ => Ok(CreateCharacterOutcome::NameTaken),
    }
}

/// Gets the owning account ID for a character.
///
/// # Arguments
/// * `con` - Multiplexed Valkey connection.
/// * `character_id` - Character ID whose `account_id` field should be read.
///
/// # Returns
/// * `Ok(Some(account_id))` if present.
/// * `Ok(None)` if missing.
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn get_character_account_id(
    con: &mut redis::aio::ConnectionManager,
    character_id: u64,
) -> Result<Option<u64>, redis::RedisError> {
    let character_key = api_character_key(character_id);
    con.hget(&character_key, "account_id").await
}

/// Gets the stored display name for an API character.
pub(crate) async fn get_character_name(
    con: &mut redis::aio::ConnectionManager,
    character_id: u64,
) -> Result<Option<String>, redis::RedisError> {
    let character_key = api_character_key(character_id);
    con.hget(&character_key, "name").await
}

/// Loads all fields needed for `PUT /characters/{id}` in a single `HMGET`.
pub(crate) async fn get_character_update_fields(
    con: &mut redis::aio::ConnectionManager,
    character_id: u64,
) -> Result<CharacterUpdateFields, redis::RedisError> {
    let character_key = api_character_key(character_id);
    let (account_id, name, description, server_id): (
        Option<u64>,
        Option<String>,
        Option<String>,
        Option<u32>,
    ) = redis::cmd("HMGET")
        .arg(&character_key)
        .arg("account_id")
        .arg("name")
        .arg("description")
        .arg("server_id")
        .query_async(&mut *con)
        .await?;
    Ok(CharacterUpdateFields {
        account_id,
        name,
        description,
        server_id,
    })
}

/// Fetches character ownership, login traits, and account/character ban records
/// in a single pipelined Valkey round-trip for `POST /game/login_ticket`.
pub(crate) async fn get_login_ticket_prereqs(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
    character_id: u64,
    now_secs: u64,
) -> Result<LoginTicketPrereqs, String> {
    let char_key = api_character_key(character_id);
    let ban_keys = [
        BanTarget::Account { account_id }.active_key(),
        BanTarget::Character { character_id }.active_key(),
    ];

    let ((owner_id, sex_value, class_value), ban_entries): (
        (Option<u64>, Option<u32>, Option<u32>),
        Vec<Option<Vec<u8>>>,
    ) = redis::pipe()
        .cmd("HMGET")
        .arg(&char_key)
        .arg("account_id")
        .arg("sex")
        .arg("class")
        .cmd("MGET")
        .arg(&ban_keys)
        .query_async(&mut *con)
        .await
        .map_err(|err| format!("Valkey pipeline failed: {err}"))?;

    let traits = match (sex_value, class_value) {
        (Some(s), Some(c)) => Sex::from_u32(s).zip(Class::from_u32(c)),
        _ => None,
    };

    let decode_active_ban = |raw: Option<&Vec<u8>>| -> Result<bool, String> {
        let Some(bytes) = raw else {
            return Ok(false);
        };
        let record = BanRecord::from_bytes(bytes).map_err(|e| e.to_string())?;
        Ok(record.is_active_at(now_secs))
    };

    let account_banned = decode_active_ban(ban_entries.first().and_then(|v| v.as_ref()))?;
    let character_banned = decode_active_ban(ban_entries.get(1).and_then(|v| v.as_ref()))?;

    Ok(LoginTicketPrereqs {
        owner_id,
        traits,
        account_banned,
        character_banned,
    })
}

/// Loads banned character-name patterns with a short process-local TTL cache.
pub(crate) async fn load_bad_names_cached(
    con: &mut redis::aio::ConnectionManager,
    cache: &NameValidationCache,
) -> Result<Vec<String>, redis::RedisError> {
    let mut guard = cache.lock().await;
    if let Some(fetched) = guard.bad_names_fetched
        && fetched.elapsed() < BAD_NAMES_CACHE_TTL
    {
        return Ok(guard.bad_names.clone());
    }

    let bytes: Option<Vec<u8>> = con.get(BADNAMES_KEY).await?;
    let bad_names = match bytes {
        Some(bytes) if !bytes.is_empty() => {
            let (words, _consumed): (Vec<String>, usize) =
                bincode::decode_from_slice(&bytes, bincode::config::standard()).map_err(|err| {
                    redis::RedisError::from((
                        redis::ErrorKind::UnexpectedReturnType,
                        "Decode game:badnames failed",
                        err.to_string(),
                    ))
                })?;
            words
        }
        _ => Vec::new(),
    };
    guard.bad_names = bad_names.clone();
    guard.bad_names_fetched = Some(Instant::now());
    Ok(bad_names)
}

/// Checks whether `name` collides with any character template name using a
/// process-local `HashSet` invalidated by `CHARACTER_TEMPLATE_VERSION_KEY` and
/// populated via batched `MGET` (instead of scanning & fetching 4,548 keys
/// sequentially per request).
pub(crate) async fn character_template_name_exists_cached(
    con: &mut redis::aio::ConnectionManager,
    cache: &NameValidationCache,
    name: &str,
) -> Result<bool, redis::RedisError> {
    let target_lc = name.trim().to_ascii_lowercase();
    if target_lc.is_empty() {
        return Ok(false);
    }

    let mut guard = cache.lock().await;
    let current_version: u64 = con
        .get::<_, Option<u64>>(template_store::CHARACTER_TEMPLATE_VERSION_KEY)
        .await?
        .unwrap_or(0);

    if guard.template_version != Some(current_version) {
        let mut names = HashSet::new();
        let total = template_store::CHARACTER_TEMPLATE_SLOT_COUNT;
        for batch_start in (0..total).step_by(PIPELINE_BATCH_SIZE) {
            let batch_end = (batch_start + PIPELINE_BATCH_SIZE).min(total);
            let keys: Vec<String> = (batch_start..batch_end)
                .map(template_store::character_template_key)
                .collect();
            let raw_batch: Vec<Option<Vec<u8>>> =
                redis::cmd("MGET").arg(&keys).query_async(&mut *con).await?;
            for bytes in raw_batch.into_iter().flatten() {
                if let Ok(character) = template_store::decode_character_template(&bytes) {
                    let trimmed = character.get_name().trim();
                    if !trimmed.is_empty() {
                        names.insert(trimmed.to_ascii_lowercase());
                    }
                }
            }
        }
        guard.template_names_lc = names;
        guard.template_version = Some(current_version);
    }

    Ok(guard.template_names_lc.contains(&target_lc))
}

/// Checks whether a linked game character has the `NoDesc` flag set.
///
/// # Arguments
/// * `con` - Multiplexed Valkey connection.
/// * `server_id` - Game-server character slot ID.
///
/// # Returns
/// * `Ok(true)` if the slot exists and has `NoDesc`.
/// * `Ok(false)` if absent, undecodable, or not flagged.
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn character_slot_has_no_desc(
    con: &mut redis::aio::ConnectionManager,
    server_id: u32,
) -> Result<bool, redis::RedisError> {
    let key = character_key(server_id as usize);
    let bytes: Option<Vec<u8>> = con.get(key).await?;
    let Some(bytes) = bytes else {
        return Ok(false);
    };

    let Some(character) = mag_core::types::Character::from_bytes(&bytes) else {
        return Ok(false);
    };

    Ok((character.flags & constants::CharacterFlags::NoDesc.bits()) != 0)
}

/// Atomically updates a character hash's name and/or description, swapping the
/// global `character:name:{lc}` claim only if the new name is unclaimed (or
/// already owned by `character_id`).
pub(crate) async fn update_character_atomic(
    con: &mut redis::aio::ConnectionManager,
    character_id: u64,
    previous_name: Option<&str>,
    name: Option<&str>,
    description: Option<&str>,
) -> Result<UpdateCharacterOutcome, redis::RedisError> {
    let character_key = api_character_key(character_id);
    let old_lc = previous_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let new_lc = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let claim_changed = new_lc.is_some() && old_lc != new_lc;
    let old_claim_key = old_lc
        .as_deref()
        .map(character_name_claim_key)
        .unwrap_or_default();
    let new_claim_key = new_lc
        .as_deref()
        .map(character_name_claim_key)
        .unwrap_or_default();

    let code: i64 = UPDATE_CHARACTER_SCRIPT
        .key(&character_key)
        .key(&old_claim_key)
        .key(&new_claim_key)
        .arg(character_id)
        .arg(u8::from(name.is_some()))
        .arg(name.unwrap_or(""))
        .arg(u8::from(description.is_some()))
        .arg(description.unwrap_or(""))
        .arg(u8::from(claim_changed))
        .invoke_async(&mut *con)
        .await?;

    if code == 1 {
        Ok(UpdateCharacterOutcome::Updated)
    } else {
        Ok(UpdateCharacterOutcome::NameTaken)
    }
}

/// Deletes a character hash and cleans up its per-account set entry, global
/// name claim, and reverse slot-owner link (`game:char_owner:{server_id}`).
pub(crate) async fn delete_character(
    con: &mut redis::aio::ConnectionManager,
    character_id: u64,
) -> Result<(), redis::RedisError> {
    let character_key = api_character_key(character_id);

    // Propagate HMGET errors so we never delete the hash while leaking index entries.
    let (account_id, name, server_id): (Option<u64>, Option<String>, Option<u32>) =
        redis::cmd("HMGET")
            .arg(&character_key)
            .arg("account_id")
            .arg("name")
            .arg("server_id")
            .query_async(&mut *con)
            .await?;

    let mut pipe = redis::pipe();
    if let Some(account_id) = account_id {
        pipe.srem(account_characters_set_key(account_id), character_id)
            .ignore();
    }
    pipe.del(&character_key).ignore();
    pipe.query_async::<()>(&mut *con).await?;

    if let Some(name) = name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        release_character_name_if_matches(con, name, character_id).await?;
    }
    if let Some(server_id) = server_id {
        release_claim_if_matches(con, &character_slot_owner_key(server_id), character_id).await?;
    }

    Ok(())
}

/// Character-name search hit from account-managed character hashes.
pub(crate) struct CharacterNameSearchMatch {
    /// API character id.
    pub id: u64,
    /// Stored character name.
    pub name: String,
    /// Owning account id, when present.
    pub account_id: Option<u64>,
    /// Owning account username, when present.
    pub account_username: Option<String>,
    /// Last linked live server slot id, when present.
    pub server_id: Option<u32>,
}

/// Search account-managed characters by exact or partial name.
///
/// Exact case-insensitive name matches sort first, followed by partial matches
/// sorted by name and id. This supports admin flows where the operator knows a
/// unique character name but not the API character id used by ban records.
pub(crate) async fn search_characters_by_name_scan(
    con: &mut redis::aio::ConnectionManager,
    query: &str,
    limit: usize,
) -> Result<Vec<CharacterNameSearchMatch>, redis::RedisError> {
    let query = query.trim();
    if query.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    let query_lc = query.to_ascii_lowercase();
    let keys = scan_keys_matching(con, "character:*", 400).await?;

    // Collect candidate character IDs and pipeline a single HGETALL batch
    // instead of one round-trip per key.
    let mut character_ids: Vec<u64> = Vec::with_capacity(keys.len());
    for key in &keys {
        if key == CHARACTER_NEXT_ID_KEY {
            continue;
        }
        if let Some(id) = parse_numeric_id(API_CHARACTER_KEY_PREFIX, key) {
            character_ids.push(id);
        }
    }
    if character_ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut matches: Vec<(bool, CharacterNameSearchMatch)> = Vec::new();
    let mut needed_account_ids: Vec<u64> = Vec::new();

    // First pass: fetch only the 3 fields needed in bounded HMGET pipelines.
    let mut staged: Vec<StagedCharacterNameMatch> = Vec::new();
    for id_batch in character_ids.chunks(PIPELINE_BATCH_SIZE) {
        let mut pipe = redis::pipe();
        for id in id_batch {
            pipe.cmd("HMGET")
                .arg(api_character_key(*id))
                .arg("name")
                .arg("account_id")
                .arg("server_id");
        }
        let rows: Vec<(Option<String>, Option<u64>, Option<u32>)> =
            pipe.query_async(&mut *con).await?;

        for (&character_id, (name_opt, account_id, server_id)) in
            id_batch.iter().zip(rows.into_iter())
        {
            let Some(name) = name_opt else {
                continue;
            };
            let name_lc = name.to_ascii_lowercase();
            let exact = name_lc == query_lc;
            if !exact && !name_lc.contains(&query_lc) {
                continue;
            }
            if let Some(account_id) = account_id {
                needed_account_ids.push(account_id);
            }
            staged.push((exact, character_id, name, account_id, server_id));
        }
    }

    // Pipeline the per-account username lookups in bounded batches.
    let mut usernames: HashMap<u64, String> = HashMap::new();
    if !needed_account_ids.is_empty() {
        needed_account_ids.sort_unstable();
        needed_account_ids.dedup();
        for id_batch in needed_account_ids.chunks(PIPELINE_BATCH_SIZE) {
            let mut pipe = redis::pipe();
            for id in id_batch {
                pipe.cmd("HGET").arg(account_key(*id)).arg("username");
            }
            let raws: Vec<Option<String>> = pipe.query_async(&mut *con).await?;
            for (&id, name) in id_batch.iter().zip(raws) {
                if let Some(name) = name {
                    usernames.insert(id, name);
                }
            }
        }
    }

    for (exact, character_id, name, account_id, server_id) in staged {
        let account_username = account_id.and_then(|id| usernames.get(&id).cloned());
        matches.push((
            exact,
            CharacterNameSearchMatch {
                id: character_id,
                name,
                account_id,
                account_username,
                server_id,
            },
        ));
    }

    matches.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| {
                left.1
                    .name
                    .to_ascii_lowercase()
                    .cmp(&right.1.name.to_ascii_lowercase())
            })
            .then(left.1.id.cmp(&right.1.id))
    });
    Ok(matches
        .into_iter()
        .take(limit)
        .map(|(_, character)| character)
        .collect())
}

// ─────────────────────────────────────────────────────────────────────────────
// Character index helpers (per-account set + global name claim)
// ─────────────────────────────────────────────────────────────────────────────

/// Lists the character IDs belonging to an account from the per-account set.
///
/// # Arguments
/// * `con` - Valkey connection.
/// * `account_id` - Owning account ID.
///
/// # Returns
/// * `Ok(Vec<u64>)` of character IDs (unordered).
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn list_account_character_ids(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
) -> Result<Vec<u64>, redis::RedisError> {
    let key = account_characters_set_key(account_id);
    con.smembers(key).await
}

/// Atomically releases a character-name claim only if it still points at
/// `character_id` using Valkey 9 `DELIFEQ`.
pub(crate) async fn release_character_name_if_matches(
    con: &mut redis::aio::ConnectionManager,
    name: &str,
    character_id: u64,
) -> Result<bool, redis::RedisError> {
    let key = character_name_claim_key(&name.to_ascii_lowercase());
    release_claim_if_matches(con, &key, character_id).await
}

/// Resolves a character name to its ID via the global claim key.
///
/// # Arguments
/// * `con` - Valkey connection.
/// * `name` - Character name (case-insensitive lookup).
///
/// # Returns
/// * `Ok(Some(character_id))` if claimed.
/// * `Ok(None)` if no claim exists.
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn get_character_id_by_name(
    con: &mut redis::aio::ConnectionManager,
    name: &str,
) -> Result<Option<u64>, redis::RedisError> {
    let key = character_name_claim_key(&name.to_ascii_lowercase());
    con.get(&key).await
}

/// Lists characters belonging to an account using the per-account set and a
/// pipelined `HGETALL` batch.
///
/// The per-account set is authoritative once the v1 character-index migration
/// has run on startup.
///
/// # Arguments
/// * `con` - Valkey connection.
/// * `account_id` - Owning account ID.
///
/// # Returns
/// * `Ok(Vec<CharacterSummary>)` for all matching characters.
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn list_characters_for_account(
    con: &mut redis::aio::ConnectionManager,
    account_id: u64,
) -> Result<Vec<CharacterSummary>, redis::RedisError> {
    let ids = list_account_character_ids(con, account_id).await?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    // Pipeline a single round-trip that fetches every character hash.
    let mut pipe = redis::pipe();
    for id in &ids {
        pipe.cmd("HGETALL").arg(api_character_key(*id));
    }
    let raws: Vec<redis::Value> = pipe.query_async(&mut *con).await?;

    let mut out: Vec<CharacterSummary> = Vec::with_capacity(ids.len());
    for (id, raw) in ids.into_iter().zip(raws) {
        let map: std::collections::HashMap<String, String> = match redis::from_redis_value(raw) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if !map.contains_key("name") {
            continue;
        }
        if let Ok(Some(summary)) = CharacterSummary::from_hash_map(id, &map) {
            out.push(summary);
        }
    }

    Ok(out)
}

/// One-shot startup migration: backfills `account:{id}:characters` SET and
/// `character:name:{lc}` claim keys from existing `character:*` hashes.
///
/// Idempotent. Skipped (no-op) once `migration:char_indexes:v1` is set.
///
/// # Arguments
/// * `con` - Valkey connection.
///
/// # Returns
/// * `Ok(())` after either skipping or completing the migration.
/// * `Err(redis::RedisError)` on Valkey failure.
pub(crate) async fn migrate_character_indexes_v1(
    con: &mut redis::aio::ConnectionManager,
) -> Result<(), redis::RedisError> {
    let already_done: bool = con.exists(CHAR_INDEX_MIGRATION_KEY).await?;
    if already_done {
        return Ok(());
    }

    info!("Running character-index migration v1");

    let keys = scan_keys_matching(con, "character:*", 400).await?;
    let character_ids: Vec<u64> = keys
        .iter()
        .filter(|key| key.as_str() != CHARACTER_NEXT_ID_KEY)
        .filter_map(|key| parse_numeric_id(API_CHARACTER_KEY_PREFIX, key))
        .collect();
    let scanned = character_ids.len();
    let mut added_to_account = 0_usize;
    let mut name_claims = 0_usize;
    let mut name_conflicts = 0_usize;

    for id_batch in character_ids.chunks(PIPELINE_BATCH_SIZE) {
        let mut read_pipe = redis::pipe();
        for id in id_batch {
            read_pipe
                .cmd("HMGET")
                .arg(api_character_key(*id))
                .arg("account_id")
                .arg("name");
        }
        let rows: Vec<(Option<u64>, Option<String>)> = read_pipe.query_async(&mut *con).await?;

        let mut sadd_pipe = redis::pipe();
        let mut sadd_count = 0usize;
        let mut claim_entries: Vec<(u64, String, String)> = Vec::new();

        for (&character_id, (account_id, name)) in id_batch.iter().zip(rows) {
            if let Some(account_id) = account_id {
                sadd_pipe
                    .cmd("SADD")
                    .arg(account_characters_set_key(account_id))
                    .arg(character_id);
                sadd_count += 1;
            }
            if let Some(name) = name
                && !name.trim().is_empty()
            {
                let claim_key = character_name_claim_key(&name.to_ascii_lowercase());
                claim_entries.push((character_id, name, claim_key));
            }
        }

        if sadd_count > 0 {
            let results: Vec<i64> = sadd_pipe.query_async(&mut *con).await?;
            added_to_account += results.into_iter().filter(|&n| n > 0).count();
        }

        if !claim_entries.is_empty() {
            let mut claim_pipe = redis::pipe();
            for (character_id, _, claim_key) in &claim_entries {
                claim_pipe
                    .cmd("SET")
                    .arg(claim_key)
                    .arg(*character_id)
                    .arg("NX");
            }
            let results: Vec<Option<String>> = claim_pipe.query_async(&mut *con).await?;
            for ((character_id, name, claim_key), created) in claim_entries.into_iter().zip(results)
            {
                if created.is_some() {
                    name_claims += 1;
                } else {
                    let existing: Option<u64> = con.get(&claim_key).await?;
                    if existing != Some(character_id) {
                        name_conflicts += 1;
                        log::warn!(
                            "character-index migration: name '{}' already claimed by character {:?}, leaving claim untouched for character {}",
                            name,
                            existing,
                            character_id
                        );
                    }
                }
            }
        }
    }

    let _: () = con.set(CHAR_INDEX_MIGRATION_KEY, "done").await?;

    info!(
        "character-index migration v1 complete: scanned={scanned}, set_added={added_to_account}, name_claims={name_claims}, name_conflicts={name_conflicts}",
    );

    Ok(())
}
