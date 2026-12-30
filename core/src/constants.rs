//! Constants module - contains all game constants ported from the original C++ headers

use bitflags::bitflags;

// =============================================================================
// General Definitions (from gendefs.h)
// =============================================================================

/// Version number encoded as major.minor.patch in hex
pub const VERSION: u32 = 0x020E08;
pub const MINVERSION: u32 = 0x020E08;

/// Ticks per second
pub const TICKS: i32 = 36;

/// Legacy tick rate (18 TPS) that the original C server constants were designed for.
/// Used to scale per-tick values so they produce the same wall-clock rates at
/// any `TICKS` value.  Durations should be expressed as `TICKS * seconds`;
/// per-tick increments ported from C should be scaled by `LEGACY_TICKS / TICKS`
/// (multiply first, then divide, to preserve integer precision).
pub const LEGACY_TICKS: i32 = 18;

/// Microseconds per tick
pub const TICK: i64 = 1_000_000 / TICKS as i64;

/// Convert a legacy 18 TPS tick count into the current tick rate.
///
/// Uses ceiling division so short-lived timers do not collapse to zero when
/// scaled to higher TPS values.
pub const fn scale_legacy_ticks(legacy_ticks: i32) -> i32 {
    if legacy_ticks <= 0 {
        return 0;
    }

    ((legacy_ticks as i64 * TICKS as i64 + LEGACY_TICKS as i64 - 1) / LEGACY_TICKS as i64) as i32
}

/// `u32` helper variant of [`scale_legacy_ticks`].
pub const fn scale_legacy_ticks_u32(legacy_ticks: u32) -> u32 {
    if legacy_ticks == 0 {
        return 0;
    }

    (legacy_ticks as u64 * TICKS as u64).div_ceil(LEGACY_TICKS as u64) as u32
}

/// Server map dimensions
pub const SERVER_MAPX: i32 = 1024;
pub const SERVER_MAPY: i32 = 1024;

/// Maximum entities
pub const MAXCHARS: usize = 8192;
pub const MAXITEM: usize = 96 * 1024;
pub const MAXEFFECT: usize = 4096;
pub const MAXMISSION: usize = 1024;
pub const MAXSKILL: usize = 50;

/// Maximum templates
pub const MAXTCHARS: usize = 4548;
pub const MAXTITEM: usize = 4548;

/// Light distance
pub const LIGHTDIST: i32 = 10;

/// Description length
pub const LENDESC: usize = 200;

/// Home position for mercenaries
pub const HOME_MERCENARY_X: i32 = 512;
pub const HOME_MERCENARY_Y: i32 = 512;

/// Temple/tavern a brand-new character starts at: the Temple of Rebirth
/// tutorial area. Leaving through the magic portal (item driver 46) moves
/// them on to [`HOME_MERCENARY_X`]/[`HOME_MERCENARY_Y`].
pub const HOME_START_X: i32 = 484;
pub const HOME_START_Y: i32 = 125;

/// Say constants
pub const CNTSAY: i32 = TICKS;
pub const MAXSAY: i32 = TICKS * 7;

/// SPEEDTAB row index bounds (character `speed` value).
///
/// `SPEEDTAB` has 20 rows (0..=19) mapping *speed tier* -> tick pattern.
pub const MAX_SPEEDTAB_SPEED_INDEX: usize = SPEEDTAB.len() - 1;

/// SPEEDTAB column index bounds (server/client `ctick` value).
///
/// `SPEEDTAB` has 40 columns (0..=39) mapping tick-in-cycle -> whether to advance.
pub const MAX_CTICK_INDEX: usize = SPEEDTAB[0].len() - 1;
pub const MIN_SPEEDTAB_INDEX: usize = 0;

/// Number of `ctick` values in one SPEEDTAB cycle.
pub const CTICK_CYCLE_LEN: usize = SPEEDTAB[0].len();

/// Backwards-compat alias: historically this meant the `ctick` max index.
pub const MAX_SPEEDTAB_INDEX: usize = MAX_CTICK_INDEX;

/// Character action advances distributed across one 40-tick cycle at 36 TPS.
///
/// Each row preserves the advance count of its legacy 18 TPS counterpart while
/// distributing those advances as evenly as possible to avoid visible pauses
/// in client-side movement interpolation.
// Turn off cargo-fmt for the large SPEEDTAB array.
#[rustfmt::skip]
pub const SPEEDTAB: [[u8; 40]; 20] = [
    [1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0],
    [1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0],
    [1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0],
    [1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0],
    [1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0],
    [1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0],
    [1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0],
    [1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 0],
    [0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0],
    [0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0],
    [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0],
    [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0],
    [1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0],
    [0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0],
    [0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0],
    [0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
];

// =============================================================================
// Wear Positions (from gendefs.h)
// =============================================================================

pub const WN_HEAD: usize = 0;
pub const WN_NECK: usize = 1;
pub const WN_BODY: usize = 2;
pub const WN_ARMS: usize = 3;
pub const WN_BELT: usize = 4;
pub const WN_LEGS: usize = 5;
pub const WN_FEET: usize = 6;
pub const WN_LHAND: usize = 7; // shield
pub const WN_RHAND: usize = 8; // weapon
pub const WN_CLOAK: usize = 9;
pub const WN_LRING: usize = 10;
pub const WN_RRING: usize = 11;

// =============================================================================
// Placement Bits (from gendefs.h)
// =============================================================================

pub const PL_HEAD: u16 = 1;
pub const PL_NECK: u16 = 2;
pub const PL_BODY: u16 = 4;
pub const PL_ARMS: u16 = 8;
pub const PL_BELT: u16 = 32;
pub const PL_LEGS: u16 = 64;
pub const PL_FEET: u16 = 128;
pub const PL_WEAPON: u16 = 256;
pub const PL_SHIELD: u16 = 512; // not usable with two-handed weapons
pub const PL_CLOAK: u16 = 1024;
pub const PL_TWOHAND: u16 = 2048;
pub const PL_RING: u16 = 4096;

// =============================================================================
// Inventory / Cursor Item
// =============================================================================

/// `CmdInv` sub-action (`what`) that permanently destroys the carried item.
///
/// Carried gold is never destroyed; the server ignores the request in that case.
pub const INV_DESTROY_CITEM: u32 = 9;

/// `CmdInv` sub-action (`what`) that sorts the backpack with the default
/// order (same result as `/sort` with no arguments).
pub const INV_SORT: u32 = 10;

/// `CmdInv` sub-action (`what`) that splits a stack in backpack slot `n`,
/// putting `selected_char` items (clamped to `1..count`) on the empty cursor.
pub const INV_SPLIT: u32 = 11;

/// Index in [`crate::types::Item::future3`] holding a runtime item's stack
/// size (`0` and `1` both mean a single item).
pub const ITEM_STACK_COUNT_IDX: usize = 0;

/// Index in [`crate::types::Item::future3`] holding an item template's maximum
/// stack size (`0`/`1` = not stackable).
pub const ITEM_STACK_MAX_IDX: usize = 1;

/// Upper bound on any template's stack size (keeps counts inside the
/// `u16` wire field and readable in a 35px inventory cell).
pub const MAX_ITEM_STACK: u32 = 100;

/// Sprite IDs the server sends for carried gold (`citem` with the
/// `0x80000000` bit set), ordered from smallest to largest amount.
pub const MONEY_CURSOR_SPRITES: [i32; 7] = [37, 38, 39, 40, 41, 120, 121];

// =============================================================================
// Direction Constants (from gendefs.h)
// =============================================================================

pub const DX_RIGHT: u8 = 1;
pub const DX_LEFT: u8 = 2;
pub const DX_UP: u8 = 3;
pub const DX_DOWN: u8 = 4;
pub const DX_LEFTUP: u8 = 5;
pub const DX_LEFTDOWN: u8 = 6;
pub const DX_RIGHTUP: u8 = 7;
pub const DX_RIGHTDOWN: u8 = 8;

// =============================================================================
// Notification Types (from gendefs.h)
// =============================================================================

pub const NT_NONE: u8 = 0;
pub const NT_GOTHIT: u8 = 1;
pub const NT_GOTMISS: u8 = 2;
pub const NT_DIDHIT: u8 = 3;
pub const NT_DIDMISS: u8 = 4;
pub const NT_DIDKILL: u8 = 5;
pub const NT_GOTEXP: u8 = 6;
pub const NT_SEEHIT: u8 = 7;
pub const NT_SEEMISS: u8 = 8;
pub const NT_SEEKILL: u8 = 9;
pub const NT_GIVE: u8 = 11;
pub const NT_SEE: u8 = 12;
pub const NT_DIED: u8 = 13;
pub const NT_SHOUT: u8 = 14;
pub const NT_HITME: u8 = 15;
/// Internal NPC notification sent after a player manually looks at a character.
pub const NT_LOOK: u8 = 16;

// =============================================================================
// Spell Flags (from gendefs.h)
// =============================================================================

pub const SP_LIGHT: u32 = 1 << 0;
pub const SP_PROTECT: u32 = 1 << 1;
pub const SP_ENHANCE: u32 = 1 << 2;
pub const SP_BLESS: u32 = 1 << 3;
pub const SP_HEAL: u32 = 1 << 4;
pub const SP_CURSE: u32 = 1 << 5;
pub const SP_STUN: u32 = 1 << 6;
pub const SP_DISPEL: u32 = 1 << 7;

// =============================================================================
// Character Flags (from Constants.h)
// =============================================================================

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    /// Character state flags.
    ///
    /// These flags mirror the original server's `CharacterFlags` bitfield and
    /// are used to encode persistent and transient properties of a character
    /// (god status, visibility, special modes, permissions, etc.). Each
    /// constant corresponds to one bit in the `u64` flag field.
    pub struct CharacterFlags: u64 {
        /// Immortal / cannot die.
        const Immortal = 1u64 << 0;
        /// Character has god privileges.
        const God = 1u64 << 1;
        /// Creator role.
        const Creator = 1u64 << 2;
        /// Build mode active.
        const BuildMode = 1u64 << 3;
        /// Respawn-in-progress flag.
        const Respawn = 1u64 << 4;
        /// Marks a player-controlled character.
        const Player = 1u64 << 5;
        /// New user / newbie status.
        const NewUser = 1u64 << 6;
        /// Prevents receiving tells.
        const NoTell = 1u64 << 8;
        /// Prevents receiving shouts.
        const NoShout = 1u64 << 9;
        /// Merchant / shop keeper.
        const Merchant = 1u64 << 10;
        /// Staff member.
        const Staff = 1u64 << 11;
        /// Disable HP regeneration.
        const NoHpReg = 1u64 << 12;
        /// Disable Endurance regeneration.
        const NoEndReg = 1u64 << 13;
        /// Disable Mana regeneration.
        const NoManaReg = 1u64 << 14;
        /// Invisible to normal players.
        const Invisible = 1u64 << 15;
        /// Infrared vision.
        const Infrared = 1u64 << 16;
        /// Body (creature) flag.
        const Body = 1u64 << 17;
        /// Prevent sleeping.
        const NoSleep = 1u64 << 18;
        /// Undead state.
        const Undead = 1u64 << 19;
        /// No magic allowed.
        const NoMagic = 1u64 << 20;
        /// Stoned / petrified.
        const Stoned = 1u64 << 21;
        /// Being usurped.
        const Usurp = 1u64 << 22;
        /// Imp-level privilege.
        const Imp = 1u64 << 23;
        /// Muted / cannot speak.
        const ShutUp = 1u64 << 24;
        /// No description allowed.
        const NoDesc = 1u64 << 25;
        /// Profiling flag.
        const Profile = 1u64 << 26;
        /// Simple-mode player.
        const Simple = 1u64 << 27;
        /// Kicked marker.
        const Kicked = 1u64 << 28;
        /// Hidden from lists.
        const NoList = 1u64 << 29;
        /// Hidden from who/online lists.
        const NoWho = 1u64 << 30;
        /// Ignore spells from this character.
        const SpellIgnore = 1u64 << 31;
        /// Computer-controlled player (bot).
        const ComputerControlledPlayer = 1u64 << 32;
        /// Safe-mode (protected zone).
        const Safe = 1u64 << 33;
        /// Cannot be targeted by staff actions.
        const NoStaff = 1u64 << 34;
        /// Player belongs to Poh (guild/organization).
        const Poh = 1u64 << 35;
        /// Player is Poh leader.
        const PohLeader = 1u64 << 36;
        /// Thrall / servitor state.
        const Thrall = 1u64 << 37;
        /// LabKeeper role.
        const LabKeeper = 1u64 << 38;
        /// Currently looting an item.
        const IsLooting = 1u64 << 39;
        /// Golden status (special color/privilege).
        const Golden = 1u64 << 40;
        /// Black status (special color/privilege).
        const Black = 1u64 << 41;
        /// Password-related flag.
        const Passwd = 1u64 << 42;
        /// Update pending flag.
        const Update = 1u64 << 43;
        /// SaveMe requested.
        const SaveMe = 1u64 << 44;
        /// Greater god privilege.
        const GreaterGod = 1u64 << 45;
        /// Greater invisibility privilege.
        const GreaterInv = 1u64 << 46;
    }
}

