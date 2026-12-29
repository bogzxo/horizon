use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use serde_json::Value;

use crate::frame_ring::{FrameRing, FrameSlot};
use crate::game_agent::{self, GameAgent, GameAgentTarget};
use crate::input::InputEvent;
use crate::protocol::{
    BridgeControlAction, BridgeMessage, BridgeMessageError, FRAME_HEADER_LEN, FrameReady, HelloAck,
    HelloMessage, MAX_FRAME_BYTES, Metrics, PROTOCOL_VERSION, ReloadResult, StateMessage,
    decode_frame, editor_word, encode_frame,
};
use crate::snapshot::ProfilerSnapshot;

/// Frame notices waiting to be read by the peer before newer ones are held back
/// (`MAX_PENDING_FRAME_NOTIFICATIONS`).
pub const MAX_PENDING_FRAME_NOTIFICATIONS: usize = 4;
/// Log messages waiting to be read before more are dropped (`MAX_PENDING_LOGS`).
pub const MAX_PENDING_LOGS: usize = 1024;

/// What a frame on a link is, for the limits on frame notices and logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    FrameReady,
    Log,
    Other,
}

fn kind_of(message: &Value) -> Kind {
    match message.get("type").and_then(Value::as_str) {
        Some("frame_ready") => Kind::FrameReady,
        Some("log") => Kind::Log,
        _ => Kind::Other,
    }
}

#[derive(Debug, Default)]
struct LinkState {
    incoming: VecDeque<u8>,
    /// What each whole frame in `incoming` is, for the frames sent with `send_json`.
    kinds: VecDeque<Kind>,
    closed: bool,
}

/// Called when something arrives at an end of a [`MemoryLink`] or the link closes
/// ([`MemoryLink::set_waker`]).
pub type LinkWaker = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Channel {
    state: Mutex<LinkState>,
    ready: Condvar,
    /// Who to tell when this channel gets bytes or closes. Never held while it is called.
    waker: Mutex<Option<LinkWaker>>,
}

impl fmt::Debug for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel")
            .field("state", &self.state)
            .field(
                "waker",
                &self
                    .waker
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_some(),
            )
            .finish()
    }
}

impl Channel {
    fn lock(&self) -> MutexGuard<'_, LinkState> {
        // Nothing here can be left half done by a panic, the queue is only pushed and drained
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Closes the channel. The waker is called the first time only, outside every lock.
    fn close(&self) {
        let first = !std::mem::replace(&mut self.lock().closed, true);
        self.ready.notify_all();
        if first {
            self.wake();
        }
    }

    /// Calls the waker, if there is one, with no lock held: it may read, send, close or
    /// replace itself.
    fn wake(&self) {
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(waker) = waker {
            waker();
        }
    }
}

/// How many whole frames are in the bytes of a queue.
fn count_frames(queue: &VecDeque<u8>) -> usize {
    let mut frames = 0;
    let mut at = 0;
    while at + FRAME_HEADER_LEN <= queue.len() {
        let len =
            u32::from_le_bytes([queue[at], queue[at + 1], queue[at + 2], queue[at + 3]]) as usize;
        if len == 0 || len > MAX_FRAME_BYTES || at + FRAME_HEADER_LEN + len > queue.len() {
            break;
        }
        frames += 1;
        at += FRAME_HEADER_LEN + len;
    }
    frames
}

/// In-memory duplex endpoint for simulated host/game connections (WASM-safe, no sockets).
#[derive(Debug, Clone)]
pub struct MemoryLink {
    inbox: Arc<Channel>,
    outbox: Arc<Channel>,
}

impl MemoryLink {
    pub fn pair() -> (Self, Self) {
        let a = Arc::new(Channel::default());
        let b = Arc::new(Channel::default());
        (
            Self {
                inbox: a.clone(),
                outbox: b.clone(),
            },
            Self {
                inbox: b,
                outbox: a,
            },
        )
    }
    pub fn close(&self) {
        self.inbox.close();
        self.outbox.close();
    }

