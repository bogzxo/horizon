//! Framing and message shapes of the bridge protocol against `HorizonBridgeProtocol` and
//! `HorizonBridgeProtocolTests`: chunked and cut streams, bad lengths, tolerant numbers.

use std::io::{self, Cursor, Read};

use horizon_bridge::json::{Value, json};
use horizon_bridge::{
    BridgeControlAction, BridgeMessage, BridgeMessageError, FrameReady, HelloAck, HelloMessage,
    MAX_FRAME_BYTES, PROTOCOL_VERSION, StateMessage, decode_frame, encode_frame, read_frame,
    write_frame,
};

/// A reader that gives one small piece at a time, the way a pipe does.
struct Dribble<'a> {
    data: &'a [u8],
    step: usize,
}

impl Read for Dribble<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.step.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn frame_of(value: &Value) -> Vec<u8> {
    encode_frame(value).expect("the message fits a frame")
}

#[test]
fn frames_round_trip_over_a_stream_read_a_byte_at_a_time() {
    let messages = [
        json!({"type": "ping", "id": 1}),
        json!({"type": "state", "paused": true, "timeScale": 0.5, "sceneName": "Main", "muted": false}),
        json!({"type": "log", "level": "info", "message": "ünïcode ✓"}),
    ];
    let mut bytes = Vec::new();
    for message in &messages {
        write_frame(&mut bytes, message).unwrap();
    }
    let mut reader = Dribble {
        data: &bytes,
        step: 1,
    };
    for message in &messages {
        assert_eq!(&read_frame(&mut reader).unwrap().unwrap(), message);
    }
    // a clean end of the stream between frames is not an error
    assert!(read_frame(&mut reader).unwrap().is_none());
}

#[test]
fn a_frame_is_a_little_endian_length_then_utf8_json() {
    let bytes = frame_of(&json!({"type": "pong"}));
    let length = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    assert_eq!(length, bytes.len() - 4);
    assert_eq!(&bytes[4..], br#"{"type":"pong"}"#);
}

#[test]
fn a_stream_cut_inside_the_length_or_the_payload_is_an_error() {
    let bytes = frame_of(&json!({"type": "ping", "id": 5}));
    for cut in 1..bytes.len() {
        let error = read_frame(Cursor::new(&bytes[..cut])).unwrap_err();
        match error {
            BridgeMessageError::Io(e) => {
                assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof, "cut at {cut}")
            }
            other => panic!("cut at {cut}: {other}"),
        }
    }
    assert!(read_frame(Cursor::new(&bytes[..0])).unwrap().is_none());
}

#[test]
fn lengths_of_zero_or_over_the_maximum_are_refused_before_any_payload_is_read() {
    for length in [0u32, MAX_FRAME_BYTES as u32 + 1, u32::MAX, 0x8000_0000] {
        let bytes = length.to_le_bytes();
        let error = read_frame(Cursor::new(bytes)).unwrap_err();
        assert!(
            matches!(error, BridgeMessageError::InvalidFrameLength(n) if n == length as usize),
            "{error}"
        );
    }
}

#[test]
fn a_payload_that_is_not_one_json_object_is_refused() {
    for payload in [
        &b"[1,2]"[..],
        b"7",
        b"\"x\"",
        b"null",
        b"{\"type\":",
        b"\xff\xfe",
    ] {
        let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
        bytes.extend_from_slice(payload);
        assert!(read_frame(Cursor::new(bytes)).is_err(), "{payload:?}");
    }
}

#[test]
fn a_message_over_the_maximum_cannot_be_encoded() {
    let big = json!({"type": "log", "message": "x".repeat(MAX_FRAME_BYTES)});
    assert!(matches!(
        encode_frame(&big),
        Err(BridgeMessageError::FrameTooLarge(_))
    ));
    assert!(matches!(
        encode_frame(&json!([1])),
        Err(BridgeMessageError::InvalidRoot)
    ));
}

