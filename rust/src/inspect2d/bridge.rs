//! The engine's side of the editor bridge for a 2D game (`HorizonBridgeAgent`), so a tool
//! such as Hex can watch the game, drive it and look into its scene.
//!
//! It speaks the one bridge protocol of `horizon_bridge`, with the messages it has types
//! for and the debugger messages (`get_scene_tree`, `inspect_object`, `set_member`,
//! `set_entity_enabled`, `select_object`) in the JSON shapes of `SkylineBridgeService`,
//! carried as `BridgeMessage::Other`.
//!
//! Nothing here listens, connects or starts a thread by itself. The game builds an
//! [`EngineBridge2D`] when it wants one, from a link it already holds
//! ([`EngineBridge2D::with_link`]) or from an endpoint it names
//! ([`EngineBridge2D::connect`], [`EngineBridge2D::from_environment`], not in a browser).
//! Then it calls [`begin_frame`](EngineBridge2D::begin_frame) before it ticks the engine,
//! which answers what the tool asked for, and [`end_frame`](EngineBridge2D::end_frame)
//! after, which sends the frame and the numbers.
//!
//! Left out because they only exist with something the 2D engine here does not have:
//! the Vulkan external-memory and shared-memory pixel transports (frames go out on the CPU
//! transport, `frame_ready` with `"cpu"`, a host that asks for the others is told which is
//! used in `hello_ack` handling), the `GameAgent` commands of a Hex preview, the editor
//! camera, gizmo, picking, prefab and scene file messages (they belong to the editor and
//! the 3D engine), and sockets or threads in a browser (there only a link the page already
//! holds can be used).

use std::sync::{Arc, Mutex};

use glam::{Vec2, Vec3, Vec4};
#[cfg(not(target_arch = "wasm32"))]
use horizon_bridge::ENVIRONMENT_VARIABLE;
use horizon_bridge::json::{Map, Value as Json, json};
use horizon_bridge::{
    Bridge2DSession, BridgeControlAction, BridgeHostError, BridgeMessage, HelloMessage, LogLevel,
    MemoryLink, PROTOCOL_VERSION, ProfilerSnapshot, ReloadResult, StateMessage,
};
use horizon_core::Color;
use horizon_scene::World;

use crate::capture::{Capture, CaptureError};
use crate::engine::GameEngine;
use crate::inspect2d::descriptor::{MemberInfo, MemberSnapshot};
use crate::inspect2d::inspector::{Description, Inspector, Target, TargetKind};
use crate::inspect2d::value::{Number, Value, ValueKind, is_colour};

/// Most things the scene tree sent over holds, a frame is at most 4 MiB.
const MOST_NODES: usize = 20_000;
/// How deep the scene tree goes.
const MOST_DEPTH: usize = 128;
/// The pictures sent a second, at most.
const DEFAULT_FRAME_RATE: f32 = 30.0;

/// Reloads what lives at a path, in the way of the game (`ReloadAssetAsync`). The result
/// says what kind of asset it was and how many things were reloaded.
pub type ReloadHandler = Box<dyn FnMut(&str, &mut GameEngine) -> ReloadResult + Send>;
/// Takes what the game keeps beside the engine's own numbers (`CaptureStateSnapshot`).
pub type CaptureHandler = Box<dyn FnMut(&mut GameEngine) -> Json + Send>;
/// Puts a snapshot back and says how many things were restored (`RestoreStateSnapshot`).
pub type RestoreHandler = Box<dyn FnMut(&mut GameEngine, &Json) -> Result<i32, String> + Send>;

/// A reload that worked.
pub fn reloaded(kind: impl Into<String>, count: i32) -> ReloadResult {
    ReloadResult {
        path: String::new(),
        kind: kind.into(),
        ok: true,
        reloaded_count: count,
        error: None,
        diagnostics: None,
        request_id: None,
    }
}

/// A reload that did not.
pub fn reload_failed(kind: impl Into<String>, error: impl Into<String>) -> ReloadResult {
    ReloadResult {
        path: String::new(),
        kind: kind.into(),
        ok: false,
        reloaded_count: 0,
        error: Some(error.into()),
        diagnostics: None,
        request_id: None,
    }
}

/// What a frame of the bridge changed for the game to know of.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Activity {
    /// What the tool selected, for the scene tree and the inspector to follow.
    pub selected: Option<Target>,
    /// Whether something was written to the scene, so what shows it should read again.
    pub wrote: bool,
}

/// The bridge of one running 2D game.
pub struct EngineBridge2D {
    session: Bridge2DSession,
    scene_name: String,
    reload: Option<ReloadHandler>,
    capture_state: Option<CaptureHandler>,
    restore_state: Option<RestoreHandler>,
    clock: Option<Box<dyn Fn() -> i64 + Send>>,
    muted: bool,
    /// What the host and the tool agreed for the pictures, `None` until the tool answers.
    accepted: Option<bool>,
    /// Pixels read back from the window, waiting to be sent.
    shots: Arc<Mutex<Vec<Result<Capture, CaptureError>>>>,
    shot_asked: bool,
    shot_age: f32,
    frame_rate: f32,
    frames: bool,
    frame_ms: f64,
    complained: Option<String>,
    selected: Option<Target>,
    fault: Option<BridgeHostError>,
    /// The state is sent after the reply that changed it.
    pending_state: bool,
}

