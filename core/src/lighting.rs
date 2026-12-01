//! Shared light math for the server-to-client lighting protocol.
//!
//! The server computes a per-tile light value (item/character light combined
//! with daylight and adjusted for the viewer's perception), clamps it to
//! `0..=LIGHT_MAX` and sends it to the client verbatim. The client turns that
//! value into a brightness factor, either through the legacy 16-step
//! [`darkness_bucket`] table ("Classic" lighting) or the continuous
//! [`continuous_darkness`] curve ("Smooth" lighting).

/// Largest light value sent on the wire; anything brighter looks identical.
///
/// The legacy bucket table treats every light value above 64 as fully lit, so
/// `65` stands for "fully lit" and is the clamp ceiling.
pub const LIGHT_MAX: u8 = 65;

/// Gamma constant of the legacy client darkness curve (`gamma 5000 - 4880`).
pub const LEFFECT: f32 = 120.0;

/// Lower (exclusive) light thresholds of each legacy darkness bucket.
///
/// Bucket `b` covers light values in `(BUCKET_THRESHOLDS[b], BUCKET_THRESHOLDS[b - 1]]`;
/// anything at or below the last threshold is bucket 15.
const BUCKET_THRESHOLDS: [u8; 15] = [64, 52, 40, 32, 28, 24, 20, 16, 14, 12, 10, 8, 6, 4, 2];

/// Clamps a raw server light value into the wire range `0..=LIGHT_MAX`.
///
/// # Arguments
///
/// * `light` - Perception-adjusted light value (may exceed 255 or be negative).
///
/// # Returns
///
/// * The value to send to the client.
pub fn clamp_wire_light(light: i32) -> u8 {
    light.clamp(0, i32::from(LIGHT_MAX)) as u8
}

/// Maps a light value to the legacy 4-bit darkness level (0 = bright, 15 = dark).
///
/// This is the exact bucketing the original server applied before sending
/// light to the client.
///
/// # Arguments
///
/// * `light` - Light value (wire value or raw adjusted light).
///
/// # Returns
///
/// * Darkness level in `0..=15`.
pub fn darkness_bucket(light: u8) -> u8 {
    BUCKET_THRESHOLDS
        .iter()
        .position(|&t| light > t)
        .unwrap_or(BUCKET_THRESHOLDS.len()) as u8
}

/// Continuous darkness level for a light value.
///
/// Piecewise-linear through the legacy buckets: the midpoint of bucket `b`'s
/// light range maps exactly to `b`, so smooth lighting is neither brighter
/// nor darker than classic on average while removing the visible steps
/// between buckets. Bucket 0 is anchored at [`LIGHT_MAX`] and bucket 15 at
/// its top value, so light classic shows as fully dark stays fully dark.
///
/// # Arguments
///
/// * `light` - Light value (wire value or raw adjusted light).
///
/// # Returns
///
/// * Darkness in `0.0..=15.0`.
pub fn continuous_darkness(light: u8) -> f32 {
    let last = BUCKET_THRESHOLDS.len();
    if light >= LIGHT_MAX {
        return 0.0;
    }
    if light <= BUCKET_THRESHOLDS[last - 1] {
        return 15.0;
    }
    // Anchors: (light value, darkness b), from brightest to darkest.
    let anchor = |b: usize| -> (f32, f32) {
        let l = if b == 0 {
            f32::from(LIGHT_MAX)
        } else if b == last {
            f32::from(BUCKET_THRESHOLDS[last - 1])
        } else {
            (f32::from(BUCKET_THRESHOLDS[b]) + 1.0 + f32::from(BUCKET_THRESHOLDS[b - 1])) / 2.0
        };
        (l, b as f32)
    };
    let l = f32::from(light);
    for b in 0..last {
        let (hi_l, hi_d) = anchor(b);
        let (lo_l, lo_d) = anchor(b + 1);
        if l >= lo_l {
            let t = (hi_l - l) / (hi_l - lo_l);
            return hi_d + t * (lo_d - hi_d);
        }
    }
    15.0
}

