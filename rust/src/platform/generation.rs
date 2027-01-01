//! Only the main game surface receives generated frames. Keep the
//! HUD in a separate premultiplied plane. The presenter retains both planes
//! until the next frame, including when a readback needs a mirror of its own.
use super::*;
use crate::video::{PresentationReport, RealFrame, WarpMode};
mod metal;
mod warp;
use horizon_gpu as gpu;
use horizon_graphics::GpuLayers;

#[derive(Default)]
pub(super) struct Generation {
    active: Option<Active>,
    metal: metal::Metal,
    layers: Option<Layers>,
    warp: Option<warp::Resources>,
    pub report: PresentationReport,
}

struct Active {
    device: gpu::Device,
    extra: u32,
    dynamic: Option<u32>,
    limits: gpu::GenerationState,
}
impl Drop for Active {
    fn drop(&mut self) {
        let _ = self.device.set_frame_generation(0, 0);
    }
}

fn eligible(state: gpu::GenerationState, size: [u32; 2], extra: u32, vsync: bool) -> Result<(), &'static str> {
    if extra == 0 || extra > state.maximum_extra_frames {
        return Err("The requested frame multiplier is unavailable");
    }
    if size.into_iter().min().unwrap() < state.minimum_extent {
        return Err("The output is too small for frame generation");
    }
    if vsync && state.supports_vsync == 0 {
        return Err("Turn off VSync for frame generation on this driver");
    }
    Ok(())
}

impl Generation {
    pub fn reset(&mut self) {
        self.warp = None;
        self.disable_generation();
    }

    fn disable_generation(&mut self) {
        self.active = None;
        self.layers = None;
        self.metal = Default::default();
        self.report.extra_configured = 0;
        self.report.dynamic_configured_hz = None;
    }

    pub fn skip(&mut self, why: &'static str) {
        self.active = None;
        self.metal = Default::default();
        self.report.extra_configured = 0;
        self.report.dynamic_configured_hz = None;
        self.report.unavailable = Some(why);
    }

