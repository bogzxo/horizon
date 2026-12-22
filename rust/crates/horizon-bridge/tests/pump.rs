//! The two threads between a stream and a link, with in-memory streams, so nothing connects
//! to anything: frames in both directions, a stream that breaks, and shutdown while the peer
//! says nothing. The stream whose reader cannot be woken from outside (no closer) stands for a
//! Windows named pipe, see `src/windows_pipe.rs`.

#![cfg(not(target_arch = "wasm32"))]

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use horizon_bridge::json::json;
use horizon_bridge::{
    BridgeConnection, BridgeHostError, BridgeMessage, MemoryLink, encode_frame, read_frame,
    spawn_pump,
};

/// A stream that waits for the test to send bytes, as a pipe does for an editor that is quiet.
struct Wire(Receiver<Vec<u8>>, Vec<u8>, Arc<AtomicBool>);

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.is_empty() {
            // Set once the reading thread is past its check of the stop flag and about to wait
            self.2.store(true, Ordering::Release);
            match self.0.recv() {
                Ok(bytes) => self.1 = bytes,
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.1.len());
        buf[..n].copy_from_slice(&self.1[..n]);
        self.1.drain(..n);
        Ok(n)
    }
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn streams() -> (BridgeConnection, Sender<Vec<u8>>, Sink) {
    let (connection, tx, sink, _waiting) = watched_streams();
    (connection, tx, sink)
}

/// Like [`streams`], and says when the reading thread has started to wait for the peer.
fn watched_streams() -> (BridgeConnection, Sender<Vec<u8>>, Sink, Arc<AtomicBool>) {
    let (tx, rx) = channel();
    let sink = Sink::default();
    let waiting = Arc::new(AtomicBool::new(false));
    (
        BridgeConnection::from_halves(Wire(rx, Vec::new(), Arc::clone(&waiting)), sink.clone()),
        tx,
        sink,
        waiting,
    )
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn ping(id: i64) -> Vec<u8> {
    encode_frame(&json!({"type": "ping", "id": id})).unwrap()
}

fn read_all(link: &mut MemoryLink, count: usize) -> Vec<BridgeMessage> {
    let mut out = Vec::new();
    wait_for("messages", || {
        while let Some(m) = link.try_read_message().unwrap() {
            out.push(m);
        }
        out.len() >= count
    });
    out
}

#[test]
fn frames_go_both_ways_in_order() {
    let (connection, tx, sink) = streams();
    let (mut link, mut pump) = spawn_pump(connection).unwrap();
    for id in 0..10 {
        tx.send(ping(id)).unwrap();
    }
    let got = read_all(&mut link, 10);
    let ids: Vec<_> = got
        .iter()
        .map(|m| match m {
            BridgeMessage::Ping { id } => id.unwrap(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, (0..10).collect::<Vec<_>>());

    for id in 0..10 {
        link.send(&BridgeMessage::Pong { id: Some(id) }).unwrap();
    }
    wait_for("what was written", || {
        let mut bytes = sink.0.lock().unwrap().clone();
        let mut count = 0;
        while !bytes.is_empty() {
            let Ok(Some(_)) = read_frame(io::Cursor::new(&bytes)) else {
                return false;
            };
            let len = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
            bytes.drain(..4 + len);
            count += 1;
        }
        count == 10
    });
    pump.shutdown();
}

#[test]
fn a_frame_that_comes_in_pieces_is_one_message() {
    let (connection, tx, _sink) = streams();
    let (mut link, mut pump) = spawn_pump(connection).unwrap();
    let bytes = ping(3);
    for piece in bytes.chunks(2) {
        tx.send(piece.to_vec()).unwrap();
    }
    assert_eq!(
        read_all(&mut link, 1),
        vec![BridgeMessage::Ping { id: Some(3) }]
    );
    pump.shutdown();
}

#[test]
fn a_stream_that_breaks_closes_the_link_and_the_session_sees_it() {
    let (connection, tx, _sink) = streams();
    let (link, pump) = spawn_pump(connection).unwrap();
    let mut session = horizon_bridge::Bridge2DSession::new(link, 8, 8).unwrap();
    tx.send(0u32.to_le_bytes().to_vec()).unwrap();
    wait_for("the link to close", || !session.is_connected());
    assert!(matches!(
        session.poll(),
        Ok(_) | Err(BridgeHostError::Disconnected)
    ));
    wait_for("the reader to end", || !pump.reader_running());
    assert!(pump.is_finished());
}

#[test]
fn a_peer_that_goes_away_between_frames_is_a_disconnect() {
    let (connection, tx, _sink) = streams();
    let (link, pump) = spawn_pump(connection).unwrap();
    let mut session = horizon_bridge::Bridge2DSession::new(link, 8, 8).unwrap();
    tx.send(ping(1)).unwrap();
    drop(tx);
    wait_for("the stream's end", || !pump.reader_running());
    assert_eq!(session.poll().unwrap().len(), 1);
    assert!(matches!(session.poll(), Err(BridgeHostError::Disconnected)));
}

#[test]
fn shutdown_while_the_peer_is_idle_returns_at_once_and_the_reader_ends_with_the_stream() {
    let (connection, tx, _sink, waiting) = watched_streams();
    let (link, mut pump) = spawn_pump(connection).unwrap();
    // the editor says nothing: the reading thread waits in `read`, and there is no closer. Shutdown
    // is only the case under test once the thread is really waiting; before that it would see the
    // stop flag and end by itself.
    wait_for("the reader to wait for the peer", || {
        waiting.load(Ordering::Acquire)
    });
    let started = Instant::now();
    pump.shutdown();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shutdown must not wait for the peer"
    );
    assert!(link.is_closed());
    assert!(
        pump.reader_running(),
        "a stream with no closer keeps its reader until it ends"
    );
    // when the peer closes its end, the reader goes
    drop(tx);
    wait_for("the reader to end", || !pump.reader_running());
}

#[test]
fn dropping_the_handle_ends_the_connection_and_detaching_does_not() {
    let (connection, tx, _sink) = streams();
    let (link, pump) = spawn_pump(connection).unwrap();
    drop(pump);
    assert!(link.is_closed());
    drop(tx);

    let (connection, tx, _sink) = streams();
    let (link, pump) = spawn_pump(connection).unwrap();
    pump.detach();
    thread::sleep(Duration::from_millis(100));
    assert!(
        !link.is_closed(),
        "a detached pump runs until the stream or the link ends"
    );
    drop(tx);
    wait_for("the stream's end", || link.is_closed());
}

#[test]
fn a_connection_that_is_one_stream_cannot_be_pumped() {
    struct Duplex;
    impl Read for Duplex {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
    }
    impl Write for Duplex {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let error = spawn_pump(BridgeConnection::new(Duplex)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}