/// Brightness multiplier for a darkness level using the legacy curve
/// `LEFFECT / (darkness² + LEFFECT)`.
///
/// # Arguments
///
/// * `darkness` - Darkness level, typically `0.0..=15.0`.
///
/// # Returns
///
/// * Brightness in `0.0..=1.0` (1.0 = unmodified sprite colors).
pub fn brightness(darkness: f32) -> f32 {
    LEFFECT / (darkness * darkness + LEFFECT)
}

/// Legacy integer color-mod factor for a darkness bucket.
///
/// # Arguments
///
/// * `bucket` - Darkness level in `0..=15`.
///
/// # Returns
///
/// * The per-channel color modulation (`255` = unmodified).
pub fn classic_color_mod(bucket: u8) -> u8 {
    let d = i32::from(bucket);
    let leffect = LEFFECT as i32;
    (255 * leffect / (d * d + leffect)) as u8
}

/// Radius (in tiles) a light source reaches, matching the server's `LIGHTDIST`.
pub const LIGHT_RADIUS: i32 = crate::constants::LIGHTDIST;

/// Wire size of one [`LightSource`] entry.
pub const LIGHT_SOURCE_WIRE_LEN: usize = 5;

/// What emits a light source; lets the client attach character lights to
/// the character's interpolated walking position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightSourceKind {
    /// A lit item lying on the tile (torch, brazier, ...).
    Item = 0,
    /// A character's own light (carried torch, glow spell, ...).
    Character = 1,
}

/// One light source in a player's view, as sent in `SV_SETLIGHTSOURCES`.
///
/// Coordinates are positions in the player's `TILEX × TILEY` view grid.
/// `strength` is already scaled by the viewer's perception, in the same
/// units as tile light (it lights a tile at distance `r` with roughly
/// `strength / r²`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightSource {
    /// View-grid column.
    pub x: u8,
    /// View-grid row.
    pub y: u8,
    /// Emitter kind.
    pub kind: LightSourceKind,
    /// Perception-scaled strength (negative values darken).
    pub strength: i16,
}

impl LightSource {
    /// Encodes the source as `[x, y, kind, strength_lo, strength_hi]`.
    ///
    /// # Returns
    ///
    /// * The 5-byte wire form.
    pub fn encode(&self) -> [u8; LIGHT_SOURCE_WIRE_LEN] {
        let s = self.strength.to_le_bytes();
        [self.x, self.y, self.kind as u8, s[0], s[1]]
    }

    /// Decodes one wire entry produced by [`LightSource::encode`].
    ///
    /// # Arguments
    ///
    /// * `bytes` - At least [`LIGHT_SOURCE_WIRE_LEN`] bytes.
    ///
    /// # Returns
    ///
    /// * The source, or `None` when the slice is short or the kind is unknown.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let b = bytes.get(..LIGHT_SOURCE_WIRE_LEN)?;
        let kind = match b[2] {
            0 => LightSourceKind::Item,
            1 => LightSourceKind::Character,
            _ => return None,
        };
        Some(Self {
            x: b[0],
            y: b[1],
            kind,
            strength: i16::from_le_bytes([b[3], b[4]]),
        })
    }
}

