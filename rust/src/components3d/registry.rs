//! The 3D components as documents write them. The names of the fields are those of the structs.

use glam::{Vec3, Vec4};

use super::*;
use super::floor_plan::MOST_FLOORS;
use super::tubes::{MOST_BESIDE, SIDES};
use crate::assets2d::layers::{ALL, LayerUse};
use crate::assets2d::props::{describe, number_value, read_float, read_text, read_vec3, read_vec4, vec3_value};
use crate::assets2d::{ComponentType, PropertyKind, Registry};
use crate::blockout3d::pieces::{RegionShape, Spread};
use crate::components2d::ParticleSpace;
use crate::hidl::Value;
use crate::nature::{SurfaceType, Path3D, PathCorners3D, River3D, Water3D, WaterShape3D, Weather};
use crate::physics3d::pose;

macro_rules! fields {
    ($type:expr; $($kind:ident: $($field:ident),+;)*) => {
        $type $($(.$kind(stringify!($field), |c| c.$field, |c, v| c.$field = v))+)*
    };
}

/// As `fields`, for those in a group: `fog.density`.
macro_rules! group {
    ($type:expr, $group:ident; $($kind:ident: $($field:ident),+;)*) => {
        $type $($(.$kind(
            concat!(stringify!($group), ".", stringify!($field)),
            |c| c.$group.$field,
            |c, v| c.$group.$field = v,
        ))+)*
    };
}

/// Adds a field with an enum for its value. The names stand in the order of the cases.
macro_rules! choice {
    ($type:expr, $group:ident.$field:ident: $enum:ident { $($name:literal = $case:ident),+ $(,)? }) => {
        $type.choice(
            concat!(stringify!($group), ".", stringify!($field)),
            &[$($name),+],
            |c| c.$group.$field as usize,
            |c, i| c.$group.$field = [$($enum::$case),+][i],
        )
    };
    ($type:expr, $field:ident: $enum:ident { $($name:literal = $case:ident),+ $(,)? }) => {
        $type.choice(
            stringify!($field),
            &[$($name),+],
            |c| c.$field as usize,
            |c, i| c.$field = [$($enum::$case),+][i],
        )
    };
}

macro_rules! texts {
    ($type:expr; $kind:ident: $($field:ident = $read:expr),+) => {
        $type $(.property(
            stringify!($field),
            PropertyKind::$kind,
            |c| Value::String(c.$field.as_str().to_owned()),
            // Without a copy, because the script host asks in every tick.
            |c, v| matches!(v, Value::String(text) if text == c.$field.as_str()),
            |c, v| read_text(v).map(|text| c.$field = $read(text)),
        ))+
    };
}

/// As `texts`, for those in a group: `maps.normal`.
macro_rules! group_texts {
    ($type:expr, $group:ident; $kind:ident: $($field:ident = $read:expr),+) => {
        $type $(.property(
            concat!(stringify!($group), ".", stringify!($field)),
            PropertyKind::$kind,
            |c| Value::String(c.$group.$field.as_str().to_owned()),
            |c, v| matches!(v, Value::String(text) if text == c.$group.$field.as_str()),
            |c, v| read_text(v).map(|text| c.$group.$field = $read(text)),
        ))+
    };
}

/// A component of this category. It gives its entity a 3D pose, because physics and the renderer pass over
/// an entity without one.
fn component<T: Component + Default>(area: &str, name: &str, category: &str) -> ComponentType<T> {
    ComponentType::new(format!("Horizon.{area}.{name}"), T::default)
        .category(category)
        .attach(|world, id, _| pose::ensure(world, id))
}

/// What something is made of, by the names that all of them have.
fn made_of<T: Component>(of: ComponentType<T>, get: fn(&T) -> SurfaceType, set: fn(&mut T, SurfaceType)) -> ComponentType<T> {
    of.choice("surface", &SurfaceType::NAMES, move |c| get(c) as usize, move |c, at| set(c, SurfaceType::ALL[at]))
}

/// Layers as a list of their numbers, from 1 to 32, or of the names the project gives them. A single number is
/// read as the bits themselves, as in 2D.
fn layers<T: Component>(
    of: ComponentType<T>,
    name: &'static str,
    get: fn(&T) -> u32,
    set: fn(&mut T, u32),
) -> ComponentType<T> {
    let same = move |c: &T, v: &Value| {
        let bits = get(c);
        // As many entries as layers, so none is there twice.
        match v {
            Value::Array(list) if bits != u32::MAX => {
                list.len() == bits.count_ones() as usize && read_layers(v) == Ok(bits)
            }
            Value::String(word) => bits == u32::MAX && word == ALL,
            _ => false,
        }
    };
    of.property(
        name,
        PropertyKind::Array,
        move |c| write_layers(get(c)),
        same,
        move |c, v| read_layers(v).map(|bits| set(c, bits)),
    )
    .layered(name, LayerUse::List)
}

fn write_layers(bits: u32) -> Value {
    if bits == u32::MAX {
        return Value::String(ALL.into());
    }
    Value::Array((1..=32).filter(|n| bits >> (n - 1) & 1 == 1).map(|n| Value::Number(n.into())).collect())
}

/// Names are numbers by now, see [`LayerUse`].
fn read_layer(value: &Value) -> Result<u32, String> {
    match value {
        Value::Number(n) if n.fract() == 0.0 && (1.0..=32.0).contains(n) => Ok(1 << (*n as u32 - 1)),
        Value::Number(n) => Err(format!("layer {n} doesn't exist. Use 1 to 32")),
        _ => Err("a layer must be a number from 1 to 32".into()),
    }
}

fn read_layers(value: &Value) -> Result<u32, String> {
    match value {
        Value::Number(n) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => Ok(*n as u32),
        Value::Number(n) => Err(format!("{n} isn't a valid layer mask (32 bits)")),
        Value::String(word) if word == ALL => Ok(u32::MAX),
        Value::Array(list) => list.iter().try_fold(0, |bits, layer| Ok(bits | read_layer(layer)?)),
        // `(1, 3)` and `[1, 3]` mean the same.
        Value::Vector(list) => {
            list.iter().try_fold(0, |bits, layer| Ok(bits | read_layer(&Value::Number((*layer).into()))?))
        }
        other => read_layer(other),
    }
}

/// Counts of steps and sides are smaller than the numbers of a document.
fn count(n: u32) -> u16 {
    n.min(u16::MAX.into()) as u16
}

fn color4(v: Vec4) -> Color {
    Color::rgba(v.x, v.y, v.z, v.w)
}

