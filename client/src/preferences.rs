use std::{
    collections::BTreeMap,
    fmt, fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use mag_core::autoloot::AutolootConfig;

use crate::types::mouse::MouseModifierBindings;
use crate::{types::controller::ControllerBindings, ui::keybindings::KeyBindings};

/// Number of skill-bar binding slots.
pub const NUMBER_OF_KEYBINDS: usize = 10;

/// Persisted position and size of a movable UI window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowLayout {
    /// Left edge in logical viewport pixels.
    pub x: i32,
    /// Top edge in logical viewport pixels.
    pub y: i32,
    /// Width in logical viewport pixels.
    pub width: u32,
    /// Height in logical viewport pixels.
    pub height: u32,
}

// ---------------------------------------------------------------------------
// Per-character settings
// ---------------------------------------------------------------------------

/// Settings that are scoped to a specific character.
///
/// These are persisted inside each character's entry in the profile file and
/// are never shared across characters or stored in the global section.
/// Only data that is truly character-specific lives here: skill keybinds,
/// keyboard action bindings, and remembered panel positions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CharacterSettings {
    /// Skill keybinds for the primary bar slots 1-10. `Some(skill_nr)` if bound.
    #[serde(default)]
    pub skill_keybinds: [Option<usize>; NUMBER_OF_KEYBINDS],
    /// Skill keybinds for the secondary bar slots 1-10, accessed by holding
    /// Shift (keyboard/mouse) or LT (controller). `Some(skill_nr)` if bound.
    #[serde(default)]
    pub skill_keybinds_secondary: [Option<usize>; NUMBER_OF_KEYBINDS],
    /// Saved position of the inventory panel, or `None` for default.
    #[serde(default)]
    pub inventory_panel_pos: Option<(i32, i32)>,
    /// Saved position of the skills panel, or `None` for default.
    #[serde(default)]
    pub skills_panel_pos: Option<(i32, i32)>,
    /// Saved position of the settings panel, or `None` for default.
    #[serde(default)]
    pub settings_panel_pos: Option<(i32, i32)>,
    /// Saved position and size of the chat window, or `None` for default.
    #[serde(default)]
    pub chat_window: Option<WindowLayout>,
    /// Saved position of the expanded minimap window, or `None` for default.
    #[serde(default)]
    pub minimap_window_pos: Option<(i32, i32)>,
    /// Saved top-left position of the HUD compass, or `None` for default.
    #[serde(default)]
    pub compass_pos: Option<(i32, i32)>,
    /// Saved top-left position of the helper window, or `None` for default.
    #[serde(default)]
    pub helper_window_pos: Option<(i32, i32)>,
    /// UI viewport size `(width, height)` the saved panel positions above are
    /// expressed in. Used to convert them when the profile is loaded at a
    /// different UI scale; `None` (older profiles) means the native
    /// `960 × 540` layout.
    #[serde(default)]
    pub layout_ui_size: Option<(u32, u32)>,
    /// Keyboard bindings mapping game actions to key combinations.
    #[serde(default)]
    pub key_bindings: KeyBindings,
    /// Controller button bindings for skill-bar slots 1–9.
    #[serde(default)]
    pub controller_bindings: ControllerBindings,
    /// Mouse side-button bindings that temporarily mimic Ctrl/Shift.
    #[serde(default)]
    pub mouse_modifier_bindings: MouseModifierBindings,
    /// Whether graves adjacent to the player are automatically looted on
    /// each server tick. Defaults to `true`. Toggle with `/autoloot`.
    #[serde(default = "default_auto_loot_graves")]
    pub auto_loot_graves: bool,
    /// Which item categories the auto-looter takes from graves. Uploaded to
    /// the server after login and whenever it changes.
    #[serde(default)]
    pub autoloot: AutolootConfig,
}

/// Returns the default value of `true` for
/// [`CharacterSettings::auto_loot_graves`].
fn default_auto_loot_graves() -> bool {
    true
}

impl Default for CharacterSettings {
    fn default() -> Self {
        Self {
            skill_keybinds: [None; NUMBER_OF_KEYBINDS],
            skill_keybinds_secondary: [None; NUMBER_OF_KEYBINDS],
            inventory_panel_pos: None,
            skills_panel_pos: None,
            settings_panel_pos: None,
            chat_window: None,
            minimap_window_pos: None,
            compass_pos: None,
            helper_window_pos: None,
            layout_ui_size: None,
            key_bindings: KeyBindings::default(),
            controller_bindings: ControllerBindings::default(),
            mouse_modifier_bindings: MouseModifierBindings::default(),
            auto_loot_graves: true,
            autoloot: AutolootConfig::default(),
        }
    }
}

