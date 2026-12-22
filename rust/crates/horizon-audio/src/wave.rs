use crate::{AudioError, Sound};

/// Decodes a RIFF/WAVE file into a [Sound].
///
/// Supports PCM (8/16/24/32-bit integer) and 32-bit float samples, mono or multi-channel.
/// For multi-channel audio, the first two channels are used (left/right); mono is duplicated to stereo.
pub fn decode_wav(bytes: &[u8], name: impl Into<String>) -> Result<Sound, AudioError> {
    let name = name.into();
    if bytes.len() < 12 || !tag(bytes, 0, b"RIFF") || !tag(bytes, 8, b"WAVE") {
        return Err(AudioError::InvalidFormat(
            "it isn't a RIFF WAVE file.".into(),
        ));
    }

    let mut format: u16 = 0;
    let mut channels: u16 = 0;
    let mut rate: u32 = 0;
    let mut bits: u16 = 0;
    let mut data: Option<&[u8]> = None;

    let mut at: usize = 12;
    while at + 8 <= bytes.len() {
        let raw_size = read_u32_le(bytes, at + 4) as usize;
        let remaining = bytes.len() - at - 8;
        if raw_size > remaining {
            return Err(AudioError::InvalidFormat(
                "it has a chunk larger than the file.".into(),
            ));
        }
        let chunk = &bytes[at + 8..at + 8 + raw_size];

        if tag(bytes, at, b"fmt ") && chunk.len() >= 16 {
            format = read_u16_le(chunk, 0);
            channels = read_u16_le(chunk, 2);
            rate = read_u32_le(chunk, 4);
            bits = read_u16_le(chunk, 14);
            // WAVE_FORMAT_EXTENSIBLE: actual format is in the subformat GUID's first two bytes.
            if format == 0xFFFE && chunk.len() >= 26 {
                format = read_u16_le(chunk, 24);
            }
        } else if tag(bytes, at, b"data") {
            data = Some(chunk);
        }

        // Chunks are word-aligned to even sizes.
        let next = at
            .checked_add(8)
            .and_then(|v| v.checked_add(raw_size))
            .and_then(|v| v.checked_add(raw_size & 1))
            .ok_or_else(|| AudioError::InvalidFormat("it has an invalid chunk size.".into()))?;
        if next > bytes.len() {
            break;
        }
        at = next;
    }

    let data =
        data.ok_or_else(|| AudioError::InvalidFormat("it has no format or no samples.".into()))?;
    if channels < 1 || rate < 1 || data.is_empty() {
        return Err(AudioError::InvalidFormat(
            "it has no format or no samples.".into(),
        ));
    }
    if format != 1 && format != 3 {
        return Err(AudioError::Unsupported(format!(
            "its samples are kind {format}, only plain whole numbers and floats are read."
        )));
    }

    let bytes_per_sample = (bits / 8) as usize;
    if bits % 8 != 0 || !(1..=4).contains(&bytes_per_sample) || (format == 3 && bits != 32) {
        return Err(AudioError::Unsupported(format!(
            "its samples are {bits} bits."
        )));
    }

    let frame_bytes = bytes_per_sample
        .checked_mul(channels as usize)
        .ok_or_else(|| AudioError::InvalidFormat("it has an invalid frame size.".into()))?;
    if frame_bytes == 0 {
        return Err(AudioError::InvalidFormat(
            "it has an invalid frame size.".into(),
        ));
    }
    let frame_count = data.len() / frame_bytes;
    let total_samples = frame_count.checked_mul(2).ok_or_else(|| {
        AudioError::InvalidFormat("it has too many samples to fit in memory.".into())
    })?;

    let mut samples = vec![0i16; total_samples];
    let payload_len = frame_count * frame_bytes;
    let payload = &data[..payload_len];

    // Fast paths for common little-endian formats.
    if format == 1 && bytes_per_sample == 2 {
        decode_pcm16(payload, channels as usize, &mut samples);
    } else if format == 3 && bytes_per_sample == 4 {
        decode_f32(payload, channels as usize, &mut samples);
    } else {
        for frame in 0..frame_count {
            let base = frame * frame_bytes;
            let left = sample_to_i16(
                &payload[base..base + bytes_per_sample],
                format,
                bytes_per_sample,
            );
            let right = if channels > 1 {
                sample_to_i16(
                    &payload[base + bytes_per_sample..base + bytes_per_sample * 2],
                    format,
                    bytes_per_sample,
                )
            } else {
                left
            };
            samples[frame * 2] = left;
            samples[frame * 2 + 1] = right;
        }
    }

    Sound::new(samples, rate, name)
}

