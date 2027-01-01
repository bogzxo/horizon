//! Specular continuation for the screen tracer. Shares the TLAS and hit data
//! with diffuse rays. A short spatial resolve separates mirrors from rough lobes.
use super::*;
use crate::{
    inputs::Input,
    rays::{HitTable, RayWorld},
};
use horizon_gpu::{BindGroup, BindGroupLayout, ComputePipeline, RayScene};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Lighting {
    sun: [f32; 3],
    reach: f32,
    sunlight: [f32; 3],
    count: u32,
    ambient: [f32; 3],
    neural: u32,
}

const MAPS: [horizon_gpu::BindGroupLayoutEntry; 14] = crate::material::textures::map_bindings(C);
pub(super) const PASS: PassDesc = PassDesc {
    entry: "cs_reflect",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 5,
    shader: &[
        "enable wgpu_ray_query;\n",
        COMMON,
        crate::shaders::TYPES,
        TRACE,
        LOOKUP,
        REFLECT,
        include_str!("hardware.wgsl"),
    ],
    groups: &[
        REFLECTED_GROUP,
        &[
            horizon_gpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: C,
                ty: horizon_gpu::BindingType::AccelerationStructure { vertex_return: false },
                count: None,
            },
            uniform::<Lighting>(1, C),
            storage(2, C),
            storage(3, C),
            storage(4, C),
            storage(5, C),
            storage(6, C),
            storage_texture(7, C, StorageTextureAccess::WriteOnly, HDR_FORMAT),
            storage_texture(8, C, StorageTextureAccess::WriteOnly, horizon_gpu::TextureFormat::R32Float),
        ],
        &[MAPS[0], MAPS[1], MAPS[2], MAPS[3], MAPS[12], MAPS[13]],
    ],
};

pub(super) const FILTER: PassDesc = PassDesc {
    entry: "resolve_specular",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 0,
    shader: &[COMMON, include_str!("specular.wgsl")],
    groups: &[&[
        uniform::<GpuView>(0, C),
        texture_depth(1, C),
        texture_uint(2, C),
        texture_load(3, C),
        texture_load(4, C),
        texture_load(5, C),
        storage_texture(6, C, StorageTextureAccess::WriteOnly, HDR_FORMAT),
        uniform::<Lighting>(7, C),
    ]],
};

pub(super) struct Program {
    filter: Stage,
    pipeline: ComputePipeline,
    world: BindGroupLayout,
    maps: BindGroupLayout,
}

impl Program {
    fn make(gpu: &Gpu, shared: BindGroupLayout) -> Self {
        let mut layouts = PASS.bind_group_layouts(&gpu.device);
        layouts[0] = shared;
        let pipeline = compile(gpu, &PASS, &layouts);
        let [_, world, maps] = layouts.try_into().expect("reflection pass has three groups");
        let layouts = FILTER.bind_group_layouts(&gpu.device);
        let filter = Stage { pipeline: compile(gpu, &FILTER, &layouts), layout: layouts[0].clone() };
        Self { pipeline, world, maps, filter }
    }
}

pub(super) struct Resources {
    key: [u64; 3],
    pub(super) distance: horizon_gpu::TextureView,
    filter: BindGroup,
    scene: RayScene,
    light: Input,
    group: BindGroup,
    maps: BindGroup,
}

