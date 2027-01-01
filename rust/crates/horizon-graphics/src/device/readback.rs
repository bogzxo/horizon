//! Bounded GPU readback planning and execution for render targets and GPU buffers.
//!
//! Every copy goes through a staging buffer that is a multiple of the 256-byte WebGPU row
//! alignment and is checked against the device buffer limit before allocation. Offsets and
//! lengths are validated before any encoder work so invalid requests return a
//! [`GraphicsError`] instead of triggering a wgpu validation error.

use super::formats::{
    TargetFormat, convert_rgb10a2_to_float32, convert_rgb10a2_to_rgba8, convert_rgba8_to_float32,
    convert_rgba16f_to_float32, convert_rgba16f_to_srgb8,
};
use super::{GraphicsDevice, GraphicsError, RenderTarget};

/// WebGPU requires `bytes_per_row` for texture-to-buffer copies to be a multiple of this many
/// bytes.
pub(crate) const ROW_ALIGNMENT: u64 = horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64;
/// WebGPU requires buffer copy offsets and sizes to be multiples of this many bytes.
pub(crate) const BUFFER_ALIGNMENT: u64 = horizon_gpu::COPY_BUFFER_ALIGNMENT as u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextureCopyPlan {
    /// Tightly packed bytes in one source row.
    pub(crate) row_bytes: u64,
    /// Row stride in the staging buffer, a multiple of [`ROW_ALIGNMENT`].
    pub(crate) aligned_row_bytes: u64,
    /// Total staging buffer size: `aligned_row_bytes * height`.
    pub(crate) staging_bytes: u64,
}

/// Plans a texture-to-buffer copy of `width x height` texels with `bytes_per_pixel` bytes each.
///
/// Width and height are expected to be positive; callers treat zero-width or zero-height regions
/// as a no-op before reaching this function. Returns [`GraphicsError::BufferSize`] when the
/// aligned rows or total staging size do not fit a `u32` row stride, overflow `u64`, or exceed the
/// device's `max_buffer_size`.
pub(crate) fn plan_texture_copy(
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
    max_buffer_size: u64,
) -> Result<TextureCopyPlan, GraphicsError> {
    let overflow = || GraphicsError::BufferSize { bytes: u64::MAX };
    let row_bytes = u64::from(width)
        .checked_mul(u64::from(bytes_per_pixel))
        .ok_or_else(overflow)?;
    let aligned_row_bytes = row_bytes
        .checked_add(ROW_ALIGNMENT - 1)
        .map(|bytes| bytes / ROW_ALIGNMENT * ROW_ALIGNMENT)
        .ok_or_else(overflow)?;
    if aligned_row_bytes > u64::from(u32::MAX) {
        return Err(GraphicsError::BufferSize {
            bytes: aligned_row_bytes,
        });
    }
    let staging_bytes = aligned_row_bytes
        .checked_mul(u64::from(height))
        .ok_or_else(overflow)?;
    if staging_bytes > max_buffer_size {
        return Err(GraphicsError::BufferSize {
            bytes: staging_bytes,
        });
    }
    Ok(TextureCopyPlan {
        row_bytes,
        aligned_row_bytes,
        staging_bytes,
    })
}