impl EngineBridge2D {
    /// A bridge over a link the game holds. The other end is the tool, or whatever carries
    /// the frames to it. Sends the `hello` of the game.
    pub fn with_link(
        link: MemoryLink,
        engine: &GameEngine,
        scene_name: impl Into<String>,
    ) -> Result<Self, BridgeHostError> {
        let [width, height] = engine.config.window.size;
        let mut session = Bridge2DSession::new(link, width.max(1), height.max(1))?;
        let scene_name = scene_name.into();
        session.send_hello(&HelloMessage {
            protocol_version: PROTOCOL_VERSION,
            pid: process_id(),
            process_name: engine.config.window.title.clone(),
            scene_name: scene_name.clone(),
            width: i32::try_from(width).unwrap_or(i32::MAX),
            height: i32::try_from(height).unwrap_or(i32::MAX),
            external_memory_kind: Some("none".to_owned()),
            hdr: Some(false),
            debugger: Some("horizon-2d".to_owned()),
        })?;
        Ok(Self {
            session,
            scene_name,
            reload: None,
            capture_state: None,
            restore_state: None,
            clock: default_clock(),
            muted: false,
            accepted: None,
            shots: Arc::default(),
            shot_asked: false,
            shot_age: f32::INFINITY,
            frame_rate: DEFAULT_FRAME_RATE,
            frames: true,
            frame_ms: 0.0,
            complained: None,
            selected: None,
            fault: None,
            pending_state: false,
        })
    }

