//! The Rust client against the real C# protocol: a small disposable .NET reference peer
//! (`scripts/verify-bridge/BridgePeer`) plays the editor, as `NamedPipeServerStream`, and links the
//! engine's own `HorizonBridgeProtocol`, `PreviewFrameRing`, `GameAgentProtocol` and input sources
//! unchanged. This file drives the Rust side and the peer prints one `PEER OK name` or
//! `PEER FAIL name: why` line per check it makes on what it reads.
//!
//! Not part of the default run: it needs the built peer. `scripts/verify-bridge.ps1` builds it
//! into a folder of its own, sets `HORIZON_BRIDGE_PEER` and runs these tests with `--ignored`.
//!
//! Every pipe name is made here (process id, test, counter, time), is local only, and is used by
//! one peer process. Every wait is bounded, a peer that is still alive at the end of a test is
//! killed, and the peer has a watchdog of its own.

#![cfg(windows)]

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use horizon_bridge::json::{Map, Value, json};
use horizon_bridge::{
    Bridge2DSession, BridgeClient, BridgeHostError, BridgeMessage, ConnectOptions, FrameTransport,
    GameAgent, GameAgentCommand, HelloMessage, LogLevel, PROTOCOL_VERSION, QueueBounds,
    StateMessage, apply_bridge_events_to_input_state, connect_named_pipe, spawn_pump,
};
use horizon_input::{InputState, Key};

const LIMIT: Duration = Duration::from_secs(60);
const NEEDS_PEER: &str = "needs the C# reference peer, run scripts/verify-bridge.ps1";

fn unique_name(test: &str) -> String {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "horizon-interop-{}-{test}-{}-{nanos:x}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Sync,
    Async,
}

impl Mode {
    fn word(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Async => "async",
        }
    }
}

/// The peer process: its output read on a thread, its input open for the one word the stall
/// scenario waits for. A peer that is still running when this is dropped is killed.
struct Peer {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    seen: Vec<String>,
    reader: Option<JoinHandle<()>>,
}

impl Peer {
    fn start(scenario: &str, mode: Mode, pipe: &str) -> Self {
        let path = std::env::var_os("HORIZON_BRIDGE_PEER").unwrap_or_else(|| {
            panic!("HORIZON_BRIDGE_PEER names the built BridgePeer (.exe or .dll): {NEEDS_PEER}")
        });
        let path = PathBuf::from(path);
        assert!(path.is_file(), "the peer is not at {}", path.display());
        let mut command = if path.extension().is_some_and(|e| e == "dll") {
            let mut c = Command::new("dotnet");
            c.arg(&path);
            c
        } else {
            Command::new(&path)
        };
        let mut child = command
            .args([
                "--pipe",
                pipe,
                "--mode",
                mode.word(),
                "--scenario",
                scenario,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("the peer starts");
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            stdin: child.stdin.take(),
            child,
            lines,
            seen: Vec::new(),
            reader: Some(reader),
        }
    }

    /// Waits, bounded, for a line that has `text` in it, and returns it. Earlier lines count.
    fn wait_line(&mut self, text: &str, limit: Duration) -> String {
        if let Some(found) = self.seen.iter().find(|l| l.contains(text)) {
            return found.clone();
        }
        let end = Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left.max(Duration::from_millis(1))) {
                Ok(line) => {
                    let hit = line.contains(text);
                    self.seen.push(line.clone());
                    if hit {
                        return line;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    panic!(
                        "no peer line with {text:?} in time. Seen:\n{}",
                        self.seen.join("\n")
                    )
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!(
                        "the peer ended without {text:?}. Seen:\n{}",
                        self.seen.join("\n")
                    )
                }
            }
        }
    }

    fn say(&mut self, word: &str) {
        let stdin = self.stdin.as_mut().expect("the peer's input is open");
        writeln!(stdin, "{word}").unwrap();
        stdin.flush().unwrap();
    }

    /// Waits for the peer to end, then holds it to what it printed: no failed check, a `DONE`, exit
    /// code 0, and every check in `expected` printed as passed.
    fn finish(mut self, expected: &[&str]) {
        self.stdin = None;
        let end = Instant::now() + LIMIT;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < end,
                "the peer did not end. Seen:\n{}",
                self.seen.join("\n")
            );
            thread::sleep(Duration::from_millis(20));
        };
        if let Some(reader) = self.reader.take() {
            reader.join().unwrap();
        }
        while let Ok(line) = self.lines.try_recv() {
            self.seen.push(line);
        }
        let all = self.seen.join("\n");
        assert!(!all.contains("PEER FAIL"), "the peer found a fault:\n{all}");
        assert!(
            all.contains("PEER DONE"),
            "the peer did not finish its run:\n{all}"
        );
        assert!(status.success(), "the peer exit status {status}:\n{all}");
        for name in expected {
            assert!(
                self.seen.iter().any(|l| l == &format!("PEER OK {name}")),
                "the peer did not pass {name:?}:\n{all}"
            );
        }
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn hello() -> HelloMessage {
    HelloMessage {
        protocol_version: PROTOCOL_VERSION,
        pid: i32::try_from(std::process::id()).unwrap(),
        process_name: "RustGame".into(),
        scene_name: "InteropScene".into(),
        width: 64,
        height: 32,
        external_memory_kind: None,
        hdr: Some(true),
        debugger: None,
    }
}