    /// Sets what is called when something is sent to this end or the link closes (by either
    /// end), or removes it with `None`. A game loop that sleeps until there is work uses it to
    /// be woken.
    ///
    /// - It is called on the thread that sent or closed, with no lock of the link held, so it
    ///   may read, send, close or call `set_waker` itself. It should be quick and not block.
    ///   A sender that is woken by it and sends back can wake itself again, that is for the
    ///   caller to bound.
    /// - Bytes that are already waiting, or a link that is already closed, call it once at
    ///   once, so setting it after the work arrived loses nothing.
    /// - Setting a waker replaces the old one. The old one is not called by anything that
    ///   happens afterwards, but a wake that began before the replacement may still end in it.
    /// - It belongs to this end of the link, all clones of this end share it. The other end has
    ///   its own.
    pub fn set_waker(&self, waker: Option<LinkWaker>) {
        let installed = waker.is_some();
        *self
            .inbox
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = waker;
        if !installed {
            return;
        }
        // After the waker is in place: what arrived before is seen here, what arrives from now
        // on sees the waker
        let pending = {
            let state = self.inbox.lock();
            !state.incoming.is_empty() || state.closed
        };
        if pending {
            self.inbox.wake();
        }
    }
    pub fn is_closed(&self) -> bool {
        self.inbox.lock().closed || self.outbox.lock().closed
    }
    /// Whether the link is closed and everything sent to this end has been read.
    pub fn is_finished(&self) -> bool {
        let inbox = self.inbox.lock();
        inbox.closed && inbox.incoming.is_empty()
    }
    pub fn send_json(&mut self, message: &Value) -> Result<(), BridgeMessageError> {
        let frame = encode_frame(message)?;
        {
            let mut state = self.outbox.lock();
            if state.closed {
                return Err(BridgeMessageError::Io(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "memory link closed",
                )));
            }
            state.incoming.extend(frame);
            state.kinds.push_back(kind_of(message));
        }
        self.outbox.ready.notify_one();
        self.outbox.wake();
        Ok(())
    }
    pub fn send(&mut self, message: &BridgeMessage) -> Result<(), BridgeMessageError> {
        self.send_json(&message.to_json())
    }
    /// Less than a whole frame is waiting. On an open link more will come. On a closed one
    /// the end of the stream came inside a frame: the bytes are let go of and it is an
    /// `UnexpectedEof`, as `ReadExactAsync` throws it in C#. Nothing waiting is no error.
    fn incomplete(state: &mut LinkState) -> Result<Option<Value>, BridgeMessageError> {
        if state.closed && !state.incoming.is_empty() {
            state.incoming.clear();
            state.kinds.clear();
            return Err(BridgeMessageError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "memory link closed inside a frame",
            )));
        }
        Ok(None)
    }
    pub fn try_read_json(&mut self) -> Result<Option<Value>, BridgeMessageError> {
        let mut state = self.inbox.lock();
        if state.incoming.len() < FRAME_HEADER_LEN {
            return Self::incomplete(&mut state);
        }
        let len = u32::from_le_bytes([
            state.incoming[0],
            state.incoming[1],
            state.incoming[2],
            state.incoming[3],
        ]) as usize;
        if len == 0 || len > MAX_FRAME_BYTES {
            // Nothing after a length like this can be told from a frame, the stream is lost
            // (`ReadFrameAsync` throws and the connection ends)
            state.incoming.clear();
            state.kinds.clear();
            drop(state);
            self.close();
            return Err(BridgeMessageError::InvalidFrameLength(len));
        }
        let total = FRAME_HEADER_LEN + len;
        if state.incoming.len() < total {
            return Self::incomplete(&mut state);
        }
        let bytes: Vec<u8> = state.incoming.drain(..total).collect();
        state.kinds.pop_front();
        drop(state);
        decode_frame(&bytes).map(Some)
    }
    pub fn try_read_message(&mut self) -> Result<Option<BridgeMessage>, BridgeMessageError> {
        match self.try_read_json()? {
            Some(v) => Ok(Some(BridgeMessage::from_json(&v)?)),
            None => Ok(None),
        }
    }
    /// How many whole frames this end sent that the other end has not read yet.
    pub fn pending_outbound(&self) -> usize {
        count_frames(&self.outbox.lock().incoming)
    }
    /// How many of those are frame notices.
    pub fn pending_frame_notices(&self) -> usize {
        self.outbox
            .lock()
            .kinds
            .iter()
            .filter(|k| **k == Kind::FrameReady)
            .count()
    }
    /// How many of those are logs.
    pub fn pending_logs(&self) -> usize {
        self.outbox
            .lock()
            .kinds
            .iter()
            .filter(|k| **k == Kind::Log)
            .count()
    }
    /// Waits until something can be read from this end or the link is closed, for at most
    /// `timeout`. Returns whether there is something to see.
    pub fn wait_readable(&self, timeout: Duration) -> bool {
        let guard = self.inbox.lock();
        if !guard.incoming.is_empty() || guard.closed {
            return true;
        }
        let (guard, _) = self
            .inbox
            .ready
            .wait_timeout_while(guard, timeout, |s| s.incoming.is_empty() && !s.closed)
            .unwrap_or_else(PoisonError::into_inner);
        !guard.incoming.is_empty() || guard.closed
    }
}

impl Read for MemoryLink {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut state = self.inbox.lock();
        if state.incoming.is_empty() {
            return if state.closed {
                Ok(0)
            } else {
                Err(io::Error::new(io::ErrorKind::WouldBlock, "no data"))
            };
        }
        let n = buf.len().min(state.incoming.len());
        for (i, b) in state.incoming.drain(..n).enumerate() {
            buf[i] = b;
        }
        if state.incoming.is_empty() {
            // Bytes read this way are not frames the kinds can follow
            state.kinds.clear();
        }
        Ok(n)
    }
}
impl Write for MemoryLink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        {
            let mut state = self.outbox.lock();
            if state.closed {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "memory link closed",
                ));
            }
            state.incoming.extend(buf);
        }
        self.outbox.ready.notify_one();
        self.outbox.wake();
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueBounds {
    pub max_outbound_frames: usize,
    pub max_pending_input_events: usize,
}
impl Default for QueueBounds {
    fn default() -> Self {
        Self {
            max_outbound_frames: 256,
            max_pending_input_events: 1024,
        }
    }
}