/// Returns the display name of a single [`CharacterFlags`] variant.
///
/// # Arguments
///
/// * `flag` - A single flag bit to look up.
///
/// # Returns
///
/// * A static string name, or `"UnknownFlag"` for unrecognized values.
pub fn character_flags_name(flag: CharacterFlags) -> &'static str {
    match flag {
        CharacterFlags::Immortal => "Immortal",
        CharacterFlags::God => "God",
        CharacterFlags::Creator => "Creator",
        CharacterFlags::BuildMode => "BuildMode",
        CharacterFlags::Respawn => "Respawn",
        CharacterFlags::Player => "Player",
        CharacterFlags::NewUser => "NewUser",
        CharacterFlags::NoTell => "NoTell",
        CharacterFlags::NoShout => "NoShout",
        CharacterFlags::Merchant => "Merchant",
        CharacterFlags::Staff => "Staff",
        CharacterFlags::NoHpReg => "NoHpReg",
        CharacterFlags::NoEndReg => "NoEndReg",
        CharacterFlags::NoManaReg => "NoManaReg",
        CharacterFlags::Invisible => "Invisible",
        CharacterFlags::Infrared => "Infrared",
        CharacterFlags::Body => "Body",
        CharacterFlags::NoSleep => "NoSleep",
        CharacterFlags::Undead => "Undead",
        CharacterFlags::NoMagic => "NoMagic",
        CharacterFlags::Stoned => "Stoned",
        CharacterFlags::Usurp => "Usurp",
        CharacterFlags::Imp => "Imp",
        CharacterFlags::ShutUp => "ShutUp",
        CharacterFlags::NoDesc => "NoDesc",
        CharacterFlags::Profile => "Prof",
        CharacterFlags::Simple => "Simple",
        CharacterFlags::Kicked => "Kicked",
        CharacterFlags::NoList => "NoList",
        CharacterFlags::NoWho => "NoWho",
        CharacterFlags::SpellIgnore => "SpellIgnore",
        CharacterFlags::ComputerControlledPlayer => "ComputerControlledPlayer",
        CharacterFlags::Safe => "Safe",
        CharacterFlags::NoStaff => "NoStaff",
        CharacterFlags::Poh => "Poh",
        CharacterFlags::PohLeader => "PohLeader",
        CharacterFlags::Thrall => "Thrall",
        CharacterFlags::LabKeeper => "LabKeeper",
        CharacterFlags::IsLooting => "IsLooting",
        CharacterFlags::Golden => "Golden",
        CharacterFlags::Black => "Black",
        CharacterFlags::Passwd => "Passwd",
        CharacterFlags::Update => "Update",
        CharacterFlags::SaveMe => "SaveMe",
        CharacterFlags::GreaterGod => "GreaterGod",
        CharacterFlags::GreaterInv => "GreaterInv",
        _ => "UnknownFlag",
    }
}

/// Empty sprite constant
pub const SPR_EMPTY: u16 = 999;

// =============================================================================
// Map Constants (from MapConstants.h)
// =============================================================================

pub const TILEX: usize = 80;
pub const TILEY: usize = 80;
pub const MAPX: usize = TILEX;
pub const MAPY: usize = TILEY;
pub const VISI_STRIDE: usize = 80;
pub const VISI_BUFFER_LEN: usize = VISI_STRIDE * VISI_STRIDE;
pub const VISI_CENTER: i32 = (VISI_STRIDE / 2) as i32;
pub const YPOS: i32 = 440;
pub const XPOS: i32 = 0;

// Map flags for client display
pub const INJURED: u32 = 1 << 0;
pub const INJURED1: u32 = 1 << 1;
pub const INJURED2: u32 = 1 << 2;
pub const STONED: u32 = 1 << 3;
pub const INFRARED: u32 = 1 << 4;
pub const UWATER: u32 = 1 << 5;
/// Set on a client smap tile when the item on that tile is a tombstone/grave
/// (item template `IT_TOMBSTONE`). Used by the auto-loot system to identify
/// grave tiles without exposing server-side item template data in the
/// full smap bit.
pub const IS_GRAVE: u32 = 1 << 6;
pub const ISUSABLE: u32 = 1 << 7;
pub const ISITEM: u32 = 1 << 8;
pub const ISCHAR: u32 = 1 << 9;
pub const INVIS: u32 = 1 << 10;
pub const STUNNED: u32 = 1 << 11;
pub const TOMB: u32 = (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15) | (1 << 16);
pub const TOMB1: u32 = 1 << 12;
pub const DEATH: u32 = (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20) | (1 << 21);
pub const DEATH1: u32 = 1 << 17;
pub const EMAGIC: u32 = (1 << 22) | (1 << 23) | (1 << 24);
pub const EMAGIC1: u32 = 1 << 22;
pub const GMAGIC: u32 = (1 << 25) | (1 << 26) | (1 << 27);
pub const GMAGIC1: u32 = 1 << 25;
pub const CMAGIC: u32 = (1 << 28) | (1 << 29) | (1 << 30);
pub const CMAGIC1: u32 = 1 << 28;

// Map tile flags
pub const MF_MOVEBLOCK: u32 = 1 << 0;
pub const MF_SIGHTBLOCK: u32 = 1 << 1;
pub const MF_INDOORS: u32 = 1 << 2;
pub const MF_UWATER: u32 = 1 << 3;
pub const MF_NOLAG: u32 = 1 << 4;
pub const MF_NOMONST: u32 = 1 << 5;
pub const MF_BANK: u32 = 1 << 6;
pub const MF_TAVERN: u32 = 1 << 7;
pub const MF_NOMAGIC: u32 = 1 << 8;
pub const MF_DEATHTRAP: u32 = 1 << 9;
pub const MF_ARENA: u32 = 1 << 11;
pub const MF_NOEXPIRE: u32 = 1 << 13;
pub const MF_NOFIGHT: u64 = 1 << 14;

/// Starting bit for the danger-glyph value carried in a tile's `flags2`.
pub const DANGER_GLYPH_SHIFT: u32 = 16;
/// Mask covering the danger-glyph value carried in a tile's `flags2`.
pub const DANGER_GLYPH_MASK: u32 = 0b111 << DANGER_GLYPH_SHIFT;

/// Danger glyph classification for a visible NPC nameplate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum DangerGlyph {
    /// No glyph should be shown.
    #[default]
    None = 0,
    /// The target is moderately above the viewer's rank.
    Skull = 1,
    /// The target is substantially above the viewer's rank.
    FlamingSkull = 2,
}

