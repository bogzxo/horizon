//! Lets the light that the views see follow what the probes found. One probe after the other gets new light, and without this
//! each of them would be a visible step.
//!
//! The light on show follows a light in between, which follows what was found. So a change begins gently, and still is over
//! sooner than one that goes a part of the way in each frame: that one is fastest in its first frame, where it shows most.
//!
//! What was found are the parts of shares.rs, and here they are added up as they count in the frame. Without easing the sum is what
//! the views see.

use bytemuck::{Pod, Zeroable};

use super::shares::{Factors, PARTS};
use super::{ADD, EASE, Field, Gi, PASSES};
use crate::pass::PassDesc;
use crate::resources::{Gpu, HDR_FORMAT, Target, uniform_buffer};
use crate::sky::bind;

/// The part of the way to the next light that a frame goes, for both of them. No frame does more than 8.2 % of the whole way.
const STEP: f64 = 0.2;
/// Frames that ease after the last new light. By then less than 1 % of the way is left, which the last one takes at once.
const LAST: u32 = 32;
/// The step for light that comes every so many frames is this through their number. With less it would lag behind more, and with
/// more it would be seen to stop between two of them.
const EVEN: f64 = 3.0;
/// A smaller step is lost in the numbers of the picture, which have eleven bits.
const SLOWEST: f64 = 0.02;

/// How far the light that is shown is behind.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Behind {
    /// Frames that still ease.
    left: u32,
    /// The part of the way in each of them.
    step: f64,
}

impl Behind {
    /// There is new light. `at_once` when nobody has seen the old one.
    pub fn new_light(&mut self, at_once: bool) {
        (self.left, self.step) = (if at_once { 1 } else { LAST }, STEP);
    }
    /// While light never rests, each probe has new light only every so many frames. It comes in over all of them then, or it
    /// would be seen to go in steps.
    pub fn takes(&mut self, frames: u32) {
        self.step = (EVEN / f64::from(frames.max(1))).clamp(SLOWEST, STEP);
        self.left = (f64::from(LAST) * STEP / self.step).ceil() as u32;
    }
    pub fn is_there(self) -> bool {
        self.left == 0
    }
    /// The part of the way for this frame.
    fn step(&mut self) -> Option<f64> {
        let step = if self.left == 1 { 1.0 } else { self.step };
        self.left = self.left.checked_sub(1)?;
        Some(step)
    }
}

/// `Parts` in ease.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuParts {
    factors: [[f32; 4]; PARTS],
    layers: u32,
    pad: [u32; 3],
}

#[derive(Clone)]
pub struct Stage {
    layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::RenderPipeline,
}

