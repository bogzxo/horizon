//! What slot 0C adds to `horizon-graphics`, which is written after this crate. When 0C is merged the
//! integrator replaces this whole file by
//! `pub use horizon_graphics::{Caps3D, GpuLayer, GpuLayers, HardwareRaster, SoftwareRaster};`
//! and nothing else in the crate changes.

/// What a device can add. None of it is needed for a correct image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps3D {
    pub timestamps: bool,
    pub mesh_shaders: bool,
    /// 64-bit atomics on buffers.
    pub int64_buffer: bool,
    /// 64-bit atomics on textures.
    pub int64_texture: bool,
    pub subgroups: bool,
    pub bindless: bool,
    pub bc: bool,
    pub astc: bool,
    /// The largest storage binding, at most 2 GiB. 0 stands for the 128 MiB every device has.
    pub max_binding: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareRaster {
    MeshShaders,
    VertexPulling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoftwareRaster {
    S64,
    S64Texture,
    S32,
    Off,
}

impl Caps3D {
    /// Tier 1 is `(MeshShaders, S64)`. Each half falls back on its own.
    pub fn raster(&self) -> (HardwareRaster, SoftwareRaster) {
        let hardware = if self.mesh_shaders { HardwareRaster::MeshShaders } else { HardwareRaster::VertexPulling };
        let software = match (self.int64_buffer, self.int64_texture) {
            (true, _) => SoftwareRaster::S64,
            (false, true) => SoftwareRaster::S64Texture,
            // S32 was slower than the hardware in the trial, so it has to be asked for.
            (false, false) => SoftwareRaster::Off,
        };
        (hardware, software)
    }
}

/// A name for a texture that only the render thread holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GpuLayer(pub u32);

/// Filled by whoever renders the layers, read by the canvas renderer. A missing layer draws nothing.
#[derive(Default)]
pub struct GpuLayers {
    views: Vec<Option<wgpu::TextureView>>,
}

impl GpuLayers {
    pub fn set(&mut self, layer: GpuLayer, view: wgpu::TextureView) {
        let at = layer.0 as usize;
        if self.views.len() <= at {
            self.views.resize(at + 1, None);
        }
        self.views[at] = Some(view);
    }
    pub fn get(&self, layer: GpuLayer) -> Option<&wgpu::TextureView> {
        self.views.get(layer.0 as usize)?.as_ref()
    }
    pub fn clear(&mut self) {
        self.views.clear();
    }
}