pub fn register(registry: &mut Registry) {
    registry
        .register(nanite_mesh())
        .register(animator())
        .register(attachment())
        .register(feet())
        .register(soft_motion())
        .register(ragdoll())
        .register(locomotion())
        .register(breakable())
        .register(cut())
        .register(ruin())
        .register(nav_mesh())
        .register(nav_mesh_agent())
        .register(block())
        .register(material())
        .register(ground())
        .register(ground_edits())
        .register(ground_layer())
        .register(fields!(component::<DirectionalLight3D>("Rendering", "DirectionalLight3D", "Lighting");
            color: color;
            float: illuminance; angle: angular_size;
            bool: cast_shadows;
        ))
        .register(fields!(component::<OmniLight3D>("Rendering", "OmniLight3D", "Lighting");
            color: color;
            float: intensity, range, source_radius;
            bool: cast_shadows;
        ))
        .register(fields!(component::<SpotLight3D>("Rendering", "SpotLight3D", "Lighting");
            color: color;
            float: intensity, range, source_radius; angle: inner_angle, outer_angle;
            bool: cast_shadows;
        ))
        .register_with(environment(), weather())
        .register(probe())
        .register(water())
        .register(path())
        .register(river())
        .register(road())
        .register(hole())
        .register(path_mesh())
        .register(tube())
        .register(floor_plan())
        .register(opening())
        .register(block_mesh())
        .register(kit_piece())
        .register(scatter())
        .register(growth())
        .register(fields!(component::<LightProbeVolume3D>("Rendering", "LightProbeVolume3D", "Lighting");
            vec3: size;
            float: spacing, blend;
            int: priority;
        ))
        .register(texts!(
            fields!(component::<EnvironmentVolume3D>("Rendering", "EnvironmentVolume3D", "Rendering");
                float: blend, intensity;
                int: priority;
            );
            Asset: preset = AssetPath::new
        ))
        .register(plant_field())
        .register(plant_kind())
        .register(particles())
        .register(camera())
        .register(rigid_body())
        .register(joint())
        .register(fields!(component::<CharacterBody3D>("Physics", "CharacterBody3D", "Physics");
            angle: slope_limit; float: step_height, snap_distance, skin_width, push_force;
            bool: inherit_platform;
            vec3: velocity;
        ))
        .register(collider())
        .register(layers(
            fields!(component::<SpringArm3D>("Physics", "SpringArm3D", "Physics");
                float: length, radius, return_speed;
            ),
            "layer",
            |c| c.layer,
            |c, v| c.layer = v,
        ))
        .register(audio_source())
        .register(audio_area())
        .register(fog_volume())
        .register(hair())
        .register(garment())
        .register(fields!(component::<Outfit3D>("Rendering", "Outfit3D", "Rendering"); bool: hide_covered;))
        .register(fields!(component::<Streaming3D>("Rendering", "Streaming3D", "Rendering"); float: distance;))
        .register(texts!(component::<Area3D>("Rendering", "Area3D", "Rendering"); Asset: scene = AssetPath::new))
        .register(landscape())
        .register(tree_stand())
        .register(ground_cover())
        .register(fields!(component::<AudioListener3D>("Audio", "AudioListener3D", "Audio"); bool: active;))
        .register(footsteps())
        .register(step_sound());
}

fn nanite_mesh() -> ComponentType<Mesh3D> {
    let mesh = component::<Mesh3D>("Rendering", "Mesh3D", "Rendering");
    let mesh = texts!(mesh; Asset: asset = AssetPath::new);
    let mesh = choice!(mesh, cast_shadows: CastShadows3D { "on" = On, "off" = Off, "only" = Only });
    let mesh = choice!(mesh, wind: WindKind3D { "none" = None, "grass" = Grass, "bush" = Bush, "tree" = Tree });
    fields!(mesh; bool: visible; float: lod_bias, sway; color: tint;)
}

fn water() -> ComponentType<Water3D> {
    let water = component::<Water3D>("World", "Water3D", "World");
    let water = choice!(water, shape: WaterShape3D { "box" = Box, "disc" = Disc });
    fields!(water; vec3: size; float: waves, visibility, foam; color: color;)
}

fn path() -> ComponentType<Path3D> {
    let path = component::<Path3D>("World", "Path3D", "World");
    let path = list(path, "points", |c| &mut c.points, |c| &c.points, |point| vec3_value(*point), read_vec3);
    let path = list(path, "widths", |c| &mut c.widths, |c| &c.widths, |wide| number_value(*wide), read_float);
    let path = choice!(path, corners: PathCorners3D { "smooth" = Smooth, "sharp" = Sharp });
    fields!(path; float: width; bool: closed;)
}

fn river() -> ComponentType<River3D> {
    let river = component::<River3D>("World", "River3D", "World");
    fields!(river; float: depth, speed, turbulence, rise, visibility, foam, bank_width; color: color; bool: carves_terrain;)
}

fn road() -> ComponentType<Road3D> {
    let road = component::<Road3D>("World", "Road3D", "World");
    let road = fields!(road; float: shoulder, surface_length, corner_radius; bool: shapes_terrain, follows_terrain; angle: slope_limit;);
    let road = texts!(road; Text: terrain_layer = str::to_owned);
    texts!(road; Asset: surface = AssetPath::new, junction_surface = AssetPath::new)
}

fn hole() -> ComponentType<TerrainHole3D> {
    let hole = component::<TerrainHole3D>("World", "TerrainHole3D", "World");
    let hole = choice!(hole, shape: HoleShape3D { "rectangle" = Rectangle, "disc" = Disc });
    fields!(hole; vec2: size;)
}

fn path_mesh() -> ComponentType<PathMesh3D> {
    let mesh = component::<PathMesh3D>("World", "PathMesh3D", "World");
    let mesh = choice!(mesh, side: PathSide3D { "center" = Center, "left" = Left, "right" = Right, "both" = Both });
    let mesh = choice!(mesh, fit: PathMeshFit3D { "repeat" = Repeat, "bend" = Bend });
    let mesh = fields!(mesh; float: edge_distance, spacing, ground_offset; bool: follow_slope, collision;);
    texts!(mesh; Asset: model = AssetPath::new, start_model = AssetPath::new, end_model = AssetPath::new, at_points = AssetPath::new)
}

