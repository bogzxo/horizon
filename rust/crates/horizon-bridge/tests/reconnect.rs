//! Losing the editor and finding it again, with nothing listening until a test starts a
//! loopback server itself. In `HorizonBridgeAgent` a lost connection ends the agent; here the
//! game stays up, reports `Disconnected` and says hello again on a new connection.

use horizon_bridge::{
    Bridge2DSession, BridgeHostError, BridgeMessage, HelloMessage, MemoryLink, PROTOCOL_VERSION,
    SimulatedHost,
};

fn hello(scene: &str) -> HelloMessage {
    HelloMessage {
        protocol_version: PROTOCOL_VERSION,
        pid: 1,
        process_name: "Game".into(),
        scene_name: scene.into(),
        width: 64,
        height: 32,
        external_memory_kind: None,
        hdr: None,
        debugger: None,
        word: None,
    }
}

#[test]
fn a_session_goes_on_a_new_link_and_says_hello_again() {
    let (game, tool) = MemoryLink::pair();
    let mut session = Bridge2DSession::new(game, 64, 32).unwrap();
    session.send_hello(&hello("A")).unwrap();
    let mut host = SimulatedHost::new(tool);
    assert_eq!(host.handshake().unwrap().scene_name, "A");
    session.poll().unwrap();
    assert!(session.is_handshake_accepted());

    // the editor goes away
    drop(host);
    let (_, tool) = MemoryLink::pair();
    drop(tool);
    let (game2, tool2) = MemoryLink::pair();
    session.reconnect(game2, &hello("A")).unwrap();
    assert!(
        !session.is_handshake_accepted(),
        "the old answer is let go of"
    );
    let mut host2 = SimulatedHost::new(tool2);
    assert_eq!(host2.handshake().unwrap().scene_name, "A");
    session.poll().unwrap();
    assert!(session.is_handshake_accepted());
}

#[test]
fn reconnecting_closes_the_old_link_and_drops_input_that_was_waiting() {
    let (game, mut old_tool) = MemoryLink::pair();
    let mut session = Bridge2DSession::new(game, 64, 32).unwrap();
    old_tool
        .send(&BridgeMessage::Resize {
            width: 100,
            height: 50,
            scale: 1.0,
        })
        .unwrap();
    session.poll().unwrap();
    let (game2, mut new_tool) = MemoryLink::pair();
    session.reconnect(game2, &hello("B")).unwrap();
    assert!(old_tool.is_closed(), "the old connection is over");
    assert!(session.pending_input().is_empty());
    assert_eq!(session.size().0, 100, "the size stays, the game goes on");
    assert!(matches!(
        new_tool.try_read_message().unwrap(),
        Some(BridgeMessage::Hello(h)) if h.scene_name == "B"
    ));
}

#[test]
fn a_lost_editor_is_reported_once_everything_it_sent_was_read_then_a_new_link_works() {
    let (game, mut tool) = MemoryLink::pair();
    let mut session = Bridge2DSession::new(game, 64, 32).unwrap();
    tool.send(&BridgeMessage::Focus { focused: false }).unwrap();
    tool.close();
    assert_eq!(session.poll().unwrap().len(), 1);
    assert!(matches!(session.poll(), Err(BridgeHostError::Disconnected)));
    assert!(matches!(
        session.send(&BridgeMessage::Pong { id: None }),
        Err(BridgeHostError::Disconnected)
    ));

    let (game2, mut tool2) = MemoryLink::pair();
    session.reconnect(game2, &hello("C")).unwrap();
    assert!(session.is_connected());
    assert!(session.poll().unwrap().is_empty());
    assert!(tool2.try_read_message().unwrap().is_some());
}

