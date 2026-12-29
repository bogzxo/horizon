//! Bridge protocol, CPU frame transport, and local IPC transports for Horizon previews.
//!
//! This crate ports the portable parts of `Horizon.Engine.Bridge`: versioned
//! length-prefixed JSON messages, input/reload/control wire types, game state
//! snapshots, profiler payloads, and an in-memory CPU frame ring.
//!
//! Vulkan external-memory transport is intentionally omitted. Native local
//! transports are cfg-gated (`windows` named pipes, `unix` domain sockets).

#[cfg(not(target_arch = "wasm32"))]
mod client;
#[cfg(not(target_arch = "wasm32"))]
pub mod debug;
pub mod drive;
#[cfg(all(feature = "editor", not(target_arch = "wasm32")))]
pub mod editor;
mod frame_ring;
pub mod game_agent;
mod input;
mod protocol;
#[cfg(not(target_arch = "wasm32"))]
mod pump;
#[cfg(not(target_arch = "wasm32"))]
mod shared_ring;
mod snapshot;
mod transport;
mod windows_pipe;

#[cfg(not(target_arch = "wasm32"))]
pub use client::{BridgeClient, BridgeClientError, ConnectOptions, connect_with_retry};
pub use frame_ring::{
    FRAME_RING_HEADER_SIZE, FRAME_RING_MAGIC, FRAME_RING_PROTOCOL_VERSION, FrameRing,
    FrameRingError, FrameRingReader, FrameSlot, PREVIEW_PIXEL_FORMAT_RGBA8,
};
pub use game_agent::{GameAgent, GameAgentCommand, GameAgentSceneStatus, GameAgentTarget};
pub use input::{
    InputBatch, InputEvent, InputEventKind, KeyModifiers, MouseButton, PointerKind, ScrollPhase,
    apply_bridge_events_to_input_state, horizon_events_to_bridge,
};
pub use protocol::{ENVIRONMENT_VARIABLE, WORD_VARIABLE, editor_word};
pub use protocol::{
    BridgeControlAction, BridgeMessage, BridgeMessageError, CellMetrics, ExternalMemoryKind, FRAME_HEADER_LEN,
    FrameReady, HelloAck, HelloMessage, LogLevel, MAX_FRAME_BYTES, Metrics, PROTOCOL_VERSION,
    ReloadResult, StateMessage, decode_frame, encode_frame, read_frame, write_frame,
};
#[cfg(not(target_arch = "wasm32"))]
pub use pump::{MAX_INBOUND_BACKLOG, PumpHandle, spawn_io_pump, spawn_pump};
#[cfg(not(target_arch = "wasm32"))]
pub use shared_ring::{
    MAX_RING_BYTES, MAX_RING_SIDE, SharedFrameRingReader, SharedFrameRingWriter,
};
pub use snapshot::{ProfilerSnapshot, SceneSnapshot};

/// The JSON library of the wire types, for hosts that build or read [`BridgeMessage::Other`]
/// messages without a dependency of their own.
pub use serde_json as json;
pub use transport::{BridgeConnection, BridgeEndpoint, Closer, ConnectionParts, connect_endpoint};

