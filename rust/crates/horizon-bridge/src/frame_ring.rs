use std::fmt;
use std::sync::{Arc, Mutex};

pub const FRAME_RING_MAGIC: u32 = 0x485A_5052; // "HZPR"
pub const FRAME_RING_PROTOCOL_VERSION: u32 = 1;
pub const FRAME_RING_HEADER_SIZE: usize = 64;
pub const DEFAULT_SLOT_COUNT: usize = 3;
pub const SLOT_ALIGNMENT: usize = 64;
pub const PREVIEW_PIXEL_FORMAT_RGBA8: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSlot {
    pub generation: i64,
    pub sequence: i64,
    pub slot: usize,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub timestamp_ticks: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameRingError {
    InvalidDimensions,
    InvalidSlotCount,
    BufferTooSmall { expected: usize, actual: usize },
    Empty,
}

impl fmt::Display for FrameRingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions => write!(f, "frame dimensions must be positive"),
            Self::InvalidSlotCount => write!(f, "at least 2 slots are required"),
            Self::BufferTooSmall { expected, actual } => {
                write!(
                    f,
                    "frame buffer needs at least {expected} bytes, got {actual}"
                )
            }
            Self::Empty => write!(f, "no frame has been written"),
        }
    }
}

impl std::error::Error for FrameRingError {}

#[derive(Debug)]
struct RingState {
    generation: i64,
    write_seq: i64,
    active_slot: usize,
    width: u32,
    height: u32,
    stride: u32,
    slot_count: usize,
    slot_size: usize,
    timestamp_ticks: i64,
    slots: Vec<u8>, // slot_count * slot_size
}

impl RingState {
    fn new(
        width: u32,
        height: u32,
        slot_count: usize,
        generation: i64,
    ) -> Result<Self, FrameRingError> {
        if width == 0 || height == 0 {
            return Err(FrameRingError::InvalidDimensions);
        }
        if slot_count < 2 {
            return Err(FrameRingError::InvalidSlotCount);
        }
        let stride = width * 4;
        let raw = (stride as usize) * (height as usize);
        let slot_size = align_up(raw, SLOT_ALIGNMENT);
        Ok(Self {
            generation,
            write_seq: 0,
            active_slot: 0,
            width,
            height,
            stride,
            slot_count,
            slot_size,
            timestamp_ticks: 0,
            slots: vec![0u8; slot_size * slot_count],
        })
    }

    fn byte_count(&self) -> usize {
        (self.stride as usize) * (self.height as usize)
    }

    fn slot_slice(&self, slot: usize) -> &[u8] {
        let start = slot * self.slot_size;
        let end = start + self.byte_count();
        &self.slots[start..end]
    }
}

fn align_up(value: usize, align: usize) -> usize {
    (value + align - 1) & !(align - 1)
}

/// Portable in-memory CPU frame ring (triple-buffer by default).
///
/// This mirrors the metadata/slot semantics of Horizon's shared-memory preview
/// ring but stores pixels in process memory for safe, headless testing.
#[derive(Debug, Clone)]
pub struct FrameRing {
    inner: Arc<Mutex<RingState>>,
}

impl FrameRing {
    pub fn new(width: u32, height: u32) -> Result<Self, FrameRingError> {
        Self::with_slot_count(width, height, DEFAULT_SLOT_COUNT)
    }

    pub fn with_slot_count(
        width: u32,
        height: u32,
        slot_count: usize,
    ) -> Result<Self, FrameRingError> {
        Ok(Self {
            inner: Arc::new(Mutex::new(RingState::new(width, height, slot_count, 1)?)),
        })
    }

    pub fn reader(&self) -> FrameRingReader {
        FrameRingReader {
            inner: Arc::clone(&self.inner),
        }
    }

    pub fn ensure_capacity(&self, width: u32, height: u32) -> Result<bool, FrameRingError> {
        let mut state = self.inner.lock().expect("frame ring poisoned");
        if state.width == width && state.height == height {
            return Ok(false);
        }
        let next_gen = state.generation + 1;
        let slot_count = state.slot_count;
        *state = RingState::new(width, height, slot_count, next_gen)?;
        Ok(true)
    }

    pub fn write_frame(
        &self,
        width: u32,
        height: u32,
        rgba_top_down: &[u8],
        timestamp_ticks: i64,
    ) -> Result<FrameSlot, FrameRingError> {
        let mut state = self.inner.lock().expect("frame ring poisoned");
        if state.width != width || state.height != height {
            let next_gen = state.generation + 1;
            let slot_count = state.slot_count;
            *state = RingState::new(width, height, slot_count, next_gen)?;
        }
        let expected = state.byte_count();
        if rgba_top_down.len() < expected {
            return Err(FrameRingError::BufferTooSmall {
                expected,
                actual: rgba_top_down.len(),
            });
        }
        let next_slot = if state.write_seq == 0 {
            0
        } else {
            (state.active_slot + 1) % state.slot_count
        };
        let next_seq = state.write_seq + 1;
        let start = next_slot * state.slot_size;
        state.slots[start..start + expected].copy_from_slice(&rgba_top_down[..expected]);
        state.active_slot = next_slot;
        state.write_seq = next_seq;
        state.timestamp_ticks = timestamp_ticks;
        Ok(FrameSlot {
            generation: state.generation,
            sequence: next_seq,
            slot: next_slot,
            width: state.width,
            height: state.height,
            stride: state.stride,
            timestamp_ticks,
        })
    }

    pub fn generation(&self) -> i64 {
        self.inner.lock().expect("frame ring poisoned").generation
    }
}

#[derive(Debug, Clone)]
pub struct FrameRingReader {
    inner: Arc<Mutex<RingState>>,
}

impl FrameRingReader {
    pub fn current_sequence(&self) -> i64 {
        self.inner.lock().expect("frame ring poisoned").write_seq
    }

    pub fn try_read_latest(
        &self,
        destination: &mut [u8],
    ) -> Result<Option<FrameSlot>, FrameRingError> {
        let state = self.inner.lock().expect("frame ring poisoned");
        if state.write_seq < 1 {
            return Ok(None);
        }
        let expected = state.byte_count();
        if destination.len() < expected {
            return Err(FrameRingError::BufferTooSmall {
                expected,
                actual: destination.len(),
            });
        }
        let slot = state.active_slot;
        destination[..expected].copy_from_slice(state.slot_slice(slot));
        Ok(Some(FrameSlot {
            generation: state.generation,
            sequence: state.write_seq,
            slot,
            width: state.width,
            height: state.height,
            stride: state.stride,
            timestamp_ticks: state.timestamp_ticks,
        }))
    }

    pub fn metadata(&self) -> Option<FrameSlot> {
        let state = self.inner.lock().expect("frame ring poisoned");
        if state.write_seq < 1 {
            return None;
        }
        Some(FrameSlot {
            generation: state.generation,
            sequence: state.write_seq,
            slot: state.active_slot,
            width: state.width,
            height: state.height,
            stride: state.stride,
            timestamp_ticks: state.timestamp_ticks,
        })
    }
}
