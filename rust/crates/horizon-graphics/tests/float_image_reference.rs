//! Reference coverage for `HdrPipelineTests` L298-L404:
//! `ImageFile.IsHdrPath`, `ImageFile.LoadFloat` for Radiance HDR and OpenEXR,
//! and the tone-mapped `ImageFile.Load` fallback. Fixtures are generated in
//! memory so the test carries no binary assets.

use std::io::Cursor;

use horizon_graphics::{Filter, Image};

/// Same edge limit the decoder enforces; kept local until the crate root
/// re-exports `MAX_IMAGE_EDGE` (owned by the lib.rs change).
const MAX_IMAGE_EDGE: i32 = 65_536;

const RED: (f32, f32, f32) = (4.0, 2.0, 0.5);
const BLACK: (f32, f32, f32) = (0.0, 0.0, 0.0);
const WHITE: (f32, f32, f32) = (1.0, 1.0, 1.0);
const BLUE: (f32, f32, f32) = (0.25, 0.5, 1.0);
const ORANGE: (f32, f32, f32) = (8.0, 0.25, 0.0);

fn assert_close(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected} +/- {tolerance}, got {actual}"
    );
}

#[test]
fn is_hdr_path_matches_hdr_and_exr_extensions() {
    for path in [
        "sky.hdr",
        "C:/assets/ENV_MAP.HDR",
        "studio.exr",
        "/tmp/render.EXR",
    ] {
        assert!(Image::is_hdr_path(path), "{path} should be HDR");
    }
    for path in [
        "albedo.png",
        "photo.jpg",
        "",
        "   ",
        "archive.hdr.png",
        "C:/a.b/no_extension",
    ] {
        assert!(!Image::is_hdr_path(path), "{path} should not be HDR");
    }
}

#[test]
fn radiance_hdr_float_round_trips_flat_and_rle_scanlines() {
    const WIDTH: usize = 8;
    const HEIGHT: usize = 2;
    let mut pixels = vec![(0.0, 0.0, 0.0); WIDTH * HEIGHT];
    pixels[0] = RED;
    pixels[1] = BLACK;
    pixels[2] = WHITE;
    for pixel in &mut pixels[3..WIDTH] {
        *pixel = BLUE;
    }
    for pixel in &mut pixels[WIDTH..] {
        *pixel = ORANGE;
    }

    for bytes in [
        build_radiance_hdr(WIDTH, HEIGHT, &pixels, false),
        build_radiance_hdr(WIDTH, HEIGHT, &pixels, true),
    ] {
        let image = Image::decode_float(&bytes, ".hdr").unwrap();
        assert_eq!(
            (image.width(), image.height()),
            (WIDTH as u32, HEIGHT as u32)
        );
        assert_eq!(image.rgba().len(), WIDTH * HEIGHT * 4);

        assert_close(image.rgba()[0], 4.0, 0.01);
        assert_close(image.rgba()[1], 2.0, 0.01);
        assert_close(image.rgba()[2], 0.5, 0.01);
        assert_eq!(image.rgba()[3], 1.0);

        assert_close(image.rgba()[4], 0.0, 1e-6);
        assert_close(image.rgba()[5], 0.0, 1e-6);
        assert_close(image.rgba()[6], 0.0, 1e-6);

        let row_one = WIDTH * 4;
        assert_close(image.rgba()[row_one], 8.0, 0.01);
        assert_close(image.rgba()[row_one + 1], 0.25, 0.01);
        assert_close(image.rgba()[row_one + 2], 0.0, 1e-6);
        assert_eq!(image.rgba()[row_one + 3], 1.0);
    }
}