fn client(pipe: &str) -> BridgeClient {
    BridgeClient::new(pipe)
        .unwrap()
        .with_options(ConnectOptions {
            timeout: Duration::from_secs(20),
            retry_interval: Duration::from_millis(10),
        })
}

/// Runs `step` until it says it is done or the limit passes. The step is the game's frame.
fn until(what: &str, mut step: impl FnMut() -> bool) {
    let end = Instant::now() + LIMIT;
    while !step() {
        assert!(Instant::now() < end, "timed out: {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn dispatch_until_disconnected(session: &mut Bridge2DSession, what: &str) {
    until(what, || match session.dispatch() {
        Err(BridgeHostError::Disconnected) => true,
        Err(other) => panic!("{what}: {other}"),
        Ok(_) => false,
    });
}

fn dispatch_until_accepted(session: &mut Bridge2DSession) {
    until("the hello to be accepted", || {
        session.dispatch().expect("the connection holds");
        session.is_handshake_accepted()
    });
}

/// The game's two commands, the same the peer's engine-side agent has.
struct Agent {
    commands: Vec<GameAgentCommand>,
}

impl Agent {
    fn new() -> Self {
        let schema = json!({
            "type": "object",
            "required": ["a", "b"],
            "properties": { "a": {"type": "integer"}, "b": {"type": "integer"} }
        });
        Self {
            commands: vec![
                GameAgentCommand::new("echo", "Gives its input back.")
                    .arguments("any object")
                    .read_only(),
                GameAgentCommand::new("add", "Adds two integers.")
                    .arguments("a: int, b: int")
                    .input_schema(schema.as_object().unwrap().clone()),
            ],
        }
    }
}

impl GameAgent for Agent {
    fn commands(&self) -> &[GameAgentCommand] {
        &self.commands
    }
    fn execute(
        &mut self,
        command: &str,
        input: &Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let mut out = Map::new();
        match command {
            "echo" => {
                out.insert("echo".into(), Value::Object(input.clone()));
            }
            _ => {
                let sum = input["a"].as_i64().unwrap() + input["b"].as_i64().unwrap();
                out.insert("sum".into(), json!(sum));
            }
        }
        Ok(out)
    }
}

fn pixels(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            for c in 0..4 {
                out.push((x * 7 + y * 13 + c * 31 + seed * 61) as u8);
            }
        }
    }
    out
}

/* ---- session ---- */

