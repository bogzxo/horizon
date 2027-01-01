use super::formats::supported_by_features;
use super::readback::{plan_buffer_copy, plan_texture_copy, to_float32, to_rgba8, validate_region};
use super::*;

fn half_bytes(words: &[u16]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn close(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual} (tolerance {tolerance})"
    );
}

#[test]
fn target_formats_map_to_core_webgpu_formats_and_sizes() {
    assert_eq!(RenderTarget::FORMAT, horizon_gpu::TextureFormat::Rgba8Unorm);
    assert_eq!(TargetFormat::Rgba8.texture_format(), RenderTarget::FORMAT);
    assert_eq!(
        TargetFormat::Rgba16Float.texture_format(),
        horizon_gpu::TextureFormat::Rgba16Float
    );
    assert_eq!(
        TargetFormat::Rgb10A2.texture_format(),
        horizon_gpu::TextureFormat::Rgb10a2Unorm
    );

    assert_eq!(TargetFormat::ALL.len(), 3);
    assert_eq!(TargetFormat::Rgba8.bytes_per_pixel(), 4);
    assert_eq!(TargetFormat::Rgba16Float.bytes_per_pixel(), 8);
    assert_eq!(TargetFormat::Rgb10A2.bytes_per_pixel(), 4);
    assert!(!TargetFormat::Rgba8.is_float());
    assert!(TargetFormat::Rgba16Float.is_float());
    assert!(!TargetFormat::Rgb10A2.is_float());
    assert_eq!(TargetFormat::Rgba8.name(), "rgba8unorm");
    assert_eq!(TargetFormat::Rgba16Float.name(), "rgba16float");
    assert_eq!(TargetFormat::Rgb10A2.name(), "rgb10a2unorm");

    for format in TargetFormat::ALL {
        assert_eq!(
            TargetFormat::from_texture_format(format.texture_format()),
            Some(format)
        );
    }
    assert_eq!(
        TargetFormat::from_texture_format(horizon_gpu::TextureFormat::Rgba8UnormSrgb),
        None
    );
    assert_eq!(
        TargetFormat::from_texture_format(horizon_gpu::TextureFormat::Bgra8Unorm),
        None
    );
}

#[test]
fn target_formats_are_renderable_readable_and_sampleable_with_core_features() {
    let required = horizon_gpu::TextureUsages::RENDER_ATTACHMENT
        | horizon_gpu::TextureUsages::COPY_SRC
        | horizon_gpu::TextureUsages::TEXTURE_BINDING;
    for format in TargetFormat::ALL {
        let features = format
            .texture_format()
            .guaranteed_format_features(horizon_gpu::Features::empty());
        assert!(
            supported_by_features(features),
            "{format:?} is missing a target usage: {:?}",
            features.allowed_usages
        );
        assert!(features.allowed_usages.contains(required));
    }

    let full = horizon_gpu::TextureFormatFeatures {
        allowed_usages: required,
        flags: horizon_gpu::TextureFormatFeatureFlags::empty(),
    };
    assert!(supported_by_features(full));
    for missing in [
        horizon_gpu::TextureUsages::RENDER_ATTACHMENT,
        horizon_gpu::TextureUsages::COPY_SRC,
        horizon_gpu::TextureUsages::TEXTURE_BINDING,
    ] {
        let partial = horizon_gpu::TextureFormatFeatures {
            allowed_usages: required.difference(missing),
            flags: horizon_gpu::TextureFormatFeatureFlags::empty(),
        };
        assert!(!supported_by_features(partial), "missing {missing:?}");
    }
}

#[test]
fn linear_srgb_bytes_match_reference_edges() {
    assert_eq!(linear_to_srgb_byte(0.0), 0);
    assert_eq!(linear_to_srgb_byte(-0.0), 0);
    assert_eq!(linear_to_srgb_byte(-0.5), 0);
    assert_eq!(linear_to_srgb_byte(f32::NAN), 0);
    assert_eq!(linear_to_srgb_byte(f32::NEG_INFINITY), 0);
    assert_eq!(linear_to_srgb_byte(1.0), 255);
    assert_eq!(linear_to_srgb_byte(3.5), 255);
    assert_eq!(linear_to_srgb_byte(f32::INFINITY), 255);

    assert!((127..=128).contains(&linear_to_srgb_byte(0.214_041)));
    assert_eq!(linear_to_srgb_byte(0.25), 137);
    assert_eq!(linear_to_srgb_byte(0.5), 188);
    assert_eq!(linear_to_srgb_byte(0.75), 225);

    assert_eq!(srgb_byte_to_linear(0), 0.0);
    close(srgb_byte_to_linear(255), 1.0, 1e-6);
    close(srgb_byte_to_linear(128), 0.215_860_5, 1e-5);
    assert!(srgb_byte_to_linear(10) < 0.003_130_8);
}

#[test]
fn rgba16f_to_srgb8_matches_reference_edges() {
    // Reference pixels from ConvertRgba16FToSrgb8_HandlesLinearMidtonesEdrAndEdgeCases, plus
    // extra alpha edge cases.
    let source = half_bytes(&[
        // Pixel 0: black, mid gray, EDR, half alpha.
        0x0000, 0x32D9, 0x4300, 0x3800,
        // Pixel 1: negative scRGB, NaN, +Infinity, alpha > 1.
        0xB800, 0x7E00, 0x7C00, 0x4000, // Pixel 2: pure SDR white.
        0x3C00, 0x3C00, 0x3C00, 0x3C00,
        // Pixel 3: alpha NaN, +Infinity, -Infinity, negative.
        0x3800, 0x3800, 0x3800, 0x7E00,
        // Pixel 4: alpha +Infinity, -Infinity, negative, tiny positive.
        0x3800, 0x3800, 0x3800, 0x7C00, 0x3800, 0x3800, 0x3800, 0xFC00, 0x3800, 0x3800, 0x3800,
        0xB800, 0x3800, 0x3800, 0x3800, 0x0001,
    ]);
    let mut destination = vec![0u8; source.len() / 2];
    assert_eq!(convert_rgba16f_to_srgb8(&source, &mut destination), 8);

    // Pixel 0.
    assert_eq!(destination[0], 0);
    assert!((127..=128).contains(&destination[1]));
    assert_eq!(destination[2], 255);
    assert!((127..=128).contains(&destination[3]));
    // Pixel 1.
    assert_eq!(&destination[4..8], &[0, 0, 255, 255]);
    // Pixel 2.
    assert_eq!(&destination[8..12], &[255, 255, 255, 255]);
    // Non-finite alpha becomes 0 even for +Infinity, matching the reference; -Infinity and
    // negative alpha also become 0; tiny positive alpha rounds to 0.
    assert_eq!(destination[15], 0);
    assert_eq!(destination[19], 0);
    assert_eq!(destination[23], 0);
    assert_eq!(destination[27], 0);
    assert_eq!(destination[31], 0);
}