#[test]
fn decode_frame_wants_exactly_one_whole_frame() {
    let bytes = frame_of(&json!({"type": "ping"}));
    assert!(decode_frame(&bytes).is_ok());
    assert!(decode_frame(&bytes[..bytes.len() - 1]).is_err());
    let mut longer = bytes.clone();
    longer.push(b' ');
    assert!(decode_frame(&longer).is_err());
    assert!(decode_frame(&bytes[..3]).is_err());
}

#[test]
fn every_typed_message_survives_to_json_and_back() {
    let messages = vec![
        BridgeMessage::Hello(HelloMessage {
            protocol_version: PROTOCOL_VERSION,
            pid: 42,
            process_name: "Game".into(),
            scene_name: "Main".into(),
            width: 640,
            height: 360,
            external_memory_kind: Some("none".into()),
            hdr: Some(true),
            debugger: Some("skyline".into()),
        }),
        BridgeMessage::HelloAck(HelloAck {
            protocol_version: PROTOCOL_VERSION,
            accepted: true,
            width: Some(800),
            height: Some(600),
            scale: Some(1.5),
            transport: Some("shared_memory".into()),
            hdr: Some(false),
        }),
        BridgeMessage::Ping { id: Some(9) },
        BridgeMessage::Pong { id: None },
        BridgeMessage::Resize {
            width: 10,
            height: 20,
            scale: 2.0,
        },
        BridgeMessage::Focus { focused: false },
        BridgeMessage::Control {
            action: BridgeControlAction::TimeScale,
            value: Some(json!(0.25)),
        },
        BridgeMessage::State(StateMessage {
            paused: true,
            time_scale: 2.0,
            scene_name: "S".into(),
            muted: true,
            scene_generation: Some(7),
            agent_command_count: Some(3),
        }),
        BridgeMessage::FrameReady(FrameReady {
            transport: "shared_memory".into(),
            generation: 2,
            mapping_name: Some("/dev/shm/x.shm".into()),
            slot: Some(1),
            width: 4,
            height: 3,
            stride: Some(16),
            seq: 11,
            frame_time_ms: 16.5,
            fps: 60.0,
        }),
        BridgeMessage::GetMetrics {
            request_id: Some(4),
            gpu_passes: true,
        },
        BridgeMessage::ReloadAsset {
            path: "a/b.png".into(),
            request_id: Some(5),
        },
        BridgeMessage::CaptureStateSnapshot {
            request_id: Some(6),
        },
        BridgeMessage::StateSnapshot {
            request_id: Some(6),
            snapshot: json!({"a": 1}),
        },
        BridgeMessage::RestoreStateSnapshot {
            request_id: Some(7),
            snapshot: json!({"a": 2}),
        },
        BridgeMessage::StateRestored {
            request_id: Some(7),
            ok: false,
            restored_count: 0,
            error: Some("no".into()),
        },
        BridgeMessage::SyntheticInputResult {
            request_id: Some(8),
            ok: true,
            consumed_count: 2,
            error: None,
        },
    ];
    for message in messages {
        let wire = message.to_json();
        let back = BridgeMessage::from_json(&wire).unwrap();
        assert_eq!(back, message, "{}", message.message_type());
        // and through bytes
        let bytes = frame_of(&wire);
        let read = read_frame(Cursor::new(bytes)).unwrap().unwrap();
        assert_eq!(BridgeMessage::from_json(&read).unwrap(), message);
    }
}

#[test]
fn optional_hello_fields_are_left_out_not_written_as_null() {
    let hello = BridgeMessage::Hello(HelloMessage {
        protocol_version: 1,
        pid: 1,
        process_name: "G".into(),
        scene_name: "S".into(),
        width: 1,
        height: 1,
        external_memory_kind: None,
        hdr: None,
        debugger: None,
    })
    .to_json();
    let object = hello.as_object().unwrap();
    for key in ["externalMemoryKind", "hdr", "debugger"] {
        assert!(!object.contains_key(key), "{key}");
    }
}