fn decode_pcm16(payload: &[u8], channels: usize, out: &mut [i16]) {
    let frame_count = out.len() / 2;
    if channels == 1 {
        for frame in 0..frame_count {
            let s = clamp_i16(read_i16_le(payload, frame * 2));
            out[frame * 2] = s;
            out[frame * 2 + 1] = s;
        }
    } else if channels == 2 {
        for (i, out_sample) in out.iter_mut().enumerate() {
            *out_sample = clamp_i16(read_i16_le(payload, i * 2));
        }
    } else {
        for frame in 0..frame_count {
            let at = frame * channels;
            let left = clamp_i16(read_i16_le(payload, at * 2));
            let right = clamp_i16(read_i16_le(payload, (at + 1) * 2));
            out[frame * 2] = left;
            out[frame * 2 + 1] = right;
        }
    }
}

fn decode_f32(payload: &[u8], channels: usize, out: &mut [i16]) {
    let frame_count = out.len() / 2;
    if channels == 1 {
        for frame in 0..frame_count {
            let s = Sound::to_sample(read_f32_le(payload, frame * 4));
            out[frame * 2] = s;
            out[frame * 2 + 1] = s;
        }
    } else if channels == 2 {
        for (i, out_sample) in out.iter_mut().enumerate() {
            *out_sample = Sound::to_sample(read_f32_le(payload, i * 4));
        }
    } else {
        for frame in 0..frame_count {
            let at = frame * channels;
            out[frame * 2] = Sound::to_sample(read_f32_le(payload, at * 4));
            out[frame * 2 + 1] = Sound::to_sample(read_f32_le(payload, (at + 1) * 4));
        }
    }
}

fn sample_to_i16(bytes: &[u8], format: u16, bytes_per_sample: usize) -> i16 {
    if format == 3 {
        return Sound::to_sample(read_f32_le(bytes, 0));
    }
    match bytes_per_sample {
        1 => Sound::to_sample((bytes[0] as f32 - 128.0) / 128.0),
        2 => clamp_i16(read_i16_le(bytes, 0)),
        3 => {
            let value = (bytes[0] as i32) | ((bytes[1] as i32) << 8) | ((bytes[2] as i32) << 16);
            // Sign-extend 24-bit.
            let signed = ((value << 8) >> 8) as f32;
            Sound::to_sample(signed / 8_388_608.0)
        }
        4 => Sound::to_sample(read_i32_le(bytes, 0) as f32 / 2_147_483_648.0),
        _ => 0,
    }
}

fn clamp_i16(value: i16) -> i16 {
    // Keep symmetric range [-32767, 32767] like C# does.
    if value < -i16::MAX { -i16::MAX } else { value }
}

fn tag(bytes: &[u8], at: usize, tag: &[u8]) -> bool {
    bytes.get(at..at + tag.len()) == Some(tag)
}

fn read_u16_le(bytes: &[u8], at: usize) -> u16 {
    let b = &bytes[at..at + 2];
    u16::from_le_bytes([b[0], b[1]])
}

fn read_i16_le(bytes: &[u8], at: usize) -> i16 {
    let b = &bytes[at..at + 2];
    i16::from_le_bytes([b[0], b[1]])
}

fn read_u32_le(bytes: &[u8], at: usize) -> u32 {
    let b = &bytes[at..at + 4];
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn read_i32_le(bytes: &[u8], at: usize) -> i32 {
    let b = &bytes[at..at + 4];
    i32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn read_f32_le(bytes: &[u8], at: usize) -> f32 {
    let b = &bytes[at..at + 4];
    f32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