fn session_scenario(mode: Mode) {
    let pipe = unique_name(&format!("session-{}", mode.word()));
    let peer = Peer::start("session", mode, &pipe);
    let mut client = client(&pipe);
    let link = client.connect().expect("connects to the peer");
    let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
    session.set_bounds(QueueBounds {
        max_outbound_frames: 256,
        max_pending_input_events: 1024,
    });
    session.send_hello(&hello()).unwrap();
    dispatch_until_accepted(&mut session);
    assert_eq!(
        session.size(),
        (80, 40, 1.5),
        "the size and scale the peer said"
    );

    session.set_game_agent(Box::new(Agent::new()));
    session
        .set_frame_transport(FrameTransport::SharedMemory)
        .unwrap();
    session
        .send_state(StateMessage {
            paused: false,
            time_scale: 1.0,
            scene_name: "InteropScene".into(),
            muted: false,
            scene_generation: Some(7),
            agent_command_count: Some(2),
        })
        .unwrap();
    // A log of 3.5 MiB in one message, which the peer reads whole
    session
        .send_log(LogLevel::Info, "L".repeat(3_500_000))
        .unwrap();

    let mut input = Vec::new();
    let mut published_first = false;
    let mut published_second = false;
    until("the peer to ask the game to stop", || {
        let responses = session.dispatch().expect("the connection holds");
        input.extend(session.drain_input());
        for response in &responses {
            if let BridgeMessage::Pong { id } = response {
                if *id == Some(42) && !published_first {
                    session
                        .publish_cpu_frame(5, 3, &pixels(5, 3, 1), 1, 1.0, 60.0)
                        .unwrap();
                    published_first = true;
                }
                if *id == Some(100) && !published_second {
                    session
                        .publish_cpu_frame(8, 4, &pixels(8, 4, 2), 2, 1.0, 60.0)
                        .unwrap();
                    published_second = true;
                }
            }
        }
        session.stop_requested()
    });
    assert!(
        published_first && published_second,
        "both frames were published"
    );
    assert_eq!(
        session.pongs(),
        0,
        "the game sent no ping, so it counts no pong"
    );

    // What the engine's own InputEvent writer sent, as the game reads it
    let kinds: Vec<&str> = input.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["KeyDown", "KeyDown", "PointerDown", "Scroll", "Text"]
    );
    assert_eq!(input[0].key.as_deref(), Some("A"));
    assert_eq!(input[0].modifiers, Some(3));
    assert_eq!(input[0].has_modifier_snapshot, Some(true));
    assert_eq!(input[1].key.as_deref(), Some("B"));
    assert_eq!(input[1].modifiers, Some(1));
    assert_eq!(input[1].has_modifier_snapshot, None);
    assert_eq!((input[2].x, input[2].y), (Some(10.5), Some(20.25)));
    assert_eq!(input[2].button.as_deref(), Some("Left"));
    assert_eq!(input[2].modifiers, Some(2));
    assert_eq!(input[3].scroll_y, Some(-3.0));
    assert_eq!(input[3].scroll_x, Some(0.5));
    assert_eq!(input[3].scroll_precise, Some(true));
    assert_eq!(input[4].text.as_deref(), Some("é€"));

    // The snapshot sets shift and control for a key whose modifier keys this game never saw. The
    // key without a snapshot does not.
    let mut state = InputState::default();
    apply_bridge_events_to_input_state(&mut state, &input[..1]);
    assert!(state.down(Key::A) && state.modifiers.shift && state.modifiers.control);
    let mut state = InputState::default();
    apply_bridge_events_to_input_state(&mut state, &input[1..2]);
    assert!(state.down(Key::B) && !state.modifiers.shift);

    client.disconnect();
    peer.finish(&[
        "hello-type",
        "hello-version",
        "hello-scene",
        "hello-size",
        "hello-process",
        "hello-hdr",
        "state-fields",
        "pong-id",
        "max-frame-size",
        "max-frame-answered",
        "big-log",
        "agent-echo",
        "agent-echo-same-as-csharp-dispatch",
        "agent-describe",
        "agent-describe-same-as-csharp-dispatch",
        "agent-unknown-command",
        "agent-stale-generation",
        "agent-add",
        "agent-add-same-as-csharp-dispatch",
        "agent-missing-generation",
        "agent-invalid-input",
        "ring-1-notice",
        "ring-1-header",
        "ring-1-read-slot",
        "ring-1-pixels",
        "ring-1-latest",
        "ring-1-released",
        "ring-2-notice",
        "ring-2-header",
        "ring-2-read-slot",
        "ring-2-pixels",
        "ring-2-latest",
        "ring-new-generation-on-resize",
        "peer-saw-close",
    ]);
}

#[test]
#[ignore = "needs the C# reference peer, run scripts/verify-bridge.ps1"]
fn session_against_a_synchronous_csharp_server() {
    session_scenario(Mode::Sync);
}

#[test]
#[ignore = "needs the C# reference peer, run scripts/verify-bridge.ps1"]
fn session_against_an_asynchronous_csharp_server() {
    session_scenario(Mode::Async);
}

/* ---- reconnect ---- */

fn reconnect_scenario(mode: Mode) {
    let pipe = unique_name(&format!("reconnect-{}", mode.word()));
    let mut peer = Peer::start("reconnect", mode, &pipe);
    let mut client = client(&pipe);
    let link = client.connect().expect("connects to the first editor");
    let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
    session.send_hello(&hello()).unwrap();
    dispatch_until_accepted(&mut session);
    assert_eq!(session.size().0, 80);
    // The peer pings once, then closes. The game sees the end.
    dispatch_until_disconnected(&mut session, "the first editor to close");
    assert!(!session.is_connected());

    client
        .reconnect(&mut session, &hello())
        .expect("a new editor on the same name");
    assert_eq!(client.connections(), 2);
    dispatch_until_accepted(&mut session);
    assert_eq!(session.size(), (96, 48, 1.5), "the second editor's size");
    // The second peer pings and waits for the game to close
    peer.wait_line("PEER OK second-pong", LIMIT);
    client.disconnect();
    peer.finish(&[
        "first-hello-type",
        "first-hello-scene",
        "first-pong",
        "second-hello-type",
        "second-hello-scene",
        "second-hello-size",
        "second-pong",
        "second-closed-by-game",
    ]);
}

#[test]
#[ignore = "needs the C# reference peer, run scripts/verify-bridge.ps1"]
fn reconnect_to_a_new_synchronous_csharp_server() {
    reconnect_scenario(Mode::Sync);
}