#[derive(Debug)]
pub enum BridgeHostError {
    Protocol(BridgeMessageError),
    QueueFull(&'static str),
    InvalidSize,
    Disconnected,
    Cancelled,
}
impl fmt::Display for BridgeHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protocol(e) => write!(f, "{e}"),
            Self::QueueFull(name) => write!(f, "{name} queue is full"),
            Self::InvalidSize => write!(f, "invalid frame/viewport size"),
            Self::Disconnected => write!(f, "bridge disconnected"),
            Self::Cancelled => write!(f, "bridge canceled"),
        }
    }
}
impl std::error::Error for BridgeHostError {}
impl From<BridgeMessageError> for BridgeHostError {
    fn from(value: BridgeMessageError) -> Self {
        Self::Protocol(value)
    }
}

#[derive(Debug, Clone, Default)]
pub struct HostStateSnapshot {
    pub scene_name: String,
    pub paused: bool,
    pub time_scale: f32,
    pub muted: bool,
    pub generation: i64,
}

/// Callbacks for integrating a real 2D engine host (no 3D/Vulkan/Hex).
pub struct BridgeHostAdapter {
    pub on_control: Box<dyn FnMut(BridgeControlAction, Option<Value>) -> HostStateSnapshot + Send>,
    pub on_capture_snapshot: Box<dyn FnMut() -> Value + Send>,
    pub on_restore_snapshot: Box<dyn FnMut(Value) -> Result<i32, String> + Send>,
    pub on_reload: Box<dyn FnMut(String) -> ReloadResult + Send>,
    pub on_profiler: Box<dyn FnMut() -> ProfilerSnapshot + Send>,
}
impl Default for BridgeHostAdapter {
    fn default() -> Self {
        Self {
            on_control: Box::new(|_, _| HostStateSnapshot::default()),
            on_capture_snapshot: Box::new(|| Value::Null),
            on_restore_snapshot: Box::new(|_| Ok(0)),
            on_reload: Box::new(|path| ReloadResult {
                paths: vec![path],
                kind: "content".into(),
                ok: false,
                reloaded_count: 0,
                error: Some("no reload handler".into()),
                diagnostics: None,
                request_id: None,
            }),
            on_profiler: Box::new(|| ProfilerSnapshot {
                fps: 0.0,
                frame_time_ms: 0.0,
                gpu_frame_ms: None,
                cpu_frame_ms: None,
                draw_calls: None,
                triangles: None,
                gpu_passes: None,
            }),
        }
    }
}

/// How the pixels of a frame reach the tool that asked for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FrameTransport {
    /// The pixels stay in this process, in [`Bridge2DSession::frame_ring`] and the frame
    /// callback, and `frame_ready` says `"cpu"`. For a game that is its own host (a browser,
    /// a test, an editor panel). The C# preview host reads only shared memory.
    #[default]
    InProcess,
    /// The pixels go into a ring file another process opens (`PreviewFrameRingWriter`),
    /// and `frame_ready` says `"shared_memory"` with the file's path in `mappingName`, as the
    /// C# agent's does. Not available in a browser.
    SharedMemory,
}

/// 2D bridge session: handshake/state, frame publication, dispatch, queue bounds.
pub struct Bridge2DSession {
    link: MemoryLink,
    bounds: QueueBounds,
    pending_input: VecDeque<InputEvent>,
    focused: bool,
    width: u32,
    height: u32,
    scale: f32,
    frame_ring: FrameRing,
    generation: i64,
    adapter: BridgeHostAdapter,
    frame_callback: Option<Box<dyn FnMut(FrameReady, Vec<u8>) + Send>>,
    cancel: Arc<AtomicBool>,
    handshake: Option<HelloAck>,
    pongs: u64,
    deferred_frame: Option<FrameReady>,
    dropped_logs: u64,
    pending_error: Option<BridgeMessageError>,
    transport: FrameTransport,
    #[cfg(not(target_arch = "wasm32"))]
    shared: Option<crate::shared_ring::SharedFrameRingWriter>,
    game_agent: Option<Box<dyn GameAgent + Send>>,
    scene_name: String,
    scene_generation: Option<i64>,
    paused: bool,
    unix_clock: Option<fn() -> i64>,
    stop_requested: bool,
    last_state: Option<StateMessage>,
    reported_scene: Option<SceneReport>,
}

/// What the tool was last told about the scene (`ReportedScene` in `HorizonBridgeAgent`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SceneReport {
    name: String,
    generation: Option<i64>,
    command_count: Option<i32>,
}