impl DangerGlyph {
    /// Returns the encoded value for the `flags2` danger-glyph field.
    pub const fn bits(self) -> u32 {
        (self as u32) << DANGER_GLYPH_SHIFT
    }

    /// Decodes a `flags2` danger-glyph field, treating unknown values as none.
    ///
    /// # Arguments
    ///
    /// * `flags2` - Raw tile flags containing the encoded danger value.
    pub const fn from_flags2(flags2: u32) -> Self {
        match (flags2 & DANGER_GLYPH_MASK) >> DANGER_GLYPH_SHIFT {
            1 => Self::Skull,
            2 => Self::FlamingSkull,
            _ => Self::None,
        }
    }

    /// Classifies a target by its signed rank difference from the viewer.
    ///
    /// # Arguments
    ///
    /// * `rank_delta` - Target rank minus viewer rank.
    pub const fn from_rank_delta(rank_delta: i32) -> Self {
        match rank_delta {
            i32::MIN..=2 => Self::None,
            3..=4 => Self::Skull,
            _ => Self::FlamingSkull,
        }
    }
}

// Dynamic map flags (32 bits offset)
pub const MF_GFX_INJURED: u64 = 1 << 32;
pub const MF_GFX_INJURED1: u64 = 1 << 33;
pub const MF_GFX_INJURED2: u64 = 1 << 34;
pub const MF_GFX_TOMB: u64 = (1 << 35) | (1 << 36) | (1 << 37) | (1 << 38) | (1 << 39);
pub const MF_GFX_TOMB1: u64 = 1 << 35;
pub const MF_GFX_DEATH: u64 = (1 << 40) | (1 << 41) | (1 << 42) | (1 << 43) | (1 << 44);
pub const MF_GFX_DEATH1: u64 = 1 << 40;
pub const MF_GFX_EMAGIC: u64 = (1 << 45) | (1 << 46) | (1 << 47);
pub const MF_GFX_EMAGIC1: u64 = 1 << 45;
pub const MF_GFX_GMAGIC: u64 = (1 << 48) | (1 << 49) | (1 << 50);
pub const MF_GFX_GMAGIC1: u64 = 1 << 48;
pub const MF_GFX_CMAGIC: u64 = (1 << 51) | (1 << 52) | (1 << 53);
pub const MF_GFX_CMAGIC1: u64 = 1 << 51;

// =============================================================================
// Use States (from data.h)
// =============================================================================

pub const USE_EMPTY: u8 = 0;
pub const USE_ACTIVE: u8 = 1;
pub const USE_NONACTIVE: u8 = 2;

/// Sentinel for `Item::active` / `Item::duration` meaning "permanently active"
/// (does not decay on `item_tick_expire`, legacy `(unsigned int)-1`).
pub const ITEM_ACTIVE_PERMANENT: u32 = u32::MAX;

// =============================================================================
// Global Flags (from data.h)
// =============================================================================

// Bits 0 (LOOTING), 1 (MAYHEM), 2 (CLOSEENEMY) and 4 (SPEEDY) were removed;
// values are kept stable because `flags` is persisted.
pub const GF_CAP: i32 = 1 << 3;
pub const GF_DIRTY: i32 = 1 << 5;

// =============================================================================
// Character Data Indices (from data.h)
// =============================================================================

pub const CHD_AFK: usize = 0;
pub const CHD_MINGROUP: usize = 1;
pub const CHD_MAXGROUP: usize = 9;
pub const CHD_FIGHTBACK: usize = 11;
pub const CHD_GROUP: usize = 42;
pub const CHD_MASTER: usize = 63;
pub const CHD_COMPANION: usize = 64;
/// Second ghost companion slot, granted by the Kindred Spirit passive.
///
/// Mirrors `CHD_COMPANION` but lives in a previously unused `data[]` index
/// so the legacy single-companion logic in `skill_ghost` and the npc tick
/// loop can be extended without affecting existing characters.
pub const CHD_COMPANION2: usize = 32;
pub const CHD_ALLOW: usize = 65;
pub const CHD_CORPSEOWNER: usize = 66;
pub const CHD_RIDDLER: usize = 67;
pub const CHD_ATTACKTIME: usize = 68;
pub const CHD_ATTACKVICT: usize = 69;
pub const CHD_TALKATIVE: usize = 71;
pub const CHD_ENEMY1ST: usize = 80;
pub const CHD_ENEMYZZZ: usize = 91;

/// level differences permitted for attack / group
pub const ATTACK_RANGE: i32 = 3;
pub const GROUP_RANGE: i32 = 3;

// =============================================================================
// Item Flags (from data.h)
// =============================================================================

bitflags! {
    /// Item flags - 64-bit flags for item properties
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ItemFlags: u64 {
        const IF_MOVEBLOCK = 1 << 0;
        const IF_SIGHTBLOCK = 1 << 1;
        const IF_TAKE = 1 << 2;
        const IF_MONEY = 1 << 3;
        const IF_LOOK = 1 << 4;
        const IF_LOOKSPECIAL = 1 << 5;
        const IF_SPELL = 1 << 6;
        const IF_NOREPAIR = 1 << 7;
        /// is a piece of armor
        const IF_ARMOR = 1 << 8;
        const IF_USE = 1 << 9;
        const IF_USESPECIAL = 1 << 10;
        /// don't use age[1] even if it is active
        const IF_SINGLEAGE = 1 << 11;
        const IF_SHOPDESTROY = 1 << 12;
        const IF_UPDATE = 1 << 13;
        /// expire even if not laying in the open and when non-active
        const IF_ALWAYSEXP1 = 1 << 14;
        /// expire ... when active
        const IF_ALWAYSEXP2 = 1 << 15;
        /// is a weapon - sword
        const IF_WP_SWORD = 1 << 16;
        /// is a weapon - dagger
        const IF_WP_DAGGER = 1 << 17;
        /// is a weapon - axe
        const IF_WP_AXE = 1 << 18;
        /// is a weapon - staff
        const IF_WP_STAFF = 1 << 19;
        /// is a weapon - two-handed sword
        const IF_WP_TWOHAND = 1 << 20;
        /// using it destroys the object
        const IF_USEDESTROY = 1 << 21;
        /// may be turned on (activated)
        const IF_USEACTIVATE = 1 << 22;
        /// may be turned off (deactivated)
        const IF_USEDEACTIVATE = 1 << 23;
        /// is magical
        const IF_MAGIC = 1 << 24;
        /// is neither weapon nor armor nor magical
        const IF_MISC = 1 << 25;
        /// reactive item whenever it expires
        const IF_REACTIVATE = 1 << 26;
        /// permanent spell (may take mana to keep up)
        const IF_PERMSPELL = 1 << 27;
        /// unique item
        const IF_UNIQUE = 1 << 28;
        /// auto-donate this item
        const IF_DONATE = 1 << 29;
        /// destroy when leaving labyrinth
        const IF_LABYDESTROY = 1 << 30;
        /// dont change the price for this item
        const IF_NOMARKET = 1 << 31;
        /// hard to see, uses data[9] for difficulty
        const IF_HIDDEN = 1 << 32;
        /// special routine to call when stepped on
        const IF_STEPACTION = 1 << 33;
        /// not storable in depot
        const IF_NODEPOT = 1 << 34;
        /// ages faster when exposed to light
        const IF_LIGHTAGE = 1 << 35;
        /// special procedure for expire
        const IF_EXPIREPROC = 1 << 36;
        /// item has been identified
        const IF_IDENTIFIED = 1 << 37;
        /// dont expire item
        const IF_NOEXPIRE = 1 << 38;
        /// item was enhanced by a soulstone
        const IF_SOULSTONE = 1 << 39;

        /// Composite: all weapon types
        const IF_WEAPON = Self::IF_WP_SWORD.bits() | Self::IF_WP_DAGGER.bits()
                        | Self::IF_WP_AXE.bits() | Self::IF_WP_STAFF.bits()
                        | Self::IF_WP_TWOHAND.bits();
        /// Composite: sellable items
        const IF_SELLABLE = Self::IF_WEAPON.bits() | Self::IF_MISC.bits()
                          | Self::IF_MAGIC.bits() | Self::IF_ARMOR.bits();
    }
}

// =============================================================================
// Effect Flags (from data.h)
// =============================================================================

pub const EF_MOVEBLOCK: u8 = 1;
pub const EF_SIGHTBLOCK: u8 = 2;

pub const FX_INJURED: u8 = 1;

// =============================================================================
// Numbers (from numbers.h)
// =============================================================================

pub const CT_LGUARD: i32 = 15;
pub const CT_COMPANION: i32 = 158;
pub const CT_PRIEST: i32 = 180;

pub const COMPANION_TIMEOUT: i32 = 5 * 60 * TICKS;

// =============================================================================
// Item template IDs (from numbers.h)
// =============================================================================
pub const IT_TOMBSTONE: usize = 170;
pub const IT_LAGSCROLL: usize = 500;
pub const IT_FLASK: usize = 100;
pub const IT_BRONZE_DAGGER: usize = 27;
pub const IT_CLOTH_SLEEVES: usize = 44;
pub const IT_LEATHER_HELMET: usize = 51;

