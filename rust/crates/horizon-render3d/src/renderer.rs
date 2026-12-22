//! The renderer the engine and Hex hold. Slot 2A fills it: uploads, jitter, statistics and picking.
//! For now it records the whole frame of every view, with whatever its steps do so far.

use std::sync::Arc;

use horizon_graphics::GraphicsDevice;

use crate::frame::{self, FrameContext, Passes};
use crate::resources::{Capacity, Gpu, SceneResources, ViewResources};
use crate::view::{self, ViewInputs};
use crate::{Caps3D, GpuLayers, PageJobs, PickAnswer, PickTicket, RenderWorld3D, SoftwareRaster, Stats3D, View3D};

pub struct Render3D {
    gpu: Gpu,
    jobs: Arc<dyn PageJobs>,
    /// Made with the first frame that has a view, so a 2D game never pays for them.
    scene: Option<(SceneResources, Passes)>,
    views: Vec<ViewResources>,
    generations: u64,
    frame: u32,
    stats: Stats3D,
}

impl Render3D {
    pub fn new(device: &GraphicsDevice, caps: Caps3D, jobs: Arc<dyn PageJobs>) -> Self {
        Self {
            gpu: Gpu { device: device.device.clone(), queue: device.queue.clone(), caps },
            jobs,
            scene: None,
            views: vec![],
            generations: 0,
            frame: 0,
            stats: Stats3D::default(),
        }
    }

    /// Takes in new meshes and what moved. Call it once a frame, before [`encode`](Self::encode).
    pub fn prepare(&mut self, world: &RenderWorld3D) {
        let Some(first) = world.views.first() else { return };
        let gpu = &self.gpu;
        let (scene, passes) = self.scene.get_or_insert_with(|| {
            (SceneResources::new(gpu, Capacity::new(&first.settings, &gpu.caps)), Passes::new(gpu))
        });
        passes.stream.prepare(gpu, scene, world, &self.jobs);
    }

    /// Records every view of `world` and puts its image into `layers`.
    pub fn encode(&mut self, encoder: &mut wgpu::CommandEncoder, world: &RenderWorld3D, layers: &mut GpuLayers) {
        let Some((scene, passes)) = &mut self.scene else { return };
        self.frame = self.frame.wrapping_add(1).max(1);
        self.views.truncate(world.views.len());
        for (view_index, view) in world.views.iter().enumerate() {
            let size = view::render_size(view);
            let kept = self.views.get(view_index).is_some_and(|v| v.size == size);
            if !kept {
                self.generations += 1 << 32;
                let made = ViewResources::new(&self.gpu, size, self.generations);
                if view_index < self.views.len() {
                    self.views[view_index] = made;
                } else {
                    self.views.push(made);
                }
            }
            let targets = &mut self.views[view_index];
            let (hardware, software) = raster_paths(&self.gpu.caps, view);
            let inputs = ViewInputs {
                frame: self.frame,
                instance_count: world.instances.len() as u32,
                page_capacity: scene.capacity.virtual_pages,
                size,
                hzb_valid: kept,
                sw_max_px: sw_max_px(software, view),
                ..Default::default()
            };
            self.gpu.queue.write_buffer(&targets.uniform, 0, bytemuck::bytes_of(&view::gpu_view(view, &inputs)));
            let bvh_levels = passes.stream.bvh_levels();
            let mut ctx = FrameContext {
                gpu: &self.gpu,
                encoder: &mut *encoder,
                scene: &mut *scene,
                targets: &mut *targets,
                world,
                view,
                view_index,
                frame: self.frame,
                bvh_levels,
                hardware,
                software,
            };
            frame::record(passes, &mut ctx);
            layers.set(view.layer, targets.layer.view.clone());
            (self.stats.hardware, self.stats.software) = (hardware, software);
        }
        self.stats.instances = world.instances.len() as u32;
    }

    /// Two or three frames old. Never waits for the GPU.
    pub fn stats(&self) -> &Stats3D {
        &self.stats
    }

    /// The entity under a pixel, from the visibility buffer. Answers a few frames later.
    pub fn pick(&mut self, _view: usize, _pixel: [u32; 2]) -> PickTicket {
        PickTicket(0)
    }

    /// The answer to a pick. Once it is not `Pending` the ticket is used up.
    pub fn picked(&mut self, _ticket: PickTicket) -> PickAnswer {
        PickAnswer::Nothing
    }
}

/// What the view asks for, as far as the device can do it.
fn raster_paths(caps: &Caps3D, view: &View3D) -> (crate::HardwareRaster, SoftwareRaster) {
    use crate::HardwareRaster::*;
    let (best, software) = caps.raster();
    let hardware = match view.settings.hardware_raster {
        Some(VertexPulling) => VertexPulling,
        Some(MeshShaders) | None => best,
    };
    let software = match view.settings.software_raster {
        Some(SoftwareRaster::S64) if !caps.int64_buffer => software,
        Some(SoftwareRaster::S64Texture) if !caps.int64_texture => software,
        Some(wanted) => wanted,
        None => software,
    };
    (hardware, software)
}

fn sw_max_px(software: SoftwareRaster, view: &View3D) -> f32 {
    match software {
        SoftwareRaster::Off => 0.0,
        SoftwareRaster::S32 => view.settings.sw_max_px.unwrap_or(0.0),
        SoftwareRaster::S64 | SoftwareRaster::S64Texture => view.settings.sw_max_px.unwrap_or(24.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HardwareRaster, Settings3D};

    #[test]
    fn a_forced_raster_path_falls_back_when_the_device_lacks_it() {
        let view = |hardware, software| View3D {
            settings: Settings3D { hardware_raster: hardware, software_raster: software, ..Default::default() },
            ..Default::default()
        };
        let none = Caps3D::default();
        let all = Caps3D { mesh_shaders: true, int64_buffer: true, int64_texture: true, ..none };
        let tier2 = (HardwareRaster::VertexPulling, SoftwareRaster::Off);
        assert_eq!(raster_paths(&none, &view(None, None)), tier2);
        assert_eq!(raster_paths(&all, &view(None, None)), (HardwareRaster::MeshShaders, SoftwareRaster::S64));
        assert_eq!(raster_paths(&none, &view(Some(HardwareRaster::MeshShaders), Some(SoftwareRaster::S64))), tier2);
        assert_eq!(raster_paths(&all, &view(Some(tier2.0), Some(tier2.1))), tier2);
        assert_eq!(sw_max_px(SoftwareRaster::S64, &view(None, None)), 24.0);
        assert_eq!(sw_max_px(SoftwareRaster::S32, &view(None, None)), 0.0);
    }
}
