//! The one place the legacy `passes` fields of [`BlurEffect`](super::BlurEffect) and
//! [`BloomEffect`](super::BloomEffect) are given a meaning, so the direct callers and the engine
//! see the same rules.
//!
//! `0` always means "not supplied". The effects' defaults are the C# defaults.
//!
//! | Effect | Input | Result |
//! | --- | --- | --- |
//! | blur | `passes == 0` | rounds are what C# `GaussianBlur` works out of the radius, 1 to 3 |
//! | blur | `passes` 1 to 4 (larger values clamp to 4) | at least that many rounds, the step is normalised by `1 / sqrt(rounds)` so the reach stays the radius, extra rounds only smooth |
//! | bloom | `levels` 1 to 8 | that many levels, `passes` is not looked at |
//! | bloom | `levels == 0`, `passes` 1 to 4 (clamped) | `3 + passes` levels, so `passes == 2` is the C# default of 5 |
//! | bloom | `levels == 0`, `passes == 0` | 5 levels |
//!
//! The radius of a blur is the actual reach in pixels of the picture whatever `passes` is. The
//! radius of a bloom (how far the tent reaches on the way up) has no legacy counterpart and
//! defaults to 1.0.

/// C# `BloomEffect.Levels` default.
pub const BLOOM_DEFAULT_LEVELS: u32 = 5;
/// C# `BloomEffect.MOST_LEVELS`.
pub const BLOOM_MOST_LEVELS: u32 = 8;
/// The most rounds a legacy `passes` can ask for.
pub const BLUR_MOST_LEGACY_ROUNDS: u32 = 4;

/// The minimum number of rounds a blur with this legacy `passes` runs, 0 for no minimum.
pub fn resolve_blur_min_rounds(passes: u32) -> u32 {
    if passes == 0 {
        0
    } else {
        passes.clamp(1, BLUR_MOST_LEGACY_ROUNDS)
    }
}

/// The number of pyramid levels of a bloom with these `levels` and legacy `passes`.
pub fn resolve_bloom_levels(levels: u32, passes: u32) -> u32 {
    if levels != 0 {
        levels.clamp(1, BLOOM_MOST_LEVELS)
    } else if passes != 0 {
        3 + passes.clamp(1, BLUR_MOST_LEGACY_ROUNDS)
    } else {
        BLOOM_DEFAULT_LEVELS
    }
}