pub const IT_BRONZE_HELMET: usize = 57;
pub const IT_BRONZE_ARMOR: usize = 59;
pub const IT_STEEL_HELMET: usize = 63;
pub const IT_STEEL_ARMOR: usize = 65;
pub const IT_GOLD_HELMET: usize = 69;
pub const IT_GOLD_ARMOR: usize = 71;
pub const IT_CRYSTAL_HELMET: usize = 75;
pub const IT_CRYSTAL_ARMOR: usize = 76;
pub const IT_CRYSTAL_BOOTS: usize = 80;
pub const IT_TORCH: usize = 91;
pub const IT_TITANIUM_HELMET: usize = 94;
pub const IT_TITANIUM_ARMOR: usize = 95;
pub const IT_TITANIUM_BOOTS: usize = 99;
pub const IT_EMERALD_HELMET: usize = 981;
pub const IT_EMERALD_ARMOR: usize = 982;
pub const IT_RED_FLOWER: usize = 18;
pub const IT_PURPLE_FLOWER: usize = 46;
pub const IT_HEALING_POTION: usize = 101;
pub const IT_MANA_POTION: usize = 102;
pub const IT_TITANIUM_TWO_HANDED: usize = 125;
pub const IT_GREATER_HEALING_POTION: usize = 127;
pub const IT_GREATER_MANA_POTION: usize = 131;
pub const IT_STRENGTH_POTION: usize = 135;
pub const IT_YELLOW_FLOWER: usize = 140;
pub const IT_BLUE_FLOWER: usize = 141;
pub const IT_GREEN_FLOWER: usize = 142;
pub const IT_GREEN_POTION: usize = 143;
pub const IT_YELLOW_POTION: usize = 144;
pub const IT_BLUE_POTION: usize = 145;
pub const IT_BLACK_POTION: usize = 146;
pub const IT_ORANGE_POTION: usize = 147;
pub const IT_POTION_OF_LIFE: usize = 148;
pub const IT_STEEL_AXE: usize = 158;
pub const IT_JUNGLE_FLOWER_PINK: usize = 197;
pub const IT_JUNGLE_FLOWER_BLUE: usize = 198;
pub const IT_JUNGLE_FLOWER_YELLOW: usize = 199;

pub const IT_LIZARDS_TOOTH_LAB2: usize = 206;
pub const IT_YELLOW_AND_GREEN_POTION: usize = 218;
pub const IT_RED_AND_GREEN_POTION: usize = 219;
pub const IT_BLUE_AND_GREEN_POTION: usize = 220;
pub const IT_BLUE_YELLOW_AND_GREEN_POTION: usize = 221;
pub const IT_BLUE_RED_AND_GREEN_POTION: usize = 222;
pub const IT_RED_YELLOW_AND_GREEN_POTION: usize = 223;
pub const IT_AGILITY_POTION: usize = 224;

pub const IT_GREATER_MANA_POTION_2: usize = 273;
pub const IT_GREATER_HEALING_POTION_2: usize = 274;

/// Godly Weapons
pub const IT_SKUA_BRONZE_DAGGER: usize = 280;
pub const IT_SKUA_STEEL_DAGGER: usize = 281;
pub const IT_SKUA_GOLD_DAGGER: usize = 282;
pub const IT_SKUA_CRYSTAL_DAGGER: usize = 283;
pub const IT_SKUA_BRONZE_SWORD: usize = 284;
pub const IT_SKUA_STEEL_SWORD: usize = 285;
pub const IT_SKUA_GOLD_SWORD: usize = 286;
pub const IT_SKUA_CRYSTAL_SWORD: usize = 287;
pub const IT_SKUA_BRONZE_TWO_HANDED: usize = 288;
pub const IT_SKUA_STEEL_TWO_HANDED: usize = 289;
pub const IT_SKUA_GOLD_TWO_HANDED: usize = 290;
pub const IT_SKUA_CRYSTAL_TWO_HANDED: usize = 291;
pub const IT_SKUA_TITANIUM_TWO_HANDED: usize = 292;
pub const IT_SKUA_TITANIUM_DAGGER: usize = 525;
pub const IT_SKUA_TITANIUM_SWORD: usize = 526;
pub const IT_KWAI_BRONZE_DAGGER: usize = 527;
pub const IT_KWAI_STEEL_DAGGER: usize = 528;
pub const IT_KWAI_GOLD_DAGGER: usize = 529;
pub const IT_KWAI_CRYSTAL_DAGGER: usize = 530;
pub const IT_KWAI_TITANIUM_DAGGER: usize = 531;
pub const IT_KWAI_BRONZE_SWORD: usize = 532;
pub const IT_KWAI_STEEL_SWORD: usize = 533;
pub const IT_KWAI_GOLD_SWORD: usize = 534;
pub const IT_KWAI_CRYSTAL_SWORD: usize = 535;
pub const IT_KWAI_TITANIUM_SWORD: usize = 536;
pub const IT_KWAI_BRONZE_TWO_HANDED: usize = 537;
pub const IT_KWAI_STEEL_TWO_HANDED: usize = 538;
pub const IT_KWAI_GOLD_TWO_HANDED: usize = 539;
pub const IT_KWAI_CRYSTAL_TWO_HANDED: usize = 540;
pub const IT_KWAI_TITANIUM_TWO_HANDED: usize = 541;
pub const IT_GORN_BRONZE_DAGGER: usize = 542;
pub const IT_GORN_STEEL_DAGGER: usize = 543;
pub const IT_GORN_GOLD_DAGGER: usize = 544;
pub const IT_GORN_CRYSTAL_DAGGER: usize = 545;
pub const IT_GORN_TITANIUM_DAGGER: usize = 546;
pub const IT_GORN_BRONZE_SWORD: usize = 547;
pub const IT_GORN_STEEL_SWORD: usize = 548;
pub const IT_GORN_GOLD_SWORD: usize = 549;
pub const IT_GORN_CRYSTAL_SWORD: usize = 550;
pub const IT_GORN_TITANIUM_SWORD: usize = 551;
pub const IT_GORN_BRONZE_TWO_HANDED: usize = 552;
pub const IT_GORN_STEEL_TWO_HANDED: usize = 553;
pub const IT_GORN_GOLD_TWO_HANDED: usize = 554;
pub const IT_GORN_CRYSTAL_TWO_HANDED: usize = 555;
pub const IT_GORN_TITANIUM_TWO_HANDED: usize = 556;
pub const IT_PURPLE_ONE_BRONZE_DAGGER: usize = 572;
pub const IT_PURPLE_ONE_STEEL_DAGGER: usize = 573;
pub const IT_PURPLE_ONE_GOLD_DAGGER: usize = 574;
pub const IT_PURPLE_ONE_CRYSTAL_DAGGER: usize = 575;
pub const IT_PURPLE_ONE_TITANIUM_DAGGER: usize = 576;
pub const IT_PURPLE_ONE_BRONZE_SWORD: usize = 577;
pub const IT_PURPLE_ONE_STEEL_SWORD: usize = 578;
pub const IT_PURPLE_ONE_GOLD_SWORD: usize = 579;
pub const IT_PURPLE_ONE_CRYSTAL_SWORD: usize = 580;
pub const IT_PURPLE_ONE_TITANIUM_SWORD: usize = 581;
pub const IT_PURPLE_ONE_BRONZE_TWO_HANDED: usize = 582;
pub const IT_PURPLE_ONE_STEEL_TWO_HANDED: usize = 583;
pub const IT_PURPLE_ONE_GOLD_TWO_HANDED: usize = 584;
pub const IT_PURPLE_ONE_CRYSTAL_TWO_HANDED: usize = 585;
pub const IT_PURPLE_ONE_TITANIUM_TWO_HANDED: usize = 586;

pub const IT_YELLOW_TULIP: usize = 294;
pub const IT_YELLOW_TULIP_POTION: usize = 295;
pub const IT_PLAIN_GOLDEN_RING: usize = 337;
pub const IT_PLAIN_SILVER_RING: usize = 338;
pub const IT_SMALL_RUBY: usize = 339;
pub const IT_MEDIUM_RUBY: usize = 340;
pub const IT_BIG_RUBY: usize = 341;
pub const IT_SMALL_EMERALD: usize = 342;
pub const IT_MEDIUM_EMERALD: usize = 343;
pub const IT_BIG_EMERALD: usize = 344;
pub const IT_SMALL_SAPPHIRE: usize = 345;
pub const IT_MEDIUM_SAPPHIRE: usize = 346;
pub const IT_BIG_SAPPHIRE: usize = 347;
pub const IT_SILVER_SMALL_RUBY_RING: usize = 348;
pub const IT_SILVER_MEDIUM_RUBY_RING: usize = 349;
pub const IT_SILVER_BIG_RUBY_RING: usize = 350;
pub const IT_SILVER_SMALL_EMERALD_RING: usize = 351;
pub const IT_SILVER_MEDIUM_EMERALD_RING: usize = 352;
pub const IT_SILVER_BIG_EMERALD_RING: usize = 353;
pub const IT_SILVER_SMALL_SAPPHIRE_RING: usize = 354;
pub const IT_SILVER_MEDIUM_SAPPHIRE_RING: usize = 355;
pub const IT_SILVER_BIG_SAPPHIRE_RING: usize = 356;
pub const IT_RISING_SKELETON: usize = 359;
pub const IT_PIECE_OF_GOLD: usize = 360;
pub const IT_PIECE_OF_SILVER: usize = 361;
pub const IT_GOLDEN_SMALL_RUBY_RING: usize = 362;
pub const IT_GOLDEN_MEDIUM_RUBY_RING: usize = 363;
pub const IT_GOLDEN_BIG_RUBY_RING: usize = 364;
pub const IT_GOLDEN_SMALL_EMERALD_RING: usize = 365;
pub const IT_GOLDEN_MEDIUM_EMERALD_RING: usize = 366;
pub const IT_GOLDEN_BIG_EMERALD_RING: usize = 367;
pub const IT_GOLDEN_SMALL_SAPPHIRE_RING: usize = 368;
pub const IT_GOLDEN_MEDIUM_SAPPHIRE_RING: usize = 369;
pub const IT_GOLDEN_BIG_SAPPHIRE_RING: usize = 370;
pub const IT_RISING_GOLEM: usize = 371;
pub const IT_RISING_GARGOYLE: usize = 372;
pub const IT_GOLEM_POTION: usize = 449;
pub const IT_MINE_PICKAXE: usize = 458;

