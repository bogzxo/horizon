//! The preview frame ring in a file two processes can both open, in the layout of
//! `PreviewFrameRingWriter` / `PreviewFrameRingReader` (`Horizon.Engine.Bridge`), so a C#
//! reader (Hex) opens what this writer makes and the other way round.
//!
//! The C# writer maps a Windows kernel object by name, or a file on the other systems. A
//! kernel object cannot be made or opened without calling the operating system directly,
//! which safe Rust does not do. The reader in C# opens a *rooted path* the same way on
//! Windows too (`Path.IsPathRooted`), so the ring here is always a file, in the shared
//! memory folder (`/dev/shm`) where there is one and the temporary folder otherwise, and
//! the file is read and written with positional file calls instead of a mapping. The bytes
//! in the file, their order and the order they are written in are those of the C# writer:
//! the pixels of a slot, then the active slot and the time, then the sequence number last.
//!
//! Nothing is made until [`SharedFrameRingWriter::ensure_capacity`] or the first
//! [`write_frame`](SharedFrameRingWriter::write_frame) of a writer the application opened.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::frame_ring::{
    DEFAULT_SLOT_COUNT, FRAME_RING_HEADER_SIZE, FRAME_RING_MAGIC, FRAME_RING_PROTOCOL_VERSION,
    FrameSlot, PREVIEW_PIXEL_FORMAT_RGBA8, SLOT_ALIGNMENT,
};

const OFFSET_MAGIC: u64 = 0;
const OFFSET_VERSION: u64 = 4;
const OFFSET_WRITE_SEQ: u64 = 8;
const OFFSET_WIDTH: u64 = 16;
const OFFSET_HEIGHT: u64 = 20;
const OFFSET_STRIDE: u64 = 24;
const OFFSET_FORMAT: u64 = 28;
const OFFSET_SLOT_COUNT: u64 = 32;
const OFFSET_ACTIVE_SLOT: u64 = 36;
const OFFSET_GENERATION: u64 = 40;
const OFFSET_SLOT_SIZE: u64 = 48;
const OFFSET_TIMESTAMP: u64 = 56;

/// The widest or tallest frame a ring is made for, a larger one is a mistake and would
/// fill the disk or the memory the folder lives in.
pub const MAX_RING_SIDE: u32 = 16_384;
/// The most bytes a ring file is allowed to take.
pub const MAX_RING_BYTES: u64 = 1 << 30;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn corrupt(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Bytes of one slot, rounded up to [`SLOT_ALIGNMENT`] (`AlignSlotSize`).
pub fn slot_size(width: u32, height: u32) -> io::Result<u64> {
    if width == 0 || height == 0 {
        return Err(invalid("Frame dimensions must be positive."));
    }
    if width > MAX_RING_SIDE || height > MAX_RING_SIDE {
        return Err(invalid(format!(
            "Frame size {width}x{height} exceeds the limit of {MAX_RING_SIDE} pixels."
        )));
    }
    let raw = u64::from(width) * 4 * u64::from(height);
    let align = SLOT_ALIGNMENT as u64;
    Ok((raw + align - 1) & !(align - 1))
}

/// Bytes of the whole file: the header and every slot (`TotalMappingBytes`).
pub fn total_bytes(width: u32, height: u32, slot_count: usize) -> io::Result<u64> {
    if slot_count < 2 {
        return Err(invalid("At least 2 slots are required."));
    }
    let total = FRAME_RING_HEADER_SIZE as u64 + slot_size(width, height)? * slot_count as u64;
    if total > MAX_RING_BYTES {
        return Err(invalid(format!(
            "A ring of {total} bytes exceeds the limit of {MAX_RING_BYTES} bytes."
        )));
    }
    Ok(total)
}

#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(unix)]
fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn write_all_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_write(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                buf = &buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read_i32(file: &File, offset: u64) -> io::Result<i32> {
    let mut bytes = [0u8; 4];
    read_exact_at(file, &mut bytes, offset)?;
    Ok(i32::from_le_bytes(bytes))
}

fn read_i64(file: &File, offset: u64) -> io::Result<i64> {
    let mut bytes = [0u8; 8];
    read_exact_at(file, &mut bytes, offset)?;
    Ok(i64::from_le_bytes(bytes))
}

fn write_i32(file: &File, offset: u64, value: i32) -> io::Result<()> {
    write_all_at(file, &value.to_le_bytes(), offset)
}

fn write_i64(file: &File, offset: u64, value: i64) -> io::Result<()> {
    write_all_at(file, &value.to_le_bytes(), offset)
}

/// Where the ring files go: the shared memory folder where the system has one.
fn ring_folder() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        let shm = Path::new("/dev/shm");
        if shm.is_dir() {
            return shm.to_path_buf();
        }
    }
    std::env::temp_dir()
}

