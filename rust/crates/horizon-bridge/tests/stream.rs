//! Broken, cut and slow streams, and the order and limits of what a session does with
//! them: `HorizonBridgeAgent` ends the connection on the first bad read, ignores a message
//! without a type, answers a ping, takes a size only when both sides are positive, and keeps
//! at most four frame notices and 1024 logs waiting.

use std::io::Write;

use horizon_bridge::json::{Value, json};
use horizon_bridge::{
    Bridge2DSession, BridgeHostError, BridgeMessage, BridgeMessageError, FrameTransport, HelloAck,
    LogLevel, MAX_FRAME_BYTES, MAX_PENDING_FRAME_NOTIFICATIONS, MAX_PENDING_LOGS, MemoryLink,
    PROTOCOL_VERSION, StateMessage, encode_frame,
};

fn pair() -> (Bridge2DSession, MemoryLink) {
    let (game, tool) = MemoryLink::pair();
    (Bridge2DSession::new(game, 64, 32).expect("a size"), tool)
}

fn raw(tool: &mut MemoryLink, value: &Value) {
    tool.write_all(&encode_frame(value).unwrap()).unwrap();
}

#[test]
fn messages_come_out_in_the_order_they_went_in() {
    let (mut session, mut tool) = pair();
    for id in 0..20 {
        tool.send(&BridgeMessage::Ping { id: Some(id) }).unwrap();
    }
    let got = session.poll().unwrap();
    let ids: Vec<_> = got
        .iter()
        .map(|m| match m {
            BridgeMessage::Ping { id } => id.unwrap(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, (0..20).collect::<Vec<_>>());
}

#[test]
fn a_frame_that_arrives_in_pieces_is_read_when_the_last_piece_is_there() {
    let (mut session, mut tool) = pair();
    let bytes = encode_frame(&json!({"type": "focus", "focused": false})).unwrap();
    for chunk in bytes.chunks(3) {
        assert!(session.poll().unwrap().is_empty(), "nothing is whole yet");
        tool.write_all(chunk).unwrap();
    }
    assert_eq!(
        session.poll().unwrap(),
        vec![BridgeMessage::Focus { focused: false }]
    );
    assert!(!session.focused());
}

#[test]
fn two_frames_in_one_write_are_two_messages() {
    let (mut session, mut tool) = pair();
    let mut bytes = encode_frame(&json!({"type": "focus", "focused": false})).unwrap();
    bytes.extend(encode_frame(&json!({"type": "focus", "focused": true})).unwrap());
    tool.write_all(&bytes).unwrap();
    let got = session.poll().unwrap();
    assert_eq!(got.len(), 2);
    assert!(session.focused(), "the last one wins");
}

#[test]
fn a_message_without_a_type_is_ignored_and_the_ones_after_it_are_read() {
    let (mut session, mut tool) = pair();
    raw(&mut tool, &json!({"requestId": 1}));
    raw(&mut tool, &json!({"type": 5}));
    raw(&mut tool, &json!({"type": "ping", "id": 2}));
    assert_eq!(
        session.poll().unwrap(),
        vec![BridgeMessage::Ping { id: Some(2) }]
    );
    assert!(session.is_connected());
}

#[test]
fn a_length_of_zero_ends_the_connection() {
    let (mut session, mut tool) = pair();
    tool.write_all(&0u32.to_le_bytes()).unwrap();
    assert!(matches!(
        session.poll(),
        Err(BridgeHostError::Protocol(
            BridgeMessageError::InvalidFrameLength(0)
        ))
    ));
    assert!(!session.is_connected());
    assert!(matches!(session.poll(), Err(BridgeHostError::Disconnected)));
    // and nothing can be sent to a tool that is not there
    assert!(session.send(&BridgeMessage::Pong { id: None }).is_err());
    assert!(tool.send(&BridgeMessage::Pong { id: None }).is_err());
}

#[test]
fn a_length_over_the_maximum_is_refused_without_waiting_for_the_bytes() {
    let (mut session, mut tool) = pair();
    tool.write_all(&((MAX_FRAME_BYTES as u32) + 1).to_le_bytes())
        .unwrap();
    assert!(matches!(
        session.poll(),
        Err(BridgeHostError::Protocol(
            BridgeMessageError::InvalidFrameLength(_)
        ))
    ));
    assert!(!session.is_connected());
}

#[test]
fn a_frame_that_is_not_json_ends_the_connection() {
    let (mut session, mut tool) = pair();
    let junk = b"not json at all";
    tool.write_all(&(junk.len() as u32).to_le_bytes()).unwrap();
    tool.write_all(junk).unwrap();
    assert!(matches!(
        session.poll(),
        Err(BridgeHostError::Protocol(BridgeMessageError::Json(_)))
    ));
    assert!(matches!(session.poll(), Err(BridgeHostError::Disconnected)));
}

#[test]
fn messages_before_a_bad_frame_are_still_delivered() {
    let (mut session, mut tool) = pair();
    raw(&mut tool, &json!({"type": "ping", "id": 1}));
    tool.write_all(&0u32.to_le_bytes()).unwrap();
    // the bad length drops what was behind it in the stream, but the good frame was read
    // first
    let got = session.poll().unwrap();
    assert_eq!(got, vec![BridgeMessage::Ping { id: Some(1) }]);
    assert!(matches!(
        session.poll(),
        Err(BridgeHostError::Protocol(_)) | Err(BridgeHostError::Disconnected)
    ));
}

#[test]
fn a_stream_that_ends_inside_a_frame_is_a_disconnect_not_a_wait() {
    for cut in [1usize, 3, 4, 6] {
        let (mut session, mut tool) = pair();
        let bytes = encode_frame(&json!({"type": "ping", "id": 1})).unwrap();
        tool.write_all(&bytes[..cut]).unwrap();
        tool.close();
        assert!(
            matches!(session.poll(), Err(BridgeHostError::Disconnected)),
            "cut at {cut}"
        );
        assert!(matches!(session.poll(), Err(BridgeHostError::Disconnected)));
    }
}

#[test]
fn a_clean_close_is_a_disconnect_once_everything_sent_was_read() {
    let (mut session, mut tool) = pair();
    tool.send(&BridgeMessage::Ping { id: Some(1) }).unwrap();
    tool.close();
    assert_eq!(
        session.poll().unwrap().len(),
        1,
        "what was sent is not lost"
    );
    assert!(matches!(session.poll(), Err(BridgeHostError::Disconnected)));
}

#[test]
fn a_ping_is_answered_with_a_pong_with_the_same_id() {
    let (mut session, mut tool) = pair();
    tool.send(&BridgeMessage::Ping { id: Some(77) }).unwrap();
    let handled = session.dispatch().unwrap();
    assert!(
        handled
            .iter()
            .any(|m| matches!(m, BridgeMessage::Pong { id: Some(77) }))
    );
    assert_eq!(
        tool.try_read_message().unwrap(),
        Some(BridgeMessage::Pong { id: Some(77) })
    );
}

#[test]
fn a_pong_is_counted_and_not_answered() {
    let (mut session, mut tool) = pair();
    tool.send(&BridgeMessage::Pong { id: Some(1) }).unwrap();
    tool.send(&BridgeMessage::Pong { id: None }).unwrap();
    session.dispatch().unwrap();
    assert_eq!(session.pongs(), 2);
    assert_eq!(tool.try_read_message().unwrap(), None);
}

fn ack(accepted: bool, width: Option<i32>, height: Option<i32>) -> BridgeMessage {
    BridgeMessage::HelloAck(HelloAck {
        protocol_version: PROTOCOL_VERSION,
        accepted,
        width,
        height,
        scale: Some(2.0),
        transport: Some("shared_memory".into()),
        hdr: None,
    })
}

#[test]
fn an_accepted_ack_sets_the_size_and_is_kept() {
    let (mut session, mut tool) = pair();
    assert!(session.handshake().is_none());
    tool.send(&ack(true, Some(800), Some(600))).unwrap();
    session.poll().unwrap();
    assert!(session.is_handshake_accepted());
    assert_eq!(
        session.handshake().unwrap().transport.as_deref(),
        Some("shared_memory")
    );
    assert_eq!(session.size(), (800, 600, 2.0));
}

#[test]
fn a_refused_ack_is_kept_and_leaves_the_size_alone() {
    let (mut session, mut tool) = pair();
    tool.send(&ack(false, Some(800), Some(600))).unwrap();
    session.poll().unwrap();
    assert!(!session.is_handshake_accepted());
    assert!(session.handshake().is_some());
    assert_eq!(session.size().0, 64);
}

#[test]
fn a_resize_that_is_not_positive_is_ignored() {
    let (mut session, mut tool) = pair();
    for (w, h) in [(0, 10), (10, 0), (-5, 10), (10, -1), (0, 0)] {
        tool.send(&BridgeMessage::Resize {
            width: w,
            height: h,
            scale: 1.0,
        })
        .unwrap();
        session.poll().unwrap();
        assert_eq!((session.size().0, session.size().1), (64, 32), "{w}x{h}");
    }
}

#[test]
fn a_resize_to_other_dimensions_makes_a_new_generation_and_the_same_size_does_not() {
    // `PreviewFrameRing.EnsureCapacity` (lines 154 to 163) allocates again, and bumps the generation,
    // whenever the width or the height differs, larger or smaller; only the same size keeps the ring.
    let (mut session, mut tool) = pair();
    let before = session.generation();
    tool.send(&BridgeMessage::Resize {
        width: 128,
        height: 64,
        scale: 1.0,
    })
    .unwrap();
    session.poll().unwrap();
    assert_eq!((session.size().0, session.size().1), (128, 64));
    assert!(session.generation() > before);
    let grown = session.generation();
    tool.send(&BridgeMessage::Resize {
        width: 32,
        height: 16,
        scale: 1.0,
    })
    .unwrap();
    session.poll().unwrap();
    assert_eq!((session.size().0, session.size().1), (32, 16));
    assert_eq!(
        session.generation(),
        grown + 1,
        "a smaller size is a new ring too"
    );
    let shrunk = session.generation();
    tool.send(&BridgeMessage::Resize {
        width: 32,
        height: 16,
        scale: 2.0,
    })
    .unwrap();
    session.poll().unwrap();
    assert_eq!(session.generation(), shrunk, "the same size keeps the ring");
}

/// Every message the other end has not read yet, read now.
fn drain(link: &mut MemoryLink) -> Vec<BridgeMessage> {
    let mut all = Vec::new();
    while let Some(m) = link.try_read_message().unwrap() {
        all.push(m);
    }
    all
}

fn notice_seqs(messages: &[BridgeMessage]) -> Vec<i64> {
    messages
        .iter()
        .filter_map(|m| match m {
            BridgeMessage::FrameReady(ready) => Some(ready.seq),
            _ => None,
        })
        .collect()
}

fn frame(session: &mut Bridge2DSession, seq: u8) {
    let pixels = vec![seq; 4 * 4 * 4];
    session
        .publish_cpu_frame(4, 4, &pixels, seq as i64, 16.0, 60.0)
        .unwrap();
}

#[test]
fn only_four_frame_notices_wait_and_the_newest_is_held_back() {
    let (mut session, mut tool) = pair();
    for n in 1..=10u8 {
        frame(&mut session, n);
    }
    assert_eq!(MAX_PENDING_FRAME_NOTIFICATIONS, 4);

    // the tool reads two, the session sends the held one on its next poll, not before
    let mut seqs = Vec::new();
    for _ in 0..2 {
        seqs.extend(notice_seqs(&[tool.try_read_message().unwrap().unwrap()]));
    }
    assert_eq!(seqs, [1, 2], "the first four waited, in order");
    session.poll().unwrap();

    // two of the four were unread, and the newest, held until now, joined them
    let rest = notice_seqs(&drain(&mut tool));
    assert_eq!(rest.len(), 3, "{rest:?}");
    assert_eq!(*rest.last().unwrap(), 10, "the last frame is never lost");
    seqs.extend(rest);
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "in order: {seqs:?}");
}

#[test]
fn the_held_notice_waits_while_the_tool_has_read_nothing() {
    let (mut session, mut tool) = pair();
    for n in 1..=10u8 {
        frame(&mut session, n);
    }
    session.poll().unwrap();
    assert_eq!(
        notice_seqs(&drain(&mut tool)),
        [1, 2, 3, 4],
        "four wait, the newer ones are held back and the held one is not sent while four wait"
    );
    session.poll().unwrap();
    assert_eq!(notice_seqs(&drain(&mut tool)), [10]);
}

#[test]
fn frame_notices_say_cpu_without_a_mapping_in_process() {
    let (mut session, mut tool) = pair();
    assert_eq!(session.frame_transport(), FrameTransport::InProcess);
    frame(&mut session, 1);
    let Some(BridgeMessage::FrameReady(ready)) = tool.try_read_message().unwrap() else {
        panic!("frame_ready")
    };
    assert_eq!(ready.transport, "cpu");
    assert_eq!(ready.mapping_name, None);
    assert_eq!((ready.width, ready.height, ready.stride), (4, 4, Some(16)));
}

#[test]
fn a_frame_that_is_empty_or_short_is_refused() {
    let (mut session, _tool) = pair();
    assert!(matches!(
        session.publish_cpu_frame(0, 4, &[], 0, 0.0, 0.0),
        Err(BridgeHostError::InvalidSize)
    ));
    assert!(matches!(
        session.publish_cpu_frame(4, 4, &[0; 10], 0, 0.0, 0.0),
        Err(BridgeHostError::InvalidSize)
    ));
}

#[test]
fn logs_past_the_limit_are_dropped_and_counted() {
    let (mut session, mut tool) = pair();
    // the outbound bound is higher than the log cap here so only the log cap acts
    session.set_bounds(horizon_bridge::QueueBounds {
        max_outbound_frames: MAX_PENDING_LOGS + 100,
        max_pending_input_events: 16,
    });
    for n in 0..MAX_PENDING_LOGS + 10 {
        session
            .send_log(LogLevel::Info, format!("line {n}"))
            .unwrap();
    }
    // `pending_logs` counts what an end sent, so the tool reads what waits for it
    let logs = |messages: &[BridgeMessage]| {
        messages
            .iter()
            .filter(|m| matches!(m, BridgeMessage::Log { .. }))
            .count()
    };
    assert_eq!(logs(&drain(&mut tool)), MAX_PENDING_LOGS);
    assert_eq!(session.dropped_logs(), 10);
    // after the tool reads, logs flow again
    session.send_log(LogLevel::Warn, "again").unwrap();
    assert_eq!(logs(&drain(&mut tool)), 1);
}

#[test]
fn the_outbound_queue_has_a_limit_and_reading_frees_it() {
    let (mut session, mut tool) = pair();
    session.set_bounds(horizon_bridge::QueueBounds {
        max_outbound_frames: 3,
        max_pending_input_events: 16,
    });
    let state = || StateMessage {
        paused: false,
        time_scale: 1.0,
        scene_name: "S".into(),
        muted: false,
        scene_generation: None,
        agent_command_count: None,
    };
    for _ in 0..3 {
        session.send_state(state()).unwrap();
    }
    assert!(matches!(
        session.send_state(state()),
        Err(BridgeHostError::QueueFull(_))
    ));
    tool.try_read_message().unwrap();
    session.send_state(state()).unwrap();
}

#[test]
fn a_cancelled_session_does_nothing_more() {
    let (mut session, mut tool) = pair();
    tool.send(&BridgeMessage::Ping { id: None }).unwrap();
    session.cancel();
    assert!(matches!(session.poll(), Err(BridgeHostError::Cancelled)));
    assert!(matches!(
        session.send(&BridgeMessage::Pong { id: None }),
        Err(BridgeHostError::Cancelled)
    ));
}

#[test]
fn the_memory_link_keeps_the_old_api_other_hosts_use() {
    // `LocalBridge` and the editor panel use these and only these
    let (mut a, mut b) = MemoryLink::pair();
    a.send(&BridgeMessage::Ping { id: Some(1) }).unwrap();
    assert_eq!(
        b.try_read_message().unwrap(),
        Some(BridgeMessage::Ping { id: Some(1) })
    );
    assert_eq!(b.try_read_message().unwrap(), None);
    assert!(!a.is_closed());
    a.close();
    assert!(a.is_closed() && b.is_closed());
    assert!(b.send(&BridgeMessage::Ping { id: None }).is_err());
}
