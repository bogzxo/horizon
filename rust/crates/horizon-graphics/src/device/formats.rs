//! Portable render-target formats and the CPU pixel conversions used for readback.
//!
//! Only formats that are render attachments, samplable and copy sources in core WebGPU are
//! offered. The conversion rules mirror the C# engine's `GraphicsDevice` helpers covered by
//! `Horizon.Tests/Graphics/HdrPipelineTests.cs`, so HDR readback keeps unclamped linear values
//! while sRGB8 output follows the reference clamp/sign/alpha/non-finite behaviour.

/// A color format for an offscreen [`RenderTarget`](crate::RenderTarget) that needs only core
/// WebGPU features.
///
/// Use [`GraphicsDevice::supports_format`](crate::GraphicsDevice::supports_format) or
/// [`GraphicsDevice::choose_target_format`](crate::GraphicsDevice::choose_target_format) to check
/// the actual adapter before creating a target. `Rgba8` is the existing
/// [`RenderTarget::FORMAT`](crate::RenderTarget::FORMAT); `Rgba16Float` is linear with values
/// above 1.0 and below 0.0; `Rgb10A2` packs 10-bit RGB and 2-bit alpha into 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetFormat {
    /// `rgba8unorm`, the existing SDR target format.
    Rgba8,
    /// `rgba16float`, linear half float kept unclamped by rendering and readback.
    Rgba16Float,
    /// `rgb10a2unorm`, 10-bit RGB plus 2-bit alpha packed little endian in one `u32`.
    Rgb10A2,
}

impl TargetFormat {
    /// Every format in preference-free order.
    pub const ALL: [Self; 3] = [Self::Rgba8, Self::Rgba16Float, Self::Rgb10A2];

    /// The underlying WebGPU texture format.
    pub const fn texture_format(self) -> horizon_gpu::TextureFormat {
        match self {
            Self::Rgba8 => horizon_gpu::TextureFormat::Rgba8Unorm,
            Self::Rgba16Float => horizon_gpu::TextureFormat::Rgba16Float,
            Self::Rgb10A2 => horizon_gpu::TextureFormat::Rgb10a2Unorm,
        }
    }

    /// Bytes per pixel in a texture-to-buffer copy.
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::Rgba8 | Self::Rgb10A2 => 4,
            Self::Rgba16Float => 8,
        }
    }

    /// Whether the format stores floating-point values rather than normalized integers.
    pub const fn is_float(self) -> bool {
        matches!(self, Self::Rgba16Float)
    }

    /// The WebGPU format name, used in diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rgba8 => "rgba8unorm",
            Self::Rgba16Float => "rgba16float",
            Self::Rgb10A2 => "rgb10a2unorm",
        }
    }

    /// Returns the target format for one of the three supported WebGPU texture formats.
    pub fn from_texture_format(format: horizon_gpu::TextureFormat) -> Option<Self> {
        match format {
            horizon_gpu::TextureFormat::Rgba8Unorm => Some(Self::Rgba8),
            horizon_gpu::TextureFormat::Rgba16Float => Some(Self::Rgba16Float),
            horizon_gpu::TextureFormat::Rgb10a2Unorm => Some(Self::Rgb10A2),
            _ => None,
        }
    }
}

/// Whether an adapter's format features allow every usage a render target needs: rendering,
/// sampling and copying out for readback.
pub(crate) fn supported_by_features(features: horizon_gpu::TextureFormatFeatures) -> bool {
    let required = horizon_gpu::TextureUsages::RENDER_ATTACHMENT
        | horizon_gpu::TextureUsages::COPY_SRC
        | horizon_gpu::TextureUsages::TEXTURE_BINDING;
    features.allowed_usages.contains(required)
}

/// Decodes an IEEE 754 binary16 bit pattern into `f32`, preserving sign, subnormals,
/// infinities and NaN-ness without a `half` dependency or unsafe code.
pub fn half_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from((bits >> 10) & 0x1F);
    let mantissa = u32::from(bits & 0x03FF);
    let converted = if exponent == 0 {
        if mantissa == 0 {
            sign
        } else {
            // Subnormal half: value = mantissa * 2^-24. Shift until the implicit bit is set
            // and decrement the f32 exponent for every shift.
            let mut mantissa = mantissa;
            let mut exponent = 113u32; // f32 field for 2^-14
            while mantissa & 0x0400 == 0 {
                mantissa <<= 1;
                exponent -= 1;
            }
            sign | (exponent << 23) | ((mantissa & 0x03FF) << 13)
        }
    } else if exponent == 0x1F {
        if mantissa == 0 {
            sign | 0x7F80_0000
        } else {
            // Quiet NaN with the payload kept in the high mantissa bits.
            sign | 0x7FC0_0000 | (mantissa << 13)
        }
    } else {
        sign | ((exponent + 112) << 23) | (mantissa << 13)
    };
    f32::from_bits(converted)
}

/// Converts a linear-light channel to a tone-clipped sRGB byte (IEC 61966-2-1).
///
/// Negative values and NaN become `0`; values at or above `1.0` (including positive infinity)
/// become `255`. Rounding matches `MathF.Round` (ties to even).
pub fn linear_to_srgb_byte(linear: f32) -> u8 {
    if linear.is_nan() || linear <= 0.0 {
        return 0;
    }
    if linear >= 1.0 {
        return 255;
    }
    let srgb = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round_ties_even().clamp(0.0, 255.0) as u8
}

