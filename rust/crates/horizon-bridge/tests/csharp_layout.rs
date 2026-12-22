//! The ring file as `PreviewFrameRing.cs` lays it out, built byte by byte from that source and
//! read back, and the file the Rust writer makes read the way `PreviewFrameRingReader` reads
//! it. These cross-read the two sides from their source text only: no C# code ran to make or
//! read a byte here. The checks against a real C# process are listed in `docs/coverage/bridge.md`.
//!
//! C# keys (line numbers of `Horizon/Engine/Bridge/PreviewFrameRing.cs`): header layout 28-45,
//! offsets 55-66, `AlignSlotSize` 69-77, `CreateMappingName` 88-100, writer 106-306
//! (`EnsureCapacity` 148-226, `WriteFrame` 228-275), reader 324-503 (constructor and checks
//! 343-365, `Open` 367-399, `TryReadLatest` 421-463, `TryReadSlot` 466-497).

#![cfg(not(target_arch = "wasm32"))]

use std::path::PathBuf;

use horizon_bridge::{FRAME_RING_HEADER_SIZE, SharedFrameRingReader, SharedFrameRingWriter};

const MAGIC: u32 = 0x485A_5052;
const OFFSET_MAGIC: usize = 0;
const OFFSET_VERSION: usize = 4;
const OFFSET_WRITE_SEQ: usize = 8;
const OFFSET_WIDTH: usize = 16;
const OFFSET_HEIGHT: usize = 20;
const OFFSET_STRIDE: usize = 24;
const OFFSET_FORMAT: usize = 28;
const OFFSET_SLOT_COUNT: usize = 32;
const OFFSET_ACTIVE_SLOT: usize = 36;
const OFFSET_GENERATION: usize = 40;
const OFFSET_SLOT_SIZE: usize = 48;
const OFFSET_TIMESTAMP: usize = 56;

/// `PreviewFrameRingLayout.AlignSlotSize` for RGBA8.
fn align_slot_size(width: i64, height: i64) -> i64 {
    let raw = width * 4 * height;
    (raw + 63) & !63
}

#[derive(Clone)]
struct Header {
    magic: u32,
    version: u32,
    write_seq: i64,
    width: i32,
    height: i32,
    stride: i32,
    format: i32,
    slot_count: i32,
    active_slot: i32,
    generation: i64,
    slot_size: i64,
    timestamp: i64,
}

impl Header {
    /// What `EnsureCapacity` writes, then `WriteFrame` once `write_seq` frames were written.
    fn csharp(width: i32, height: i32, slots: i32, write_seq: i64, active_slot: i32) -> Self {
        Self {
            magic: MAGIC,
            version: 1,
            write_seq,
            width,
            height,
            stride: width * 4,
            format: 1,
            slot_count: slots,
            active_slot,
            generation: 2,
            slot_size: align_slot_size(width as i64, height as i64),
            timestamp: 777,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; 64];
        let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
        put(OFFSET_MAGIC, &self.magic.to_le_bytes());
        put(OFFSET_VERSION, &self.version.to_le_bytes());
        put(OFFSET_WRITE_SEQ, &self.write_seq.to_le_bytes());
        put(OFFSET_WIDTH, &self.width.to_le_bytes());
        put(OFFSET_HEIGHT, &self.height.to_le_bytes());
        put(OFFSET_STRIDE, &self.stride.to_le_bytes());
        put(OFFSET_FORMAT, &self.format.to_le_bytes());
        put(OFFSET_SLOT_COUNT, &self.slot_count.to_le_bytes());
        put(OFFSET_ACTIVE_SLOT, &self.active_slot.to_le_bytes());
        put(OFFSET_GENERATION, &self.generation.to_le_bytes());
        put(OFFSET_SLOT_SIZE, &self.slot_size.to_le_bytes());
        put(OFFSET_TIMESTAMP, &self.timestamp.to_le_bytes());
        out
    }

    /// The file `SetLength(64 + slotSize * slots)` makes, with slot `n` filled with `n + 1`.
    fn file(&self) -> Vec<u8> {
        let mut out = self.bytes();
        for slot in 0..self.slot_count.max(0) {
            out.extend(std::iter::repeat_n(
                slot as u8 + 1,
                self.slot_size.max(0) as usize,
            ));
        }
        out
    }
}

static NEXT_FILE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct TempRing(PathBuf);