/// Window display mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DisplayMode {
    Windowed,
    Fullscreen,
    #[default]
    BorderlessFullscreen,
}

impl fmt::Display for DisplayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windowed => write!(f, "Windowed"),
            Self::Fullscreen => write!(f, "Fullscreen"),
            Self::BorderlessFullscreen => write!(f, "Borderless Fullscreen"),
        }
    }
}

impl DisplayMode {
    /// All variants in UI display order.
    pub const ALL: [DisplayMode; 3] = [
        DisplayMode::Windowed,
        DisplayMode::Fullscreen,
        DisplayMode::BorderlessFullscreen,
    ];
}

/// World lighting renderer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightingMode {
    /// Legacy flat per-sprite darkness (16 steps), matching the original client.
    Classic,
    /// Per-pixel interpolated lighting with colored infrared/underwater tints.
    #[default]
    Smooth,
}

const LOG_FILE_NAME: &str = "mag_client.log";
const PERF_LOG_FILE_NAME: &str = "mag_client_perf.log";
const PROFILE_FILE_NAME: &str = "mag_profile.json";
const KNOWN_HOSTS_FILE: &str = "mag_known_hosts.json";

/// Identifies a specific character for profile look-up.
#[derive(Clone, Debug)]
pub struct CharacterIdentity {
    pub id: u64,
    pub name: String,
    pub account_username: Option<String>,
}

/// Unified settings for both global (all-character) and per-character
/// preferences. Loaded from / saved to the JSON profile file.
///
/// Global fields apply to all characters on the machine: audio, display,
/// and gameplay toggles that a player typically wants consistent regardless
/// of which character they log in as.
///
/// Per-character fields are nested in [`CharacterSettings`] and are keyed by
/// character identity, ensuring each character has its own independent
/// skill keybinds and UI layout.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// Whether background music is enabled.
    #[serde(default = "default_true")]
    pub music_enabled: bool,
    /// Window display mode.
    #[serde(default)]
    pub display_mode: DisplayMode,
    /// Whether pixel-perfect (integer) scaling is active.
    #[serde(default)]
    pub pixel_perfect_scaling: bool,
    /// Whether VSync is enabled.
    #[serde(default = "default_true")]
    pub vsync_enabled: bool,
    /// Whether shadow rendering is enabled.
    #[serde(default = "default_true")]
    pub shadows_enabled: bool,
    /// Whether spell visual effects are rendered.
    #[serde(default = "default_true")]
    pub spell_effects_enabled: bool,
    /// Which world lighting renderer is used (classic flat or smooth per-pixel).
    #[serde(default)]
    pub lighting_mode: LightingMode,
    /// Whether weather / ambient particle effects are rendered.
    #[serde(default = "default_true")]
    pub weather_enabled: bool,
    /// Intensity multiplier for weather / ambient particle effects
    /// (0.0 = off, 1.0 = full server intensity).
    #[serde(default = "default_weather_intensity")]
    pub weather_intensity: f32,
    /// In-game HUD scale factor (`0.5..=1.0`; lower values render UI widgets
    /// smaller at a higher logical UI resolution over the `960 × 540` world).
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    /// Master volume (0.0–1.0).
    #[serde(default = "default_master_volume")]
    pub master_volume: f32,
    /// Wall-hiding toggle.
    #[serde(default = "default_true")]
    pub hide: bool,
    /// Overhead player name display toggle.
    #[serde(default = "default_true")]
    pub show_names: bool,
    /// Overhead health percentage display toggle.
    #[serde(default = "default_true")]
    pub show_proz: bool,
    /// Overhead danger glyph display toggle for hostile NPCs.
    #[serde(default = "default_true")]
    pub show_danger_glyphs: bool,
    /// Whether context-sensitive helper text is shown near the cursor.
    #[serde(default = "default_true")]
    pub show_helper_text: bool,
    /// Whether helper text is replaced with the cursor's logical screen position.
    #[serde(default)]
    pub show_positions: bool,
    /// Whether the helper window (control hints + next objectives) is shown.
    #[serde(default = "default_true")]
    pub show_helper_window: bool,
    /// Whether the chat box fades out after a period of inactivity.
    #[serde(default)]
    pub chat_auto_hide: bool,
    /// Per-character settings (skill keybinds and UI panel positions).
    #[serde(default)]
    pub character: CharacterSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            music_enabled: true,
            display_mode: DisplayMode::default(),
            pixel_perfect_scaling: false,
            vsync_enabled: true,
            shadows_enabled: true,
            spell_effects_enabled: true,
            lighting_mode: LightingMode::default(),
            weather_enabled: true,
            weather_intensity: 1.0,
            ui_scale: default_ui_scale(),
            master_volume: default_master_volume(),
            hide: true,
            show_names: true,
            show_proz: true,
            show_danger_glyphs: true,
            show_helper_text: true,
            show_positions: false,
            show_helper_window: true,
            chat_auto_hide: false,
            character: CharacterSettings::default(),
        }
    }
}

