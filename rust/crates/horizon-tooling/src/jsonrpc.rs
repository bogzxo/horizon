use std::collections::BTreeMap;
use std::fmt;
use std::io;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// JSON-RPC request/response identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcId {
    I64(i64),
    String(String),
}

impl From<i64> for JsonRpcId {
    fn from(value: i64) -> Self {
        Self::I64(value)
    }
}

impl From<i32> for JsonRpcId {
    fn from(value: i32) -> Self {
        Self::I64(value as i64)
    }
}

impl fmt::Display for JsonRpcId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::I64(v) => write!(f, "{v}"),
            Self::String(v) => f.write_str(v),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JSON-RPC error {}: {}", self.code, self.message)
    }
}

impl std::error::Error for RemoteError {}

#[derive(Debug, Clone, PartialEq)]
pub enum JsonRpcMessage {
    Request {
        id: JsonRpcId,
        method: String,
        params: Option<Value>,
    },
    Notification {
        method: String,
        params: Option<Value>,
    },
    Response {
        id: JsonRpcId,
        result: Option<Value>,
        error: Option<RemoteError>,
    },
}

#[derive(Debug)]
pub enum JsonRpcError {
    Io(io::Error),
    Json(serde_json::Error),
    Closed,
    Remote(RemoteError),
    Protocol(String),
}

