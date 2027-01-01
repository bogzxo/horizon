//! Where the readers of the ground's memory find it.

use horizon_gpu::{BufferUsages, TextureUsages};

use super::{FORMAT, GpuTracks};
use crate::glass::{make_texture, part};
use crate::resources::Gpu;

/// The two bindings of tracks.wgsl. Until something has pressed on the ground of a world they are a single texel and zeros, which
/// say that there is nothing.
pub struct TracksMap {
    generation: u64,
    pub cells: horizon_gpu::TextureView,
    /// One [`GpuTracks`].
    pub uniform: horizon_gpu::Buffer,
}

pub(super) fn uniform(gpu: &Gpu) -> horizon_gpu::Buffer {
    // A new buffer is all zeros.
    gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
        label: Some("where the tracks are"),
        size: size_of::<GpuTracks>() as u64,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl TracksMap {
    pub fn empty(gpu: &Gpu) -> Self {
        let cells = make_texture(gpu, "no tracks", [1; 2], [1; 2], FORMAT, TextureUsages::empty());
        Self { generation: 0, cells: part(&cells, 0, 0), uniform: uniform(gpu) }
    }

    /// Another one when bind groups have to be made again. That of the scene stays, as few passes read this.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn hold(&mut self, cells: &horizon_gpu::Texture, uniform: &horizon_gpu::Buffer) {
        if self.uniform != *uniform {
            *self = Self { generation: self.generation + 1, cells: part(cells, 0, 0), uniform: uniform.clone() };
        }
    }
}