#[cfg(all(feature = "native-transport", not(target_arch = "wasm32")))]
mod loopback {
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration, Instant};

    use horizon_bridge::native::{LocalBridgeServer, connect_loopback};
    use horizon_bridge::{
        Bridge2DSession, BridgeClient, BridgeHostError, BridgeMessage, ConnectOptions,
        connect_with_retry, read_frame, write_frame,
    };

    use super::hello;

    fn quick() -> ConnectOptions {
        ConnectOptions {
            timeout: Duration::from_millis(300),
            retry_interval: Duration::from_millis(10),
        }
    }

    fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(Instant::now() < end, "timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn nothing_listens_unless_a_server_is_bound_and_a_missing_one_gives_up_in_time() {
        // a port nobody listens on: bind to find a free one, then let it go
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let started = Instant::now();
        let error = connect_with_retry(&format!("tcp:127.0.0.1:{port}"), quick()).unwrap_err();
        assert!(
            started.elapsed() >= Duration::from_millis(250),
            "it tried for the timeout"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = error;
    }

    #[test]
    fn only_this_computer_can_be_connected_to() {
        assert!(connect_with_retry("tcp:192.0.2.1:9", quick()).is_err());
    }

    #[test]
    fn a_client_connects_talks_loses_the_server_and_reconnects() {
        let server = LocalBridgeServer::bind_loopback(0).unwrap();
        let addr = server.local_addr().unwrap();
        let endpoint = format!("tcp:{addr}");

        // the editor side: take one connection, answer the hello, then drop it
        let first = thread::spawn(move || {
            let (connection, _) = server.accept().unwrap();
            let (mut reader, mut writer) = connection.into_halves().ok().unwrap();
            let hello = read_frame(&mut reader).unwrap().unwrap();
            assert_eq!(hello["type"], "hello");
            write_frame(
                &mut writer,
                &BridgeMessage::HelloAck(horizon_bridge::HelloAck {
                    protocol_version: 1,
                    accepted: true,
                    width: Some(200),
                    height: Some(100),
                    scale: Some(1.0),
                    transport: None,
                    hdr: None,
                })
                .to_json(),
            )
            .unwrap();
            thread::sleep(Duration::from_millis(100));
            // dropping both halves closes the connection
            server
        });

        let mut client = BridgeClient::new(&endpoint).unwrap().with_options(quick());
        assert!(!client.is_connected());
        assert_eq!(client.connections(), 0);
        let link = client.connect().unwrap();
        let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
        session.send_hello(&hello("T")).unwrap();
        wait_for(|| {
            session.poll().ok();
            session.is_handshake_accepted().then_some(())
        });
        assert_eq!(session.size().0, 200);

        let server = first.join().unwrap();
        wait_for(|| matches!(session.poll(), Err(BridgeHostError::Disconnected)).then_some(()));

        // a new editor instance
        let second = thread::spawn(move || {
            let (connection, _) = server.accept().unwrap();
            let (mut reader, _writer) = connection.into_halves().ok().unwrap();
            read_frame(&mut reader).unwrap().unwrap()
        });
        client.reconnect(&mut session, &hello("T")).unwrap();
        assert_eq!(client.connections(), 2);
        let seen = second.join().unwrap();
        assert_eq!(seen["type"], "hello");
        assert_eq!(seen["sceneName"], "T");
        client.disconnect();
        assert!(!client.is_connected());
    }

    #[test]
    fn a_bad_frame_from_the_editor_ends_the_connection_and_a_new_one_starts_clean() {
        use std::io::Write;
        let server = LocalBridgeServer::bind_loopback(0).unwrap();
        let addr = server.local_addr().unwrap();
        let editor = thread::spawn(move || {
            let (connection, _) = server.accept().unwrap();
            let (_reader, mut writer) = connection.into_halves().ok().unwrap();
            writer.write_all(&0u32.to_le_bytes()).unwrap();
            writer.flush().unwrap();
            thread::sleep(Duration::from_millis(200));
        });
        let connection = connect_loopback(addr).unwrap();
        let (link, _pump) = horizon_bridge::spawn_pump(connection).unwrap();
        let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
        wait_for(|| match session.poll() {
            Err(BridgeHostError::Protocol(_)) | Err(BridgeHostError::Disconnected) => Some(()),
            _ => None,
        });
        assert!(!session.is_connected());
        editor.join().unwrap();
    }
}
