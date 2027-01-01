//! [`Environment3D`] and its groups: what a scene has around it, from the sky to the color grading.
//!
//! The groups and the names of their fields are those of documents and scripts, `environment.fog.density`. Wind and
//! weather are two more of them there. They stand in the [`Weather`](crate::nature::Weather) beside it, because physics,
//! water and plants read that without knowing of any renderer.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::{AssetPath, Exposure3D, Gi3D, Quality3D, Sky3D, Switch3D, ToneMap3D, place};
use crate::core::Color;
use crate::scene::{Component, Context};

/// The sky, and with it the light that it gives.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentSky3D {
    /// A sky with air and sun, one color, or nothing.
    pub mode: Sky3D,
    /// The color of a sky that has only one.
    pub color: Color,
    /// Makes the sky brighter or darker, and with it the light it gives.
    pub intensity: f32,
    /// The color of the sun that shines when the scene has a `time_of_day`. The air makes it red by itself when it is low.
    pub sun_color: Color,
    /// How bright that sun is, in lux. At noon it has 90,000, and an overcast day a few thousand.
    pub sun_intensity: f32,
}

/// Indirect light.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentGi3D {
    /// Light that comes back from surfaces: none, only from the sky, or from light probes. `Auto` leaves it to the quality.
    pub mode: Gi3D,
    /// Makes that light stronger or weaker. 1 is what it is in nature.
    pub intensity: f32,
    /// Light from everywhere, for a scene without bounced light.
    pub ambient_color: Color,
    /// In lux, what a surface gets of a white `ambient_color`. The sun has 90,000.
    pub ambient_intensity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentFog3D {
    /// How thick the constant haze of the scene is. 0 for none. `weather.fog` adds the mist of the weather to it.
    pub density: f32,
    /// Metres. Up to this height the fog has its full density.
    pub height: f32,
    /// How quickly the fog thins out above that height. 0 for the same everywhere.
    pub falloff: f32,
    /// Where the fog sends light: from -1, back towards the lamp, to 1, straight on.
    pub anisotropy: f32,
    /// Color of the fog itself. Lights shine in it with their own.
    pub color: Color,
    /// Strength of the light shafts of the sun, from 0 for none to 2. 1 is what the density of the air gives in nature.
    pub shafts: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentExposure3D {
    /// Gets used to the brightness by itself, or stays as `ev100` says.
    pub mode: Exposure3D,
    /// Brightness a manual exposure is set to, as a camera has it at ISO 100: 15 for full sun, 12 for an overcast day,
    /// 5 to 8 for a lit room.
    pub ev100: f32,
    /// Makes the image brighter above 0 and darker below, in stops.
    pub bias: f32,
    /// How fast the exposure follows when it gets brighter: with 3, most of the way in a second.
    pub speed_up: f32,
    /// How fast it follows when it gets darker. Eyes take longer for that.
    pub speed_down: f32,
    /// The share of the darkest and of the brightest pixels that doesn't count for the exposure, from 0 to below 0.5. So neither
    /// a lamp nor a black corner decides alone.
    pub histogram_clip: f32,
}

/// Bright spots shine over their edges.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentBloom3D {
    /// How much of the light over `threshold` lies around what glows. Most of that is close by. 0 for no bloom.
    pub intensity: f32,
    /// In whites, after the exposure.
    pub threshold: f32,
}