/// Continuous darkness for a fractional light value (see [`continuous_darkness`]).
///
/// # Arguments
///
/// * `light` - Light value; clamped to `0.0..=LIGHT_MAX`.
///
/// # Returns
///
/// * Darkness in `0.0..=15.0`.
pub fn continuous_darkness_f32(light: f32) -> f32 {
    let l = light.clamp(0.0, f32::from(LIGHT_MAX));
    let lo = l.floor();
    let t = l - lo;
    let d0 = continuous_darkness(lo as u8);
    if t <= 0.0 {
        return d0;
    }
    let d1 = continuous_darkness((lo as u8).saturating_add(1).min(LIGHT_MAX));
    d0 + (d1 - d0) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The original server's bucketing, kept verbatim for parity checks.
    fn legacy_bucket(light: i32) -> u8 {
        if light > 64 {
            0
        } else if light > 52 {
            1
        } else if light > 40 {
            2
        } else if light > 32 {
            3
        } else if light > 28 {
            4
        } else if light > 24 {
            5
        } else if light > 20 {
            6
        } else if light > 16 {
            7
        } else if light > 14 {
            8
        } else if light > 12 {
            9
        } else if light > 10 {
            10
        } else if light > 8 {
            11
        } else if light > 6 {
            12
        } else if light > 4 {
            13
        } else if light > 2 {
            14
        } else {
            15
        }
    }

    #[test]
    fn darkness_bucket_matches_legacy_table() {
        for light in 0..=255u8 {
            assert_eq!(
                darkness_bucket(light),
                legacy_bucket(i32::from(light)),
                "{light}"
            );
        }
    }

    #[test]
    fn clamping_preserves_buckets() {
        for raw in -5..=300 {
            let wire = clamp_wire_light(raw);
            assert!(wire <= LIGHT_MAX);
            assert_eq!(darkness_bucket(wire), legacy_bucket(raw.max(0)), "{raw}");
        }
    }

    #[test]
    fn continuous_darkness_centres_on_each_bucket() {
        // Bucket b spans TH[b]+1..=TH[b-1]; its mean darkness should be ~b.
        for b in 1..BUCKET_THRESHOLDS.len() {
            let lights = BUCKET_THRESHOLDS[b] + 1..=BUCKET_THRESHOLDS[b - 1];
            let n = lights.len() as f32;
            let mean = lights.map(continuous_darkness).sum::<f32>() / n;
            assert!((mean - b as f32).abs() < 0.15, "bucket {b}: {mean}");
        }
        for light in 0..=2 {
            assert_eq!(continuous_darkness(light), 15.0);
        }
        assert_eq!(continuous_darkness(LIGHT_MAX), 0.0);
    }

    #[test]
    fn continuous_darkness_is_monotonic_and_near_bucket() {
        let mut prev = f32::INFINITY;
        for light in 0..=LIGHT_MAX {
            let d = continuous_darkness(light);
            assert!(d <= prev, "not monotonic at {light}");
            let bucket = f32::from(darkness_bucket(light));
            assert!((d - bucket).abs() <= 1.0 + 1e-4, "light {light}");
            prev = d;
        }
    }

    #[test]
    fn continuous_darkness_is_unbiased_against_buckets() {
        let mean_error = (0..=LIGHT_MAX)
            .map(|l| continuous_darkness(l) - f32::from(darkness_bucket(l)))
            .sum::<f32>()
            / f32::from(LIGHT_MAX + 1);
        assert!(mean_error.abs() < 0.1, "mean error {mean_error}");
    }

    #[test]
    fn light_source_roundtrip_and_rejects_bad_kind() {
        let src = LightSource {
            x: 12,
            y: 79,
            kind: LightSourceKind::Character,
            strength: -300,
        };
        assert_eq!(LightSource::decode(&src.encode()), Some(src));
        assert_eq!(LightSource::decode(&[1, 2, 9, 0, 0]), None);
        assert_eq!(LightSource::decode(&[1, 2, 0]), None);
    }

    #[test]
    fn continuous_darkness_f32_matches_integer_points() {
        for light in 0..=LIGHT_MAX {
            assert_eq!(
                continuous_darkness_f32(f32::from(light)),
                continuous_darkness(light)
            );
        }
        let mid = continuous_darkness_f32(40.5);
        assert!(mid < continuous_darkness(40) && mid > continuous_darkness(41));
        assert_eq!(continuous_darkness_f32(500.0), 0.0);
        assert_eq!(continuous_darkness_f32(-3.0), 15.0);
    }

    #[test]
    fn brightness_reproduces_classic_color_mod() {
        for bucket in 0..=15u8 {
            let smooth = (255.0 * brightness(f32::from(bucket))) as i32;
            assert!((smooth - i32::from(classic_color_mod(bucket))).abs() <= 1);
        }
        assert_eq!(classic_color_mod(0), 255);
        assert_eq!(brightness(0.0), 1.0);
    }
}