/// Lab 5 Amulet Pieces
pub const IT_LAB5_AMULET_COMPLETED: usize = 466;
pub const IT_LAB5_AMULET_PIECE_1: usize = 471;
pub const IT_LAB5_AMULET_PIECE_2: usize = 472;
pub const IT_LAB5_AMULET_PIECE_3: usize = 473;
pub const IT_LAB5_AMULET_PIECE_4: usize = 474;
pub const IT_LAB5_AMULET_PIECE_5: usize = 475;
pub const IT_LAB5_AMULET_PIECE_6: usize = 476;

pub const IT_HUGE_RUBY: usize = 487;
pub const IT_HUGE_EMERALD: usize = 488;
pub const IT_HUGE_SAPPHIRE: usize = 489;
pub const IT_GOLDEN_HUGE_RUBY_RING: usize = 490;
pub const IT_GOLDEN_HUGE_EMERALD_RING: usize = 491;
pub const IT_GOLDEN_HUGE_SAPPHIRE_RING: usize = 492;

pub const IT_BRONZE_AXE: usize = 501;
pub const IT_BURNING_TWO_HANDED: usize = 503;
pub const IT_TITANIUM_DAGGER: usize = 523;
pub const IT_TITANIUM_SWORD: usize = 524;
pub const IT_ICE_TWO_HANDED: usize = 813;
pub const IT_EMERALD_BOOTS: usize = 986;

/// Item template IDs whose contents are stored in a reusable flask.
///
/// This list is explicit because flask contents are defined by the binary
/// item-template data rather than by a reliable runtime flag.
pub const POTION_TEMPLATE_IDS: &[usize] = &[
    IT_HEALING_POTION,
    IT_MANA_POTION,
    IT_GREATER_HEALING_POTION,
    IT_GREATER_MANA_POTION,
    IT_STRENGTH_POTION,
    IT_GREEN_POTION,
    IT_YELLOW_POTION,
    IT_BLUE_POTION,
    IT_BLACK_POTION,
    IT_ORANGE_POTION,
    IT_POTION_OF_LIFE,
    IT_YELLOW_AND_GREEN_POTION,
    IT_RED_AND_GREEN_POTION,
    IT_BLUE_AND_GREEN_POTION,
    IT_BLUE_YELLOW_AND_GREEN_POTION,
    IT_BLUE_RED_AND_GREEN_POTION,
    IT_RED_YELLOW_AND_GREEN_POTION,
    IT_AGILITY_POTION,
    IT_GREATER_MANA_POTION_2,
    IT_GREATER_HEALING_POTION_2,
    IT_YELLOW_TULIP_POTION,
    IT_GOLEM_POTION,
];

/// `Item::future3` slot counting how many potions have been drunk from a flask.
///
/// The count travels with the container through brewing (flask → potion →
/// mixed potion) and back to the empty flask left behind after drinking.
/// Slots `0` and `1` are reserved for item stacking (count / max stack).
pub const ITEM_FLASK_USES_IDX: usize = 2;

/// Number of potions that can be drunk from one flask before it breaks.
pub const FLASK_MAX_USES: i32 = 3;

/// Lab 6 potion variants (green/red/blue/brown) carried out of the labyrinth.
pub const IT_LAB6_GREEN_POTION: usize = 635;
pub const IT_LAB6_RED_POTION: usize = 637;
pub const IT_LAB6_BLUE_POTION: usize = 639;
pub const IT_LAB6_BROWN_POTION: usize = 641;
/// High-value greater potion variants dropped by end-game content.
pub const IT_GREATER_HEALING_POTION_3: usize = 1116;
pub const IT_GREATER_MANA_POTION_3: usize = 1117;

/// Every potion template an auto-looter may pick up from a grave.
///
/// Superset of [`POTION_TEMPLATE_IDS`] (flask-based potions) plus the
/// labyrinth and end-game variants that do not refill a flask.
pub const AUTOLOOT_POTION_TEMPLATE_IDS: &[usize] = &[
    IT_HEALING_POTION,
    IT_MANA_POTION,
    IT_GREATER_HEALING_POTION,
    IT_GREATER_MANA_POTION,
    IT_STRENGTH_POTION,
    IT_GREEN_POTION,
    IT_YELLOW_POTION,
    IT_BLUE_POTION,
    IT_BLACK_POTION,
    IT_ORANGE_POTION,
    IT_POTION_OF_LIFE,
    IT_YELLOW_AND_GREEN_POTION,
    IT_RED_AND_GREEN_POTION,
    IT_BLUE_AND_GREEN_POTION,
    IT_BLUE_YELLOW_AND_GREEN_POTION,
    IT_BLUE_RED_AND_GREEN_POTION,
    IT_RED_YELLOW_AND_GREEN_POTION,
    IT_AGILITY_POTION,
    IT_GREATER_MANA_POTION_2,
    IT_GREATER_HEALING_POTION_2,
    IT_YELLOW_TULIP_POTION,
    IT_GOLEM_POTION,
    IT_LAB6_GREEN_POTION,
    IT_LAB6_RED_POTION,
    IT_LAB6_BLUE_POTION,
    IT_LAB6_BROWN_POTION,
    IT_GREATER_HEALING_POTION_3,
    IT_GREATER_MANA_POTION_3,
];

// Skill scrolls (item drivers 8, 10, 11, 12, 13).
pub const IT_SCROLL_OF_HEAL: usize = 175;
pub const IT_SCROLL_OF_REST: usize = 176;
pub const IT_SCROLL_OF_REGENERATION: usize = 177;
pub const IT_SCROLL_OF_MEDITATION: usize = 178;
pub const IT_SCROLL_OF_GUARDIAN_ANGEL: usize = 181;
pub const IT_SCROLL_OF_BRAVENESS: usize = 182;
pub const IT_SCROLL_OF_WILLPOWER: usize = 183;
pub const IT_SCROLL_OF_INTUITION: usize = 184;
pub const IT_SCROLL_OF_AGILITY: usize = 185;
pub const IT_SCROLL_OF_STRENGTH: usize = 186;
pub const IT_SCROLL_OF_HITPOINTS: usize = 187;
pub const IT_SCROLL_OF_ENDURANCE: usize = 188;
pub const IT_SCROLL_OF_MANA: usize = 189;
// Teleport scrolls (item driver 23).
pub const IT_TAVERN_SCROLL: usize = 331;
pub const IT_GORN_SCROLL: usize = 592;
pub const IT_FOREST_SCROLL: usize = 903;
pub const IT_STAFFERS_CORNER_SCROLL: usize = 1114;
pub const IT_ASTONIAN_INN_SCROLL: usize = 1118;
pub const IT_ARENA_SCROLL: usize = 1144;
// Spell parchments (item driver 48): "<Spell> of Skua/Ishtar/Ankh", "Spell of <Spell>".
pub const IT_BLESS_OF_SKUA: usize = 693;
pub const IT_ENHANCE_OF_SKUA: usize = 694;
pub const IT_PROTECT_OF_SKUA: usize = 695;
pub const IT_MAGIC_SHIELD_OF_SKUA: usize = 696;
pub const IT_CURSE_OF_SKUA: usize = 697;
pub const IT_STUN_OF_SKUA: usize = 698;
pub const IT_BLESS_OF_ISHTAR: usize = 699;
pub const IT_ENHANCE_OF_ISHTAR: usize = 700;
pub const IT_PROTECT_OF_ISHTAR: usize = 701;
pub const IT_MAGIC_SHIELD_OF_ISHTAR: usize = 702;
pub const IT_CURSE_OF_ISHTAR: usize = 703;
pub const IT_STUN_OF_ISHTAR: usize = 704;
pub const IT_BLESS_OF_ANKH: usize = 705;
pub const IT_ENHANCE_OF_ANKH: usize = 706;
pub const IT_PROTECT_OF_ANKH: usize = 707;
pub const IT_MAGIC_SHIELD_OF_ANKH: usize = 708;
pub const IT_CURSE_OF_ANKH: usize = 709;
pub const IT_STUN_OF_ANKH: usize = 710;
pub const IT_SPELL_OF_BLESS: usize = 711;
pub const IT_SPELL_OF_ENHANCE: usize = 712;
pub const IT_SPELL_OF_PROTECT: usize = 713;
pub const IT_SPELL_OF_MAGIC_SHIELD: usize = 714;
pub const IT_SPELL_OF_CURSE: usize = 715;
pub const IT_SPELL_OF_STUN: usize = 716;

/// Every scroll / parchment template an auto-looter may pick up.
pub const AUTOLOOT_SCROLL_TEMPLATE_IDS: &[usize] = &[
    IT_SCROLL_OF_HEAL,
    IT_SCROLL_OF_REST,
    IT_SCROLL_OF_REGENERATION,
    IT_SCROLL_OF_MEDITATION,
    IT_SCROLL_OF_GUARDIAN_ANGEL,
    IT_SCROLL_OF_BRAVENESS,
    IT_SCROLL_OF_WILLPOWER,
    IT_SCROLL_OF_INTUITION,
    IT_SCROLL_OF_AGILITY,
    IT_SCROLL_OF_STRENGTH,
    IT_SCROLL_OF_HITPOINTS,
    IT_SCROLL_OF_ENDURANCE,
    IT_SCROLL_OF_MANA,
    IT_TAVERN_SCROLL,
    IT_LAGSCROLL,
    IT_GORN_SCROLL,
    IT_FOREST_SCROLL,
    IT_STAFFERS_CORNER_SCROLL,
    IT_ASTONIAN_INN_SCROLL,
    IT_ARENA_SCROLL,
    IT_BLESS_OF_SKUA,
    IT_ENHANCE_OF_SKUA,
    IT_PROTECT_OF_SKUA,
    IT_MAGIC_SHIELD_OF_SKUA,
    IT_CURSE_OF_SKUA,
    IT_STUN_OF_SKUA,
    IT_BLESS_OF_ISHTAR,
    IT_ENHANCE_OF_ISHTAR,
    IT_PROTECT_OF_ISHTAR,
    IT_MAGIC_SHIELD_OF_ISHTAR,
    IT_CURSE_OF_ISHTAR,
    IT_STUN_OF_ISHTAR,
    IT_BLESS_OF_ANKH,
    IT_ENHANCE_OF_ANKH,
    IT_PROTECT_OF_ANKH,
    IT_MAGIC_SHIELD_OF_ANKH,
    IT_CURSE_OF_ANKH,
    IT_STUN_OF_ANKH,
    IT_SPELL_OF_BLESS,
    IT_SPELL_OF_ENHANCE,
    IT_SPELL_OF_PROTECT,
    IT_SPELL_OF_MAGIC_SHIELD,
    IT_SPELL_OF_CURSE,
    IT_SPELL_OF_STUN,
];

