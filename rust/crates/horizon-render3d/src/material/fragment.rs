//! Optional standard-material raster resolve. The visibility buffer stays at
//! pixel resolution. Other shader classes keep their compact compute lists.
use super::*;
use crate::sky::bind;
use horizon_gpu as gpu;

const F: ShaderStages = ShaderStages::FRAGMENT;
const GEOMETRY_F: &[BindGroupLayoutEntry] =
    &[storage(0, F), storage(1, F), storage(2, F), storage(3, F), storage(4, F)];
const MATERIAL_F: &[BindGroupLayoutEntry] = &[storage(0, F), storage(1, F), uniform::<CrownTable>(3, F)];
const DRY_GROUPS: &[&[BindGroupLayoutEntry]] =
    &[&[uniform::<GpuView>(0, F), texture_uint(1, F)], GEOMETRY_F, MATERIAL_F, &map_bindings(F)];
const WET_GROUPS_F: &[&[BindGroupLayoutEntry]] =
    &[&[uniform::<GpuView>(0, F), texture_uint(1, F), texture_load(7, F)], GEOMETRY_F, MATERIAL_F, &map_bindings(F)];

pub(super) const fn pass(wet: bool) -> PassDesc {
    PassDesc {
        entry: "vs_material",
        also: &["fs_material"],
        kind: PassKind::Draw,
        max_storage: 7,
        shader: if wet { WET_SHADER } else { SHADE_SHADER },
        groups: if wet { WET_GROUPS_F } else { DRY_GROUPS },
    }
}

struct Shared {
    key: [u64; 2],
    geometry: gpu::BindGroup,
    materials: gpu::BindGroup,
    maps: gpu::BindGroup,
}

pub(super) struct Resolve {
    pipeline: gpu::RenderPipeline,
    layouts: Vec<gpu::BindGroupLayout>,
    shared: Option<Shared>,
    views: Vec<Option<([u64; 2], gpu::BindGroup)>>,
    wet: bool,
}

impl Resolve {
    pub(super) fn new(gpu: &Gpu, wet: bool) -> Self {
        let pass = pass(wet);
        let module = crate::trial::our_module(&gpu.device, pass.module());
        let layouts = pass.bind_group_layouts(&gpu.device);
        let targets = [GB_COLOR_FORMAT, GB_NORMAL_FORMAT, GB_PARAMS_FORMAT, HDR_FORMAT];
        let pipeline = gpu.device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: Some("standard materials"),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            vertex: gpu::VertexState {
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(gpu::FragmentState {
                module: &module,
                entry_point: Some(pass.also[0]),
                compilation_options: Default::default(),
                targets: &targets.map(|format| Some(format.into())),
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { pipeline, layouts, shared: None, views: vec![], wet }
    }

    pub(super) fn record(&mut self, ctx: &mut FrameContext<'_>, crowns: &gpu::Buffer) -> bool {
        let scene = &ctx.scene;
        let key = [scene.generation(), scene.material_maps.generation()];
        if self.shared.as_ref().is_none_or(|old| old.key != key) {
            let buffers =
                [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, &scene.visible_clusters];
            let entries: Vec<_> = (0..).zip(buffers).map(|(i, b)| (i, b.as_entire_binding())).collect();
            self.shared = Some(Shared {
                key,
                geometry: bind(ctx.gpu, "material geometry", &self.layouts[1], &entries),
                materials: bind(
                    ctx.gpu,
                    "material response",
                    &self.layouts[2],
                    &[
                        (0, scene.materials.as_entire_binding()),
                        (1, scene.instance_materials.as_entire_binding()),
                        (3, crowns.as_entire_binding()),
                    ],
                ),
                maps: scene.material_maps.bind_group(ctx.gpu, &self.layouts[3]),
            });
        }
        self.views.resize_with(view_slots(ctx), || None);
        let view = &mut self.views[ctx.view_index];
        let key = [ctx.targets.generation(), scene.generation()];
        if view.as_ref().is_none_or(|(old, _)| *old != key) {
            let [uniform, visibility, ..] = shade_entries(ctx.targets);
            let mut entries = vec![uniform, visibility];
            if self.wet {
                let Some(cover) = scene.cover.view() else { return false };
                entries.push((7, BindingResource::TextureView(cover)));
            }
            *view = Some((key, bind(ctx.gpu, "material view", &self.layouts[0], &entries)));
        }
        let (Some(shared), Some((_, group))) = (&self.shared, view.as_ref()) else { return false };
        // This is the first writer of G-buffer values. The following compute
        // dispatches fill the remaining classes without losing partial tiles.
        let t = &ctx.targets;
        let attachments = [&t.gb_color, &t.gb_normal, &t.gb_params, &t.hdr].map(|target| {
            Some(gpu::RenderPassColorAttachment {
                view: &target.view,
                depth_slice: None,
                resolve_target: None,
                ops: gpu::Operations { load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT), store: gpu::StoreOp::Store },
            })
        });
        let mut pass = ctx.encoder.begin_render_pass(&gpu::RenderPassDescriptor {
            label: Some("standard materials"),
            color_attachments: &attachments,
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        for (slot, group) in (0..).zip([group, &shared.geometry, &shared.materials, &shared.maps]) {
            pass.set_bind_group(slot, group, &[]);
        }
        pass.draw(0..3, 0..1);
        true
    }
}