#[test]
fn radiance_hdr_fallback_tone_maps_without_losing_ordinary_pixels() {
    const WIDTH: usize = 8;
    const HEIGHT: usize = 2;
    let mut pixels = vec![ORANGE; WIDTH * HEIGHT];
    pixels[0] = RED;
    pixels[1] = BLACK;
    let bytes = build_radiance_hdr(WIDTH, HEIGHT, &pixels, false);

    let image = Image::decode(&bytes, Filter::Linear).unwrap();
    assert_eq!(
        (image.width(), image.height()),
        (WIDTH as u32, HEIGHT as u32)
    );
    let rgba = image.rgba();
    assert_eq!(rgba.len(), WIDTH * HEIGHT * 4);
    // Reinhard(4.0) = 0.8 -> sRGB ~231; the C# reference only requires > 200.
    assert!(
        rgba[0] > 200,
        "bright HDR pixel should stay bright: {}",
        rgba[0]
    );
    assert_eq!((rgba[4], rgba[5], rgba[6]), (0, 0, 0));
    assert_eq!(rgba[3], 255);
    // Reinhard(8.0) = 0.888... -> sRGB ~242.
    assert!(rgba[WIDTH * 4] > 230);

    // The same bytes decode through a reader.
    let from_reader = Image::decode_reader(Cursor::new(bytes.clone()), Filter::Linear).unwrap();
    assert_eq!(from_reader.rgba(), rgba);
}

#[test]
fn openexr_float_round_trips_all_supported_modes() {
    const WIDTH: usize = 4;
    const HEIGHT: usize = 3;
    let mut expected = vec![0.0f32; WIDTH * HEIGHT * 4];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let index = (y * WIDTH + x) * 4;
            expected[index] = (x + 1) as f32 * 1.25;
            expected[index + 1] = y as f32 * 0.5;
            expected[index + 2] = (x + y) as f32 * 0.25;
            expected[index + 3] = 1.0;
        }
    }

    for (compression, pixel_type) in [(0, 1), (0, 2), (1, 1), (2, 2), (3, 1), (3, 2)] {
        let include_alpha = pixel_type == 2;
        let mut source = expected.clone();
        if include_alpha {
            for alpha in source.iter_mut().skip(3).step_by(4) {
                *alpha = 0.75;
            }
        }
        let bytes = build_openexr(
            WIDTH,
            HEIGHT,
            &source,
            compression,
            pixel_type,
            include_alpha,
        );

        let image = Image::decode_float(&bytes, ".exr").unwrap();
        assert_eq!(
            (image.width(), image.height()),
            (WIDTH as u32, HEIGHT as u32),
            "compression {compression}, pixel type {pixel_type}"
        );
        assert_eq!(image.rgba().len(), source.len());
        let tolerance = if pixel_type == 1 { 0.01 } else { 0.0001 };
        for (index, (&actual, &wanted)) in image.rgba().iter().zip(&source).enumerate() {
            assert_close(actual, wanted, tolerance);
            if include_alpha && index % 4 == 3 {
                assert_close(actual, 0.75, tolerance);
            }
        }
    }
}

#[test]
fn openexr_fallback_tone_maps() {
    const WIDTH: usize = 4;
    const HEIGHT: usize = 3;
    let mut source = vec![0.0f32; WIDTH * HEIGHT * 4];
    for (index, value) in source.iter_mut().enumerate() {
        if index % 4 == 0 {
            *value = 1.25;
        } else if index % 4 == 3 {
            *value = 0.75;
        }
    }
    let bytes = build_openexr(WIDTH, HEIGHT, &source, 3, 2, true);

    let image = Image::decode(&bytes, Filter::Nearest).unwrap();
    assert_eq!(
        (image.width(), image.height()),
        (WIDTH as u32, HEIGHT as u32)
    );
    let rgba = image.rgba();
    assert_eq!(rgba.len(), WIDTH * HEIGHT * 4);
    assert!(
        rgba[0] > 180,
        "tone-mapped EXR should stay bright: {}",
        rgba[0]
    );
    assert_eq!(
        rgba[3], 191,
        "0.75 alpha is quantized without transfer function"
    );
}

#[test]
fn openexr_dispatch_uses_extension_or_magic() {
    let source = [1.0f32; 4];
    let bytes = build_openexr(1, 1, &source, 0, 2, true);

    assert!(
        Image::decode_float(&bytes, "").is_ok(),
        "magic should dispatch"
    );
    assert!(
        Image::decode_float(&bytes, ".EXR").is_ok(),
        "extension should dispatch"
    );
    assert!(
        Image::decode_float(&bytes, "png").is_err(),
        "a non-EXR hint must not silently accept EXR bytes"
    );
    assert!(
        Image::decode_float(b"not an exr", ".exr").is_err(),
        "an EXR hint must reject non-EXR bytes"
    );
}