/// Template every soulstone is created from (`do_make_soulstone`), whatever
/// its rank; the rank lives in `data[0]`.  Note the creators reset the
/// instance's `temp` to 0, so identify live soulstones by
/// [`IT_DRIVER_SOULSTONE`] instead.
pub const IT_GENERIC_SOULSTONE: usize = 1146;

/// Item driver shared by every soulstone instance (`use_soulstone`).
pub const IT_DRIVER_SOULSTONE: u8 = 68;

/// Item driver for pentagram quest items (`use_pentagram` / `pentagram`).
pub const IT_DRIVER_PENTAGRAM: u8 = 33;

// Ratling eyes, one template per social rank (lowest to highest).
pub const IT_RATLING_EYE: usize = 254;
pub const IT_RATLING_FIGHTER_EYE: usize = 255;
pub const IT_RATLING_WARRIOR_EYE: usize = 256;
pub const IT_RATLING_KNIGHT_EYE: usize = 257;
pub const IT_RATLING_BARON_EYE: usize = 258;
pub const IT_RATLING_COUNT_EYE: usize = 259;
pub const IT_RATLING_DUKE_EYE: usize = 260;
pub const IT_RATLING_PRINCE_EYE: usize = 261;
pub const IT_RATLING_KING_EYE: usize = 262;

/// Ratling eye templates indexed by [`crate::autoloot::EyeRank`].
pub const RATLING_EYE_TEMPLATE_IDS: [usize; 9] = [
    IT_RATLING_EYE,
    IT_RATLING_FIGHTER_EYE,
    IT_RATLING_WARRIOR_EYE,
    IT_RATLING_KNIGHT_EYE,
    IT_RATLING_BARON_EYE,
    IT_RATLING_COUNT_EYE,
    IT_RATLING_DUKE_EYE,
    IT_RATLING_PRINCE_EYE,
    IT_RATLING_KING_EYE,
];

// Greenling eyes, one template per social rank (lowest to highest).
pub const IT_GREENLING_EYE: usize = 824;
pub const IT_GREENLING_FIGHTER_EYE: usize = 825;
pub const IT_GREENLING_WARRIOR_EYE: usize = 826;
pub const IT_GREENLING_KNIGHT_EYE: usize = 827;
pub const IT_GREENLING_BARON_EYE: usize = 828;
pub const IT_GREENLING_COUNT_EYE: usize = 829;
pub const IT_GREENLING_DUKE_EYE: usize = 830;
pub const IT_GREENLING_PRINCE_EYE: usize = 831;
pub const IT_GREENLING_KING_EYE: usize = 832;

/// Greenling eye templates indexed by [`crate::autoloot::EyeRank`].
pub const GREENLING_EYE_TEMPLATE_IDS: [usize; 9] = [
    IT_GREENLING_EYE,
    IT_GREENLING_FIGHTER_EYE,
    IT_GREENLING_WARRIOR_EYE,
    IT_GREENLING_KNIGHT_EYE,
    IT_GREENLING_BARON_EYE,
    IT_GREENLING_COUNT_EYE,
    IT_GREENLING_DUKE_EYE,
    IT_GREENLING_PRINCE_EYE,
    IT_GREENLING_KING_EYE,
];

// Named weapons that are special but carry neither `IF_MAGIC` nor `IF_UNIQUE`.
pub const IT_BARBARIAN_SWORD: usize = 129;
pub const IT_LAVA_TWO_HANDED_SWORD: usize = 442;
pub const IT_BURNING_TWO_HANDED_SWORD: usize = 503;

/// Weapon templates treated as magical by the auto-looter in addition to
/// anything flagged `IF_MAGIC`/`IF_UNIQUE`/`IF_SOULSTONE` or carrying a
/// stat bonus (see [`crate::autoloot`]).
pub const AUTOLOOT_MAGICAL_WEAPON_TEMPLATE_IDS: &[usize] = &[
    IT_BARBARIAN_SWORD,
    IT_LAVA_TWO_HANDED_SWORD,
    IT_BURNING_TWO_HANDED_SWORD,
];

// Quest hand-in items: every template some NPC asks for via `data[49]`.
pub const IT_AMULET: usize = 105;
pub const IT_RUBY_AMULET: usize = 107;
pub const IT_BELT: usize = 113;
pub const IT_RUBY: usize = 115;
pub const IT_BONE_SWORD: usize = 116;
pub const IT_BRONZE_ARMOR_MAGIC: usize = 118;
pub const IT_SWORD_OF_STEALTH: usize = 136;
pub const IT_AMULET_OF_RESISTANCE: usize = 191;
pub const IT_COCONUT: usize = 205;
pub const IT_LIZARD_TEETH_NECKLACE: usize = 216;
pub const IT_RATLING_EYE_COLLECTION: usize = 266;
pub const IT_BLACK_CANDLE: usize = 740;
pub const IT_ICE_EGG: usize = 908;
pub const IT_BOOK_OF_WISDOM_1: usize = 1061;
pub const IT_BOOK_OF_WISDOM_2: usize = 1067;
pub const IT_BOOK_OF_WISDOM_3: usize = 1073;
pub const IT_BOOK_OF_WISDOM_4: usize = 1078;
pub const IT_BOOK_OF_WISDOM_5: usize = 1086;
pub const IT_TOWER_RATLING_EYE: usize = 1205;
pub const IT_TOWER_GREENLING_EYE: usize = 1206;
pub const IT_TOWER_GOLDEN_AXE: usize = 1207;
pub const IT_TOWER_BONE_SWORD: usize = 1208;
pub const IT_TOWER_POTION: usize = 1209;
pub const IT_SPIDER_QUEEN_HEAD: usize = 1270;
pub const IT_GHOST_KING_SOUL: usize = 1295;

/// Item templates requested by quest NPCs (`Character::data[49]`), derived
/// from the world seed with `template-search --quest-items`.
pub const AUTOLOOT_QUEST_ITEM_TEMPLATE_IDS: &[usize] = &[
    IT_RED_FLOWER,
    IT_AMULET,
    IT_RUBY_AMULET,
    IT_BELT,
    IT_RUBY,
    IT_BONE_SWORD,
    IT_BRONZE_ARMOR_MAGIC,
    IT_GREATER_HEALING_POTION,
    IT_BARBARIAN_SWORD,
    IT_GREATER_MANA_POTION,
    IT_SWORD_OF_STEALTH,
    IT_POTION_OF_LIFE,
    IT_AMULET_OF_RESISTANCE,
    IT_COCONUT,
    IT_LIZARD_TEETH_NECKLACE,
    IT_AGILITY_POTION,
    IT_RATLING_FIGHTER_EYE,
    IT_RATLING_EYE_COLLECTION,
    IT_SILVER_SMALL_RUBY_RING,
    IT_BLACK_CANDLE,
    IT_ICE_EGG,
    IT_BOOK_OF_WISDOM_1,
    IT_BOOK_OF_WISDOM_2,
    IT_BOOK_OF_WISDOM_3,
    IT_BOOK_OF_WISDOM_4,
    IT_BOOK_OF_WISDOM_5,
    IT_TOWER_RATLING_EYE,
    IT_TOWER_GREENLING_EYE,
    IT_TOWER_GOLDEN_AXE,
    IT_TOWER_BONE_SWORD,
    IT_TOWER_POTION,
    IT_SPIDER_QUEEN_HEAD,
    IT_GHOST_KING_SOUL,
];

// =============================================================================
// Player States (from client.h)
// =============================================================================

pub const ST_CONNECT: u32 = 0;
pub const ST_NEWLOGIN: u32 = 3;
pub const ST_LOGIN: u32 = 4;
pub const ST_NEWCAP: u32 = 5;
pub const ST_CAP: u32 = 6;
pub const ST_NORMAL: u32 = 10;
pub const ST_EXIT: u32 = 12;

// =============================================================================
// Sprite Constants (from client.h)
// =============================================================================

pub const SPR_TUNDRA_GROUND: u16 = 1001;
pub const SPR_DESERT_GROUND: u16 = 1002;
pub const SPR_HELMET: u16 = 1003;
pub const SPR_BODY_ARMOR: u16 = 1004;
pub const SPR_LEG_ARMOR: u16 = 1005;
pub const SPR_SWORD: u16 = 1006;
pub const SPR_DAGGER: u16 = 1007;
pub const SPR_GROUND1: u16 = 1008;
pub const SPR_KEY: u16 = 1009;
pub const SPR_STONE_GROUND1: u16 = 1010;
pub const SPR_TORCH1: u16 = 1011;
pub const SPR_LIZARD_POOL: u16 = 1012;
pub const SPR_WOOD_GROUND: u16 = 1013;
pub const SPR_CLOAK: u16 = 1014;
pub const SPR_BELT: u16 = 1015;
pub const SPR_AMULET: u16 = 1016;
pub const SPR_BOOTS: u16 = 1017;
pub const SPR_ARM_ARMOR: u16 = 1018;
pub const SPR_TEMPLAR_POOL: u16 = 1019;
pub const SPR_TORCH2: u16 = 1026;
pub const SPR_TAVERN_GROUND: u16 = 1034;
pub const SPR_STONE_GROUND2: u16 = 1052;

