// wet.wgsl of grass: a meadow that rain has fallen on. Takes the place of its dry.wgsl once something is wet. Goes after grass.wgsl
// and cover.wgsl.
@group(0) @binding(10) var cover_map: texture_2d<f32>;

/// How much water gets into a blade and into the ground under it, as `soaks` in wet.wgsl says it of a material. The first and the
/// roughness of a wet blade close by are switches, see trial.rs.
const TRIAL_WET_BLADE = 0.4;
const EARTH_SOAKS = 1.0;
const TRIAL_BLADE_FILM = 0.45;

/// The colours of a place that faces this way. What grass has from afar is that of the ground, as far as that gives it one.
fn rained_on(colors: Colors, gives: f32, place: vec3<f32>, faces: vec3<f32>) -> Colors {
    let wet = view.weather.wetness * open_to_sky(place, (abs(faces.x) + abs(faces.z)) / max(faces.y, 0.5));
    if wet <= 0.0 { return colors; }
    return Colors(soaked_color(colors.low, TRIAL_WET_BLADE * wet), soaked_color(colors.high, TRIAL_WET_BLADE * wet),
        soaked_color(colors.bare, mix(TRIAL_WET_BLADE, EARTH_SOAKS, gives) * wet));
}
/// Drops on a blade make it shine a little more, but never so much that it needs a ray for what it mirrors. A blade under a roof
/// gets this too, where there is hardly any light to be seen in it. A dry one has 0.6.
fn film(roughness: f32) -> f32 { return roughness * mix(1.0, min(TRIAL_BLADE_FILM / 0.6, 1.0), view.weather.wetness); }