#[test]
fn numbers_are_read_as_loosely_as_the_csharp_helpers_read_them() {
    // a double where a whole number is wanted is cut, a number in text is read as a float
    let ping = BridgeMessage::from_json(&json!({"type": "ping", "id": 12.9})).unwrap();
    assert_eq!(ping, BridgeMessage::Ping { id: Some(12) });
    let resize = BridgeMessage::from_json(
        &json!({"type": "resize", "width": 320.0, "height": 200, "scale": "1.5"}),
    )
    .unwrap();
    assert_eq!(
        resize,
        BridgeMessage::Resize {
            width: 320,
            height: 200,
            scale: 1.5
        }
    );
    // a number that is text is not a whole number
    let ping = BridgeMessage::from_json(&json!({"type": "ping", "id": "7"})).unwrap();
    assert_eq!(ping, BridgeMessage::Ping { id: None });
}

#[test]
fn control_actions_ignore_case_and_blanks_and_unknown_ones_are_kept_unknown() {
    for (text, action) in [
        ("pause", BridgeControlAction::Pause),
        (" Resume ", BridgeControlAction::Resume),
        ("STEP", BridgeControlAction::Step),
        ("time_scale", BridgeControlAction::TimeScale),
        ("TimeScale", BridgeControlAction::TimeScale),
        ("mute", BridgeControlAction::Mute),
        ("stop", BridgeControlAction::Stop),
        ("dance", BridgeControlAction::Unknown),
        ("", BridgeControlAction::Unknown),
    ] {
        let message =
            BridgeMessage::from_json(&json!({"type": "control", "action": text})).unwrap();
        assert!(
            matches!(message, BridgeMessage::Control { action: got, .. } if got == action),
            "{text:?}"
        );
    }
}

#[test]
fn a_message_of_a_type_nobody_here_knows_is_kept_as_it_came() {
    let wire = json!({"type": "get_scene_tree", "requestId": 3});
    assert_eq!(
        BridgeMessage::from_json(&wire).unwrap(),
        BridgeMessage::Other(wire.clone())
    );
    assert_eq!(BridgeMessage::Other(wire.clone()).to_json(), wire);
    // a message with no type at all is an error here, and the session ignores it
    assert!(matches!(
        BridgeMessage::from_json(&json!({"requestId": 3})),
        Err(BridgeMessageError::MissingType)
    ));
}

#[test]
fn a_frame_ready_without_a_transport_is_shared_memory_as_the_csharp_agent_sends_it() {
    let ready = BridgeMessage::from_json(&json!({
        "type": "frame_ready", "mappingName": "/dev/shm/a.shm", "slot": 2,
        "width": 8, "height": 4, "stride": 32, "seq": 5, "generation": 3,
    }))
    .unwrap();
    let BridgeMessage::FrameReady(ready) = ready else {
        panic!("frame_ready")
    };
    assert_eq!(ready.transport, "shared_memory");
    assert_eq!(
        (ready.slot, ready.stride, ready.seq, ready.generation),
        (Some(2), Some(32), 5, 3)
    );
}

#[test]
fn an_ack_asks_for_gpu_shared_frames_by_either_name_in_any_case() {
    let ack = |transport: Option<&str>| HelloAck {
        protocol_version: 1,
        accepted: true,
        width: None,
        height: None,
        scale: None,
        transport: transport.map(str::to_owned),
        hdr: None,
    };
    assert!(ack(Some("vulkan_shared")).requests_external_memory());
    assert!(ack(Some("External_Memory")).requests_external_memory());
    assert!(!ack(Some("shared_memory")).requests_external_memory());
    assert!(!ack(Some("cpu")).requests_external_memory());
    assert!(!ack(None).requests_external_memory());
}

#[test]
fn an_ack_without_accepted_is_accepted_and_hdr_is_read_like_a_bool_flag() {
    let BridgeMessage::HelloAck(ack) =
        BridgeMessage::from_json(&json!({"type": "hello_ack", "hdr": 1})).unwrap()
    else {
        panic!("hello_ack")
    };
    assert!(ack.accepted, "TryGetBool(msg, \"accepted\", true)");
    assert_eq!(ack.hdr, Some(true));
    let BridgeMessage::HelloAck(ack) =
        BridgeMessage::from_json(&json!({"type": "hello_ack", "accepted": false})).unwrap()
    else {
        panic!("hello_ack")
    };
    assert!(!ack.accepted);
    assert_eq!(ack.hdr, None);
}