fn tube() -> ComponentType<Tube3D> {
    let tube = component::<Tube3D>("World", "Tube3D", "World");
    let tube = fields!(tube; float: radius, sag, spacing, height, bend_radius; bool: follows_terrain, collision;)
        .uint("count", |c| c.count, |c, v| c.count = v.clamp(1, MOST_BESIDE))
        .uint("sides", |c| c.sides, |c, v| c.sides = v.clamp(SIDES[0], SIDES[1]));
    texts!(tube; Asset: material = AssetPath::new)
}

fn floor_plan() -> ComponentType<FloorPlan3D> {
    let plan = component::<FloorPlan3D>("World", "FloorPlan3D", "World");
    let write = |wall: &Vec4| Value::Vector(wall.to_array().to_vec());
    let plan = list(plan, "inner_walls", |c| &mut c.inner_walls, |c| &c.inner_walls, write, |v| read_vec4(v).map(Vec4::from_array));
    let plan = choice!(plan, roof: RoofShape3D { "none" = None, "flat" = Flat, "gable" = Gable, "hip" = Hip });
    let plan = fields!(plan; float: height, thickness, roof_overhang, roof_thickness; angle: roof_pitch; bool: collision;)
        .uint("floors", |c| c.floors, |c, v| c.floors = v.clamp(1, MOST_FLOORS));
    texts!(plan; Asset: outer_material = AssetPath::new, inner_material = AssetPath::new, floor_material = AssetPath::new, roof_material = AssetPath::new, roof_trim_material = AssetPath::new)
}

fn opening() -> ComponentType<Opening3D> {
    let opening = component::<Opening3D>("World", "Opening3D", "World");
    let opening = fields!(opening; float: along, sill; vec2: size;)
        .uint("wall", |c| c.wall, |c, v| c.wall = v)
        .uint("floor", |c| c.floor, |c, v| c.floor = v);
    texts!(opening; Asset: model = AssetPath::new)
}

fn block_mesh() -> ComponentType<BlockMesh3D> {
    let block = component::<BlockMesh3D>("World", "BlockMesh3D", "World");
    let text = |text: &String| Value::String(text.clone());
    let read = |value: &Value| read_text(value).map(str::to_owned);
    let block = list(block, "materials", |c| &mut c.materials, |c| &c.materials, text, read);
    texts!(fields!(block; bool: collision;); Asset: mesh = AssetPath::new)
}

fn kit_piece() -> ComponentType<KitPiece3D> {
    let piece = component::<KitPiece3D>("World", "KitPiece3D", "World");
    let text = |text: &String| Value::String(text.clone());
    let read = |value: &Value| read_text(value).map(str::to_owned);
    fields!(list(piece, "sides", |c| &mut c.sides, |c| &c.sides, text, read); vec3: size;)
}

fn scatter() -> ComponentType<Scatter3D> {
    let text = |text: &String| Value::String(text.clone());
    let read = |value: &Value| read_text(value).map(str::to_owned);
    let scatter = component::<Scatter3D>("World", "Scatter3D", "World");
    let scatter = list(scatter, "models", |c| &mut c.models, |c| &c.models, text, read);
    let scatter = list(scatter, "weights", |c| &mut c.weights, |c| &c.weights, |weight| number_value(*weight), read_float);
    let scatter = list(scatter, "area", |c| &mut c.area, |c| &c.area, |disc| vec3_value(*disc), read_vec3);
    let scatter = list(scatter, "avoid", |c| &mut c.avoid, |c| &c.avoid, text, read);
    let scatter = choice!(scatter, shape: ScatterShape3D { "area" = Area, "along" = Along, "around" = Around });
    let scatter = choice!(scatter, side: ScatterSide3D { "both" = Both, "left" = Left, "right" = Right });
    let scatter = choice!(scatter, collision: ScatterCollision3D { "auto" = Auto, "none" = None, "all" = All });
    let scatter = fields!(scatter;
        bool: from_edge;
        float: min_distance, max_distance, spacing, clumping, scale, scale_spread, follow_slope, ground_offset, max_water_depth;
        angle: random_rotation, random_tilt, slope_limit;
    );
    let scatter = scatter.uint("count", |c| c.count, |c, v| c.count = v).uint("seed", |c| c.seed, |c, v| c.seed = v);
    texts!(scatter; Text: target = str::to_owned, placed = str::to_owned)
}

fn growth() -> ComponentType<Growth3D> {
    let text = |text: &String| Value::String(text.clone());
    let read = |value: &Value| read_text(value).map(str::to_owned);
    let growth = texts!(component::<Growth3D>("World", "Growth3D", "World"); Asset: material = AssetPath::new);
    let growth = list(growth, "plants", |c| &mut c.plants, |c| &c.plants, text, read);
    let growth = list(growth, "weights", |c| &mut c.weights, |c| &c.weights, |weight| number_value(*weight), read_float);
    let growth = list(growth, "roots", |c| &mut c.roots, |c| &c.roots, |root| vec3_value(*root), read_vec3);
    let growth = fields!(growth;
        float: plant_density, plant_scale, amount, max_height, joints, top_faces, damp_side, patch_size, length, draw_distance;
        bool: climbs;
    );
    let growth = growth.uint("seed", |c| c.seed, |c, v| c.seed = v);
    texts!(growth; Text: painted = str::to_owned).attach(|world, id, _| {
        pose::ensure(world, id);
        world.resources.get_or_default::<Growths3D>();
    })
}

/// A list of values that are read and written one by one.
fn list<T: Component, V: 'static>(
    of: ComponentType<T>,
    name: &'static str,
    set: fn(&mut T) -> &mut Vec<V>,
    get: fn(&T) -> &Vec<V>,
    write: fn(&V) -> Value,
    read: fn(&Value) -> Result<V, String>,
) -> ComponentType<T> {
    let read_all = move |v: &Value| match v {
        Value::Array(list) => list.iter().map(read).collect::<Result<Vec<V>, String>>(),
        // `(1, 0.5)` and `[1, 0.5]` mean the same.
        Value::Vector(numbers) => numbers.iter().map(|number| read(&Value::Number(f64::from(*number)))).collect(),
        one => Err(format!("expected a list, got {}", describe(one))),
    };
    of.property(
        name,
        PropertyKind::Array,
        move |c| Value::Array(get(c).iter().map(write).collect()),
        // The script host asks in every tick, and a list is short.
        move |c, v| matches!(v, Value::Array(list) if list.len() == get(c).len() && list.iter().zip(get(c)).all(|(v, own)| *v == write(own))),
        move |c, v| read_all(v).map(|list| *set(c) = list),
    )
}