pub const SPR_TEMPLAR: u16 = 2000;
pub const SPR_LIZARD: u16 = SPR_TEMPLAR + 1024;
pub const SPR_HARAKIM: u16 = SPR_LIZARD + 1024;
pub const SPR_MERCENARY: u16 = SPR_HARAKIM + 1024;

// =============================================================================
// Maximum Players
// =============================================================================

pub const MAXPLAYER: usize = 500;

// =============================================================================
// Buffer Sizes (from server.cpp)
// =============================================================================

pub const TBUFSIZE: usize = 4096 * 16;
pub const OBUFSIZE: usize = TBUFSIZE;

// =============================================================================
// Driver Error Codes (from driver.h)
// =============================================================================

pub const ERR_NONE: i32 = 0;
pub const ERR_SUCCESS: i32 = 1; // operation finished, successfully
pub const ERR_FAILED: i32 = 2; // failed and will never succeed

// =============================================================================
// Lab9 Constants (from lab9.h)
// =============================================================================

/// How many NPCs are giving out riddles in Lab 9
pub const RIDDLEGIVERS: usize = 5;

/// How many riddles each riddle giver knows
pub const MAX_RIDDLES: usize = 11;

/// How long before the time for the riddle is up (3 minutes)
pub const RIDDLE_TIMEOUT: i32 = 3 * 60 * TICKS;

pub const AREA_SIZE: i32 = 12;

/// Areas of knowledge define a riddlegiver
pub const RIDDLE_MIN_AREA: i32 = 21;
pub const RIDDLE_MAX_AREA: i32 = 25;

/// how many attempts a player has to solve.
pub const RIDDLE_ATTEMPTS: i32 = 3;

/// Number of true-false switch banks
pub const BANKS: usize = 5;
/// Number of switches per bank
pub const SWITCHES: usize = 6;
/// Number of questions available (PER_BLOCK chosen at random)
pub const BANK_QUESTIONS: usize = 8;

// =============================================================================
// Profiling Constants (from server.cpp)
// =============================================================================

pub const MAX_BEST: usize = 10;
/// Profiling frequency in seconds
pub const PROF_FREQ: i32 = 2;

// =============================================================================
// Driver Constants (from driverconstants.h)
// =============================================================================

pub const DR_IDLE: u32 = 0;
pub const DR_DROP: u32 = 1;
pub const DR_PICKUP: u32 = 2;
pub const DR_GIVE: u32 = 3;
pub const DR_USE: u32 = 4;
pub const DR_BOW: u32 = 5;
pub const DR_WAVE: u32 = 6;
pub const DR_TURN: u32 = 7;

// =============================================================================
// Attribute Indices (from SkillTab.h)
// =============================================================================

pub const AT_BRAVE: i32 = 0;
pub const AT_WILL: i32 = 1;
pub const AT_INT: i32 = 2;
pub const AT_AGIL: i32 = 3;
pub const AT_STREN: i32 = 4;

/// Physical armor material tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmorType {
    Cloth,
    Leather,
    Bronze,
    Steel,
    Gold,
    Emerald,
    Crystal,
    Titanium,
}

impl ArmorType {
    /// Parses a case-insensitive prefix string into an [`ArmorType`].
    ///
    /// # Arguments
    ///
    /// * `s` - Input string (matched by first two characters, case-insensitive).
    ///
    /// # Returns
    ///
    /// * `Some(ArmorType)` on match, `None` otherwise.
    pub fn from_abbrev(s: &str) -> Option<ArmorType> {
        let binding = s.to_lowercase();
        let s_lower = binding.trim();

        if s_lower.starts_with("cl") {
            return Some(ArmorType::Cloth);
        }
        if s_lower.starts_with("le") {
            return Some(ArmorType::Leather);
        }
        if s_lower.starts_with("br") {
            return Some(ArmorType::Bronze);
        }
        if s_lower.starts_with("st") {
            return Some(ArmorType::Steel);
        }
        if s_lower.starts_with("go") {
            return Some(ArmorType::Gold);
        }
        if s_lower.starts_with("em") {
            return Some(ArmorType::Emerald);
        }
        if s_lower.starts_with("cr") {
            return Some(ArmorType::Crystal);
        }
        if s_lower.starts_with("ti") {
            return Some(ArmorType::Titanium);
        }
        None
    }
}

/// Magical armor enchantment type.
pub enum MagicArmorType {
    Bear,
    Lion,
    Weasel,
    Snake,
    Owl,
    Magic,
    Life,
    Defence,
}