impl fmt::Display for JsonRpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Json(e) => write!(f, "JSON error: {e}"),
            Self::Closed => f.write_str("the connection was closed"),
            Self::Remote(e) => write!(f, "{e}"),
            Self::Protocol(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for JsonRpcError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Json(e) => Some(e),
            Self::Remote(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for JsonRpcError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for JsonRpcError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl JsonRpcMessage {
    pub fn parse(bytes: &[u8]) -> Result<Self, JsonRpcError> {
        let value: Value = serde_json::from_slice(bytes)?;
        Self::from_value(value)
    }

    pub fn from_value(value: Value) -> Result<Self, JsonRpcError> {
        let obj = value
            .as_object()
            .ok_or_else(|| JsonRpcError::Protocol("JSON-RPC message must be an object".into()))?;
        let method = obj
            .get("method")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let id = obj.get("id").and_then(parse_id);
        let params = obj.get("params").cloned().filter(|v| !v.is_null());

        match (method, id) {
            (Some(method), Some(id)) => Ok(Self::Request { id, method, params }),
            (Some(method), None) => Ok(Self::Notification { method, params }),
            (None, Some(id)) => {
                let error = obj.get("error").and_then(parse_remote_error);
                let result = obj.get("result").cloned().filter(|v| !v.is_null());
                Ok(Self::Response { id, result, error })
            }
            (None, None) => Err(JsonRpcError::Protocol(
                "message has neither method nor id".into(),
            )),
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            Self::Request { id, method, params } => {
                let mut obj = serde_json::Map::new();
                obj.insert("jsonrpc".into(), Value::String("2.0".into()));
                obj.insert("id".into(), id_to_value(id));
                obj.insert("method".into(), Value::String(method.clone()));
                if let Some(params) = params {
                    obj.insert("params".into(), params.clone());
                }
                Value::Object(obj)
            }
            Self::Notification { method, params } => {
                let mut obj = serde_json::Map::new();
                obj.insert("jsonrpc".into(), Value::String("2.0".into()));
                obj.insert("method".into(), Value::String(method.clone()));
                if let Some(params) = params {
                    obj.insert("params".into(), params.clone());
                }
                Value::Object(obj)
            }
            Self::Response { id, result, error } => {
                let mut obj = serde_json::Map::new();
                obj.insert("jsonrpc".into(), Value::String("2.0".into()));
                obj.insert("id".into(), id_to_value(id));
                if let Some(error) = error {
                    obj.insert(
                        "error".into(),
                        serde_json::json!({
                            "code": error.code,
                            "message": error.message,
                            "data": error.data,
                        }),
                    );
                } else {
                    obj.insert("result".into(), result.clone().unwrap_or(Value::Null));
                }
                Value::Object(obj)
            }
        }
    }
}

fn id_to_value(id: &JsonRpcId) -> Value {
    match id {
        JsonRpcId::I64(v) => Value::Number((*v).into()),
        JsonRpcId::String(v) => Value::String(v.clone()),
    }
}

fn parse_id(value: &Value) -> Option<JsonRpcId> {
    match value {
        Value::Number(n) => n.as_i64().map(JsonRpcId::I64),
        Value::String(s) => Some(JsonRpcId::String(s.clone())),
        _ => None,
    }
}

fn parse_remote_error(value: &Value) -> Option<RemoteError> {
    let obj = value.as_object()?;
    Some(RemoteError {
        code: obj.get("code").and_then(Value::as_i64).unwrap_or(0),
        message: obj
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("no reason given")
            .to_owned(),
        data: obj.get("data").cloned().filter(|v| !v.is_null()),
    })
}

/// Tracks pending outbound requests and correlates inbound responses.
#[derive(Debug, Default)]
pub struct ResponseCorrelator {
    next_id: i64,
    pending: BTreeMap<JsonRpcId, String>,
}

impl ResponseCorrelator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn next_id(&mut self) -> JsonRpcId {
        self.next_id += 1;
        JsonRpcId::I64(self.next_id)
    }

    pub fn register(&mut self, id: JsonRpcId, method: impl Into<String>) {
        self.pending.insert(id, method.into());
    }

    pub fn complete(&mut self, id: &JsonRpcId) -> Option<String> {
        self.pending.remove(id)
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn drain(&mut self) -> Vec<(JsonRpcId, String)> {
        std::mem::take(&mut self.pending).into_iter().collect()
    }
}

/// A synchronous JSON-RPC codec over framed streams.
pub struct JsonRpcCodec<R, W> {
    reader: crate::framing::ContentLengthReader<R>,
    writer: crate::framing::ContentLengthWriter<W>,
}

impl<R: std::io::Read, W: std::io::Write> JsonRpcCodec<R, W> {
    pub fn new(reader: R, writer: W) -> Self {
        Self {
            reader: crate::framing::ContentLengthReader::new(reader),
            writer: crate::framing::ContentLengthWriter::new(writer),
        }
    }

    pub fn read_message(&mut self) -> Result<Option<JsonRpcMessage>, JsonRpcError> {
        let Some(body) = self.reader.read_message(false)? else {
            return Ok(None);
        };
        if body.is_empty() {
            return Err(JsonRpcError::Protocol("empty JSON-RPC message".into()));
        }
        Ok(Some(JsonRpcMessage::parse(&body)?))
    }

    pub fn write_message(&mut self, message: &JsonRpcMessage) -> Result<(), JsonRpcError> {
        let value = message.to_value();
        self.writer.write_message(&value)?;
        Ok(())
    }

    pub fn write_notification(
        &mut self,
        method: impl Into<String>,
        params: Option<Value>,
    ) -> Result<(), JsonRpcError> {
        self.write_message(&JsonRpcMessage::Notification {
            method: method.into(),
            params,
        })
    }

    pub fn write_request(
        &mut self,
        id: JsonRpcId,
        method: impl Into<String>,
        params: Option<Value>,
    ) -> Result<(), JsonRpcError> {
        self.write_message(&JsonRpcMessage::Request {
            id,
            method: method.into(),
            params,
        })
    }

    pub fn write_response(
        &mut self,
        id: JsonRpcId,
        result: Option<Value>,
        error: Option<RemoteError>,
    ) -> Result<(), JsonRpcError> {
        self.write_message(&JsonRpcMessage::Response { id, result, error })
    }

    pub fn into_parts(
        self,
    ) -> (
        crate::framing::ContentLengthReader<R>,
        crate::framing::ContentLengthWriter<W>,
    ) {
        (self.reader, self.writer)
    }
}

// Native threaded connection -------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::framing::{ContentLengthReader, ContentLengthWriter};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;

    type PendingSender = mpsc::Sender<Result<Value, JsonRpcError>>;

    /// Threaded JSON-RPC 2.0 connection, mirroring Horizon.Tooling's
    /// JsonRpcConnection behavior for engine tooling.
    pub struct JsonRpcConnection {
        writer: Arc<Mutex<ContentLengthWriter<Box<dyn std::io::Write + Send>>>>,
        pending: Arc<Mutex<HashMap<JsonRpcId, PendingSender>>>,
        next_id: AtomicI64,
        closed: Arc<AtomicBool>,
        on_notification: Arc<Mutex<Option<Box<dyn Fn(String, Option<Value>) + Send + Sync>>>>,
        on_request:
            Arc<Mutex<Option<Box<dyn Fn(String, Option<Value>) -> Option<Value> + Send + Sync>>>>,
        on_closed: Arc<Mutex<Option<Box<dyn FnOnce(Option<String>) + Send>>>>,
        closed_reason: Arc<Mutex<Option<String>>>,
    }

    impl fmt::Debug for JsonRpcConnection {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("JsonRpcConnection")
                .field("closed", &self.closed.load(Ordering::SeqCst))
                .field("next_id", &self.next_id.load(Ordering::SeqCst))
                .finish_non_exhaustive()
        }
    }

    impl JsonRpcConnection {
        pub fn new<R, W>(input: R, output: W) -> Self
        where
            R: std::io::Read + Send + 'static,
            W: std::io::Write + Send + 'static,
        {
            let writer = Arc::new(Mutex::new(ContentLengthWriter::new(
                Box::new(output) as Box<dyn std::io::Write + Send>
            )));
            let pending: Arc<Mutex<HashMap<JsonRpcId, PendingSender>>> =
                Arc::new(Mutex::new(HashMap::new()));
            let closed = Arc::new(AtomicBool::new(false));
            let on_notification: Arc<
                Mutex<Option<Box<dyn Fn(String, Option<Value>) + Send + Sync>>>,
            > = Arc::new(Mutex::new(None));
            let on_request: Arc<
                Mutex<Option<Box<dyn Fn(String, Option<Value>) -> Option<Value> + Send + Sync>>>,
            > = Arc::new(Mutex::new(None));
            let on_closed: Arc<Mutex<Option<Box<dyn FnOnce(Option<String>) + Send>>>> =
                Arc::new(Mutex::new(None));
            let closed_reason = Arc::new(Mutex::new(None));

            let conn = Self {
                writer: writer.clone(),
                pending: pending.clone(),
                next_id: AtomicI64::new(0),
                closed: closed.clone(),
                on_notification: on_notification.clone(),
                on_request: on_request.clone(),
                on_closed: on_closed.clone(),
                closed_reason: closed_reason.clone(),
            };

            thread::Builder::new()
                .name("json-rpc-reader".into())
                .spawn(move || {
                    let mut reader = ContentLengthReader::new(input);
                    let mut err: Option<String> = None;
                    loop {
                        if closed.load(Ordering::SeqCst) {
                            break;
                        }
                        match reader.read_message(false) {
                            Ok(Some(body)) => {
                                if body.is_empty() {
                                    continue;
                                }
                                let msg = match JsonRpcMessage::parse(&body) {
                                    Ok(m) => m,
                                    Err(_) => continue,
                                };
                                dispatch_message(
                                    msg,
                                    &pending,
                                    &writer,
                                    &on_notification,
                                    &on_request,
                                    &closed,
                                );
                            }
                            Ok(None) => break,
                            Err(e) => {
                                if !closed.load(Ordering::SeqCst) {
                                    err = Some(e.to_string());
                                }
                                break;
                            }
                        }
                    }
                    close_state(&closed, &pending, &on_closed, &closed_reason, err);
                })
                .expect("spawn json-rpc reader");

            conn
        }

        pub fn is_closed(&self) -> bool {
            self.closed.load(Ordering::SeqCst)
        }

        pub fn on_notification<F>(&self, handler: F)
        where
            F: Fn(String, Option<Value>) + Send + Sync + 'static,
        {
            *self.on_notification.lock().unwrap() = Some(Box::new(handler));
        }

        pub fn on_request<F>(&self, handler: F)
        where
            F: Fn(String, Option<Value>) -> Option<Value> + Send + Sync + 'static,
        {
            *self.on_request.lock().unwrap() = Some(Box::new(handler));
        }

        pub fn on_closed<F>(&self, handler: F)
        where
            F: FnOnce(Option<String>) + Send + 'static,
        {
            *self.on_closed.lock().unwrap() = Some(Box::new(handler));
        }

        pub fn notify(
            &self,
            method: impl Into<String>,
            params: Option<Value>,
        ) -> Result<(), JsonRpcError> {
            self.send(&JsonRpcMessage::Notification {
                method: method.into(),
                params,
            })
        }

        pub fn request(
            &self,
            method: impl Into<String>,
            params: Option<Value>,
        ) -> Result<Value, JsonRpcError> {
            if self.is_closed() {
                return Err(JsonRpcError::Closed);
            }
            let id = JsonRpcId::I64(self.next_id.fetch_add(1, Ordering::SeqCst) + 1);
            let (tx, rx) = mpsc::channel();
            self.pending.lock().unwrap().insert(id.clone(), tx);
            if let Err(e) = self.send(&JsonRpcMessage::Request {
                id: id.clone(),
                method: method.into(),
                params,
            }) {
                self.pending.lock().unwrap().remove(&id);
                return Err(e);
            }
            match rx.recv() {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(JsonRpcError::Closed),
            }
        }

        fn send(&self, message: &JsonRpcMessage) -> Result<(), JsonRpcError> {
            if self.is_closed() {
                return Err(JsonRpcError::Closed);
            }
            let mut writer = self.writer.lock().unwrap();
            if self.is_closed() {
                return Err(JsonRpcError::Closed);
            }
            writer.write_message(&message.to_value())?;
            Ok(())
        }

        /// Closes the connection and fails pending requests. Safe to call multiple times.
        pub fn dispose(&self) {
            close_state(
                &self.closed,
                &self.pending,
                &self.on_closed,
                &self.closed_reason,
                None,
            );
        }
    }

    impl Drop for JsonRpcConnection {
        fn drop(&mut self) {
            // Do not force-close here in a surprising way? C# Dispose closes.
            // Keep explicit dispose; drop is no-op to avoid double-close surprises in Arc clones.
        }
    }

    fn dispatch_message(
        msg: JsonRpcMessage,
        pending: &Arc<Mutex<HashMap<JsonRpcId, PendingSender>>>,
        writer: &Arc<Mutex<ContentLengthWriter<Box<dyn std::io::Write + Send>>>>,
        on_notification: &Arc<Mutex<Option<Box<dyn Fn(String, Option<Value>) + Send + Sync>>>>,
        on_request: &Arc<
            Mutex<Option<Box<dyn Fn(String, Option<Value>) -> Option<Value> + Send + Sync>>>,
        >,
        closed: &Arc<AtomicBool>,
    ) {
        match msg {
            JsonRpcMessage::Request { id, method, params } => {
                let result = {
                    let handler = on_request.lock().unwrap();
                    handler.as_ref().and_then(|h| h(method, params))
                };
                let response = JsonRpcMessage::Response {
                    id,
                    result,
                    error: None,
                };
                if !closed.load(Ordering::SeqCst) {
                    if let Ok(mut w) = writer.lock() {
                        let _ = w.write_message(&response.to_value());
                    }
                }
            }
            JsonRpcMessage::Notification { method, params } => {
                let handler = on_notification.lock().unwrap();
                if let Some(handler) = handler.as_ref() {
                    handler(method, params);
                }
            }
            JsonRpcMessage::Response { id, result, error } => {
                if let Some(tx) = pending.lock().unwrap().remove(&id) {
                    let _ = tx.send(match error {
                        Some(e) => Err(JsonRpcError::Remote(e)),
                        None => Ok(result.unwrap_or(Value::Null)),
                    });
                }
            }
        }
    }

    fn close_state(
        closed: &Arc<AtomicBool>,
        pending: &Arc<Mutex<HashMap<JsonRpcId, PendingSender>>>,
        on_closed: &Arc<Mutex<Option<Box<dyn FnOnce(Option<String>) + Send>>>>,
        closed_reason: &Arc<Mutex<Option<String>>>,
        reason: Option<String>,
    ) {
        if closed.swap(true, Ordering::SeqCst) {
            return;
        }
        {
            let mut guard = closed_reason.lock().unwrap();
            if guard.is_none() {
                *guard = reason.clone();
            }
        }
        let mut map = pending.lock().unwrap();
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(JsonRpcError::Closed));
        }
        drop(map);
        if let Some(handler) = on_closed.lock().unwrap().take() {
            handler(reason);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::JsonRpcConnection;