fn attachment() -> ComponentType<BoneAttachment3D> {
    texts!(component::<BoneAttachment3D>("Rendering", "BoneAttachment3D", "Rendering"); Text: bone = str::to_owned)
}

fn animator() -> ComponentType<Animator3D> {
    let animator = component::<Animator3D>("Rendering", "Animator3D", "Rendering");
    let animator = texts!(animator; Text: clip = str::to_owned).bool("loop", |c| c.looping, |c, v| c.looping = v);
    let animator = texts!(fields!(animator; float: speed; bool: playing;); Text: blend = str::to_owned);
    fields!(animator; float: blend_weight; bool: root_motion;)
}

fn feet() -> ComponentType<FootPlacement3D> {
    let feet = component::<FootPlacement3D>("Rendering", "FootPlacement3D", "Rendering");
    let feet = texts!(feet; Text: left = str::to_owned, right = str::to_owned);
    layers(fields!(feet; float: max_offset, speed, slope_weight;), "layer", |c| c.layer, |c, v| c.layer = v)
}

fn soft_motion() -> ComponentType<SoftMotion3D> {
    /// The fields that every part of a body has.
    macro_rules! regions {
        ($type:expr; $($region:ident),+) => {
            $type $(
                .float(concat!(stringify!($region), ".amount"), |c| c.$region.amount, |c, v| c.$region.amount = v)
                .maybe_float(concat!(stringify!($region), ".stiffness"), 0.0, |c| c.$region.stiffness, |c, v| c.$region.stiffness = v)
                .maybe_float(concat!(stringify!($region), ".damping"), 0.0, |c| c.$region.damping, |c, v| c.$region.damping = v)
                .maybe_float(concat!(stringify!($region), ".limit"), 0.0, |c| c.$region.limit, |c, v| c.$region.limit = v)
                .maybe_float(concat!(stringify!($region), ".mass"), 0.0, |c| c.$region.mass, |c, v| c.$region.mass = v)
                .float(concat!(stringify!($region), ".gravity"), |c| c.$region.gravity, |c, v| c.$region.gravity = v)
                .float(concat!(stringify!($region), ".cover"), |c| c.$region.cover, |c, v| c.$region.cover = v)
                .float(concat!(stringify!($region), ".left"), |c| c.$region.left, |c, v| c.$region.left = v)
                .float(concat!(stringify!($region), ".right"), |c| c.$region.right, |c, v| c.$region.right = v)
            )+
        };
    }
    let soft = fields!(component::<SoftMotion3D>("Rendering", "SoftMotion3D", "Rendering");
        float: amount, follow, breathing, breaths, weight_shift, tension;
    );
    let soft = choice!(soft, build: SoftBuild3D {
        "auto" = Auto, "slim" = Slim, "muscular" = Muscular, "heavy" = Heavy, "older" = Older,
    });
    regions!(soft; chest, belly, buttocks, thighs, calves, arms, cheeks, neck)
}

fn block() -> ComponentType<PrototypeBlock3D> {
    let block = component::<PrototypeBlock3D>("Rendering", "PrototypeBlock3D", "Rendering");
    let block = choice!(block, shape: BlockKind3D {
        "box" = Box, "sphere" = Sphere, "cylinder" = Cylinder, "capsule" = Capsule, "wedge" = Wedge,
        "linear_stairs" = LinearStairs, "curved_stairs" = CurvedStairs, "archway" = Archway,
        "doorway_wall" = DoorwayWall, "window_wall" = WindowWall, "hollow_room" = HollowRoom,
        "corridor" = Corridor, "pillar" = Pillar,
    });
    let block = texts!(fields!(block; vec3: size;); Text: material = str::to_owned);
    let block = fields!(block; bool: collision, open_below; float: thickness, radius; angle: angle;)
        .uint("steps", |c| c.steps.into(), |c, v| c.steps = count(v))
        .uint("sides", |c| c.sides.into(), |c, v| c.sides = count(v))
        .vec4("opening", |c| c.opening.to_array(), |c, v| c.opening = v.into())
        .vec4("opening_back", |c| c.opening_back.to_array(), |c, v| c.opening_back = v.into())
        .vec4("opening_left", |c| c.opening_left.to_array(), |c, v| c.opening_left = v.into())
        .vec4("opening_right", |c| c.opening_right.to_array(), |c, v| c.opening_right = v.into())
        .vec4("opening_floor", |c| c.opening_floor.to_array(), |c, v| c.opening_floor = v.into())
        .vec4("opening_ceiling", |c| c.opening_ceiling.to_array(), |c, v| c.opening_ceiling = v.into());
    let block = made_of(block, |c| c.surface, |c, v| c.surface = v);
    choice!(block, csg: BlockCsg3D { "none" = None, "subtract" = Subtract, "union" = Union })
}

/// The order of the fields is that of the bits in [`Material3D::says`].
pub(super) fn material() -> ComponentType<Material3D> {
    let material = texts!(component::<Material3D>("Rendering", "Material3D", "Rendering"); Text: slot = str::to_owned);
    let material = fields!(texts!(material; Asset: material = AssetPath::new); bool: model_maps;);
    let material = made_of(material, |c| c.surface, |c, v| c.surface = v)
        .color("base_color", |c| color4(c.base_color), |c, v| c.base_color = Vec4::new(v.r, v.g, v.b, v.a));
    let material = fields!(material;
        float: metallic, roughness, normal_strength, occlusion;
        vec2: uv_scale;
        float: tile_size, alpha_cutout, translucency;
        bool: two_sided, unlit;
    );
    let material = group_texts!(material, maps; Asset:
        base_color = AssetPath::new, normal = AssetPath::new, roughness = AssetPath::new, metallic = AssetPath::new,
        occlusion = AssetPath::new, height = AssetPath::new, emissive = AssetPath::new, orm = AssetPath::new);
    let material = choice!(material, displacement.mode: Displacement3D { "auto" = Auto, "bump" = Bump, "parallax" = Parallax });
    let material = group!(material, displacement; float: depth;)
        .color("emission.color", |c| color4(c.emission.color.extend(1.0)), |c, v| c.emission.color = Vec3::new(v.r, v.g, v.b));
    let material = group!(material, emission; float: strength;);
    let material = group!(material, coat; float: strength, roughness;);
    let material = group!(material, glass; float: opacity, ior;);
    let material = group_texts!(material, detail; Asset: normal = AssetPath::new, roughness = AssetPath::new);
    let material = group!(material, detail; float: tile_size, strength;);
    let material = group_texts!(material, layer; Asset: material = AssetPath::new, mask = AssetPath::new);
    let material = choice!(material, layer.from: LayerFrom3D { "above" = Above, "below" = Below, "edges" = Edges, "mask" = Mask });
    let material = group!(material, layer; float: amount, sharpness, reach;);
    let material = choice!(material, fabric.weave: Weave3D {
        "none" = None, "plain" = Plain, "twill" = Twill, "satin" = Satin, "knit" = Knit, "rib" = Rib, "net" = Net,
    });
    let material = group!(material, fabric; float: thread, uneven, fuzz, fuzz_tint;);
    let material = group!(material, sheer; float: denier, coverage;);
    let material = group!(material, skin; float: depth, oil;);
    let material = group!(material, brushed; angle: angle; float: strength;);
    let material = group!(material, wear; float: amount, tile_size;);
    let material = list(material, "wear.effects", |c| &mut c.wear.effects, |c| &c.wear.effects, WearEffect3D::write, WearEffect3D::read);
    // 0 is a value here: steel takes in nothing.
    material
        .maybe_float("weather.soaks", -1.0, |c| c.weather.soaks, |c, v| c.weather.soaks = v)
        .noted(|c| c.says, |c, bits| c.says = bits)
        .attach(|world, id, _| {
            pose::ensure(world, id);
            Materials3D::dress(world, id);
        })
}