impl MagicArmorType {
    /// Parses a case-insensitive prefix string into a [`MagicArmorType`].
    ///
    /// # Arguments
    ///
    /// * `s` - Input string (matched by first two-three characters, case-insensitive).
    ///
    /// # Returns
    ///
    /// * `Some(MagicArmorType)` on match, `None` otherwise.
    pub fn from_abbrev(s: &str) -> Option<MagicArmorType> {
        let binding = s.to_lowercase();
        let s_lower = binding.trim();

        if s_lower.starts_with("be") {
            return Some(MagicArmorType::Bear);
        }
        if s_lower.starts_with("li") {
            return Some(MagicArmorType::Lion);
        }
        if s_lower.starts_with("we") {
            return Some(MagicArmorType::Weasel);
        }
        if s_lower.starts_with("sn") {
            return Some(MagicArmorType::Snake);
        }
        if s_lower.starts_with("ow") {
            return Some(MagicArmorType::Owl);
        }
        if s_lower.starts_with("ma") {
            return Some(MagicArmorType::Magic);
        }
        if s_lower.starts_with("lif") {
            return Some(MagicArmorType::Life);
        }
        if s_lower.starts_with("de") {
            return Some(MagicArmorType::Defence);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::logout_reasons::{LogoutReason, get_exit_reason};

    use super::*;

    #[test]
    fn danger_glyph_rank_classification_only_marks_severe_targets() {
        for rank_delta in [i32::MIN, -3, -2, 0, 2] {
            assert_eq!(DangerGlyph::from_rank_delta(rank_delta), DangerGlyph::None);
        }
        for rank_delta in [3, 4] {
            assert_eq!(DangerGlyph::from_rank_delta(rank_delta), DangerGlyph::Skull);
        }
        assert_eq!(DangerGlyph::from_rank_delta(5), DangerGlyph::FlamingSkull);
    }

    #[test]
    fn smoothed_speed_rows_preserve_advance_counts() {
        for (speed, expected_advances) in [(1, 19), (2, 18), (7, 13)] {
            assert_eq!(
                SPEEDTAB[speed]
                    .iter()
                    .map(|&advance| usize::from(advance))
                    .sum::<usize>(),
                expected_advances,
                "speed row {speed} changed its average movement rate"
            );
        }
    }

    #[test]
    fn smoothed_speed_rows_limit_circular_gaps() {
        for (speed, maximum_gap) in [(1, 3), (2, 3), (7, 4)] {
            let advances: Vec<_> = SPEEDTAB[speed]
                .iter()
                .enumerate()
                .filter_map(|(tick, &advance)| (advance != 0).then_some(tick))
                .collect();

            let largest_gap = advances
                .iter()
                .zip(advances.iter().cycle().skip(1))
                .take(advances.len())
                .map(|(&current, &next)| (next + CTICK_CYCLE_LEN - current) % CTICK_CYCLE_LEN)
                .max()
                .expect("speed rows must contain at least one advance");

            assert!(
                largest_gap <= maximum_gap,
                "speed row {speed} pauses for {largest_gap} ticks"
            );
        }
    }

    #[test]
    fn test_character_flags_basic_operations() {
        // Test individual flag creation
        let immortal = CharacterFlags::Immortal;
        let god = CharacterFlags::God;

        // Test bit values are powers of 2
        assert_eq!(CharacterFlags::Immortal.bits(), 1u64 << 0);
        assert_eq!(CharacterFlags::God.bits(), 1u64 << 1);
        assert_eq!(CharacterFlags::Creator.bits(), 1u64 << 2);
        assert_eq!(CharacterFlags::Player.bits(), 1u64 << 5);

        // Test flag combinations
        let combined = immortal | god;
        assert!(combined.contains(CharacterFlags::Immortal));
        assert!(combined.contains(CharacterFlags::God));
        assert!(!combined.contains(CharacterFlags::Creator));
    }

    #[test]
    fn test_character_flags_operations() {
        let mut flags = CharacterFlags::empty();

        // Test insertion
        flags.insert(CharacterFlags::Player);
        assert!(flags.contains(CharacterFlags::Player));

        // Test multiple insertions
        flags.insert(CharacterFlags::God);
        flags.insert(CharacterFlags::Staff);
        assert!(flags.contains(CharacterFlags::Player));
        assert!(flags.contains(CharacterFlags::God));
        assert!(flags.contains(CharacterFlags::Staff));

        // Test removal
        flags.remove(CharacterFlags::Player);
        assert!(!flags.contains(CharacterFlags::Player));
        assert!(flags.contains(CharacterFlags::God));

        // Test toggle
        flags.toggle(CharacterFlags::Invisible);
        assert!(flags.contains(CharacterFlags::Invisible));
        flags.toggle(CharacterFlags::Invisible);
        assert!(!flags.contains(CharacterFlags::Invisible));
    }

    #[test]
    fn test_character_flags_set_operations() {
        let set1 = CharacterFlags::Player | CharacterFlags::God;
        let set2 = CharacterFlags::God | CharacterFlags::Staff;

        // Test intersection
        let intersection = set1 & set2;
        assert!(intersection.contains(CharacterFlags::God));
        assert!(!intersection.contains(CharacterFlags::Player));
        assert!(!intersection.contains(CharacterFlags::Staff));

        // Test union
        let union = set1 | set2;
        assert!(union.contains(CharacterFlags::Player));
        assert!(union.contains(CharacterFlags::God));
        assert!(union.contains(CharacterFlags::Staff));

        // Test difference
        let diff = set1 - set2;
        assert!(diff.contains(CharacterFlags::Player));
        assert!(!diff.contains(CharacterFlags::God));
        assert!(!diff.contains(CharacterFlags::Staff));
    }

    #[test]
    fn test_character_flags_name_function() {
        // Test all individual flags
        assert_eq!(character_flags_name(CharacterFlags::Immortal), "Immortal");
        assert_eq!(character_flags_name(CharacterFlags::God), "God");
        assert_eq!(character_flags_name(CharacterFlags::Creator), "Creator");
        assert_eq!(character_flags_name(CharacterFlags::BuildMode), "BuildMode");
        assert_eq!(character_flags_name(CharacterFlags::Respawn), "Respawn");
        assert_eq!(character_flags_name(CharacterFlags::Player), "Player");
        assert_eq!(character_flags_name(CharacterFlags::NewUser), "NewUser");
        assert_eq!(character_flags_name(CharacterFlags::NoTell), "NoTell");
        assert_eq!(character_flags_name(CharacterFlags::NoShout), "NoShout");
        assert_eq!(character_flags_name(CharacterFlags::Merchant), "Merchant");
        assert_eq!(character_flags_name(CharacterFlags::Staff), "Staff");
        assert_eq!(character_flags_name(CharacterFlags::Invisible), "Invisible");
        assert_eq!(character_flags_name(CharacterFlags::Body), "Body");
        assert_eq!(character_flags_name(CharacterFlags::Undead), "Undead");
        assert_eq!(character_flags_name(CharacterFlags::Stoned), "Stoned");
        assert_eq!(
            character_flags_name(CharacterFlags::GreaterGod),
            "GreaterGod"
        );
        assert_eq!(
            character_flags_name(CharacterFlags::GreaterInv),
            "GreaterInv"
        );

        // Test combined flags (should return "UnknownFlag")
        let combined = CharacterFlags::Player | CharacterFlags::God;
        assert_eq!(character_flags_name(combined), "UnknownFlag");

        // Test empty flags
        assert_eq!(character_flags_name(CharacterFlags::empty()), "UnknownFlag");
    }

    #[test]
    fn scale_legacy_ticks_preserves_wall_time_at_36_tps() {
        assert_eq!(scale_legacy_ticks(180), 360);
        assert_eq!(scale_legacy_ticks(1), 2);
        assert_eq!(scale_legacy_ticks(0), 0);
    }

    #[test]
    fn scale_legacy_ticks_u32_preserves_wall_time_at_36_tps() {
        assert_eq!(scale_legacy_ticks_u32(180), 360);
        assert_eq!(scale_legacy_ticks_u32(1), 2);
        assert_eq!(scale_legacy_ticks_u32(0), 0);
    }

    #[test]
    fn test_character_flags_debug_and_display() {
        // Test Debug formatting
        let flags = CharacterFlags::Player | CharacterFlags::God;
        let debug_str = format!("{:?}", flags);
        assert!(debug_str.contains("Player"));
        assert!(debug_str.contains("God"));

        // Test empty flags (bitflags uses different format)
        let empty = CharacterFlags::empty();
        let empty_str = format!("{:?}", empty);
        assert!(empty_str.contains("0x0") || empty_str == "(empty)");

        // Test single flag
        let single = CharacterFlags::Immortal;
        let single_str = format!("{:?}", single);
        assert!(single_str.contains("Immortal") || single_str.contains("0x1"));
    }

    #[test]
    fn test_character_flags_bit_positions() {
        // Test that all flags have unique bit positions
        let all_flags = [
            CharacterFlags::Immortal,
            CharacterFlags::God,
            CharacterFlags::Creator,
            CharacterFlags::BuildMode,
            CharacterFlags::Respawn,
            CharacterFlags::Player,
            CharacterFlags::NewUser,
            CharacterFlags::NoTell,
            CharacterFlags::NoShout,
            CharacterFlags::Merchant,
            CharacterFlags::Staff,
            CharacterFlags::NoHpReg,
            CharacterFlags::NoEndReg,
            CharacterFlags::NoManaReg,
            CharacterFlags::Invisible,
            CharacterFlags::Infrared,
            CharacterFlags::Body,
            CharacterFlags::NoSleep,
            CharacterFlags::Undead,
            CharacterFlags::NoMagic,
            CharacterFlags::Stoned,
            CharacterFlags::Usurp,
            CharacterFlags::Imp,
            CharacterFlags::ShutUp,
            CharacterFlags::NoDesc,
            CharacterFlags::Profile,
            CharacterFlags::Simple,
            CharacterFlags::Kicked,
            CharacterFlags::NoList,
            CharacterFlags::NoWho,
            CharacterFlags::SpellIgnore,
            CharacterFlags::ComputerControlledPlayer,
            CharacterFlags::Safe,
            CharacterFlags::NoStaff,
            CharacterFlags::Poh,
            CharacterFlags::PohLeader,
            CharacterFlags::Thrall,
            CharacterFlags::LabKeeper,
            CharacterFlags::IsLooting,
            CharacterFlags::Golden,
            CharacterFlags::Black,
            CharacterFlags::Passwd,
            CharacterFlags::Update,
            CharacterFlags::SaveMe,
            CharacterFlags::GreaterGod,
            CharacterFlags::GreaterInv,
        ];

        // Verify each flag is a power of 2 (has exactly one bit set)
        for flag in all_flags.iter() {
            let bits = flag.bits();
            assert_ne!(bits, 0, "Flag should not be empty");
            assert_eq!(
                bits & (bits - 1),
                0,
                "Flag should be a power of 2: {:?}",
                flag
            );
        }

        // Verify all flags are unique
        for i in 0..all_flags.len() {
            for j in (i + 1)..all_flags.len() {
                assert_ne!(
                    all_flags[i].bits(),
                    all_flags[j].bits(),
                    "Flags should have unique bit positions: {:?} vs {:?}",
                    all_flags[i],
                    all_flags[j]
                );
            }
        }
    }

    #[test]
    fn test_character_flags_from_bits() {
        // Test creating flags from raw bits
        let bits = CharacterFlags::Player.bits() | CharacterFlags::God.bits();
        let flags = CharacterFlags::from_bits_truncate(bits);
        assert!(flags.contains(CharacterFlags::Player));
        assert!(flags.contains(CharacterFlags::God));

        // Test invalid bits are truncated
        let invalid_bits = u64::MAX;
        let truncated = CharacterFlags::from_bits_truncate(invalid_bits);
        // Should contain all valid flags
        assert!(truncated.contains(CharacterFlags::Player));
        assert!(truncated.contains(CharacterFlags::God));
    }

    #[test]
    fn get_exit_reason_returns_known_reasons() {
        assert!(get_exit_reason(LogoutReason::from(1)).contains("Challenge"));
        assert!(get_exit_reason(LogoutReason::from(2)).contains("idle"));
        assert!(get_exit_reason(LogoutReason::from(9)).contains("shutting down"));
        assert!(get_exit_reason(LogoutReason::from(14)).contains("Kicked"));
    }

    #[test]
    fn get_exit_reason_returns_unknown_for_invalid_code() {
        assert!(get_exit_reason(LogoutReason::from(255)).contains("UNKNOWN"));
        assert!(get_exit_reason(LogoutReason::from(0)).contains("UNKNOWN"));
    }

    #[test]
    fn armor_type_from_str_case_insensitive() {
        assert_eq!(ArmorType::from_abbrev("cloth"), Some(ArmorType::Cloth));
        assert_eq!(ArmorType::from_abbrev("LEATHER"), Some(ArmorType::Leather));
        assert_eq!(
            ArmorType::from_abbrev("Bronze Armor"),
            Some(ArmorType::Bronze)
        );
        assert_eq!(ArmorType::from_abbrev("steel"), Some(ArmorType::Steel));
        assert_eq!(ArmorType::from_abbrev("gold"), Some(ArmorType::Gold));
        assert_eq!(ArmorType::from_abbrev("emerald"), Some(ArmorType::Emerald));
        assert_eq!(ArmorType::from_abbrev("crystal"), Some(ArmorType::Crystal));
        assert_eq!(
            ArmorType::from_abbrev("titanium"),
            Some(ArmorType::Titanium)
        );
    }

    #[test]
    fn armor_type_from_str_returns_none_for_unknown() {
        assert_eq!(ArmorType::from_abbrev(""), None);
        assert_eq!(ArmorType::from_abbrev("diamond"), None);
        assert_eq!(ArmorType::from_abbrev("x"), None);
    }

    #[test]
    fn magic_armor_type_from_str_case_insensitive() {
        assert!(MagicArmorType::from_abbrev("bear").is_some());
        assert!(MagicArmorType::from_abbrev("LION").is_some());
        assert!(MagicArmorType::from_abbrev("weasel").is_some());
        assert!(MagicArmorType::from_abbrev("snake").is_some());
        assert!(MagicArmorType::from_abbrev("owl").is_some());
        assert!(MagicArmorType::from_abbrev("magic").is_some());
        assert!(MagicArmorType::from_abbrev("life").is_some());
        assert!(MagicArmorType::from_abbrev("defence").is_some());
    }

    #[test]
    fn magic_armor_type_from_str_returns_none_for_unknown() {
        assert!(MagicArmorType::from_abbrev("").is_none());
        assert!(MagicArmorType::from_abbrev("fire").is_none());
    }
}
