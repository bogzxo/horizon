//! Portable OpenEXR scanline reader: `NONE`, `RLE`, `ZIPS` and `ZIP`
//! compression, `HALF`, `FLOAT` and `UINT` samples, `R`/`G`/`B`/`A` channels
//! plus luminance `Y`. It mirrors the managed C# `OpenExrReader` that backs
//! `ImageFile.LoadFloat`, without a native or platform dependency.

use super::inflate::zlib_inflate;
use super::{FloatImage, ImageError, MAX_IMAGE_EDGE};

const MAGIC: [u8; 4] = [0x76, 0x2f, 0x31, 0x01];
const FORMAT: &str = "OpenEXR";

const FLAG_TILED: u32 = 0x200;
const FLAG_NON_IMAGE: u32 = 0x800;
const FLAG_MULTIPART: u32 = 0x1000;

const COMPRESSION_NONE: u8 = 0;
const COMPRESSION_RLE: u8 = 1;
const COMPRESSION_ZIP: u8 = 3;

/// Longest header string accepted before the file is treated as corrupt.
const MAX_HEADER_STRING: usize = 512;

pub(super) fn has_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAGIC)
}

pub(super) fn decode(bytes: &[u8]) -> Result<FloatImage, ImageError> {
    let mut cursor = Cursor::new(bytes);

    if cursor.u32()? != u32::from_le_bytes(MAGIC) {
        return Err(corrupt("not an OpenEXR file (bad magic)"));
    }
    let version_field = cursor.u32()?;
    let version = version_field & 0xff;
    if version != 2 {
        return Err(unsupported(format!("version {version}")));
    }
    if version_field & FLAG_TILED != 0 {
        return Err(unsupported("tiled images; only scanline EXR is supported"));
    }
    if version_field & FLAG_NON_IMAGE != 0 {
        return Err(unsupported("deep images"));
    }
    if version_field & FLAG_MULTIPART != 0 {
        return Err(unsupported("multi-part images"));
    }

    let mut channels: Option<Vec<Channel>> = None;
    let mut compression = None;
    let mut window: Option<(i32, i32, i32, i32)> = None;

    loop {
        let name = cursor.cstring(MAX_HEADER_STRING)?;
        if name.is_empty() {
            break;
        }
        let kind = cursor.cstring(MAX_HEADER_STRING)?;
        let size = cursor.i32()?;
        if size < 0 {
            return Err(corrupt(format!(
                "negative attribute size ({size}) for '{}'",
                String::from_utf8_lossy(name)
            )));
        }
        let start = cursor.pos;
        let end = start
            .checked_add(size as usize)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| corrupt("attribute extends past the end of the file"))?;
        let attribute = &bytes[start..end];

        if name == b"channels" && kind == b"chlist" {
            if channels.is_some() {
                return Err(corrupt("duplicate channels"));
            }
            channels = Some(read_channels(attribute)?);
        } else if name == b"compression" && kind == b"compression" {
            if attribute.len() != 1 || compression.replace(attribute[0]).is_some() {
                return Err(corrupt("invalid compression attribute"));
            }
        } else if name == b"dataWindow" && kind == b"box2i" {
            if attribute.len() != 16 || window.is_some() {
                return Err(corrupt("invalid dataWindow"));
            }
            let mut window_cursor = Cursor::new(attribute);
            window = Some((
                window_cursor.i32()?,
                window_cursor.i32()?,
                window_cursor.i32()?,
                window_cursor.i32()?,
            ));
        }

        cursor.pos = end;
    }

    let channels = channels.ok_or_else(|| corrupt("header is missing the 'channels' attribute"))?;
    if channels.is_empty() {
        return Err(corrupt("header lists no channels"));
    }
    let (x_min, y_min, x_max, y_max) =
        window.ok_or_else(|| corrupt("header is missing the 'dataWindow' attribute"))?;
    let compression = compression.ok_or_else(|| corrupt("missing compression"))?;
    if compression > COMPRESSION_ZIP {
        return Err(unsupported(format!("compression mode {compression}")));
    }

    let width = i64::from(x_max) - i64::from(x_min) + 1;
    let height = i64::from(y_max) - i64::from(y_min) + 1;
    if width <= 0
        || height <= 0
        || width > i64::from(MAX_IMAGE_EDGE)
        || height > i64::from(MAX_IMAGE_EDGE)
    {
        return Err(corrupt(format!(
            "invalid dataWindow dimensions ({width} x {height})"
        )));
    }
    super::check_output(width as u32, height as u32, 16)?;
    let width = width as usize;
    let height = height as usize;

    let mut bytes_per_pixel = 0usize;
    let mut has_rgb = false;
    for channel in &channels {
        bytes_per_pixel = bytes_per_pixel
            .checked_add(channel.pixel_type.bytes())
            .ok_or_else(|| corrupt("channel sizes overflow"))?;
        has_rgb |= matches!(channel.slot, Slot::Red | Slot::Green | Slot::Blue);
    }

    let lines_per_block = if compression == COMPRESSION_ZIP {
        16
    } else {
        1
    };
    let chunk_count = height.div_ceil(lines_per_block);
    let mut offsets = Vec::with_capacity(chunk_count);
    for _ in 0..chunk_count {
        offsets.push(cursor.u64()?);
    }

    let pixel_count = width
        .checked_mul(height)
        .ok_or_else(|| corrupt("pixel count overflows"))?;
    let float_count = pixel_count
        .checked_mul(4)
        .ok_or_else(|| corrupt("pixel buffer overflows"))?;
    let mut pixels = allocate(float_count, 0.0f32)?;
    for alpha in pixels.iter_mut().skip(3).step_by(4) {
        *alpha = 1.0;
    }

    let bytes_per_line = width
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| corrupt("scanline size overflows"))?;
    let block_bytes = lines_per_block
        .checked_mul(bytes_per_line)
        .ok_or_else(|| corrupt("scanline block size overflows"))?;
    if block_bytes > 32 * 1024 * 1024 {
        return Err(unsupported("scanline workspace exceeds 32 MiB"));
    }
    let mut predicted = if compression == COMPRESSION_NONE {
        Vec::new()
    } else {
        allocate(block_bytes, 0u8)?
    };
    let mut ordered = if compression == COMPRESSION_NONE {
        Vec::new()
    } else {
        allocate(block_bytes, 0u8)?
    };

    let mut seen = vec![false; chunk_count];
    for offset in offsets {
        let offset =
            usize::try_from(offset).map_err(|_| corrupt("chunk offset is out of range"))?;
        if offset < cursor.pos {
            return Err(corrupt("chunk overlaps header or offset table"));
        }
        let mut chunk = Cursor::at(bytes, offset);
        let block_y = chunk.i32()?;
        let packed_size = chunk.i32()?;
        if packed_size < 0 {
            return Err(corrupt(format!(
                "negative chunk packed size ({packed_size})"
            )));
        }
        let packed_size = packed_size as usize;

        let start_row = i64::from(block_y) - i64::from(y_min);
        if start_row < 0 || start_row >= height as i64 {
            return Err(corrupt(format!(
                "scanline y={block_y} is outside the dataWindow"
            )));
        }
        let start_row = start_row as usize;
        if start_row % lines_per_block != 0
            || std::mem::replace(&mut seen[start_row / lines_per_block], true)
        {
            return Err(corrupt("duplicate or misaligned scanline block"));
        }
        let lines_in_block = lines_per_block.min(height - start_row);
        let uncompressed = lines_in_block
            .checked_mul(bytes_per_line)
            .ok_or_else(|| corrupt("chunk size overflows"))?;
        let payload = chunk.take(packed_size)?;

        let scanlines: &[u8] = if compression == COMPRESSION_NONE || packed_size == uncompressed {
            if packed_size != uncompressed {
                return Err(corrupt(format!(
                    "uncompressed chunk is {packed_size} bytes, expected {uncompressed}"
                )));
            }
            payload
        } else if compression == COMPRESSION_RLE {
            rle_decompress(payload, &mut predicted[..uncompressed])?;
            undo_predictor_and_deinterleave(
                &mut predicted[..uncompressed],
                &mut ordered[..uncompressed],
            );
            &ordered[..uncompressed]
        } else {
            zlib_inflate(payload, &mut predicted[..uncompressed])
                .map_err(|detail| corrupt(format!("ZIP chunk: {detail}")))?;
            undo_predictor_and_deinterleave(
                &mut predicted[..uncompressed],
                &mut ordered[..uncompressed],
            );
            &ordered[..uncompressed]
        };

        let mut sample_cursor = 0usize;
        for line in 0..lines_in_block {
            let row = start_row + line;
            let row_base = row * width * 4;
            for channel in &channels {
                let channel_bytes = width
                    .checked_mul(channel.pixel_type.bytes())
                    .ok_or_else(|| corrupt("channel scanline overflows"))?;
                let end = sample_cursor
                    .checked_add(channel_bytes)
                    .ok_or_else(|| corrupt("scanline cursor overflows"))?;
                let samples = scanlines
                    .get(sample_cursor..end)
                    .ok_or_else(|| corrupt("scanline is shorter than its channels"))?;
                sample_cursor = end;

                let grayscale = matches!(channel.slot, Slot::Luma) && !has_rgb;
                if !grayscale
                    && !matches!(
                        channel.slot,
                        Slot::Red | Slot::Green | Slot::Blue | Slot::Alpha
                    )
                {
                    continue;
                }

                for x in 0..width {
                    let sample = read_sample(samples, x, channel.pixel_type);
                    let target = row_base + x * 4;
                    match channel.slot {
                        Slot::Red => pixels[target] = sample,
                        Slot::Green => pixels[target + 1] = sample,
                        Slot::Blue => pixels[target + 2] = sample,
                        Slot::Alpha => pixels[target + 3] = sample,
                        Slot::Luma => {
                            if grayscale {
                                pixels[target] = sample;
                                pixels[target + 1] = sample;
                                pixels[target + 2] = sample;
                            }
                        }
                        Slot::Other => {}
                    }
                }
            }
        }
    }

    FloatImage::from_rgba(width as u32, height as u32, pixels)
}