/// A name no other ring has: the process, the generation, the time and a counter
/// (`CreateMappingName`, which has a GUID in place of the last two).
fn mapping_path(prefix: &str, generation: i64) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    ring_folder().join(format!(
        "{prefix}_{}_{generation}_{nanos:x}{count:x}.shm",
        std::process::id()
    ))
}

fn clean_prefix(prefix: &str) -> String {
    let cleaned: String = prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        "horizon_preview".to_owned()
    } else {
        cleaned
    }
}

struct Mapping {
    file: File,
    path: PathBuf,
}

/// The game's end of the ring: three slots, the newest of them named by the header.
pub struct SharedFrameRingWriter {
    prefix: String,
    mapping: Option<Mapping>,
    generation: i64,
    write_seq: i64,
    active_slot: usize,
    width: u32,
    height: u32,
    stride: u32,
    slot_size: u64,
    slot_count: usize,
}

impl SharedFrameRingWriter {
    /// A writer with no file yet. `prefix` starts the names of the files it makes, letters,
    /// digits, `_` and `-` only.
    pub fn new(prefix: Option<&str>) -> Self {
        Self {
            prefix: clean_prefix(prefix.unwrap_or("")),
            mapping: None,
            generation: 0,
            write_seq: 0,
            active_slot: 0,
            width: 0,
            height: 0,
            stride: 0,
            slot_size: 0,
            slot_count: DEFAULT_SLOT_COUNT,
        }
    }

    /// The path a reader opens, empty until the first frame (`MappingName`).
    pub fn mapping_name(&self) -> &str {
        self.mapping
            .as_ref()
            .and_then(|m| m.path.to_str())
            .unwrap_or("")
    }

    /// The generation of the file now in use, bumped each time a new one is made.
    pub fn generation(&self) -> i64 {
        self.generation
    }

    pub fn slot_count(&self) -> usize {
        self.slot_count
    }

    /// Makes a ring for frames of this size. Returns whether a new file was made, which is
    /// when the size changed (the generation goes up, readers open the new name).
    pub fn ensure_capacity(&mut self, width: u32, height: u32) -> io::Result<bool> {
        self.ensure_slots(width, height, self.slot_count)
    }