#[test]
fn rgba16f_to_srgb8_converts_only_complete_pixels_that_fit() {
    let source = half_bytes(&[
        0x3C00, 0x3C00, 0x3C00, 0x3C00, // white
        0x0000, 0x0000, 0x0000, 0x0000, // black
    ]);
    let mut one_pixel = [0xAAu8; 4];
    assert_eq!(convert_rgba16f_to_srgb8(&source, &mut one_pixel), 1);
    assert_eq!(one_pixel, [255, 255, 255, 255]);

    let mut roomy = [0xAAu8; 12];
    assert_eq!(convert_rgba16f_to_srgb8(&source, &mut roomy), 2);
    assert_eq!(&roomy[..8], &[255, 255, 255, 255, 0, 0, 0, 0]);
    assert_eq!(&roomy[8..], &[0xAA; 4]);

    // A partial source pixel is not converted.
    let truncated = half_bytes(&[0x3C00, 0x3C00, 0x3C00]);
    let mut untouched = [0xAAu8; 4];
    assert_eq!(convert_rgba16f_to_srgb8(&truncated, &mut untouched), 0);
    assert_eq!(untouched, [0xAA; 4]);
}

#[test]
fn half_decoding_and_rgba16f_to_float32_preserve_unclamped_and_specials() {
    assert_eq!(half_to_f32(0x0000), 0.0);
    assert!(half_to_f32(0x8000).is_sign_negative());
    assert_eq!(half_to_f32(0x3C00), 1.0);
    assert_eq!(half_to_f32(0x7BFF), 65504.0);
    assert_eq!(half_to_f32(0x7C00), f32::INFINITY);
    assert_eq!(half_to_f32(0xFC00), f32::NEG_INFINITY);
    assert!(half_to_f32(0x7E00).is_nan());
    close(half_to_f32(0x0400), 2.0f32.powi(-14), 1e-12);
    close(half_to_f32(0x0001), 2.0f32.powi(-24), 1e-15);

    let source = half_bytes(&[
        0x4400, 0x4A40, 0xB400, 0x3C00, // 4.0, 12.5, -0.25, 1.0
        0x0000, 0x3800, 0x4080, 0x3A00, // 0.0, 0.5, 2.25, 0.75
        0x8000, 0x0001, 0x7C00, 0x7E00, // -0.0, subnormal, +Inf, NaN
    ]);
    let mut floats = [0.0f32; 12];
    assert_eq!(convert_rgba16f_to_float32(&source, &mut floats), 12);
    assert_eq!(&floats[..4], &[4.0, 12.5, -0.25, 1.0]);
    assert_eq!(&floats[4..8], &[0.0, 0.5, 2.25, 0.75]);
    assert!(floats[8] == 0.0 && floats[8].is_sign_negative());
    close(floats[9], 2.0f32.powi(-24), 1e-15);
    assert_eq!(floats[10], f32::INFINITY);
    assert!(floats[11].is_nan());

    // Channels = min(src / 2, dst.len()); trailing destination values stay untouched.
    let mut partial = [99.0f32; 2];
    assert_eq!(convert_rgba16f_to_float32(&source, &mut partial), 2);
    assert_eq!(partial, [4.0, 12.5]);
    let mut roomy = [99.0f32; 14];
    assert_eq!(convert_rgba16f_to_float32(&source, &mut roomy), 12);
    assert_eq!(&roomy[12..], &[99.0, 99.0]);
}

#[test]
fn rgb10a2_unpacks_reference_channels() {
    let p0 = 1023u32 | (512u32 << 10) | (0u32 << 20) | (3u32 << 30);
    let p1 = 0u32 | (1023u32 << 10) | (256u32 << 20) | (1u32 << 30);
    let p2 = 511u32 | (0u32 << 10) | (1023u32 << 20) | (2u32 << 30);
    let packed: Vec<u8> = [p0, p1, p2]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();

    let mut rgba8 = [0xAAu8; 12];
    assert_eq!(convert_rgb10a2_to_rgba8(&packed, &mut rgba8), 3);
    assert_eq!(rgba8, [255, 128, 0, 255, 0, 255, 64, 85, 127, 0, 255, 170]);

    let mut floats = [0.0f32; 12];
    assert_eq!(convert_rgb10a2_to_float32(&packed, &mut floats), 3);
    close(floats[0], 1.0, 1e-6);
    close(floats[1], 512.0 / 1023.0, 1e-6);
    close(floats[2], 0.0, 1e-6);
    close(floats[3], 1.0, 1e-6);
    close(floats[4], 0.0, 1e-6);
    close(floats[5], 1.0, 1e-6);
    close(floats[6], 256.0 / 1023.0, 1e-6);
    close(floats[7], 1.0 / 3.0, 1e-6);
    close(floats[8], 511.0 / 1023.0, 1e-6);
    close(floats[9], 0.0, 1e-6);
    close(floats[10], 1.0, 1e-6);
    close(floats[11], 2.0 / 3.0, 1e-6);

    // Complete pixels only; trailing destination values stay untouched.
    let mut one = [0xAAu8; 6];
    assert_eq!(convert_rgb10a2_to_rgba8(&packed, &mut one), 1);
    assert_eq!(&one[..4], &[255, 128, 0, 255]);
    assert_eq!(&one[4..], &[0xAA, 0xAA]);
    let mut short_float = [99.0f32; 6];
    assert_eq!(convert_rgb10a2_to_float32(&packed, &mut short_float), 1);
    close(short_float[0], 1.0, 1e-6);
    assert_eq!(&short_float[..4], &floats[..4]);
    assert_eq!(&short_float[4..], &[99., 99.]);
}

#[test]
fn rgba8_to_float32_normalizes_and_decodes_srgb() {
    let source = [0u8, 255, 128, 0, 255, 0, 64, 128];
    let mut linear = [0.0f32; 8];
    assert_eq!(convert_rgba8_to_float32(&source, false, &mut linear), 2);
    assert_eq!(linear[0], 0.0);
    assert_eq!(linear[1], 1.0);
    close(linear[2], 128.0 / 255.0, 1e-6);
    assert_eq!(linear[3], 0.0);
    assert_eq!(linear[4], 1.0);
    assert_eq!(linear[5], 0.0);
    close(linear[6], 64.0 / 255.0, 1e-6);
    close(linear[7], 128.0 / 255.0, 1e-6);

    let mut decoded = [0.0f32; 8];
    assert_eq!(convert_rgba8_to_float32(&source, true, &mut decoded), 2);
    close(decoded[0], 0.0, 1e-6);
    close(decoded[1], 1.0, 1e-6);
    close(decoded[2], srgb_byte_to_linear(128), 1e-6);
    // Alpha is never sRGB-decoded.
    close(decoded[3], 0.0, 1e-6);
    close(decoded[4], 1.0, 1e-6);
    close(decoded[5], 0.0, 1e-6);
    close(decoded[6], srgb_byte_to_linear(64), 1e-6);
    close(decoded[7], 128.0 / 255.0, 1e-6);
}