/// Internal JSON container for a character's saved settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct CharacterEntry {
    character_id: u64,
    character_name: String,
    account_username: Option<String>,
    #[serde(flatten)]
    character: CharacterSettings,
}

/// Top-level JSON structure persisted to `mag_profile.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ProfileStorage {
    version: u32,
    #[serde(default)]
    last_username: Option<String>,
    #[serde(default)]
    global: Settings,
    #[serde(default)]
    characters: BTreeMap<String, CharacterEntry>,
}

impl Default for ProfileStorage {
    fn default() -> Self {
        Self {
            version: 1,
            last_username: None,
            global: Settings::default(),
            characters: BTreeMap::new(),
        }
    }
}

/// Serde helper: returns `true` for default values of new boolean fields.
fn default_true() -> bool {
    true
}

/// Serde helper: returns the default master volume (full).
fn default_master_volume() -> f32 {
    1.0
}

/// Serde helper: returns the default weather intensity multiplier.
fn default_weather_intensity() -> f32 {
    1.0
}

/// Serde helper: returns the default in-game UI scale factor (`1.0`).
fn default_ui_scale() -> f32 {
    crate::constants::UI_SCALE_DEFAULT
}

/// Returns a `Settings` snapshot containing only global fields.
///
/// Character-scoped fields are always reset to defaults so account-level
/// profile state cannot leak skill bindings or panel layout between
/// characters.
fn global_settings_only(settings: &Settings) -> Settings {
    Settings {
        music_enabled: settings.music_enabled,
        display_mode: settings.display_mode,
        pixel_perfect_scaling: settings.pixel_perfect_scaling,
        vsync_enabled: settings.vsync_enabled,
        shadows_enabled: settings.shadows_enabled,
        spell_effects_enabled: settings.spell_effects_enabled,
        lighting_mode: settings.lighting_mode,
        weather_enabled: settings.weather_enabled,
        weather_intensity: settings.weather_intensity.clamp(0.0, 1.0),
        ui_scale: settings.ui_scale.clamp(
            crate::constants::UI_SCALE_MIN,
            crate::constants::UI_SCALE_MAX,
        ),
        master_volume: settings.master_volume.clamp(0.0, 1.0),
        hide: settings.hide,
        show_names: settings.show_names,
        show_proz: settings.show_proz,
        show_danger_glyphs: settings.show_danger_glyphs,
        show_helper_text: settings.show_helper_text,
        show_positions: settings.show_positions,
        show_helper_window: settings.show_helper_window,
        chat_auto_hide: settings.chat_auto_hide,
        character: CharacterSettings::default(),
    }
}

/// Builds the BTreeMap key used to store a character's profile.
///
/// # Arguments
/// * `identity` - The character to key.
///
/// # Returns
/// * A string in the form `"<username>:<character_id>"`.
fn profile_key(identity: &CharacterIdentity) -> String {
    let username = identity
        .account_username
        .as_deref()
        .unwrap_or("unknown_account");
    format!("{username}:{}", identity.id)
}

