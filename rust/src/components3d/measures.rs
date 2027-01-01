//! What the numbers of the 3D components count, and how far a slider for each of them goes, for an editor. The document of a scene
//! has the numbers as the engine wants them, see [`Unit`].

use crate::ui::units::Unit;

/// Metres a second in which the strongest wind blows, which a scene has as 1.
const GALE: f64 = 17.0;

/// The focal length of a camera. The scene has it in millimetres too.
const FOCAL: Unit = Unit::new("mm");
const MILLIMETRES: Unit = Unit::new("mm");
const DEGREES_A_SECOND: Unit = Unit::new("\u{b0}/s");
const RADIANS_A_SECOND: Unit = Unit::new("rad/s");
const A_SECOND: Unit = Unit::new("/s");
const A_MINUTE: Unit = Unit::new("/min");
const HERTZ: Unit = Unit::new("Hz");
const WIND: Unit = Unit::times("m/s", GALE);
const ACCELERATION: Unit = Unit::new("m/s\u{b2}");
const NEWTONS: Unit = Unit::new("N");
const LUX: Unit = Unit::new("lux");
const CANDELA: Unit = Unit::new("cd");
const EV: Unit = Unit::new("EV");
const KELVIN: Unit = Unit::new("K");
const CELSIUS: Unit = Unit::new("\u{b0}C");
const A_HECTARE: Unit = Unit::new("/ha");
const A_SQUARE_METRE: Unit = Unit::new("/m\u{b2}");

