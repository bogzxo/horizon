//! The safe boundary of the native graphics runtime.
//!
//! Device handles own a timeline. Resources keep just the driver context alive.
//! In-flight work can therefore own all of its inputs without retaining the
//! timeline that must retire it. No raw graphics object crosses this boundary.
use horizon_drivers as driver;
use parking_lot::Mutex;
use std::{
    fmt,
    hash::{Hash, Hasher},
    ops::Deref,
    sync::{Arc, Weak},
};
use wgpu_types as types;

pub use naga;
pub use types::error::{Error, ErrorFilter};
pub use types::{
    AdapterInfo, AddressMode, AllocatorReport, AstcBlock, AstcChannel, Backend, Backends, BindGroupLayoutEntry,
    BindingType, BlendComponent, BlendFactor, BlendOperation, BlendState, BufferAddress, BufferBindingType, BufferSize,
    BufferUsages, COPY_BUFFER_ALIGNMENT, COPY_BYTES_PER_ROW_ALIGNMENT, Color, ColorTargetState, ColorWrites,
    CompareFunction, CompilationInfo, CompilationMessage, CompilationMessageType, CompositeAlphaMode, DepthBiasState,
    DepthStencilState, DeviceLostReason, DeviceType, DisplayGamut, DisplayHdrInfo, DisplayHeadroom, Dx12Compiler,
    Dx12SwapchainKind, DynamicOffset, ExperimentalFeatures, Extent3d, Face, Features, FilterMode, FrontFace,
    ImageSubresourceRange, IndexFormat, InstanceDescriptor, InstanceFlags, Limits, LoadOp, MapMode, MemoryHints,
    MipmapFilterMode, MultisampleState, Operations, Origin3d, PollError, PollStatus, PolygonMode, PowerPreference,
    PresentMode, PrimitiveState, PrimitiveTopology, QUERY_RESOLVE_BUFFER_ALIGNMENT, QueryType, SamplerBindingType,
    ShaderRuntimeChecks, ShaderStages, StencilFaceState, StencilOperation, StencilState, StorageTextureAccess, StoreOp,
    SurfaceCapabilities, SurfaceColorSpace, SurfaceColorSpaces, SurfaceFormatCapabilities, TexelCopyBufferLayout,
    TextureAspect, TextureDimension, TextureFormat, TextureFormatFeatureFlags, TextureFormatFeatures,
    TextureSampleType, TextureUsages, TextureViewDimension, VertexAttribute, VertexFormat, VertexStepMode, WasmNotSend,
};
use types::{BufferUses as Bu, TextureUses as Tu};
pub type Label<'a> = Option<&'a str>;
pub type DeviceDescriptor<'a> = types::DeviceDescriptor<Label<'a>>;
pub type BufferDescriptor<'a> = types::BufferDescriptor<Label<'a>>;
pub type TextureDescriptor<'a> = types::TextureDescriptor<Label<'a>, &'a [TextureFormat]>;
pub type TextureViewDescriptor<'a> = types::TextureViewDescriptor<Label<'a>>;
pub type QuerySetDescriptor<'a> = types::QuerySetDescriptor<Label<'a>>;
pub type SamplerDescriptor<'a> = types::SamplerDescriptor<Label<'a>>;
pub type CommandEncoderDescriptor<'a> = types::CommandEncoderDescriptor<Label<'a>>;
pub type PollType = types::PollType<SubmissionIndex>;
pub type RequestAdapterOptions<'a, 'b> = types::RequestAdapterOptions<&'a Surface<'b>>;
pub type SurfaceConfiguration = types::SurfaceConfiguration<Vec<TextureFormat>>;
pub type TexelCopyTextureInfo<'a> = types::TexelCopyTextureInfo<&'a Texture>;
pub type TexelCopyBufferInfo<'a> = types::TexelCopyBufferInfo<&'a Buffer>;

/// Resource equality means one allocation, independent of its current contents.
macro_rules! handle {
    ($name:ident, $body:ident) => {
        #[derive(Clone)]
        pub struct $name(pub(super) Arc<$body>);
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({:p})", stringify!($name), Arc::as_ptr(&self.0))
            }
        }
        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                Arc::ptr_eq(&self.0, &other.0)
            }
        }
        impl Eq for $name {}
        impl Hash for $name {
            fn hash<H: Hasher>(&self, h: &mut H) {
                Arc::as_ptr(&self.0).hash(h)
            }
        }
    };
}

/// A driver object and its matching destructor. The context remains valid even
/// if the game drops the device handle before the last resource.
struct Owned<T: ?Sized> {
    ctx: Arc<Context>,
    object: Option<Box<T>>,
    release: fn(&dyn driver::DynDevice, Box<T>),
}

impl<T: ?Sized> Deref for Owned<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.object.as_deref().expect("live GPU object")
    }
}
impl<T: ?Sized> Drop for Owned<T> {
    fn drop(&mut self) {
        (self.release)(&*self.ctx.device, self.object.take().unwrap());
    }
}

macro_rules! owned {
    ($ctx:expr, $object:expr, $release:ident) => {
        Owned {
            ctx: Arc::clone($ctx),
            object: Some($object),
            // SAFETY: the object was created by this device. We transfer it
            // once, after the last reference (including queued work) is gone.
            release: |device, object| unsafe { device.$release(object) },
        }
    };
}

mod adapter;
mod bindings;
mod buffer;
mod commands;
mod device;
mod errors;
mod pipeline;
mod queue;
mod rays;
mod rtxgi;
mod shader;
mod surface;
mod texture;
pub mod util;
mod video;

pub use adapter::*;
pub use bindings::*;
pub use buffer::*;
pub use commands::*;
pub use device::*;
pub use errors::*;
pub use pipeline::*;
pub use queue::*;
pub use rays::*;
pub use rtxgi::*;
pub use shader::*;
pub use surface::*;
pub use texture::*;
pub use video::*;