/// Returns the directory used for all writable runtime files
/// (profile JSON, log file, etc.) and ensures it exists.
///
/// **`MAG_CLIENT_DATA_DIR`** — when set and non-empty, overrides every
/// platform default below. Used by automation/perf runs to keep a scripted
/// session's profile, logs and known-hosts separate from the user's own.
///
/// **macOS / Linux** — files are stored in `~/.men-among-gods/` so that:
///   * macOS `.app` bundles are not broken (Apple prohibits writing inside the
///     bundle, and the OS sets CWD to `/` on launch, making relative paths
///     fail with "permission denied").
///   * Linux follows the convention of a dotfolder in `$HOME`.
///
/// **Windows** — files are stored next to the executable, matching the
/// existing behaviour and expectations for a portable Windows install.
fn data_directory() -> PathBuf {
    if let Some(dir) = std::env::var_os("MAG_CLIENT_DATA_DIR")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
    {
        if let Err(e) = fs::create_dir_all(&dir) {
            eprintln!(
                "Warning: could not create data directory '{}': {}",
                dir.display(),
                e
            );
        }
        return dir;
    }

    #[cfg(unix)]
    {
        // Prefer $HOME; fall back to the exe directory on the rare chance
        // $HOME is unset (e.g. stripped environments / CI containers).
        let dir = std::env::var("HOME")
            .map(|home| PathBuf::from(home).join(".men-among-gods"))
            .unwrap_or_else(|_| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|p| p.to_path_buf()))
                    .unwrap_or_else(|| PathBuf::from("."))
            });

        if let Err(e) = fs::create_dir_all(&dir) {
            eprintln!(
                "Warning: could not create data directory '{}': {}",
                dir.display(),
                e
            );
        }

        dir
    }

    #[cfg(not(unix))]
    {
        // Windows: keep files next to the executable (portable install).
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }
}

/// Returns the path to the JSON profile file (`mag_profile.json`).
///
/// # Returns
///
/// * Value returned by `profile_file_path`.
pub fn profile_file_path() -> PathBuf {
    data_directory().join(PROFILE_FILE_NAME)
}

/// Returns `true` if a saved profile file already exists on disk.
///
/// Used at startup to determine whether this is the first run so that
/// platform-specific defaults can be applied exactly once.
///
/// # Returns
///
/// * `true` if `mag_profile.json` is present, `false` otherwise.
pub fn profile_exists() -> bool {
    profile_file_path().exists()
}

/// Returns the path to the log file (`mag_client.log`).
pub fn log_file_path() -> PathBuf {
    data_directory().join(LOG_FILE_NAME)
}

/// Returns the path to the perf log file (`mag_client_perf.log`).
pub fn perf_log_file_path() -> PathBuf {
    data_directory().join(PERF_LOG_FILE_NAME)
}

/// Returns the path to the trusted hosts file (`known_hosts.json`).
///
/// # Returns
///
/// * Value returned by `known_hosts_file_path`.
pub fn known_hosts_file_path() -> PathBuf {
    data_directory().join(KNOWN_HOSTS_FILE)
}

fn read_storage(path: &Path) -> ProfileStorage {
    let Ok(raw) = fs::read_to_string(path) else {
        return ProfileStorage::default();
    };

    match serde_json::from_str::<ProfileStorage>(&raw) {
        Ok(storage) => storage,
        Err(err) => {
            log::warn!(
                "Failed to parse persisted SDL client profile at {}: {}",
                path.display(),
                err
            );
            ProfileStorage::default()
        }
    }
}

fn write_storage(path: &Path, storage: &ProfileStorage) -> Result<(), String> {
    let tmp_path = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(storage)
        .map_err(|err| format!("Failed to serialize profile JSON: {err}"))?;

    fs::write(&tmp_path, json).map_err(|err| {
        format!(
            "Failed to write profile temp file {}: {err}",
            tmp_path.display()
        )
    })?;
    fs::rename(&tmp_path, path)
        .map_err(|err| format!("Failed to replace profile file {}: {err}", path.display()))?;
    Ok(())
}

/// Loads a character's saved settings from disk, merging global and
/// per-character fields into a single [`Settings`].
///
/// # Arguments
/// * `identity` - The character to look up.
///
/// # Returns
/// * The merged character settings. Global fields always come from the
///   global section. Per-character fields come from the character entry
///   when present, otherwise they fall back to defaults.
pub fn load_settings(identity: &CharacterIdentity) -> Settings {
    let path = profile_file_path();
    let storage = read_storage(&path);
    let mut settings = global_settings_only(&storage.global);
    let key = profile_key(identity);
    if let Some(entry) = storage.characters.get(&key) {
        settings.character = entry.character.clone();
    }
    settings
}