#[derive(Clone, Copy)]
enum PixelType {
    Uint,
    Half,
    Float,
}

impl PixelType {
    fn from_i32(value: i32) -> Result<Self, ImageError> {
        match value {
            0 => Ok(Self::Uint),
            1 => Ok(Self::Half),
            2 => Ok(Self::Float),
            _ => Err(unsupported(format!("pixel type {value}"))),
        }
    }
    fn bytes(self) -> usize {
        match self {
            Self::Half => 2,
            Self::Uint | Self::Float => 4,
        }
    }
}

#[derive(Clone, Copy)]
enum Slot {
    Red,
    Green,
    Blue,
    Alpha,
    Luma,
    Other,
}

struct Channel {
    pixel_type: PixelType,
    slot: Slot,
}

fn read_channels(bytes: &[u8]) -> Result<Vec<Channel>, ImageError> {
    let mut cursor = Cursor::new(bytes);
    let mut channels = Vec::new();
    loop {
        let name = cursor.cstring(MAX_HEADER_STRING)?;
        if name.is_empty() {
            break;
        }
        if channels.len() >= 64 {
            return Err(unsupported("more than 64 channels"));
        }
        let pixel_type = PixelType::from_i32(cursor.i32()?)?;
        // pLinear and three reserved bytes.
        cursor.take(4)?;
        let x_sampling = cursor.i32()?;
        let y_sampling = cursor.i32()?;
        if x_sampling != 1 || y_sampling != 1 {
            return Err(unsupported(format!(
                "subsampled channel '{}' ({x_sampling}x{y_sampling})",
                String::from_utf8_lossy(name)
            )));
        }
        let slot = match name {
            b"R" | b"r" => Slot::Red,
            b"G" | b"g" => Slot::Green,
            b"B" | b"b" => Slot::Blue,
            b"A" | b"a" => Slot::Alpha,
            b"Y" | b"y" => Slot::Luma,
            _ => Slot::Other,
        };
        channels.push(Channel { pixel_type, slot });
    }
    Ok(channels)
}

