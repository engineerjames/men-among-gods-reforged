//! Smooth, source-based world lighting.
//!
//! The server sends the light sources in view, per-tile ambient (daylight)
//! light and the tiles that block light (see [`mag_core::lighting`]).
//! [`field::LightField`] turns those into per-point light, with a falloff
//! circle around every source that walls shadow. [`mesh`] builds the
//! screen-space floor lightmap and the per-sprite vertex colours sampled from it.

pub(super) mod field;
pub(super) mod mesh;

pub(super) use field::LightField;
