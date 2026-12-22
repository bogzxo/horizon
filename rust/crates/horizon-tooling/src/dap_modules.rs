//! The modules a debuggee has loaded, as the debug adapter reports them. A port of
//! Horizon.Tooling's `DebugSession.Modules`: a snapshot asked for with the `modules` request, kept
//! in step with the adapter's `module` events (new, changed, removed), so an event that arrives
//! while the snapshot is being asked for is not lost to the older snapshot.

use std::collections::HashMap;

use serde_json::Value;

use crate::bounded::BoundedMap;

/// The most modules kept. A list longer than this is read only as far as it goes.
pub const MOST_MODULES: usize = 65_536;

/// A DAP module id. A number and a string that spell the same are not the same module.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DebugModuleId {
    pub value: String,
    pub numeric: bool,
}

impl DebugModuleId {
    /// The id a DAP `id` field says, `None` for anything that is not a string or a number.
    pub fn from_json(id: &Value) -> Option<Self> {
        match id {
            Value::String(text) => Some(Self {
                value: text.clone(),
                numeric: false,
            }),
            Value::Number(number) => {
                // 1 and 1.0 are the same module, a large integer is kept as it is
                let value = match number.as_f64() {
                    Some(float)
                        if number.is_f64() && float.fract() == 0.0 && float.abs() < 1e15 =>
                    {
                        format!("{}", float as i64)
                    }
                    _ => number.to_string(),
                };
                Some(Self {
                    value,
                    numeric: true,
                })
            }
            _ => None,
        }
    }
}

/// What the adapter says of a module. An empty text and a `None` flag are what it did not report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugModule {
    pub id: DebugModuleId,
    pub name: String,
    pub path: String,
    pub symbol_status: String,
    pub symbol_file_path: String,
    pub version: String,
    pub address_range: String,
    pub date_time_stamp: String,
    pub optimized: Option<bool>,
    pub user_code: Option<bool>,
}

impl DebugModule {
    /// Reads a module, what it does not say kept from `previous`. `None` for one without a name.
    pub fn from_json(
        item: &Value,
        id: DebugModuleId,
        previous: Option<&DebugModule>,
    ) -> Option<Self> {
        let text = |name: &str, fallback: Option<&str>| -> String {
            match item.get(name) {
                Some(value) => value.as_str().unwrap_or("").to_owned(),
                None => fallback.unwrap_or("").to_owned(),
            }
        };
        let flag = |name: &str, fallback: Option<bool>| -> Option<bool> {
            match item.get(name) {
                None => fallback,
                Some(value) => value.as_bool(),
            }
        };
        let name = text("name", previous.map(|p| p.name.as_str()));
        if name.is_empty() {
            return None;
        }
        Some(Self {
            id,
            name,
            path: text("path", previous.map(|p| p.path.as_str())),
            symbol_status: text("symbolStatus", previous.map(|p| p.symbol_status.as_str())),
            symbol_file_path: text(
                "symbolFilePath",
                previous.map(|p| p.symbol_file_path.as_str()),
            ),
            version: text("version", previous.map(|p| p.version.as_str())),
            address_range: text("addressRange", previous.map(|p| p.address_range.as_str())),
            date_time_stamp: text(
                "dateTimeStamp",
                previous.map(|p| p.date_time_stamp.as_str()),
            ),
            optimized: flag("isOptimized", previous.and_then(|p| p.optimized)),
            user_code: flag("isUserCode", previous.and_then(|p| p.user_code)),
        })
    }
}

/// A snapshot being asked for, to say which module events are newer than it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModulesRefresh {
    request: u64,
    events: u64,
}

/// The modules loaded, with a revision that moves whenever they change.
#[derive(Debug)]
pub struct DebugModules {
    loaded: HashMap<DebugModuleId, DebugModule>,
    // When each module last changed by an event, an unload too, to keep what is newer than a snapshot
    changes: BoundedMap<DebugModuleId, u64>,
    events: u64,
    request: u64,
    revision: u64,
}

