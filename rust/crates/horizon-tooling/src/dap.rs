use std::fmt;
use std::io;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DapMessage {
    pub seq: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl DapMessage {
    pub fn request(seq: i64, command: impl Into<String>, arguments: Option<Value>) -> Self {
        Self {
            seq,
            kind: "request".into(),
            command: Some(command.into()),
            arguments,
            event: None,
            body: None,
            request_seq: None,
            success: None,
            message: None,
        }
    }

    pub fn response(
        seq: i64,
        request_seq: i64,
        command: impl Into<String>,
        success: bool,
        body: Option<Value>,
        message: Option<String>,
    ) -> Self {
        Self {
            seq,
            kind: "response".into(),
            command: Some(command.into()),
            arguments: None,
            event: None,
            body,
            request_seq: Some(request_seq),
            success: Some(success),
            message,
        }
    }

    pub fn event(seq: i64, event: impl Into<String>, body: Option<Value>) -> Self {
        Self {
            seq,
            kind: "event".into(),
            command: None,
            arguments: None,
            event: Some(event.into()),
            body,
            request_seq: None,
            success: None,
            message: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DapEvent {
    pub event: String,
    pub body: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DapFailure {
    pub command: String,
    pub message: String,
}

impl fmt::Display for DapFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DAP {} failed: {}", self.command, self.message)
    }
}

impl std::error::Error for DapFailure {}

#[derive(Debug)]
pub enum DapError {
    Io(io::Error),
    Json(serde_json::Error),
    Closed,
    Failed(DapFailure),
    Protocol(String),
}

impl fmt::Display for DapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Json(e) => write!(f, "JSON error: {e}"),
            Self::Closed => f.write_str("the debugger has gone"),
            Self::Failed(e) => write!(f, "{e}"),
            Self::Protocol(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for DapError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Json(e) => Some(e),
            Self::Failed(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for DapError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
impl From<serde_json::Error> for DapError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Parses a DAP message, tolerating invalid UTF-8 by replacing it (matches C# Utf8Only).
pub fn parse_dap_message(bytes: &[u8]) -> Result<DapMessage, DapError> {
    let text = String::from_utf8_lossy(bytes);
    Ok(serde_json::from_str::<DapMessage>(&text)?)
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::framing::{ContentLengthReader, ContentLengthWriter};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;

    type PendingSender = mpsc::Sender<Result<Option<Value>, DapError>>;

    /// Threaded Debug Adapter Protocol connection.
    pub struct DapConnection {
        writer: Arc<Mutex<ContentLengthWriter<Box<dyn std::io::Write + Send>>>>,
        pending: Arc<Mutex<HashMap<i64, (String, PendingSender)>>>,
        next_seq: AtomicI64,
        closed: Arc<AtomicBool>,
        on_event: Arc<Mutex<Option<Box<dyn Fn(DapEvent) + Send + Sync>>>>,
        on_closed: Arc<Mutex<Option<Box<dyn FnOnce(Option<String>) + Send>>>>,
    }

    impl fmt::Debug for DapConnection {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("DapConnection")
                .field("closed", &self.closed.load(Ordering::SeqCst))
                .field("next_seq", &self.next_seq.load(Ordering::SeqCst))
                .finish_non_exhaustive()
        }
    }

    impl DapConnection {
        pub fn new<R, W>(input: R, output: W) -> Self
        where
            R: std::io::Read + Send + 'static,
            W: std::io::Write + Send + 'static,
        {
            let writer = Arc::new(Mutex::new(ContentLengthWriter::new(
                Box::new(output) as Box<dyn std::io::Write + Send>
            )));
            let pending: Arc<Mutex<HashMap<i64, (String, PendingSender)>>> =
                Arc::new(Mutex::new(HashMap::new()));
            let closed = Arc::new(AtomicBool::new(false));
            let on_event: Arc<Mutex<Option<Box<dyn Fn(DapEvent) + Send + Sync>>>> =
                Arc::new(Mutex::new(None));
            let on_closed: Arc<Mutex<Option<Box<dyn FnOnce(Option<String>) + Send>>>> =
                Arc::new(Mutex::new(None));

            let conn = Self {
                writer: writer.clone(),
                pending: pending.clone(),
                next_seq: AtomicI64::new(0),
                closed: closed.clone(),
                on_event: on_event.clone(),
                on_closed: on_closed.clone(),
            };

            thread::Builder::new()
                .name("debug-adapter-reader".into())
                .spawn(move || {
                    let mut reader = ContentLengthReader::new(input);
                    let mut err: Option<String> = None;
                    let mut response_seq: i64 = 1_000_000;
                    loop {
                        if closed.load(Ordering::SeqCst) {
                            break;
                        }
                        match reader.read_headers(true) {
                            Ok(Some(length)) => {
                                let body = if length < 0 {
                                    Some(Vec::new())
                                } else {
                                    match reader.read_body(length as usize) {
                                        Ok(Some(b)) => Some(b.to_vec()),
                                        Ok(None) => None,
                                        Err(e) => {
                                            if !closed.load(Ordering::SeqCst) {
                                                err = Some(e.to_string());
                                            }
                                            break;
                                        }
                                    }
                                };
                                let Some(body) = body else {
                                    break;
                                };
                                if body.is_empty() {
                                    continue;
                                }
                                let msg = match parse_dap_message(&body) {
                                    Ok(m) => m,
                                    Err(_) => continue,
                                };
                                response_seq += 1;
                                dispatch(msg, &pending, &writer, &on_event, &closed, response_seq);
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
                    close_state(&closed, &pending, &on_closed, err);
                })
                .expect("spawn dap reader");

            conn
        }

        pub fn is_closed(&self) -> bool {
            self.closed.load(Ordering::SeqCst)
        }

        pub fn on_event<F>(&self, handler: F)
        where
            F: Fn(DapEvent) + Send + Sync + 'static,
        {
            *self.on_event.lock().unwrap() = Some(Box::new(handler));
        }

        pub fn on_closed<F>(&self, handler: F)
        where
            F: FnOnce(Option<String>) + Send + 'static,
        {
            *self.on_closed.lock().unwrap() = Some(Box::new(handler));
        }

        pub fn request(
            &self,
            command: impl Into<String>,
            arguments: Option<Value>,
        ) -> Result<Option<Value>, DapError> {
            if self.is_closed() {
                return Err(DapError::Closed);
            }
            let command = command.into();
            let seq = self.next_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let (tx, rx) = mpsc::channel();
            self.pending
                .lock()
                .unwrap()
                .insert(seq, (command.clone(), tx));
            let msg = DapMessage::request(seq, command.clone(), arguments);
            if let Err(e) = self.send(&msg) {
                self.pending.lock().unwrap().remove(&seq);
                return Err(e);
            }
            match rx.recv() {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(DapError::Closed),
            }
        }

        fn send(&self, message: &DapMessage) -> Result<(), DapError> {
            if self.is_closed() {
                return Err(DapError::Closed);
            }
            let mut writer = self.writer.lock().unwrap();
            if self.is_closed() {
                return Err(DapError::Closed);
            }
            let value = serde_json::to_value(message)?;
            writer.write_message(&value)?;
            Ok(())
        }

        pub fn dispose(&self) {
            close_state(&self.closed, &self.pending, &self.on_closed, None);
        }
    }

    fn dispatch(
        msg: DapMessage,
        pending: &Arc<Mutex<HashMap<i64, (String, PendingSender)>>>,
        writer: &Arc<Mutex<ContentLengthWriter<Box<dyn std::io::Write + Send>>>>,
        on_event: &Arc<Mutex<Option<Box<dyn Fn(DapEvent) + Send + Sync>>>>,
        closed: &Arc<AtomicBool>,
        response_seq: i64,
    ) {
        match msg.kind.as_str() {
            "response" => {
                if let Some(req_seq) = msg.request_seq {
                    if let Some((command, tx)) = pending.lock().unwrap().remove(&req_seq) {
                        if msg.success.unwrap_or(false) {
                            let _ = tx.send(Ok(msg.body));
                        } else {
                            let _ = tx.send(Err(DapError::Failed(DapFailure {
                                command,
                                message: msg.message.unwrap_or_else(|| "it didn't go".into()),
                            })));
                        }
                    }
                }
            }
            "event" => {
                let handler = on_event.lock().unwrap();
                if let Some(handler) = handler.as_ref() {
                    handler(DapEvent {
                        event: msg.event.unwrap_or_default(),
                        body: msg.body,
                    });
                }
            }
            "request" => {
                // Reverse request not supported; answer failure like C# does.
                let response = DapMessage::response(
                    response_seq,
                    msg.seq,
                    msg.command.unwrap_or_default(),
                    false,
                    None,
                    Some("not done here".into()),
                );
                if !closed.load(Ordering::SeqCst) {
                    if let Ok(mut w) = writer.lock() {
                        let _ =
                            w.write_message(&serde_json::to_value(response).unwrap_or(Value::Null));
                    }
                }
            }
            _ => {}
        }
    }

    fn close_state(
        closed: &Arc<AtomicBool>,
        pending: &Arc<Mutex<HashMap<i64, (String, PendingSender)>>>,
        on_closed: &Arc<Mutex<Option<Box<dyn FnOnce(Option<String>) + Send>>>>,
        reason: Option<String>,
    ) {
        if closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut map = pending.lock().unwrap();
        for (_, (_, tx)) in map.drain() {
            let _ = tx.send(Err(DapError::Closed));
        }
        drop(map);
        if let Some(handler) = on_closed.lock().unwrap().take() {
            handler(reason);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::DapConnection;
