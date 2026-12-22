use serde_json::Value;

/// Helpers for reading JSON numbers defensively, matching Horizon.Tooling's
/// tolerant numeric handling for protocol payloads.
pub trait JsonNumberExt {
    fn as_i32_clamped(&self, fallback: i32) -> i32;
    fn as_u64_clamped(&self, fallback: u64) -> u64;
}

impl JsonNumberExt for Value {
    fn as_i32_clamped(&self, fallback: i32) -> i32 {
        match self {
            Value::Number(n) => {
                if let Some(v) = n.as_i64() {
                    v.clamp(i32::MIN as i64, i32::MAX as i64) as i32
                } else if let Some(v) = n.as_u64() {
                    if v > i32::MAX as u64 {
                        i32::MAX
                    } else {
                        v as i32
                    }
                } else if let Some(v) = n.as_f64() {
                    if v.is_nan() {
                        fallback
                    } else {
                        v.clamp(i32::MIN as f64, i32::MAX as f64) as i32
                    }
                } else {
                    fallback
                }
            }
            _ => fallback,
        }
    }

    fn as_u64_clamped(&self, fallback: u64) -> u64 {
        match self {
            Value::Number(n) => {
                if let Some(v) = n.as_u64() {
                    v
                } else if let Some(v) = n.as_i64() {
                    if v < 0 { 0 } else { v as u64 }
                } else if let Some(v) = n.as_f64() {
                    if v.is_nan() || v < 0.0 {
                        fallback
                    } else if v >= u64::MAX as f64 {
                        u64::MAX
                    } else {
                        v as u64
                    }
                } else {
                    fallback
                }
            }
            _ => fallback,
        }
    }
}

pub fn json_i32(value: Option<&Value>, fallback: i32) -> i32 {
    value
        .map(|v| v.as_i32_clamped(fallback))
        .unwrap_or(fallback)
}