fn read_sample(samples: &[u8], x: usize, pixel_type: PixelType) -> f32 {
    match pixel_type {
        PixelType::Half => {
            let index = x * 2;
            half_to_f32(u16::from_le_bytes([samples[index], samples[index + 1]]))
        }
        PixelType::Float => {
            let index = x * 4;
            f32::from_le_bytes([
                samples[index],
                samples[index + 1],
                samples[index + 2],
                samples[index + 3],
            ])
        }
        PixelType::Uint => {
            let index = x * 4;
            u32::from_le_bytes([
                samples[index],
                samples[index + 1],
                samples[index + 2],
                samples[index + 3],
            ]) as f32
        }
    }
}

use crate::half_to_f32;

fn rle_decompress(source: &[u8], destination: &mut [u8]) -> Result<(), ImageError> {
    let mut source_at = 0usize;
    let mut destination_at = 0usize;
    while source_at < source.len() {
        let count = source[source_at] as i8;
        source_at += 1;
        if count < 0 {
            let literal = -(count as i32) as usize;
            let source_end = source_at
                .checked_add(literal)
                .filter(|&end| end <= source.len())
                .ok_or_else(|| corrupt("corrupt RLE literal run"))?;
            let destination_end = destination_at
                .checked_add(literal)
                .filter(|&end| end <= destination.len())
                .ok_or_else(|| corrupt("corrupt RLE literal run"))?;
            destination[destination_at..destination_end]
                .copy_from_slice(&source[source_at..source_end]);
            source_at = source_end;
            destination_at = destination_end;
        } else {
            let repeat = count as usize + 1;
            let value = *source
                .get(source_at)
                .ok_or_else(|| corrupt("corrupt RLE repeat run"))?;
            source_at += 1;
            let destination_end = destination_at
                .checked_add(repeat)
                .filter(|&end| end <= destination.len())
                .ok_or_else(|| corrupt("corrupt RLE repeat run"))?;
            destination[destination_at..destination_end].fill(value);
            destination_at = destination_end;
        }
    }
    if destination_at != destination.len() {
        return Err(corrupt(format!(
            "RLE chunk decompressed to {destination_at} bytes, expected {}",
            destination.len()
        )));
    }
    Ok(())
}