/// Checks that `(x, y, width, height)` lies inside a `texture` of `texture_width x texture_height`
/// texels without wrapping `u32`.
pub(crate) fn validate_region(
    texture: [u32; 2],
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<(), GraphicsError> {
    let error = || GraphicsError::Region {
        x,
        y,
        width,
        height,
        texture_width: texture[0],
        texture_height: texture[1],
    };
    let right = x.checked_add(width).ok_or_else(error)?;
    let bottom = y.checked_add(height).ok_or_else(error)?;
    if right > texture[0] || bottom > texture[1] {
        return Err(error());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BufferCopyPlan {
    /// Copy source offset, widened down to the 4-byte copy alignment.
    pub(crate) aligned_offset: u64,
    /// Copy size, widened up to the 4-byte copy alignment.
    pub(crate) copy_length: u64,
    /// Byte offset of the requested range inside the copied bytes.
    pub(crate) head: usize,
    /// Requested byte length.
    pub(crate) tail: usize,
}

/// Plans a bounded byte-range copy out of a GPU buffer.
///
/// A source without `COPY_SRC` usage is rejected with [`GraphicsError::ReadbackSource`]. The
/// requested range must lie inside `buffer_size` without overflowing; the copy is widened to
/// [`BUFFER_ALIGNMENT`] and the widened tail must still fit the buffer. The staging copy must
/// also fit `max_buffer_size`.
pub(crate) fn plan_buffer_copy(
    buffer_size: u64,
    offset: u64,
    length: u64,
    readable: bool,
    max_buffer_size: u64,
) -> Result<BufferCopyPlan, GraphicsError> {
    if !readable {
        return Err(GraphicsError::ReadbackSource(
            "source buffer is missing COPY_SRC usage".into(),
        ));
    }
    let range = || GraphicsError::BufferRange {
        offset,
        length,
        buffer_size,
    };
    let end = offset.checked_add(length).ok_or_else(range)?;
    if end > buffer_size {
        return Err(range());
    }
    let aligned_offset = offset / BUFFER_ALIGNMENT * BUFFER_ALIGNMENT;
    let aligned_end = end
        .checked_add(BUFFER_ALIGNMENT - 1)
        .map(|bytes| bytes / BUFFER_ALIGNMENT * BUFFER_ALIGNMENT)
        .ok_or_else(range)?;
    if aligned_end > buffer_size {
        return Err(range());
    }
    let copy_length = aligned_end - aligned_offset;
    if copy_length > max_buffer_size {
        return Err(GraphicsError::BufferSize { bytes: copy_length });
    }
    let to_usize =
        |bytes: u64| usize::try_from(bytes).map_err(|_| GraphicsError::BufferSize { bytes });
    Ok(BufferCopyPlan {
        aligned_offset,
        copy_length,
        head: to_usize(offset - aligned_offset)?,
        tail: to_usize(length)?,
    })
}

pub(crate) struct TextureReadback {
    pub(crate) bytes: Vec<u8>,
    pub(crate) plan: TextureCopyPlan,
}

/// Copies the requested texture region into a padded staging buffer, waits for the GPU and
/// returns the raw 256-byte-aligned rows. Callers convert and unpad them with [`to_rgba8`] or
/// [`to_float32`].
pub(crate) async fn read_texture_region(
    target: &RenderTarget,
    gpu: &GraphicsDevice,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<TextureReadback, GraphicsError> {
    validate_region(target.size(), x, y, width, height)?;
    if !target
        .texture
        .usage()
        .contains(horizon_gpu::TextureUsages::COPY_SRC)
    {
        return Err(GraphicsError::ReadbackSource(
            "render target texture is missing COPY_SRC usage".into(),
        ));
    }
    let format = target.format;
    if target.texture.format() != format.texture_format() {
        return Err(GraphicsError::UnsupportedFormat {
            format: format!("{:?}", target.texture.format()),
        });
    }
    let max_buffer_size = gpu.device.limits().max_buffer_size;
    let plan = plan_texture_copy(width, height, format.bytes_per_pixel(), max_buffer_size)?;
    let staging = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
        label: Some("Horizon readback"),
        size: plan.staging_bytes,
        usage: horizon_gpu::BufferUsages::COPY_DST | horizon_gpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.encoder("Horizon readback");
    encoder.copy_texture_to_buffer(
        horizon_gpu::TexelCopyTextureInfo {
            texture: &target.texture,
            mip_level: 0,
            origin: horizon_gpu::Origin3d { x, y, z: 0 },
            aspect: horizon_gpu::TextureAspect::All,
        },
        horizon_gpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: horizon_gpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(plan.aligned_row_bytes as u32),
                rows_per_image: None,
            },
        },
        horizon_gpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let submission = gpu.submit(encoder);
    let bytes = map_staging(gpu, &staging, submission).await?;
    Ok(TextureReadback { bytes, plan })
}

/// Reads `length` bytes at `byte_offset` from `buffer` through a staging buffer.
pub(crate) async fn read_buffer_range(
    gpu: &GraphicsDevice,
    buffer: &horizon_gpu::Buffer,
    byte_offset: u64,
    length: u64,
) -> Result<Vec<u8>, GraphicsError> {
    let readable = buffer.usage().contains(horizon_gpu::BufferUsages::COPY_SRC);
    let max_buffer_size = gpu.device.limits().max_buffer_size;
    let plan = plan_buffer_copy(
        buffer.size(),
        byte_offset,
        length,
        readable,
        max_buffer_size,
    )?;
    let staging = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
        label: Some("Horizon buffer readback"),
        size: plan.copy_length,
        usage: horizon_gpu::BufferUsages::COPY_DST | horizon_gpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.encoder("Horizon buffer readback");
    encoder.copy_buffer_to_buffer(buffer, plan.aligned_offset, &staging, 0, plan.copy_length);
    let submission = gpu.submit(encoder);
    let bytes = map_staging(gpu, &staging, submission).await?;
    let end = plan
        .head
        .checked_add(plan.tail)
        .ok_or(GraphicsError::BufferSize { bytes: length })?;
    bytes
        .get(plan.head..end)
        .map(<[u8]>::to_vec)
        .ok_or_else(|| GraphicsError::BufferRange {
            offset: byte_offset,
            length,
            buffer_size: buffer.size(),
        })
}

/// Maps `staging` for reading and returns its bytes.
///
/// Native devices wait on the submission with a timeout. Browsers cannot wait synchronously
/// (`PollType::Wait` is unsupported on the WebGPU backend), so on `wasm32` this only awaits the
/// map callback: callers must be in an executor on the browser event loop (not a blocking
/// executor) so the browser has a chance to deliver the callback.
async fn map_staging(
    gpu: &GraphicsDevice,
    staging: &horizon_gpu::Buffer,
    submission: Option<horizon_gpu::SubmissionIndex>,
) -> Result<Vec<u8>, GraphicsError> {
    let (tx, rx) = futures_channel::oneshot::channel();
    let slice = staging.slice(..);
    slice.map_async(horizon_gpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    #[cfg(not(target_arch = "wasm32"))]
    gpu.device
        .poll(horizon_gpu::PollType::Wait {
            submission_index: submission,
            timeout: Some(std::time::Duration::from_secs(15)),
        })
        .map_err(|error| GraphicsError::Readback(error.to_string()))?;
    #[cfg(target_arch = "wasm32")]
    let _ = (gpu, submission);
    rx.await
        .map_err(|_| GraphicsError::Readback("device closed".into()))?
        .map_err(|error| GraphicsError::Readback(error.to_string()))?;
    let mapped = slice
        .get_mapped_range()
        .map_err(|error| GraphicsError::Readback(error.to_string()))?;
    let bytes = mapped.to_vec();
    drop(mapped);
    staging.unmap();
    Ok(bytes)
}

fn checked_padded_len(padded: &[u8], plan: TextureCopyPlan) -> Result<usize, GraphicsError> {
    let needed = usize::try_from(plan.staging_bytes).map_err(|_| GraphicsError::BufferSize {
        bytes: plan.staging_bytes,
    })?;
    if padded.len() < needed {
        return Err(GraphicsError::Readback(format!(
            "staging readback returned {} bytes, expected {needed}",
            padded.len()
        )));
    }
    Ok(needed)
}

/// Removes the 256-byte row padding from `padded` and converts every row to sRGB8 `RGBA8`.
///
/// `Rgba8` rows are copied unchanged, matching the reference `ReadPixels` raw copy for 8-bit
/// targets; `Rgba16Float` rows go through [`convert_rgba16f_to_srgb8`] and `Rgb10A2` rows
/// through [`convert_rgb10a2_to_rgba8`].
pub(crate) fn to_rgba8(
    format: TargetFormat,
    padded: &[u8],
    width: u32,
    height: u32,
    plan: TextureCopyPlan,
) -> Result<Vec<u8>, GraphicsError> {
    checked_padded_len(padded, plan)?;
    let row_bytes = usize::try_from(plan.row_bytes).map_err(|_| GraphicsError::BufferSize {
        bytes: plan.row_bytes,
    })?;
    let aligned =
        usize::try_from(plan.aligned_row_bytes).map_err(|_| GraphicsError::BufferSize {
            bytes: plan.aligned_row_bytes,
        })?;
    let out_row = usize::try_from(u64::from(width) * 4).map_err(|_| GraphicsError::BufferSize {
        bytes: u64::from(width) * 4,
    })?;
    let total = out_row
        .checked_mul(height as usize)
        .ok_or(GraphicsError::BufferSize { bytes: u64::MAX })?;
    let mut output = vec![0u8; total];
    for (index, row) in padded
        .chunks_exact(aligned)
        .take(height as usize)
        .enumerate()
    {
        let source = &row[..row_bytes];
        let target = &mut output[index * out_row..(index + 1) * out_row];
        match format {
            TargetFormat::Rgba8 => target.copy_from_slice(source),
            TargetFormat::Rgba16Float => {
                convert_rgba16f_to_srgb8(source, target);
            }
            TargetFormat::Rgb10A2 => {
                convert_rgb10a2_to_rgba8(source, target);
            }
        }
    }
    Ok(output)
}

/// Removes the 256-byte row padding from `padded` and converts every row to unclamped/normalized
/// `RGBA32F` (`4 * width * height` floats).
///
/// `Rgba8` uses normalized bytes (`/ 255`, not sRGB-decoded), `Rgba16Float` keeps unclamped
/// linear values and `Rgb10A2` unpacks normalized channels.
pub(crate) fn to_float32(
    format: TargetFormat,
    padded: &[u8],
    width: u32,
    height: u32,
    plan: TextureCopyPlan,
) -> Result<Vec<f32>, GraphicsError> {
    checked_padded_len(padded, plan)?;
    let row_bytes = usize::try_from(plan.row_bytes).map_err(|_| GraphicsError::BufferSize {
        bytes: plan.row_bytes,
    })?;
    let aligned =
        usize::try_from(plan.aligned_row_bytes).map_err(|_| GraphicsError::BufferSize {
            bytes: plan.aligned_row_bytes,
        })?;
    let out_row = usize::try_from(u64::from(width) * 4).map_err(|_| GraphicsError::BufferSize {
        bytes: u64::from(width) * 4,
    })?;
    let total = out_row
        .checked_mul(height as usize)
        .ok_or(GraphicsError::BufferSize { bytes: u64::MAX })?;
    let mut output = vec![0.0f32; total];
    for (index, row) in padded
        .chunks_exact(aligned)
        .take(height as usize)
        .enumerate()
    {
        let source = &row[..row_bytes];
        let target = &mut output[index * out_row..(index + 1) * out_row];
        match format {
            TargetFormat::Rgba8 => {
                convert_rgba8_to_float32(source, false, target);
            }
            TargetFormat::Rgba16Float => {
                convert_rgba16f_to_float32(source, target);
            }
            TargetFormat::Rgb10A2 => {
                convert_rgb10a2_to_float32(source, target);
            }
        }
    }
    Ok(output)
}
