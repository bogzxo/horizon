//! The Windows named pipe transport (`src/windows_pipe.rs`) against a local pipe server made by
//! the test itself, with nothing else in the process involved. Each test makes one pipe with a
//! name of its own (process id, test name, counter, time), so tests running side by side do not
//! meet, and the pipe is local only (`reject_remote_clients`). The server exists here and never in
//! the library: the library has no listener.
//!
//! Every wait is bounded by `LIMIT`. A server script waits on the client with a timeout, a client
//! wait polls a condition with a deadline, and a test that fails leaves at most a server thread
//! that ends on its own at the same limit. Nothing here launches a process or connects anywhere
//! but this pipe.

#![cfg(windows)]

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use horizon_bridge::json::{Value, json};
use horizon_bridge::{
    Bridge2DSession, BridgeClient, BridgeHostError, BridgeMessage, ConnectOptions, HelloMessage,
    LogLevel, PROTOCOL_VERSION, QueueBounds, connect_endpoint, connect_named_pipe, encode_frame,
    spawn_pump,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

const LIMIT: Duration = Duration::from_secs(10);

fn unique_name(test: &str) -> String {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "horizon-bridge-test-{}-{test}-{}-{nanos:x}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// A local pipe server running one script on a thread of its own.
struct TestServer {
    done: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl TestServer {
    /// Waits, bounded, for the script to run to its end.
    fn expect_finished(&self, what: &str) {
        match self.done.recv_timeout(LIMIT) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
            Err(RecvTimeoutError::Timeout) => panic!("the test server did not finish: {what}"),
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        // A script that is stuck ends at its own timeout, do not wait for it here
        if self.done.recv_timeout(Duration::from_millis(50)) != Err(RecvTimeoutError::Timeout) {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// Creates the pipe (so a client can connect as soon as this returns), waits for one client for
/// at most `LIMIT`, then runs `script` with the connected pipe.
fn serve<F, Fut>(name: &str, buffer: Option<u32>, script: F) -> TestServer
where
    F: FnOnce(NamedPipeServer) -> Fut + Send + 'static,
    Fut: Future<Output = ()>,
{
    let path = format!(r"\\.\pipe\{name}");
    let (ready_tx, ready_rx) = channel::<std::io::Result<()>>();
    let (done_tx, done) = channel();
    let thread = thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .expect("a runtime");
        runtime.block_on(async move {
            let mut options = ServerOptions::new();
            options
                .first_pipe_instance(true)
                .reject_remote_clients(true);
            if let Some(size) = buffer {
                options.in_buffer_size(size).out_buffer_size(size);
            }
            let server = match options.create(&path) {
                Ok(server) => server,
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                    return;
                }
            };
            let _ = ready_tx.send(Ok(()));
            if let Ok(Ok(())) = tokio::time::timeout(LIMIT, server.connect()).await {
                script(server).await;
            }
        });
        let _ = done_tx.send(());
    });
    ready_rx
        .recv_timeout(LIMIT)
        .expect("the server thread answered")
        .expect("the pipe was created");
    TestServer {
        done,
        thread: Some(thread),
    }
}

/// One frame from the client, `None` at the end of the pipe or after `LIMIT`.
async fn read_frame(pipe: &mut NamedPipeServer) -> Option<Value> {
    tokio::time::timeout(LIMIT, async {
        let mut length = [0u8; 4];
        pipe.read_exact(&mut length).await.ok()?;
        let mut payload = vec![0u8; u32::from_le_bytes(length) as usize];
        pipe.read_exact(&mut payload).await.ok()?;
        serde_json_from(&payload)
    })
    .await
    .ok()
    .flatten()
}

fn serde_json_from(bytes: &[u8]) -> Option<Value> {
    horizon_bridge::decode_frame(&[&(bytes.len() as u32).to_le_bytes()[..], bytes].concat()).ok()
}

async fn write_frame(pipe: &mut NamedPipeServer, message: &Value) {
    let bytes = encode_frame(message).expect("a frame");
    tokio::time::timeout(LIMIT, pipe.write_all(&bytes))
        .await
        .expect("the client reads in time")
        .expect("the pipe is open");
}

/// Reads frames until the client closes, counts them.
async fn count_until_eof(pipe: &mut NamedPipeServer) -> usize {
    let mut count = 0;
    while read_frame(pipe).await.is_some() {
        count += 1;
    }
    count
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + LIMIT;
    while !condition() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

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

fn session_on(name: &str) -> (Bridge2DSession, horizon_bridge::PumpHandle) {
    let connection = connect_named_pipe(name).expect("the pipe opens");
    let (link, pump) = spawn_pump(connection).expect("the threads start");
    (Bridge2DSession::new(link, 64, 32).unwrap(), pump)
}

#[test]
fn the_hello_is_written_while_the_editor_is_silent_and_the_answer_is_read() {
    // The editor speaks only after the hello: a transport that cannot read and write at the
    // same time never gets this far
    let name = unique_name("duplex");
    let server = serve(&name, None, |mut pipe| async move {
        let hello = read_frame(&mut pipe).await.expect("a hello");
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["sceneName"], "Main");
        write_frame(
            &mut pipe,
            &json!({"type": "hello_ack", "accepted": true, "width": 200, "height": 100}),
        )
        .await;
        assert!(
            read_frame(&mut pipe).await.is_none(),
            "the game closes at the end"
        );
    });
    let (mut session, mut pump) = session_on(&name);
    session.send_hello(&hello("Main")).unwrap();
    wait_until("the ack", || {
        session.poll().ok();
        session.is_handshake_accepted()
    });
    assert_eq!((session.size().0, session.size().1), (200, 100));
    pump.shutdown();
    server.expect_finished("the editor sees the end of the pipe");
}

#[test]
fn shutdown_with_a_silent_editor_is_prompt_and_leaves_no_thread() {
    let name = unique_name("idle");
    let server = serve(&name, None, |mut pipe| async move {
        // says nothing, and waits for the game to go
        assert!(read_frame(&mut pipe).await.is_none());
    });
    let (_session, mut pump) = session_on(&name);
    thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    pump.shutdown();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shutdown waited for the editor: {:?}",
        started.elapsed()
    );
    assert!(
        !pump.reader_running(),
        "the reading thread was ended and joined"
    );
    assert!(pump.is_finished());
    server.expect_finished("the editor saw the pipe close");
}

#[test]
fn an_editor_that_closes_is_a_disconnect_after_what_it_sent_was_read() {
    let name = unique_name("closes");
    let server = serve(&name, None, |mut pipe| async move {
        write_frame(&mut pipe, &json!({"type": "ping", "id": 4})).await;
        // dropping the pipe closes it
    });
    let (mut session, pump) = session_on(&name);
    let mut seen = Vec::new();
    wait_until("the disconnect", || match session.poll() {
        Ok(messages) => {
            seen.extend(messages);
            false
        }
        Err(BridgeHostError::Disconnected) => true,
        Err(other) => panic!("{other}"),
    });
    assert_eq!(seen, vec![BridgeMessage::Ping { id: Some(4) }]);
    wait_until("the reader to end", || !pump.reader_running());
    server.expect_finished("the script ended");
}

#[test]
fn connect_failures_are_errors_at_once_and_bounded() {
    let name = unique_name("absent");
    let error = connect_named_pipe(&name).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    assert_eq!(
        connect_endpoint(&format!(r"\\.\pipe\{name}"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );

    for bad in ["", "a/b", r"a\b", r"\\.\pipe\"] {
        let error = connect_named_pipe(bad).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{bad:?}");
    }

    let started = Instant::now();
    let mut client = BridgeClient::new(&name)
        .unwrap()
        .with_options(ConnectOptions {
            timeout: Duration::from_millis(300),
            retry_interval: Duration::from_millis(10),
        });
    assert!(client.connect().is_err());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the retry is bounded"
    );
    assert!(!client.is_connected());
}

#[test]
fn the_prefix_of_an_endpoint_is_read_in_any_case() {
    let name = unique_name("prefix");
    let server = serve(&name, None, |mut pipe| async move {
        assert!(read_frame(&mut pipe).await.is_none());
    });
    let connection = connect_endpoint(&format!(r"\\.\PIPE\{name}")).expect("opens");
    drop(connection);
    server.expect_finished("the editor saw the pipe close");
}

#[test]
fn large_frames_go_both_ways_through_the_bounded_buffers() {
    // 1 MiB out and 3 MiB in are many chunks of 64 KiB, more than one direction queues at once
    let name = unique_name("large");
    let server = serve(&name, None, |mut pipe| async move {
        let frame = read_frame(&mut pipe).await.expect("the big frame");
        assert_eq!(frame["message"].as_str().unwrap().len(), 1 << 20);
        write_frame(
            &mut pipe,
            &json!({"type": "log", "level": "info", "message": "y".repeat(3 << 20)}),
        )
        .await;
        assert!(read_frame(&mut pipe).await.is_none());
    });
    let (mut session, mut pump) = session_on(&name);
    session
        .send(&BridgeMessage::Log {
            level: LogLevel::Info,
            message: "x".repeat(1 << 20),
        })
        .unwrap();
    let mut got = None;
    wait_until("the big frame from the editor", || {
        if let Ok(messages) = session.poll() {
            got = messages.into_iter().next();
        }
        got.is_some()
    });
    let Some(BridgeMessage::Log { message, .. }) = got else {
        panic!("a log")
    };
    assert_eq!(message.len(), 3 << 20);
    pump.shutdown();
    server.expect_finished("the editor saw the pipe close");
}

#[test]
fn frames_keep_their_order_in_both_directions_at_once() {
    const COUNT: i64 = 300;
    let name = unique_name("order");
    let server = serve(&name, None, |mut pipe| async move {
        // answers each ping as it arrives, so both directions are busy together
        for id in 0..COUNT {
            let ping = read_frame(&mut pipe).await.expect("a ping");
            assert_eq!(ping["id"], id);
            write_frame(&mut pipe, &json!({"type": "pong", "id": id})).await;
        }
        assert!(read_frame(&mut pipe).await.is_none());
    });
    let (mut session, mut pump) = session_on(&name);
    session.set_bounds(QueueBounds {
        max_outbound_frames: 1024,
        max_pending_input_events: 16,
    });
    for id in 0..COUNT {
        session.send(&BridgeMessage::Ping { id: Some(id) }).unwrap();
    }
    let mut ids = Vec::new();
    wait_until("every pong", || {
        for message in session.poll().unwrap_or_default() {
            if let BridgeMessage::Pong { id: Some(id) } = message {
                ids.push(id);
            }
        }
        ids.len() == COUNT as usize
    });
    assert_eq!(ids, (0..COUNT).collect::<Vec<_>>());
    pump.shutdown();
    server.expect_finished("the editor saw the pipe close");
}

#[test]
fn shutdown_is_prompt_while_the_editor_does_not_read_and_output_is_pending() {
    let name = unique_name("stuck");
    let release = Arc::new(AtomicBool::new(false));
    let editor_release = Arc::clone(&release);
    // a small pipe buffer and an editor that reads nothing until told to
    let server = serve(&name, Some(4096), move |mut pipe| async move {
        let end = Instant::now() + LIMIT;
        while !editor_release.load(Ordering::Acquire) && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // whatever arrived before the game closed, then the end
        count_until_eof(&mut pipe).await;
    });
    let (mut session, mut pump) = session_on(&name);
    session.set_bounds(QueueBounds {
        max_outbound_frames: 1024,
        max_pending_input_events: 16,
    });
    for _ in 0..40 {
        session
            .send(&BridgeMessage::Log {
                level: LogLevel::Info,
                message: "z".repeat(256 * 1024),
            })
            .unwrap();
    }
    thread::sleep(Duration::from_millis(150));
    let started = Instant::now();
    pump.shutdown();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shutdown waited for a write that cannot finish: {:?}",
        started.elapsed()
    );
    assert!(!pump.reader_running());
    // The pipe is closed by its own task once the editor has read what was queued; the loop below
    // still calls `connect` (to a pipe that is not there), which must keep failing and is not
    // needed for the close.
    release.store(true, Ordering::Release);
    let end = Instant::now() + LIMIT;
    loop {
        let absent = connect_named_pipe(&unique_name("absent"));
        assert!(absent.is_err(), "no such pipe");
        match server.done.recv_timeout(Duration::from_millis(20)) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => assert!(
                Instant::now() < end,
                "the editor read to the end, and a connect closed the pipe"
            ),
        }
    }
}

#[test]
fn dropping_the_handle_closes_the_pipe_for_the_editor() {
    let name = unique_name("drop");
    let server = serve(&name, None, |mut pipe| async move {
        assert!(read_frame(&mut pipe).await.is_none());
    });
    let (_session, pump) = session_on(&name);
    drop(pump);
    server.expect_finished("the editor saw the pipe close");
}

#[test]
fn closing_the_link_writes_what_was_queued_and_then_closes_the_pipe() {
    let name = unique_name("drain");
    let (count_tx, count_rx) = channel();
    let server = serve(&name, None, move |mut pipe| async move {
        let _ = count_tx.send(count_until_eof(&mut pipe).await);
    });
    let connection = connect_named_pipe(&name).unwrap();
    let (mut link, pump) = spawn_pump(connection).unwrap();
    for id in 0..50 {
        link.send(&BridgeMessage::Ping { id: Some(id) }).unwrap();
    }
    link.close();
    assert_eq!(count_rx.recv_timeout(LIMIT).expect("a count"), 50);
    wait_until("the reader to end", || !pump.reader_running());
    server.expect_finished("the script ended");
}

#[test]
fn a_frame_that_is_not_valid_ends_the_connection_for_both_sides() {
    let name = unique_name("invalid");
    let server = serve(&name, None, |mut pipe| async move {
        pipe.write_all(&0u32.to_le_bytes()).await.unwrap();
        assert!(
            read_frame(&mut pipe).await.is_none(),
            "the game closed the pipe"
        );
    });
    let (mut session, pump) = session_on(&name);
    let mut error = None;
    wait_until("the error", || match session.poll() {
        Err(e) => {
            error = Some(e);
            true
        }
        Ok(_) => false,
    });
    assert!(matches!(
        error,
        Some(BridgeHostError::Protocol(_) | BridgeHostError::Disconnected)
    ));
    wait_until("the reader to end", || !pump.reader_running());
    server.expect_finished("the editor saw the pipe close");
}

#[test]
fn a_client_reconnects_to_a_new_editor_on_the_same_name() {
    let name = unique_name("again");
    let first = serve(&name, None, |mut pipe| async move {
        assert_eq!(read_frame(&mut pipe).await.expect("hello")["type"], "hello");
        // closes, the editor went away
    });
    let mut client = BridgeClient::new(&name)
        .unwrap()
        .with_options(ConnectOptions {
            timeout: Duration::from_secs(5),
            retry_interval: Duration::from_millis(10),
        });
    let link = client.connect().unwrap();
    let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
    session.send_hello(&hello("Main")).unwrap();
    wait_until("the disconnect", || {
        matches!(session.poll(), Err(BridgeHostError::Disconnected))
    });
    first.expect_finished("the first editor read the hello");

    let second = serve(&name, None, |mut pipe| async move {
        let hello = read_frame(&mut pipe).await.expect("a second hello");
        assert_eq!(hello["sceneName"], "Level2");
        assert!(read_frame(&mut pipe).await.is_none());
    });
    client.reconnect(&mut session, &hello("Level2")).unwrap();
    assert_eq!(client.connections(), 2);
    client.disconnect();
    second.expect_finished("the second editor read the hello and saw the end");
}

#[test]
fn healthy_clients_are_not_limited_and_open_failure_does_not_poison() {
    // Compatibility: healthy independent clients are not capped at all (the admission bound of
    // closed, unread pipes does not count them).
    for i in 0..17 {
        let name = unique_name(&format!("healthy{i}"));
        let server = serve(&name, None, |mut pipe| async move {
            let _ = read_frame(&mut pipe).await; // hello or close
        });
        let (mut session, pump) = session_on(&name);
        let _ = session.send_hello(&hello("Main"));
        thread::sleep(Duration::from_millis(20));
        drop(pump);
        drop(session);
        server.expect_finished("healthy client closed cleanly");
    }

    // Open failure does not poison later connects.
    let missing = unique_name("missing");
    assert!(connect_named_pipe(&missing).is_err());
    let ok_name = unique_name("after-missing");
    let ok_server = serve(&ok_name, None, |mut pipe| async move {
        let _ = read_frame(&mut pipe).await;
    });
    let (_session, pump) = session_on(&ok_name);
    drop(pump);
    ok_server.expect_finished("connect after open failure");
}

/// More than 16 distinct, healthy editors at the very same time. Serial connect and disconnect
/// would pass with a cap of 1, so every server holds its answer until all `CLIENTS` of them have
/// a connected client that has spoken: nothing is answered unless all are alive together.
#[test]
fn many_healthy_clients_are_active_at_the_same_time_and_none_is_refused() {
    const CLIENTS: usize = 24;
    let present = Arc::new(AtomicUsize::new(0));
    let mut servers = Vec::new();
    let mut clients = Vec::new();
    for i in 0..CLIENTS {
        let name = unique_name(&format!("many{i}"));
        let present = Arc::clone(&present);
        servers.push(serve(&name, None, move |mut pipe| async move {
            let hello = read_frame(&mut pipe).await.expect("a hello");
            assert_eq!(hello["type"], "hello");
            present.fetch_add(1, Ordering::SeqCst);
            let end = Instant::now() + LIMIT;
            while present.load(Ordering::SeqCst) < CLIENTS && Instant::now() < end {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // Only a server that saw every client at once answers, the others leave the game
            // waiting, which fails the test below
            if present.load(Ordering::SeqCst) == CLIENTS {
                write_frame(
                    &mut pipe,
                    &json!({"type": "hello_ack", "accepted": true, "width": 200, "height": 100}),
                )
                .await;
            }
            assert!(
                read_frame(&mut pipe).await.is_none(),
                "the game closes at the end"
            );
        }));
        let (mut session, pump) = session_on(&name);
        session.send_hello(&hello("Main")).unwrap();
        clients.push((session, pump));
    }

    wait_until("every one of the clients to be answered", || {
        for (session, _) in &mut clients {
            session.poll().ok();
        }
        clients
            .iter()
            .all(|(session, _)| session.is_handshake_accepted())
    });
    assert_eq!(present.load(Ordering::SeqCst), CLIENTS);
    for (session, _) in &clients {
        assert_eq!((session.size().0, session.size().1), (200, 100));
    }

    for (_, pump) in &mut clients {
        let started = Instant::now();
        pump.shutdown();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "shutdown of a healthy client waited: {:?}",
            started.elapsed()
        );
        assert!(!pump.reader_running());
    }
    for server in &servers {
        server.expect_finished("the editor saw its pipe close");
    }
}

/// More than 16 editors that read nothing while the game shuts down, with output pending to
/// each. No shutdown waits for one, every closed pipe is really reclaimed once its editor reads
/// (the editor sees the end of the pipe without the game connecting again), and the transport
/// still opens, fails to open, and reconnects while all of them are stalled.
#[test]
fn more_than_sixteen_stalled_editors_are_reclaimed_and_the_transport_keeps_working() {
    const STALLED: usize = 18;
    // An editor that reads nothing for as long as the whole test may take
    let patience = LIMIT * 3;
    let release = Arc::new(AtomicBool::new(false));
    let mut servers = Vec::new();
    let mut clients = Vec::new();
    for i in 0..STALLED {
        let name = unique_name(&format!("stall{i}"));
        let editor_release = Arc::clone(&release);
        // a small pipe buffer and an editor that reads nothing until told to
        servers.push(serve(&name, Some(4096), move |mut pipe| async move {
            let end = Instant::now() + patience;
            while !editor_release.load(Ordering::Acquire) && Instant::now() < end {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // whatever arrived before the game closed, then the end
            count_until_eof(&mut pipe).await;
        }));
        let (mut session, pump) = session_on(&name);
        session.set_bounds(QueueBounds {
            max_outbound_frames: 1024,
            max_pending_input_events: 16,
        });
        for _ in 0..4 {
            session
                .send(&BridgeMessage::Log {
                    level: LogLevel::Info,
                    message: "z".repeat(128 * 1024),
                })
                .unwrap();
        }
        clients.push((session, pump));
    }
    // Every writer has a chunk under way that the editor does not take
    thread::sleep(Duration::from_millis(200));

    for (_, pump) in &mut clients {
        let started = Instant::now();
        pump.shutdown();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "shutdown waited for a write that cannot finish: {:?}",
            started.elapsed()
        );
        assert!(!pump.reader_running());
        assert!(pump.is_finished());
    }

    // All of the closed pipes are stalled now. The transport is neither refused nor poisoned:
    // a pipe that is not there is an error at once ...
    let missing = unique_name("missing-while-stalled");
    assert_eq!(
        connect_named_pipe(&missing).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    // ... a new editor is served ...
    let alive = unique_name("alive-while-stalled");
    let alive_server = serve(&alive, None, |mut pipe| async move {
        assert_eq!(read_frame(&mut pipe).await.expect("hello")["type"], "hello");
        write_frame(
            &mut pipe,
            &json!({"type": "hello_ack", "accepted": true, "width": 64, "height": 32}),
        )
        .await;
        assert!(read_frame(&mut pipe).await.is_none());
    });
    let (mut session, mut pump) = session_on(&alive);
    session.send_hello(&hello("Main")).unwrap();
    wait_until("the ack while others are stalled", || {
        session.poll().ok();
        session.is_handshake_accepted()
    });
    pump.shutdown();
    alive_server.expect_finished("the editor saw the pipe close");

    // ... and a client reconnects to a second editor of the same name
    let again = unique_name("again-while-stalled");
    let first = serve(&again, None, |mut pipe| async move {
        assert_eq!(read_frame(&mut pipe).await.expect("hello")["type"], "hello");
    });
    let mut client = BridgeClient::new(&again)
        .unwrap()
        .with_options(ConnectOptions {
            timeout: Duration::from_secs(5),
            retry_interval: Duration::from_millis(10),
        });
    let link = client.connect().unwrap();
    let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
    session.send_hello(&hello("Main")).unwrap();
    wait_until("the disconnect", || {
        matches!(session.poll(), Err(BridgeHostError::Disconnected))
    });
    first.expect_finished("the first editor read the hello");
    let second = serve(&again, None, |mut pipe| async move {
        assert_eq!(
            read_frame(&mut pipe).await.expect("a second hello")["sceneName"],
            "Level2"
        );
        assert!(read_frame(&mut pipe).await.is_none());
    });
    client.reconnect(&mut session, &hello("Level2")).unwrap();
    client.disconnect();
    second.expect_finished("the second editor read the hello and saw the end");

    // Reclamation: the editors read at last. Nothing connects here, and every one of them sees
    // the end of its pipe, which only happens once the game's handle is really closed.
    release.store(true, Ordering::Release);
    for server in &servers {
        server.expect_finished("a stalled editor read to the end and its pipe was closed");
    }
}

/// A C# editor (`NamedPipeServerStream`, byte mode) writes a frame as a length prefix and a
/// payload with separate writes, and the system may hand them to the game in any pieces. A frame
/// that arrives cut at awkward places is one frame.
#[test]
fn a_frame_written_in_pieces_the_way_the_csharp_editor_writes_it_is_one_frame() {
    let name = unique_name("pieces");
    let server = serve(&name, None, |mut pipe| async move {
        let bytes = encode_frame(&json!({"type": "ping", "id": 9})).expect("a frame");
        let mut at = 0;
        // inside the length prefix, across it, inside the payload, the rest
        for cut in [2, 5, 9, bytes.len()] {
            let cut = cut.min(bytes.len());
            pipe.write_all(&bytes[at..cut]).await.unwrap();
            at = cut;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // the game may answer the ping, then it closes
        count_until_eof(&mut pipe).await;
    });
    let (mut session, mut pump) = session_on(&name);
    let mut got = Vec::new();
    wait_until("the ping", || {
        got.extend(session.poll().unwrap_or_default());
        !got.is_empty()
    });
    assert_eq!(got, vec![BridgeMessage::Ping { id: Some(9) }]);
    pump.shutdown();
    server.expect_finished("the editor saw the pipe close");
}

/// A flush is an answer to "is everything before it on the pipe", so it must not be a success
/// when the editor vanished with a write still pending (the system fails that write in the
/// background, and `mio` only says so at the next write). Whichever side notices first, the
/// reading side that sees the pipe break or the flush probe, the flush is an error and it does
/// not hang.
#[test]
fn a_flush_is_an_error_when_the_editor_vanished_with_a_write_pending() {
    use std::io::Write;

    let name = unique_name("vanish");
    let vanish = Arc::new(AtomicBool::new(false));
    let editor_vanish = Arc::clone(&vanish);
    // a small pipe buffer and an editor that reads nothing, and then goes away
    let server = serve(&name, Some(4096), move |pipe| async move {
        let end = Instant::now() + LIMIT;
        while !editor_vanish.load(Ordering::Acquire) && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(pipe);
    });
    let (reader, mut writer) = connect_named_pipe(&name)
        .expect("the pipe opens")
        .into_halves()
        .expect("a connection of two halves");
    writer.write_all(&vec![7u8; 256 * 1024]).unwrap();
    // the first chunk is under way and the editor does not take it
    thread::sleep(Duration::from_millis(150));
    vanish.store(true, Ordering::Release);
    server.expect_finished("the editor went away");

    let (answer_tx, answer_rx) = channel();
    thread::spawn(move || {
        let _ = answer_tx.send(writer.flush());
    });
    let answer = answer_rx
        .recv_timeout(LIMIT)
        .expect("the flush did not hang");
    assert!(
        answer.is_err(),
        "a flush after the editor vanished with a write pending was a success"
    );
    drop(reader);
}

/// Same background write failure as above, but with a single 64 KiB chunk (no second `write`
/// chunk to surface `mio`'s `WriteState::Failed`) and unread bytes sent by the editor before it
/// closed, so `reading` does not immediately hit EOF on the first poll. `flush` must still return
/// `Err` rather than a false success.
#[test]
fn a_flush_is_an_error_after_a_single_chunk_write_fails_with_unread_server_data() {
    use std::io::Write;

    let name = unique_name("vanish-one-chunk");
    let vanish = Arc::new(AtomicBool::new(false));
    let editor_vanish = Arc::clone(&vanish);
    let server = serve(&name, Some(4096), move |mut pipe| async move {
        // Leave unread data for the client before dropping without reading the client's chunk.
        pipe.write_all(&[1u8; 256]).await.unwrap();
        let end = Instant::now() + LIMIT;
        while !editor_vanish.load(Ordering::Acquire) && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(pipe);
    });
    let (reader, mut writer) = connect_named_pipe(&name)
        .expect("the pipe opens")
        .into_halves()
        .expect("a connection of two halves");
    // Exactly one 64 KiB chunk fits in one `Out::Data` item.
    writer.write_all(&vec![9u8; 64 * 1024]).unwrap();
    thread::sleep(Duration::from_millis(150));
    vanish.store(true, Ordering::Release);
    server.expect_finished("the editor went away");
    thread::sleep(Duration::from_millis(50));

    let (answer_tx, answer_rx) = channel();
    thread::spawn(move || {
        let _ = answer_tx.send(writer.flush());
    });
    let answer = answer_rx
        .recv_timeout(LIMIT)
        .expect("the flush did not hang");
    assert!(
        answer.is_err(),
        "a flush after a single failed chunk with unread server data was a success"
    );
    drop(reader);
}