impl Bridge2DSession {
    pub fn new(link: MemoryLink, width: u32, height: u32) -> Result<Self, BridgeHostError> {
        let frame_ring = FrameRing::new(width.max(1), height.max(1))
            .map_err(|_| BridgeHostError::InvalidSize)?;
        Ok(Self {
            link,
            bounds: QueueBounds::default(),
            pending_input: VecDeque::new(),
            focused: true,
            width,
            height,
            scale: 1.0,
            frame_ring,
            generation: 1,
            adapter: BridgeHostAdapter::default(),
            frame_callback: None,
            cancel: Arc::new(AtomicBool::new(false)),
            handshake: None,
            pongs: 0,
            deferred_frame: None,
            dropped_logs: 0,
            pending_error: None,
            transport: FrameTransport::InProcess,
            #[cfg(not(target_arch = "wasm32"))]
            shared: None,
            game_agent: None,
            scene_name: String::new(),
            scene_generation: None,
            paused: false,
            unix_clock: None,
            stop_requested: false,
            last_state: None,
            reported_scene: None,
        })
    }
    pub fn set_adapter(&mut self, adapter: BridgeHostAdapter) {
        self.adapter = adapter;
    }
    /// Sets what answers a reload request, the closure form of [`BridgeHostAdapter::on_reload`].
    pub fn set_reload_handler<F>(&mut self, handler: F)
    where
        F: FnMut(String) -> ReloadResult + Send + 'static,
    {
        self.adapter.on_reload = Box::new(handler);
    }
    pub fn set_frame_callback<F>(&mut self, cb: F)
    where
        F: FnMut(FrameReady, Vec<u8>) + Send + 'static,
    {
        self.frame_callback = Some(Box::new(cb));
    }
    pub fn cancellation_token(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn set_bounds(&mut self, bounds: QueueBounds) {
        self.bounds = bounds;
    }
    pub fn bounds(&self) -> QueueBounds {
        self.bounds
    }
    pub fn focused(&self) -> bool {
        self.focused
    }
    pub fn size(&self) -> (u32, u32, f32) {
        (self.width, self.height, self.scale)
    }
    pub fn frame_ring(&self) -> &FrameRing {
        &self.frame_ring
    }
    pub fn pending_input(&self) -> &VecDeque<InputEvent> {
        &self.pending_input
    }
    /// Kept for callers written when the session counted what it sent itself. The count is
    /// now the number of frames the peer has not read yet, which it reads for itself.
    pub fn mark_outbound_drained(&mut self) {}
    pub fn generation(&self) -> i64 {
        self.generation
    }

    /// What the tool answered to the hello, `None` until it does.
    pub fn handshake(&self) -> Option<&HelloAck> {
        self.handshake.as_ref()
    }
    /// Whether the tool took the hello. `false` before it answers and when it refused.
    pub fn is_handshake_accepted(&self) -> bool {
        self.handshake.as_ref().is_some_and(|ack| ack.accepted)
    }
    /// How many `pong` messages the tool has sent (`LastPongTimestamp` has no clock to read
    /// in a browser, a count tells a heartbeat is alive just as well).
    pub fn pongs(&self) -> u64 {
        self.pongs
    }
    /// How many log messages were dropped because the tool was not reading them.
    pub fn dropped_logs(&self) -> u64 {
        self.dropped_logs
    }
    /// Whether the link is still open.
    pub fn is_connected(&self) -> bool {
        !self.link.is_closed()
    }

    /// Offers the scene's commands to the editor's `game_agent` requests (`IGameAgent`). A
    /// request is answered by [`dispatch`](Self::dispatch). Without an agent `describe`
    /// lists no commands and every other command is unknown.
    pub fn set_game_agent(&mut self, agent: Box<dyn GameAgent + Send>) {
        self.game_agent = Some(agent);
    }
    pub fn clear_game_agent(&mut self) {
        self.game_agent = None;
    }
    pub fn has_game_agent(&self) -> bool {
        self.game_agent.is_some()
    }
    /// Names the active scene and its generation for `game_agent` requests. `send_state` sets
    /// them too, from the state it sends. A new generation makes the requests that name the
    /// old one stale.
    pub fn set_scene(&mut self, name: impl Into<String>, generation: Option<i64>) {
        self.scene_name = name.into();
        self.scene_generation = generation;
    }
    pub fn scene_generation(&self) -> Option<i64> {
        self.scene_generation
    }
    /// Whether the game is paused, as `send_state` and a `control` answer last said. A paused
    /// game refuses the commands that change the scene.
    pub fn paused(&self) -> bool {
        self.paused
    }
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }
    /// Gives the clock `game_agent` expiry is read from (Unix milliseconds), for a host where
    /// the system clock is not there to read (a browser). Without one, such a host does not
    /// check expiry.
    pub fn set_unix_clock(&mut self, clock: fn() -> i64) {
        self.unix_clock = Some(clock);
    }
    /// Whether the tool asked the game to stop: a refused `hello_ack` (`RequestStop`) or a
    /// `control` with `stop`. The game decides what to do. Cleared by [`reconnect`](Self::reconnect).
    pub fn stop_requested(&self) -> bool {
        self.stop_requested
    }

    /// The scene as the game knows it now. The command count is only known with a generation, and
    /// only when the scene has an agent: a host that sets none reports no count, as
    /// `AgentCommandCount` is null in `HorizonBridgeAgent.cs` (`SendState`). A count of 0 for a
    /// scene without an agent would differ from the `state` such a host sends, and the next frame
    /// would send `state` again, and again.
    fn scene_report(&self) -> SceneReport {
        SceneReport {
            name: self.scene_name.clone(),
            generation: self.scene_generation,
            command_count: self.scene_generation.and_then(|_| {
                self.game_agent
                    .as_ref()
                    .map(|a| i32::try_from(a.commands().len()).unwrap_or(i32::MAX))
            }),
        }
    }