fn ground() -> ComponentType<Terrain3D> {
    let ground = texts!(component::<Terrain3D>("Rendering", "Terrain3D", "Rendering"); Text: slot = str::to_owned);
    fields!(texts!(ground; Asset: mask = AssetPath::new, heights = AssetPath::new); vec2: size, center; float: sharpness, cell; bool: vertex_colors, base_locked;)
}

fn ground_edits() -> ComponentType<TerrainEditLayer3D> {
    let layer = component::<TerrainEditLayer3D>("Rendering", "TerrainEditLayer3D", "Rendering");
    fields!(texts!(layer; Asset: heights = AssetPath::new); float: strength; bool: locked;)
}

fn ground_layer() -> ComponentType<TerrainLayer3D> {
    let layer = choice!(component::<TerrainLayer3D>("Rendering", "TerrainLayer3D", "Rendering"), paint: GroundPart3D {
        "base" = Base, "red" = Red, "green" = Green, "blue" = Blue,
    });
    let layer =
        layer.color("base_color", |c| color4(c.base_color), |c, v| c.base_color = Vec4::new(v.r, v.g, v.b, v.a));
    let layer = fields!(layer; float: roughness, normal_strength, tile_size, height, variation, altitude_min, altitude_max; angle: slope_min; bool: scatter;);
    let layer = layer.property(
        "variants",
        PropertyKind::Int,
        |c| Value::Number(f64::from(c.variants)),
        |c, v| matches!(v, Value::Number(n) if *n == f64::from(c.variants)),
        |c, v| match v {
            Value::Number(n) if *n == 1.0 || *n == 4.0 => {
                c.variants = *n as u32;
                Ok(())
            }
            _ => Err("must be 1 or 4".into()),
        },
    );
    let layer = made_of(layer, |c| c.surface, |c, v| c.surface = v);
    texts!(layer; Asset:
        base_color_map = AssetPath::new, normal_map = AssetPath::new,
        orm_map = AssetPath::new, height_map = AssetPath::new)
}

fn plant_field() -> ComponentType<PlantField3D> {
    let field = fields!(component::<PlantField3D>("Rendering", "PlantField3D", "Rendering");
        vec3: size;
        float: spacing, density, blades, leaf_share, blade_height, blade_width, full_density_distance, draw_distance, ground_color,
            patch_size, patch_height, patch_color;
        angle: slope_limit;
        color: root_color, tip_color;
    );
    let field = layers(field, "layer", |c| c.layer, |c, v| c.layer = v);
    let field = choice!(field, grows_on: PlantGround3D {
        "any" = Any, "base" = Base, "red" = Red, "green" = Green, "blue" = Blue,
    });
    texts!(field; Text: painted = str::to_owned)
}

fn landscape() -> ComponentType<Landscape3D> {
    let landscape = texts!(component::<Landscape3D>("Rendering", "Landscape3D", "Rendering"); Asset: biome = AssetPath::new, edits = AssetPath::new);
    fields!(landscape; uint: seed; float: size, tree_density, bush_density;)
}

fn tree_stand() -> ComponentType<TreeStand3D> {
    choice!(component::<TreeStand3D>("Rendering", "TreeStand3D", "Rendering"), habitat: StandHabitat3D {
        "mixed" = Mixed, "bank" = Bank, "edge" = Edge, "snag" = Snag,
    })
}

fn ground_cover() -> ComponentType<GroundCover3D> {
    let cover = choice!(component::<GroundCover3D>("Rendering", "GroundCover3D", "Rendering"), kind: CoverKind3D {
        "grass" = Grass, "flower" = Flower, "fern" = Fern, "small_fern" = SmallFern, "scrub" = Scrub, "bush" = Bush,
        "sapling" = Sapling, "roots" = Roots, "debris" = Debris, "branch" = Branch, "deadwood" = Deadwood, "rock" = Rock,
        "gravel" = Gravel, "reed" = Reed, "cattail" = Cattail, "sedge" = Sedge,
    });
    fields!(cover; float: moisture;)
}

fn plant_kind() -> ComponentType<PlantKind3D> {
    let kind = texts!(component::<PlantKind3D>("Rendering", "PlantKind3D", "Rendering"); Asset: asset = AssetPath::new);
    let kind = choice!(kind, wind: WindKind3D { "none" = None, "grass" = Grass, "bush" = Bush, "tree" = Tree });
    let kind = fields!(kind;
        float: density, spacing, weight, scale, scale_spread, ground_offset, draw_distance, patch_size, patch_cover;
        angle: slope_limit, slope_min, random_tilt;
        bool: cast_shadows, scales_with_quality;
    );
    texts!(kind; Text: painted = str::to_owned)
}