impl Stage {
    fn new(gpu: &Gpu, pass: &PassDesc, blend: Option<horizon_gpu::BlendState>) -> Self {
        let layouts = pass.bind_group_layouts(&gpu.device);
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(pass.also[0]),
            source: horizon_gpu::ShaderSource::Wgsl(pass.source().into()),
        });
        let pipeline = gpu.device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(pass.also[0]),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            vertex: horizon_gpu::VertexState {
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(horizon_gpu::FragmentState {
                module: &module,
                entry_point: Some(pass.also[0]),
                compilation_options: Default::default(),
                targets: &[Some(horizon_gpu::ColorTargetState { format: HDR_FORMAT, blend, write_mask: horizon_gpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { layout: layouts.into_iter().next().expect("the pass has a group"), pipeline }
    }

    fn draw(&self, encoder: &mut horizon_gpu::CommandEncoder, group: &horizon_gpu::BindGroup, to: &Target, step: f64) {
        let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some("the light of the probes on show"),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: &to.view,
                depth_slice: None,
                resolve_target: None,
                ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.set_blend_constant(horizon_gpu::Color { r: step, g: step, b: step, a: step });
        pass.draw(0..3, 0..1);
    }
}

pub struct Easing {
    add: Stage,
    /// What each part counts for.
    factors: horizon_gpu::Buffer,
    /// The parts, with the generation of the field.
    parts: Option<(u64, horizon_gpu::BindGroup)>,
    /// Made when light eases for the first time.
    ease: Option<Stage>,
    /// The sum and the light in between.
    groups: Option<(u64, [horizon_gpu::BindGroup; 2])>,
}

/// The one that adds the parts up.
pub fn adding(gpu: &Gpu) -> Stage {
    Stage::new(gpu, &PASSES[ADD], None)
}

impl Easing {
    fn new(gpu: &Gpu, add: &Stage) -> Self {
        let factors = uniform_buffer(gpu, "parts of the light", size_of::<GpuParts>() as u64);
        Self { add: add.clone(), factors, parts: None, ease: None, groups: None }
    }

    /// Adds the parts up. The queue has the factors before this submission, and the next frame has the next ones.
    fn add(&mut self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder, field: &Field, factors: &Factors) {
        let mut now = GpuParts { layers: field.held.layers(), ..GpuParts::zeroed() };
        for part in field.held.all() {
            let [r, g, b] = factors.0[part];
            now.factors[field.held.layer(part)] = [r, g, b, 0.0];
        }
        gpu.queue.write_buffer(&self.factors, 0, bytemuck::bytes_of(&now));
        if self.parts.as_ref().is_none_or(|(made_for, _)| *made_for != field.generation) {
            let entries = [(1, horizon_gpu::BindingResource::TextureView(&field.light.view)), (2, self.factors.as_entire_binding())];
            self.parts = Some((field.generation, bind(gpu, "parts of the light", &self.add.layout, &entries)));
        }
        let Some((_, group)) = &self.parts else { return };
        self.add.draw(encoder, group, field.eased.as_ref().map_or(&field.shown, |[sum, _]| sum), 1.0);
    }

    fn ease(&mut self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder, field: &Field, step: f64) {
        let Some([sum, between]) = &field.eased else { return };
        let mix = horizon_gpu::BlendComponent {
            src_factor: horizon_gpu::BlendFactor::Constant,
            dst_factor: horizon_gpu::BlendFactor::OneMinusConstant,
            operation: horizon_gpu::BlendOperation::Add,
        };
        let stage = self.ease.get_or_insert_with(|| Stage::new(gpu, &PASSES[EASE], Some(horizon_gpu::BlendState { color: mix, alpha: mix })));
        if self.groups.as_ref().is_none_or(|(made_for, _)| *made_for != field.generation) {
            let group = |from: &Target| bind(gpu, "ease", &stage.layout, &[(0, horizon_gpu::BindingResource::TextureView(&from.view))]);
            self.groups = Some((field.generation, [group(sum), group(between)]));
        }
        let Some((_, groups)) = &self.groups else { return };
        for (group, to) in groups.iter().zip([between, &field.shown]) {
            stage.draw(encoder, group, to, step);
        }
    }
}

/// Makes the light that is shown right for this frame. Nothing is done while no probe has new light and no part of it counts for
/// more or less than before.
pub fn ease(gi: &mut Gi, gpu: &Gpu, factors: Factors) {
    let eases = gi.eases;
    let (Some(field), Some(tools)) = (&mut gi.field, gi.tools.made()) else { return };
    let changed = field.added != Some(factors);
    field.steps = field.added.is_some_and(|before| factors.is_step(&before));
    if changed {
        // Whatever follows the sun or a switch is there at once.
        field.behind.new_light(true);
    }
    let Some(step) = field.behind.step() else { return };
    if eases && field.eased.is_none() {
        let size = [field.shown.texture.width(), field.shown.texture.height()];
        let target = |label| Target::new(gpu, label, size, 1, HDR_FORMAT, horizon_gpu::TextureUsages::RENDER_ATTACHMENT);
        field.eased = Some(["sum of the light of the probes", "light of the probes on its way"].map(target));
    }
    field.added = Some(factors);
    let easing = gi.easing.get_or_insert_with(|| Easing::new(gpu, &tools.add));
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    easing.add(gpu, &mut encoder, field, &factors);
    easing.ease(gpu, &mut encoder, field, step);
    gpu.queue.submit([encoder.finish()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_light_comes_in_slowly_and_arrives() {
        let mut behind = Behind::default();
        assert_eq!(behind.step(), None);
        behind.new_light(false);
        let (mut between, mut shown) = (0.0, 0.0);
        let mut steps = vec![];
        while let Some(step) = behind.step() {
            let before: f64 = shown;
            between += (1.0 - between) * step;
            shown += (between - shown) * step;
            steps.push(shown - before);
        }
        assert_eq!(shown, 1.0);
        assert!(steps.iter().all(|&step| step < 0.1), "{steps:?}");
        assert!(steps[LAST as usize - 1] < 0.01, "{steps:?}");
        // Most of it is there in less than half a second.
        assert!(steps[..24].iter().sum::<f64>() > 0.95, "{steps:?}");
        behind.new_light(true);
        assert_eq!((behind.step(), behind.step()), (Some(1.0), None));
    }

    /// The sun of a day that passes, whose light a probe sees only every hundred frames.
    #[test]
    fn light_that_never_rests_comes_in_evenly() {
        let speeds = |evenly: bool| {
            let mut behind = Behind::default();
            let (mut found, mut between, mut shown) = (0.0, 0.0, 0.0);
            let mut speeds = vec![];
            for frame in 0..1000 {
                if frame % 100 == 0 {
                    found = f64::from(frame);
                }
                // Some probe has new light in every frame.
                behind.new_light(false);
                if evenly {
                    behind.takes(100);
                }
                let (step, before) = (behind.step().unwrap(), shown);
                between += (found - between) * step;
                shown += (between - shown) * step;
                speeds.push(shown - before);
            }
            let [low, high] = [f64::min, f64::max].map(|pick| speeds[600..].iter().copied().reduce(pick).unwrap());
            (low, high)
        };
        let ((_, jumps), (low, high)) = (speeds(false), speeds(true));
        assert!(jumps > 7.0, "{jumps}");
        assert!(low > 0.4 && high < 1.6, "{low} to {high}");
    }
}