/// Undo OpenEXR's horizontal predictor, then re-interleave the even/odd byte planes.
fn undo_predictor_and_deinterleave(predicted: &mut [u8], output: &mut [u8]) {
    for index in 1..predicted.len() {
        predicted[index] = predicted[index - 1]
            .wrapping_add(predicted[index])
            .wrapping_sub(128);
    }
    let second_start = predicted.len().div_ceil(2);
    let (mut first, mut second, mut out) = (0usize, second_start, 0usize);
    while out < output.len() {
        output[out] = predicted[first];
        first += 1;
        out += 1;
        if out < output.len() {
            output[out] = predicted[second];
            second += 1;
            out += 1;
        }
    }
}

fn allocate<T: Clone>(len: usize, value: T) -> Result<Vec<T>, ImageError> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(len)
        .map_err(|_| corrupt("pixel buffer is too large to allocate"))?;
    values.resize(len, value);
    Ok(values)
}

fn corrupt(detail: impl Into<String>) -> ImageError {
    ImageError::Corrupt {
        format: FORMAT,
        detail: detail.into(),
    }
}

fn unsupported(detail: impl Into<String>) -> ImageError {
    ImageError::Unsupported {
        format: FORMAT,
        detail: detail.into(),
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    fn at(bytes: &'a [u8], pos: usize) -> Self {
        Self { bytes, pos }
    }
    fn take(&mut self, len: usize) -> Result<&'a [u8], ImageError> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|&end| end <= self.bytes.len())
            .ok_or_else(|| corrupt("unexpected end of file"))?;
        let value = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(value)
    }
    fn u32(&mut self) -> Result<u32, ImageError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn i32(&mut self) -> Result<i32, ImageError> {
        Ok(self.u32()? as i32)
    }
    fn u64(&mut self) -> Result<u64, ImageError> {
        let bytes = self.take(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }
    fn cstring(&mut self, limit: usize) -> Result<&'a [u8], ImageError> {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos] == 0 {
                let value = &self.bytes[start..self.pos];
                self.pos += 1;
                return Ok(value);
            }
            self.pos += 1;
            if self.pos - start > limit {
                break;
            }
        }
        Err(corrupt("unterminated header string"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_samples_cover_common_and_extreme_values() {
        for (bits, expected) in [
            (0x0000u16, 0.0f32),
            (0x3c00, 1.0),
            (0xbc00, -1.0),
            (0x3800, 0.5),
            (0x3400, 0.25),
            (0x7bff, 65_504.0),
            (0x0001, 2f32.powi(-24)),
            (0x8001, -(2f32.powi(-24))),
            (0x7c00, f32::INFINITY),
            (0xfc00, f32::NEG_INFINITY),
        ] {
            assert_eq!(half_to_f32(bits), expected, "half bits {bits:#06x}");
        }
        assert!(half_to_f32(0x7e00).is_nan());
    }

    #[test]
    fn predictor_and_interleave_round_trip() {
        let original: Vec<u8> = (0..64u8).map(|value| value.wrapping_mul(7)).collect();
        let predicted = original.clone();
        // Forward predictor and interleave, mirroring the C# test builder.
        let mut interleaved = vec![0u8; predicted.len()];
        let second_start = predicted.len().div_ceil(2);
        let (mut first, mut second, mut source) = (0usize, second_start, 0usize);
        while source < predicted.len() {
            interleaved[first] = predicted[source];
            first += 1;
            source += 1;
            if source < predicted.len() {
                interleaved[second] = predicted[source];
                second += 1;
                source += 1;
            }
        }
        let mut previous = interleaved[0];
        for index in 1..interleaved.len() {
            let current = interleaved[index];
            interleaved[index] = current.wrapping_sub(previous).wrapping_add(128);
            previous = current;
        }
        let mut output = vec![0u8; original.len()];
        undo_predictor_and_deinterleave(&mut interleaved, &mut output);
        assert_eq!(output, original);
    }

    #[test]
    fn corrupt_chunks_are_rejected() {
        let mut destination = [0u8; 4];
        assert!(rle_decompress(&[0x7f, 0x01], &mut destination).is_err());
        assert!(rle_decompress(&[0x00], &mut destination).is_err());
        assert!(rle_decompress(&[0x00, 0x01, 0x00, 0x02], &mut destination).is_err());
    }
}
