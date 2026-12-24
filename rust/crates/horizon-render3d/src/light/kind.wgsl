// kind.wgsl: the kinds of light that kinds.wgsl sorts the picture into, 8 x 8 pixels at a time.
/// The sun and what comes from everywhere, without the edge of a shadow.
const KIND_SUN = 0u;
/// Lamps as well.
const KIND_LAMPS = 1u;
/// Edges of shadows as well.
const KIND_EDGES = 2u;
/// Leaves and coats as well, so everything there is.
const KIND_LAYERS = 3u;
/// For the whole picture, whatever is in it.
const KIND_ANY = 4u;
/// Nothing that light falls on.
const KIND_DARK = 5u;

/// One of how many pixels finds the light of the sun and the lamps in a frame, 0 for all. `light_turns` in trial.rs.
const TRIAL_LIGHT_TURNS = 0u;
