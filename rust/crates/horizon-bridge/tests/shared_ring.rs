//! The ring file a game writes and another process reads, as `PreviewFrameRing` lays it
//! out: 64-byte header, triple-buffered slots, the sequence written last.

#![cfg(not(target_arch = "wasm32"))]

use horizon_bridge::{
    Bridge2DSession, BridgeMessage, FRAME_RING_HEADER_SIZE, FRAME_RING_MAGIC, FrameTransport,
    MemoryLink, SharedFrameRingReader, SharedFrameRingWriter,
};

fn pixels(w: u32, h: u32, v: u8) -> Vec<u8> {
    vec![v; (w * h * 4) as usize]
}

#[test]
fn a_reader_in_another_handle_sees_what_the_writer_wrote() {
    let mut writer = SharedFrameRingWriter::new(Some("horizon_bridge_test"));
    let slot = writer.write_frame(6, 3, &pixels(6, 3, 9), 123).unwrap();
    let reader = SharedFrameRingReader::open(writer.mapping_name()).unwrap();
    assert_eq!((reader.width(), reader.height()), (6, 3));
    assert_eq!(reader.stride(), 24);
    assert_eq!(reader.generation(), slot.generation);
    assert_eq!(reader.current_sequence().unwrap(), slot.sequence);
    let mut out = vec![0u8; reader.frame_bytes()];
    let got = reader.try_read_latest(&mut out, 1).unwrap().unwrap();
    assert_eq!(got.sequence, slot.sequence);
    assert_eq!(got.timestamp_ticks, 123);
    assert!(out.iter().all(|b| *b == 9));
    // nothing newer than what was seen
    assert!(
        reader
            .try_read_latest(&mut out, got.sequence + 1)
            .unwrap()
            .is_none()
    );
}

#[test]
fn frames_go_round_the_slots_and_the_reader_gets_the_latest() {
    let mut writer = SharedFrameRingWriter::new(None);
    let mut seen = Vec::new();
    for n in 1..=7u8 {
        seen.push(
            writer
                .write_frame(2, 2, &pixels(2, 2, n), n as i64)
                .unwrap(),
        );
    }
    assert_eq!(writer.slot_count(), 3);
    let slots: Vec<_> = seen.iter().map(|s| s.slot).collect();
    assert_eq!(slots, [0, 1, 2, 0, 1, 2, 0].map(|s| (s + slots[0]) % 3));
    let reader = SharedFrameRingReader::open(writer.mapping_name()).unwrap();
    let mut out = vec![0u8; reader.frame_bytes()];
    reader.try_read_latest(&mut out, 1).unwrap().unwrap();
    assert!(out.iter().all(|b| *b == 7));
}

#[test]
fn a_resize_makes_a_new_generation_in_a_new_file_and_the_old_reader_keeps_its_own() {
    let mut writer = SharedFrameRingWriter::new(None);
    writer.write_frame(2, 2, &pixels(2, 2, 1), 0).unwrap();
    let first_name = writer.mapping_name().to_owned();
    let old = SharedFrameRingReader::open(&first_name).unwrap();
    let slot = writer.write_frame(8, 4, &pixels(8, 4, 2), 0).unwrap();
    assert_ne!(writer.mapping_name(), first_name);
    assert!(slot.generation > old.generation());
    let new = SharedFrameRingReader::open(writer.mapping_name()).unwrap();
    assert_eq!((new.width(), new.height()), (8, 4));
}

#[test]
fn the_file_goes_away_with_the_writer() {
    let name = {
        let mut writer = SharedFrameRingWriter::new(None);
        writer.write_frame(2, 2, &pixels(2, 2, 1), 0).unwrap();
        writer.mapping_name().to_owned()
    };
    assert!(SharedFrameRingReader::open(&name).is_err());
}

#[test]
fn a_file_that_is_not_a_ring_or_is_cut_short_is_refused() {
    let dir = std::env::temp_dir();
    let junk = dir.join(format!("horizon_bridge_junk_{}.shm", std::process::id()));
    std::fs::write(&junk, vec![7u8; 4096]).unwrap();
    assert!(SharedFrameRingReader::open(&junk).is_err());
    std::fs::write(&junk, b"short").unwrap();
    assert!(SharedFrameRingReader::open(&junk).is_err());
    let _ = std::fs::remove_file(&junk);
    assert!(SharedFrameRingReader::open(dir.join("horizon_bridge_missing.shm")).is_err());
}