#[test]
fn texture_copy_plan_uses_256_byte_rows_and_checks_the_buffer_limit() {
    let plan = plan_texture_copy(17, 16, 4, u64::MAX).unwrap();
    assert_eq!(plan.row_bytes, 68);
    assert_eq!(plan.aligned_row_bytes, 256);
    assert_eq!(plan.staging_bytes, 4096);

    let plan = plan_texture_copy(64, 3, 4, u64::MAX).unwrap();
    assert_eq!(plan.row_bytes, 256);
    assert_eq!(plan.aligned_row_bytes, 256);
    assert_eq!(plan.staging_bytes, 768);

    let plan = plan_texture_copy(1, 1, 8, u64::MAX).unwrap();
    assert_eq!(plan.row_bytes, 8);
    assert_eq!(plan.aligned_row_bytes, 256);
    assert_eq!(plan.staging_bytes, 256);

    let plan = plan_texture_copy(33, 2, 8, u64::MAX).unwrap();
    assert_eq!(plan.row_bytes, 264);
    assert_eq!(plan.aligned_row_bytes, 512);
    assert_eq!(plan.staging_bytes, 1024);
    assert_eq!(plan.aligned_row_bytes % 256, 0);

    match plan_texture_copy(17, 16, 4, 4095) {
        Err(GraphicsError::BufferSize { bytes }) => assert_eq!(bytes, 4096),
        other => panic!("expected BufferSize, got {other:?}"),
    }
    match plan_texture_copy(u32::MAX, 1, 8, u64::MAX) {
        Err(GraphicsError::BufferSize { .. }) => {}
        other => panic!("expected BufferSize, got {other:?}"),
    }
}

#[test]
fn texture_region_validation_rejects_out_of_bounds_and_overflow() {
    let size = [17, 16];
    assert!(validate_region(size, 0, 0, 17, 16).is_ok());
    assert!(validate_region(size, 16, 15, 1, 1).is_ok());
    assert!(validate_region(size, 16, 0, 0, 1).is_ok());

    for (x, y, width, height) in [
        (17, 0, 1, 1),
        (0, 16, 1, 1),
        (10, 10, 8, 1),
        (0, 0, 18, 1),
        (u32::MAX, 0, 1, 1),
        (u32::MAX, 0, u32::MAX, 1),
        (0, u32::MAX, 1, 2),
    ] {
        match validate_region(size, x, y, width, height) {
            Err(GraphicsError::Region {
                x: actual_x,
                y: actual_y,
                width: actual_width,
                height: actual_height,
                texture_width,
                texture_height,
            }) => {
                assert_eq!(actual_x, x);
                assert_eq!(actual_y, y);
                assert_eq!(actual_width, width);
                assert_eq!(actual_height, height);
                assert_eq!((texture_width, texture_height), (17, 16));
            }
            other => panic!("expected Region error for {x},{y} {width}x{height}, got {other:?}"),
        }
    }
}

#[test]
fn buffer_copy_plan_validates_range_alignment_and_readability() {
    let plan = plan_buffer_copy(64, 0, 64, true, u64::MAX).unwrap();
    assert_eq!((plan.aligned_offset, plan.copy_length), (0, 64));
    assert_eq!((plan.head, plan.tail), (0, 64));

    let plan = plan_buffer_copy(64, 1, 4, true, u64::MAX).unwrap();
    assert_eq!((plan.aligned_offset, plan.copy_length), (0, 8));
    assert_eq!((plan.head, plan.tail), (1, 4));

    let plan = plan_buffer_copy(64, 3, 1, true, u64::MAX).unwrap();
    assert_eq!((plan.aligned_offset, plan.copy_length), (0, 4));
    assert_eq!((plan.head, plan.tail), (3, 1));

    let plan = plan_buffer_copy(64, 63, 1, true, u64::MAX).unwrap();
    assert_eq!((plan.aligned_offset, plan.copy_length), (60, 4));
    assert_eq!((plan.head, plan.tail), (3, 1));

    for (offset, length) in [
        (60, 5),
        (64, 1),
        (u64::MAX, 1),
        (0, u64::MAX),
        (u64::MAX - 1, 4),
    ] {
        match plan_buffer_copy(64, offset, length, true, u64::MAX) {
            Err(GraphicsError::BufferRange {
                offset: actual_offset,
                length: actual_length,
                buffer_size,
            }) => {
                assert_eq!(
                    (actual_offset, actual_length, buffer_size),
                    (offset, length, 64)
                );
            }
            other => panic!("expected BufferRange for {offset}+{length}, got {other:?}"),
        }
    }

    // A final partial 4-byte copy cannot stay inside a buffer whose size is not copy-aligned.
    match plan_buffer_copy(10, 8, 2, true, u64::MAX) {
        Err(GraphicsError::BufferRange { buffer_size, .. }) => assert_eq!(buffer_size, 10),
        other => panic!("expected BufferRange, got {other:?}"),
    }

    match plan_buffer_copy(64, 0, 4, false, u64::MAX) {
        Err(GraphicsError::ReadbackSource(message)) => {
            assert!(message.contains("COPY_SRC"), "{message}");
        }
        other => panic!("expected ReadbackSource, got {other:?}"),
    }

    match plan_buffer_copy(64, 0, 8, true, 4) {
        Err(GraphicsError::BufferSize { bytes }) => assert_eq!(bytes, 8),
        other => panic!("expected BufferSize, got {other:?}"),
    }
}

