//! The WGSL text of every module. A pass names the modules it is made of in its [`PassDesc`](crate::pass::PassDesc),
//! in the order they are joined, and `common.wgsl` always comes first.

/// Goes in front of everything else in a module with task or mesh shaders.
pub const ENABLE_MESH_SHADER: &str = "enable wgpu_mesh_shader;\n";

/// Joins modules into one source, each as [`trial`](crate::trial) wants it.
pub fn compose(modules: &[&str]) -> String {
    let mut out = String::with_capacity(modules.iter().map(|m| m.len() + 1).sum());
    for module in modules {
        out.push_str(&crate::trial::text(module));
        out.push('\n');
    }
    out
}

pub const COMMON: &str = include_str!("wgsl/common.wgsl");
pub const TYPES: &str = include_str!("wgsl/types.wgsl");
/// Goes in front of `CULL` and of `BRICK`.
pub const DETAIL: &str = include_str!("wgsl/detail.wgsl");
pub const CULL: &str = include_str!("wgsl/cull.wgsl");
pub const ARGS: &str = include_str!("wgsl/args.wgsl");
pub const HZB: &str = include_str!("wgsl/hzb.wgsl");
pub const GEOMETRY: &str = concat!(include_str!("wgsl/geometry.wgsl"), "\n", include_str!("wgsl/shape_keys.wgsl"));
/// The clouds and their shadows. Goes into modules with the light of the sun that have a `view`.
pub const CLOUDS: &str = include_str!("wgsl/clouds.wgsl");
/// The wind over the land. Goes in front of `WIND`.
pub const GUSTS: &str = include_str!("wgsl/gusts.wgsl");
/// Goes with every module that decodes vertices for a camera, which has to have a `view`.
pub const WIND: &str = include_str!("wgsl/wind.wgsl");
pub const MESH: &str = include_str!("wgsl/mesh.wgsl");
pub const RASTER: &str = include_str!("wgsl/raster.wgsl");
pub const RESOLVE: &str = include_str!("wgsl/resolve.wgsl");
pub const MATERIALS: &str = include_str!("wgsl/materials.wgsl");
pub const CLASSIFY: &str = include_str!("wgsl/classify.wgsl");
/// Goes after `RESOLVE`.
pub const MOVES: &str = include_str!("wgsl/moves.wgsl");
pub const CLASSIFY_MOVES: &str = include_str!("wgsl/classify_moves.wgsl");
pub const PROTOTYPE: &str = include_str!("wgsl/prototype.wgsl");
pub const SHADE: &str = include_str!("wgsl/shade.wgsl");
/// Goes after `SHADE`. One of the two, see [`material`](crate::material).
pub const DRY: &str = include_str!("wgsl/dry.wgsl");
pub const WET: &str = include_str!("wgsl/wet.wgsl");
/// These go in front of `WET`, in this order.
pub const COVER: &str = include_str!("wgsl/cover.wgsl");
pub const DROPS: &str = include_str!("wgsl/drops.wgsl");
pub const PUDDLES: &str = include_str!("wgsl/puddles.wgsl");
/// Goes in front of `KERNELS`.
pub const GROWTH: &str = include_str!("wgsl/growth.wgsl");
/// Goes after `DRY` or `WET`.
pub const KERNELS: &str = include_str!("wgsl/kernels.wgsl");
pub const DRIFT: &str = include_str!("wgsl/drift.wgsl");
pub const GROUND: &str = include_str!("wgsl/ground.wgsl");
pub const SOFTWARE: &str = include_str!("wgsl/software.wgsl");
pub const BRICK_SHAPE: &str = include_str!("wgsl/brick_shape.wgsl");
pub const BRICK: &str = include_str!("wgsl/brick.wgsl");
pub const SOFTWARE64: &str = include_str!("wgsl/software64.wgsl");
pub const SOFTWARE64_TEXTURE: &str = include_str!("wgsl/software64_texture.wgsl");
pub const SOFTWARE32: &str = include_str!("wgsl/software32.wgsl");
pub const MERGE: &str = include_str!("wgsl/merge.wgsl");
pub const LIGHTS: &str = include_str!("wgsl/lights.wgsl");
pub const LIGHTING: &str = include_str!("wgsl/lighting.wgsl");
/// Goes in front of `SKY`.
pub const BOLT: &str = include_str!("sky/bolt.wgsl");
pub const SKY: &str = include_str!("wgsl/sky.wgsl");
pub const SHADOW: &str = include_str!("wgsl/shadow.wgsl");
pub const GTAO: &str = include_str!("wgsl/gtao.wgsl");
pub const TAA: &str = include_str!("wgsl/taa.wgsl");
pub const BLOOM: &str = include_str!("wgsl/bloom.wgsl");
pub const EXPOSURE: &str = include_str!("wgsl/exposure.wgsl");
pub const TONE_MAP: &str = include_str!("wgsl/tone_map.wgsl");
pub const VOLUMES: &str = include_str!("wgsl/volumes.wgsl");
pub const KEPT: &str = include_str!("wgsl/kept.wgsl");
pub const GI: &str = include_str!("wgsl/gi.wgsl");
pub const REFLECT: &str = include_str!("wgsl/reflect.wgsl");
/// Goes after `LIGHTING`.
pub const CLEAR: &str = include_str!("wgsl/clear.wgsl");
pub const GLASS: &str = include_str!("wgsl/glass.wgsl");
pub const FOG: &str = include_str!("wgsl/fog.wgsl");
pub const FOG_LOOK: &str = include_str!("wgsl/fog_look.wgsl");
pub const DEBUG: &str = include_str!("wgsl/debug.wgsl");