#[test]
fn corrupt_and_oversized_inputs_are_rejected() {
    // Radiance HDR: header without dimensions.
    assert!(Image::decode_float(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n", ".hdr").is_err());
    assert!(Image::decode(b"#?RADIANCE\n", Filter::Linear).is_err());

    let valid = build_openexr(2, 2, &[1.0; 16], 0, 2, true);
    assert!(Image::decode_float(&valid[..4], "").is_err(), "magic only");
    assert!(
        Image::decode_float(&valid[..valid.len() / 2], "").is_err(),
        "truncated chunks"
    );

    let mut bad_version = valid.clone();
    bad_version[4] = 1;
    assert!(Image::decode_float(&bad_version, "").is_err());

    let mut tiled = valid.clone();
    tiled[5] |= 0x02; // version flags live in the second byte of the version field.
    assert!(Image::decode_float(&tiled, "").is_err());

    let unsupported = build_openexr(2, 2, &[1.0; 16], 4, 2, true);
    assert!(Image::decode_float(&unsupported, "").is_err());

    let mut oversized = build_openexr(2, 2, &[0.0; 16], 0, 2, true);
    patch_exr_window_x_max(&mut oversized, MAX_IMAGE_EDGE + 1);
    assert!(
        Image::decode_float(&oversized, "").is_err(),
        "dataWindow above the edge limit must be rejected"
    );

    let mut negative = build_openexr(2, 2, &[0.0; 16], 0, 2, true);
    patch_exr_window_x_max(&mut negative, -5);
    assert!(
        Image::decode_float(&negative, "").is_err(),
        "a nonpositive dataWindow must be rejected"
    );
}

#[test]
fn ordinary_png_round_trips_through_rgba_and_float_decoding() {
    let pixels: [u8; 16] = [
        255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 255, 255, 255, 0,
    ];
    let png = encode_png(2, 2, &pixels);

    let image = Image::decode(&png, Filter::Nearest).unwrap();
    assert_eq!((image.width(), image.height()), (2, 2));
    assert_eq!(image.rgba(), pixels);

    for extension in ["png", ".PNG", ""] {
        let floats = Image::decode_float(&png, extension).unwrap();
        assert_eq!((floats.width(), floats.height()), (2, 2));
        for (actual, expected) in floats.rgba().iter().zip(&pixels) {
            assert_close(*actual, f32::from(*expected) / 255.0, 1e-6);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn path_decoding_uses_the_file_extension_and_magic() {
    let source = [1.0f32, 0.5, 0.25, 1.0];
    let exr = build_openexr(1, 1, &source, 3, 2, true);
    let hdr = build_radiance_hdr(8, 1, &[RED; 8], false);

    let folder = std::env::temp_dir();
    let exr_path = folder.join(format!("horizon-float-{}.exr", std::process::id()));
    let hdr_path = folder.join(format!("horizon-float-{}.hdr", std::process::id()));
    std::fs::write(&exr_path, &exr).unwrap();
    std::fs::write(&hdr_path, &hdr).unwrap();

    let float = Image::load_float(&exr_path).unwrap();
    assert_eq!(float.width(), 1);
    assert_close(float.rgba()[0], 1.0, 1e-4);

    let image = Image::load(&hdr_path, Filter::Linear).unwrap();
    assert_eq!(image.width(), 8);
    assert!(image.rgba()[0] > 200);

    let _ = std::fs::remove_file(exr_path);
    let _ = std::fs::remove_file(hdr_path);
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .unwrap();
    bytes
}

fn rgbe(pixel: (f32, f32, f32)) -> [u8; 4] {
    let (red, green, blue) = pixel;
    let maximum = red.max(green).max(blue);
    if maximum < 1e-32 {
        return [0, 0, 0, 0];
    }
    let exponent = maximum.log2().floor() as i32 + 1;
    let scale = 2f32.powi(-exponent) * 256.0;
    [
        (red * scale).clamp(0.0, 255.0) as u8,
        (green * scale).clamp(0.0, 255.0) as u8,
        (blue * scale).clamp(0.0, 255.0) as u8,
        (exponent + 128) as u8,
    ]
}

fn build_radiance_hdr(
    width: usize,
    height: usize,
    pixels: &[(f32, f32, f32)],
    rle: bool,
) -> Vec<u8> {
    let mut bytes =
        format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {height} +X {width}\n").into_bytes();
    if rle {
        assert!((8..=32767).contains(&width));
        for y in 0..height {
            bytes.extend_from_slice(&[2, 2, (width >> 8) as u8, (width & 0xff) as u8]);
            for channel in 0..4 {
                let plane: Vec<u8> = (0..width)
                    .map(|x| rgbe(pixels[y * width + x])[channel])
                    .collect();
                for chunk in plane.chunks(128) {
                    bytes.push(chunk.len() as u8);
                    bytes.extend_from_slice(chunk);
                }
            }
        }
    } else {
        for pixel in pixels {
            bytes.extend_from_slice(&rgbe(*pixel));
        }
    }
    bytes
}

fn f32_to_half_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0xff {
        return sign | 0x7c00 | if mantissa != 0 { 0x0200 } else { 0 };
    }
    let exponent = exponent - 127 + 15;
    if exponent >= 0x1f {
        return sign | 0x7c00;
    }
    if exponent <= 0 {
        if exponent < -10 {
            return sign;
        }
        let mantissa = mantissa | 0x0080_0000;
        let shift = 14 - exponent;
        let mut half = (mantissa >> shift) as u16;
        let remainder = mantissa & ((1 << shift) - 1);
        let halfway = 1u32 << (shift - 1);
        if remainder > halfway || (remainder == halfway && half & 1 == 1) {
            half += 1;
        }
        return sign | half;
    }
    let mut half = ((exponent as u16) << 10) | ((mantissa >> 13) as u16);
    let remainder = mantissa & 0x1fff;
    if remainder > 0x1000 || (remainder == 0x1000 && half & 1 == 1) {
        half += 1;
    }
    sign | half
}

fn build_openexr(
    width: usize,
    height: usize,
    rgba: &[f32],
    compression: u8,
    pixel_type: i32,
    include_alpha: bool,
) -> Vec<u8> {
    let channels: &[(&str, usize)] = if include_alpha {
        &[("A", 3), ("B", 2), ("G", 1), ("R", 0)]
    } else {
        &[("B", 2), ("G", 1), ("R", 0)]
    };
    let bytes_per_sample = if pixel_type == 1 { 2 } else { 4 };

    let mut bytes = Vec::new();
    bytes.extend_from_slice(&[0x76, 0x2f, 0x31, 0x01]);
    bytes.extend_from_slice(&2u32.to_le_bytes());

    let mut chlist = Vec::new();
    for (name, _) in channels {
        chlist.extend_from_slice(name.as_bytes());
        chlist.push(0);
        chlist.extend_from_slice(&pixel_type.to_le_bytes());
        chlist.extend_from_slice(&[0, 0, 0, 0]);
        chlist.extend_from_slice(&1i32.to_le_bytes());
        chlist.extend_from_slice(&1i32.to_le_bytes());
    }
    chlist.push(0);
    write_attribute(&mut bytes, "channels", "chlist", &chlist);
    write_attribute(&mut bytes, "compression", "compression", &[compression]);

    let mut window = Vec::new();
    window.extend_from_slice(&0i32.to_le_bytes());
    window.extend_from_slice(&0i32.to_le_bytes());
    window.extend_from_slice(&((width as i32) - 1).to_le_bytes());
    window.extend_from_slice(&((height as i32) - 1).to_le_bytes());
    write_attribute(&mut bytes, "dataWindow", "box2i", &window);
    write_attribute(&mut bytes, "lineOrder", "lineOrder", &[0]);
    bytes.push(0);

    let lines_per_block = if compression == 3 { 16 } else { 1 };
    let chunk_count = height.div_ceil(lines_per_block);
    let table_position = bytes.len();
    bytes.resize(table_position + chunk_count * 8, 0);

    let mut offsets = Vec::with_capacity(chunk_count);
    for chunk in 0..chunk_count {
        offsets.push(bytes.len() as u64);
        let start_y = chunk * lines_per_block;
        let lines = lines_per_block.min(height - start_y);
        let raw = encode_exr_block(
            width,
            start_y,
            lines,
            rgba,
            channels,
            pixel_type,
            bytes_per_sample,
        );
        let payload = match compression {
            0 => raw,
            1 => exr_rle_encode(&forward_predictor_and_interleave(&raw)),
            2 | 3 => zlib_fixed(&forward_predictor_and_interleave(&raw)),
            _ => raw,
        };
        bytes.extend_from_slice(&(start_y as i32).to_le_bytes());
        bytes.extend_from_slice(&(payload.len() as i32).to_le_bytes());
        bytes.extend_from_slice(&payload);
    }
    for (index, offset) in offsets.iter().enumerate() {
        let start = table_position + index * 8;
        bytes[start..start + 8].copy_from_slice(&offset.to_le_bytes());
    }
    bytes
}

fn patch_exr_window_x_max(bytes: &mut [u8], x_max: i32) {
    let pattern = b"dataWindow\0box2i\0";
    let position = bytes
        .windows(pattern.len())
        .position(|window| window == pattern)
        .expect("dataWindow attribute");
    // Attribute name, type, i32 size, xMin, yMin, xMax.
    let offset = position + pattern.len() + 4 + 8;
    bytes[offset..offset + 4].copy_from_slice(&x_max.to_le_bytes());
}

fn write_attribute(bytes: &mut Vec<u8>, name: &str, kind: &str, value: &[u8]) {
    bytes.extend_from_slice(name.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(kind.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(&(value.len() as i32).to_le_bytes());
    bytes.extend_from_slice(value);
}

fn encode_exr_block(
    width: usize,
    start_y: usize,
    lines: usize,
    rgba: &[f32],
    channels: &[(&str, usize)],
    pixel_type: i32,
    bytes_per_sample: usize,
) -> Vec<u8> {
    let mut raw = vec![0u8; lines * width * channels.len() * bytes_per_sample];
    let mut cursor = 0;
    for line in 0..lines {
        let y = start_y + line;
        for (_, slot) in channels {
            for x in 0..width {
                let value = rgba[(y * width + x) * 4 + slot];
                if pixel_type == 1 {
                    raw[cursor..cursor + 2].copy_from_slice(&f32_to_half_bits(value).to_le_bytes());
                    cursor += 2;
                } else {
                    raw[cursor..cursor + 4].copy_from_slice(&value.to_le_bytes());
                    cursor += 4;
                }
            }
        }
    }
    raw
}

fn forward_predictor_and_interleave(raw: &[u8]) -> Vec<u8> {
    let length = raw.len();
    let mut interleaved = vec![0u8; length];
    let second_start = length.div_ceil(2);
    let (mut first, mut second, mut source) = (0usize, second_start, 0usize);
    while source < length {
        interleaved[first] = raw[source];
        first += 1;
        source += 1;
        if source < length {
            interleaved[second] = raw[source];
            second += 1;
            source += 1;
        }
    }
    let mut previous = interleaved[0];
    for index in 1..length {
        let current = interleaved[index];
        interleaved[index] = current.wrapping_sub(previous).wrapping_add(128);
        previous = current;
    }
    interleaved
}

fn exr_rle_encode(data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut index = 0;
    while index < data.len() {
        let mut run = 1;
        while index + run < data.len() && data[index + run] == data[index] && run < 128 {
            run += 1;
        }
        if run >= 3 {
            bytes.push((run - 1) as u8);
            bytes.push(data[index]);
            index += run;
        } else {
            let start = index;
            let mut end = index + 1;
            while end < data.len() && end - start < 128 {
                if end + 2 < data.len() && data[end] == data[end + 1] && data[end] == data[end + 2]
                {
                    break;
                }
                end += 1;
            }
            let length = end - start;
            bytes.push((-(length as i32) as i8) as u8);
            bytes.extend_from_slice(&data[start..end]);
            index = end;
        }
    }
    bytes
}

fn zlib_fixed(data: &[u8]) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_lsb(1, 1); // final block
    writer.write_lsb(1, 2); // fixed Huffman
    for &byte in data {
        let (code, length) = fixed_literal_code(u16::from(byte));
        writer.write_msb(code, length);
    }
    let (code, length) = fixed_literal_code(256);
    writer.write_msb(code, length);
    let deflate = writer.finish();

    let mut bytes = vec![0x78, 0x01];
    bytes.extend_from_slice(&deflate);
    bytes.extend_from_slice(&adler32(data).to_be_bytes());
    bytes
}

fn fixed_literal_code(symbol: u16) -> (u32, u32) {
    match symbol {
        0..=143 => (0x30 + u32::from(symbol), 8),
        144..=255 => (0x190 + u32::from(symbol) - 144, 9),
        256..=279 => (u32::from(symbol) - 256, 7),
        _ => (0xc0 + u32::from(symbol) - 280, 8),
    }
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

struct BitWriter {
    bytes: Vec<u8>,
    buffer: u32,
    count: u32,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            buffer: 0,
            count: 0,
        }
    }
    fn push(&mut self, bit: u32) {
        self.buffer |= bit << self.count;
        self.count += 1;
        if self.count == 8 {
            self.bytes.push(self.buffer as u8);
            self.buffer = 0;
            self.count = 0;
        }
    }
    /// Deflate integer fields are read least-significant bit first.
    fn write_lsb(&mut self, value: u32, length: u32) {
        for bit in 0..length {
            self.push((value >> bit) & 1);
        }
    }
    /// Huffman codes are packed most-significant bit first.
    fn write_msb(&mut self, value: u32, length: u32) {
        for bit in (0..length).rev() {
            self.push((value >> bit) & 1);
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.bytes.push(self.buffer as u8);
        }
        self.bytes
    }
}

#[test]
fn corrupt_duplicate_scanlines_and_oversized_decoded_output_are_refused() {
    use horizon_graphics::{FloatImage, ImageError, MAX_DECODED_BYTES};
    let mut duplicate = build_openexr(2, 2, &[0.5; 16], 0, 2, true);
    let second_header = duplicate.len() - 2 * 4 * 4 - 8;
    duplicate[second_header..second_header + 4].copy_from_slice(&0i32.to_le_bytes());
    assert!(FloatImage::decode_exr(&duplicate).is_err());

    let mut huge = build_openexr(1, 1, &[0.5; 4], 0, 2, true);
    let pattern = b"dataWindow\0box2i\0";
    let start = huge
        .windows(pattern.len())
        .position(|v| v == pattern)
        .unwrap()
        + pattern.len()
        + 4;
    huge[start + 8..start + 12].copy_from_slice(&65535i32.to_le_bytes());
    huge[start + 12..start + 16].copy_from_slice(&65535i32.to_le_bytes());
    assert!(matches!(
        FloatImage::decode_exr(&huge),
        Err(ImageError::DecodedTooLarge(MAX_DECODED_BYTES))
    ));
    let hdr = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 65536 +X 65536\n";
    assert!(FloatImage::decode_hdr(hdr).is_err());
}

#[test]
fn radiance_short_rgbe_magic_decodes_without_a_path_hint() {
    let bytes = b"#?RGBE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n\x80\x40\x20\x83";
    let linear = Image::decode_float(bytes, "").unwrap();
    assert_eq!(linear.rgba(), &[4., 2., 1., 1.]);
    let mapped = Image::decode(bytes, Filter::Nearest).unwrap();
    assert_eq!(
        mapped.rgba(),
        linear.tone_map(1., Filter::Nearest).unwrap().rgba()
    );
}
