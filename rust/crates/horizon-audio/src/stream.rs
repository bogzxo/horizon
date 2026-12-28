use std::io::{Cursor, Read, Seek};

use lewton::inside_ogg::OggStreamReader;

use crate::{AudioError, Sound};

/// A streaming audio source that produces interleaved stereo `f32` frames.
pub trait AudioStream {
    /// Sample rate of frames produced by `read`.
    fn sample_rate(&self) -> u32;

    /// Fills `out` with interleaved stereo frames `[L, R, L, R, ...]`.
    /// Returns the number of frames written. Returns 0 at end of stream.
    fn read(&mut self, out: &mut [f32]) -> usize;

    /// Rewinds to the beginning. Returns an error if seeking is not supported/fails.
    fn rewind(&mut self) -> Result<(), AudioError>;

    /// Whether [`seek`](Self::seek) works on this stream. A stream that can only play from the start (or rewind)
    /// leaves this as it is, and the mixer refuses to seek it.
    fn can_seek(&self) -> bool {
        false
    }

    /// Moves to `seconds` from the start, so the next frames read come from there. Streams that cannot place
    /// themselves refuse. Vorbis lands on the page that holds the moment, a few milliseconds early at most.
    fn seek(&mut self, seconds: f64) -> Result<(), AudioError> {
        let _ = seconds;
        Err(AudioError::Unsupported(
            "this stream only supports playback from the start.".into(),
        ))
    }
}

/// An Ogg Vorbis stream decoded incrementally, suitable for music.
///
/// Decodes packets on demand so the whole track does not need to be held in memory.
pub struct OggStream<R: Read + Seek> {
    /// `None` only after a rewind that could not read the headers again.
    reader: Option<OggStreamReader<R>>,
    sample_rate: u32,
    channels: usize,
    name: String,
    // Buffered interleaved samples from the decoder in source channel layout.
    block: Vec<i16>,
    block_pos: usize,
}

impl OggStream<Cursor<Vec<u8>>> {
    /// Opens an Ogg Vorbis stream from owned bytes.
    pub fn from_bytes(bytes: Vec<u8>, name: impl Into<String>) -> Result<Self, AudioError> {
        Self::new(Cursor::new(bytes), name)
    }
    /// Opens an Ogg Vorbis stream from a [`horizon_content::ContentSource`].
    #[cfg(feature = "content")]
    pub fn load_from_source(
        source: &dyn horizon_content::ContentSource,
        path: &str,
    ) -> Result<Self, AudioError> {
        use horizon_content::ReadAll;
        let resolved = source.resolve_path(path);
        let cursor = source
            .open_seekable(&resolved)
            .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
        Self::new(cursor, resolved)
    }

    /// Opens an Ogg Vorbis stream from a [`horizon_content::ContentStore`].
    #[cfg(feature = "content")]
    pub fn load_from_store(
        store: &horizon_content::ContentStore,
        path: &str,
    ) -> Result<Self, AudioError> {
        let resolved = store.resolve_path(path);
        let cursor = store
            .open_seekable(&resolved)
            .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
        Self::new(cursor, resolved)
    }
}

impl<'a> OggStream<Cursor<&'a [u8]>> {
    /// Opens an Ogg Vorbis stream from a borrowed byte slice.
    pub fn from_slice(bytes: &'a [u8], name: impl Into<String>) -> Result<Self, AudioError> {
        Self::new(Cursor::new(bytes), name)
    }
}