fn particles() -> ComponentType<ParticleEmitter3D> {
    let emitter = choice!(component::<ParticleEmitter3D>("Rendering", "ParticleEmitter3D", "Rendering"), shape: ParticleShape3D {
        "point" = Point, "box" = Box, "ball" = Ball, "disc" = Disc,
    });
    let emitter = choice!(emitter, sprite: ParticleLook3D { "dot" = Dot, "smoke" = Smoke, "spark" = Spark, "drop" = Drop });
    let emitter = choice!(emitter, collision: ParticleLands3D {
        "passes" = Passes, "ends" = Ends, "bounces" = Bounces, "stays" = Stays, "splashes" = Splashes,
    });
    let emitter = choice!(emitter, blend_mode: ParticleBlend3D { "alpha" = Alpha, "additive" = Additive });
    let emitter = choice!(emitter, space: ParticleSpace { "world" = World, "local" = Local });
    let emitter = fields!(emitter;
        bool: emitting, prewarm, follows_camera;
        float: rate, duration, lifetime, lifetime_spread, speed, speed_spread, drag, wind, turbulence, turbulence_size, start_size,
            end_size, size_spread, stretch, start_emissive_strength, end_emissive_strength, fade_in, fade_out, lit, softness, bounce;
        angle: spread, max_spin_speed;
        vec3: size, direction, gravity;
        color: start_color, end_color;
        uint: burst_at_start, max_particles, seed;
    );
    texts!(layers(emitter, "layer", |c| c.layer, |c, v| c.layer = v); Asset: asset = AssetPath::new)
}