/// What is done to the finished colors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentGrading3D {
    /// How bright light is brought into what a screen can show.
    pub tonemap: ToneMap3D,
    /// The color of light that looks white, in kelvin.
    pub white_temperature: f32,
    /// How much greener the light that looks white is, from -1 to 1. Above 0 makes the image more magenta.
    pub white_tint: f32,
    /// What black becomes in red, green and blue. White stays as it is.
    pub lift: Vec3,
    /// Makes what lies between black and white brighter above 1, in red, green and blue.
    pub gamma: Vec3,
    /// Times the light in red, green and blue, before it is brought into what a screen can show.
    pub gain: Vec3,
    /// 0 is grey, and 1 leaves colors as they are.
    pub saturation: f32,
    /// How much further apart dark and bright get. 1 leaves them.
    pub contrast: f32,
    /// A .cube file with a table for the finished colors, from any program for grading.
    pub lut: AssetPath,
    /// How much of that table counts, from 0 to 1.
    pub lut_intensity: f32,
    /// How much clouds and rain make the colors duller and cooler, from 0 for not at all to 1. It comes on top of all others here.
    pub storm_response: f32,
    /// The table that a scene goes away from while it goes over to another environment, and how much of it still counts. It
    /// is nothing that a document could say.
    #[serde(default)]
    pub lut_before: Option<(AssetPath, f32)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Environment3D {
    /// Hours after midnight, from 0 to 24. It puts the sun, the moon and the stars in their places. The sun comes up in the east,
    /// `+x`, after five, and goes down in the west before seven. Without a number the sun is the
    /// `DirectionalLight3D` of the scene, if it has one. With a number that one doesn't shine.
    pub time_of_day: Option<f32>,
    /// Seconds that a day takes from midnight to midnight. With 0 the time stands still.
    pub day_length: f32,
    pub sky: EnvironmentSky3D,
    pub gi: EnvironmentGi3D,
    pub fog: EnvironmentFog3D,
    pub exposure: EnvironmentExposure3D,
    pub bloom: EnvironmentBloom3D,
    pub grading: EnvironmentGrading3D,
    /// How far, in pixels, the drawn meshes may be from the finest ones. Without a number it is that of
    /// the quality.
    pub lod_error: Option<f32>,
    /// The triangles to draw at most. Without a number they are those of the quality.
    pub triangle_budget: Option<u32>,
    /// Metres from which on meshes get coarser with the distance. Without a number they are those of the quality.
    pub lod_distance: Option<f32>,
    /// How much of the graphics card the scene is meant to use. Other fields that say something about it go before it, and
    /// a script's `pipeline3d.set_preset` before all of them.
    pub quality: Quality3D,
    /// Shadows as this quality has them. `Auto` for the quality of the scene.
    pub shadows: Quality3D,
    /// How sharp textures are, in the same way.
    pub textures: Quality3D,
    /// How many plants there are, in the same way: blades of grass and what is painted among them. Those of a lower quality are a
    /// part of those of a higher one, and `cinematic` hides the floor where a field is as dense as it can be.
    pub foliage: Quality3D,
    /// More or fewer plants than the quality has. 1 leaves it as it is, 0.5 is half of them, and 0 leaves only the kinds that never
    /// thin out.
    pub foliage_amount: f32,
    /// Darkens corners and gaps where little light gets.
    pub ambient_occlusion: Switch3D,
    /// Bend screen-space contact shadows from the sun. Auto enables them for streamed vegetation.
    #[serde(default)]
    pub contact_shadows: Switch3D,
    /// Native sun visibility for rigid opaque geometry. Falls back to the atlas.
    #[serde(default)]
    pub ray_shadows: Switch3D,
    /// Sample soft shadows from nearby point and spot lights that cast shadows.
    #[serde(default)]
    pub ray_local_shadows: Switch3D,
    /// Include opaque occluders beyond the screen in ambient visibility.
    #[serde(default)]
    pub ray_occlusion: Switch3D,
    /// Trace offscreen reflections against visible rigid surfaces where supported.
    #[serde(default)]
    pub ray_reflections: Switch3D,
    /// Use NVIDIA RTXGI for indirect diffuse lighting when available.
    #[serde(default)]
    pub rtxgi: Switch3D,
    /// HDR reconstruction before lens effects and tone mapping.
    #[serde(default)]
    pub upscaling: super::Upscaling3D,
    /// Replace the ordinary DLSS pass with guided reconstruction.
    #[serde(default)]
    pub ray_reconstruction: Switch3D,
    /// Model for DLSS Super Resolution and DLAA. Auto follows the driver recommendation.
    #[serde(default)]
    pub dlss_model: crate::render3d::DlssModel,
    /// Model for DLSS Ray Reconstruction. Auto follows the driver recommendation.
    #[serde(default)]
    pub ray_model: crate::render3d::RayModel,
    /// NVIDIA Image Scaling sharpening, from zero to one.
    #[serde(default)]
    pub nis_sharpness: Option<f32>,
    /// RTX Dynamic Vibrance intensity after tone mapping. Zero disables it.
    #[serde(default)]
    pub dynamic_vibrance: Option<f32>,
    /// Extra saturation from Dynamic Vibrance, from zero to one.
    #[serde(default)]
    pub saturation_boost: Option<f32>,
    /// Reach of the visible ray scene in metres.
    #[serde(default)]
    pub ray_distance: Option<f32>,
    /// Memory budget in MiB for resident ray meshes.
    #[serde(default)]
    pub ray_geometry_mib: Option<u32>,
    /// Maximum size of the RTXGI spatial cache per view in MiB.
    #[serde(default)]
    pub ray_cache_mib: Option<u32>,
    /// Maximum frames of cache accumulation before weighting new light.
    #[serde(default)]
    pub ray_history: Option<u32>,
    /// Spatial cache resolution. Increase it for finer indirect detail.
    #[serde(default)]
    pub ray_scene_scale: Option<f32>,
    /// Smooths edges with the help of earlier frames.
    pub antialiasing: bool,
    /// Smooth surfaces mirror what the screen shows. Without it only probes and the sky.
    pub reflections: Switch3D,
}