#[cfg(windows)]
pub use transport::connect_named_pipe;
#[cfg(unix)]
pub use transport::connect_unix_socket;
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frame_round_trip() {
        let msg = json!({"type":"ping","id":7});
        let encoded = encode_frame(&msg).unwrap();
        assert_eq!(encoded.len(), 4 + serde_json::to_vec(&msg).unwrap().len());
        let decoded = decode_frame(&encoded).unwrap();
        assert_eq!(decoded, msg);
    }

    #[test]
    fn frame_rejects_bad_length() {
        let err = decode_frame(&[1, 0, 0]).unwrap_err();
        assert!(err.to_string().contains("length"));
        let bad = [5u8, 0, 0, 0, b'{', b'}'];
        let err = decode_frame(&bad).unwrap_err();
        assert!(err.to_string().contains("length"));
    }

    #[test]
    fn read_write_frame_over_stream() {
        let msg = json!({"type":"hello_ack","protocolVersion":1,"accepted":true});
        let mut buf = Vec::new();
        write_frame(&mut buf, &msg).unwrap();
        let mut cursor = std::io::Cursor::new(buf);
        let got = read_frame(&mut cursor).unwrap().unwrap();
        assert_eq!(got, msg);
        let eof = read_frame(&mut std::io::Cursor::new(Vec::<u8>::new())).unwrap();
        assert!(eof.is_none());
    }

    #[test]
    fn bridge_message_round_trip_core_types() {
        let hello = BridgeMessage::Hello(HelloMessage {
            protocol_version: PROTOCOL_VERSION,
            pid: 42,
            process_name: "Game".into(),
            scene_name: "Main".into(),
            width: 1280,
            height: 720,
            external_memory_kind: None,
            hdr: Some(false),
            debugger: Some("skyline".into()),
            word: None,
        });
        let json = hello.to_json();
        let parsed = BridgeMessage::from_json(&json).unwrap();
        assert_eq!(parsed, hello);

        let input = BridgeMessage::Input {
            events: vec![
                InputEvent::key_down("A", 1),
                InputEvent::pointer_move(PointerKind::Mouse, 0, 10.0, 20.0),
                InputEvent::scroll(0.0, -1.0),
            ],
        };
        let parsed = BridgeMessage::from_json(&input.to_json()).unwrap();
        assert_eq!(parsed.message_type(), "input");
        if let BridgeMessage::Input { events } = parsed {
            assert_eq!(events.len(), 3);
            assert_eq!(events[0].key.as_deref(), Some("A"));
            assert_eq!(events[1].x, Some(10.0));
        } else {
            panic!("wrong variant");
        }

        let control = BridgeMessage::Control {
            action: BridgeControlAction::TimeScale,
            value: Some(json!(0.5)),
        };
        let parsed = BridgeMessage::from_json(&control.to_json()).unwrap();
        match parsed {
            BridgeMessage::Control { action, value } => {
                assert_eq!(action, BridgeControlAction::TimeScale);
                assert_eq!(value.unwrap().as_f64().unwrap(), 0.5);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn reload_and_snapshot_messages_round_trip() {
        let reload = BridgeMessage::ReloadAsset {
            path: "assets/foo.shader".into(),
            request_id: Some(9),
        };
        let parsed = BridgeMessage::from_json(&reload.to_json()).unwrap();
        assert_eq!(parsed, reload);

        let result = BridgeMessage::ReloadResult(ReloadResult {
            paths: vec!["assets/foo.shader".into(), "assets/stone, wet.png".into()],
            kind: "shader".into(),
            ok: true,
            reloaded_count: 1,
            error: None,
            diagnostics: Some(json!([])),
            request_id: Some(9),
        });
        let parsed = BridgeMessage::from_json(&result.to_json()).unwrap();
        assert_eq!(parsed, result);

        let snap = BridgeMessage::StateSnapshot {
            request_id: Some(3),
            snapshot: json!({"entities":[1,2,3]}),
        };
        let parsed = BridgeMessage::from_json(&snap.to_json()).unwrap();
        assert_eq!(parsed.message_type(), "state_snapshot");

        let restored = BridgeMessage::StateRestored {
            request_id: Some(3),
            ok: true,
            restored_count: 2,
            error: None,
        };
        let parsed = BridgeMessage::from_json(&restored.to_json()).unwrap();
        assert_eq!(parsed, restored);
    }

    #[test]
    fn frame_ready_and_metrics_round_trip() {
        let frame = BridgeMessage::FrameReady(FrameReady {
            transport: "shared_memory".into(),
            generation: 2,
            mapping_name: Some("horizon_preview_1_2".into()),
            slot: Some(1),
            width: 320,
            height: 180,
            stride: Some(1280),
            seq: 99,
            frame_time_ms: 16.6,
            fps: 60.0,
        });
        let parsed = BridgeMessage::from_json(&frame.to_json()).unwrap();
        assert_eq!(parsed, frame);

        let metrics = BridgeMessage::Metrics {
            request_id: Some(5),
            metrics: Metrics {
                fps: 60.0,
                frame_time_ms: 16.6,
                gpu_frame_ms: Some(4.2),
                cpu_frame_ms: Some(2.1),
                draw_calls: Some(10),
                triangles: Some(2048),
                gpu_passes: Some(json!([{"name":"main","milliseconds":3.0}])),
                cells: Some(CellMetrics { loaded: 67, waiting: 3, main_bytes: 1 << 33, ..CellMetrics::default() }),
            },
        };
        let parsed = BridgeMessage::from_json(&metrics.to_json()).unwrap();
        assert_eq!(parsed, metrics);
    }

    #[test]
    fn frame_ring_writes_and_reads_latest() {
        let ring = FrameRing::new(2, 2).unwrap();
        let reader = ring.reader();
        assert!(
            reader
                .try_read_latest(&mut vec![0u8; 16])
                .unwrap()
                .is_none()
        );

        let pixels = vec![1u8; 16];
        let meta = ring.write_frame(2, 2, &pixels, 123).unwrap();
        assert_eq!(meta.sequence, 1);
        assert_eq!(meta.slot, 0);

        let mut out = vec![0u8; 16];
        let got = reader.try_read_latest(&mut out).unwrap().unwrap();
        assert_eq!(got.sequence, 1);
        assert_eq!(out, pixels);

        let pixels2 = vec![2u8; 16];
        let meta2 = ring.write_frame(2, 2, &pixels2, 124).unwrap();
        assert_eq!(meta2.sequence, 2);
        reader.try_read_latest(&mut out).unwrap().unwrap();
        assert_eq!(out, pixels2);
    }

    #[test]
    fn frame_ring_resizes_and_bumps_generation() {
        let ring = FrameRing::new(2, 2).unwrap();
        ring.write_frame(2, 2, &vec![0u8; 16], 1).unwrap();
        let g1 = ring.generation();
        let meta = ring.write_frame(4, 2, &vec![9u8; 32], 2).unwrap();
        assert!(ring.generation() > g1);
        assert_eq!(meta.width, 4);
        assert_eq!(meta.height, 2);
    }

    #[test]
    fn endpoint_parsing() {
        assert_eq!(
            BridgeEndpoint::parse(r"\\.\pipe\horizon").unwrap(),
            BridgeEndpoint::NamedPipe("horizon".into())
        );
        assert_eq!(
            BridgeEndpoint::parse("unix:/tmp/h.sock").unwrap(),
            BridgeEndpoint::UnixSocket(std::path::PathBuf::from("/tmp/h.sock"))
        );
        assert_eq!(
            BridgeEndpoint::parse("tcp:127.0.0.1:5000").unwrap(),
            BridgeEndpoint::Tcp("127.0.0.1:5000".into())
        );
    }
}
mod session;
#[cfg(feature = "native-transport")]
pub use session::native;
pub use session::{
    Bridge2DSession, BridgeHostAdapter, BridgeHostError, FrameTransport, HostStateSnapshot,
    LinkWaker, MAX_PENDING_FRAME_NOTIFICATIONS, MAX_PENDING_LOGS, MemoryLink, QueueBounds,
    SimulatedHost,
};
#[cfg(test)]
mod session_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn input_conversion_round_trip_pointer_and_key() {
        let mut state = horizon_input::InputState::default();
        let ev = horizon_input::Event {
            time: 1.5,
            event: horizon_input::InputEvent::mouse(
                horizon_input::MouseButton::Left,
                true,
                glam::Vec2::new(10.0, 20.0),
            ),
            modifiers: horizon_input::Modifiers {
                shift: true,
                control: false,
                alt: false,
                super_key: false,
            },
            mouse: glam::Vec2::new(10.0, 20.0),
        };
        let wire = InputEvent::from_horizon(&ev).unwrap();
        assert_eq!(wire.x, Some(10.0));
        assert_eq!(wire.y, Some(20.0));
        assert_eq!(wire.timestamp, Some(1_500_000));
        let back = wire.to_horizon().unwrap();
        match back.event {
            horizon_input::InputEvent::Pointer(p) => {
                assert_eq!(p.position, glam::Vec2::new(10.0, 20.0));
                assert_eq!(p.button, horizon_input::MouseButton::Left);
                assert_eq!(p.phase, horizon_input::Phase::Down);
            }
            _ => panic!("expected pointer"),
        }
        assert!(back.modifiers.shift);

        let key_wire = InputEvent::key_down("A", 1);
        apply_bridge_events_to_input_state(&mut state, &[key_wire]);
        assert!(state.down(horizon_input::Key::A));
        assert!(state.modifiers.shift);
    }

    #[test]
    fn simulated_handshake_and_input_roundtrip() {
        let (game_link, host_link) = MemoryLink::pair();
        let mut game = Bridge2DSession::new(game_link, 320, 180).unwrap();
        let mut host = SimulatedHost::new(host_link);

        game.send_hello(&HelloMessage {
            protocol_version: PROTOCOL_VERSION,
            pid: 7,
            process_name: "Game".into(),
            scene_name: "Scene2D".into(),
            width: 320,
            height: 180,
            external_memory_kind: None,
            hdr: None,
            debugger: None,
            word: None,
        })
        .unwrap();
        let hello = host.handshake().unwrap();
        assert_eq!(hello.scene_name, "Scene2D");

        let ack = game.poll().unwrap();
        assert!(matches!(ack.first(), Some(BridgeMessage::HelloAck(a)) if a.accepted));

        host.send(&BridgeMessage::Focus { focused: false }).unwrap();
        host.send(&BridgeMessage::Resize {
            width: 640,
            height: 360,
            scale: 2.0,
        })
        .unwrap();
        host.send(&BridgeMessage::Input {
            events: vec![InputEvent::pointer_move(PointerKind::Mouse, 0, 5.0, 6.0)],
        })
        .unwrap();
        let msgs = game.poll().unwrap();
        assert_eq!(msgs.len(), 3);
        assert!(!game.focused());
        assert_eq!(game.size(), (640, 360, 2.0));
        let drained = game.drain_input();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].x, Some(5.0));
    }

    #[test]
    fn queue_bounds_and_reload_closure() {
        let (game_link, host_link) = MemoryLink::pair();
        let mut game = Bridge2DSession::new(game_link, 64, 64).unwrap();
        let mut host = SimulatedHost::new(host_link);
        game.set_bounds(QueueBounds {
            max_outbound_frames: 1,
            max_pending_input_events: 1,
        });
        game.set_reload_handler(|path| ReloadResult {
            paths: vec![path],
            kind: "texture".into(),
            ok: true,
            reloaded_count: 1,
            error: None,
            diagnostics: None,
            request_id: None,
        });

        host.send(&BridgeMessage::Input {
            events: vec![InputEvent::text("a"), InputEvent::text("b")],
        })
        .unwrap();
        let err = game.poll().unwrap_err();
        assert!(err.to_string().contains("input"));

        // outbound bound
        game.send(&BridgeMessage::Ping { id: Some(1) }).unwrap();
        let err = game.send(&BridgeMessage::Ping { id: Some(2) }).unwrap_err();
        assert!(err.to_string().contains("outbound"));

        // drain host side then test reload response
        let _ = host.try_read().unwrap();
        game.mark_outbound_drained();
        let result = game.handle_reload("assets/a.png".into(), Some(9)).unwrap();
        assert!(result.ok);
        let msg = host.try_read().unwrap().unwrap();
        match msg {
            BridgeMessage::ReloadResult(r) => {
                assert_eq!(r.request_id, Some(9));
                assert_eq!(r.kind, "texture");
                assert_eq!(r.paths, ["assets/a.png"]);
            }
            _ => panic!("expected reload_result"),
        }
    }

    #[test]
    fn cpu_frame_publication_and_profiler_snapshot() {
        let (game_link, host_link) = MemoryLink::pair();
        let mut game = Bridge2DSession::new(game_link, 2, 2).unwrap();
        let mut host = SimulatedHost::new(host_link);

        let slot = game
            .publish_cpu_frame(2, 2, &[255u8; 16], 77, 16.6, 60.0)
            .unwrap();
        assert_eq!(slot.sequence, 1);
        let frame_msg = host.try_read().unwrap().unwrap();
        match frame_msg {
            BridgeMessage::FrameReady(f) => {
                assert_eq!(f.transport, "cpu");
                assert_eq!(f.width, 2);
                assert_eq!(f.height, 2);
            }
            _ => panic!("expected frame_ready"),
        }
        let mut out = vec![0u8; 16];
        let got = game
            .frame_ring()
            .reader()
            .try_read_latest(&mut out)
            .unwrap()
            .unwrap();
        assert_eq!(got.sequence, 1);
        assert_eq!(out, vec![255u8; 16]);

        game.mark_outbound_drained();
        game.send_profiler(
            Some(1),
            ProfilerSnapshot {
                fps: 60.0,
                frame_time_ms: 16.6,
                gpu_frame_ms: Some(3.0),
                cpu_frame_ms: Some(1.0),
                draw_calls: Some(4),
                triangles: Some(100),
                gpu_passes: Some(json!([])),
            },
        )
        .unwrap();
        let msg = host.try_read().unwrap().unwrap();
        assert_eq!(msg.message_type(), "metrics");
    }
}