    /// Sends `state` again when the scene's name, generation or command count is not what
    /// the tool was told (`PublishFrameTimingAndScene`), so an editor that follows scene
    /// changes does not have to ask. Nothing is sent before the first `send_state`.
    fn report_scene_change(&mut self) {
        let Some(last) = self.last_state.clone() else {
            return;
        };
        let now = self.scene_report();
        if self.reported_scene.as_ref() == Some(&now) {
            return;
        }
        let state = StateMessage {
            scene_name: now.name,
            scene_generation: now.generation,
            agent_command_count: now.command_count,
            ..last
        };
        // A full queue is tried again with the next frame
        let _ = self.send_state(state);
    }

    fn now_unix_ms(&self) -> Option<i64> {
        if let Some(clock) = self.unix_clock {
            return Some(clock());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::time::{SystemTime, UNIX_EPOCH};
            return SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_millis()).ok());
        }
        #[cfg(target_arch = "wasm32")]
        None
    }

    fn run_game_agent(&mut self, request: &Value, request_id: i64) -> Value {
        let now_unix_ms = self.now_unix_ms();
        let target = GameAgentTarget {
            scene_name: &self.scene_name,
            generation: self.scene_generation,
            paused: self.paused,
            now_unix_ms,
        };
        let agent = self
            .game_agent
            .as_mut()
            .map(|a| a.as_mut() as &mut dyn GameAgent);
        let reply = game_agent::dispatch(agent, &target, request, request_id);
        if encode_frame(&reply).is_err() {
            // An answer the wire cannot carry would end the connection, say so instead
            return game_agent::failure_reply(
                &target,
                request_id,
                game_agent::error_codes::HANDLER_ERROR,
                "The command result is too large to send.",
            );
        }
        reply
    }

    pub fn send(&mut self, message: &BridgeMessage) -> Result<(), BridgeHostError> {
        if self.is_cancelled() {
            return Err(BridgeHostError::Cancelled);
        }
        if self.link.is_closed() {
            return Err(BridgeHostError::Disconnected);
        }
        if self.link.pending_outbound() >= self.bounds.max_outbound_frames {
            return Err(BridgeHostError::QueueFull("outbound"));
        }
        self.link.send(message)?;
        Ok(())
    }
    /// Says hello, with the word of the editor that started this program if `hello` has none.
    pub fn send_hello(&mut self, hello: &HelloMessage) -> Result<(), BridgeHostError> {
        let mut hello = hello.clone();
        hello.word = hello.word.or_else(editor_word);
        self.send(&BridgeMessage::Hello(hello))
    }

    /// Puts the session on a new link after the old one ended, and says hello again. What
    /// belonged to the old connection is let go of: input that was waiting, the answer to
    /// the old hello, a frame notice that was held back. The frame ring, the size and the
    /// handlers stay, the game goes on. The tool is told the state again by the caller
    /// (`send_state`), as it is after a first connection.
    pub fn reconnect(
        &mut self,
        link: MemoryLink,
        hello: &HelloMessage,
    ) -> Result<(), BridgeHostError> {
        self.link.close();
        self.link = link;
        self.pending_input.clear();
        self.handshake = None;
        self.deferred_frame = None;
        self.pending_error = None;
        self.focused = true;
        self.stop_requested = false;
        // The new tool has been told nothing: the next frame (or `send_state`) says what the
        // scene is, as the agent's `state` follows its `hello`
        self.reported_scene = None;
        self.send_hello(hello)
    }

    /// Reads what the tool sent since the last call, in the order it was sent.
    ///
    /// A closed link is `Disconnected` once everything it held was read. A frame that cannot
    /// be read closes the link, as it ends the connection in C#. A message without a type is
    /// ignored.
    pub fn poll(&mut self) -> Result<Vec<BridgeMessage>, BridgeHostError> {
        if self.is_cancelled() {
            return Err(BridgeHostError::Cancelled);
        }
        if let Some(error) = self.pending_error.take() {
            return Err(BridgeHostError::Protocol(error));
        }
        self.flush_deferred_frame();
        let mut out = Vec::new();
        loop {
            match self.link.try_read_json() {
                Ok(Some(value)) => match BridgeMessage::from_json(&value) {
                    Ok(message) => {
                        self.apply_inbound(&message)?;
                        out.push(message);
                    }
                    Err(BridgeMessageError::MissingType) => {}
                    Err(error) => {
                        self.link.close();
                        self.pending_error = Some(error);
                        break;
                    }
                },
                Ok(None) => break,
                Err(BridgeMessageError::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    self.link.close();
                    break;
                }
                Err(error) => {
                    self.link.close();
                    self.pending_error = Some(error);
                    break;
                }
            }
        }
        if out.is_empty() {
            if let Some(error) = self.pending_error.take() {
                return Err(BridgeHostError::Protocol(error));
            }
            if self.link.is_finished() {
                return Err(BridgeHostError::Disconnected);
            }
        }
        Ok(out)
    }

    /// Dispatch inbound messages and produce protocol responses where applicable.
    pub fn dispatch(&mut self) -> Result<Vec<BridgeMessage>, BridgeHostError> {
        let messages = self.poll()?;
        let mut responses = Vec::new();
        for msg in &messages {
            match msg {
                BridgeMessage::Ping { id } => {
                    responses.push(BridgeMessage::Pong { id: *id });
                }
                BridgeMessage::Other(value)
                    if value.get("type").and_then(Value::as_str)
                        == Some(game_agent::REQUEST_TYPE) =>
                {
                    // Not answered without a number to answer to (`requestId is long`)
                    if let Some(id) = value
                        .as_object()
                        .and_then(|o| crate::protocol::get_i64(o, "requestId"))
                    {
                        let reply = self.run_game_agent(value, id);
                        responses.push(BridgeMessage::Other(reply));
                    }
                }
                BridgeMessage::Control { action, value } => {
                    if *action == BridgeControlAction::Stop {
                        self.stop_requested = true;
                    }
                    let state = (self.adapter.on_control)(*action, value.clone());
                    self.paused = state.paused;
                    responses.push(BridgeMessage::State(StateMessage {
                        paused: state.paused,
                        time_scale: state.time_scale,
                        scene_name: state.scene_name,
                        muted: state.muted,
                        scene_generation: Some(state.generation),
                        agent_command_count: None,
                    }));
                }
                BridgeMessage::GetMetrics { request_id, .. } => {
                    let snap = (self.adapter.on_profiler)();
                    responses.push(BridgeMessage::Metrics {
                        request_id: *request_id,
                        metrics: Metrics {
                            fps: snap.fps,
                            frame_time_ms: snap.frame_time_ms,
                            gpu_frame_ms: snap.gpu_frame_ms,
                            cpu_frame_ms: snap.cpu_frame_ms,
                            draw_calls: snap.draw_calls,
                            triangles: snap.triangles,
                            gpu_passes: snap.gpu_passes,
                            cells: None,
                        },
                    });
                }
                BridgeMessage::ReloadAsset { path, request_id } => {
                    let mut result = (self.adapter.on_reload)(path.clone());
                    result.paths = vec![path.clone()];
                    result.request_id = *request_id;
                    responses.push(BridgeMessage::ReloadResult(result));
                }
                BridgeMessage::CaptureStateSnapshot { request_id } => {
                    let snapshot = (self.adapter.on_capture_snapshot)();
                    responses.push(BridgeMessage::StateSnapshot {
                        request_id: *request_id,
                        snapshot,
                    });
                }
                BridgeMessage::RestoreStateSnapshot {
                    request_id,
                    snapshot,
                } => {
                    let (ok, restored_count, error) =
                        match (self.adapter.on_restore_snapshot)(snapshot.clone()) {
                            Ok(n) => (true, n, None),
                            Err(e) => (false, 0, Some(e)),
                        };
                    responses.push(BridgeMessage::StateRestored {
                        request_id: *request_id,
                        ok,
                        restored_count,
                        error,
                    });
                }
                _ => {}
            }
        }
        for r in &responses {
            self.send(r)?;
        }
        Ok(responses)
    }

    fn apply_inbound(&mut self, msg: &BridgeMessage) -> Result<(), BridgeHostError> {
        match msg {
            BridgeMessage::HelloAck(ack) => {
                if ack.accepted {
                    self.apply_size(ack.width, ack.height, ack.scale)?;
                } else {
                    self.stop_requested = true;
                }
                self.handshake = Some(ack.clone());
            }
            BridgeMessage::Pong { .. } => self.pongs += 1,
            BridgeMessage::Focus { focused } => self.focused = *focused,
            BridgeMessage::Resize {
                width,
                height,
                scale,
            } => self.apply_size(Some(*width), Some(*height), Some(*scale))?,
            BridgeMessage::Input { events } => {
                for ev in events {
                    if self.pending_input.len() >= self.bounds.max_pending_input_events {
                        return Err(BridgeHostError::QueueFull("input"));
                    }
                    self.pending_input.push_back(ev.clone());
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A size from the tool, taken only when both sides are positive (`if (w > 0 && h > 0)`
    /// in `HorizonBridgeAgent`): anything else leaves the size as it was.
    fn apply_size(
        &mut self,
        width: Option<i32>,
        height: Option<i32>,
        scale: Option<f32>,
    ) -> Result<(), BridgeHostError> {
        let (Some(w), Some(h)) = (width, height) else {
            return Ok(());
        };
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        let (w, h) = (w as u32, h as u32);
        if let Some(scale) = scale.filter(|s| s.is_finite() && *s > 0.0) {
            self.scale = scale;
        }
        self.width = w;
        self.height = h;
        if self
            .frame_ring
            .ensure_capacity(w, h)
            .map_err(|_| BridgeHostError::InvalidSize)?
        {
            self.generation += 1;
        }
        Ok(())
    }

    pub fn drain_input(&mut self) -> Vec<InputEvent> {
        self.pending_input.drain(..).collect()
    }

    /// Chooses how the pixels of a frame are delivered. [`FrameTransport::SharedMemory`]
    /// makes nothing until the first frame is published. It is refused in a browser.
    pub fn set_frame_transport(&mut self, transport: FrameTransport) -> io::Result<()> {
        match transport {
            FrameTransport::InProcess => {
                self.transport = transport;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.shared = None;
                }
                Ok(())
            }
            FrameTransport::SharedMemory => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if self.shared.is_none() {
                        self.shared = Some(crate::shared_ring::SharedFrameRingWriter::new(None));
                    }
                    self.transport = transport;
                    Ok(())
                }
                #[cfg(target_arch = "wasm32")]
                {
                    Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "shared memory frames aren't available in a browser",
                    ))
                }
            }
        }
    }

    pub fn frame_transport(&self) -> FrameTransport {
        self.transport
    }

    /// The path of the ring file the tool opens, once a frame was published with
    /// [`FrameTransport::SharedMemory`].
    pub fn shared_mapping_name(&self) -> Option<&str> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.shared
                .as_ref()
                .map(|s| s.mapping_name())
                .filter(|n| !n.is_empty())
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    /// Sends a held-back frame notice when the tool has read enough of the earlier ones.
    fn flush_deferred_frame(&mut self) {
        if self.deferred_frame.is_some()
            && self.link.pending_frame_notices() < MAX_PENDING_FRAME_NOTIFICATIONS
        {
            if let Some(ready) = self.deferred_frame.take() {
                if self.queue_frame_ready(ready).is_err() {
                    // The link is gone or full, poll reports the first, a full link is retried
                }
            }
        }
    }

    /// Sends a frame notice, or holds the newest one back while the tool is behind. Four
    /// are allowed to wait; a newer one replaces the held one, so the last frame is never lost
    /// (`TryEnqueueFrameNotification`).
    fn queue_frame_ready(&mut self, ready: FrameReady) -> Result<(), BridgeHostError> {
        if self.link.pending_frame_notices() >= MAX_PENDING_FRAME_NOTIFICATIONS {
            self.deferred_frame = Some(ready);
            return Ok(());
        }
        match self.send(&BridgeMessage::FrameReady(ready.clone())) {
            Err(BridgeHostError::QueueFull(_)) => {
                self.deferred_frame = Some(ready);
                Ok(())
            }
            other => other,
        }
    }

    pub fn publish_cpu_frame(
        &mut self,
        width: u32,
        height: u32,
        rgba_top_down: &[u8],
        timestamp_ticks: i64,
        frame_time_ms: f64,
        fps: f64,
    ) -> Result<FrameSlot, BridgeHostError> {
        if width == 0 || height == 0 {
            return Err(BridgeHostError::InvalidSize);
        }
        if self.is_cancelled() {
            return Err(BridgeHostError::Cancelled);
        }
        self.report_scene_change();
        let expected = width as usize * height as usize * 4;
        if rgba_top_down.len() < expected {
            return Err(BridgeHostError::InvalidSize);
        }
        let (slot, transport, mapping_name) =
            self.write_pixels(width, height, rgba_top_down, timestamp_ticks)?;
        self.generation = slot.generation;
        let ready = FrameReady {
            transport: transport.to_owned(),
            generation: slot.generation,
            mapping_name,
            slot: Some(slot.slot as i32),
            width: slot.width as i32,
            height: slot.height as i32,
            stride: Some(slot.stride as i32),
            seq: slot.sequence,
            frame_time_ms,
            fps,
        };
        self.queue_frame_ready(ready.clone())?;
        if let Some(cb) = &mut self.frame_callback {
            cb(ready, rgba_top_down[..expected].to_vec());
        }
        Ok(slot)
    }

    /// Writes the pixels where the transport keeps them. Returns the slot, what to call the
    /// transport on the wire, and the ring's name when it has one.
    fn write_pixels(
        &mut self,
        width: u32,
        height: u32,
        rgba_top_down: &[u8],
        timestamp_ticks: i64,
    ) -> Result<(FrameSlot, &'static str, Option<String>), BridgeHostError> {
        #[cfg(not(target_arch = "wasm32"))]
        if self.transport == FrameTransport::SharedMemory {
            if let Some(shared) = self.shared.as_mut() {
                let slot = shared
                    .write_frame(width, height, rgba_top_down, timestamp_ticks)
                    .map_err(|e| BridgeHostError::Protocol(BridgeMessageError::Io(e)))?;
                return Ok((
                    slot,
                    "shared_memory",
                    Some(shared.mapping_name().to_owned()),
                ));
            }
        }
        let slot = self
            .frame_ring
            .write_frame(width, height, rgba_top_down, timestamp_ticks)
            .map_err(|_| BridgeHostError::InvalidSize)?;
        Ok((slot, "cpu", None))
    }

    pub async fn publish_render_target(
        &mut self,
        gpu: &horizon_graphics::GraphicsDevice,
        target: &horizon_graphics::RenderTarget,
        timestamp_ticks: i64,
        frame_time_ms: f64,
        fps: f64,
    ) -> Result<FrameSlot, BridgeHostError> {
        let [width, height] = target.size();
        let pixels = target.read_rgba(gpu).await.map_err(|e| {
            BridgeHostError::Protocol(BridgeMessageError::Io(io::Error::new(
                io::ErrorKind::Other,
                e.to_string(),
            )))
        })?;
        self.publish_cpu_frame(width, height, &pixels, timestamp_ticks, frame_time_ms, fps)
    }

    pub fn send_state(&mut self, state: StateMessage) -> Result<(), BridgeHostError> {
        self.send(&BridgeMessage::State(state.clone()))?;
        self.paused = state.paused;
        self.scene_name.clone_from(&state.scene_name);
        self.scene_generation = state.scene_generation;
        self.reported_scene = Some(SceneReport {
            name: state.scene_name.clone(),
            generation: state.scene_generation,
            command_count: state.agent_command_count,
        });
        self.last_state = Some(state);
        Ok(())
    }
    /// Sends a log message, or drops it when [`MAX_PENDING_LOGS`] are waiting to be read.
    /// A dropped log is counted in [`dropped_logs`](Self::dropped_logs), it is not an error.
    pub fn send_log(
        &mut self,
        level: crate::protocol::LogLevel,
        message: impl Into<String>,
    ) -> Result<(), BridgeHostError> {
        if self.link.pending_logs() >= MAX_PENDING_LOGS {
            self.dropped_logs += 1;
            return Ok(());
        }
        self.send(&BridgeMessage::Log {
            level,
            message: message.into(),
        })
    }
    pub fn send_profiler(
        &mut self,
        request_id: Option<i64>,
        snapshot: ProfilerSnapshot,
    ) -> Result<(), BridgeHostError> {
        self.send(&BridgeMessage::Metrics {
            request_id,
            metrics: Metrics {
                fps: snapshot.fps,
                frame_time_ms: snapshot.frame_time_ms,
                gpu_frame_ms: snapshot.gpu_frame_ms,
                cpu_frame_ms: snapshot.cpu_frame_ms,
                draw_calls: snapshot.draw_calls,
                triangles: snapshot.triangles,
                gpu_passes: snapshot.gpu_passes,
                cells: None,
            },
        })
    }
    pub fn handle_reload(
        &mut self,
        path: String,
        request_id: Option<i64>,
    ) -> Result<ReloadResult, BridgeHostError> {
        let mut result = (self.adapter.on_reload)(path.clone());
        result.paths = vec![path];
        result.request_id = request_id;
        self.send(&BridgeMessage::ReloadResult(result.clone()))?;
        Ok(result)
    }
}