    /// Like [`ensure_capacity`](Self::ensure_capacity) with a number of slots of your own.
    pub fn ensure_slots(&mut self, width: u32, height: u32, slots: usize) -> io::Result<bool> {
        if self.mapping.is_some()
            && self.width == width
            && self.height == height
            && self.slot_count == slots
        {
            return Ok(false);
        }
        let total = total_bytes(width, height, slots)?;
        let next_slot_size = slot_size(width, height)?;
        let next_generation = self.generation + 1;
        let path = mapping_path(&self.prefix, next_generation);

        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&path)?;
        if let Err(error) = file.set_len(total) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        let stride = width * 4;
        let header = |file: &File| -> io::Result<()> {
            write_i32(file, OFFSET_MAGIC, FRAME_RING_MAGIC as i32)?;
            write_i32(file, OFFSET_VERSION, FRAME_RING_PROTOCOL_VERSION as i32)?;
            write_i64(file, OFFSET_WRITE_SEQ, 0)?;
            write_i32(file, OFFSET_WIDTH, width as i32)?;
            write_i32(file, OFFSET_HEIGHT, height as i32)?;
            write_i32(file, OFFSET_STRIDE, stride as i32)?;
            write_i32(file, OFFSET_FORMAT, PREVIEW_PIXEL_FORMAT_RGBA8 as i32)?;
            write_i32(file, OFFSET_SLOT_COUNT, slots as i32)?;
            write_i32(file, OFFSET_ACTIVE_SLOT, 0)?;
            write_i64(file, OFFSET_GENERATION, next_generation)?;
            write_i64(file, OFFSET_SLOT_SIZE, next_slot_size as i64)?;
            write_i64(file, OFFSET_TIMESTAMP, 0)
        };
        if let Err(error) = header(&file) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }

        // The old file goes only once the new one is whole
        self.release();
        self.mapping = Some(Mapping { file, path });
        self.generation = next_generation;
        self.write_seq = 0;
        self.active_slot = 0;
        self.width = width;
        self.height = height;
        self.stride = stride;
        self.slot_size = next_slot_size;
        self.slot_count = slots;
        Ok(true)
    }

    /// Writes a top-row-first RGBA8 frame into the next slot, making a new file first when
    /// the size is not the one of the ring.
    pub fn write_frame(
        &mut self,
        width: u32,
        height: u32,
        rgba_top_down: &[u8],
        timestamp_ticks: i64,
    ) -> io::Result<FrameSlot> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| invalid("Frame dimensions overflow."))?;
        if rgba_top_down.len() < expected {
            return Err(invalid(format!(
                "Expected at least {expected} pixel bytes, got {}.",
                rgba_top_down.len()
            )));
        }
        self.ensure_capacity(width, height)?;
        let mapping = self.mapping.as_ref().expect("ensure_capacity made a file");
        let next_slot = if self.write_seq == 0 {
            0
        } else {
            (self.active_slot + 1) % self.slot_count
        };
        let next_seq = self.write_seq + 1;
        let offset = FRAME_RING_HEADER_SIZE as u64 + next_slot as u64 * self.slot_size;
        write_all_at(&mapping.file, &rgba_top_down[..expected], offset)?;
        // The slot first, then which slot, then the sequence number a reader waits on
        write_i32(&mapping.file, OFFSET_ACTIVE_SLOT, next_slot as i32)?;
        write_i64(&mapping.file, OFFSET_TIMESTAMP, timestamp_ticks)?;
        write_i64(&mapping.file, OFFSET_WRITE_SEQ, next_seq)?;
        self.active_slot = next_slot;
        self.write_seq = next_seq;
        Ok(FrameSlot {
            generation: self.generation,
            sequence: next_seq,
            slot: next_slot,
            width: self.width,
            height: self.height,
            stride: self.stride,
            timestamp_ticks,
        })
    }

    fn release(&mut self) {
        if let Some(mapping) = self.mapping.take() {
            drop(mapping.file);
            // A reader on Windows may still hold it open, the file is then left for the
            // temporary folder to lose (`ReleaseMappingLocked` also ignores this)
            let _ = std::fs::remove_file(&mapping.path);
        }
    }
}

impl Drop for SharedFrameRingWriter {
    fn drop(&mut self) {
        self.release();
    }
}

impl std::fmt::Debug for SharedFrameRingWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedFrameRingWriter")
            .field("mapping_name", &self.mapping_name())
            .field("generation", &self.generation)
            .field("write_seq", &self.write_seq)
            .finish_non_exhaustive()
    }
}

/// The other end of the ring, for a tool that reads what a game wrote (`PreviewFrameRingReader`).
pub struct SharedFrameRingReader {
    file: File,
    path: PathBuf,
    generation: i64,
    width: u32,
    height: u32,
    stride: u32,
    slot_count: usize,
    slot_size: u64,
}

impl SharedFrameRingReader {
    /// Opens the ring a `frame_ready` message named. The header is checked, a file that is
    /// not a ring or has a size that does not add up is refused.
    pub fn open(mapping_name: impl AsRef<Path>) -> io::Result<Self> {
        let path = mapping_name.as_ref().to_path_buf();
        if path.as_os_str().is_empty() {
            return Err(invalid("Mapping name is empty."));
        }
        let file = OpenOptions::new().read(true).open(&path)?;
        let length = file.metadata()?.len();
        if length < FRAME_RING_HEADER_SIZE as u64 {
            return Err(corrupt("The preview ring is shorter than its header."));
        }
        let magic = read_i32(&file, OFFSET_MAGIC)? as u32;
        let version = read_i32(&file, OFFSET_VERSION)? as u32;
        if magic != FRAME_RING_MAGIC {
            return Err(corrupt(format!(
                "Invalid preview ring magic 0x{magic:08X}."
            )));
        }
        if version != FRAME_RING_PROTOCOL_VERSION {
            return Err(corrupt(format!(
                "Unsupported preview ring protocol version {version}."
            )));
        }
        let width = read_i32(&file, OFFSET_WIDTH)?;
        let height = read_i32(&file, OFFSET_HEIGHT)?;
        let stride = read_i32(&file, OFFSET_STRIDE)?;
        let format = read_i32(&file, OFFSET_FORMAT)?;
        let slot_count = read_i32(&file, OFFSET_SLOT_COUNT)?;
        let generation = read_i64(&file, OFFSET_GENERATION)?;
        let slot_size = read_i64(&file, OFFSET_SLOT_SIZE)?;
        let sane = width > 0
            && height > 0
            && width as u32 <= MAX_RING_SIDE
            && height as u32 <= MAX_RING_SIDE
            && i64::from(stride) >= i64::from(width) * 4
            && slot_count >= 2
            && slot_size >= i64::from(stride) * i64::from(height)
            && format == PREVIEW_PIXEL_FORMAT_RGBA8 as i32;
        if !sane {
            return Err(corrupt("Corrupt preview ring header."));
        }
        let needed = FRAME_RING_HEADER_SIZE as u64 + slot_size as u64 * slot_count as u64;
        if needed > MAX_RING_BYTES || length < needed {
            return Err(corrupt(
                "The preview ring is shorter than declared in its header.",
            ));
        }
        Ok(Self {
            file,
            path,
            generation,
            width: width as u32,
            height: height as u32,
            stride: stride as u32,
            slot_count: slot_count as usize,
            slot_size: slot_size as u64,
        })
    }

