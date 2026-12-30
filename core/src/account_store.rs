//! Shared Valkey key schema for accounts, API characters, login tickets,
//! diagnostics sessions, and password resets.
//!
//! Centralises these key builders in `core` so the `api` and `server` crates
//! agree on exact key formats without duplicating string literals.

/// Valkey counter incremented to allocate new API account IDs.
pub const ACCOUNT_NEXT_ID_KEY: &str = "account:next_id";

/// Valkey key prefix for account hashes (`account:{id}`).
pub const ACCOUNT_KEY_PREFIX: &str = "account:";

/// Valkey counter incremented to allocate new API character IDs.
pub const CHARACTER_NEXT_ID_KEY: &str = "character:next_id";

/// Valkey key prefix for API-managed character hashes (`character:{id}`).
pub const API_CHARACTER_KEY_PREFIX: &str = "character:";

/// Migration marker key for the v1 per-account character index backfill.
pub const CHAR_INDEX_MIGRATION_KEY: &str = "migration:char_indexes:v1";

/// Build the Valkey key for an account hash (`account:{account_id}`).
///
/// # Arguments
///
/// * `account_id` - Numeric account identifier.
///
/// # Returns
///
/// * The formatted key.
pub fn account_key(account_id: u64) -> String {
    format!("{ACCOUNT_KEY_PREFIX}{account_id}")
}

/// Build the Valkey claim key for a lowercased username (`account:username:{username_lc}`).
///
/// # Arguments
///
/// * `username_lc` - Lowercased username.
///
/// # Returns
///
/// * The formatted claim key.
pub fn account_username_key(username_lc: &str) -> String {
    format!("account:username:{username_lc}")
}

/// Build the Valkey claim key for a lowercased email (`account:email:{email_lc}`).
///
/// # Arguments
///
/// * `email_lc` - Lowercased email address.
///
/// # Returns
///
/// * The formatted claim key.
pub fn account_email_key(email_lc: &str) -> String {
    format!("account:email:{email_lc}")
}

/// Build the Valkey key for the per-account character ID set
/// (`account:{account_id}:characters`).
///
/// # Arguments
///
/// * `account_id` - Owning account identifier.
///
/// # Returns
///
/// * The formatted set key.
pub fn account_characters_set_key(account_id: u64) -> String {
    format!("account:{account_id}:characters")
}

/// Build the Valkey key for an API-managed character hash (`character:{character_id}`).
///
/// # Arguments
///
/// * `character_id` - Numeric API character identifier.
///
/// # Returns
///
/// * The formatted hash key.
pub fn api_character_key(character_id: u64) -> String {
    format!("{API_CHARACTER_KEY_PREFIX}{character_id}")
}

/// Build the Valkey key used to claim a character name globally
/// (`character:name:{name_lc}`).
///
/// # Arguments
///
/// * `name_lc` - Lowercased character name.
///
/// # Returns
///
/// * The formatted claim key.
pub fn character_name_claim_key(name_lc: &str) -> String {
    format!("character:name:{name_lc}")
}

/// Build the Valkey key holding the API character ID that owns gameplay slot
/// `server_id` (`game:char_owner:{server_id}`).
///
/// # Arguments
///
/// * `server_id` - Internal gameplay character slot index.
///
/// # Returns
///
/// * The formatted reverse-link key.
pub fn character_slot_owner_key(server_id: u32) -> String {
    format!("game:char_owner:{server_id}")
}

/// Build the Valkey key holding a one-time game login ticket
/// (`game_login_ticket:{ticket}`).
///
/// # Arguments
///
/// * `ticket` - Random ticket identifier.
///
/// # Returns
///
/// * The formatted ticket key.
pub fn game_login_ticket_key(ticket: u64) -> String {
    format!("game_login_ticket:{ticket}")
}

/// Build the Valkey key holding a diagnostics session token
/// (`diag_token:{token}`).
///
/// # Arguments
///
/// * `token` - Bearer token issued alongside a game login ticket.
///
/// # Returns
///
/// * The formatted diagnostics token key.
pub fn diag_token_key(token: &str) -> String {
    format!("diag_token:{token}")
}

/// Build the Valkey key holding an active password reset code for an account
/// (`password_reset:{account_id}`).
///
/// # Arguments
///
/// * `account_id` - Account identifier.
///
/// # Returns
///
/// * The formatted password-reset key.
pub fn password_reset_key(account_id: u64) -> String {
    format!("password_reset:{account_id}")
}

/// Build the Valkey key tracking per-IP password reset request attempts
/// (`password_reset_attempts:{ip}`).
///
/// # Arguments
///
/// * `ip` - Client IP address.
///
/// # Returns
///
/// * The formatted rate-limit key.
pub fn password_reset_attempts_key(ip: impl std::fmt::Display) -> String {
    format!("password_reset_attempts:{ip}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_and_character_keys_match_schema() {
        assert_eq!(account_key(42), "account:42");
        assert_eq!(account_username_key("alice"), "account:username:alice");
        assert_eq!(account_email_key("a@b.com"), "account:email:a@b.com");
        assert_eq!(account_characters_set_key(42), "account:42:characters");
        assert_eq!(api_character_key(7), "character:7");
        assert_eq!(character_name_claim_key("piltur"), "character:name:piltur");
        assert_eq!(character_slot_owner_key(12), "game:char_owner:12");
        assert_eq!(game_login_ticket_key(99), "game_login_ticket:99");
        assert_eq!(diag_token_key("tok"), "diag_token:tok");
        assert_eq!(password_reset_key(42), "password_reset:42");
        assert_eq!(
            password_reset_attempts_key("127.0.0.1"),
            "password_reset_attempts:127.0.0.1"
        );
    }
}