/// Simulated host side for in-process handshake/roundtrip tests.
pub struct SimulatedHost {
    link: MemoryLink,
}
impl SimulatedHost {
    pub fn new(link: MemoryLink) -> Self {
        Self { link }
    }
    pub fn send(&mut self, msg: &BridgeMessage) -> Result<(), BridgeHostError> {
        Ok(self.link.send(msg)?)
    }
    pub fn try_read(&mut self) -> Result<Option<BridgeMessage>, BridgeHostError> {
        Ok(self.link.try_read_message()?)
    }
    pub fn handshake(&mut self) -> Result<HelloMessage, BridgeHostError> {
        let msg = self.try_read()?.ok_or(BridgeHostError::Disconnected)?;
        let BridgeMessage::Hello(hello) = msg else {
            return Err(BridgeHostError::Protocol(BridgeMessageError::MissingType));
        };
        self.send(&BridgeMessage::HelloAck(HelloAck {
            protocol_version: PROTOCOL_VERSION,
            accepted: true,
            width: Some(hello.width),
            height: Some(hello.height),
            scale: Some(1.0),
            transport: Some("cpu".into()),
            hdr: Some(false),
        }))?;
        Ok(hello)
    }
}

#[cfg(feature = "native-transport")]
pub mod native {
    use super::*;
    use crate::transport::{BridgeConnection, tcp_connection};
    use std::net::{SocketAddr, TcpListener, TcpStream};

    /// Opt-in loopback-only TCP bridge server (local, framed). No listener is started until `bind_loopback` is called.
    pub struct LocalBridgeServer {
        listener: TcpListener,
    }
    impl LocalBridgeServer {
        pub fn bind_loopback(port: u16) -> io::Result<Self> {
            let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))?;
            Ok(Self { listener })
        }
        pub fn local_addr(&self) -> io::Result<SocketAddr> {
            self.listener.local_addr()
        }
        /// Accept one loopback connection. Caller explicitly opted in by calling this.
        pub fn accept(&self) -> io::Result<(BridgeConnection, SocketAddr)> {
            let (stream, addr) = self.listener.accept()?;
            Ok((tcp_connection(stream)?, addr))
        }
    }

    /// Connect to a loopback TCP bridge server (explicit opt-in).
    pub fn connect_loopback(addr: SocketAddr) -> io::Result<BridgeConnection> {
        if !addr.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the bridge only accepts connections from this computer",
            ));
        }
        tcp_connection(TcpStream::connect(addr)?)
    }
}
