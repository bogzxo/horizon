//! Lets pixels take turns to follow the rays of reflections, with [`REFLECT_TURNS`](crate::trial::REFLECT_TURNS). turns.wgsl says which of
//! them can go on with what they mirrored before.

use horizon_gpu::{BindingResource, ShaderStages, StorageTextureAccess, TextureFormat, TextureUsages};

use crate::frame::FrameContext;
use crate::inputs::Input;
use crate::pass::*;
use crate::resources::{Gpu, HDR_FORMAT, Target};
use crate::sky::bind;

const C: ShaderStages = ShaderStages::COMPUTE;
const SURFACE_FORMAT: TextureFormat = TextureFormat::R32Uint;

/// Group 1 of the pass.
pub(super) const HISTORY: &[horizon_gpu::BindGroupLayoutEntry] = &[
    uniform::<[u32; 4]>(0, C),
    texture_load(1, C),
    texture_uint(2, C),
    storage_texture(3, C, StorageTextureAccess::WriteOnly, SURFACE_FORMAT),
];

/// What a view keeps for its next frame.
pub(super) struct Turns {
    /// A copy, because the glass uses the image itself later in the frame.
    before: Target,
    inputs: Input,
    /// They write one of two images with the surfaces and read the other.
    groups: [horizon_gpu::BindGroup; 2],
    surfaces: [Target; 2],
    now: usize,
    /// The last frame in which all of it was written.
    last: Option<u32>,
}

impl Turns {
    /// Whether pixels take turns in a view.
    pub fn wanted(ctx: &FrameContext<'_>) -> bool {
        crate::trial::REFLECT_TURNS.on() && matches!(ctx.view.camera.projection, crate::Projection3D::Perspective { .. })
    }

    pub fn new(gpu: &Gpu, layout: &horizon_gpu::BindGroupLayout, size: [u32; 2]) -> Self {
        use BindingResource::TextureView;
        let before = Target::new(gpu, "reflections of a frame", size, 1, HDR_FORMAT, TextureUsages::COPY_DST);
        let surfaces = [0, 1].map(|_| Target::new(gpu, "surfaces of a frame", size, 1, SURFACE_FORMAT, TextureUsages::STORAGE_BINDING));
        let inputs = Input::of::<[u32; 4]>(gpu);
        let groups = [0, 1].map(|now: usize| {
            let entries = [
                (0, inputs.binding()),
                (1, TextureView(&before.view)),
                (2, TextureView(&surfaces[1 - now].view)),
                (3, TextureView(&surfaces[now].view)),
            ];
            bind(gpu, "reflections in turns", layout, &entries)
        });
        Self { before, inputs, groups, surfaces, now: 0, last: None }
    }

    /// Follows the rays. `group` is that of `cs_reflect`.
    pub fn run(&mut self, ctx: &mut FrameContext<'_>, pipeline: &horizon_gpu::ComputePipeline, group: &horizon_gpu::BindGroup, reflections: &horizon_gpu::Texture) {
        self.now ^= 1;
        let follows = self.last.replace(ctx.frame).is_some_and(|last| ctx.frame.wrapping_sub(last) == 1) && !ctx.view.cut;
        let oldest = if ctx.world.moved.is_empty() { crate::trial::REFLECT_TURNS.get() as u32 - 1 } else { 1 };
        ctx.give(&self.inputs, bytemuck::bytes_of(&[u32::from(follows), oldest, 0, 0]));
        ctx.targets.waits.followed = crate::trial::SHOW_TURNS.on().then(|| self.surfaces[self.now].view.clone());
        let [width, height] = ctx.targets.size;
        let pass = ctx.encoder.compute("reflections");
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.set_bind_group(1, &self.groups[self.now], &[]);
        pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
        // It may have smaller levels too, which are the glass's.
        ctx.encoder.copy_texture_to_texture(reflections.as_image_copy(), self.before.texture.as_image_copy(), self.before.texture.size());
    }
}