/// Loads the global (non-character) settings from disk, returning
/// defaults if the file is missing or corrupt.
///
/// Per-character fields will be at their defaults; callers that only
/// need global fields (e.g. the login scene) should use this.
///
/// # Returns
/// * A [`Settings`] whose global fields are populated from disk.
pub fn load_global_settings() -> Settings {
    let path = profile_file_path();
    let storage = read_storage(&path);
    global_settings_only(&storage.global)
}

/// Persists the global fields of `settings` to the profile file.
///
/// Only global settings fields are written. Per-character fields and the
/// `last_username` value are preserved as-is.
///
/// # Arguments
/// * `settings` - The settings whose global fields to save.
///
/// # Returns
/// * `Ok(())` on success, `Err(String)` with a description on I/O failure.
pub fn save_global_settings(settings: &Settings) -> Result<(), String> {
    let path = profile_file_path();
    let mut storage = read_storage(&path);
    storage.global = global_settings_only(settings);
    write_storage(&path, &storage)
}

/// Returns the username from the most recent successful login, or `None` if
/// no login has been saved yet.
///
/// # Returns
///
/// * `Some` value when `load_last_username` produces one, otherwise `None`.
pub fn load_last_username() -> Option<String> {
    let path = profile_file_path();
    read_storage(&path).last_username
}

/// Persists `username` as the most recently used login name.
///
/// # Arguments
/// * `username` - The account name to remember.
///
/// # Returns
/// * `Ok(())` on success, `Err(String)` with a description on I/O failure.
pub fn save_last_username(username: &str) -> Result<(), String> {
    let path = profile_file_path();
    let mut storage = read_storage(&path);
    storage.last_username = Some(username.to_owned());
    write_storage(&path, &storage)
}

/// OS keyring service name under which remembered password hashes are stored.
const KEYRING_SERVICE: &str = "men-among-gods-reforged";

/// Opens the OS keyring entry (Keychain, Credential Manager, or Secret
/// Service) for `username`'s remembered password hash.
///
/// # Arguments
/// * `username` - Account name; trimmed and lowercased like the API does.
///
/// # Returns
/// * The keyring entry, or `None` for a blank username.
/// * `Err` when the platform credential store is unavailable.
fn password_hash_entry(username: &str) -> Result<Option<keyring::Entry>, keyring::Error> {
    let username = username.trim().to_lowercase();
    if username.is_empty() {
        return Ok(None);
    }
    keyring::Entry::new(KEYRING_SERVICE, &username).map(Some)
}

/// Outcome of querying the OS keyring for a remembered password hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordHashLookup {
    /// A password hash is stored for the account.
    Found(String),
    /// Confirmed absent (blank username or `keyring::Error::NoEntry`).
    NotFound,
    /// The OS keyring could not be read (e.g. user denied access or backend error).
    Unavailable,
}

/// Queries the OS keyring for `username`'s remembered Argon2 password hash,
/// distinguishing a confirmed absence from an unreadable keyring.
///
/// The hash is what the client sends to the API in place of the password,
/// so it is a password-equivalent credential and never touches disk outside
/// the platform credential store.
///
/// # Arguments
/// * `username` - Account name.
///
/// # Returns
/// * [`PasswordHashLookup::Found`] when a hash is stored.
/// * [`PasswordHashLookup::NotFound`] when the username is blank or no entry exists.
/// * [`PasswordHashLookup::Unavailable`] when reading the keyring failed (logged).
pub fn lookup_password_hash(username: &str) -> PasswordHashLookup {
    match password_hash_entry(username)
        .and_then(|entry| entry.map(|e| e.get_password()).transpose())
    {
        Ok(Some(hash)) => PasswordHashLookup::Found(hash),
        Ok(None) | Err(keyring::Error::NoEntry) => PasswordHashLookup::NotFound,
        Err(err) => {
            log::warn!("Failed to read remembered password from OS keyring: {err}");
            PasswordHashLookup::Unavailable
        }
    }
}