impl Resources {
    fn new(ctx: &FrameContext<'_>, p: &Program, hit: &HitTable, key: [u64; 3]) -> Self {
        let light = Input::of::<Lighting>(ctx.gpu);
        use BindingResource::TextureView;
        let s = &*ctx.scene;
        let t = &*ctx.targets;
        let raw = Target::new(ctx.gpu, "Raw specular rays", t.size, 1, HDR_FORMAT, TextureUsages::STORAGE_BINDING).view;
        let distance = Target::new(
            ctx.gpu,
            "Specular hit distance",
            t.size,
            1,
            horizon_gpu::TextureFormat::R32Float,
            TextureUsages::STORAGE_BINDING,
        )
        .view;
        let filter = bind(
            ctx.gpu,
            "Rough reflection resolve",
            &p.filter.layout,
            &[
                (0, t.uniform.as_entire_binding()),
                (1, TextureView(&t.depth.view)),
                (2, TextureView(&t.gb_normal.view)),
                (3, TextureView(&t.gb_params.view)),
                (4, TextureView(&raw)),
                (5, TextureView(&distance)),
                (6, TextureView(&t.reflections)),
                (7, light.binding()),
            ],
        );
        let group = bind(
            ctx.gpu,
            "Ray reflection scene",
            &p.world,
            &[
                (0, hit.scene.as_binding()),
                (1, light.binding()),
                (2, hit.buffer.as_entire_binding()),
                (3, s.instances.as_entire_binding()),
                (4, s.instance_materials.as_entire_binding()),
                (5, s.materials.as_entire_binding()),
                (6, s.lights.as_entire_binding()),
                (7, TextureView(&raw)),
                (8, TextureView(&distance)),
            ],
        );
        let maps = s.material_maps.reflected_colors(ctx.gpu, &p.maps);
        Self { key, scene: hit.scene.clone(), light, group, maps, filter, distance }
    }

    pub(super) fn dispatch(
        &self,
        program: &Program,
        pass: &mut horizon_gpu::ComputePass<'_>,
        screen: &BindGroup,
        [w, h]: [u32; 2],
    ) {
        pass.set_pipeline(&program.pipeline);
        pass.set_bind_group(0, screen, &[]);
        pass.set_bind_group(1, &self.group, &[]);
        pass.set_bind_group(2, &self.maps, &[]);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        pass.set_pipeline(&program.filter.pipeline);
        pass.set_bind_group(0, &self.filter, &[]);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
    }
}

pub(super) fn prepare<'a>(
    ctx: &mut FrameContext<'_>,
    world: &mut RayWorld,
    program: &'a mut Late<Program>,
    view: &'a mut Option<Resources>,
    screen: &BindGroupLayout,
) -> Option<(&'a Program, &'a Resources)> {
    if !ctx.view.settings.reflections || !ctx.view.settings.rays.reflections || ctx.targets.capture {
        *view = None;
        return None;
    }
    let Some(hit) = world.hits.as_ref() else {
        *view = None;
        return None;
    };
    let layout = screen.clone();
    let Some(p) = program.get(ctx.gpu, move |gpu| Program::make(gpu, layout)) else {
        world.stats.reflection_fallback = Some("Preparing reflection shader");
        return None;
    };
    if !p.pipeline.is_valid() || !p.filter.pipeline.is_valid() {
        world.stats.reflection_fallback = Some("Reflection shader unavailable");
        return None;
    }
    let key = [ctx.scene.generation(), ctx.scene.material_maps.generation(), ctx.targets.generation()];
    if view.as_ref().is_none_or(|v| v.key != key || v.scene != hit.scene) {
        if view.is_none() {
            horizon_core::log_info!("Hardware reflections on {}, view {}", world.stats.backend, ctx.view_index);
        }
        *view = Some(Resources::new(ctx, p, hit, key));
    }
    let resources = view.as_ref()?;
    let env = ctx.seen_environment();
    let light = Lighting {
        sun: (-glam::Vec3::from_array(env.sun_direction).normalize_or_zero()).into(),
        reach: ctx.view.settings.rays.reach(),
        sunlight: env.sun_color,
        count: ctx.scene.lamps.now(ctx.world).len() as u32,
        ambient: env.ambient,
        neural: u32::from(ctx.targets.resolution.guided()),
    };
    ctx.give(&resources.light, bytemuck::bytes_of(&light));
    Some((p, resources))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combined_reflection_shader_validates() {
        for pass in [PASS, FILTER] {
            let source = pass.source();
            let module =
                naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
                .unwrap();
        }
        assert_eq!(PASS.storage_buffers(C), 5);
    }
}