#[test]
#[ignore = "needs the C# reference peer, run scripts/verify-bridge.ps1"]
fn reconnect_to_a_new_asynchronous_csharp_server() {
    reconnect_scenario(Mode::Async);
}

/* ---- bounds ---- */

fn bounds_scenario(mode: Mode) {
    let pipe = unique_name(&format!("bounds-{}", mode.word()));
    let mut peer = Peer::start("bounds", mode, &pipe);
    let mut client = client(&pipe);
    let cases = [
        "over-the-maximum",
        "length-zero",
        "not-an-object",
        "not-json",
        "huge-length",
    ];
    for name in cases {
        let link = client.connect().expect("connects");
        let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
        session.send_hello(&hello()).unwrap();
        dispatch_until_accepted(&mut session);
        // The peer sends what a game must refuse. The game ends the connection by itself, and the
        // peer, not this test, is the one to say it saw the pipe close.
        dispatch_until_disconnected(&mut session, name);
        peer.wait_line(&format!("PEER OK {name}-closed-by-game"), LIMIT);
        client.disconnect();
    }
    // A frame the peer cut short and then closed on: the game sees the end and does not wait
    let link = client.connect().expect("connects");
    let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
    session.send_hello(&hello()).unwrap();
    dispatch_until_accepted(&mut session);
    dispatch_until_disconnected(&mut session, "the cut frame");
    client.disconnect();
    let mut expected: Vec<String> = Vec::new();
    for name in cases {
        expected.push(format!("{name}-hello-type"));
        expected.push(format!("{name}-closed-by-game"));
    }
    expected.push("cut-hello-type".into());
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    peer.finish(&expected);
}

#[test]
#[ignore = "needs the C# reference peer, run scripts/verify-bridge.ps1"]
fn bounds_against_a_synchronous_csharp_server() {
    bounds_scenario(Mode::Sync);
}

#[test]
#[ignore = "needs the C# reference peer, run scripts/verify-bridge.ps1"]
fn bounds_against_an_asynchronous_csharp_server() {
    bounds_scenario(Mode::Async);
}

/* ---- stall: the editor stops reading while the game has output ---- */

fn stall_scenario(mode: Mode) {
    let pipe = unique_name(&format!("stall-{}", mode.word()));
    let mut peer = Peer::start("stall", mode, &pipe);
    let connection = {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            match connect_named_pipe(&pipe) {
                Ok(c) => break c,
                Err(e) if Instant::now() < end => {
                    let _ = e;
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("the peer's pipe did not open: {e}"),
            }
        }
    };
    let (link, mut pump) = spawn_pump(connection).expect("the threads start");
    let mut session = Bridge2DSession::new(link, 64, 32).unwrap();
    session.send_hello(&hello()).unwrap();
    dispatch_until_accepted(&mut session);
    peer.wait_line("PEER INFO not-reading", LIMIT);

    // Output the peer does not read: 256 KiB logs, until the pipe and the queues are full
    let chunk = "S".repeat(256 * 1024);
    let mut queued = 0;
    for _ in 0..40 {
        if session.send_log(LogLevel::Info, chunk.clone()).is_ok() {
            queued += 1;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(queued > 0);
    thread::sleep(Duration::from_millis(300));

    // The game ends while a write is stuck. It must not wait for the editor.
    let started = Instant::now();
    pump.shutdown();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shutdown took {:?} with the editor not reading",
        started.elapsed()
    );
    assert!(!pump.reader_running());
    drop(session);

    // The editor reads again. What was written is read to the end, and the pipe closes at the next
    // connect (which lets go of a pipe whose write has finished) at the latest.
    peer.say("resume");
    let end = Instant::now() + LIMIT;
    let found = loop {
        let absent = connect_named_pipe(&unique_name("absent"));
        assert!(absent.is_err());
        if let Ok(line) = peer.lines.recv_timeout(Duration::from_millis(20)) {
            let hit = line.contains("PEER OK stall-pipe-closed-after-reading");
            peer.seen.push(line);
            if hit {
                break true;
            }
        }
        if Instant::now() > end {
            break false;
        }
    };
    assert!(
        found,
        "the editor never saw the pipe close. Seen:\n{}",
        peer.seen.join("\n")
    );
    peer.finish(&[
        "stall-hello-type",
        "stall-resume-signal",
        "stall-pipe-closed-after-reading",
        "stall-some-output-arrived",
    ]);
}

#[test]
#[ignore = "needs the C# reference peer, run scripts/verify-bridge.ps1"]
fn a_stalled_editor_does_not_hold_the_game_back_synchronous() {
    stall_scenario(Mode::Sync);
}

#[test]
#[ignore = "needs the C# reference peer, run scripts/verify-bridge.ps1"]
fn a_stalled_editor_does_not_hold_the_game_back_asynchronous() {
    stall_scenario(Mode::Async);
}