impl TempRing {
    fn new(tag: &str, bytes: &[u8]) -> Self {
        // One file per call: two tests that use the same tag (the case "stride" of the header
        // checks and the test of that name) run side by side and must not share, truncate or
        // remove each other's file.
        let path = std::env::temp_dir().join(format!(
            "horizon_bridge_layout_{}_{}_{tag}.shm",
            std::process::id(),
            NEXT_FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }
}

impl Drop for TempRing {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn slot_sizes_are_rounded_up_to_64_bytes_as_align_slot_size_does() {
    // 3x1 is 12 bytes, 16x4 is 256, 17x3 is 204, 1x1 is 4
    for (w, h, expected) in [
        (3, 1, 64),
        (16, 4, 256),
        (17, 3, 256),
        (1, 1, 64),
        (1920, 1080, 8_294_400),
    ] {
        assert_eq!(align_slot_size(w, h), expected, "{w}x{h}");
    }
    // and the Rust writer's file is the size the C# writer's mapping would be
    for (w, h) in [(3u32, 1u32), (16, 4), (17, 3), (5, 7)] {
        let mut writer = SharedFrameRingWriter::new(None);
        writer
            .write_frame(w, h, &vec![1u8; (w * h * 4) as usize], 0)
            .unwrap();
        let len = std::fs::metadata(writer.mapping_name()).unwrap().len() as i64;
        assert_eq!(len, 64 + 3 * align_slot_size(w as i64, h as i64), "{w}x{h}");
    }
}

#[test]
fn a_ring_built_from_the_csharp_layout_is_read_by_the_rust_reader() {
    let header = Header::csharp(3, 2, 3, 4, 1);
    let file = TempRing::new("read", &header.file());
    let reader = SharedFrameRingReader::open(&file.0).unwrap();
    assert_eq!(
        (reader.width(), reader.height(), reader.stride()),
        (3, 2, 12)
    );
    assert_eq!(reader.slot_count(), 3);
    assert_eq!(reader.generation(), 2);
    assert_eq!(reader.current_sequence().unwrap(), 4);

    let mut out = vec![0u8; reader.frame_bytes()];
    assert_eq!(
        reader.frame_bytes(),
        24,
        "Stride * Height, not the padded slot"
    );
    let slot = reader.try_read_latest(&mut out, 1).unwrap().unwrap();
    assert_eq!(
        (slot.slot, slot.sequence, slot.timestamp_ticks),
        (1, 4, 777)
    );
    assert!(out.iter().all(|b| *b == 2), "slot 1 holds 2s");
}

#[test]
fn try_read_slot_reads_the_slot_named_while_it_is_safe_and_the_latest_after() {
    let header = Header::csharp(3, 2, 3, 4, 1);
    let file = TempRing::new("slot", &header.file());
    let reader = SharedFrameRingReader::open(&file.0).unwrap();
    let mut out = vec![0u8; reader.frame_bytes()];

    // seq 4 in slot 1 is what the writer says is newest: read as named
    let slot = reader.try_read_slot(1, 4, &mut out).unwrap().unwrap();
    assert_eq!((slot.slot, slot.sequence), (1, 4));

    // seq 3 is one frame behind (slots - 1 = 2 frames of reach): slot 0 as named
    let slot = reader.try_read_slot(0, 3, &mut out).unwrap().unwrap();
    assert_eq!((slot.slot, slot.sequence), (0, 3));
    assert!(out.iter().all(|b| *b == 1));

    // seq 2 is two behind, the slot may be overwritten: the newest is read instead
    let slot = reader.try_read_slot(0, 2, &mut out).unwrap().unwrap();
    assert_eq!((slot.slot, slot.sequence), (1, 4));
    assert!(out.iter().all(|b| *b == 2));

    // a slot that does not exist, and a sequence that does not exist yet, give nothing
    assert!(reader.try_read_slot(3, 4, &mut out).unwrap().is_none());
    assert!(
        reader.try_read_slot(1, 9, &mut out).unwrap().is_some(),
        "the newest, as `seqBefore < expectedSeq`"
    );
}

#[test]
fn nothing_is_read_before_the_first_frame_or_below_the_sequence_asked_for() {
    let empty = Header::csharp(3, 2, 3, 0, 0);
    let file = TempRing::new("empty", &empty.file());
    let reader = SharedFrameRingReader::open(&file.0).unwrap();
    let mut out = vec![0u8; reader.frame_bytes()];
    assert!(reader.try_read_latest(&mut out, 1).unwrap().is_none());

    let two = Header::csharp(3, 2, 3, 2, 1);
    let file = TempRing::new("minseq", &two.file());
    let reader = SharedFrameRingReader::open(&file.0).unwrap();
    assert!(reader.try_read_latest(&mut out, 3).unwrap().is_none());
    assert!(reader.try_read_latest(&mut out, 2).unwrap().is_some());
}

#[test]
fn a_header_the_csharp_reader_calls_corrupt_is_refused_here_too() {
    // PreviewFrameRingReader constructor: magic, version, then
    // `Width <= 0 || Height <= 0 || Stride < Width * 4 || SlotCount < 2 || SlotSize < Stride * Height`
    let good = Header::csharp(3, 2, 3, 1, 0);
    let cases: Vec<(&str, Header)> = vec![
        (
            "magic",
            Header {
                magic: 0x1234_5678,
                ..good.clone()
            },
        ),
        (
            "version",
            Header {
                version: 2,
                ..good.clone()
            },
        ),
        (
            "width",
            Header {
                width: 0,
                ..good.clone()
            },
        ),
        (
            "height",
            Header {
                height: -1,
                ..good.clone()
            },
        ),
        (
            "stride",
            Header {
                stride: 8,
                ..good.clone()
            },
        ),
        (
            "slots",
            Header {
                slot_count: 1,
                ..good.clone()
            },
        ),
        (
            "slot_size",
            Header {
                slot_size: 16,
                ..good.clone()
            },
        ),
    ];
    for (tag, header) in cases {
        let file = TempRing::new(tag, &header.file());
        assert!(SharedFrameRingReader::open(&file.0).is_err(), "{tag}");
    }
    // a file that holds the header and not the slots would be read past its end in C#
    let file = TempRing::new("short", &good.bytes());
    assert!(SharedFrameRingReader::open(&file.0).is_err());
}

#[test]
fn a_stride_wider_than_the_row_is_read_by_stride_as_the_csharp_reader_does() {
    // Stride >= Width * 4 is allowed, `TryReadLatest` copies Stride * Height bytes
    let header = Header {
        stride: 16,
        slot_size: 64,
        ..Header::csharp(3, 2, 3, 1, 0)
    };
    let file = TempRing::new("stride", &header.file());
    let reader = SharedFrameRingReader::open(&file.0).unwrap();
    assert_eq!(reader.stride(), 16);
    assert_eq!(reader.frame_bytes(), 32);
}

#[test]
fn the_rust_writers_file_passes_every_check_of_the_csharp_reader() {
    let mut writer = SharedFrameRingWriter::new(Some("horizon_preview"));
    for n in 1..=5u8 {
        writer
            .write_frame(5, 3, &vec![n; 60], n as i64 * 10)
            .unwrap();
    }
    let bytes = std::fs::read(writer.mapping_name()).unwrap();
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let i32_at = |at: usize| i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let i64_at = |at: usize| i64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());

    assert_eq!(FRAME_RING_HEADER_SIZE, 64);
    assert_eq!(u32_at(OFFSET_MAGIC), MAGIC);
    assert_eq!(u32_at(OFFSET_VERSION), 1);
    let (width, height, stride) = (
        i32_at(OFFSET_WIDTH),
        i32_at(OFFSET_HEIGHT),
        i32_at(OFFSET_STRIDE),
    );
    assert!(width > 0 && height > 0 && stride >= width * 4 && stride == 20);
    assert_eq!(i32_at(OFFSET_FORMAT), 1, "RGBA8 top-row-first");
    let slots = i32_at(OFFSET_SLOT_COUNT);
    assert_eq!(slots, 3);
    assert!(i64_at(OFFSET_SLOT_SIZE) >= stride as i64 * height as i64);
    assert_eq!(i64_at(OFFSET_SLOT_SIZE), align_slot_size(5, 3));
    assert_eq!(
        bytes.len() as i64,
        64 + i64_at(OFFSET_SLOT_SIZE) * slots as i64
    );
    // five frames went round three slots: 0 1 2 0 1, the newest is slot 1 with sequence 5
    assert_eq!(i64_at(OFFSET_WRITE_SEQ), 5);
    assert_eq!(i32_at(OFFSET_ACTIVE_SLOT), 1);
    assert_eq!(i64_at(OFFSET_TIMESTAMP), 50);
    assert_eq!(i64_at(OFFSET_GENERATION), 1);
    // the pixels of that slot are the last frame's
    let at = 64 + i64_at(OFFSET_SLOT_SIZE) as usize;
    assert!(bytes[at..at + 60].iter().all(|b| *b == 5));
}

#[test]
fn the_name_is_a_path_like_the_unix_name_of_the_csharp_writer() {
    // `{tag}_{pid}_{generation}_{guid}.shm` in /dev/shm on Linux, else the temp folder
    let mut writer = SharedFrameRingWriter::new(Some("horizon_preview"));
    writer.write_frame(2, 2, &[0u8; 16], 0).unwrap();
    let path = PathBuf::from(writer.mapping_name());
    assert!(
        path.is_absolute(),
        "a reader opens it as a file on every OS: {path:?}"
    );
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with(&format!("horizon_preview_{}_1_", std::process::id())),
        "{name}"
    );
    assert!(name.ends_with(".shm"));
}