    pub fn mapping_name(&self) -> &Path {
        &self.path
    }
    pub fn generation(&self) -> i64 {
        self.generation
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn stride(&self) -> u32 {
        self.stride
    }
    pub fn slot_count(&self) -> usize {
        self.slot_count
    }

    /// Bytes a destination for one frame needs.
    pub fn frame_bytes(&self) -> usize {
        self.stride as usize * self.height as usize
    }

    /// The newest sequence number written, without reading any pixels.
    pub fn current_sequence(&self) -> io::Result<i64> {
        read_i64(&self.file, OFFSET_WRITE_SEQ)
    }

    fn check_destination(&self, destination: &[u8]) -> io::Result<usize> {
        let bytes = self.frame_bytes();
        if destination.len() < bytes {
            return Err(invalid(format!(
                "Destination buffer needs at least {bytes} bytes."
            )));
        }
        Ok(bytes)
    }

    fn slot(&self, slot: usize, seq: i64, timestamp: i64) -> FrameSlot {
        FrameSlot {
            generation: self.generation,
            sequence: seq,
            slot,
            width: self.width,
            height: self.height,
            stride: self.stride,
            timestamp_ticks: timestamp,
        }
    }

    /// A read of the newest frame that was not torn by the writer coming round to the same
    /// slot while it was copied. `Ok(None)` when no frame has `min_sequence` yet or the
    /// copy was torn three times (`TryReadLatest`).
    pub fn try_read_latest(
        &self,
        destination: &mut [u8],
        min_sequence: i64,
    ) -> io::Result<Option<FrameSlot>> {
        let bytes = self.check_destination(destination)?;
        for _ in 0..3 {
            let before = read_i64(&self.file, OFFSET_WRITE_SEQ)?;
            if before < min_sequence.max(1) {
                return Ok(None);
            }
            let slot = read_i32(&self.file, OFFSET_ACTIVE_SLOT)?;
            let stamp = read_i64(&self.file, OFFSET_TIMESTAMP)?;
            let Some(slot) = usize::try_from(slot).ok().filter(|s| *s < self.slot_count) else {
                return Ok(None);
            };
            let offset = FRAME_RING_HEADER_SIZE as u64 + slot as u64 * self.slot_size;
            read_exact_at(&self.file, &mut destination[..bytes], offset)?;
            let after = read_i64(&self.file, OFFSET_WRITE_SEQ)?;
            if after - before < self.slot_count as i64 - 1 {
                return Ok(Some(self.slot(slot, before, stamp)));
            }
        }
        Ok(None)
    }

    /// A read of the slot a `frame_ready` message named. When the writer has gone on far
    /// enough that the slot may be overwritten, the newest frame is read instead
    /// (`TryReadSlot`).
    pub fn try_read_slot(
        &self,
        expected_slot: usize,
        expected_seq: i64,
        destination: &mut [u8],
    ) -> io::Result<Option<FrameSlot>> {
        let bytes = self.check_destination(destination)?;
        if expected_slot >= self.slot_count {
            return Ok(None);
        }
        let reach = self.slot_count as i64 - 1;
        let before = read_i64(&self.file, OFFSET_WRITE_SEQ)?;
        if before < expected_seq || before - expected_seq >= reach {
            return self.try_read_latest(destination, 1);
        }
        let stamp = read_i64(&self.file, OFFSET_TIMESTAMP)?;
        let offset = FRAME_RING_HEADER_SIZE as u64 + expected_slot as u64 * self.slot_size;
        read_exact_at(&self.file, &mut destination[..bytes], offset)?;
        let after = read_i64(&self.file, OFFSET_WRITE_SEQ)?;
        if after - expected_seq >= reach {
            return self.try_read_latest(destination, 1);
        }
        Ok(Some(self.slot(expected_slot, expected_seq, stamp)))
    }
}

impl std::fmt::Debug for SharedFrameRingReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedFrameRingReader")
            .field("path", &self.path)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(width: u32, height: u32, fill: u8) -> Vec<u8> {
        vec![fill; width as usize * height as usize * 4]
    }