impl Default for EnvironmentSky3D {
    fn default() -> Self {
        Self { mode: Sky3D::Atmosphere, color: Color { r: 0.4, g: 0.6, b: 0.9, a: 1.0 }, intensity: 1.0, sun_color: Color::WHITE, sun_intensity: 90_000.0 }
    }
}

impl Default for EnvironmentGi3D {
    fn default() -> Self {
        // Open shade on a sunny day.
        Self { mode: Gi3D::Auto, intensity: 1.0, ambient_color: Color::BLACK, ambient_intensity: 10_000.0 }
    }
}

impl Default for EnvironmentFog3D {
    fn default() -> Self {
        Self { density: 0.0, height: 0.0, falloff: 0.1, anisotropy: 0.3, color: Color::WHITE, shafts: 1.0 }
    }
}

impl Default for EnvironmentExposure3D {
    fn default() -> Self {
        Self { mode: Exposure3D::Auto, ev100: 15.0, bias: 0.0, speed_up: 3.0, speed_down: 1.0, histogram_clip: 0.05 }
    }
}

impl Default for EnvironmentBloom3D {
    fn default() -> Self {
        Self { intensity: 0.3, threshold: 1.0 }
    }
}

impl Default for EnvironmentGrading3D {
    fn default() -> Self {
        Self {
            tonemap: ToneMap3D::Aces,
            white_temperature: 6500.0,
            white_tint: 0.0,
            lift: Vec3::ZERO,
            gamma: Vec3::ONE,
            gain: Vec3::ONE,
            saturation: 1.0,
            contrast: 1.0,
            lut: AssetPath::default(),
            lut_intensity: 1.0,
            storm_response: 0.5,
            lut_before: None,
        }
    }
}

impl Default for Environment3D {
    fn default() -> Self {
        Self {
            time_of_day: None,
            day_length: 0.0,
            sky: Default::default(),
            gi: Default::default(),
            fog: Default::default(),
            exposure: Default::default(),
            bloom: Default::default(),
            grading: Default::default(),
            lod_error: None,
            triangle_budget: None,
            lod_distance: None,
            quality: Quality3D::Auto,
            shadows: Quality3D::Auto,
            textures: Quality3D::Auto,
            foliage: Quality3D::Auto,
            foliage_amount: 1.0,
            ambient_occlusion: Switch3D::Auto,
            contact_shadows: Switch3D::Auto,
            ray_shadows: Switch3D::Auto,
            ray_local_shadows: Switch3D::Auto,
            ray_occlusion: Switch3D::Auto,
            ray_reflections: Switch3D::Auto,
            rtxgi: Switch3D::Auto,
            upscaling: super::Upscaling3D::Auto,
            ray_reconstruction: Switch3D::Auto,
            dlss_model: Default::default(),
            ray_model: Default::default(),
            nis_sharpness: None,
            dynamic_vibrance: None,
            saturation_boost: None,
            ray_distance: None,
            ray_geometry_mib: None,
            ray_cache_mib: None,
            ray_history: None,
            ray_scene_scale: None,
            antialiasing: true,
            reflections: Switch3D::Auto,
        }
    }
}