pub(super) fn environment() -> ComponentType<Environment3D> {
    let world = component::<Environment3D>("Rendering", "Environment3D", "Rendering").property(
        "time_of_day",
        PropertyKind::MaybeFloat,
        |c| c.time_of_day.map_or(Value::Null, number_value),
        |c, v| match v {
            Value::Number(hours) => c.time_of_day == Some(*hours as f32),
            _ => *v == Value::Null && c.time_of_day.is_none(),
        },
        // Whoever adds an hour to it goes past midnight.
        |c, v| {
            let hours = if *v == Value::Null { None } else { Some(read_float(v)?) };
            c.time_of_day = hours.map(|hours| if hours == 24.0 { hours } else { hours.rem_euclid(24.0) });
            Ok(())
        },
    );
    let world = fields!(world; float: day_length;);
    let world = choice!(world, sky.mode: Sky3D { "atmosphere" = Atmosphere, "color" = Color, "none" = None });
    let world = group!(world, sky; color: color; float: intensity; color: sun_color; float: sun_intensity;);
    let world = choice!(world, gi.mode: Gi3D { "auto" = Auto, "off" = Off, "sky" = Sky, "probes" = Probes });
    let world = group!(world, gi; float: intensity; color: ambient_color; float: ambient_intensity;);
    let world = group!(world, fog; float: density, height, falloff, anisotropy, shafts; color: color;);
    let world = choice!(world, exposure.mode: Exposure3D { "auto" = Auto, "manual" = Manual });
    let world = group!(world, exposure; float: ev100, bias, speed_up, speed_down, histogram_clip;);
    let world = group!(world, bloom; float: intensity, threshold;);
    let world = choice!(world, grading.tonemap: ToneMap3D {
        "none" = None, "aces" = Aces, "agx" = Agx, "reinhard" = Reinhard,
    });
    let world = group!(world, grading;
        float: white_temperature, white_tint;
        vec3: lift, gamma, gain;
        float: saturation, contrast, lut_intensity, storm_response;
    )
    .property(
        "grading.lut",
        PropertyKind::Asset,
        |c| Value::String(c.grading.lut.as_str().to_owned()),
        |c, v| matches!(v, Value::String(text) if text == c.grading.lut.as_str()),
        |c, v| read_text(v).map(|text| c.grading.lut = AssetPath::new(text)),
    );
    let world = choice!(world, quality: Quality3D {
        "auto" = Auto, "performance" = Performance, "balanced" = Balanced, "quality" = Quality, "cinematic" = Cinematic,
    });
    let world = choice!(world, shadows: Quality3D {
        "auto" = Auto, "performance" = Performance, "balanced" = Balanced, "quality" = Quality, "cinematic" = Cinematic,
    });
    let world = choice!(world, textures: Quality3D {
        "auto" = Auto, "performance" = Performance, "balanced" = Balanced, "quality" = Quality, "cinematic" = Cinematic,
    });
    let world = choice!(world, foliage: Quality3D {
        "auto" = Auto, "performance" = Performance, "balanced" = Balanced, "quality" = Quality, "cinematic" = Cinematic,
    });
    let world = choice!(world, ambient_occlusion: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    let world = choice!(world, contact_shadows: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    let world = choice!(world, ray_local_shadows: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    let world = choice!(world, ray_occlusion: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    let world = choice!(world, ray_shadows: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    let world = choice!(world, upscaling: Upscaling3D {
        "auto" = Auto, "native" = Native, "dlaa" = Dlaa, "dlss_quality" = DlssQuality, "dlss_balanced" = DlssBalanced,
        "dlss_performance" = DlssPerformance, "dlss_ultra_performance" = DlssUltraPerformance,
        "nis_sharpen" = NisSharpen, "nis_quality" = NisQuality, "nis_performance" = NisPerformance,
        "metalfx_quality" = MetalFxQuality,
        "metalfx_performance" = MetalFxPerformance,
        "metalfx_denoised" = MetalFxDenoised,
        "metalfx_denoised_performance" = MetalFxDenoisedPerformance,
        "metalfx_spatial" = MetalFxSpatial,
        "metalfx_spatial_performance" = MetalFxSpatialPerformance,
    });
    use crate::render3d::{DlssModel as S, RayModel as R};
    // SDK model numbers are sparse and cannot index a dense document choice.
    let world = world.choice(
        "dlss_model", &["auto", "j", "k", "l", "m"],
        |c| match c.dlss_model { S::Automatic => 0, S::J => 1, S::K => 2, S::L => 3, S::M => 4 },
        |c, i| c.dlss_model = [S::Automatic, S::J, S::K, S::L, S::M][i],
    ).choice(
        "ray_model", &["auto", "d", "e", "f"],
        |c| match c.ray_model { R::Automatic => 0, R::D => 1, R::E => 2, R::F => 3 },
        |c, i| c.ray_model = [R::Automatic, R::D, R::E, R::F][i],
    );
    let world = choice!(world, ray_reconstruction: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    let world = choice!(world, ray_reflections: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    let world = choice!(world, rtxgi: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    let world = choice!(world, reflections: Switch3D { "auto" = Auto, "on" = On, "off" = Off });
    fields!(world; float: foliage_amount; bool: antialiasing;)
        .maybe_float("nis_sharpness", -1.0, |c| c.nis_sharpness, |c, v| c.nis_sharpness = v)
        .maybe_float("dynamic_vibrance", -1.0, |c| c.dynamic_vibrance, |c, v| c.dynamic_vibrance = v)
        .maybe_float("saturation_boost", -1.0, |c| c.saturation_boost, |c, v| c.saturation_boost = v)
        .maybe_float("ray_distance", 0.0, |c| c.ray_distance, |c, v| c.ray_distance = v)
        .maybe_uint("ray_geometry_mib", 0, |c| c.ray_geometry_mib, |c, v| c.ray_geometry_mib = v)
        .maybe_uint("ray_cache_mib", 0, |c| c.ray_cache_mib, |c, v| c.ray_cache_mib = v)
        .maybe_uint("ray_history", 0, |c| c.ray_history, |c, v| c.ray_history = v)
        .maybe_float("ray_scene_scale", 0.0, |c| c.ray_scene_scale, |c, v| c.ray_scene_scale = v)
        .maybe_float("lod_error", 0.0, |c| c.lod_error, |c, v| c.lod_error = v)
        .maybe_uint("triangle_budget", 0, |c| c.triangle_budget, |c, v| c.triangle_budget = v)
        .maybe_float("lod_distance", 0.0, |c| c.lod_distance, |c, v| c.lod_distance = v)
}

/// The groups `wind` and `weather` of an [`Environment3D`]. `weather.fog` is the mist that comes and goes with the weather, on top of
/// the haze of `fog.density`.
fn weather() -> ComponentType<Weather> {
    ComponentType::new("Horizon.World.Weather", Weather::default)
        .float("wind.strength", |c| c.wind, |c, v| c.wind = v)
        .angle("wind.direction", |c| c.wind_direction, |c, v| c.wind_direction = v)
        .float("wind.gusts", |c| c.gusts, |c, v| c.gusts = v)
        .float("weather.clouds", |c| c.clouds, |c, v| c.clouds = v)
        .float("weather.rain", |c| c.rain, |c, v| c.rain = v)
        .float("weather.snow", |c| c.snow, |c, v| c.snow = v)
        .float("weather.fog", |c| c.fog, |c, v| c.fog = v)
        .float("weather.thunder", |c| c.thunder, |c, v| c.thunder = v)
        .float("weather.temperature", |c| c.temperature, |c, v| c.temperature = v)
        .float("weather.dry_time", |c| c.dry_time, |c, v| c.dry_time = v)
        .float("weather.volume", |c| c.volume, |c, v| c.volume = v)
}

fn probe() -> ComponentType<ReflectionProbe3D> {
    let probe = component::<ReflectionProbe3D>("Rendering", "ReflectionProbe3D", "Lighting");
    let probe = choice!(probe, refresh: ProbeRefresh3D { "once" = Once, "always" = Always });
    fields!(probe; vec3: size; float: blend; int: priority;)
}

fn fog_volume() -> ComponentType<FogVolume3D> {
    let fog = component::<FogVolume3D>("Rendering", "FogVolume3D", "Rendering");
    let fog = choice!(fog, shape: FogShape3D { "box" = Box, "sphere" = Sphere });
    fields!(fog; vec3: size; float: density, edge_fade; color: color;)
}

fn hair() -> ComponentType<Hair3D> {
    let hair = component::<Hair3D>("Rendering", "Hair3D", "Rendering");
    let hair = texts!(hair; Asset: groom = AssetPath::new);
    let hair = fields!(hair; color: color, tip_color; float: root_darkness, variation, gloss, density, length, thickness, tip_thickness, clumping, wave, wave_length, frizz;);
    let hair = group!(hair, fringe; float: density, length;);
    let hair = group!(hair, crown; float: density, length;);
    let hair = group!(hair, sides; float: density, length;);
    let hair = group!(hair, nape; float: density, length;);
    group!(hair, tail; float: density, length;)
}

fn garment() -> ComponentType<Garment3D> {
    let garment = texts!(component::<Garment3D>("Rendering", "Garment3D", "Rendering"); Asset: garment = AssetPath::new);
    fields!(garment; color: tint; float: denier, wear;)
}

fn camera() -> ComponentType<Camera3D> {
    let camera = choice!(component::<Camera3D>("Rendering", "Camera3D", "Rendering"), projection: CameraProjection3D {
        "perspective" = Perspective, "orthographic" = Orthographic,
    });
    let camera = texts!(camera; Asset: lens_dirt_texture = AssetPath::new);
    fields!(camera;
        angle: fov;
        float: near, height, focus_distance, motion_blur, vignette, chromatic_aberration, lens_dirt_intensity;
        uint: bokeh_blades;
        bool: active;
    )
    .maybe_float("focal_length", 0.0, |c| c.focal_length, |c, v| c.focal_length = v)
    .maybe_float("aperture", 0.0, |c| c.aperture, |c, v| c.aperture = v)
}

fn rigid_body() -> ComponentType<RigidBody3D> {
    let body = choice!(component::<RigidBody3D>("Physics", "RigidBody3D", "Physics"), kind: BodyKind3D {
        "dynamic" = Dynamic, "kinematic" = Kinematic,
    });
    let body = body
        .maybe_float("mass", 0.0, |c| c.mass, |c, v| c.mass = v)
        .maybe_float("friction", f32::NEG_INFINITY, |c| c.friction, |c, v| c.friction = v);
    fields!(body;
        float: hollow, restitution, linear_damping, angular_damping, gravity_scale, wind;
        vec3: velocity, angular_velocity;
        bool: lock_rotation, continuous;
    )
}

fn ragdoll() -> ComponentType<Ragdoll3D> {
    let ragdoll = fields!(component::<Ragdoll3D>("Physics", "Ragdoll3D", "Physics");
        bool: active;
        float: fade, mass, motor_strength, settle_strength, settle_time, brace_strength, buckle_strength, damping, max_angular_velocity, friction;
    );
    let ragdoll = texts!(ragdoll; Text: up_from_back = str::to_owned, up_from_front = str::to_owned);
    let ragdoll = layers(ragdoll, "layer", |c| c.layer, |c, v| c.layer = v);
    layers(ragdoll, "mask", |c| c.mask, |c, v| c.mask = v)
}

fn locomotion() -> ComponentType<Locomotion3D> {
    let locomotion = texts!(component::<Locomotion3D>("Physics", "Locomotion3D", "Physics"); Text:
        idle_clip = str::to_owned, walk_clip = str::to_owned, run_clip = str::to_owned, sprint_clip = str::to_owned,
        walk_back_clip = str::to_owned, step_left_clip = str::to_owned, step_right_clip = str::to_owned,
        crouch_clip = str::to_owned, crouch_walk_clip = str::to_owned, jump_clip = str::to_owned, fall_clip = str::to_owned
    );
    fields!(locomotion; float: walk_speed, run_speed, acceleration; angle: turn_speed; float: balance; bool: can_trip, crouching;)
}

fn breakable() -> ComponentType<Breakable3D> {
    let breakable = texts!(component::<Breakable3D>("Physics", "Breakable3D", "Physics"); Asset: interior = AssetPath::new, baked = AssetPath::new);
    let breakable = choice!(breakable, pattern: Spread { "auto" = Auto, "even" = Even, "point" = Point, "grain" = Grain, "slabs" = Slabs });
    let breakable = list(breakable, "anchored", |c| &mut c.anchored, |c| &c.anchored, |place| vec3_value(*place), read_vec3);
    fields!(breakable; uint: chunks, seed; float: strength, thickness, lifetime; vec3: center; bool: repair;)
}

fn cut() -> ComponentType<Cut3D> {
    let cut = texts!(component::<Cut3D>("Physics", "Cut3D", "Physics"); Asset: interior = AssetPath::new, model = AssetPath::new, baked = AssetPath::new);
    let cut = choice!(cut, shape: RegionShape { "sphere" = Sphere, "box" = Box, "stroke" = Stroke });
    let cut = choice!(cut, removed: CutRemoved3D { "vanish" = Vanish, "rubble" = Rubble });
    let cut = list(cut, "points", |c| &mut c.points, |c| &c.points, |place| vec3_value(*place), read_vec3);
    fields!(cut; uint: chunks, seed; float: jaggedness, thickness, support_width; vec3: center, size, rotation, masonry, masonry_origin;)
}

fn ruin() -> ComponentType<Ruin3D> {
    let ruin = texts!(component::<Ruin3D>("Physics", "Ruin3D", "Physics"); Asset: model = AssetPath::new, baked = AssetPath::new);
    fields!(ruin; uint: seed; float: amount, missing, chips, cracks, lean, rubble, growth;)
}

fn nav_mesh() -> ComponentType<NavMesh3D> {
    let area = fields!(component::<NavMesh3D>("Physics", "NavMesh3D", "Physics");
        vec3: size;
        float: radius, height, step_height, wade_depth;
        angle: slope_limit;
    );
    layers(area, "layer", |c| c.layer, |c, v| c.layer = v)
}

fn nav_mesh_agent() -> ComponentType<NavMeshAgent3D> {
    fields!(component::<NavMeshAgent3D>("Physics", "NavMeshAgent3D", "Physics");
        float: speed, acceleration;
        angle: turn_speed;
        bool: avoidance;
    )
}

fn joint() -> ComponentType<Joint3D> {
    let joint = choice!(component::<Joint3D>("Physics", "Joint3D", "Physics"), kind: JointKind3D {
        "hinge" = Hinge, "ball" = Ball, "slider" = Slider, "fixed" = Fixed,
    });
    let joint = texts!(joint; Text: to = str::to_owned);
    fields!(joint;
        vec3: anchor, axis;
        bool: limited, collision;
        float: min, max, motor_speed, motor_force, spring, damping;
    )
}

fn collider() -> ComponentType<Collider3D> {
    let hull = choice!(component::<Collider3D>("Physics", "Collider3D", "Physics"), shape: ColliderShape3D {
        "box" = Box, "sphere" = Sphere, "capsule" = Capsule, "cylinder" = Cylinder, "convex" = Convex, "mesh" = Mesh,
    });
    let hull = fields!(hull; vec3: size, offset; float: radius, height; bool: sensor, enabled;);
    let hull = layers(hull, "layer", |c| c.layer, |c, v| c.layer = v);
    let hull = layers(hull, "mask", |c| c.mask, |c, v| c.mask = v);
    made_of(hull, |c| c.surface, |c, v| c.surface = v)
}

fn footsteps() -> ComponentType<Footsteps3D> {
    let steps = texts!(component::<Footsteps3D>("Audio", "Footsteps3D", "Audio"); Asset: audio = AssetPath::new);
    let steps = fields!(steps; float: volume, full_speed, variation, stride, landing, max_distance;);
    layers(steps, "layer", |c| c.layer, |c, v| c.layer = v)
}

fn step_sound() -> ComponentType<FootstepSound3D> {
    let sound = texts!(component::<FootstepSound3D>("Audio", "FootstepSound3D", "Audio"); Asset: audio = AssetPath::new);
    /// As for all others, but nothing works it out here.
    static NAMES: [&str; SurfaceType::NAMES.len()] = {
        let mut names = SurfaceType::NAMES;
        names[0] = "any";
        names
    };
    sound.choice("surface", &NAMES, |c| c.surface as usize, |c, at| c.surface = SurfaceType::ALL[at])
}

fn audio_source() -> ComponentType<AudioSource3D> {
    let source = component::<AudioSource3D>("Audio", "AudioSource3D", "Audio")
        .asset("audio", |c: &AudioSource3D| c.clip.as_str(), |c, v| c.clip = AssetPath::new(v))
        // As the 2D component has it.
        .bool("loop", |c| c.looping, |c, v| c.looping = v);
    let source = choice!(source, bus: AudioBus3D { "music" = Music, "effects" = Effects, "interface" = Interface });
    let source = choice!(source, rolloff: AudioRolloff3D { "linear" = Linear, "logarithmic" = Logarithmic });
    fields!(source; float: volume, pitch, min_distance, max_distance, fade_in, occlusion, reverb; angle: cone_angle; bool: spatialize, autoplay;)
}

fn audio_area() -> ComponentType<AudioArea3D> {
    let area = component::<AudioArea3D>("Audio", "AudioArea3D", "Audio")
        .asset("sound", |c: &AudioArea3D| c.sound.as_str(), |c, v| c.sound = AssetPath::new(v))
        .bool("loop", |c| c.looping, |c, v| c.looping = v);
    let area = choice!(area, shape: AudioAreaShape3D { "box" = Box, "sphere" = Sphere });
    let area = choice!(area, bus: AudioBus3D { "music" = Music, "effects" = Effects, "interface" = Interface });
    let area = choice!(area, reverb.preset: AudioReverbPreset3D {
        "off" = Off, "room" = Room, "hall" = Hall, "cave" = Cave, "valley" = Valley,
    });
    let area = fields!(area; vec3: size; float: volume, fade;);
    group!(area, reverb; float: wet, decay;)
}