    #[test]
    fn a_frame_written_is_the_frame_read_by_another_open() {
        let mut writer = SharedFrameRingWriter::new(Some("hz_test"));
        let slot = writer.write_frame(4, 3, &pixels(4, 3, 9), 77).unwrap();
        assert_eq!((slot.sequence, slot.slot, slot.stride), (1, 0, 16));
        let reader = SharedFrameRingReader::open(writer.mapping_name()).unwrap();
        assert_eq!(
            (reader.width(), reader.height(), reader.slot_count()),
            (4, 3, 3)
        );
        let mut out = vec![0u8; reader.frame_bytes()];
        let got = reader.try_read_latest(&mut out, 1).unwrap().unwrap();
        assert_eq!((got.sequence, got.timestamp_ticks), (1, 77));
        assert!(out.iter().all(|b| *b == 9));
    }

    #[test]
    fn slots_cycle_and_the_newest_wins() {
        let mut writer = SharedFrameRingWriter::new(None);
        let mut slots = Vec::new();
        for i in 1..=4u8 {
            slots.push(
                writer
                    .write_frame(2, 2, &pixels(2, 2, i), i64::from(i))
                    .unwrap()
                    .slot,
            );
        }
        assert_eq!(slots, [0, 1, 2, 0]);
        let reader = SharedFrameRingReader::open(writer.mapping_name()).unwrap();
        let mut out = vec![0u8; reader.frame_bytes()];
        let got = reader.try_read_latest(&mut out, 1).unwrap().unwrap();
        assert_eq!((got.sequence, got.slot), (4, 0));
        assert!(out.iter().all(|b| *b == 4));
        // an older slot that is still whole is read as itself
        let older = reader.try_read_slot(2, 3, &mut out).unwrap().unwrap();
        assert_eq!((older.sequence, older.slot), (3, 2));
        assert!(out.iter().all(|b| *b == 3));
        // one that was overwritten comes back as the newest
        let newest = reader.try_read_slot(1, 1, &mut out).unwrap().unwrap();
        assert_eq!(newest.sequence, 4);
    }

    #[test]
    fn a_resize_makes_a_new_file_and_a_new_generation() {
        let mut writer = SharedFrameRingWriter::new(None);
        writer.write_frame(2, 2, &pixels(2, 2, 1), 1).unwrap();
        let first = writer.mapping_name().to_owned();
        let first_generation = writer.generation();
        writer.write_frame(8, 4, &pixels(8, 4, 2), 2).unwrap();
        assert_ne!(writer.mapping_name(), first);
        assert_eq!(writer.generation(), first_generation + 1);
        let reader = SharedFrameRingReader::open(writer.mapping_name()).unwrap();
        assert_eq!(
            (reader.width(), reader.height(), reader.generation()),
            (8, 4, 2)
        );
    }

    #[test]
    fn dropping_the_writer_removes_the_file() {
        let mut writer = SharedFrameRingWriter::new(None);
        writer.write_frame(2, 2, &pixels(2, 2, 1), 1).unwrap();
        let path = PathBuf::from(writer.mapping_name());
        assert!(path.exists());
        drop(writer);
        assert!(!path.exists());
    }

    #[test]
    fn what_is_not_a_ring_is_refused() {
        let path = std::env::temp_dir().join(format!("hz_not_a_ring_{}.bin", std::process::id()));
        std::fs::write(&path, vec![0u8; 256]).unwrap();
        let error = SharedFrameRingReader::open(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        std::fs::write(&path, b"short").unwrap();
        assert_eq!(
            SharedFrameRingReader::open(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn sizes_are_limited_and_a_short_buffer_is_refused() {
        let mut writer = SharedFrameRingWriter::new(None);
        assert!(writer.write_frame(0, 4, &[], 0).is_err());
        assert!(writer.write_frame(MAX_RING_SIDE + 1, 1, &[], 0).is_err());
        assert!(writer.write_frame(4, 4, &[0u8; 8], 0).is_err());
        assert!(total_bytes(4, 4, 1).is_err());
    }
}
