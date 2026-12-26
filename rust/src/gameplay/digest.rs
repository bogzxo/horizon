//! A canonical byte image of everything a tick can change: the world snapshot, the script heap
//! reachable from the host's anchor, the pending coroutines and the line counters. Two runs that
//! produce the same bytes are in the same state, which is what rewinding must give back.

use std::{collections::HashMap, fmt::Write as _};

use hidl_runtime::Value;
use horizon_scene::World;

use super::host::{GameplayError, GameplayHost};

impl GameplayHost {
    /// `World` + VM state as bytes: equal bytes, equal state.
    pub fn state_digest(&self, world: &World) -> Result<Vec<u8>, GameplayError> {
        let snapshot = world
            .snapshot(self.codecs())
            .map_err(|e| GameplayError::Snapshot(e.to_string()))?;
        let mut out = Vec::new();
        out.extend_from_slice(b"WORLD\0");
        out.extend_from_slice(snapshot.as_bytes());
        out.extend_from_slice(b"\0VM\0");
        out.extend_from_slice(self.vm_image()?.as_bytes());
        Ok(out)
    }

    /// Just the VM half of [`state_digest`](Self::state_digest), as readable text.
    pub fn vm_image(&self) -> Result<String, GameplayError> {
        let mut text = String::new();
        let mut seen = HashMap::new();
        let _ = writeln!(text, "tick {}", self.tick());
        self.walk(&Value::Object(self.anchor_handle()), &mut seen, &mut text, 0);
        text.push_str(&self.suspended_image());
        let counts = self
            .ring()
            .get(self.tick())
            .map(|entry| entry.lines.clone())
            .unwrap_or_else(|| self.line_counts());
        for count in counts {
            let _ = writeln!(
                text,
                "line {}:{} x{} steps{} allocs{}",
                count.path, count.line, count.executions, count.steps, count.allocations
            );
        }
        Ok(text)
    }

    fn walk(&self, value: &Value, seen: &mut HashMap<String, usize>, out: &mut String, depth: usize) {
        let heap = self.vm().heap();
        macro_rules! reference {
            ($handle:expr, $kind:literal) => {{
                let key = format!("{:?}", $handle);
                // Handles differ between a run and its restore; first-visit order does not.
                let next = seen.len();
                if let Some(index) = seen.get(&key) {
                    let _ = write!(out, "&{index}");
                    return;
                }
                seen.insert(key, next);
                let _ = write!(out, "{}#{next}", $kind);
            }};
        }
        if depth > 64 {
            out.push_str("<deep>");
            return;
        }
        match value {
            Value::Object(h) => {
                // Compiled code may copy a case of an enum where the interpreter
                // shares it, and no script can tell. So it counts by what it holds.
                match heap.variant_tag(*h) {
                    Some(tag) if tag & hidl_runtime::CLASS_TAG == 0 => {
                        let _ = write!(out, "case {tag}");
                    }
                    _ => reference!(h, "object"),
                }
                out.push('{');
                if let Ok(fields) = heap.object(*h) {
                    for (name, field) in fields.iter() {
                        let _ = write!(out, "{}:", name.as_str());
                        self.walk(field, seen, out, depth + 1);
                        out.push(',');
                    }
                }
                out.push('}');
            }
            Value::Map(h) => {
                reference!(h, "map");
                out.push('{');
                if let Ok(fields) = heap.map(*h) {
                    for (name, field) in fields.iter() {
                        let _ = write!(out, "{}:", name.as_str());
                        self.walk(field, seen, out, depth + 1);
                        out.push(',');
                    }
                }
                out.push('}');
            }
            Value::List(h) | Value::Tuple(h) => {
                reference!(h, "list");
                out.push('[');
                if let Ok(items) = heap.list(*h) {
                    for item in items {
                        self.walk(item, seen, out, depth + 1);
                        out.push(',');
                    }
                }
                out.push(']');
            }
            Value::Cell(h) => {
                reference!(h, "cell");
                if let Ok(inner) = heap.cell(*h) {
                    self.walk(inner, seen, out, depth + 1);
                }
            }
            Value::Closure(h) => {
                reference!(h, "closure");
            }
            Value::Coroutine(h) => {
                reference!(h, "coroutine");
                let _ = write!(out, "{:?}", self.vm().timer_delay(*h));
            }
            Value::Task(h) => {
                reference!(h, "task");
                if let Ok(task) = heap.task(*h) {
                    let (ends, stands) = (self.vm().task_is_done(task.id), self.vm().stands_still(task.id));
                    let _ = write!(out, "{:?} {ends} {stands}", task.id);
                }
            }
            Value::Buffer(h) => {
                reference!(h, "buffer");
                if let Ok(buffer) = heap.buffer(*h) {
                    let _ = write!(out, "{:?}", buffer.bytes);
                }
            }
            Value::Frozen(h) => {
                reference!(h, "frozen");
            }
            Value::Text(t) => {
                let _ = write!(out, "{:?}", t.as_str());
            }
            other => {
                let _ = write!(out, "{other:?}");
            }
        }
    }
}