    pub fn begin(
        &mut self,
        gpu: &GraphicsDevice,
        frame: &Frame,
        surface: Option<&gpu::Surface<'_>>,
        config: &gpu::SurfaceConfiguration,
        allowed: bool,
    ) -> bool {
        let Some(real) = frame.video else {
            self.reset();
            self.report = Default::default();
            return false;
        };
        let dynamic = real.settings.dynamic_target_hz;
        let extra = if dynamic.is_some() { 0 } else { real.settings.extra_frames };
        let sample =
            if real.reflex && real.id.is_multiple_of(30) { gpu.device.latency_sample().ok().flatten() } else { None };
        self.report = PresentationReport {
            latency: real.latency,
            extra_requested: extra,
            dynamic_requested_hz: dynamic,
            simulation_to_gpu_us: sample.map_or(self.report.simulation_to_gpu_us, |s| s.simulation_to_gpu_us()),
            camera_to_gpu_us: sample.map_or(self.report.camera_to_gpu_us, |s| s.camera_to_gpu_us()),
            render_queue_us: sample.map_or(self.report.render_queue_us, |s| s.render_queue_us()),
            warp_requested: real.settings.warp,
            ..Default::default()
        };
        if real.settings.warp != WarpMode::Reflex2 {
            self.warp = None;
        }
        if !real.settings.generation_requested() {
            self.disable_generation();
            return false;
        }
        let metal = gpu.device.metal_fx_support().interpolation;
        if metal {
            use crate::render3d::{MetalFxMode, Projection3D, Reconstruction3D};
            self.active = None;
            if !allowed || surface.is_none() {
                self.skip("Requires the primary game surface");
                return false;
            }
            if extra != 1 || dynamic.is_some() {
                self.skip("MetalFX supports one extra frame per game frame");
                return false;
            }
            let Some([view]) = frame.world3d.as_ref().map(|w| w.views.as_slice()) else {
                self.skip("Requires a single full-window 3D view");
                return false;
            };
            if view.extent != [config.width, config.height]
                || !view.debug.is_lit()
                || view.covered
                || frame.loads
                || !matches!(view.camera.projection, Projection3D::Perspective { .. })
            {
                self.skip("Waiting for a full-window perspective view");
                return false;
            }
            if !matches!(
                view.settings.reconstruction,
                Reconstruction3D::MetalFx(MetalFxMode::Temporal | MetalFxMode::Denoised, _)
            ) {
                self.skip("Select a temporal or denoised MetalFX mode");
                return false;
            }
            return true;
        }
        let supported = || -> Result<gpu::GenerationState, &'static str> {
            gpu.device.video_support().frame_generation.map_err(|_| "NVIDIA Frame Generation is unavailable")?;
            if !allowed || !surface.is_some_and(|s| s.has_generation_proxy()) {
                return Err("Requires the primary game surface");
            }
            let Some([view]) = frame.world3d.as_ref().map(|w| w.views.as_slice()) else {
                return Err("Requires a single full-window 3D view");
            };
            let size = [config.width, config.height];
            if view.extent != size || !view.debug.is_lit() || view.covered || frame.loads {
                return Err("Waiting for a full-window game frame");
            }
            if !matches!(view.settings.reconstruction, crate::render3d::Reconstruction3D::Dlss(_)) {
                return Err("Select DLSS or DLAA for motion and depth");
            }
            // Reading driver state also consumes its displayed-frame counter.
            // During steady presentation only read it once, after Present.
            let state = match &self.active {
                Some(active) => active.limits,
                None => gpu.device.generation_state(0).map_err(|_| "The driver did not return generation limits")?,
            };
            let vsync = matches!(
                config.present_mode,
                gpu::PresentMode::AutoVsync | gpu::PresentMode::Fifo | gpu::PresentMode::FifoRelaxed
            );
            if dynamic.is_some() && state.supports_dynamic == 0 {
                return Err("Dynamic frame generation is unavailable on this driver");
            }
            eligible(state, size, extra.max(1), vsync)?;
            Ok(state)
        };
        let limits = match supported() {
            Ok(state) => state,
            Err(why) => {
                self.skip(why);
                return false;
            }
        };
        if self.active.as_ref().is_none_or(|a| a.extra != extra || a.dynamic != dynamic) {
            self.active = None;
            let configure = match dynamic {
                Some(target) => gpu.device.set_dynamic_frame_generation(0, target),
                None => gpu.device.set_frame_generation(0, extra),
            };
            if configure.is_err() {
                self.skip("The driver declined frame generation");
                return false;
            }
            self.active = Some(Active { device: gpu.device.clone(), extra, dynamic, limits });
        }
        self.report.extra_configured = extra;
        self.report.dynamic_configured_hz = dynamic;
        true
    }

    pub fn presented(&mut self, gpu: &GraphicsDevice) {
        if self.active.is_none() {
            return;
        }
        match gpu.device.generation_state(0) {
            Ok(state) => {
                if let Some(active) = &mut self.active {
                    active.limits = state;
                }
                self.report.status_flags = state.flags;
                self.report.presented = Some(state.presented);
                if state.flags != 0 {
                    self.skip("NVIDIA rejected the presentation inputs");
                }
            }
            Err(_) => self.skip("Frame generation status could not be read"),
        }
    }

    pub fn render(
        &mut self,
        gpu: &GraphicsDevice,
        pipeline: &mut Pipeline2D,
        view: &gpu::TextureView,
        size: [u32; 2],
        scale: f32,
        mut input: FrameInput2D<'_>,
        ms: Option<f64>,
        frame: RealFrame,
        motion: Option<(&gpu::MetalFxMotion, f64)>,
    ) -> Result<Pipeline2DStats, GraphicsError> {
        let format = view.texture().format();
        if self.layers.as_ref().is_none_or(|l| l.size != size || l.format != format) {
            self.layers = Some(Layers::new(gpu, size, format));
        }
        let planes = self.layers.as_mut().unwrap();
        if let Some((guides, _)) = motion {
            self.metal.prepare(gpu, planes, guides);
        }
        let ui = input.ui.take();
        let empty = GpuLayers::default();
        let layers = input.layers.unwrap_or(&empty);
        let mut stats = pipeline.render_frame(&planes.scene, size, scale, input, true, ms)?;
        let canvas = crate::graphics::Canvas::default();
        stats.ui_draws = pipeline.draw_ui_plane(&planes.hud, size, scale, ui.unwrap_or(&canvas), layers)?;
        if let Some((guides, time)) = motion {
            self.metal.compose(gpu, planes, guides, time, view, &mut self.report);
            return Ok(stats);
        }
        let mut encoder = gpu.encoder("Frame Generation composition");
        let receipt = encoder.tag_display(frame.id, 0, planes.scene.texture(), ui.map(|_| planes.hud.texture()));
        planes.compose(&mut encoder, view, &planes.group);
        gpu.submit(encoder);
        if !matches!(receipt,Ok(ref r) if r.result()==Some(Ok(()))) {
            self.skip("The driver declined the display layers");
        }
        Ok(stats)
    }

    pub fn take_interval(&mut self) -> Option<Duration> {
        self.metal.pending.take()
    }

    pub fn present_real(&mut self, gpu: &GraphicsDevice, frame: gpu::SurfaceTexture, interval: Duration) {
        let layers = self.layers.as_ref().expect("only a composed midpoint has a second drawable");
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = gpu.encoder("Compose the real frame after MetalFX");
        layers.compose(&mut encoder, &view, &layers.group);
        gpu.submit(encoder);
        gpu.queue.present_after(frame, interval);
        self.report.interpolated = true;
    }
}

struct Layers {
    size: [u32; 2],
    format: gpu::TextureFormat,
    scene: gpu::TextureView,
    hud: gpu::TextureView,
    mix: gpu::RenderPipeline,
    group: gpu::BindGroup,
}