impl Environment3D {
    /// The daylight of a scene with a landscape. Each value that the scene writes stays as it is, also if it is the usual one, and
    /// the others become those of a fair day outside. Called once, before the first step of the game.
    ///
    /// The document has to say what is written. A component alone can't tell a value that was left out from one that was
    /// written down and happens to be the usual one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn streamed_scene_daylight(world: &mut crate::scene::World, scene: &crate::assets2d::SceneSpec) {
        use super::DirectionalLight3D;
        use crate::nature::Weather;
        let mut sky = None;
        let mut sun = None;
        for (id, entity) in world.iter().filter(|(id, _)| world.hierarchy_enabled(*id)) {
            if sky.is_none() && entity.get::<Self>().is_some() {
                sky = Some(id);
            }
            if sun.is_none() && entity.get::<DirectionalLight3D>().is_some() {
                sun = Some(id);
            }
        }
        let Some(id) = sky else { return };
        let Some(look) = world.get_mut::<Self>(id) else { return };
        // A scene can load before the first mesh request or renderer. Cloud
        // cover is copied into Weather once, so read its switch here.
        crate::render3d::trial::begin();

        let day = crate::render3d::Settings3D::STREAMED_DAY;
        let [r, g, b] = day.sun;
        let sunlight = Color { r, g, b, a: 1.0 };
        let written = Written::first(&scene.entities, "Environment3D");
        // The balance between the sun and the sky is that of the atmosphere.
        if look.sky.mode == Sky3D::Atmosphere {
            written.or("sky.intensity", &mut look.sky.intensity, day.sky);
        }
        // The sun of a `time_of_day`.
        written.or("sky.sun_intensity", &mut look.sky.sun_intensity, day.lux);
        written.or("sky.sun_color", &mut look.sky.sun_color, sunlight);
        written.or("gi.mode", &mut look.gi.mode, Gi3D::Sky);
        if look.gi.mode == Gi3D::Sky {
            written.or("gi.intensity", &mut look.gi.intensity, day.indirect);
        }
        // A fog is one thing. The strength of the shafts alone says nothing about how thick the air is.
        let has_own_fog = ["density", "height", "falloff", "anisotropy", "color"].iter().any(|field| written.has(&format!("fog.{field}")));
        if !has_own_fog {
            // The planet atmosphere covers long paths. A shallow layer of
            // damp air in the valleys also sees shadows from trees and clouds.
            look.fog = EnvironmentFog3D {
                density: 0.000005,
                height: 0.0,
                falloff: 1.0 / 175.0,
                anisotropy: 0.58,
                color: Color { r: 0.87, g: 0.93, b: 1.0, a: 1.0 },
                shafts: look.fog.shafts,
            };
        }

        let clouds = if crate::render3d::trial::FAIR_CLOUDS.on() { day.clouds } else { 0.0 };
        if world.get::<Weather>(id).is_none() {
            world.add(id, Weather::default());
        }
        if let Some(weather) = world.get_mut::<Weather>(id) {
            written.or("weather.clouds", &mut weather.clouds, clouds);
            written.or("wind.strength", &mut weather.wind, day.wind);
        }

        if let Some(light) = sun.and_then(|sun| world.get_mut::<DirectionalLight3D>(sun)) {
            let written = Written::first(&scene.entities, "DirectionalLight3D");
            written.or("illuminance", &mut light.illuminance, day.lux);
            written.or("color", &mut light.color, sunlight);
        }
    }
}

/// What a scene writes in a component, for values that depend on whether somebody has chosen them.
#[cfg(not(target_arch = "wasm32"))]
struct Written<'a>(&'a [(String, horizon_hidl::Value)]);