/// Converts an sRGB 8-bit channel byte to linear light (IEC 61966-2-1).
pub fn srgb_byte_to_linear(value: u8) -> f32 {
    let s = f32::from(value) / 255.0;
    if s <= 0.040_45 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Alpha counterpart of [`linear_to_srgb_byte`]: non-finite alpha becomes `0` (including
/// positive infinity, matching the reference), then clamps to `0..=1` before rounding.
fn linear_alpha_to_byte(alpha: f32) -> u8 {
    if !alpha.is_finite() || alpha <= 0.0 {
        0
    } else if alpha >= 1.0 {
        255
    } else {
        (alpha * 255.0).round_ties_even().clamp(0.0, 255.0) as u8
    }
}

/// Converts packed linear-light `RGBA16F` bytes (8 bytes/pixel, little endian) into
/// tone-clipped sRGB `RGBA8` bytes (4 bytes/pixel).
///
/// Converts `min(src.len() / 8, dst.len() / 4)` complete pixels, leaves any remaining output
/// untouched and returns the number of pixels converted.
pub fn convert_rgba16f_to_srgb8(src: &[u8], dst: &mut [u8]) -> usize {
    let pixels = (src.len() / 8).min(dst.len() / 4);
    for index in 0..pixels {
        let source = index * 8;
        let target = index * 4;
        let red = half_to_f32(u16::from_le_bytes([src[source], src[source + 1]]));
        let green = half_to_f32(u16::from_le_bytes([src[source + 2], src[source + 3]]));
        let blue = half_to_f32(u16::from_le_bytes([src[source + 4], src[source + 5]]));
        let alpha = half_to_f32(u16::from_le_bytes([src[source + 6], src[source + 7]]));
        dst[target] = linear_to_srgb_byte(red);
        dst[target + 1] = linear_to_srgb_byte(green);
        dst[target + 2] = linear_to_srgb_byte(blue);
        dst[target + 3] = linear_alpha_to_byte(alpha);
    }
    pixels
}

/// Converts packed `RGBA16F` bytes (8 bytes/pixel, little endian) into unclamped `RGBA32F`
/// floats, preserving HDR values above 1.0, negative scRGB values and non-finite values.
///
/// Converts `min(src.len() / 2, dst.len())` half-float channels and returns that count.
pub fn convert_rgba16f_to_float32(src: &[u8], dst: &mut [f32]) -> usize {
    let channels = (src.len() / 2).min(dst.len());
    for index in 0..channels {
        let source = index * 2;
        dst[index] = half_to_f32(u16::from_le_bytes([src[source], src[source + 1]]));
    }
    channels
}

/// Converts packed `RGB10A2` bytes (4 bytes/pixel; R in bits 0..9, G in 10..19, B in 20..29 and
/// A in 30..31) into `RGBA8` bytes using the reference rounding formula.
///
/// Converts `min(src.len() / 4, dst.len() / 4)` complete pixels and returns that count.
pub fn convert_rgb10a2_to_rgba8(src: &[u8], dst: &mut [u8]) -> usize {
    let pixels = (src.len() / 4).min(dst.len() / 4);
    for index in 0..pixels {
        let source = index * 4;
        let target = index * 4;
        let packed = u32::from_le_bytes([
            src[source],
            src[source + 1],
            src[source + 2],
            src[source + 3],
        ]);
        let red = packed & 0x3FF;
        let green = (packed >> 10) & 0x3FF;
        let blue = (packed >> 20) & 0x3FF;
        let alpha = (packed >> 30) & 0x3;
        dst[target] = ((red * 255 + 511) / 1023) as u8;
        dst[target + 1] = ((green * 255 + 511) / 1023) as u8;
        dst[target + 2] = ((blue * 255 + 511) / 1023) as u8;
        dst[target + 3] = (alpha * 85) as u8;
    }
    pixels
}

/// Converts packed `RGB10A2` bytes into normalized `RGBA32F` floats.
///
/// Converts `min(src.len() / 4, dst.len() / 4)` complete pixels and returns that count.
pub fn convert_rgb10a2_to_float32(src: &[u8], dst: &mut [f32]) -> usize {
    let pixels = (src.len() / 4).min(dst.len() / 4);
    for index in 0..pixels {
        let source = index * 4;
        let target = index * 4;
        let packed = u32::from_le_bytes([
            src[source],
            src[source + 1],
            src[source + 2],
            src[source + 3],
        ]);
        dst[target] = (packed & 0x3FF) as f32 / 1023.0;
        dst[target + 1] = ((packed >> 10) & 0x3FF) as f32 / 1023.0;
        dst[target + 2] = ((packed >> 20) & 0x3FF) as f32 / 1023.0;
        dst[target + 3] = ((packed >> 30) & 0x3) as f32 / 3.0;
    }
    pixels
}

/// Converts `RGBA8` bytes into `RGBA32F` floats.
///
/// With `srgb` set, RGB are decoded to linear light and alpha stays `byte / 255`; without it,
/// every channel is `byte / 255`. Converts `min(src.len() / 4, dst.len() / 4)` pixels and
/// returns that count.
pub fn convert_rgba8_to_float32(src: &[u8], srgb: bool, dst: &mut [f32]) -> usize {
    let pixels = (src.len() / 4).min(dst.len() / 4);
    for index in 0..pixels {
        let source = index * 4;
        let target = index * 4;
        let channel = |byte: u8| {
            if srgb {
                srgb_byte_to_linear(byte)
            } else {
                f32::from(byte) / 255.0
            }
        };
        dst[target] = channel(src[source]);
        dst[target + 1] = channel(src[source + 1]);
        dst[target + 2] = channel(src[source + 2]);
        dst[target + 3] = f32::from(src[source + 3]) / 255.0;
    }
    pixels
}