impl<R: Read + Seek> OggStream<R> {
    /// Opens an Ogg Vorbis stream from a reader.
    pub fn new(reader: R, name: impl Into<String>) -> Result<Self, AudioError> {
        let reader = OggStreamReader::new(reader)
            .map_err(|e| AudioError::Decode(format!("ogg decode error: {e}")))?;
        let sample_rate = reader.ident_hdr.audio_sample_rate.max(1);
        let channels = (reader.ident_hdr.audio_channels as usize).max(1);
        Ok(Self {
            reader: Some(reader),
            sample_rate,
            channels,
            name: name.into(),
            block: Vec::new(),
            block_pos: 0,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn fill_block(&mut self) -> Result<bool, AudioError> {
        while self.block_pos >= self.block.len() {
            let Some(reader) = self.reader.as_mut() else {
                return Ok(false);
            };
            match reader
                .read_dec_packet_itl()
                .map_err(|e| AudioError::Decode(format!("ogg decode error: {e}")))?
            {
                Some(packet) => {
                    self.block = packet;
                    self.block_pos = 0;
                }
                None => {
                    self.block.clear();
                    self.block_pos = 0;
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

impl<R: Read + Seek> AudioStream for OggStream<R> {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn read(&mut self, out: &mut [f32]) -> usize {
        self.read_checked(out).unwrap_or(0)
    }

    fn rewind(&mut self) -> Result<(), AudioError> {
        self.block.clear();
        self.block_pos = 0;
        // Seeking to granule 0 lands on the header pages (their granule position is 0 too), and the decoder
        // would take them for audio and end the stream: go back to the first byte and read the headers again.
        let reader = self.reader.take().ok_or_else(|| {
            AudioError::Decode("ogg stream is closed after a failed rewind".into())
        })?;
        let mut packets = reader.into_inner();
        packets
            .seek_bytes(std::io::SeekFrom::Start(0))
            .map_err(|e| AudioError::Decode(format!("ogg seek error: {e}")))?;
        let reader = OggStreamReader::from_ogg_reader(packets)
            .map_err(|e| AudioError::Decode(format!("ogg decode error: {e}")))?;
        self.reader = Some(reader);
        Ok(())
    }

    fn can_seek(&self) -> bool {
        true
    }

    fn seek(&mut self, seconds: f64) -> Result<(), AudioError> {
        if !seconds.is_finite() || seconds <= 0.0 {
            return self.rewind();
        }
        let granule = (seconds * f64::from(self.sample_rate)) as u64;
        let reader = self.reader.as_mut().ok_or_else(|| {
            AudioError::Decode("ogg stream is closed after a failed rewind".into())
        })?;
        self.block.clear();
        self.block_pos = 0;
        reader
            .seek_absgp_pg(granule)
            .map_err(|e| AudioError::Decode(format!("ogg seek error: {e}")))
    }
}

impl<R: Read + Seek> OggStream<R> {
    /// Distinguish a corrupt packet from a clean end of stream during asset decoding.
    pub fn read_checked(&mut self, out: &mut [f32]) -> Result<usize, AudioError> {
        let wanted_frames = out.len() / 2;
        let mut written = 0usize;
        while written < wanted_frames {
            let has = self.fill_block()?;
            if !has {
                break;
            }

            let available_samples = self.block.len().saturating_sub(self.block_pos);
            let available_frames = available_samples / self.channels;
            if available_frames == 0 {
                self.block.clear();
                self.block_pos = 0;
                continue;
            }

            let take = available_frames.min(wanted_frames - written);
            for frame in 0..take {
                let src = self.block_pos + frame * self.channels;
                let left = self.block[src] as f32 * Sound::SCALE;
                let right = self.block[src + right_of(self.channels)] as f32 * Sound::SCALE;
                let dst = (written + frame) * 2;
                out[dst] = left;
                out[dst + 1] = right;
            }
            self.block_pos += take * self.channels;
            written += take;
        }
        Ok(written)
    }
}

/// Where the right channel is in a frame of Vorbis. With three of them, and from five on, the one in the middle comes between
/// left and right.
fn right_of(channels: usize) -> usize {
    match channels {
        0 | 1 => 0,
        2 | 4 => 1,
        _ => 2,
    }
}

#[cfg(test)]
#[test]
fn the_right_channel_is_not_the_one_in_the_middle() {
    assert_eq!([1, 2, 3, 4, 5, 6, 7, 8].map(right_of), [0, 1, 2, 1, 2, 2, 2, 2]);
}

/// Decodes a whole Ogg Vorbis stream into a [`Sound`].
///
/// This is the in-memory equivalent of C#'s `Sound.ReadOgg` for short effects.
pub fn decode_ogg(bytes: &[u8], name: impl Into<String>) -> Result<Sound, AudioError> {
    let name = name.into();
    let mut stream = OggStream::from_slice(bytes, name.clone())?;
    let mut interleaved = Vec::<i16>::new();
    let mut buf = [0.0f32; 4096 * 2];
    loop {
        let frames = stream.read_checked(&mut buf)?;
        if frames == 0 {
            break;
        }
        for &sample in &buf[..frames * 2] {
            interleaved.push(Sound::to_sample(sample));
        }
    }
    Sound::new(interleaved, stream.sample_rate(), name)
}