impl Default for DebugModules {
    fn default() -> Self {
        Self::new()
    }
}

impl DebugModules {
    pub fn new() -> Self {
        Self {
            loaded: HashMap::new(),
            changes: BoundedMap::new(MOST_MODULES),
            events: 0,
            request: 0,
            revision: 0,
        }
    }

    /// How many modules are loaded.
    pub fn len(&self) -> usize {
        self.loaded.len()
    }

    pub fn is_empty(&self) -> bool {
        self.loaded.is_empty()
    }

    /// Moves whenever the loaded modules change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The loaded modules by name, then path, then id.
    pub fn list(&self) -> Vec<DebugModule> {
        let mut modules: Vec<DebugModule> = self.loaded.values().cloned().collect();
        modules.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
                .then_with(|| a.id.value.cmp(&b.id.value))
        });
        modules
    }

    pub fn get(&self, id: &DebugModuleId) -> Option<&DebugModule> {
        self.loaded.get(id)
    }

    /// Begins asking for a snapshot. A newer snapshot asked for makes this one stale.
    pub fn begin_refresh(&mut self) -> ModulesRefresh {
        self.request += 1;
        ModulesRefresh {
            request: self.request,
            events: self.events,
        }
    }

    /// Takes in the answer to `modules`. `Ok(true)` when it is the current snapshot and was applied
    /// (with the events that came after it), `Ok(false)` when a newer one was asked for or the
    /// session was cleared since, `Err` for an answer with no list of modules.
    pub fn finish_refresh(
        &mut self,
        refresh: ModulesRefresh,
        body: Option<&Value>,
    ) -> Result<bool, &'static str> {
        let list = body
            .and_then(|body| body.get("modules"))
            .and_then(Value::as_array)
            .ok_or("The debugger did not return a module list.")?;
        let mut snapshot: HashMap<DebugModuleId, DebugModule> = HashMap::new();
        for item in list.iter().take(MOST_MODULES) {
            if let Some(id) = item.get("id").and_then(DebugModuleId::from_json)
                && let Some(module) = DebugModule::from_json(item, id.clone(), None)
            {
                snapshot.insert(id, module);
            }
        }
        if refresh.request != self.request {
            return Ok(false);
        }
        // Events are newer than the snapshot, their replacements and unloads win over it
        for (id, changed) in self.changes.iter() {
            if *changed > refresh.events {
                match self.loaded.get(id) {
                    Some(current) => {
                        snapshot.insert(id.clone(), current.clone());
                    }
                    None => {
                        snapshot.remove(id);
                    }
                }
            }
        }
        if snapshot != self.loaded {
            self.loaded = snapshot;
            self.revision += 1;
        }
        Ok(true)
    }

    /// Takes in a `module` event.
    pub fn changed(&mut self, body: Option<&Value>) {
        let Some(body) = body else {
            return;
        };
        let Some(item) = body.get("module").filter(|m| m.is_object()) else {
            return;
        };
        let Some(id) = item.get("id").and_then(DebugModuleId::from_json) else {
            return;
        };
        match body.get("reason").and_then(Value::as_str) {
            Some("removed") => {
                self.events += 1;
                self.changes.insert(id.clone(), self.events);
                if self.loaded.remove(&id).is_some() {
                    self.revision += 1;
                }
            }
            Some("new" | "changed") => {
                let previous = self.loaded.get(&id).cloned();
                let Some(module) = DebugModule::from_json(item, id.clone(), previous.as_ref())
                else {
                    return;
                };
                self.events += 1;
                self.changes.insert(id.clone(), self.events);
                if previous.as_ref() != Some(&module) {
                    if self.loaded.len() < MOST_MODULES || previous.is_some() {
                        self.loaded.insert(id, module);
                        self.revision += 1;
                    }
                }
            }
            _ => {}
        }
    }

    /// Forgets everything, for a session that ended. A snapshot being asked for is stale after this.
    pub fn clear(&mut self) {
        self.request += 1;
        self.loaded.clear();
        self.changes.clear();
        self.revision += 1;
    }
}