#[cfg(not(target_arch = "wasm32"))]
impl<'a> Written<'a> {
    /// That of the first component of this type that is switched on, in the order of the document. Nothing if there is none.
    fn first(entities: &'a [crate::assets2d::EntitySpec], type_name: &str) -> Self {
        fn find<'a>(entities: &'a [crate::assets2d::EntitySpec], wanted: &str) -> Option<&'a crate::assets2d::ComponentSpec> {
            entities.iter().filter(|entity| entity.enabled).find_map(|entity| {
                let own = entity.components.iter().find(|component| component.type_name.rsplit('.').next() == Some(wanted));
                own.or_else(|| find(&entity.children, wanted))
            })
        }
        Self(find(entities, type_name).map_or(&[], |component| &component.properties))
    }

    /// Whether `field` is there, as `fog.density: 1` or as `fog: { density: 1 }`.
    fn has(&self, field: &str) -> bool {
        self.0.iter().any(|(name, value)| {
            let Some(rest) = field.strip_prefix(name.as_str()) else { return false };
            match (rest.strip_prefix('.'), value) {
                (None, _) => rest.is_empty(),
                (Some(rest), horizon_hidl::Value::Object(fields)) => Written(fields).has(rest),
                _ => false,
            }
        })
    }

    /// Sets a value that isn't written.
    fn or<T>(&self, field: &str, value: &mut T, usual: T) {
        if !self.has(field) {
            *value = usual;
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod daylight_tests {
    use super::super::DirectionalLight3D;
    use super::*;
    use crate::assets2d::{Registry, SceneSpec};
    use crate::nature::{Weather, WeatherNow};
    use crate::render3d::Settings3D;
    use crate::scene::World;

    /// A scene with a sun and a sky that write these fields, as a landscape has it.
    fn outside(sky: &str, sun: &str) -> (Environment3D, DirectionalLight3D, Weather) {
        let text = format!(
            "scene 3d entity Sun {{ DirectionalLight3D light {{ {sun} }} }} entity Sky {{ Environment3D sky {{ {sky} }} }}"
        );
        let scene = SceneSpec::parse(&text).unwrap();
        let mut world = World::new();
        let report = scene.apply(&mut world, &Registry::standard());
        assert!(report.is_clean(), "{report:?}");
        Environment3D::streamed_scene_daylight(&mut world, &scene);
        let (sun, sky) = (world.find("Sun").unwrap(), world.find("Sky").unwrap());
        let look = world.get::<Environment3D>(sky).unwrap().clone();
        (look, world.get::<DirectionalLight3D>(sun).unwrap().clone(), world.get::<Weather>(sky).unwrap().clone())
    }

    #[test]
    fn a_scene_that_says_nothing_has_the_same_fair_day_in_every_quality() {
        let day = Settings3D::STREAMED_DAY;
        for quality in ["auto", "performance", "balanced", "quality", "cinematic"] {
            let (look, light, weather) = outside(&format!("quality: {quality},"), "");
            assert_eq!((look.gi.mode, look.gi.intensity, look.sky.intensity), (Gi3D::Sky, 0.8, 0.74));
            assert_eq!((look.fog.density, look.fog.falloff, look.fog.shafts), (0.000005, 1.0 / 175.0, 1.0));
            assert_eq!(light.illuminance, 80_000.0);
            assert_eq!((weather.clouds, weather.wind), (day.clouds, day.wind));
        }
    }

    #[test]
    fn what_a_scene_writes_stays_and_the_rest_is_that_of_the_day() {
        let day = Settings3D::STREAMED_DAY;
        // The usual value of a field counts as much as any other once it is written.
        let (look, light, weather) = outside("sky: { intensity: 1 }, gi: { intensity: 1 }, quality: quality,", "illuminance: 90000,");
        assert_eq!((look.sky.intensity, look.gi.mode, look.gi.intensity), (1.0, Gi3D::Sky, 1.0));
        assert_eq!(look.fog.density, 0.000005);
        assert_eq!((light.illuminance, light.color.g), (90_000.0, day.sun[1]));
        assert_eq!(weather.clouds, day.clouds);

        // A field of the sun that has nothing to do with its light.
        let (_, light, _) = outside("", "cast_shadows: false,");
        assert_eq!((light.illuminance, light.cast_shadows), (80_000.0, false));

        let (look, ..) = outside("fog: { density: 0.02, height: 75 }, quality: quality,", "");
        assert_eq!(look.fog, EnvironmentFog3D { density: 0.02, height: 75.0, ..Default::default() });
        assert_eq!(look.sky.intensity, 0.74);
        // Shafts alone leave the density to the landscape.
        let (look, ..) = outside("fog: { shafts: 1.6 }, quality: quality,", "");
        assert_eq!((look.fog.density, look.fog.shafts), (0.000005, 1.6));

        // The balance of the day is one between the sky and the light from it.
        let (look, ..) = outside("sky: { mode: color }, gi: { mode: probes },", "");
        assert_eq!((look.sky.intensity, look.gi.mode, look.gi.intensity), (1.0, Gi3D::Probes, 1.0));
    }

    #[test]
    fn a_time_of_day_has_the_same_balance_at_every_hour() {
        for hours in [5.0, 6.0, 9.5, 12.0] {
            let (look, _, weather) = outside(&format!("time_of_day: {hours}, quality: quality,"), "");
            assert_eq!(look.time_of_day, Some(hours));
            assert_eq!((look.sky.intensity, look.gi.intensity, look.sky.sun_intensity), (0.74, 0.8, 80_000.0));
            assert_eq!(look.fog.density, 0.000005);
            assert_eq!(weather.clouds, Settings3D::STREAMED_DAY.clouds);
        }
        let (look, ..) = outside("time_of_day: 9, sky: { sun_intensity: 60000 },", "");
        assert_eq!((look.sky.sun_intensity, look.sky.intensity), (60_000.0, 0.74));
    }

    #[test]
    fn clouds_and_wind_are_written_each_on_its_own() {
        let day = Settings3D::STREAMED_DAY;
        let blowing = "wind: { strength: 0.6, direction: 75deg, gusts: 1 },";
        for (fields, cover) in [("", day.clouds), ("weather: { rain: 0.2 },", day.clouds), ("weather: { clouds: 0 },", 0.0), ("weather: { clouds: 0.7 },", 0.7)] {
            let (.., weather) = outside(&format!("{blowing} {fields}"), "");
            assert_eq!((weather.clouds, weather.wind, weather.wind_direction, weather.gusts), (cover, 0.6, 75.0, 1.0));
            let clouds = WeatherNow::settled(&weather, 10.0).clouds(1.0);
            assert_eq!(clouds.cover, cover);
            assert!(clouds.gone[1] > clouds.gone[0] && clouds.gone[0] > 0.0);
        }
        let (.., weather) = outside("weather: { rain: 0.5, fog: 0.3 },", "");
        assert_eq!(weather.fog, 0.3);
        assert_eq!((weather.rain, weather.clouds, weather.wind), (0.5, day.clouds, day.wind));
        let (.., weather) = outside("wind: { strength: 0 },", "");
        assert_eq!(weather.wind, 0.0);
    }

    #[test]
    fn a_sky_that_is_switched_off_says_nothing() {
        let text = "scene 3d entity Off { enabled: false, Environment3D sky { sky: { intensity: 3 } } } entity Sky { Environment3D sky { } }";
        let scene = SceneSpec::parse(text).unwrap();
        let mut world = World::new();
        assert!(scene.apply(&mut world, &Registry::standard()).is_clean());
        Environment3D::streamed_scene_daylight(&mut world, &scene);
        let of = |name: &str| world.get::<Environment3D>(world.find(name).unwrap()).unwrap().sky.intensity;
        assert_eq!((of("Off"), of("Sky")), (3.0, 0.74));
    }
}

impl Component for Environment3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, _: &mut Context<'_>, dt: f32) {
        self.pass(dt);
    }
    fn stays_as_it_is(&self) -> bool {
        !self.runs()
    }
}
