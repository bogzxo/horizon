use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fmt;
use std::io::{self, Read, Write};

use crate::drive::{Drive, Driven};
use crate::input::InputEvent;

pub const PROTOCOL_VERSION: i32 = 1;
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const FRAME_HEADER_LEN: usize = 4;
pub const ENVIRONMENT_VARIABLE: &str = "HORIZON_EDITOR_BRIDGE";
/// The variable with the word that a game says with its hello, by which the editor knows the program it has started.
pub const WORD_VARIABLE: &str = "HORIZON_EDITOR_WORD";

/// The word that the editor gave to this program.
#[must_use]
pub fn editor_word() -> Option<String> {
    std::env::var(WORD_VARIABLE).ok().filter(|word| !word.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeControlAction {
    Pause,
    Resume,
    Step,
    TimeScale,
    Mute,
    Stop,
    #[serde(other)]
    Unknown,
}

impl BridgeControlAction {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Step => "step",
            Self::TimeScale => "time_scale",
            Self::Mute => "mute",
            Self::Stop => "stop",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "pause" => Self::Pause,
            "resume" => Self::Resume,
            "step" => Self::Step,
            "time_scale" | "timescale" => Self::TimeScale,
            "mute" => Self::Mute,
            "stop" => Self::Stop,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    #[serde(other)]
    InfoFallback,
}

impl LogLevel {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info | Self::InfoFallback => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalMemoryKind {
    None,
    Win32NtHandle,
    OpaqueFd,
    MetalIoSurface,
}

impl ExternalMemoryKind {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Win32NtHandle => "win32_nt_handle",
            Self::OpaqueFd => "opaque_fd",
            Self::MetalIoSurface => "metal_io_surface",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "win32_nt_handle" | "win32nthandle" | "win32" => Self::Win32NtHandle,
            "opaque_fd" | "opaquefd" | "fd" => Self::OpaqueFd,
            "metal_io_surface" | "metaliosurface" | "metal" => Self::MetalIoSurface,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloMessage {
    pub protocol_version: i32,
    pub pid: i32,
    pub process_name: String,
    pub scene_name: String,
    pub width: i32,
    pub height: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_memory_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hdr: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debugger: Option<String>,
    /// What [`editor_word`] says. An editor listens to nobody who doesn't know it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloAck {
    pub protocol_version: i32,
    pub accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hdr: Option<bool>,
}

impl HelloAck {
    /// Whether the tool asked for GPU-shared frames (`vulkan_shared` or `external_memory`, any
    /// case), which `HorizonBridgeAgent` turns into `PreferExternalMemory`. A 2D game that
    /// has no such transport keeps sending what its ring holds.
    pub fn requests_external_memory(&self) -> bool {
        self.transport.as_deref().is_some_and(|t| {
            t.eq_ignore_ascii_case("vulkan_shared") || t.eq_ignore_ascii_case("external_memory")
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateMessage {
    pub paused: bool,
    pub time_scale: f32,
    pub scene_name: String,
    #[serde(default)]
    pub muted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_generation: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_command_count: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metrics {
    #[serde(default)]
    pub fps: f64,
    #[serde(default)]
    pub frame_time_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_frame_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_frame_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draw_calls: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triangles: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_passes: Option<Value>,
    /// Only while a scene is loaded in cells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<CellMetrics>,
}

/// How much of a large scene is loaded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CellMetrics {
    pub loaded: usize,
    pub waiting: usize,
    pub failed: usize,
    pub main_bytes: u64,
    pub gpu_bytes: u64,
    /// The time that the main thread spent on them in the last frame, in microseconds.
    pub main_us: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReloadResult {
    /// What was loaded anew, or was not: one asset, or all scripts that were compiled together, those sent last first.
    pub paths: Vec<String>,
    pub kind: String,
    pub ok: bool,
    #[serde(default)]
    pub reloaded_count: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<i64>,
}

/// A decoded bridge message.
///
/// Known message kinds are represented as typed variants; unknown or
/// forward-compatible messages are preserved as `Other`.
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeMessage {
    Hello(HelloMessage),
    HelloAck(HelloAck),
    Ping {
        id: Option<i64>,
    },
    Pong {
        id: Option<i64>,
    },
    Resize {
        width: i32,
        height: i32,
        scale: f32,
    },
    Focus {
        focused: bool,
    },
    Input {
        events: Vec<InputEvent>,
    },
    Control {
        action: BridgeControlAction,
        value: Option<Value>,
    },
    Log {
        level: LogLevel,
        message: String,
    },
    Error {
        message: String,
        stack: Option<String>,
    },
    State(StateMessage),
    FrameReady(FrameReady),
    GetMetrics {
        request_id: Option<i64>,
        gpu_passes: bool,
    },
    Metrics {
        request_id: Option<i64>,
        metrics: Metrics,
    },
    ReloadAsset {
        path: String,
        request_id: Option<i64>,
    },
    ReloadResult(ReloadResult),
    CaptureStateSnapshot {
        request_id: Option<i64>,
    },
    StateSnapshot {
        request_id: Option<i64>,
        snapshot: Value,
    },
    RestoreStateSnapshot {
        request_id: Option<i64>,
        snapshot: Value,
    },
    StateRestored {
        request_id: Option<i64>,
        ok: bool,
        restored_count: i32,
        error: Option<String>,
    },
    SetEditorCamera {
        enabled: bool,
        position: [f32; 2],
        zoom: f32,
    },
    PickAt {
        x: f32,
        y: f32,
    },
    PickRect {
        rect: [f32; 4],
    },
    PickResult {
        entity_ids: Vec<u64>,
    },
    SetTransform2D {
        entity_id: u64,
        position: [f32; 2],
        rotation: f32,
        scale: [f32; 2],
    },
    /// Sets some fields of one component of a running entity, or adds the component.
    SetComponent {
        /// The names from the root of the scene down to the entity.
        entity: Vec<String>,
        /// The type of the component or its instance name on the entity; `Transform2D` or `Transform3D` for the
        /// entity's own pose, `Entity` for its `enabled`, `tag` and `layer`.
        component: String,
        /// The fields as a scene file has them: `radius: 108`, one a line.
        fields: String,
    },
    /// Takes a component from a running entity.
    RemoveComponent {
        /// The names from the root of the scene down to the entity.
        entity: Vec<String>,
        /// Its type. `Material3D#1` is the second of an entity that has several.
        component: String,
    },
    /// Puts entities into the running scene as its file has them, with all that is in them.
    AddToScene {
        /// The names from the root of the scene down to the entity they go under. None for the root.
        parent: Vec<String>,
        /// The path of the scene in the project, which prefabs are looked for from.
        path: String,
        /// A whole document, from `scene 3d` on.
        source: String,
    },
    /// Takes an entity of the scene and all that is in it out of the running game.
    RemoveFromScene {
        /// The names from the root of the scene down to the entity.
        entity: Vec<String>,
    },
    SpawnEntity {
        name: String,
        parent: Option<u64>,
    },
    DestroyEntity {
        entity_id: u64,
    },
    ReparentEntity {
        entity_id: u64,
        new_parent: Option<u64>,
        keep_world: bool,
    },
    GetRuntimeChanges,
    /// Whether what scripts draw with `debug` is to be seen, which it is until somebody says so. The game goes on
    /// collecting it, so that it is there as soon as it is switched on again. It has no answer.
    ScriptDrawings {
        on: bool,
    },
    /// The text of a painted map, `cave.tiles.hor`, that isn't written yet. It stands for the file until
    /// [`ReloadAsset`](Self::ReloadAsset) comes for it. It has no answer. What is wrong with the text comes as a
    /// [`Log`](Self::Log), and the game keeps the map it had.
    Tiles {
        path: String,
        text: String,
    },
    RuntimeChanges {
        changes: Value,
    },
    /// A time-travel command for the script debugger: `pause`, `resume`, `step`, `step_back`
    /// (`{"ticks": N}`), `rewind_to_tick` (`{"tick": T}`), `heatmap`, `status`,
    /// `fix_and_resume` (`{"sources": [{"path", "text"}]}`) and `reload_scripts`.
    ///
    /// `reload_scripts` answers at once with `{"save": N}`, because the game goes on while the scripts compile. How
    /// it went comes later as a [`ReloadResult`] of the kind `scripts` with that number as its `request_id`. It is `ok`
    /// when the game runs all scripts it names, and has an `error` too if an `on reload(old)` of them failed.
    ///
    /// An `entity` argument is a wire id, or a name or scene path (`Level/Hero`). A pose is
    /// `{"tick", "x", "y", "rotation"}` in world space.
    ///
    /// - `entities`: `{"entities": [{"entityId", "name", "parentId", "scenePath"}]}`; `scenePath` is null
    ///   for what was spawned while the game ran.
    /// - `entity_trail` (`{"entity"}`): `{"entityId", "trail": [pose]}`, at most 256.
    /// - `preview_replay` and `replay_from_tick` (`{"entity", "tick", "sources"?: [{"path", "text"}],
    ///   "overrides"?: [{"instance", "field", "value"}]}`): `{"entityId", "fromTick", "toTick",
    ///   "before": [pose], "after": [pose], "fault"}`. A preview changes nothing; a replay keeps the run.
    /// - `pick_at` (`{"world_x", "world_y"}` or view pixels `{"x", "y"}`, `"pause"?`): `{"world": [x, y],
    ///   "picked": null or {"entityId", "entityName", "scenePath", "prefab",
    ///   "lastPoseWriter": null or {"path", "line", "hook", "tick"}}}`.
    /// - `save_state` (`{"name"}`), `load_state` (`{"name", "keepAs"?}`), `rename_state` (`{"name", "newName"}`) and
    ///   `delete_state` (`{"name"}`). The first three answer with the `state`, which `save_state` has not when it says
    ///   `"comesLater": true`. `load_state` may have a `note` for the user.
    /// - `states`: `{"states": [{"name", "tick", "scene", "bytes", "madeMs", "fits", "why", "inHistory"}]}`. One that is
    ///   made at the end of the tick is `{"name", "pending": true}`. When it is there the same comes without a question,
    ///   with `"news": true`.
    TimeTravel {
        op: String,
        args: Value,
    },
    /// The answer to [`TimeTravel`](Self::TimeTravel): the debugger's state after the command.
    TimeTravelState {
        ok: bool,
        state: Value,
        error: Option<String>,
    },
    EntitySpawned {
        entity_id: u64,
    },
    /// Somebody plays the game from outside, see [`drive`](crate::drive). Each has one [`Driven`](Self::Driven) as its answer.
    Drive {
        request_id: i64,
        what: Drive,
    },
    Driven(Driven),
    Other(Value),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameReady {
    pub transport: String,
    #[serde(default)]
    pub generation: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mapping_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<i32>,
    pub width: i32,
    pub height: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stride: Option<i32>,
    pub seq: i64,
    #[serde(default)]
    pub frame_time_ms: f64,
    #[serde(default)]
    pub fps: f64,
}

#[derive(Debug)]
pub enum BridgeMessageError {
    Io(io::Error),
    Json(serde_json::Error),
    InvalidFrameLength(usize),
    FrameTooLarge(usize),
    MissingType,
    InvalidRoot,
}

impl fmt::Display for BridgeMessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "bridge io error: {e}"),
            Self::Json(e) => write!(f, "bridge json error: {e}"),
            Self::InvalidFrameLength(n) => write!(f, "invalid bridge frame length {n}"),
            Self::FrameTooLarge(n) => write!(
                f,
                "bridge frame of {n} bytes exceeds maximum {MAX_FRAME_BYTES}"
            ),
            Self::MissingType => write!(f, "bridge message is missing string field 'type'"),
            Self::InvalidRoot => write!(f, "bridge frame root JSON must be an object"),
        }
    }
}

impl std::error::Error for BridgeMessageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for BridgeMessageError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for BridgeMessageError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

pub fn encode_frame(message: &Value) -> Result<Vec<u8>, BridgeMessageError> {
    let obj = message.as_object().ok_or(BridgeMessageError::InvalidRoot)?;
    let payload = serde_json::to_vec(obj)?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(BridgeMessageError::FrameTooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_frame(bytes: &[u8]) -> Result<Value, BridgeMessageError> {
    if bytes.len() < FRAME_HEADER_LEN {
        return Err(BridgeMessageError::InvalidFrameLength(bytes.len()));
    }
    let mut len_buf = [0u8; 4];
    len_buf.copy_from_slice(&bytes[..4]);
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(BridgeMessageError::InvalidFrameLength(len));
    }
    if bytes.len() != FRAME_HEADER_LEN + len {
        return Err(BridgeMessageError::InvalidFrameLength(bytes.len()));
    }
    let value: Value = serde_json::from_slice(&bytes[4..])?;
    if !value.is_object() {
        return Err(BridgeMessageError::InvalidRoot);
    }
    Ok(value)
}

pub fn write_frame<W: Write>(mut writer: W, message: &Value) -> Result<(), BridgeMessageError> {
    let frame = encode_frame(message)?;
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: Read>(mut reader: R) -> Result<Option<Value>, BridgeMessageError> {
    let mut len_buf = [0u8; 4];
    match read_exact_or_eof(&mut reader, &mut len_buf)? {
        ReadStatus::Eof => return Ok(None),
        ReadStatus::Partial => {
            return Err(BridgeMessageError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected end of stream reading bridge frame length",
            )));
        }
        ReadStatus::Full => {}
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(BridgeMessageError::InvalidFrameLength(len));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    let value: Value = serde_json::from_slice(&payload)?;
    if !value.is_object() {
        return Err(BridgeMessageError::InvalidRoot);
    }
    Ok(Some(value))
}

enum ReadStatus {
    Eof,
    Partial,
    Full,
}

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<ReadStatus> {
    let mut total = 0;
    while total < buf.len() {
        let n = reader.read(&mut buf[total..])?;
        if n == 0 {
            return Ok(if total == 0 {
                ReadStatus::Eof
            } else {
                ReadStatus::Partial
            });
        }
        total += n;
    }
    Ok(ReadStatus::Full)
}

fn get_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}
/// The texts of a list. What is no text in it is left out.
fn get_strings(obj: &Map<String, Value>, key: &str) -> Vec<String> {
    let list = obj.get(key).and_then(Value::as_array);
    list.into_iter().flatten().filter_map(|item| Some(item.as_str()?.to_owned())).collect()
}
/// A whole number the way `HorizonBridgeProtocol.TryGetInt64` reads one: an integer as it is,
/// a number with a fraction cut towards zero, anything else (text, null) is not a number.
pub(crate) fn get_i64(obj: &Map<String, Value>, key: &str) -> Option<i64> {
    match obj.get(key)? {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|v| i64::try_from(v).unwrap_or(i64::MAX)))
            .or_else(|| n.as_f64().map(|v| v as i64)),
        _ => None,
    }
}
fn get_i32(obj: &Map<String, Value>, key: &str) -> Option<i32> {
    // `(int)l`: a number too big for 32 bits wraps, it is not refused
    get_i64(obj, key).map(|v| v as i32)
}
/// A float the way `TryGetSingle` reads one: a number, or text that holds one.
fn get_f32(obj: &Map<String, Value>, key: &str) -> Option<f32> {
    match obj.get(key)? {
        Value::Number(n) => n.as_f64().map(|v| v as f32),
        Value::String(s) => s.trim().parse::<f32>().ok(),
        _ => None,
    }
}
fn get_bool(obj: &Map<String, Value>, key: &str, default: bool) -> bool {
    match obj.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        _ => default,
    }
}
fn read_field<T: serde::de::DeserializeOwned>(value: &Value, key: &str) -> Result<T, BridgeMessageError> {
    serde_json::from_value(value.get(key).cloned().unwrap_or(Value::Null)).map_err(Into::into)
}

impl BridgeMessage {
    pub fn from_json(value: &Value) -> Result<Self, BridgeMessageError> {
        let obj = value.as_object().ok_or(BridgeMessageError::InvalidRoot)?;
        let msg_type = get_str(obj, "type").ok_or(BridgeMessageError::MissingType)?;
        Ok(match msg_type {
            "set_editor_camera" => Self::SetEditorCamera {
                enabled: read_field(value, "enabled")?,
                position: read_field(value, "position")?,
                zoom: read_field(value, "zoom")?,
            },
            "pick_at" => Self::PickAt {
                x: read_field(value, "x")?,
                y: read_field(value, "y")?,
            },
            "pick_rect" => Self::PickRect {
                rect: read_field(value, "rect")?,
            },
            "pick_result" => Self::PickResult {
                entity_ids: read_field(value, "entityIds")?,
            },
            "set_transform_2d" => Self::SetTransform2D {
                entity_id: read_field(value, "entityId")?,
                position: read_field(value, "position")?,
                rotation: read_field(value, "rotation")?,
                scale: read_field(value, "scale")?,
            },
            "set_component" => Self::SetComponent {
                entity: read_field(value, "entity")?,
                component: read_field(value, "component")?,
                fields: read_field(value, "fields")?,
            },
            "remove_component" => Self::RemoveComponent {
                entity: read_field(value, "entity")?,
                component: read_field(value, "component")?,
            },
            "add_to_scene" => Self::AddToScene {
                parent: read_field(value, "parent")?,
                path: read_field(value, "path")?,
                source: read_field(value, "source")?,
            },
            "remove_from_scene" => Self::RemoveFromScene {
                entity: read_field(value, "entity")?,
            },
            "spawn_entity" => Self::SpawnEntity {
                name: read_field(value, "name")?,
                parent: read_field(value, "parent")?,
            },
            "destroy_entity" => Self::DestroyEntity {
                entity_id: read_field(value, "entityId")?,
            },
            "reparent_entity" => Self::ReparentEntity {
                entity_id: read_field(value, "entityId")?,
                new_parent: read_field(value, "newParent")?,
                keep_world: read_field(value, "keepWorld")?,
            },
            "get_runtime_changes" => Self::GetRuntimeChanges,
            "tiles" => Self::Tiles {
                path: read_field(value, "path")?,
                text: read_field(value, "text")?,
            },
            "script_drawings" => Self::ScriptDrawings {
                on: read_field(value, "on")?,
            },
            "runtime_changes" => Self::RuntimeChanges {
                changes: read_field(value, "changes")?,
            },
            "time_travel" => Self::TimeTravel {
                op: read_field(value, "op")?,
                args: value.get("args").cloned().unwrap_or(Value::Null),
            },
            "time_travel_state" => Self::TimeTravelState {
                ok: read_field(value, "ok")?,
                state: value.get("state").cloned().unwrap_or(Value::Null),
                error: value.get("error").and_then(|e| e.as_str()).map(str::to_owned),
            },
            "entity_spawned" => Self::EntitySpawned {
                entity_id: read_field(value, "entityId")?,
            },
            "drive" => Self::Drive {
                request_id: read_field(value, "requestId")?,
                what: read_field(value, "what")?,
            },
            "driven" => Self::Driven(Driven {
                request_id: read_field(value, "requestId")?,
                result: match get_str(obj, "error") {
                    Some(why) => Err(why.to_owned()),
                    None => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
                },
            }),
            "hello" => Self::Hello(HelloMessage {
                protocol_version: get_i32(obj, "protocolVersion").unwrap_or(PROTOCOL_VERSION),
                pid: get_i32(obj, "pid").unwrap_or(0),
                process_name: get_str(obj, "processName").unwrap_or_default().to_owned(),
                scene_name: get_str(obj, "sceneName").unwrap_or_default().to_owned(),
                width: get_i32(obj, "width").unwrap_or(0),
                height: get_i32(obj, "height").unwrap_or(0),
                external_memory_kind: get_str(obj, "externalMemoryKind").map(str::to_owned),
                hdr: obj.get("hdr").and_then(Value::as_bool),
                debugger: get_str(obj, "debugger").map(str::to_owned),
                word: get_str(obj, "word").map(str::to_owned),
            }),
            "hello_ack" => Self::HelloAck(HelloAck {
                protocol_version: get_i32(obj, "protocolVersion").unwrap_or(PROTOCOL_VERSION),
                accepted: get_bool(obj, "accepted", true),
                width: get_i32(obj, "width"),
                height: get_i32(obj, "height"),
                scale: get_f32(obj, "scale"),
                transport: get_str(obj, "transport").map(str::to_owned),
                hdr: obj.contains_key("hdr").then(|| get_bool(obj, "hdr", false)),
            }),
            "ping" => Self::Ping {
                id: get_i64(obj, "id"),
            },
            "pong" => Self::Pong {
                id: get_i64(obj, "id"),
            },
            "resize" => Self::Resize {
                width: get_i32(obj, "width").unwrap_or(0),
                height: get_i32(obj, "height").unwrap_or(0),
                scale: get_f32(obj, "scale").unwrap_or(1.0),
            },
            "focus" => Self::Focus {
                focused: get_bool(obj, "focused", true),
            },
            "input" => {
                let mut events = Vec::new();
                if let Some(arr) = obj.get("events").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(ev) = InputEvent::from_json(item) {
                            events.push(ev);
                        }
                    }
                }
                Self::Input { events }
            }
            "control" => Self::Control {
                action: BridgeControlAction::parse(get_str(obj, "action").unwrap_or("")),
                value: obj.get("value").cloned(),
            },
            "log" => Self::Log {
                level: match get_str(obj, "level").unwrap_or("info") {
                    "trace" => LogLevel::Trace,
                    "debug" => LogLevel::Debug,
                    "warn" | "warning" => LogLevel::Warn,
                    "error" => LogLevel::Error,
                    _ => LogLevel::Info,
                },
                message: get_str(obj, "message").unwrap_or_default().to_owned(),
            },
            "error" => Self::Error {
                message: get_str(obj, "message").unwrap_or_default().to_owned(),
                stack: get_str(obj, "stack").map(str::to_owned),
            },
            "state" => Self::State(StateMessage {
                paused: get_bool(obj, "paused", false),
                time_scale: get_f32(obj, "timeScale").unwrap_or(1.0),
                scene_name: get_str(obj, "sceneName").unwrap_or_default().to_owned(),
                muted: get_bool(obj, "muted", false),
                scene_generation: get_i64(obj, "sceneGeneration"),
                agent_command_count: get_i32(obj, "agentCommandCount"),
            }),
            "frame_ready" => Self::FrameReady(FrameReady {
                transport: get_str(obj, "transport")
                    .unwrap_or("shared_memory")
                    .to_owned(),
                generation: get_i64(obj, "generation").unwrap_or(0),
                mapping_name: get_str(obj, "mappingName").map(str::to_owned),
                slot: get_i32(obj, "slot"),
                width: get_i32(obj, "width").unwrap_or(0),
                height: get_i32(obj, "height").unwrap_or(0),
                stride: get_i32(obj, "stride"),
                seq: get_i64(obj, "seq").unwrap_or(0),
                frame_time_ms: obj
                    .get("frameTimeMs")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                fps: obj.get("fps").and_then(Value::as_f64).unwrap_or(0.0),
            }),
            "get_metrics" => Self::GetMetrics {
                request_id: get_i64(obj, "requestId"),
                gpu_passes: get_bool(obj, "gpuPasses", false),
            },
            "metrics" => Self::Metrics {
                request_id: get_i64(obj, "requestId"),
                metrics: Metrics {
                    fps: obj.get("fps").and_then(Value::as_f64).unwrap_or(0.0),
                    frame_time_ms: obj
                        .get("frameTimeMs")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    gpu_frame_ms: obj.get("gpuFrameMs").and_then(Value::as_f64),
                    cpu_frame_ms: obj.get("cpuFrameMs").and_then(Value::as_f64),
                    draw_calls: obj
                        .get("drawCalls")
                        .and_then(Value::as_u64)
                        .map(|v| v as u32),
                    triangles: obj.get("triangles").and_then(Value::as_u64),
                    gpu_passes: obj.get("gpuPasses").cloned(),
                    cells: obj.get("cells").and_then(|cells| CellMetrics::deserialize(cells).ok()),
                },
            },
            "reload_asset" => Self::ReloadAsset {
                path: get_str(obj, "path").unwrap_or_default().to_owned(),
                request_id: get_i64(obj, "requestId"),
            },
            "reload_result" => Self::ReloadResult(ReloadResult {
                paths: get_strings(obj, "paths"),
                kind: get_str(obj, "kind").unwrap_or("unknown").to_owned(),
                ok: get_bool(obj, "ok", false),
                reloaded_count: get_i32(obj, "reloadedCount").unwrap_or(0),
                error: get_str(obj, "error").map(str::to_owned),
                diagnostics: obj.get("diagnostics").cloned(),
                request_id: get_i64(obj, "requestId"),
            }),
            "capture_state_snapshot" => Self::CaptureStateSnapshot {
                request_id: get_i64(obj, "requestId"),
            },
            "state_snapshot" => Self::StateSnapshot {
                request_id: get_i64(obj, "requestId"),
                snapshot: obj.get("snapshot").cloned().unwrap_or(Value::Null),
            },
            "restore_state_snapshot" => Self::RestoreStateSnapshot {
                request_id: get_i64(obj, "requestId"),
                snapshot: obj.get("snapshot").cloned().unwrap_or(Value::Null),
            },
            "state_restored" => Self::StateRestored {
                request_id: get_i64(obj, "requestId"),
                ok: get_bool(obj, "ok", false),
                restored_count: get_i32(obj, "restoredCount").unwrap_or(0),
                error: get_str(obj, "error").map(str::to_owned),
            },
            _ => Self::Other(value.clone()),
        })
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::SetEditorCamera { enabled, position, zoom } => serde_json::json!({"type": "set_editor_camera", "enabled": enabled, "position": position, "zoom": zoom}),
            Self::PickAt { x, y } => serde_json::json!({"type": "pick_at", "x": x, "y": y}),
            Self::PickRect { rect } => serde_json::json!({"type": "pick_rect", "rect": rect}),
            Self::PickResult { entity_ids } => serde_json::json!({"type": "pick_result", "entityIds": entity_ids}),
            Self::SetTransform2D { entity_id, position, rotation, scale } => serde_json::json!({"type": "set_transform_2d", "entityId": entity_id, "position": position, "rotation": rotation, "scale": scale}),
            Self::SetComponent { entity, component, fields } => serde_json::json!({"type": "set_component", "entity": entity, "component": component, "fields": fields}),
            Self::RemoveComponent { entity, component } => serde_json::json!({"type": "remove_component", "entity": entity, "component": component}),
            Self::AddToScene { parent, path, source } => serde_json::json!({"type": "add_to_scene", "parent": parent, "path": path, "source": source}),
            Self::RemoveFromScene { entity } => serde_json::json!({"type": "remove_from_scene", "entity": entity}),
            Self::SpawnEntity { name, parent } => serde_json::json!({"type": "spawn_entity", "name": name, "parent": parent}),
            Self::DestroyEntity { entity_id } => serde_json::json!({"type": "destroy_entity", "entityId": entity_id}),
            Self::ReparentEntity { entity_id, new_parent, keep_world } => serde_json::json!({"type": "reparent_entity", "entityId": entity_id, "newParent": new_parent, "keepWorld": keep_world}),
            Self::GetRuntimeChanges => serde_json::json!({"type": "get_runtime_changes"}),
            Self::Tiles { path, text } => serde_json::json!({"type": "tiles", "path": path, "text": text}),
            Self::Drive { request_id, what } => serde_json::json!({"type": "drive", "requestId": request_id, "what": what}),
            Self::Driven(Driven { request_id, result }) => match result {
                Ok(result) => serde_json::json!({"type": "driven", "requestId": request_id, "result": result}),
                Err(why) => serde_json::json!({"type": "driven", "requestId": request_id, "error": why}),
            },
            Self::ScriptDrawings { on } => serde_json::json!({"type": "script_drawings", "on": on}),
            Self::RuntimeChanges { changes } => serde_json::json!({"type": "runtime_changes", "changes": changes}),
            Self::TimeTravel { op, args } => serde_json::json!({"type": "time_travel", "op": op, "args": args}),
            Self::TimeTravelState { ok, state, error } => serde_json::json!({"type": "time_travel_state", "ok": ok, "state": state, "error": error}),
            Self::EntitySpawned { entity_id } => serde_json::json!({"type": "entity_spawned", "entityId": entity_id}),
            Self::Hello(m) => {
                let mut o = serde_json::json!({
                    "type": "hello",
                    "protocolVersion": m.protocol_version,
                    "pid": m.pid,
                    "processName": m.process_name,
                    "sceneName": m.scene_name,
                    "width": m.width,
                    "height": m.height,
                });
                let obj = o.as_object_mut().unwrap();
                if let Some(v) = &m.external_memory_kind {
                    obj.insert("externalMemoryKind".into(), Value::String(v.clone()));
                }
                if let Some(v) = m.hdr {
                    obj.insert("hdr".into(), Value::Bool(v));
                }
                if let Some(v) = &m.debugger {
                    obj.insert("debugger".into(), Value::String(v.clone()));
                }
                if let Some(v) = &m.word {
                    obj.insert("word".into(), Value::String(v.clone()));
                }
                o
            }
            Self::HelloAck(m) => {
                let mut o = serde_json::json!({
                    "type": "hello_ack",
                    "protocolVersion": m.protocol_version,
                    "accepted": m.accepted,
                });
                let obj = o.as_object_mut().unwrap();
                if let Some(v) = m.width {
                    obj.insert("width".into(), v.into());
                }
                if let Some(v) = m.height {
                    obj.insert("height".into(), v.into());
                }
                if let Some(v) = m.scale {
                    obj.insert("scale".into(), serde_json::json!(v));
                }
                if let Some(v) = &m.transport {
                    obj.insert("transport".into(), Value::String(v.clone()));
                }
                if let Some(v) = m.hdr {
                    obj.insert("hdr".into(), Value::Bool(v));
                }
                o
            }
            Self::Ping { id } => {
                let mut o = serde_json::json!({"type":"ping"});
                if let Some(id) = id {
                    o.as_object_mut().unwrap().insert("id".into(), (*id).into());
                }
                o
            }
            Self::Pong { id } => {
                let mut o = serde_json::json!({"type":"pong"});
                if let Some(id) = id {
                    o.as_object_mut().unwrap().insert("id".into(), (*id).into());
                }
                o
            }
            Self::Resize {
                width,
                height,
                scale,
            } => serde_json::json!({
                "type": "resize", "width": width, "height": height, "scale": scale
            }),
            Self::Focus { focused } => serde_json::json!({"type":"focus","focused":focused}),
            Self::Input { events } => serde_json::json!({
                "type":"input",
                "events": events.iter().map(InputEvent::to_json).collect::<Vec<_>>()
            }),
            Self::Control { action, value } => {
                let mut o = serde_json::json!({"type":"control","action": action.wire_name()});
                if let Some(v) = value {
                    o.as_object_mut().unwrap().insert("value".into(), v.clone());
                }
                o
            }
            Self::Log { level, message } => serde_json::json!({
                "type":"log","level":level.wire_name(),"message":message
            }),
            Self::Error { message, stack } => {
                let mut o = serde_json::json!({"type":"error","message":message});
                if let Some(s) = stack {
                    o.as_object_mut()
                        .unwrap()
                        .insert("stack".into(), Value::String(s.clone()));
                }
                o
            }
            Self::State(s) => {
                let mut o = serde_json::json!({
                    "type":"state","paused":s.paused,"timeScale":s.time_scale,"sceneName":s.scene_name,"muted":s.muted
                });
                let obj = o.as_object_mut().unwrap();
                if let Some(v) = s.scene_generation {
                    obj.insert("sceneGeneration".into(), v.into());
                }
                if let Some(v) = s.agent_command_count {
                    obj.insert("agentCommandCount".into(), v.into());
                }
                o
            }
            Self::FrameReady(f) => {
                let mut o = serde_json::json!({
                    "type":"frame_ready",
                    "transport": f.transport,
                    "generation": f.generation,
                    "width": f.width,
                    "height": f.height,
                    "seq": f.seq,
                    "frameTimeMs": f.frame_time_ms,
                    "fps": f.fps,
                });
                let obj = o.as_object_mut().unwrap();
                if let Some(v) = &f.mapping_name {
                    obj.insert("mappingName".into(), Value::String(v.clone()));
                }
                if let Some(v) = f.slot {
                    obj.insert("slot".into(), v.into());
                }
                if let Some(v) = f.stride {
                    obj.insert("stride".into(), v.into());
                }
                o
            }
            Self::GetMetrics {
                request_id,
                gpu_passes,
            } => {
                let mut o = serde_json::json!({"type":"get_metrics"});
                let obj = o.as_object_mut().unwrap();
                if let Some(id) = request_id {
                    obj.insert("requestId".into(), (*id).into());
                }
                if *gpu_passes {
                    obj.insert("gpuPasses".into(), Value::Bool(true));
                }
                o
            }
            Self::Metrics {
                request_id,
                metrics,
            } => {
                let mut o = serde_json::json!({
                    "type":"metrics",
                    "fps": metrics.fps,
                    "frameTimeMs": metrics.frame_time_ms,
                });
                let obj = o.as_object_mut().unwrap();
                if let Some(id) = request_id {
                    obj.insert("requestId".into(), (*id).into());
                }
                if let Some(v) = metrics.gpu_frame_ms {
                    obj.insert("gpuFrameMs".into(), serde_json::json!(v));
                }
                if let Some(v) = metrics.cpu_frame_ms {
                    obj.insert("cpuFrameMs".into(), serde_json::json!(v));
                }
                if let Some(v) = metrics.draw_calls {
                    obj.insert("drawCalls".into(), v.into());
                }
                if let Some(v) = metrics.triangles {
                    obj.insert("triangles".into(), v.into());
                }
                if let Some(v) = metrics.cells {
                    obj.insert("cells".into(), serde_json::json!(v));
                }
                if let Some(v) = &metrics.gpu_passes {
                    obj.insert("gpuPasses".into(), v.clone());
                }
                o
            }
            Self::ReloadAsset { path, request_id } => {
                let mut o = serde_json::json!({"type":"reload_asset","path":path});
                if let Some(id) = request_id {
                    o.as_object_mut()
                        .unwrap()
                        .insert("requestId".into(), (*id).into());
                }
                o
            }
            Self::ReloadResult(r) => {
                let mut o = serde_json::json!({
                    "type":"reload_result","paths":r.paths,"kind":r.kind,"ok":r.ok,"reloadedCount":r.reloaded_count
                });
                let obj = o.as_object_mut().unwrap();
                if let Some(v) = &r.diagnostics {
                    obj.insert("diagnostics".into(), v.clone());
                }
                if let Some(v) = &r.error {
                    obj.insert("error".into(), Value::String(v.clone()));
                }
                if let Some(v) = r.request_id {
                    obj.insert("requestId".into(), v.into());
                }
                o
            }
            Self::CaptureStateSnapshot { request_id } => {
                let mut o = serde_json::json!({"type":"capture_state_snapshot"});
                if let Some(id) = request_id {
                    o.as_object_mut()
                        .unwrap()
                        .insert("requestId".into(), (*id).into());
                }
                o
            }
            Self::StateSnapshot {
                request_id,
                snapshot,
            } => {
                let mut o = serde_json::json!({"type":"state_snapshot","snapshot":snapshot});
                if let Some(id) = request_id {
                    o.as_object_mut()
                        .unwrap()
                        .insert("requestId".into(), (*id).into());
                }
                o
            }
            Self::RestoreStateSnapshot {
                request_id,
                snapshot,
            } => {
                let mut o =
                    serde_json::json!({"type":"restore_state_snapshot","snapshot":snapshot});
                if let Some(id) = request_id {
                    o.as_object_mut()
                        .unwrap()
                        .insert("requestId".into(), (*id).into());
                }
                o
            }
            Self::StateRestored {
                request_id,
                ok,
                restored_count,
                error,
            } => {
                let mut o = serde_json::json!({"type":"state_restored","ok":ok,"restoredCount":restored_count});
                let obj = o.as_object_mut().unwrap();
                if let Some(id) = request_id {
                    obj.insert("requestId".into(), (*id).into());
                }
                if let Some(e) = error {
                    obj.insert("error".into(), Value::String(e.clone()));
                }
                o
            }
            Self::Other(v) => v.clone(),
        }
    }

    pub fn message_type(&self) -> &str {
        match self {
            Self::SetEditorCamera { .. } => "set_editor_camera",
            Self::PickAt { .. } => "pick_at",
            Self::PickRect { .. } => "pick_rect",
            Self::PickResult { .. } => "pick_result",
            Self::SetTransform2D { .. } => "set_transform_2d",
            Self::SetComponent { .. } => "set_component",
            Self::RemoveComponent { .. } => "remove_component",
            Self::AddToScene { .. } => "add_to_scene",
            Self::RemoveFromScene { .. } => "remove_from_scene",
            Self::SpawnEntity { .. } => "spawn_entity",
            Self::DestroyEntity { .. } => "destroy_entity",
            Self::ReparentEntity { .. } => "reparent_entity",
            Self::GetRuntimeChanges => "get_runtime_changes",
            Self::Tiles { .. } => "tiles",
            Self::ScriptDrawings { .. } => "script_drawings",
            Self::RuntimeChanges { .. } => "runtime_changes",
            Self::Drive { .. } => "drive",
            Self::Driven(_) => "driven",
            Self::TimeTravel { .. } => "time_travel",
            Self::TimeTravelState { .. } => "time_travel_state",
            Self::EntitySpawned { .. } => "entity_spawned",
            Self::Hello(_) => "hello",
            Self::HelloAck(_) => "hello_ack",
            Self::Ping { .. } => "ping",
            Self::Pong { .. } => "pong",
            Self::Resize { .. } => "resize",
            Self::Focus { .. } => "focus",
            Self::Input { .. } => "input",
            Self::Control { .. } => "control",
            Self::Log { .. } => "log",
            Self::Error { .. } => "error",
            Self::State(_) => "state",
            Self::FrameReady(_) => "frame_ready",
            Self::GetMetrics { .. } => "get_metrics",
            Self::Metrics { .. } => "metrics",
            Self::ReloadAsset { .. } => "reload_asset",
            Self::ReloadResult(_) => "reload_result",
            Self::CaptureStateSnapshot { .. } => "capture_state_snapshot",
            Self::StateSnapshot { .. } => "state_snapshot",
            Self::RestoreStateSnapshot { .. } => "restore_state_snapshot",
            Self::StateRestored { .. } => "state_restored",
            Self::Other(v) => v.get("type").and_then(Value::as_str).unwrap_or("unknown"),
        }
    }
}