/// Loads the remembered Argon2 password hash for `username` from the OS
/// keyring.
///
/// # Arguments
/// * `username` - Account name.
///
/// # Returns
/// * `Some(hash)` when one is stored, `None` when absent or the keyring
///   cannot be read (logged).
pub fn load_password_hash(username: &str) -> Option<String> {
    match lookup_password_hash(username) {
        PasswordHashLookup::Found(hash) => Some(hash),
        PasswordHashLookup::NotFound | PasswordHashLookup::Unavailable => None,
    }
}

/// Stores `password_hash` for `username` in the OS keyring.
///
/// # Arguments
/// * `username` - Account name.
/// * `password_hash` - Argon2 PHC string sent to the API at login.
///
/// # Returns
/// * `Ok(())` on success, `Err(String)` when the keyring rejects the write.
pub fn save_password_hash(username: &str, password_hash: &str) -> Result<(), String> {
    match password_hash_entry(username) {
        Ok(Some(entry)) => entry.set_password(password_hash),
        Ok(None) => return Ok(()),
        Err(err) => Err(err),
    }
    .map_err(|err| format!("Failed to save password to OS keyring: {err}"))
}

/// Removes any remembered password hash for `username` from the OS keyring.
///
/// # Arguments
/// * `username` - Account name.
///
/// # Returns
/// * `Ok(())` when removed or nothing was stored, `Err(String)` otherwise.
pub fn delete_password_hash(username: &str) -> Result<(), String> {
    match password_hash_entry(username)
        .and_then(|entry| entry.map(|e| e.delete_credential()).transpose())
    {
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(format!("Failed to remove password from OS keyring: {err}")),
    }
}

