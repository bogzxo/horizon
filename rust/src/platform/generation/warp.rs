//! Sample the camera after submitting the expensive scene work, just before
//! composing the UI. Never include the HUD in the reprojected texture.
use super::*;
use crate::scene3d::SceneRenderer3D;
use crate::video::Correction;
use gpu::{LatencyMarker, TextureFormat as Format, TextureUsages as Usage, TextureView as View};

fn pointer(window: Option<&Window>, scale: f32) -> Option<glam::Vec2> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        let window = window?;
        if !window.has_focus() || !scale.is_finite() || scale <= 0. {
            return None;
        }
        let at = crate::desktop::bounds::pointer(window)?;
        Some(glam::vec2(at.x as f32, at.y as f32) / scale)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (window, scale);
        None
    }
}

impl Generation {
    pub(in crate::platform) fn correct_view(
        &mut self,
        gpu: &GraphicsDevice,
        frame: &Frame,
        scene: &mut SceneRenderer3D,
        window: Option<&Window>,
        allowed: bool,
    ) {
        scene.presentation_layers().clear_reprojection();
        let Some(input) = &frame.late_view else {
            if self.report.warp_requested != WarpMode::Off {
                self.report.warp_reason = Some(if self.report.extra_configured > 0 || self.report.dynamic_configured_hz.is_some() {
                    "Turn off frame generation to use camera warp"
                } else if self.report.warp_requested == WarpMode::Reflex2
                    && gpu.device.video_support().frame_warp.is_err()
                {
                    "NVIDIA Frame Warp is unavailable"
                } else {
                    "Waiting for a focused first-person view"
                });
            }
            return;
        };
        self.report.warp_requested = input.mode;
        if !allowed || frame.loads {
            self.report.warp_reason = Some("Camera warp paused for this frame");
            return;
        }
        let pointer = if input.is_pointer() { pointer(window, frame.scale_factor) } else { None };
        let result = input.sample(&gpu.device, pointer).and_then(|correction| {
            if input.mode == WarpMode::Reflex2 {
                let real = frame.video.ok_or("No real frame for NVIDIA Frame Warp")?;
                let depth = scene.render().presentation_depth(real.id).ok_or("Missing current depth")?;
                let source = scene.layers().get(input.layer).ok_or("Missing current view")?;
                let size = [source.texture().width(), source.texture().height()];
                if self.warp.as_ref().is_none_or(|r| r.planes.size != size) {
                    self.warp = Some(Resources::new(gpu, size)?);
                }
                let warp = self.warp.as_mut().unwrap();
                let output = warp.evaluate(gpu, real.id, correction, source, depth)?;
                scene.presentation_layers().set(input.layer, output);
            } else if !scene.presentation_layers().reproject(input.layer, correction.matrix) {
                return Err("Unstable view projection");
            }
            Ok(correction.angle)
        });
        match result {
            Ok(angle) => {
                self.report.warp_active = input.mode;
                self.report.rotation_millidegrees = (angle.to_degrees() * 1000.).round() as u32;
            }
            Err(reason) => self.report.warp_reason = Some(reason),
        }
    }
}

pub(super) struct Resources {
    effect: gpu::FrameWarp,
    planes: Planes,
}

impl Resources {
    fn new(gpu: &GraphicsDevice, size: [u32; 2]) -> Result<Self, &'static str> {
        let effect = gpu.device.create_frame_warp(size).map_err(|_| "NVIDIA declined Frame Warp")?;
        Ok(Self { effect, planes: Planes::new(gpu, size) })
    }

    fn evaluate(
        &mut self,
        gpu: &GraphicsDevice,
        frame: u32,
        correction: Correction,
        scene: &View,
        depth: &View,
    ) -> Result<View, &'static str> {
        let mut encoder = gpu.encoder("NVIDIA Frame Warp");
        self.planes.prepare(gpu, &mut encoder, scene, depth);
        let receipt = encoder
            .frame_warp(
                &self.effect,
                gpu::WarpInputs {
                    frame,
                    rendered: correction.rendered,
                    target: correction.target,
                    scene: self.planes.color.texture(),
                    depth: self.planes.depth.texture(),
                    output: self.planes.output.texture(),
                },
            )
            .map_err(|_| "Frame Warp inputs rejected")?;
        let _ = gpu.device.latency_marker(frame, LatencyMarker::LateWarpSubmitStart);
        gpu.submit(encoder);
        let _ = gpu.device.latency_marker(frame, LatencyMarker::LateWarpSubmitEnd);
        if receipt.result() == Some(Ok(())) {
            Ok(self.planes.output.clone())
        } else {
            Err("Frame Warp failed, showing original view")
        }
    }
}

struct Planes {
    size: [u32; 2],
    color: View,
    depth: View,
    output: View,
    pipeline: gpu::RenderPipeline,
    binding: Option<(View, View, gpu::BindGroup)>,
}

impl Planes {
    fn new(gpu: &GraphicsDevice, size: [u32; 2]) -> Self {
        let d = &gpu.device;
        let make = |name, format, usage| {
            let t = d.create_texture(&gpu::TextureDescriptor {
                label: Some(name),
                size: gpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                dimension: gpu::TextureDimension::D2,
                mip_level_count: 1,
                sample_count: 1,
                format,
                usage: usage | Usage::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            t.create_view(&Default::default())
        };
        let color = make("Frame Warp source", Format::Rgba16Float, Usage::RENDER_ATTACHMENT);
        let depth = make("Frame Warp depth", Format::R32Float, Usage::RENDER_ATTACHMENT);
        let output = make("Frame Warp result", Format::Rgba16Float, Usage::STORAGE_BINDING);
        let shader = d.create_shader_module(gpu::include_wgsl!("prepare.wgsl"));
        let pipeline = d.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: Some("Match color and depth for Frame Warp"),
            layout: None,
            vertex: gpu::VertexState {
                module: &shader,
                entry_point: Some("screen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(gpu::FragmentState {
                module: &shader,
                entry_point: Some("prepare"),
                compilation_options: Default::default(),
                targets: &[Some(Format::Rgba16Float.into()), Some(Format::R32Float.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(d).cache(),
        });
        Self { size, color, depth, output, pipeline, binding: None }
    }

    fn prepare(&mut self, gpu: &GraphicsDevice, encoder: &mut gpu::CommandEncoder, scene: &View, depth: &View) {
        if self.binding.as_ref().is_none_or(|(s, d, _)| s != scene || d != depth) {
            let group = gpu.device.create_bind_group(&gpu::BindGroupDescriptor {
                label: Some("Current color and depth"),
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[(0, scene), (1, depth)].map(|(binding, view)| gpu::BindGroupEntry {
                    binding,
                    resource: gpu::BindingResource::TextureView(view),
                }),
            });
            self.binding = Some((scene.clone(), depth.clone(), group));
        }
        let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
            label: Some("Frame Warp input conversion"),
            color_attachments: &[&self.color, &self.depth].map(|v| {
                Some(gpu::RenderPassColorAttachment {
                    view: v,
                    depth_slice: None,
                    resolve_target: None,
                    ops: gpu::Operations { load: gpu::LoadOp::Clear(gpu::Color::BLACK), store: gpu::StoreOp::Store },
                })
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.binding.as_ref().unwrap().2, &[]);
        pass.draw(0..3, 0..1);
    }
}
