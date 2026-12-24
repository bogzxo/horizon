//! Lets the light that the views see follow what the probes found. One probe after the other gets new light, and without this
//! each of them would be a visible step.
//!
//! The light on show follows a light in between, which follows what was found. So a change begins gently, and still is over
//! sooner than one that goes a part of the way in each frame: that one is fastest in its first frame, where it shows most.

use super::{EASE, Field, Gi, PASSES};
use crate::resources::{Gpu, HDR_FORMAT, Target};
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

pub struct Easing {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    /// What was found and the light in between, with the generation of the field.
    groups: Option<(u64, [wgpu::BindGroup; 2])>,
}

impl Easing {
    fn new(gpu: &Gpu) -> Self {
        let pass = &PASSES[EASE];
        let layouts = pass.bind_group_layouts(&gpu.device);
        let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(pass.entry),
            source: wgpu::ShaderSource::Wgsl(pass.source().into()),
        });
        let mix = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::OneMinusConstant,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(pass.entry),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(pass.also[0]),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState { color: mix, alpha: mix }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { layout: layouts.into_iter().next().expect("the pass has a group"), pipeline, groups: None }
    }

    fn draw(&mut self, gpu: &Gpu, field: &Field, step: f64) {
        if self.groups.as_ref().is_none_or(|(made_for, _)| *made_for != field.generation) {
            let group = |from: &Target| bind(gpu, "ease", &self.layout, &[(0, wgpu::BindingResource::TextureView(&from.view))]);
            self.groups = Some((field.generation, [group(&field.light), group(&field.between)]));
        }
        let Some((_, groups)) = &self.groups else { return };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        for (group, to) in groups.iter().zip([&field.between, &field.shown]) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ease the light of the probes"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &to.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.set_blend_constant(wgpu::Color { r: step, g: step, b: step, a: step });
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);
    }
}

/// Takes the light that is shown one frame further.
pub fn ease(gi: &mut Gi, gpu: &Gpu) {
    let Some(field) = &mut gi.field else { return };
    if let Some(step) = field.behind.step() {
        gi.easing.get_or_insert_with(|| Easing::new(gpu)).draw(gpu, field, step);
    }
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