    /// Connects to the endpoint the tool listens on (`pipe:name`, `unix:path` or
    /// `tcp:host:port`) and carries the link on two threads of its own.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn connect(
        endpoint: &str,
        engine: &GameEngine,
        scene_name: impl Into<String>,
    ) -> std::io::Result<Self> {
        let link = horizon_bridge::spawn_io_pump(horizon_bridge::connect_endpoint(endpoint)?)?;
        Self::with_link(link, engine, scene_name).map_err(|e| std::io::Error::other(e.to_string()))
    }

    /// Connects to the endpoint named in `HORIZON_EDITOR_BRIDGE`, if it is set, the way a
    /// game started by the editor is told where to find it. `Ok(None)` when it is not set.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_environment(
        engine: &GameEngine,
        scene_name: impl Into<String>,
    ) -> std::io::Result<Option<Self>> {
        match std::env::var(ENVIRONMENT_VARIABLE) {
            Ok(endpoint) if !endpoint.trim().is_empty() => {
                Self::connect(endpoint.trim(), engine, scene_name).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// What reloads an asset when the tool says one changed on disk.
    pub fn on_reload(
        &mut self,
        handler: impl FnMut(&str, &mut GameEngine) -> ReloadResult + Send + 'static,
    ) {
        self.reload = Some(Box::new(handler));
    }

    /// What the game adds to a state snapshot, and takes back from one. Without them a
    /// snapshot holds the engine's own state (paused, time scale, scene).
    pub fn on_state(
        &mut self,
        capture: impl FnMut(&mut GameEngine) -> Json + Send + 'static,
        restore: impl FnMut(&mut GameEngine, &Json) -> Result<i32, String> + Send + 'static,
    ) {
        self.capture_state = Some(Box::new(capture));
        self.restore_state = Some(Box::new(restore));
    }

    /// The time in milliseconds since 1970 that a synthetic input request is measured
    /// against. A browser has no clock this crate may use, give it one there.
    pub fn set_clock(&mut self, now_unix_ms: impl Fn() -> i64 + Send + 'static) {
        self.clock = Some(Box::new(now_unix_ms));
    }

    /// What the scene on screen is called to the tool.
    pub fn set_scene_name(&mut self, name: impl Into<String>) {
        self.scene_name = name.into();
    }

    /// The pictures sent a second, at most. Zero stops them.
    pub fn set_frame_rate(&mut self, per_second: f32) {
        self.frame_rate = per_second.max(0.0);
    }

    /// Stops or starts sending pictures; numbers and the scene still go.
    pub fn send_frames(&mut self, yes: bool) {
        self.frames = yes;
    }

    /// Whether the tool has asked for the game to be silent. The engine has no sound of its
    /// own to turn off, the game does it.
    pub fn muted(&self) -> bool {
        self.muted
    }

    /// Whether the tool has the game's window focused, as it last said.
    pub fn focused(&self) -> bool {
        self.session.focused()
    }

    /// Whether the tool took the hello, `None` while it has not answered.
    pub fn accepted(&self) -> Option<bool> {
        self.accepted
    }

    /// The session underneath, to send what has no method here.
    pub fn session(&mut self) -> &mut Bridge2DSession {
        &mut self.session
    }

    /// Tells the tool what the game selected in its own scene tree (`selection_changed`).
    pub fn select(&mut self, world: &World, inspector: &mut Inspector, target: Option<Target>) {
        if self.selected == target {
            return;
        }
        self.selected = target;
        let Some(target) = target else { return };
        let Some(description) = inspector.describe(world, target, &self.scene_name) else {
            return;
        };
        let id = inspector.handle(target);
        self.send(json!({
            "type": "selection_changed",
            "id": id,
            "name": description.name,
            "objectType": description.type_name,
            "kind": kind_name(target, description.kind),
        }));
    }

    /// Answers what the tool asked since the last call. Call it before the engine ticks.
    ///
    /// A disconnected tool is an error, drop the bridge then.
    pub fn begin_frame(
        &mut self,
        engine: &mut GameEngine,
        inspector: &mut Inspector,
    ) -> Result<Activity, BridgeHostError> {
        // The link is read from the other end all the time, what was sent has left
        self.session.mark_outbound_drained();
        let mut activity = Activity::default();
        let messages = self.session.poll()?;
        for message in messages {
            self.handle(message, engine, inspector, &mut activity);
        }
        for event in self.session.drain_input() {
            if let Some(event) = event.to_horizon() {
                // The tool's clock is not the game's, the event happens now
                engine.push_input(event.event);
            }
        }
        if let Some(world) = engine.scenes.world() {
            inspector.forget_gone(world);
        }
        match self.fault.take() {
            Some(fault) => Err(fault),
            None => Ok(activity),
        }
    }

    /// Sends the pictures that were read back and the numbers. Call it after the engine
    /// ticked, with the seconds the tick covered.
    pub fn end_frame(
        &mut self,
        engine: &mut GameEngine,
        elapsed: f32,
    ) -> Result<(), BridgeHostError> {
        if elapsed > 0.0 {
            let ms = f64::from(elapsed) * 1000.0;
            self.frame_ms = if self.frame_ms == 0.0 {
                ms
            } else {
                self.frame_ms * 0.9 + ms * 0.1
            };
        }
        self.shot_age += elapsed;

        let finished: Vec<_> = std::mem::take(&mut *lock(&self.shots));
        for shot in finished {
            self.shot_asked = false;
            match shot {
                Ok(capture) => {
                    self.complained = None;
                    let ticks = (engine.runtime * 1_000_000.0) as i64;
                    let fps = self.fps();
                    match self.session.publish_cpu_frame(
                        capture.width,
                        capture.height,
                        &capture.rgba,
                        ticks,
                        self.frame_ms,
                        fps,
                    ) {
                        Ok(_) => {}
                        Err(e @ (BridgeHostError::Disconnected | BridgeHostError::Cancelled)) => {
                            return Err(e);
                        }
                        // A full queue is a tool that is behind, the next picture is newer anyway
                        Err(BridgeHostError::QueueFull(_)) => {}
                        Err(e) => self.complain(format!("a frame could not be sent, {e}")),
                    }
                }
                Err(error) => self.complain(format!("the window could not be read back, {error}")),
            }
        }

        let due = self.frame_rate > 0.0 && self.shot_age >= 1.0 / self.frame_rate;
        if self.frames && !self.shot_asked && due {
            self.shot_asked = true;
            self.shot_age = 0.0;
            let shots = Arc::clone(&self.shots);
            engine
                .scenes
                .commands
                .capture_pixels(move |shot| lock(&shots).push(shot));
        }

        match self.fault.take() {
            Some(fault) => Err(fault),
            None => Ok(()),
        }
    }

    fn fps(&self) -> f64 {
        if self.frame_ms > 0.0 {
            1000.0 / self.frame_ms
        } else {
            0.0
        }
    }

    /// Says a problem once to the tool's log, not once a frame.
    fn complain(&mut self, message: String) {
        if self.complained.as_deref() == Some(message.as_str()) {
            return;
        }
        self.complained = Some(message.clone());
        if let Err(e) = self.session.send_log(LogLevel::Warn, message) {
            self.note(e);
        }
    }

    fn note(&mut self, error: BridgeHostError) {
        if matches!(error, BridgeHostError::QueueFull(_)) {
            return;
        }
        self.fault.get_or_insert(error);
    }

    fn send(&mut self, value: Json) {
        if let Err(e) = self.session.send(&BridgeMessage::Other(value)) {
            self.note(e);
        }
    }

    fn send_message(&mut self, message: &BridgeMessage) {
        if let Err(e) = self.session.send(message) {
            self.note(e);
        }
    }

    fn state(&self, engine: &GameEngine) -> StateMessage {
        StateMessage {
            paused: engine.scenes.paused,
            time_scale: engine.time_scale,
            scene_name: self.scene_name.clone(),
            muted: self.muted,
            scene_generation: Some(engine.scenes.generation as i64),
            agent_command_count: None,
        }
    }

    fn send_state(&mut self, engine: &GameEngine) {
        let state = self.state(engine);
        if let Err(e) = self.session.send_state(state) {
            self.note(e);
        }
    }

    fn handle(
        &mut self,
        message: BridgeMessage,
        engine: &mut GameEngine,
        inspector: &mut Inspector,
        activity: &mut Activity,
    ) {
        match message {
            BridgeMessage::HelloAck(ack) => {
                self.accepted = Some(ack.accepted);
                if !ack.accepted {
                    engine.exit();
                } else if let (Some(w), Some(h)) = (ack.width, ack.height) {
                    if w > 0 && h > 0 {
                        engine.resize([w as u32, h as u32], ack.scale.unwrap_or(1.0));
                    }
                }
            }
            BridgeMessage::Ping { id } => self.send_message(&BridgeMessage::Pong { id }),
            BridgeMessage::Resize {
                width,
                height,
                scale,
            } => {
                if width > 0 && height > 0 {
                    engine.resize([width as u32, height as u32], scale);
                }
            }
            BridgeMessage::Control { action, value } => {
                self.control(action, value.as_ref(), engine);
                self.send_state(engine);
            }
            BridgeMessage::GetMetrics {
                request_id,
                gpu_passes: _,
            } => {
                let snapshot = ProfilerSnapshot {
                    fps: self.fps(),
                    frame_time_ms: self.frame_ms,
                    gpu_frame_ms: None,
                    cpu_frame_ms: None,
                    draw_calls: None,
                    triangles: None,
                    gpu_passes: None,
                };
                if let Err(e) = self.session.send_profiler(request_id, snapshot) {
                    self.note(e);
                }
            }
            BridgeMessage::ReloadAsset { path, request_id } => {
                let mut result = match self.reload.as_mut() {
                    Some(handler) => handler(&path, engine),
                    None => reload_failed("content", "The game has no asset reload handler."),
                };
                result.path = path;
                result.request_id = request_id;
                self.send_message(&BridgeMessage::ReloadResult(result));
            }
            BridgeMessage::CaptureStateSnapshot { request_id } => {
                let snapshot = self.capture(engine);
                self.send_message(&BridgeMessage::StateSnapshot {
                    request_id,
                    snapshot,
                });
            }
            BridgeMessage::RestoreStateSnapshot {
                request_id,
                snapshot,
            } => {
                let (ok, restored_count, error) = match self.restore(engine, &snapshot) {
                    Ok(count) => (true, count, None),
                    Err(error) => (false, 0, Some(error)),
                };
                self.send_message(&BridgeMessage::StateRestored {
                    request_id,
                    ok,
                    restored_count,
                    error,
                });
            }
            BridgeMessage::SyntheticInput {
                request_id,
                expires_at_unix_ms,
                events,
            } => {
                let (consumed, error) = self.synthetic(engine, expires_at_unix_ms, &events);
                self.send_message(&BridgeMessage::SyntheticInputResult {
                    request_id,
                    ok: error.is_none(),
                    consumed_count: consumed,
                    error,
                });
            }
            BridgeMessage::Other(value) => self.debugger(&value, engine, inspector, activity),
            // The session took the focus, the size and the input, the rest is not for the game
            _ => {}
        }
    }

    fn control(
        &mut self,
        action: BridgeControlAction,
        value: Option<&Json>,
        engine: &mut GameEngine,
    ) {
        match action {
            BridgeControlAction::Pause => engine.scenes.paused = true,
            BridgeControlAction::Resume => engine.scenes.paused = false,
            BridgeControlAction::Step => engine.scenes.step(),
            BridgeControlAction::TimeScale => {
                if let Some(scale) = value.and_then(Json::as_f64) {
                    if scale.is_finite() {
                        engine.time_scale = scale.max(0.0) as f32;
                    }
                }
            }
            BridgeControlAction::Mute => {
                self.muted = value.and_then(Json::as_bool).unwrap_or(!self.muted);
            }
            BridgeControlAction::Stop => engine.exit(),
            BridgeControlAction::Unknown => {}
        }
    }

    fn capture(&mut self, engine: &mut GameEngine) -> Json {
        let mut snapshot = json!({
            "sceneName": self.scene_name,
            "paused": engine.scenes.paused,
            "timeScale": engine.time_scale,
            "muted": self.muted,
        });
        if let (Some(handler), Some(map)) = (self.capture_state.as_mut(), snapshot.as_object_mut())
        {
            map.insert("game".to_owned(), handler(engine));
        }
        snapshot
    }

    fn restore(&mut self, engine: &mut GameEngine, snapshot: &Json) -> Result<i32, String> {
        let Some(map) = snapshot.as_object() else {
            return Err("Missing snapshot object.".to_owned());
        };
        let mut restored = 0;
        if let Some(paused) = map.get("paused").and_then(Json::as_bool) {
            engine.scenes.paused = paused;
            restored += 1;
        }
        if let Some(scale) = map.get("timeScale").and_then(Json::as_f64) {
            engine.time_scale = scale.max(0.0) as f32;
            restored += 1;
        }
        if let Some(muted) = map.get("muted").and_then(Json::as_bool) {
            self.muted = muted;
            restored += 1;
        }
        if let (Some(handler), Some(game)) = (self.restore_state.as_mut(), map.get("game")) {
            restored += handler(engine, game)?;
        }
        Ok(restored)
    }

    fn synthetic(
        &mut self,
        engine: &mut GameEngine,
        expires: i64,
        events: &[horizon_bridge::InputEvent],
    ) -> (i32, Option<String>) {
        if engine.scenes.paused {
            return (
                0,
                Some("Game is paused. Resume it before sending synthetic input.".to_owned()),
            );
        }
        if events.is_empty() {
            return (
                0,
                Some(
                    "Invalid synthetic input request. Include events and an expiration time."
                        .to_owned(),
                ),
            );
        }
        let Some(now) = self.clock.as_ref().map(|c| c()) else {
            return (0, Some("The game has no clock to tell whether the request expired. Give it one with set_clock.".to_owned()));
        };
        if expires <= now {
            return (
                0,
                Some(
                    "The synthetic input request expired before the game could apply it."
                        .to_owned(),
                ),
            );
        }
        let mut converted = Vec::with_capacity(events.len());
        for (index, event) in events.iter().enumerate() {
            match event.to_horizon() {
                Some(event) => converted.push(event),
                None => {
                    return (
                        0,
                        Some(format!("Invalid synthetic input event at index {index}.")),
                    );
                }
            }
        }
        let count = converted.len() as i32;
        for event in converted {
            engine.push_input(event.event);
        }
        (count, None)
    }

    /// The debugger messages, in the shapes of `SkylineBridgeService`.
    fn debugger(
        &mut self,
        message: &Json,
        engine: &mut GameEngine,
        inspector: &mut Inspector,
        activity: &mut Activity,
    ) {
        let Some(kind) = message.get("type").and_then(Json::as_str) else {
            return;
        };
        let request_id = message.get("requestId").and_then(Json::as_i64);
        let (_reply_type, mut reply) = match kind {
            "get_scene_tree" => {
                let mut tree = self.scene_tree(engine, inspector);
                tree["sceneGeneration"] = json!(engine.scenes.generation as i64);
                ("scene_tree", tree)
            }
            "inspect_object" => {
                if let Some(stale) = stale(message, engine, "object_inspected") {
                    (stale.0, stale.1)
                } else {
                    ("object_inspected", self.inspect(message, engine, inspector))
                }
            }
            "set_member" => {
                if let Some(stale) = stale(message, engine, "member_set") {
                    (stale.0, stale.1)
                } else {
                    let reply = self.set_member(message, engine, inspector);
                    activity.wrote |= reply.get("ok").and_then(Json::as_bool).unwrap_or(false);
                    ("member_set", reply)
                }
            }
            "set_entity_enabled" => {
                if let Some(stale) = stale(message, engine, "entity_enabled") {
                    (stale.0, stale.1)
                } else {
                    let id = message.get("id").and_then(Json::as_u64).unwrap_or(0);
                    let enabled = message
                        .get("enabled")
                        .and_then(Json::as_bool)
                        .unwrap_or(true);
                    let target = inspector_target(inspector, engine, id);
                    let ok = match (engine.scenes.world_mut(), target) {
                        (Some(world), Some(target)) => {
                            inspector.set_enabled(world, target, enabled)
                        }
                        _ => false,
                    };
                    activity.wrote |= ok;
                    let reply =
                        json!({ "type": "entity_enabled", "id": id, "enabled": enabled, "ok": ok });
                    self.pending_state = true;
                    ("entity_enabled", reply)
                }
            }
            "select_object" => {
                if let Some(stale) = stale(message, engine, "object_selected") {
                    (stale.0, stale.1)
                } else {
                    let id = message.get("id").and_then(Json::as_u64).unwrap_or(0);
                    let reply = match inspector_target(inspector, engine, id) {
                        Some(target) => {
                            self.selected = Some(target);
                            activity.selected = Some(target);
                            json!({ "type": "object_selected", "id": id, "ok": true })
                        }
                        None => json!({
                            "type": "object_selected",
                            "id": id,
                            "ok": false,
                            "error": "The object is gone or was never seen. Read the scene tree again.",
                        }),
                    };
                    ("object_selected", reply)
                }
            }
            _ => return,
        };
        if let Some(id) = request_id {
            reply["requestId"] = json!(id);
        }
        self.send(reply);
        if std::mem::take(&mut self.pending_state) {
            self.send_state(engine);
        }
    }

    fn scene_tree(&mut self, engine: &GameEngine, inspector: &mut Inspector) -> Json {
        let Some(world) = engine.scenes.world() else {
            return json!({ "type": "scene_tree", "sceneName": "" });
        };
        let mut budget = MOST_NODES;
        let root_id = inspector.handle(Target::World);
        let mut children = Vec::new();
        for &entity in world.roots() {
            if let Some(node) = entity_node(world, inspector, entity, &mut budget, 1) {
                children.push(node);
            }
        }
        json!({
            "type": "scene_tree",
            "sceneName": self.scene_name,
            "root": {
                "id": root_id,
                "name": self.scene_name,
                "type": "World",
                "enabled": true,
                "kind": "scene",
                "components": [],
                "children": children,
                "truncated": budget == 0,
            },
        })
    }

    fn inspect(&self, message: &Json, engine: &GameEngine, inspector: &Inspector) -> Json {
        let id = message.get("id").and_then(Json::as_u64).unwrap_or(0);
        let path = string_list(message.get("path"));
        let failure = |error: &str| json!({ "type": "object_inspected", "id": id, "found": false, "error": error, "members": [] });
        let Some(world) = engine.scenes.world() else {
            return failure("There is no scene.");
        };
        let Some(target) = inspector.resolve(world, id) else {
            return failure("The object is gone or was never seen. Read the scene tree again.");
        };
        let snapshot = match inspector.snapshot(world, target, &path) {
            Ok(snapshot) => snapshot,
            Err(error) => return failure(&error),
        };
        let Some(description) = inspector.describe(world, target, &self.scene_name) else {
            return failure("The object is gone.");
        };
        let display = path.last().cloned().unwrap_or(description.name);
        let members: Vec<Json> = snapshot
            .members
            .iter()
            .map(|m| member_json(m, inspector))
            .collect();
        json!({
            "type": "object_inspected",
            "found": true,
            "id": id,
            "name": display,
            "objectType": snapshot.type_name,
            "namespace": "",
            "path": path,
            "members": members,
        })
    }

    fn set_member(
        &mut self,
        message: &Json,
        engine: &mut GameEngine,
        inspector: &Inspector,
    ) -> Json {
        let id = message.get("id").and_then(Json::as_u64).unwrap_or(0);
        let member = message
            .get("member")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_owned();
        let path = string_list(message.get("path"));
        let result = |ok: bool, error: Option<String>, value: Option<Json>, deferred: bool| {
            let mut reply = json!({ "type": "member_set", "id": id, "member": member, "ok": ok });
            if deferred {
                reply["deferred"] = json!(true);
            }
            if let Some(error) = error {
                reply["error"] = json!(error);
            }
            if let Some(value) = value {
                reply["value"] = value;
            }
            reply
        };
        if member.trim().is_empty() {
            return result(
                false,
                Some("Member name is required.".to_owned()),
                None,
                false,
            );
        }
        let Some(world) = engine.scenes.world_mut() else {
            return result(false, Some("There is no scene.".to_owned()), None, false);
        };
        let Some(target) = inspector.resolve(world, id) else {
            return result(
                false,
                Some("The object is gone or was never seen. Read the scene tree again.".to_owned()),
                None,
                false,
            );
        };
        let before = match inspector.snapshot(world, target, &path) {
            Ok(snapshot) => snapshot,
            Err(error) => return result(false, Some(error), None, false),
        };
        let Some(row) = before.members.iter().find(|m| m.info.name == member) else {
            return result(
                false,
                Some(format!(
                    "Member '{member}' not found on {}.",
                    before.type_name
                )),
                None,
                false,
            );
        };
        if !row.info.writable {
            return result(
                false,
                Some(format!("Member '{member}' is read-only.")),
                None,
                false,
            );
        }
        let previous = row.value.clone().ok();
        let info = row.info.clone();
        let value = match value_from_json(&info, message.get("value")) {
            Ok(value) => value,
            Err(error) => return result(false, Some(error), None, false),
        };
        let mut full = path.clone();
        full.push(member.clone());
        if let Err(error) = inspector.write(world, target, &full, value.clone()) {
            return result(false, Some(error), None, false);
        }
        // What the member holds now, a setter may have kept something else (`deferred`)
        let after = inspector
            .snapshot(world, target, &path)
            .ok()
            .and_then(|s| s.members.into_iter().find(|m| m.info.name == member));
        let updated = after.as_ref().and_then(|m| m.value.clone().ok());
        let deferred = match (&previous, &updated) {
            (Some(previous), Some(updated)) => {
                !same(&value, previous) && same(updated, previous) && !same(updated, &value)
            }
            _ => false,
        };
        let json = updated.as_ref().map(|v| value_json(&info, v));
        result(true, None, json, deferred)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A callback that panicked leaves the list intact, it only holds finished pictures
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn process_id() -> i32 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        i32::try_from(std::process::id()).unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

fn default_clock() -> Option<Box<dyn Fn() -> i64 + Send>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Some(Box::new(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64)
        }))
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

fn kind_name(target: Target, kind: TargetKind) -> &'static str {
    match (target, kind) {
        (Target::World, _) => "scene",
        (_, TargetKind::Component) => "component",
        _ => "entity",
    }
}

/// The reply for a request made for a scene that is not on screen any more
/// (`RejectStaleScene`).
fn stale(
    message: &Json,
    engine: &GameEngine,
    reply_type: &'static str,
) -> Option<(&'static str, Json)> {
    let expected = message.get("sceneGeneration").and_then(Json::as_i64)?;
    if expected == engine.scenes.generation as i64 {
        return None;
    }
    Some((
        reply_type,
        json!({
            "type": reply_type,
            "id": message.get("id"),
            "ok": false,
            "found": false,
            "error": "The scene changed. Select the object again.",
        }),
    ))
}

fn inspector_target(inspector: &Inspector, engine: &GameEngine, id: u64) -> Option<Target> {
    inspector.resolve(engine.scenes.world()?, id)
}

fn string_list(value: Option<&Json>) -> Vec<String> {
    value
        .and_then(Json::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn entity_node(
    world: &World,
    inspector: &mut Inspector,
    entity: horizon_scene::EntityId,
    budget: &mut usize,
    depth: usize,
) -> Option<Json> {
    if *budget == 0 || depth > MOST_DEPTH {
        return None;
    }
    let data = world.entity(entity)?;
    *budget -= 1;
    let target = Target::Entity(entity);
    let id = inspector.handle(target);
    let name = if data.name.is_empty() {
        "Entity".to_owned()
    } else {
        data.name.clone()
    };
    let enabled = data.enabled;
    let component_infos: Vec<_> = data.component_infos().collect();
    let child_ids: Vec<_> = data.children().to_vec();

    let mut components = Vec::new();
    for info in component_infos {
        let component = info.id;
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let target = Target::Component(component);
        let described = inspector.describe(world, target, "");
        let name = described.map_or_else(|| "Component".to_owned(), |d: Description| d.name);
        components.push(json!({
            "id": inspector.handle(target),
            "name": name,
            "type": name,
            "enabled": info.enabled,
            "kind": "component",
        }));
    }
    let mut children = Vec::new();
    for child in child_ids {
        if let Some(node) = entity_node(world, inspector, child, budget, depth + 1) {
            children.push(node);
        }
    }
    Some(json!({
        "id": id,
        "name": name,
        "type": "Entity",
        "enabled": enabled,
        "kind": "entity",
        "components": components,
        "children": children,
    }))
}

fn kind_label(info: &MemberInfo, value: &Value) -> &'static str {
    match &info.kind {
        ValueKind::Bool => "bool",
        ValueKind::Number(n) if n.is_whole() => "int",
        ValueKind::Number(_) => "float",
        ValueKind::Text => "string",
        ValueKind::Vec2 => "vec2",
        ValueKind::Vec3 if is_colour(&info.name, &info.hint) => "color",
        ValueKind::Vec3 => "vec3",
        ValueKind::Vec4 if is_colour(&info.name, &info.hint) => "color",
        ValueKind::Vec4 => "vec4",
        ValueKind::Color => "color",
        ValueKind::Choice(_) => "enum",
        ValueKind::Inside => match value {
            Value::Inside { type_name, .. } if type_name.starts_with("Vec<") => "collection",
            _ => "object",
        },
    }
}

fn number_json(number: Number) -> Json {
    match number {
        Number::Int(v) => json!(v),
        Number::UInt(v) => json!(v),
        Number::Float(v) => json!(v),
    }
}

/// A value in the JSON of `SerializeValue`.
fn value_json(info: &MemberInfo, value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(v) => json!(v),
        Value::Number(v) => number_json(*v),
        Value::Text(v) => json!(v),
        Value::Vec2(v) => json!({ "x": v.x, "y": v.y }),
        Value::Vec3(v) => {
            if kind_label(info, value) == "color" {
                json!({ "r": v.x, "g": v.y, "b": v.z, "a": 1.0 })
            } else {
                json!({ "x": v.x, "y": v.y, "z": v.z })
            }
        }
        Value::Vec4(v) => {
            if kind_label(info, value) == "color" {
                json!({ "r": v.x, "g": v.y, "b": v.z, "a": v.w })
            } else {
                json!({ "x": v.x, "y": v.y, "z": v.z, "w": v.w })
            }
        }
        Value::Color(c) => json!({ "r": c.r, "g": c.g, "b": c.b, "a": c.a }),
        Value::Choice(i) => match &info.kind {
            ValueKind::Choice(names) => names.get(*i).map_or(Json::Null, |n| json!(n)),
            _ => json!(i),
        },
        Value::Inside { type_name, count } => {
            if type_name.starts_with("Vec<") {
                json!(format!("[{count} items]"))
            } else {
                json!(type_name)
            }
        }
    }
}

fn member_json(member: &MemberSnapshot, _inspector: &Inspector) -> Json {
    let info = &member.info;
    let value = member.value.as_ref().ok();
    let label = value.map_or("readonly", |v| kind_label(info, v));
    let mut object = Map::new();
    object.insert("name".to_owned(), json!(info.name));
    object.insert("declaredBy".to_owned(), json!(info.declared_by));
    object.insert("typeName".to_owned(), json!(info.type_name));
    object.insert("kind".to_owned(), json!(label));
    object.insert(
        "value".to_owned(),
        match &member.value {
            Ok(value) => value_json(info, value),
            Err(error) => json!(format!("threw, {error}")),
        },
    );
    object.insert(
        "writable".to_owned(),
        json!(info.writable && member.value.is_ok()),
    );
    object.insert("min".to_owned(), json!(info.hint.min));
    object.insert("max".to_owned(), json!(info.hint.max));
    object.insert("hasRange".to_owned(), json!(info.hint.has_range()));
    object.insert(
        "childCount".to_owned(),
        json!(match value {
            Some(Value::Inside { count, .. }) => *count,
            _ => 0,
        }),
    );
    if let ValueKind::Choice(names) = &info.kind {
        object.insert("enumNames".to_owned(), json!(names));
    }
    Json::Object(object)
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => (a.as_f64() - b.as_f64()).abs() <= 1e-7,
        (Value::Vec2(a), Value::Vec2(b)) => a.distance_squared(*b) <= 1e-9,
        (Value::Vec3(a), Value::Vec3(b)) => a.distance_squared(*b) <= 1e-9,
        (Value::Vec4(a), Value::Vec4(b)) => a.distance_squared(*b) <= 1e-9,
        _ => a == b,
    }
}

