use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A portable snapshot payload exchanged by capture/restore snapshot messages.
///
/// The engine owns the concrete schema; the bridge keeps it as typed metadata
/// plus an opaque JSON payload so it can be transported and persisted safely.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshot {
    #[serde(default)]
    pub scene_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_generation: Option<i64>,
    #[serde(default)]
    pub payload: Value,
}

impl SceneSnapshot {
    pub fn new(scene_name: impl Into<String>, payload: Value) -> Self {
        Self {
            scene_name: scene_name.into(),
            scene_generation: None,
            payload,
        }
    }
}

/// Portable profiler/frame timing snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilerSnapshot {
    pub fps: f64,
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
}