#[test]
fn the_header_is_the_csharp_one() {
    let mut writer = SharedFrameRingWriter::new(None);
    writer.write_frame(2, 2, &pixels(2, 2, 1), 5).unwrap();
    let bytes = std::fs::read(writer.mapping_name()).unwrap();
    assert_eq!(FRAME_RING_HEADER_SIZE, 64);
    assert_eq!(
        u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
        FRAME_RING_MAGIC
    );
    assert_eq!(
        u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        1,
        "version"
    );
    assert_eq!(
        i64::from_le_bytes(bytes[8..16].try_into().unwrap()),
        1,
        "write sequence"
    );
    assert_eq!(
        u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
        2,
        "width"
    );
    assert_eq!(
        u32::from_le_bytes(bytes[20..24].try_into().unwrap()),
        2,
        "height"
    );
    assert_eq!(
        u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
        8,
        "stride"
    );
    assert_eq!(
        u32::from_le_bytes(bytes[28..32].try_into().unwrap()),
        1,
        "format"
    );
    assert_eq!(
        u32::from_le_bytes(bytes[32..36].try_into().unwrap()),
        3,
        "slot count"
    );
    assert_eq!(
        i64::from_le_bytes(bytes[56..64].try_into().unwrap()),
        5,
        "timestamp"
    );
    // slot size is rounded up to 64 bytes
    let slot_size = i64::from_le_bytes(bytes[48..56].try_into().unwrap());
    assert_eq!(slot_size % 64, 0);
    assert_eq!(bytes.len() as i64, 64 + 3 * slot_size);
}

#[test]
fn a_session_in_shared_memory_names_the_ring_in_frame_ready_and_the_tool_reads_it() {
    let (game, mut tool) = MemoryLink::pair();
    let mut session = Bridge2DSession::new(game, 4, 4).unwrap();
    session
        .set_frame_transport(FrameTransport::SharedMemory)
        .unwrap();
    session
        .publish_cpu_frame(4, 4, &pixels(4, 4, 42), 99, 16.0, 60.0)
        .unwrap();
    let Some(BridgeMessage::FrameReady(ready)) = tool.try_read_message().unwrap() else {
        panic!("frame_ready")
    };
    assert_eq!(ready.transport, "shared_memory");
    let name = ready.mapping_name.clone().expect("mapping name");
    assert_eq!(Some(name.as_str()), session.shared_mapping_name());

    let reader = SharedFrameRingReader::open(&name).unwrap();
    let mut out = vec![0u8; reader.frame_bytes()];
    let slot = reader
        .try_read_slot(ready.slot.unwrap() as usize, ready.seq, &mut out)
        .unwrap()
        .unwrap();
    assert_eq!(slot.sequence, ready.seq);
    assert_eq!(slot.generation, ready.generation);
    assert!(out.iter().all(|b| *b == 42));

    // back to in-process, notices say cpu again
    session
        .set_frame_transport(FrameTransport::InProcess)
        .unwrap();
    session
        .publish_cpu_frame(4, 4, &pixels(4, 4, 1), 100, 16.0, 60.0)
        .unwrap();
    let Some(BridgeMessage::FrameReady(ready)) = tool.try_read_message().unwrap() else {
        panic!("frame_ready")
    };
    assert_eq!(ready.transport, "cpu");
}

#[test]
fn rings_too_big_are_refused() {
    let mut writer = SharedFrameRingWriter::new(None);
    assert!(writer.ensure_capacity(0, 4).is_err());
    assert!(
        writer
            .ensure_capacity(horizon_bridge::MAX_RING_SIDE + 1, 4)
            .is_err()
    );
    assert!(
        writer
            .ensure_capacity(horizon_bridge::MAX_RING_SIDE, horizon_bridge::MAX_RING_SIDE)
            .is_err()
    );
}
