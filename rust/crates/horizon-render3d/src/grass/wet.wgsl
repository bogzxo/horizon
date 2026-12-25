// wet.wgsl of grass: a meadow that rain has fallen on. Takes the place of its dry.wgsl once something is wet. Goes after grass.wgsl
// and cover.wgsl.
@group(0) @binding(10) var cover_map: texture_2d<f32>;

/// How much water gets into a blade and into the ground under it, as `soaks` in wet.wgsl says it of a material.
const BLADE_SOAKS = 0.4;
const EARTH_SOAKS = 1.0;

/// The colours of a place that faces this way. What grass has from afar is that of the ground, as far as that gives it one.
fn rained_on(colors: Colors, gives: f32, place: vec3<f32>, faces: vec3<f32>) -> Colors {
    let wet = view.weather.wetness * open_to_sky(place, (abs(faces.x) + abs(faces.z)) / max(faces.y, 0.5));
    if wet <= 0.0 { return colors; }
    return Colors(soaked_color(colors.low, BLADE_SOAKS * wet), soaked_color(colors.high, BLADE_SOAKS * wet),
        soaked_color(colors.bare, mix(BLADE_SOAKS, EARTH_SOAKS, gives) * wet));
}
/// Drops on a blade make it shine a little more, but never so much that it needs a ray for what it mirrors. A blade under a roof
/// gets this too, where there is hardly any light to be seen in it.
fn film(roughness: f32) -> f32 { return mix(roughness, min(roughness, max(0.7 * roughness, 0.45)), view.weather.wetness); }
