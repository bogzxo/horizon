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
    /// How thick the fog is. 0 for none.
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
            antialiasing: true,
            reflections: Switch3D::Auto,
        }
    }
}

impl Environment3D {
    /// Daylight for a streamed world. Give an unconfigured sun, atmosphere
    /// and wind their outdoor defaults once, before the first simulation tick.
    /// Authored lighting, weather and time-of-day cycles remain in charge.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn streamed_daylight(world: &mut crate::scene::World) {
        Self::streamed_defaults(world, false);
    }

    /// Wind and weather share a component. Only the document can distinguish
    /// a wind alone from an explicit request for zero cloud cover.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn streamed_scene_daylight(world: &mut crate::scene::World, scene: &crate::assets2d::SceneSpec) {
        fn groups(entities: &[crate::assets2d::EntitySpec], wind: &mut bool, weather: &mut bool) {
            for entity in entities {
                for component in &entity.components {
                    if component.type_name.rsplit('.').next() != Some("Environment3D") {
                        continue;
                    }
                    for (name, _) in &component.properties {
                        *wind |= name == "wind" || name.starts_with("wind.");
                        *weather |= name == "weather" || name.starts_with("weather.");
                    }
                }
                groups(&entity.children, wind, weather);
            }
        }
        let (mut wind, mut weather) = (false, false);
        groups(&scene.entities, &mut wind, &mut weather);
        Self::streamed_defaults(world, wind && !weather);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn streamed_defaults(world: &mut crate::scene::World, wind_only: bool) {
        use super::DirectionalLight3D;
        use crate::nature::Weather;
        let mut sky = None;
        let mut sun = None;
        let mut weather = false;
        for (id, entity) in world.iter().filter(|(id, _)| world.hierarchy_enabled(*id)) {
            if sky.is_none() && entity.get::<Self>().is_some() {
                sky = Some(id);
            }
            if sun.is_none() && entity.get::<DirectionalLight3D>().is_some() {
                sun = Some(id);
            }
            weather |= entity.get::<Weather>().is_some();
        }
        let Some(id) = sky else { return };
        let Some(look) = world.get_mut::<Self>(id) else { return };
        // A scene can load before the first mesh request or renderer. Cloud
        // cover is copied into Weather once, so read its switch here.
        crate::render3d::trial::begin();
        crate::render3d::trial::streamed_canopy(matches!(look.quality, Quality3D::Quality | Quality3D::Cinematic));
        if look.time_of_day.is_some() || look.sky != EnvironmentSky3D::default() || look.gi != EnvironmentGi3D::default() {
            return;
        }
        let day = crate::render3d::Settings3D::STREAMED_DAY;
        look.sky.intensity = day.sky;
        look.gi.mode = Gi3D::Sky;
        look.gi.intensity = day.indirect;
        // The strength of the shafts alone says nothing about how thick the air is.
        let shafts = look.fog.shafts;
        let has_own_fog = look.fog != EnvironmentFog3D { shafts, ..Default::default() };
        if matches!(look.quality, Quality3D::Quality | Quality3D::Cinematic) && !has_own_fog {
            // The planet atmosphere covers long paths. A shallow layer of
            // damp air in the valleys also sees shadows from trees and clouds.
            look.fog = EnvironmentFog3D {
                density: 0.000005,
                height: 0.0,
                falloff: 1.0 / 175.0,
                anisotropy: 0.58,
                color: Color { r: 0.87, g: 0.93, b: 1.0, a: 1.0 },
                shafts,
            };
        }
        if let Some(light) = sun.and_then(|sun| world.get_mut::<DirectionalLight3D>(sun))
            && *light == DirectionalLight3D::default()
        {
            let [r, g, b] = day.sun;
            light.illuminance = day.lux;
            light.color = Color { r, g, b, a: 1.0 };
        }
        let clouds = if crate::render3d::trial::FAIR_CLOUDS.on() { day.clouds } else { 0.0 };
        if !weather {
            world.add(id, Weather { clouds, wind: day.wind, ..Default::default() });
        } else if wind_only && let Some(sky) = world.get_mut::<Weather>(id) {
            sky.clouds = clouds;
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn streamed_daylight_is_shared_by_the_presets_and_preserves_authored_weather() {
    use super::DirectionalLight3D;
    use crate::nature::Weather;
    for quality in [Quality3D::Quality, Quality3D::Cinematic] {
        let mut world = crate::scene::World::new();
        let id = world.spawn("Sky");
        world.add(id, Environment3D { quality, ..Default::default() });
        world.add(id, DirectionalLight3D::default());
        if quality == Quality3D::Cinematic {
            world.add(id, Weather { clouds: 0.7, ..Default::default() });
        }
        Environment3D::streamed_daylight(&mut world);
        let look = world.get::<Environment3D>(id).unwrap();
        assert_eq!((look.quality, look.gi.mode, look.sky.intensity), (quality, Gi3D::Sky, 0.74));
        assert_eq!(look.fog.density, 0.000005);
        assert_eq!(look.fog.falloff, 1.0 / 175.0);
        assert_eq!(look.fog.shafts, 1.0);
        assert_eq!(world.get::<DirectionalLight3D>(id).unwrap().illuminance, 80_000.0);
        let expected = if quality == Quality3D::Cinematic { 0.7 } else { crate::render3d::Settings3D::STREAMED_DAY.clouds };
        assert_eq!(world.get::<Weather>(id).unwrap().clouds, expected);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn streamed_clouds_follow_the_authored_wind_and_respect_an_explicit_clear_sky() {
    use crate::assets2d::{Registry, SceneSpec};
    use crate::nature::{Weather, WeatherNow};
    let day = crate::render3d::Settings3D::STREAMED_DAY;
    for (fields, cover) in [("", day.clouds), ("weather: { clouds: 0 },", 0.0), ("weather: { clouds: 0.7 },", 0.7)] {
        let text = format!(
            "scene 3d entity Sky {{ Environment3D sky {{ wind: {{ strength: 0.6, direction: 75deg, gusts: 1 }}, {fields} }} }}"
        );
        let scene = SceneSpec::parse(&text).unwrap();
        let mut world = crate::scene::World::new();
        let report = scene.apply(&mut world, &Registry::standard());
        assert!(report.is_clean(), "{report:?}");
        Environment3D::streamed_scene_daylight(&mut world, &scene);
        let sky = world.get::<Weather>(world.find("Sky").unwrap()).unwrap();
        assert_eq!((sky.clouds, sky.wind, sky.wind_direction, sky.gusts), (cover, 0.6, 75.0, 1.0));
        let clouds = WeatherNow::settled(sky, 10.0).clouds(1.0);
        assert_eq!(clouds.cover, cover);
        assert!(clouds.gone[1] > clouds.gone[0] && clouds.gone[0] > 0.0);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn streamed_daylight_keeps_custom_fog_and_the_lower_presets() {
    let fog = EnvironmentFog3D { density: 0.02, height: 75.0, ..Default::default() };
    for (quality, fog) in [(Quality3D::Quality, fog), (Quality3D::Balanced, EnvironmentFog3D::default())] {
        let mut world = crate::scene::World::new();
        let id = world.spawn("Sky");
        world.add(id, Environment3D { quality, fog, ..Default::default() });
        Environment3D::streamed_daylight(&mut world);
        assert_eq!(world.get::<Environment3D>(id).unwrap().fog, fog);
    }
    // Shafts alone leave the density to the landscape.
    let mut world = crate::scene::World::new();
    let id = world.spawn("Sky");
    let fog = EnvironmentFog3D { shafts: 1.6, ..Default::default() };
    world.add(id, Environment3D { quality: Quality3D::Quality, fog, ..Default::default() });
    Environment3D::streamed_daylight(&mut world);
    let fog = world.get::<Environment3D>(id).unwrap().fog;
    assert_eq!((fog.density, fog.shafts), (0.000005, 1.6));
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
