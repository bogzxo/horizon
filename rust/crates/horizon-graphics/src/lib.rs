//! 2D rendering and graphics services for Horizon. All GPU objects belong to one explicit device.
//! Simulation may prepare images and draw lists without a device or a running window.

pub use horizon_core::{Color, Insets, Origin, OutlineStep, Rect};
pub use horizon_gpu as gpu;
mod ui_hdr;
mod tone_map;
pub use tone_map::{TONE_MAP_WGSL, ToneMap};
pub use ui_hdr::UiHdr;
mod canvas;
mod caps3d;
mod card;
#[cfg(any(target_os = "linux", test))]
pub mod cpu_vulkan;
pub mod made;
#[cfg(windows)]
mod dxc;
#[cfg(target_os = "windows")]
pub mod shader_store;
#[cfg(not(target_arch = "wasm32"))]
pub mod pipeline_store;
/// A browser keeps compiled pipelines by itself.
#[cfg(target_arch = "wasm32")]
pub mod pipeline_store {
    pub struct Making;
    pub fn of(_: &horizon_gpu::Device) -> Making {
        Making
    }
    /// It compiles beside the page and doesn't say how far it is.
    pub fn compiled() -> u32 {
        0
    }
    impl Making {
        pub fn cache(&self) -> Option<&horizon_gpu::PipelineCache> {
            None
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
mod experimental;
mod gpu_layer;
mod heap;
mod trusted;
#[doc(hidden)]
pub use trusted::own_shader;
pub use card::{Card, UnifiedMemory, vulkan_refusals};
pub use heap::Heap;
pub use caps3d::{Caps3D, HardwareRaster, SoftwareRaster};
pub use gpu_layer::{GpuLayer, GpuLayers, OwnLayer};
mod devicons;
pub use devicons::{DEVICONS, devicon_char};
mod device;
mod font;
pub use font::{
    Affinity, AtlasStats, Caret, ClusterMetrics, Font, FontFeatures, GlyphCoverage, GlyphStyle, TextWork,
    Hit, LineMetrics, PositionedGlyph, TextAlign, TextBuilder, TextDirection, TextLayout,
    TextOptions, TextSmoothing, TextWrap,
};
mod renderer;
pub use canvas::{BlendMode, Canvas, SurfaceFactors};
pub use renderer::{RenderStats, Renderer2D};
mod icon_file;
mod image;
pub use icon_file::icon_frame;
pub use device::{
    GraphicsDevice, GraphicsError, RenderTarget, TargetFormat, convert_rgb10a2_to_float32,
    convert_rgb10a2_to_rgba8, convert_rgba8_to_float32, convert_rgba16f_to_float32,
    convert_rgba16f_to_srgb8, half_to_f32, linear_to_srgb_byte, poll, srgb_byte_to_linear,
};
pub use image::{
    Filter, FloatImage, Image, ImageError, MAX_DECODED_BYTES, MAX_ENCODED_BYTES, MAX_IMAGE_EDGE,
};
pub mod batch;
pub mod bitmap_font;
pub mod debug_draw;
pub mod distance_field;
pub mod draw_list;
pub use draw_list::{Draw2D, DrawList};
pub mod effects;
pub mod mesh2d;
pub mod shapes;
pub mod wrap_shape;

pub use bitmap_font::{
    BitmapFont, BitmapFontError, BitmapFontInfo, BitmapFontPage, BitmapGlyph, BitmapTextLayout,
    PositionedBitmapGlyph,
};
pub use debug_draw::{DebugDraw2D, DebugLayer2D};
pub use distance_field::{
    DistanceFieldFont, FieldKind, halve_field, median, signed_distance_field,
};
pub use mesh2d::{Mesh2D, MeshBatch2D, Vertex2D};
pub use shapes::{GpuShapeInstance, ShapeInstance, ShapeKind, ShapeList};
pub use wrap_shape::{SOLID, TextBand, WrapArea, WrapShape, available_spans, flow_text_bands};