#[test]
fn row_conversion_unpads_256_byte_rows_for_every_format() {
    // RGBA8: two rows of two pixels, with 0xAA padding after each 8-byte row.
    let plan = plan_texture_copy(2, 2, 4, u64::MAX).unwrap();
    assert_eq!(
        (plan.row_bytes, plan.aligned_row_bytes, plan.staging_bytes),
        (8, 256, 512)
    );
    let mut padded = vec![0xAAu8; 512];
    padded[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    padded[256..264].copy_from_slice(&[9, 10, 11, 12, 13, 14, 15, 16]);
    let rgba8 = to_rgba8(TargetFormat::Rgba8, &padded, 2, 2, plan).unwrap();
    assert_eq!(
        rgba8,
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
    );
    let floats = to_float32(TargetFormat::Rgba8, &padded, 2, 2, plan).unwrap();
    assert_eq!(floats.len(), 16);
    close(floats[0], 1.0 / 255.0, 1e-7);
    close(floats[15], 16.0 / 255.0, 1e-7);

    // Rgb10A2: two rows of one pixel each; padding ignored and values unpacked.
    let plan10 = plan_texture_copy(1, 2, 4, u64::MAX).unwrap();
    assert_eq!(
        (
            plan10.row_bytes,
            plan10.aligned_row_bytes,
            plan10.staging_bytes
        ),
        (4, 256, 512)
    );
    let p0 = 1023u32 | (512u32 << 10) | (0u32 << 20) | (3u32 << 30);
    let p1 = 0u32 | (1023u32 << 10) | (256u32 << 20) | (1u32 << 30);
    let mut padded10 = vec![0xAAu8; 512];
    padded10[..4].copy_from_slice(&p0.to_le_bytes());
    padded10[256..260].copy_from_slice(&p1.to_le_bytes());
    let rgba8 = to_rgba8(TargetFormat::Rgb10A2, &padded10, 1, 2, plan10).unwrap();
    assert_eq!(rgba8, [255, 128, 0, 255, 0, 255, 64, 85]);
    let floats = to_float32(TargetFormat::Rgb10A2, &padded10, 1, 2, plan10).unwrap();
    assert_eq!(floats.len(), 8);
    close(floats[1], 512.0 / 1023.0, 1e-6);
    close(floats[7], 1.0 / 3.0, 1e-6);

    // Rgba16Float: two rows of two pixels; padding ignored, HDR/negative preserved.
    let plan16 = plan_texture_copy(2, 2, 8, u64::MAX).unwrap();
    assert_eq!(
        (
            plan16.row_bytes,
            plan16.aligned_row_bytes,
            plan16.staging_bytes
        ),
        (16, 256, 512)
    );
    let row0 = half_bytes(&[
        0x0000, 0x3800, 0x4000, 0x3C00, 0x4400, 0xB400, 0x7C00, 0x7E00,
    ]);
    let row1 = half_bytes(&[
        0x3400, 0x3A00, 0x0000, 0x3800, 0x32D9, 0x3C00, 0x8000, 0x3E00,
    ]);
    let mut padded16 = vec![0xAAu8; 512];
    padded16[..16].copy_from_slice(&row0);
    padded16[256..272].copy_from_slice(&row1);
    let rgba8 = to_rgba8(TargetFormat::Rgba16Float, &padded16, 2, 2, plan16).unwrap();
    // 0.0, 0.5, 2.0, 1.0 | 4.0, -0.25, +Inf, NaN alpha
    assert_eq!(&rgba8[..8], &[0, 188, 255, 255, 255, 0, 255, 0]);
    // 0.25, 0.75, 0.0, 0.5
    assert_eq!(&rgba8[8..12], &[137, 225, 0, 128]);
    // 0.214, 1.0, -0.0, 1.5
    assert!((127..=128).contains(&rgba8[12]));
    assert_eq!(&rgba8[13..16], &[255, 0, 255]);
    let floats = to_float32(TargetFormat::Rgba16Float, &padded16, 2, 2, plan16).unwrap();
    assert_eq!(floats.len(), 16);
    assert_eq!(&floats[..4], &[0.0, 0.5, 2.0, 1.0]);
    assert_eq!(&floats[4..6], &[4.0, -0.25]);
    assert_eq!(floats[6], f32::INFINITY);
    assert!(floats[7].is_nan());
    assert_eq!(&floats[8..12], &[0.25, 0.75, 0.0, 0.5]);
    assert_eq!(floats[13], 1.0);
    assert!(floats[14] == 0.0 && floats[14].is_sign_negative());
    assert_eq!(floats[15], 1.5);

    // A staging buffer shorter than the plan is rejected instead of returning partial rows.
    match to_rgba8(TargetFormat::Rgba8, &padded[..500], 2, 2, plan) {
        Err(GraphicsError::Readback(message)) => {
            assert!(message.contains("expected 512"), "{message}")
        }
        other => panic!("expected Readback error, got {other:?}"),
    }
    match to_float32(TargetFormat::Rgba16Float, &padded16[..500], 2, 2, plan16) {
        Err(GraphicsError::Readback(_)) => {}
        other => panic!("expected Readback error, got {other:?}"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod gpu {
    use super::*;

    fn upload_rows(
        gpu: &GraphicsDevice,
        texture: &horizon_gpu::Texture,
        width: u32,
        height: u32,
        bytes_per_pixel: u32,
        rows: &[u8],
    ) {
        let row_bytes = (width * bytes_per_pixel) as usize;
        assert_eq!(rows.len(), row_bytes * height as usize);
        let aligned = row_bytes.next_multiple_of(horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
        let mut padded = vec![0xAAu8; aligned * height as usize];
        for (index, row) in rows.chunks_exact(row_bytes).enumerate() {
            padded[index * aligned..index * aligned + row_bytes].copy_from_slice(row);
        }
        gpu.queue.write_texture(
            horizon_gpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: horizon_gpu::Origin3d::ZERO,
                aspect: horizon_gpu::TextureAspect::All,
            },
            &padded,
            horizon_gpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(aligned as u32),
                rows_per_image: None,
            },
            horizon_gpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn readback_target(
        gpu: &GraphicsDevice,
        width: u32,
        height: u32,
        format: TargetFormat,
    ) -> RenderTarget {
        let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("Horizon test readback"),
            size: horizon_gpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format: format.texture_format(),
            usage: horizon_gpu::TextureUsages::COPY_DST
                | horizon_gpu::TextureUsages::COPY_SRC
                | horizon_gpu::TextureUsages::TEXTURE_BINDING
                | horizon_gpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        RenderTarget {
            texture,
            view,
            format,
        }
    }

    #[test]
    #[ignore = "requires a WebGPU adapter"]
    fn gpu_device_formats_and_readback() {
        assert_eq!(
            std::env::var("HORIZON_GPU_TEST").as_deref(),
            Ok("1"),
            "set HORIZON_GPU_TEST=1 to run hardware checks"
        );
        pollster::block_on(async {
            let gpu = GraphicsDevice::headless().await.unwrap();

            // Existing RGBA8 API still creates the same format.
            let old_target = gpu.target(4, 4).unwrap();
            assert_eq!(old_target.format(), RenderTarget::FORMAT);
            assert_eq!(old_target.target_format(), TargetFormat::Rgba8);
            assert_eq!(old_target.size(), [4, 4]);

            // Format choice follows caller preference and rejects an empty list.
            for format in TargetFormat::ALL {
                assert!(gpu.supports_format(format), "{format:?} unsupported");
                assert_eq!(gpu.choose_target_format(&[format]).unwrap(), format);
            }
            assert_eq!(
                gpu.choose_target_format(&[TargetFormat::Rgba16Float, TargetFormat::Rgba8])
                    .unwrap(),
                TargetFormat::Rgba16Float
            );
            assert_eq!(
                gpu.choose_target_format(&[TargetFormat::Rgba8, TargetFormat::Rgb10A2])
                    .unwrap(),
                TargetFormat::Rgba8
            );
            match gpu.choose_target_format(&[]) {
                Err(GraphicsError::UnsupportedFormat { .. }) => {}
                other => panic!("expected UnsupportedFormat, got {other:?}"),
            }
            match gpu.target_with_format(0, 4, TargetFormat::Rgba16Float) {
                Err(GraphicsError::Size { .. }) => {}
                Err(other) => panic!("expected Size error, got {other:?}"),
                Ok(_) => panic!("accepted zero-width target"),
            }

            // Every format is a real render attachment and converts back through both readbacks.
            let clear = horizon_gpu::Color {
                r: 0.25,
                g: 0.375,
                b: 0.75,
                a: 1.0,
            };
            for format in TargetFormat::ALL {
                let target = gpu.target_with_format(5, 3, format).unwrap();
                assert_eq!(target.size(), [5, 3]);
                assert_eq!(target.target_format(), format);
                assert_eq!(target.format(), format.texture_format());

                let mut encoder = gpu.encoder("Horizon format clear");
                {
                    let _pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                        label: Some("Horizon format clear"),
                        color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                            view: target.view(),
                            resolve_target: None,
                            ops: horizon_gpu::Operations {
                                load: horizon_gpu::LoadOp::Clear(clear),
                                store: horizon_gpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        ..Default::default()
                    });
                }
                gpu.submit(encoder);

                let expected_rgba8: [u8; 4] = match format {
                    TargetFormat::Rgba8 | TargetFormat::Rgb10A2 => [64, 96, 191, 255],
                    TargetFormat::Rgba16Float => [
                        linear_to_srgb_byte(0.25),
                        linear_to_srgb_byte(0.375),
                        linear_to_srgb_byte(0.75),
                        255,
                    ],
                };
                let pixels = target.read_rgba(&gpu).await.unwrap();
                assert_eq!(pixels.len(), 5 * 3 * 4);
                for pixel in pixels.chunks_exact(4) {
                    assert_eq!(pixel, expected_rgba8, "{format:?}");
                }

                let floats = target.read_rgba_float(&gpu).await.unwrap();
                assert_eq!(floats.len(), 5 * 3 * 4);
                let expected_float: [f32; 4] = match format {
                    TargetFormat::Rgba8 => [64.0 / 255.0, 96.0 / 255.0, 191.0 / 255.0, 1.0],
                    TargetFormat::Rgba16Float => [0.25, 0.375, 0.75, 1.0],
                    TargetFormat::Rgb10A2 => [256.0 / 1023.0, 384.0 / 1023.0, 767.0 / 1023.0, 1.0],
                };
                for pixel in floats.chunks_exact(4) {
                    for (actual, expected) in pixel.iter().zip(expected_float) {
                        close(*actual, expected, 1e-6);
                    }
                }

                // Bounded region readback strips 256-byte rows and validates its bounds.
                let region = target.read_rgba_region(&gpu, 1, 1, 2, 1).await.unwrap();
                assert_eq!(region, [expected_rgba8, expected_rgba8].concat());
                let region_float = target
                    .read_rgba_float_region(&gpu, 1, 2, 2, 1)
                    .await
                    .unwrap();
                assert_eq!(region_float.len(), 2 * 4);
                close(region_float[0], expected_float[0], 1e-6);
                close(region_float[1], expected_float[1], 1e-6);
                assert!(
                    target
                        .read_rgba_region(&gpu, 0, 0, 0, 1)
                        .await
                        .unwrap()
                        .is_empty()
                );
                assert!(
                    target
                        .read_rgba_float_region(&gpu, 0, 0, 1, 0)
                        .await
                        .unwrap()
                        .is_empty()
                );
                match target.read_rgba_region(&gpu, 4, 2, 2, 2).await {
                    Err(GraphicsError::Region {
                        x: 4,
                        y: 2,
                        width: 2,
                        height: 2,
                        texture_width: 5,
                        texture_height: 3,
                    }) => {}
                    other => panic!("expected Region error, got {other:?}"),
                }
            }

            // Exact conversion edge values from raw uploaded texels.
            let float_target = readback_target(&gpu, 3, 2, TargetFormat::Rgba16Float);
            let row0 = half_bytes(&[
                0x0000, 0x32D9, 0x4300, 0x3800, 0xB800, 0x7E00, 0x7C00, 0x4000, 0x3C00, 0x3C00,
                0x3C00, 0x3C00,
            ]);
            let row1 = half_bytes(&[
                0x4400, 0x4A40, 0xB400, 0x3C00, 0x8000, 0x0001, 0x7BFF, 0x3400, 0x3800, 0x3555,
                0x0000, 0x7E00,
            ]);
            let mut rows = Vec::new();
            rows.extend_from_slice(&row0);
            rows.extend_from_slice(&row1);
            upload_rows(&gpu, &float_target.texture, 3, 2, 8, &rows);
            let rgba8 = float_target.read_rgba(&gpu).await.unwrap();
            assert_eq!(rgba8[0], 0);
            assert!((127..=128).contains(&rgba8[1]));
            assert_eq!(rgba8[2], 255);
            assert!((127..=128).contains(&rgba8[3]));
            assert_eq!(&rgba8[4..8], &[0, 0, 255, 255]);
            assert_eq!(&rgba8[8..12], &[255, 255, 255, 255]);
            assert_eq!(&rgba8[12..16], &[255, 255, 0, 255]);
            assert_eq!(&rgba8[16..20], &[0, 0, 255, 64]);
            assert_eq!(
                &rgba8[20..24],
                &[
                    linear_to_srgb_byte(0.5),
                    linear_to_srgb_byte(half_to_f32(0x3555)),
                    0,
                    0
                ]
            );

            let floats = float_target.read_rgba_float(&gpu).await.unwrap();
            assert_eq!(floats[0], 0.0);
            assert_eq!(floats[1], half_to_f32(0x32D9));
            assert_eq!(floats[2], 3.5);
            assert_eq!(floats[3], 0.5);
            assert_eq!(floats[4], -0.5);
            assert!(floats[5].is_nan());
            assert_eq!(floats[6], f32::INFINITY);
            assert_eq!(floats[7], 2.0);
            assert_eq!(floats[8..12], [1.0, 1.0, 1.0, 1.0]);
            assert_eq!(floats[12..15], [4.0, 12.5, -0.25]);
            assert_eq!(floats[15], 1.0);
            assert!(floats[16] == 0.0 && floats[16].is_sign_negative());
            assert_eq!(floats[17], half_to_f32(0x0001));
            assert_eq!(floats[18], 65504.0);
            assert_eq!(floats[19], 0.25);
            assert_eq!(floats[20], 0.5);
            assert_eq!(floats[21], half_to_f32(0x3555));
            assert_eq!(floats[22], 0.0);
            assert!(floats[23].is_nan());

            // Region readback crossing rows keeps row order and drops padding.
            let region = float_target
                .read_rgba_region(&gpu, 1, 0, 2, 2)
                .await
                .unwrap();
            assert_eq!(region.len(), 2 * 2 * 4);
            assert_eq!(&region[..4], &rgba8[4..8]);
            assert_eq!(&region[4..8], &rgba8[8..12]);
            assert_eq!(&region[8..12], &rgba8[16..20]);
            assert_eq!(&region[12..16], &rgba8[20..24]);
            let region_float = float_target
                .read_rgba_float_region(&gpu, 1, 1, 2, 1)
                .await
                .unwrap();
            assert_eq!(region_float.len(), 2 * 4);
            assert_eq!(region_float[0], half_to_f32(0x8000));
            assert_eq!(region_float[4], 0.5);

            let packed_target = readback_target(&gpu, 3, 1, TargetFormat::Rgb10A2);
            let p0 = 1023u32 | (512u32 << 10) | (0u32 << 20) | (3u32 << 30);
            let p1 = 0u32 | (1023u32 << 10) | (256u32 << 20) | (1u32 << 30);
            let p2 = 511u32 | (0u32 << 10) | (1023u32 << 20) | (2u32 << 30);
            let packed: Vec<u8> = [p0, p1, p2]
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect();
            upload_rows(&gpu, &packed_target.texture, 3, 1, 4, &packed);
            assert_eq!(
                packed_target.read_rgba(&gpu).await.unwrap(),
                [255, 128, 0, 255, 0, 255, 64, 85, 127, 0, 255, 170]
            );
            let floats = packed_target.read_rgba_float(&gpu).await.unwrap();
            close(floats[0], 1.0, 1e-6);
            close(floats[1], 512.0 / 1023.0, 1e-6);
            close(floats[7], 1.0 / 3.0, 1e-6);
            assert_eq!(floats.len(), 12);

            let rgba_target = readback_target(&gpu, 3, 1, TargetFormat::Rgba8);
            upload_rows(
                &gpu,
                &rgba_target.texture,
                3,
                1,
                4,
                &[1, 2, 3, 4, 10, 20, 30, 128, 255, 255, 255, 0],
            );
            assert_eq!(
                rgba_target.read_rgba(&gpu).await.unwrap(),
                [1, 2, 3, 4, 10, 20, 30, 128, 255, 255, 255, 0]
            );
            let floats = rgba_target.read_rgba_float(&gpu).await.unwrap();
            close(floats[0], 1.0 / 255.0, 1e-6);
            close(floats[3], 4.0 / 255.0, 1e-6);
            close(floats[7], 128.0 / 255.0, 1e-6);
            assert_eq!(floats.len(), 12);

            // Bounded byte-range readback of a GPU buffer, including unaligned ranges.
            let data: Vec<u8> = (0..96u32).map(|index| (index * 7 + 3) as u8).collect();
            let buffer = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("Horizon test buffer readback"),
                size: data.len() as u64,
                usage: horizon_gpu::BufferUsages::COPY_SRC | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            gpu.queue.write_buffer(&buffer, 0, &data);
            assert_eq!(gpu.read_buffer(&buffer, 0, 96).await.unwrap(), data);
            assert_eq!(gpu.read_buffer(&buffer, 3, 5).await.unwrap(), data[3..8]);
            assert_eq!(gpu.read_buffer(&buffer, 1, 1).await.unwrap(), data[1..2]);
            assert_eq!(gpu.read_buffer(&buffer, 92, 4).await.unwrap(), data[92..96]);
            assert_eq!(gpu.read_buffer(&buffer, 93, 3).await.unwrap(), data[93..96]);
            assert!(gpu.read_buffer(&buffer, 96, 0).await.unwrap().is_empty());
            assert!(gpu.read_buffer(&buffer, 100, 0).await.unwrap().is_empty());

            for (offset, length) in [(97, 1), (92, 5), (u64::MAX, 1), (u64::MAX - 1, 4)] {
                match gpu.read_buffer(&buffer, offset, length).await {
                    Err(GraphicsError::BufferRange {
                        offset: actual_offset,
                        length: actual_length,
                        buffer_size,
                    }) => {
                        assert_eq!(
                            (actual_offset, actual_length, buffer_size),
                            (offset, length, 96)
                        );
                    }
                    other => panic!("expected BufferRange for {offset}+{length}, got {other:?}"),
                }
            }

            let unreadable = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("Horizon test unreadable buffer"),
                size: 16,
                usage: horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            match gpu.read_buffer(&unreadable, 0, 4).await {
                Err(GraphicsError::ReadbackSource(message)) => {
                    assert!(message.contains("COPY_SRC"), "{message}");
                }
                other => panic!("expected ReadbackSource, got {other:?}"),
            }
            assert!(gpu.read_buffer(&unreadable, 0, 0).await.unwrap().is_empty());
        });
    }
}

/// The device of the 3D renderer, and that nobody else gets any of it.
#[cfg(not(target_arch = "wasm32"))]
mod device_3d {
    use super::super::*;
    use crate::{Canvas, HardwareRaster, Rect, Renderer2D, SoftwareRaster};

    /// Looks for the word in the sources of this crate, comment lines left out. Whoever adds a module here has read
    /// "Unsafe code" in rust/CONTRIBUTING.md.
    #[test]
    fn unsafe_is_only_where_it_is_allowed() {
        const ALLOWED: [(&str, &str); 5] = [
            ("cpu_vulkan.rs", "std::env::set_var(name, value)"),
            ("experimental.rs", "ExperimentalFeatures::enabled()"),
            ("heap.rs", "HeapSummary(GetProcessHeap(), 0, &mut found)"),
            ("pipeline_store.rs", "let cache = "),
            ("trusted.rs", "create_shader_module_trusted(shader, checks)"),
        ];
        const WORD: &str = concat!("un", "safe");
        fn visit(folder: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
                        let words = line.split(|c: char| !(c.is_alphanumeric() || c == '_'));
                        let name = path.file_name().unwrap().to_string_lossy();
                        found.extend(words.filter(|w| *w == WORD).map(|_| format!("{name}: {line}")));
                        if line.contains(concat!("allow(un", "safe_code)")) {
                            assert!(ALLOWED.iter().any(|(file, _)| *file == name), "{name}: {line}");
                        }
                    }
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut found = Vec::new();
        for folder in ["src", "tests"] {
            visit(&root.join(folder), &mut found);
        }
        found.sort();
        assert_eq!(found.len(), ALLOWED.len(), "{found:#?}");
        for (line, (file, call)) in found.iter().zip(ALLOWED) {
            assert!(line.starts_with(&format!("{file}: ")) && line.contains(call), "{line}");
        }
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        assert!(manifest.contains(concat!("un", "safe_code = \"deny\"")));
    }

    fn needs_opt_in() {
        assert_eq!(
            std::env::var("HORIZON_GPU_TEST").as_deref(),
            Ok("1"),
            "set HORIZON_GPU_TEST=1 to run hardware checks"
        );
    }

    /// They are off on Metal, see `Caps3D::that_work_on`.
    fn needs_mesh_shaders() {
        needs_opt_in();
        if cfg!(target_os = "macos") {
            assert_eq!(std::env::var("HORIZON_METAL_MESH").as_deref(), Ok("1"), "set HORIZON_METAL_MESH=1");
        }
    }

    /// Runs the named test again in a process of its own and says whether this is that process.
    /// Which libraries a process has loaded can only be told apart that way, and once DXC is loaded,
    /// Windows hands it to everyone who asks for it by name.
    #[cfg(windows)]
    fn alone(test: &str) -> bool {
        const CHILD: &str = "HORIZON_GPU_TEST_ALONE";
        needs_opt_in();
        if std::env::var(CHILD).as_deref() == Ok(test) {
            return true;
        }
        let path = format!("device::tests::device_3d::{test}");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&path, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(CHILD, test)
            // These processes check Windows' default adapter and explicit
            // DX12/Vulkan selections, independent of the parent test run.
            .env_remove("WGPU_BACKEND")
            // In reach of the 2D program too, which must leave it alone.
            .env("HORIZON_DXC", crate::dxc::vendored().unwrap())
            .env_remove("HORIZON_SHADERS")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        eprint!("{text}{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "{test} failed in its own process");
        assert!(text.contains("1 passed"), "{test} did not run");
        false
    }

    /// Whether this process has DXC loaded, as Windows sees it.
    #[cfg(windows)]
    fn has_dxc() -> bool {
        let pid = std::process::id();
        let output = std::process::Command::new("tasklist")
            .args(["/m", "dxcompiler.dll", "/fo", "csv", "/nh", "/fi", &format!("PID eq {pid}")])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
    }

    fn vulkan() -> horizon_gpu::Instance {
        let mut desc = horizon_gpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = horizon_gpu::Backends::VULKAN;
        horizon_gpu::Instance::new(desc)
    }

    /// The API that a test takes beside DX12: Vulkan, and on macOS Metal, the only one there.
    fn second() -> horizon_gpu::Instance {
        if !cfg!(target_os = "macos") {
            return vulkan();
        }
        let mut desc = horizon_gpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = horizon_gpu::Backends::METAL;
        horizon_gpu::Instance::new(desc)
    }

    /// A canvas on the device, down to the pixels.
    async fn draws(gpu: &GraphicsDevice) {
        let target = gpu.target(4, 4).unwrap();
        let mut canvas = Canvas::new();
        canvas.fill_rect(Rect::new(0., 0., 2., 4.), crate::Color::RED);
        Renderer2D::offscreen(gpu)
            .render(&target, &canvas, Some(crate::Color::BLUE))
            .unwrap();
        let pixels = target.read_rgba(gpu).await.unwrap();
        assert_eq!(pixels[..4], [255, 0, 0, 255]);
        assert_eq!(pixels[12..16], [0, 0, 255, 255]);
    }

    /// The same features and limits as a 2D program's device.
    fn is_plain(gpu: &GraphicsDevice) {
        // Compiled pipelines are kept wherever that is possible and there is a folder.
        let features = gpu.device.features() - horizon_gpu::Features::PIPELINE_CACHE;
        assert_eq!(features, horizon_gpu::Features::CORE_FEATURES_AND_LIMITS);
        assert_eq!(gpu.device.limits(), required_limits(&gpu.adapter.limits()));
        assert_eq!(gpu.device.limits().max_mesh_output_vertices, 0);
        assert_eq!(gpu.device.limits().max_storage_buffer_binding_size, 128 << 20);
    }

    /// 64 invocations race for one 64-bit word. The largest high half wins and keeps its low half.
    async fn int64_atomics_work(gpu: &GraphicsDevice) {
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("int64 test"),
            source: horizon_gpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var<storage, read_write> word: atomic<u64>;
                 @compute @workgroup_size(64)
                 fn main(@builtin(local_invocation_id) id: vec3<u32>) {
                     atomicMax(&word, (u64(id.x) << 32u) | u64(1000u - id.x));
                 }"
                .into(),
            ),
        });
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: None,
            compilation_options: Default::default(),
            cache: None,
        });
        let buffer = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: None,
            size: 8,
            usage: horizon_gpu::BufferUsages::STORAGE | horizon_gpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[horizon_gpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        let mut encoder = gpu.encoder("int64 test");
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        gpu.submit(encoder);
        let bytes = gpu.read_buffer(&buffer, 0, 8).await.unwrap();
        assert_eq!(u64::from_le_bytes(bytes.try_into().unwrap()), (63 << 32) | 937);
    }

    /// Two task groups each send one mesh group, which fills its half of the target. A last triangle
    /// over everything is dropped by `cull_primitive`.
    async fn mesh_shaders_work(gpu: &GraphicsDevice) {
        let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("mesh test"),
            source: horizon_gpu::ShaderSource::Wgsl(
                "enable wgpu_mesh_shader;
                 struct Payload { column: u32 }
                 struct Vertex { @builtin(position) clip: vec4<f32> }
                 struct Primitive {
                     @builtin(triangle_indices) indices: vec3<u32>,
                     @builtin(cull_primitive) cull: bool,
                     @per_primitive @location(0) @interpolate(flat) id: u32,
                 }
                 struct Output {
                     @builtin(vertices) vertices: array<Vertex, 4>,
                     @builtin(primitives) primitives: array<Primitive, 3>,
                     @builtin(vertex_count) vertex_count: u32,
                     @builtin(primitive_count) primitive_count: u32,
                 }
                 var<task_payload> payload: Payload;
                 var<workgroup> output: Output;
                 @task @payload(payload) @workgroup_size(1)
                 fn ts(@builtin(workgroup_id) group: vec3<u32>) -> @builtin(mesh_task_size) vec3<u32> {
                     payload.column = group.x;
                     return vec3<u32>(1u, 1u, 1u);
                 }
                 @mesh(output) @payload(payload) @workgroup_size(1)
                 fn ms() {
                     let left = f32(payload.column) - 1.0;
                     output.vertex_count = 4u;
                     output.primitive_count = 3u;
                     output.vertices[0].clip = vec4<f32>(left, -1.0, 0.5, 1.0);
                     output.vertices[1].clip = vec4<f32>(left + 1.0, -1.0, 0.5, 1.0);
                     output.vertices[2].clip = vec4<f32>(left, 1.0, 0.5, 1.0);
                     output.vertices[3].clip = vec4<f32>(left + 1.0, 1.0, 0.5, 1.0);
                     output.primitives[0].indices = vec3<u32>(0u, 1u, 2u);
                     output.primitives[1].indices = vec3<u32>(2u, 1u, 3u);
                     output.primitives[2].indices = vec3<u32>(0u, 1u, 2u);
                     for (var i = 0u; i < 3u; i++) {
                         output.primitives[i].cull = i == 2u;
                         output.primitives[i].id = select(payload.column, 7u, i == 2u);
                     }
                 }
                 struct Input { @per_primitive @location(0) @interpolate(flat) id: u32 }
                 @fragment
                 fn fs(in: Input) -> @location(0) vec4<f32> {
                     return vec4<f32>(f32(in.id == 0u), f32(in.id == 1u), f32(in.id == 7u), 1.0);
                 }"
                .into(),
            ),
        });
        let layout = gpu.device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let pipeline = gpu.device.create_mesh_pipeline(&horizon_gpu::MeshPipelineDescriptor {
            label: Some("mesh test"),
            layout: Some(&layout),
            task: Some(horizon_gpu::TaskState {
                module: &module,
                entry_point: Some("ts"),
                compilation_options: Default::default(),
            }),
            mesh: horizon_gpu::MeshState {
                module: &module,
                entry_point: Some("ms"),
                compilation_options: Default::default(),
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(horizon_gpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(RenderTarget::FORMAT.into())],
            }),
            multiview: None,
            cache: None,
        });
        let target = gpu.target(8, 4).unwrap();
        let mut encoder = gpu.encoder("mesh test");
        {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: target.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.draw_mesh_tasks(2, 1, 1);
        }
        gpu.submit(encoder);
        let pixels = target.read_rgba(gpu).await.unwrap();
        for (at, pixel) in pixels.chunks_exact(4).enumerate() {
            let expected = if at % 8 < 4 { [255, 0, 0, 255] } else { [0, 255, 0, 255] };
            assert_eq!(pixel, expected, "pixel {at}");
        }
    }

    /// The features are there, and shaders that use them compile and give the right answer.
    async fn is_tier_1(instance: &horizon_gpu::Instance, backend: horizon_gpu::Backend) {
        let (gpu, caps) = GraphicsDevice::request_3d(instance, None).await.unwrap();
        assert_eq!(gpu.adapter.get_info().backend, backend);
        eprintln!("{backend:?}: {caps:?}");
        assert!(caps.mesh_shaders && caps.int64_buffer, "{caps:?}");
        assert_eq!(caps.raster(), (HardwareRaster::MeshShaders, SoftwareRaster::S64));
        assert!(gpu.device.features().contains(caps.features()));
        assert!(gpu.device.limits().max_mesh_output_primitives >= 124);
        let scope = gpu.device.push_error_scope(horizon_gpu::ErrorFilter::Validation);
        int64_atomics_work(&gpu).await;
        mesh_shaders_work(&gpu).await;
        draws(&gpu).await;
        let error = scope.pop().await;
        assert!(error.is_none(), "{error:?}");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a DX12 adapter with mesh shaders"]
    fn mesh_and_int64_are_on_with_dx12_and_dxc() {
        if alone("mesh_and_int64_are_on_with_dx12_and_dxc") {
            let instance = GraphicsDevice::instance_3d();
            assert!(has_dxc(), "the library is found and loaded");
            pollster::block_on(is_tier_1(&instance, horizon_gpu::Backend::Dx12));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a Metal adapter with mesh shaders"]
    fn mesh_and_int64_are_on_with_metal() {
        needs_mesh_shaders();
        pollster::block_on(is_tier_1(&second(), horizon_gpu::Backend::Metal));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    #[ignore = "requires a Vulkan adapter with mesh shaders"]
    fn mesh_and_int64_are_on_with_vulkan() {
        needs_opt_in();
        pollster::block_on(is_tier_1(&vulkan(), horizon_gpu::Backend::Vulkan));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a DX12 adapter"]
    fn missing_dxc_falls_back_to_tier_2() {
        if !alone("missing_dxc_falls_back_to_tier_2") {
            return;
        }
        // No file at all, and one that looks like a library and does not load.
        let broken = std::env::temp_dir().join(format!("horizon-broken-{}.dll", std::process::id()));
        let whole = std::fs::read(crate::dxc::vendored().unwrap()).unwrap();
        std::fs::write(&broken, &whole[..64 << 10]).unwrap();
        assert_eq!(crate::dxc::first_usable([broken.clone()]), Some(broken.clone()));
        for dxc in [None, Some(broken.as_path())] {
            let instance = GraphicsDevice::windows_instance_3d(dxc);
            pollster::block_on(async {
                let (gpu, caps) = GraphicsDevice::request_3d(&instance, None).await.unwrap();
                assert_eq!(gpu.adapter.get_info().backend, horizon_gpu::Backend::Dx12);
                assert_eq!(caps.raster(), (HardwareRaster::VertexPulling, SoftwareRaster::Off));
                // Flat games go on without it, and one in 3D says which file it is.
                let why = gpu.can_draw_3d().unwrap_err().to_string();
                assert!(why.starts_with("Can't draw 3D: dxcompiler.dll is missing or damaged. Expected in "), "{why}");
                assert!(!gpu.device.features().intersects(horizon_gpu::Features::all_experimental_mask()));
                draws(&gpu).await;
            });
        }
        assert!(!has_dxc());
        std::fs::remove_file(broken).unwrap();
    }

    /// Hex and every 2D game: no new feature, no raised limit, no new library, though one is in reach.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires a DX12 adapter"]
    fn a_2d_program_asks_for_nothing_new() {
        if !alone("a_2d_program_asks_for_nothing_new") {
            return;
        }
        assert!(crate::dxc::find().is_some(), "the file is in reach");
        pollster::block_on(async {
            let gpu = GraphicsDevice::headless().await.unwrap();
            assert_eq!(gpu.adapter.get_info().backend, horizon_gpu::Backend::Dx12);
            is_plain(&gpu);
            draws(&gpu).await;
            let instance = GraphicsDevice::instance();
            let timed = GraphicsDevice::request_with_timestamps(&instance, None, true).await.unwrap();
            assert_eq!(
                timed.device.features(),
                horizon_gpu::Features::CORE_FEATURES_AND_LIMITS
                    | (timed.adapter.features() & horizon_gpu::Features::TIMESTAMP_QUERY)
            );
            assert_eq!(timed.device.limits(), required_limits(&timed.adapter.limits()));
        });
        assert!(!has_dxc());
    }

    #[test]
    #[ignore = "requires a WebGPU adapter"]
    fn request_3d_works_with_no_optional_feature() {
        needs_opt_in();
        for instance in [GraphicsDevice::instance(), second()] {
            pollster::block_on(async {
                let none = Caps3D::default();
                let (gpu, caps) =
                    GraphicsDevice::request_3d_with(&instance, None, none).await.unwrap();
                assert_eq!(caps, none);
                assert_eq!(caps.raster(), (HardwareRaster::VertexPulling, SoftwareRaster::Off));
                is_plain(&gpu);
                draws(&gpu).await;
            });
        }
    }

    /// The driver gives something to keep, takes it back at the next start, and gets nothing that is damaged.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires a Vulkan and a DX12 adapter"]
    fn vulkan_keeps_its_pipelines() {
        if !alone("vulkan_keeps_its_pipelines") {
            return;
        }
        fn folder() -> std::path::PathBuf {
            std::env::temp_dir().join(format!("horizon-kept-{}", std::process::id()))
        }
        crate::pipeline_store::keep_in(|| Some(folder()));
        let start = |instance: horizon_gpu::Instance| {
            pollster::block_on(async {
                let (gpu, _) = GraphicsDevice::request_3d(&instance, None).await.unwrap();
                let scope = gpu.device.push_error_scope(horizon_gpu::ErrorFilter::Validation);
                draws(&gpu).await;
                let error = scope.pop().await;
                assert!(error.is_none(), "{error:?}");
                gpu.device.features().contains(horizon_gpu::Features::PIPELINE_CACHE)
            })
        };
        let file = || {
            let files: Vec<_> = std::fs::read_dir(folder()).unwrap().map(|file| file.unwrap().path()).collect();
            assert_eq!(files.len(), 1, "{files:?}");
            files[0].clone()
        };
        assert!(!start(GraphicsDevice::instance_3d_on(horizon_gpu::Backends::DX12)), "DX12 has a store of its own");
        assert!(!folder().exists());
        assert!(start(vulkan()));
        let first = std::fs::read(file()).unwrap();
        eprintln!("{} bytes kept", first.len());
        assert!(first.len() > 100);
        assert!(start(vulkan()));
        assert!(std::fs::read(file()).unwrap().len() >= first.len());
        // Half of it, and one byte that is another one.
        let mut other = first.clone();
        *other.last_mut().unwrap() ^= 1;
        for damaged in [&first[..first.len() / 2], &other[..]] {
            std::fs::write(file(), damaged).unwrap();
            assert!(start(vulkan()));
            let now = std::fs::read(file()).unwrap();
            assert!(now.len() >= first.len() && now != damaged, "it was thrown away and made anew");
        }
        std::fs::remove_dir_all(folder()).unwrap();
    }

    /// Without the token wgpu refuses mesh shaders, as a driver may for a reason of its own.
    #[test]
    #[ignore = "requires a Vulkan adapter with mesh shaders"]
    fn a_refused_device_is_asked_for_again_without_extras() {
        needs_mesh_shaders();
        pollster::block_on(async {
            let refuse = horizon_gpu::ExperimentalFeatures::disabled;
            let (gpu, caps) =
                GraphicsDevice::request_caps(&second(), None, Caps3D::ALL, refuse).await.unwrap();
            assert!(gpu.adapter.features().contains(horizon_gpu::Features::EXPERIMENTAL_MESH_SHADER));
            assert_eq!(caps, Caps3D::default());
            is_plain(&gpu);
            draws(&gpu).await;
        });
    }
}

#[test]
fn a_panic_of_wgpu_about_a_lost_device_stops_no_frame() {
    assert_eq!(unless_it_panics(|| Some(3)), Some(3));
    assert_eq!(unless_it_panics(|| -> Option<u32> { panic!("Error in Device::poll: device lost") }), None);
}