/// Persists a character's settings to the profile file.
///
/// Both the global fields (in the global section) and per-character
/// fields (in the character entry) are written.
///
/// # Arguments
/// * `identity` - The character whose settings to save.
/// * `settings` - The full settings to persist.
///
/// # Returns
/// * `Ok(())` on success, `Err(String)` with a description on I/O failure.
pub fn save_settings(identity: &CharacterIdentity, settings: &Settings) -> Result<(), String> {
    let path = profile_file_path();
    let mut storage = read_storage(&path);
    // Update global fields.
    storage.global = global_settings_only(settings);
    // Insert / update character entry.
    let key = profile_key(identity);
    storage.characters.insert(
        key,
        CharacterEntry {
            character_id: identity.id,
            character_name: identity.name.clone(),
            account_username: identity.account_username.clone(),
            character: settings.character.clone(),
        },
    );
    write_storage(&path, &storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "touches the real OS keyring"]
    fn password_hash_keyring_roundtrip() {
        let user = "MAG_Keyring_Test_User";
        delete_password_hash(user).unwrap();
        assert_eq!(load_password_hash(user), None);

        save_password_hash(user, "$argon2id$test").unwrap();
        // Lookup is case/whitespace-insensitive like the API's username index.
        assert_eq!(
            load_password_hash(" mag_keyring_test_user ").as_deref(),
            Some("$argon2id$test")
        );

        delete_password_hash(user).unwrap();
        assert_eq!(load_password_hash(user), None);
        delete_password_hash(user).unwrap();
    }

    #[test]
    fn settings_serde_roundtrip() {
        let s = Settings {
            music_enabled: false,
            display_mode: DisplayMode::BorderlessFullscreen,
            shadows_enabled: true,
            master_volume: 0.75,
            show_helper_text: false,
            show_positions: true,
            character: CharacterSettings {
                skill_keybinds: [
                    None,
                    Some(42),
                    None,
                    None,
                    Some(7),
                    None,
                    None,
                    None,
                    None,
                    None,
                ],
                ..CharacterSettings::default()
            },
            ..Settings::default()
        };

        let json = serde_json::to_string(&s).unwrap();
        let deserialized: Settings = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.music_enabled, s.music_enabled);
        assert_eq!(deserialized.display_mode, s.display_mode);
        assert_eq!(deserialized.shadows_enabled, s.shadows_enabled);
        assert!((deserialized.weather_intensity - s.weather_intensity).abs() < f32::EPSILON);
        assert!((deserialized.master_volume - s.master_volume).abs() < f32::EPSILON);
        assert_eq!(
            deserialized.character.skill_keybinds,
            s.character.skill_keybinds
        );
        assert_eq!(deserialized.show_helper_text, s.show_helper_text);
        assert_eq!(deserialized.show_positions, s.show_positions);
        assert_eq!(deserialized.show_danger_glyphs, s.show_danger_glyphs);
    }

    #[test]
    fn settings_default_from_empty_json() {
        let deserialized: Settings = serde_json::from_str("{}").unwrap();
        let defaults = Settings::default();

        assert_eq!(deserialized.music_enabled, defaults.music_enabled);
        assert_eq!(deserialized.display_mode, defaults.display_mode);
        assert_eq!(deserialized.shadows_enabled, defaults.shadows_enabled);
        assert!((deserialized.weather_intensity - defaults.weather_intensity).abs() < f32::EPSILON);
        assert!((deserialized.master_volume - defaults.master_volume).abs() < f32::EPSILON);
        assert_eq!(deserialized.show_helper_text, defaults.show_helper_text);
        assert_eq!(deserialized.show_positions, defaults.show_positions);
        assert_eq!(deserialized.show_danger_glyphs, defaults.show_danger_glyphs);
        assert!(
            !deserialized.chat_auto_hide,
            "chat must stay visible by default"
        );
        assert_eq!(
            deserialized.character.skill_keybinds,
            defaults.character.skill_keybinds
        );
        assert_eq!(
            deserialized.character.mouse_modifier_bindings,
            defaults.character.mouse_modifier_bindings
        );
        assert_eq!(deserialized.character.autoloot, AutolootConfig::default());
    }

    #[test]
    fn character_settings_autoloot_config_roundtrip() {
        use mag_core::autoloot::{AutolootCategories, EyeRank};

        let settings = CharacterSettings {
            autoloot: AutolootConfig {
                categories: AutolootCategories::GOLD | AutolootCategories::GREENLING_EYES,
                ratling_min_rank: EyeRank::Count,
                greenling_min_rank: EyeRank::King,
            },
            ..CharacterSettings::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let deserialized: CharacterSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.autoloot, settings.autoloot);
    }

    #[test]
    fn character_settings_missing_mouse_modifier_bindings_default_unbound() {
        let deserialized: CharacterSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            deserialized.mouse_modifier_bindings,
            MouseModifierBindings::default()
        );
    }

    #[test]
    fn settings_missing_show_positions_defaults_false() {
        let deserialized: Settings = serde_json::from_str(r#"{"show_helper_text":true}"#).unwrap();

        assert!(deserialized.show_helper_text);
        assert!(!deserialized.show_positions);
    }

    #[test]
    fn profile_key_with_username() {
        let identity = CharacterIdentity {
            id: 99,
            name: "TestChar".to_owned(),
            account_username: Some("alice".to_owned()),
        };
        assert_eq!(profile_key(&identity), "alice:99");
    }

    #[test]
    fn profile_key_without_username() {
        let identity = CharacterIdentity {
            id: 7,
            name: "NoAccount".to_owned(),
            account_username: None,
        };
        assert_eq!(profile_key(&identity), "unknown_account:7");
    }

    #[test]
    fn profile_storage_serde_roundtrip() {
        let storage = ProfileStorage {
            version: 1,
            last_username: Some("bob".to_owned()),
            global: Settings {
                music_enabled: false,
                vsync_enabled: true,
                ..Settings::default()
            },
            characters: BTreeMap::new(),
        };

        let json = serde_json::to_string_pretty(&storage).unwrap();
        let deserialized: ProfileStorage = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.version, 1);
        assert_eq!(deserialized.last_username.as_deref(), Some("bob"));
        assert!(!deserialized.global.music_enabled);
        assert!(deserialized.global.vsync_enabled);
        assert!(deserialized.characters.is_empty());
    }

    #[test]
    fn character_settings_skill_keybinds_default_all_none() {
        let cs = CharacterSettings::default();
        assert!(cs.skill_keybinds.iter().all(|s| s.is_none()));
    }

    #[test]
    fn character_settings_independent_across_characters() {
        // Two characters with different skill_keybinds must not share data.
        let mut cs1 = CharacterSettings::default();
        let cs2 = CharacterSettings::default();
        cs1.skill_keybinds[0] = Some(5);
        assert_ne!(cs1.skill_keybinds[0], cs2.skill_keybinds[0]);
    }

    #[test]
    fn global_settings_shadows_and_volume_are_not_per_character() {
        // Verify that shadows_enabled and master_volume live on Settings, not CharacterSettings.
        let s = Settings {
            shadows_enabled: true,
            master_volume: 0.5,
            ..Settings::default()
        };
        // CharacterSettings must not have these fields — confirmed by the struct definition.
        assert!(s.shadows_enabled);
        assert!((s.master_volume - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn settings_hud_toggle_defaults() {
        let s = Settings::default();
        assert!(s.show_names);
        assert!(s.show_proz);
        assert!(s.hide);
        assert!(s.show_helper_text);
        assert!(!s.show_positions);
        assert!(s.spell_effects_enabled);
    }

    #[test]
    fn settings_hud_toggles_serde_roundtrip() {
        let s = Settings {
            show_names: false,
            show_proz: false,
            hide: true,
            show_positions: true,
            spell_effects_enabled: false,
            ..Settings::default()
        };

        let json = serde_json::to_string(&s).unwrap();
        let d: Settings = serde_json::from_str(&json).unwrap();

        assert!(!d.show_names);
        assert!(!d.show_proz);
        assert!(d.hide);
        assert!(d.show_positions);
        assert!(!d.spell_effects_enabled);
    }

    #[test]
    fn character_settings_key_bindings_serde_roundtrip() {
        let mut cs = CharacterSettings::default();
        let bindings = KeyBindings::default();
        cs.key_bindings = bindings.clone();

        let json = serde_json::to_string(&cs).unwrap();
        let d: CharacterSettings = serde_json::from_str(&json).unwrap();

        assert_eq!(
            serde_json::to_string(&d.key_bindings).unwrap(),
            serde_json::to_string(&cs.key_bindings).unwrap()
        );
    }

    #[test]
    fn character_window_layouts_serde_roundtrip_and_default() {
        let legacy: CharacterSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.chat_window, None);
        assert_eq!(legacy.minimap_window_pos, None);

        let settings = CharacterSettings {
            chat_window: Some(WindowLayout {
                x: 11,
                y: 22,
                width: 333,
                height: 144,
            }),
            minimap_window_pos: Some((55, 66)),
            ..CharacterSettings::default()
        };
        let json = serde_json::to_string(&settings).unwrap();
        let decoded: CharacterSettings = serde_json::from_str(&json).unwrap();

        assert_eq!(decoded.chat_window, settings.chat_window);
        assert_eq!(decoded.minimap_window_pos, settings.minimap_window_pos);
    }

    #[test]
    fn global_settings_only_clears_character_scoped_fields() {
        let mut settings = Settings {
            weather_intensity: 2.0,
            ..Default::default()
        };
        settings.character.skill_keybinds[0] = Some(42);
        settings.character.inventory_panel_pos = Some((99, 88));
        settings.character.settings_panel_pos = Some((77, 66));
        settings.character.chat_window = Some(WindowLayout {
            x: 1,
            y: 2,
            width: 300,
            height: 200,
        });
        settings.character.minimap_window_pos = Some((33, 44));

        let global = global_settings_only(&settings);

        assert_eq!(global.music_enabled, settings.music_enabled);
        assert_eq!(global.display_mode, settings.display_mode);
        assert!(
            (global.weather_intensity - 1.0).abs() < f32::EPSILON,
            "weather_intensity should be clamped to 1.0"
        );
        assert!(
            global
                .character
                .skill_keybinds
                .iter()
                .all(|slot| slot.is_none())
        );
        assert_eq!(global.character.inventory_panel_pos, None);
        assert_eq!(global.character.settings_panel_pos, None);
        assert_eq!(global.character.chat_window, None);
        assert_eq!(global.character.minimap_window_pos, None);
    }

    #[test]
    fn weather_intensity_default_is_one() {
        let settings = Settings::default();
        assert!((settings.weather_intensity - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn weather_intensity_deserializes_from_empty_json() {
        let deserialized: Settings = serde_json::from_str("{}").unwrap();
        assert!((deserialized.weather_intensity - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn lighting_mode_defaults_to_smooth_and_classic_roundtrips() {
        let legacy: Settings = serde_json::from_str("{\"shadows_enabled\":false}").unwrap();
        assert_eq!(legacy.lighting_mode, LightingMode::Smooth);

        let s = Settings {
            lighting_mode: LightingMode::Classic,
            ..Settings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        let d: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(d.lighting_mode, LightingMode::Classic);
        assert_eq!(
            global_settings_only(&d).lighting_mode,
            LightingMode::Classic
        );
    }
}