/// A field with its unit, and how far its slider goes. Whoever types can go further.
type Measure = (&'static str, Option<[f64; 2]>, Unit);

const fn slider(field: &'static str, from: f64, to: f64, unit: Unit) -> Measure {
    (field, Some([from, to]), unit)
}

/// A share of something, from none to all.
const fn share(field: &'static str) -> Measure {
    slider(field, 0.0, 1.0, Unit::PERCENT)
}

/// Several numbers, or one that has no end somebody would drag it to.
const fn only(field: &'static str, unit: Unit) -> Measure {
    (field, None, unit)
}

/// The parts of a body all have the same fields.
macro_rules! soft_motion {
    ($($region:literal),+) => {
        &[
            slider("amount", 0.0, 2.0, Unit::PERCENT),
            slider("follow", 0.0, 2.0, Unit::PERCENT),
            slider("breathing", 0.0, 2.0, Unit::PERCENT),
            slider("breaths", 8.0, 40.0, A_MINUTE),
            slider("weight_shift", 0.0, 2.0, Unit::PERCENT),
            share("tension"),
            $(
                slider(concat!($region, ".amount"), 0.0, 3.0, Unit::PERCENT),
                slider(concat!($region, ".stiffness"), 1.0, 20.0, HERTZ),
                slider(concat!($region, ".damping"), 0.05, 1.0, Unit::NONE),
                slider(concat!($region, ".limit"), 0.001, 0.12, Unit::METRES),
                slider(concat!($region, ".mass"), 0.05, 5.0, Unit::KILOGRAMS),
                slider(concat!($region, ".gravity"), 0.0, 2.0, Unit::TIMES),
                share(concat!($region, ".cover")),
                slider(concat!($region, ".left"), 0.0, 2.0, Unit::PERCENT),
                slider(concat!($region, ".right"), 0.0, 2.0, Unit::PERCENT),
            )+
        ]
    };
}

/// So do the regions of a head.
macro_rules! hair {
    ($($region:literal),+) => {
        &[
            share("root_darkness"),
            share("variation"),
            share("gloss"),
            slider("density", 0.0, 2.0, Unit::PERCENT),
            slider("length", 0.1, 1.5, Unit::PERCENT),
            slider("thickness", 0.04, 0.4, MILLIMETRES),
            slider("tip_thickness", 0.01, 0.4, MILLIMETRES),
            share("clumping"),
            share("wave"),
            slider("wave_length", 0.02, 0.4, Unit::CENTIMETRES),
            share("frizz"),
            $(
                slider(concat!($region, ".density"), 0.0, 2.0, Unit::PERCENT),
                slider(concat!($region, ".length"), 0.1, 1.5, Unit::PERCENT),
            )+
        ]
    };
}

const MEASURES: &[(&str, &[Measure])] = &[
    (
        "PrototypeBlock3D",
        &[
            only("size", Unit::METRES),
            slider("steps", 1.0, 32.0, Unit::NONE),
            slider("sides", 3.0, 64.0, Unit::NONE),
            slider("thickness", 0.05, 1.0, Unit::METRES),
            only("opening", Unit::METRES),
            only("opening_back", Unit::METRES),
            only("opening_left", Unit::METRES),
            only("opening_right", Unit::METRES),
            only("opening_floor", Unit::METRES),
            only("opening_ceiling", Unit::METRES),
            slider("angle", 10.0, 360.0, Unit::DEGREES),
            slider("radius", 0.0, 10.0, Unit::METRES),
        ],
    ),
    (
        "Mesh3D",
        &[
            slider("lod_bias", -4.0, 4.0, Unit::NONE),
            slider("sway", 0.0, 4.0, Unit::TIMES),
        ],
    ),
    (
        "Material3D",
        &[
            slider("metallic", 0.0, 1.0, Unit::NONE),
            slider("roughness", 0.0, 1.0, Unit::NONE),
            slider("normal_strength", 0.0, 2.0, Unit::NONE),
            share("occlusion"),
            only("uv_scale", Unit::TIMES),
            slider("tile_size", 0.0, 4.0, Unit::METRES),
            share("alpha_cutout"),
            share("translucency"),
            slider("displacement.depth", 0.0, 0.2, Unit::METRES),
            share("coat.strength"),
            slider("coat.roughness", 0.0, 1.0, Unit::NONE),
            share("glass.opacity"),
            slider("glass.ior", 1.0, 2.5, Unit::NONE),
            slider("detail.tile_size", 0.005, 1.0, Unit::METRES),
            share("detail.strength"),
            share("layer.amount"),
            share("layer.sharpness"),
            slider("layer.reach", 0.0, 2.0, Unit::METRES),
            slider("fabric.thread", 0.0001, 0.01, Unit::METRES),
            share("fabric.uneven"),
            share("fabric.fuzz"),
            share("fabric.fuzz_tint"),
            slider("sheer.denier", 0.0, 120.0, Unit::NONE),
            share("sheer.coverage"),
            slider("skin.depth", 0.0, 0.01, Unit::METRES),
            share("skin.oil"),
            slider("brushed.angle", -90.0, 90.0, Unit::DEGREES),
            share("brushed.strength"),
            share("weather.soaks"),
            share("wear.amount"),
            slider("wear.tile_size", 0.1, 2.0, Unit::METRES),
        ],
    ),
    (
        "DirectionalLight3D",
        &[
            slider("illuminance", 0.0, 130_000.0, LUX),
            slider("angular_size", 0.0, 5.0, Unit::DEGREES),
        ],
    ),
    (
        "OmniLight3D",
        &[
            slider("intensity", 0.0, 5_000.0, CANDELA),
            slider("range", 0.5, 50.0, Unit::METRES),
            slider("source_radius", 0.0, 1.0, Unit::METRES),
        ],
    ),
    (
        "SpotLight3D",
        &[
            slider("intensity", 0.0, 20_000.0, CANDELA),
            slider("range", 0.5, 100.0, Unit::METRES),
            slider("source_radius", 0.0, 1.0, Unit::METRES),
            slider("inner_angle", 0.0, 85.0, Unit::DEGREES),
            slider("outer_angle", 1.0, 85.0, Unit::DEGREES),
        ],
    ),
    (
        "ReflectionProbe3D",
        &[
            only("size", Unit::METRES),
            slider("blend", 0.0, 5.0, Unit::METRES),
        ],
    ),
    (
        "LightProbeVolume3D",
        &[
            only("size", Unit::METRES),
            slider("spacing", 0.25, 8.0, Unit::METRES),
            slider("blend", 0.0, 10.0, Unit::METRES),
        ],
    ),
    (
        "Camera3D",
        &[
            slider("fov", 10.0, 120.0, Unit::DEGREES),
            slider("near", 0.01, 1.0, Unit::METRES),
            slider("height", 1.0, 100.0, Unit::METRES),
            slider("focal_length", 12.0, 200.0, FOCAL),
            slider("focus_distance", 0.3, 80.0, Unit::METRES),
            share("motion_blur"),
            share("vignette"),
            share("chromatic_aberration"),
            share("lens_dirt_intensity"),
        ],
    ),
    (
        "AudioSource3D",
        &[
            slider("volume", 0.0, 2.0, Unit::PERCENT),
            slider("pitch", 0.25, 4.0, Unit::TIMES),
            slider("min_distance", 0.0, 50.0, Unit::METRES),
            slider("max_distance", 1.0, 300.0, Unit::METRES),
            slider("fade_in", 0.0, 10.0, Unit::SECONDS),
            slider("cone_angle", 0.0, 360.0, Unit::DEGREES),
            share("occlusion"),
            share("reverb"),
        ],
    ),
    (
        "AudioArea3D",
        &[
            only("size", Unit::METRES),
            slider("volume", 0.0, 2.0, Unit::PERCENT),
            slider("fade", 0.0, 50.0, Unit::METRES),
            share("reverb.wet"),
            slider("reverb.decay", 0.0, 6.0, Unit::SECONDS),
        ],
    ),
    (
        "Animator3D",
        &[
            slider("speed", 0.0, 3.0, Unit::TIMES),
            share("blend_weight"),
        ],
    ),
    (
        "Cut3D",
        &[
            only("size", Unit::METRES),
            only("rotation", Unit::DEGREES),
            share("jaggedness"),
            slider("thickness", 0.002, 1.0, Unit::METRES),
            slider("support_width", 0.0, 2.0, Unit::METRES),
            only("masonry", Unit::METRES),
            slider("chunks", 2.0, 256.0, Unit::NONE),
        ],
    ),
    (
        "Ruin3D",
        &[
            share("amount"),
            share("missing"),
            share("chips"),
            share("cracks"),
            share("lean"),
            share("rubble"),
            share("growth"),
        ],
    ),
    (
        "Breakable3D",
        &[
            slider("chunks", 2.0, 256.0, Unit::NONE),
            slider("strength", 0.1, 10.0, Unit::TIMES),
            slider("thickness", 0.002, 0.2, Unit::METRES),
            slider("lifetime", 0.0, 60.0, Unit::SECONDS),
        ],
    ),
    (
        "Environment3D",
        &[
            slider("time_of_day", 0.0, 24.0, Unit::CLOCK),
            slider("day_length", 0.0, 3_600.0, Unit::SECONDS),
            share("weather.clouds"),
            share("weather.rain"),
            share("weather.snow"),
            share("weather.fog"),
            share("weather.thunder"),
            slider("weather.temperature", -20.0, 40.0, CELSIUS),
            slider("weather.dry_time", 10.0, 600.0, Unit::SECONDS),
            share("weather.volume"),
            slider("wind.strength", 0.0, 1.0, WIND),
            slider("wind.direction", 0.0, 360.0, Unit::DEGREES),
            share("wind.gusts"),
            slider("fog.density", 0.0, 0.08, Unit::NONE),
            slider("fog.height", -5.0, 40.0, Unit::METRES),
            slider("fog.falloff", 0.0, 1.0, Unit::NONE),
            slider("fog.anisotropy", -1.0, 1.0, Unit::NONE),
            slider("fog.shafts", 0.0, 2.0, Unit::TIMES),
            slider("sky.intensity", 0.0, 3.0, Unit::TIMES),
            slider("sky.sun_intensity", 0.0, 130_000.0, LUX),
            slider("gi.intensity", 0.0, 3.0, Unit::TIMES),
            slider("gi.ambient_intensity", 0.0, 20_000.0, LUX),
            slider("exposure.ev100", -4.0, 18.0, EV),
            slider("exposure.bias", -4.0, 4.0, EV),
            slider("exposure.speed_up", 0.0, 10.0, Unit::NONE),
            slider("exposure.speed_down", 0.0, 10.0, Unit::NONE),
            slider("exposure.histogram_clip", 0.0, 0.4, Unit::PERCENT),
            share("bloom.intensity"),
            slider("bloom.threshold", 0.0, 4.0, Unit::NONE),
            slider("grading.white_temperature", 2_500.0, 12_000.0, KELVIN),
            slider("grading.white_tint", -1.0, 1.0, Unit::NONE),
            slider("grading.saturation", 0.0, 2.0, Unit::PERCENT),
            slider("grading.contrast", 0.5, 1.6, Unit::PERCENT),
            share("grading.lut_intensity"),
            share("grading.storm_response"),
            only("lod_distance", Unit::METRES),
            only("ray_distance", Unit::METRES),
            share("foliage_amount"),
        ],
    ),
    (
        "EnvironmentVolume3D",
        &[slider("blend", 0.0, 50.0, Unit::METRES), share("intensity")],
    ),
    (
        "FogVolume3D",
        &[
            only("size", Unit::METRES),
            slider("density", 0.0, 0.5, Unit::NONE),
            share("edge_fade"),
        ],
    ),
    (
        "Hair3D",
        hair!("fringe", "crown", "sides", "nape", "tail"),
    ),
    ("Garment3D", &[slider("denier", 0.0, 120.0, Unit::NONE), share("wear")]),
    (
        "Terrain3D",
        &[
            only("size", Unit::METRES),
            only("center", Unit::METRES),
            share("sharpness"),
            slider("cell", 0.25, 4.0, Unit::METRES),
        ],
    ),
    (
        "TerrainLayer3D",
        &[
            slider("roughness", 0.0, 1.0, Unit::NONE),
            slider("normal_strength", 0.0, 2.0, Unit::NONE),
            slider("tile_size", 0.25, 20.0, Unit::METRES),
            slider("height", 0.0, 2.0, Unit::NONE),
            share("variation"),
            slider("slope_min", 0.0, 90.0, Unit::DEGREES),
            only("altitude_min", Unit::METRES),
            only("altitude_max", Unit::METRES),
        ],
    ),
    (
        "PlantField3D",
        &[
            only("size", Unit::METRES),
            slider("spacing", 0.1, 4.0, Unit::METRES),
            slider("slope_limit", 0.0, 90.0, Unit::DEGREES),
            share("density"),
            slider("blades", 0.0, 3_000.0, A_SQUARE_METRE),
            share("leaf_share"),
            slider("blade_height", 0.05, 2.0, Unit::CENTIMETRES),
            slider("blade_width", 0.002, 0.05, Unit::MILLIMETRES),
            slider("full_density_distance", 1.0, 50.0, Unit::METRES),
            slider("draw_distance", 10.0, 300.0, Unit::METRES),
            share("ground_color"),
            slider("patch_size", 0.0, 30.0, Unit::METRES),
            share("patch_height"),
            share("patch_color"),
        ],
    ),
    (
        "PlantKind3D",
        &[
            share("density"),
            slider("spacing", 0.1, 20.0, Unit::METRES),
            share("weight"),
            slider("scale", 0.1, 4.0, Unit::TIMES),
            share("scale_spread"),
            slider("slope_limit", 0.0, 90.0, Unit::DEGREES),
            slider("slope_min", 0.0, 90.0, Unit::DEGREES),
            slider("random_tilt", 0.0, 45.0, Unit::DEGREES),
            slider("ground_offset", -1.0, 1.0, Unit::CENTIMETRES),
            slider("patch_size", 0.0, 50.0, Unit::METRES),
            share("patch_cover"),
            slider("draw_distance", 10.0, 500.0, Unit::METRES),
        ],
    ),
    ("Streaming3D", &[slider("distance", 0.0, 2_000.0, Unit::METRES)]),
    (
        "Landscape3D",
        &[
            slider("size", 256.0, 16_384.0, Unit::METRES),
            slider("tree_density", 0.0, 1_000.0, A_HECTARE),
            slider("bush_density", 0.0, 500.0, A_HECTARE),
        ],
    ),
    ("GroundCover3D", &[share("moisture")]),
    ("Path3D", &[slider("width", 0.2, 30.0, Unit::METRES)]),
    (
        "Growth3D",
        &[
            share("plant_density"),
            slider("plant_scale", 0.1, 4.0, Unit::TIMES),
            share("amount"),
            slider("max_height", 0.0, 20.0, Unit::METRES),
            share("joints"),
            share("top_faces"),
            share("damp_side"),
            slider("patch_size", 0.0, 5.0, Unit::METRES),
            slider("length", 0.0, 20.0, Unit::METRES),
            slider("draw_distance", 5.0, 200.0, Unit::METRES),
        ],
    ),
    (
        "Scatter3D",
        &[
            slider("count", 0.0, 500.0, Unit::NONE),
            slider("min_distance", -5.0, 30.0, Unit::METRES),
            slider("max_distance", 0.0, 50.0, Unit::METRES),
            slider("spacing", 0.0, 10.0, Unit::METRES),
            share("clumping"),
            slider("scale", 0.1, 4.0, Unit::TIMES),
            share("scale_spread"),
            slider("random_rotation", 0.0, 360.0, Unit::DEGREES),
            slider("random_tilt", 0.0, 45.0, Unit::DEGREES),
            share("follow_slope"),
            slider("slope_limit", 0.0, 90.0, Unit::DEGREES),
            slider("ground_offset", -1.0, 1.0, Unit::CENTIMETRES),
            slider("max_water_depth", 0.0, 3.0, Unit::METRES),
        ],
    ),
    (
        "Road3D",
        &[
            slider("shoulder", 0.0, 10.0, Unit::METRES),
            slider("slope_limit", 1.0, 45.0, Unit::DEGREES),
            only("surface_length", Unit::METRES),
            only("corner_radius", Unit::METRES),
        ],
    ),
    ("TerrainHole3D", &[only("size", Unit::METRES)]),
    (
        "PathMesh3D",
        &[
            slider("edge_distance", 0.0, 5.0, Unit::METRES),
            slider("spacing", 0.0, 30.0, Unit::METRES),
            slider("ground_offset", -1.0, 1.0, Unit::CENTIMETRES),
        ],
    ),
    (
        "Tube3D",
        &[
            slider("radius", 0.005, 0.5, Unit::CENTIMETRES),
            slider("sag", 0.0, 0.3, Unit::PERCENT),
            slider("count", 1.0, 8.0, Unit::NONE),
            slider("spacing", 0.0, 2.0, Unit::METRES),
            slider("height", 0.0, 20.0, Unit::METRES),
            slider("bend_radius", 0.0, 2.0, Unit::METRES),
            slider("sides", 3.0, 32.0, Unit::NONE),
        ],
    ),
    (
        "FloorPlan3D",
        &[
            slider("height", 2.0, 6.0, Unit::METRES),
            slider("thickness", 0.05, 1.0, Unit::CENTIMETRES),
            slider("floors", 1.0, 10.0, Unit::NONE),
            slider("roof_pitch", 5.0, 70.0, Unit::DEGREES),
            slider("roof_overhang", 0.0, 2.0, Unit::METRES),
            slider("roof_thickness", 0.01, 0.6, Unit::CENTIMETRES),
        ],
    ),
    (
        "Opening3D",
        &[slider("along", 0.0, 20.0, Unit::METRES), only("size", Unit::METRES), slider("sill", 0.0, 3.0, Unit::METRES)],
    ),
    ("KitPiece3D", &[only("size", Unit::METRES)]),
    (
        "River3D",
        &[
            slider("depth", 0.1, 5.0, Unit::METRES),
            slider("speed", 0.0, 6.0, Unit::METRES_A_SECOND),
            slider("turbulence", 0.0, 3.0, Unit::TIMES),
            slider("rise", 0.0, 3.0, Unit::METRES),
            slider("visibility", 0.1, 20.0, Unit::METRES),
            share("foam"),
            slider("bank_width", 0.0, 10.0, Unit::METRES),
        ],
    ),
    (
        "Water3D",
        &[
            only("size", Unit::METRES),
            slider("waves", 0.0, 3.0, Unit::TIMES),
            slider("visibility", 0.1, 30.0, Unit::METRES),
            share("foam"),
        ],
    ),
    (
        "ParticleEmitter3D",
        &[
            slider("rate", 0.0, 1_000.0, A_SECOND),
            slider("duration", 0.0, 30.0, Unit::SECONDS),
            slider("lifetime", 0.1, 20.0, Unit::SECONDS),
            share("lifetime_spread"),
            only("size", Unit::METRES),
            slider("spread", 0.0, 360.0, Unit::DEGREES),
            slider("speed", 0.0, 30.0, Unit::METRES_A_SECOND),
            share("speed_spread"),
            only("gravity", ACCELERATION),
            slider("drag", 0.0, 5.0, Unit::NONE),
            share("wind"),
            slider("turbulence", 0.0, 10.0, Unit::METRES_A_SECOND),
            slider("turbulence_size", 0.1, 10.0, Unit::METRES),
            slider("start_size", 0.0, 5.0, Unit::METRES),
            slider("end_size", 0.0, 5.0, Unit::METRES),
            share("size_spread"),
            slider("stretch", 0.0, 0.5, Unit::SECONDS),
            slider("max_spin_speed", 0.0, 720.0, DEGREES_A_SECOND),
            share("fade_in"),
            share("fade_out"),
            share("lit"),
            slider("softness", 0.0, 2.0, Unit::METRES),
            share("bounce"),
        ],
    ),
    (
        "RigidBody3D",
        &[
            only("mass", Unit::KILOGRAMS),
            share("hollow"),
            only("velocity", Unit::METRES_A_SECOND),
            only("angular_velocity", RADIANS_A_SECOND),
            slider("friction", 0.0, 2.0, Unit::NONE),
            slider("restitution", 0.0, 1.0, Unit::NONE),
            slider("linear_damping", 0.0, 10.0, Unit::NONE),
            slider("angular_damping", 0.0, 10.0, Unit::NONE),
            slider("gravity_scale", -1.0, 3.0, Unit::TIMES),
            share("wind"),
        ],
    ),
    (
        "Collider3D",
        &[
            only("size", Unit::METRES),
            slider("radius", 0.05, 5.0, Unit::METRES),
            slider("height", 0.1, 10.0, Unit::METRES),
            only("offset", Unit::METRES),
        ],
    ),
    (
        "CharacterBody3D",
        &[
            slider("slope_limit", 0.0, 89.0, Unit::DEGREES),
            slider("step_height", 0.0, 1.0, Unit::CENTIMETRES),
            slider("snap_distance", 0.0, 1.0, Unit::CENTIMETRES),
            slider("skin_width", 0.005, 0.1, Unit::CENTIMETRES),
            slider("push_force", 0.0, 3_000.0, NEWTONS),
            only("velocity", Unit::METRES_A_SECOND),
        ],
    ),
    (
        "SpringArm3D",
        &[
            slider("length", 0.0, 15.0, Unit::METRES),
            slider("radius", 0.0, 1.0, Unit::METRES),
            slider("return_speed", 0.5, 30.0, Unit::METRES_A_SECOND),
        ],
    ),
    // The ends of what a joint allows are degrees for a hinge and metres for a slider, so they have no unit here.
    ("Joint3D", &[only("anchor", Unit::METRES)]),
    (
        "FootPlacement3D",
        &[
            slider("max_offset", 0.0, 1.0, Unit::CENTIMETRES),
            slider("speed", 1.0, 30.0, Unit::NONE),
            share("slope_weight"),
        ],
    ),
    (
        "SoftMotion3D",
        soft_motion!("chest", "belly", "buttocks", "thighs", "calves", "arms", "cheeks", "neck"),
    ),
    (
        "Locomotion3D",
        &[
            slider("walk_speed", 0.5, 5.0, Unit::METRES_A_SECOND),
            slider("run_speed", 1.0, 12.0, Unit::METRES_A_SECOND),
            slider("acceleration", 1.0, 50.0, ACCELERATION),
            slider("turn_speed", 0.0, 1_080.0, DEGREES_A_SECOND),
            share("balance"),
        ],
    ),
    (
        "NavMesh3D",
        &[
            only("size", Unit::METRES),
            slider("radius", 0.1, 2.0, Unit::METRES),
            slider("height", 0.5, 4.0, Unit::METRES),
            slider("step_height", 0.0, 1.0, Unit::CENTIMETRES),
            slider("slope_limit", 0.0, 80.0, Unit::DEGREES),
            slider("wade_depth", 0.0, 2.0, Unit::METRES),
        ],
    ),
    (
        "NavMeshAgent3D",
        &[
            slider("speed", 0.0, 15.0, Unit::METRES_A_SECOND),
            slider("acceleration", 1.0, 50.0, ACCELERATION),
            slider("turn_speed", 0.0, 1_080.0, DEGREES_A_SECOND),
        ],
    ),
    (
        "Ragdoll3D",
        &[
            slider("fade", 0.0, 3.0, Unit::SECONDS),
            slider("mass", 10.0, 200.0, Unit::KILOGRAMS),
            share("motor_strength"),
            share("settle_strength"),
            slider("settle_time", 0.0, 3.0, Unit::SECONDS),
            share("brace_strength"),
            share("buckle_strength"),
            slider("damping", 0.0, 20.0, Unit::NONE),
            slider("max_angular_velocity", 0.0, 30.0, RADIANS_A_SECOND),
            slider("friction", 0.0, 2.0, Unit::NONE),
        ],
    ),
    (
        "Footsteps3D",
        &[
            share("volume"),
            slider("full_speed", 1.0, 15.0, Unit::METRES_A_SECOND),
            slider("variation", 0.0, 0.5, Unit::PERCENT),
            slider("stride", 0.5, 2.0, Unit::TIMES),
            slider("landing", 0.0, 3.0, Unit::TIMES),
            slider("max_distance", 5.0, 100.0, Unit::METRES),
        ],
    ),
];

/// How far a slider for `field` of `component` goes, if it makes sense for it, and what its number counts. Both are named as in
/// a document, one in a group has its whole name, `fog.density`.
pub fn field_measure(component: &str, field: &str) -> Option<(Option<[f64; 2]>, Unit)> {
    let (_, fields) = MEASURES.iter().find(|(known, _)| *known == component)?;
    fields
        .iter()
        .find(|(name, ..)| *name == field)
        .map(|(_, range, unit)| (*range, *unit))
}

#[cfg(test)]
mod tests {
    use super::super::field_help;
    use super::*;
    use crate::assets2d::{PropertyKind, Registry, SpawnContext, SpawnReport};
    use crate::hidl::Value;
    use crate::scene::{Spatial, Transform3D, World};

    /// The fields of a component with what the engine takes when a file leaves them out.
    fn fields(registry: &Registry, component: &str) -> Vec<(&'static str, PropertyKind, Value)> {
        let mut world = World::new();
        let id = world.spawn("");
        world.set_spatial(id, Spatial::D3(Transform3D::default()));
        let (mut ctx, mut report) = (SpawnContext::new(None), SpawnReport::default());
        registry.add_component(&mut world, id, &mut ctx, component, &vec![], &mut report);
        let values = registry
            .read_component(&world, id, component)
            .unwrap_or_default();
        let value = |name: &str| {
            values
                .iter()
                .find(|(known, _)| known == name)
                .map(|(_, value)| value.clone())
        };
        let kinds = registry.properties(component).unwrap_or_default();
        kinds
            .into_iter()
            .filter_map(|property| Some((property.name, property.kind, value(property.name)?)))
            .collect()
    }

    const NUMBERS: [PropertyKind; 5] = [
        PropertyKind::Float,
        PropertyKind::Angle,
        PropertyKind::Int,
        PropertyKind::MaybeFloat,
        PropertyKind::MaybeInt,
    ];
    const SEVERAL: [PropertyKind; 4] = [
        PropertyKind::Vec2,
        PropertyKind::Vec3,
        PropertyKind::Vec4,
        PropertyKind::Euler,
    ];

    #[test]
    fn every_slider_is_that_of_a_number_the_engine_has() {
        let registry = Registry::standard();
        for (component, measures) in MEASURES {
            let known = fields(&registry, component);
            for (name, range, unit) in *measures {
                let field = known.iter().find(|(known, ..)| known == name);
                let Some((_, kind, value)) = field else {
                    panic!("{component} has no {name}")
                };
                let Some([from, to]) = range else {
                    assert!(
                        NUMBERS.contains(kind) || SEVERAL.contains(kind),
                        "{component}.{name}"
                    );
                    // Several numbers are typed as one text, which nobody converts.
                    assert!(unit.is_plain(), "{component}.{name}");
                    continue;
                };
                assert!(NUMBERS.contains(kind) && from < to, "{component}.{name}");
                // One that the engine leaves open has no place on a slider until it is set.
                let plain = match value {
                    Value::Number(number) | Value::Measure(number, _) => *number,
                    _ => continue,
                };
                assert!(
                    (*from..=*to).contains(&plain),
                    "{component}.{name} is {plain} by itself"
                );
            }
        }
    }

    #[test]
    fn a_field_whose_help_names_a_measure_has_it() {
        // So that a new field doesn't come as a bare number.
        let begins = [
            "Metres",
            "Seconds",
            "Degrees",
            "Kilograms",
            "Newtons",
            "Hours",
            "Millimetres",
        ];
        let inside = [
            "in metres",
            "in degrees",
            "in lux",
            "in candela",
            "in kelvin",
            "from 0 to 1",
        ];
        let registry = Registry::standard();
        let names = registry
            .components()
            .into_iter()
            .map(|component| component.short_name);
        let mut bare = Vec::new();
        for component in names.filter(|name| name.ends_with("3D")) {
            for property in registry.properties(&component).unwrap_or_default() {
                let is_number =
                    NUMBERS.contains(&property.kind) || SEVERAL[..2].contains(&property.kind);
                let help = field_help(&component, property.name).unwrap_or_default();
                let names_one = begins.iter().any(|word| help.starts_with(word))
                    || inside.iter().any(|words| help.contains(words));
                // The limits of a joint are degrees for a hinge and metres for a slider, so they have no unit of their own.
                let has_two = component == "Joint3D" && help.contains("in degrees") && help.contains("in metres");
                if is_number && names_one && !has_two && field_measure(&component, property.name).is_none() {
                    bare.push(format!("{component}.{}", property.name));
                }
            }
        }
        assert!(bare.is_empty(), "{bare:#?}");
    }

    #[test]
    fn the_wind_blows_as_fast_as_it_is_said_to() {
        let strongest = crate::render3d::wind::Wind::new(1.0, 0.0, 0.0)
            .speed()
            .length();
        assert!((f64::from(strongest) - GALE).abs() < 1e-3, "{strongest}");
    }
}