fn float(node: &Json, key: &str) -> Option<f32> {
    node.get(key).and_then(Json::as_f64).map(|v| v as f32)
}

/// What the tool sent, as what the member holds (`TryConvertJsonValue`).
fn value_from_json(info: &MemberInfo, node: Option<&Json>) -> Result<Value, String> {
    let wrong = || {
        format!(
            "{} cannot take {}",
            info.type_name,
            node.map_or_else(|| "nothing".to_owned(), Json::to_string)
        )
    };
    let node = match node {
        None | Some(Json::Null) => {
            return if info.nullable {
                Ok(Value::Null)
            } else {
                Err(wrong())
            };
        }
        Some(node) => node,
    };
    match &info.kind {
        ValueKind::Bool => node.as_bool().map(Value::Bool).ok_or_else(wrong),
        ValueKind::Number(kind) => {
            if let Some(v) = node.as_i64() {
                Ok(Value::Number(kind.convert_number(Number::Int(v))))
            } else if let Some(v) = node.as_u64() {
                Ok(Value::Number(kind.convert_number(Number::UInt(v))))
            } else if let Some(v) = node.as_f64() {
                Ok(Value::Number(kind.convert(v)))
            } else {
                Err(wrong())
            }
        }
        ValueKind::Text => node
            .as_str()
            .map(|s| Value::Text(s.to_owned()))
            .ok_or_else(wrong),
        ValueKind::Vec2 => Ok(Value::Vec2(Vec2::new(
            float(node, "x").ok_or_else(wrong)?,
            float(node, "y").ok_or_else(wrong)?,
        ))),
        ValueKind::Vec3 if is_colour(&info.name, &info.hint) => Ok(Value::Vec3(Vec3::new(
            float(node, "r").ok_or_else(wrong)?,
            float(node, "g").ok_or_else(wrong)?,
            float(node, "b").ok_or_else(wrong)?,
        ))),
        ValueKind::Vec3 => Ok(Value::Vec3(Vec3::new(
            float(node, "x").ok_or_else(wrong)?,
            float(node, "y").ok_or_else(wrong)?,
            float(node, "z").ok_or_else(wrong)?,
        ))),
        ValueKind::Vec4 if is_colour(&info.name, &info.hint) => Ok(Value::Vec4(Vec4::new(
            float(node, "r").ok_or_else(wrong)?,
            float(node, "g").ok_or_else(wrong)?,
            float(node, "b").ok_or_else(wrong)?,
            float(node, "a").unwrap_or(1.0),
        ))),
        ValueKind::Vec4 => Ok(Value::Vec4(Vec4::new(
            float(node, "x").ok_or_else(wrong)?,
            float(node, "y").ok_or_else(wrong)?,
            float(node, "z").ok_or_else(wrong)?,
            float(node, "w").ok_or_else(wrong)?,
        ))),
        ValueKind::Color => Ok(Value::Color(Color {
            r: float(node, "r").ok_or_else(wrong)?,
            g: float(node, "g").ok_or_else(wrong)?,
            b: float(node, "b").ok_or_else(wrong)?,
            a: float(node, "a").unwrap_or(1.0),
        })),
        ValueKind::Choice(names) => {
            if let Some(name) = node.as_str() {
                names
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(name))
                    .map(Value::Choice)
                    .ok_or_else(|| format!("'{name}' is not one of {}", names.join(", ")))
            } else if let Some(index) = node
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .filter(|i| *i < names.len())
            {
                Ok(Value::Choice(index))
            } else {
                Err(wrong())
            }
        }
        ValueKind::Inside => Err(format!(
            "{} is changed through what is inside of it.",
            info.name
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect2d::value::Hint;
    use crate::inspect2d::value::NumberKind;

    fn info(kind: ValueKind) -> MemberInfo {
        MemberInfo {
            name: "Speed".to_owned(),
            kind,
            type_name: "f32".to_owned(),
            declared_by: "Walker".to_owned(),
            writable: true,
            hint: Hint::default(),
            nullable: false,
        }
    }

    #[test]
    fn json_numbers_are_kept_inside_of_the_field() {
        let byte = info(ValueKind::Number(NumberKind::U8));
        assert_eq!(
            value_from_json(&byte, Some(&json!(300))).unwrap(),
            Value::Number(Number::UInt(255))
        );
        assert_eq!(
            value_from_json(&byte, Some(&json!(2.5))).unwrap(),
            Value::Number(Number::UInt(2))
        );
        assert!(value_from_json(&byte, Some(&json!("x"))).is_err());
    }

    #[test]
    fn a_choice_is_named_on_the_wire() {
        let origin = info(ValueKind::Choice(vec!["Top".into(), "Center".into()]));
        assert_eq!(
            value_from_json(&origin, Some(&json!("center"))).unwrap(),
            Value::Choice(1)
        );
        assert_eq!(value_json(&origin, &Value::Choice(0)), json!("Top"));
    }

    #[test]
    fn a_vec2_goes_out_and_comes_back() {
        let pos = info(ValueKind::Vec2);
        let wire = value_json(&pos, &Value::Vec2(Vec2::new(1.0, 2.0)));
        assert_eq!(wire, json!({ "x": 1.0, "y": 2.0 }));
        assert_eq!(
            value_from_json(&pos, Some(&wire)).unwrap(),
            Value::Vec2(Vec2::new(1.0, 2.0))
        );
    }
}