impl Layers {
    fn new(gpu: &GraphicsDevice, size: [u32; 2], format: gpu::TextureFormat) -> Self {
        let d = &gpu.device;
        let make = |label| Self::plane(gpu, size, format, label, gpu::TextureUsages::RENDER_ATTACHMENT);
        let scene = make("Post-processed scene");
        let hud = make("Premultiplied HUD");
        let shader = d.create_shader_module(gpu::include_wgsl!("generation.wgsl"));
        let mix = d.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: Some("Compose real frame"),
            layout: None,
            vertex: gpu::VertexState {
                module: &shader,
                entry_point: Some("screen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(gpu::FragmentState {
                module: &shader,
                entry_point: Some("compose"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(d).cache(),
        });
        let group = Self::group(gpu, &mix, &scene, &hud);
        Self { size, format, scene, hud, mix, group }
    }

    fn plane(
        gpu: &GraphicsDevice,
        size: [u32; 2],
        format: gpu::TextureFormat,
        label: &str,
        usage: gpu::TextureUsages,
    ) -> gpu::TextureView {
        gpu.device
            .create_texture(&gpu::TextureDescriptor {
                label: Some(label),
                size: gpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                dimension: gpu::TextureDimension::D2,
                mip_level_count: 1,
                sample_count: 1,
                format,
                usage: usage | gpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default())
    }

    fn bind(&self, gpu: &GraphicsDevice, scene: &gpu::TextureView) -> gpu::BindGroup {
        Self::group(gpu, &self.mix, scene, &self.hud)
    }

    fn group(
        gpu: &GraphicsDevice,
        mix: &gpu::RenderPipeline,
        scene: &gpu::TextureView,
        hud: &gpu::TextureView,
    ) -> gpu::BindGroup {
        gpu.device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("Game and HUD"),
            layout: &mix.get_bind_group_layout(0),
            entries: &[(0, scene), (1, hud)]
                .map(|(binding, t)| gpu::BindGroupEntry { binding, resource: gpu::BindingResource::TextureView(t) }),
        })
    }

    fn compose(&self, enc: &mut gpu::CommandEncoder, out: &gpu::TextureView, group: &gpu::BindGroup) {
        let mut pass = enc.begin_render_pass(&gpu::RenderPassDescriptor {
            label: Some("Final game frame"),
            color_attachments: &[Some(gpu::RenderPassColorAttachment {
                view: out,
                depth_slice: None,
                resolve_target: None,
                ops: gpu::Operations { load: gpu::LoadOp::Clear(gpu::Color::BLACK), store: gpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.mix);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "native GPU"]
    fn compositing_matches_direct_ui_and_clears_a_vanished_hud() {
        use crate::{
            core::{Color, Rect},
            graphics::{Canvas, RenderTarget},
        };
        let gpu = pollster::block_on(GraphicsDevice::headless()).unwrap();
        let mut p = Pipeline2D::new(&gpu, RenderTarget::FORMAT);
        let mut generation = Generation::default();
        let mut world = Canvas::new();
        world.fill_rect(Rect::new(0., 0., 65., 17.), Color::BLUE);
        let mut ui = Canvas::new();
        ui.fill_rect(Rect::new(5., 1., 20., 12.), Color::RED);
        ui.fill_rect(Rect::new(35., 1., 20., 12.), Color::rgba(0., 1., 0., 0.5));
        let direct = gpu.target(65, 17).unwrap();
        let layered = gpu.target(65, 17).unwrap();
        for (id, overlay) in [Some(&ui), None].into_iter().enumerate() {
            let input = || {
                let mut f = FrameInput2D::new(&world).with_clear(Some(Color::BLACK));
                f.ui = overlay;
                f
            };
            p.render_target(&direct, 1., input()).unwrap();
            let frame = RealFrame {
                id: id as u32,
                settings: Default::default(),
                generation_supported: false,
                reflex: false,
                latency: Default::default(),
            };
            generation.render(&gpu, &mut p, layered.view(), [65, 17], 1., input(), None, frame, None).unwrap();
            let a = pollster::block_on(direct.read_rgba(&gpu)).unwrap();
            let b = pollster::block_on(layered.read_rgba(&gpu)).unwrap();
            let peak = a.iter().zip(&b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
            let at = (6 * 65 + 10) * 4;
            assert_eq!(a[at + 2], if id == 0 { 0 } else { 255 });
            assert!(peak <= 2, "frame {id}, peak {peak}, direct {:?}, composed {:?}", &a[at..at + 4], &b[at..at + 4]);
        }
    }

    #[test]
    fn multiplier_resolution_and_sync_must_all_be_supported() {
        let state = gpu::GenerationState { maximum_extra_frames: 3, minimum_extent: 540, ..Default::default() };
        assert!(eligible(state, [960, 540], 3, false).is_ok());
        assert!(eligible(state, [960, 539], 1, false).is_err());
        assert!(eligible(state, [960, 540], 4, false).is_err());
        assert!(eligible(state, [960, 540], 1, true).is_err());
        assert!(eligible(gpu::GenerationState { supports_vsync: 1, ..state }, [960, 540], 1, true).is_ok());
    }
}
