//! Bounded, structured logging that behaves the same natively and in the browser.
//!
//! The C# engine logs through `Log.Info(..)` into a console and a `debug.log` written by a thread of its own. This is
//! the same shape with the limits spelled out:
//!
//! - A [`Logger`] turns a call into one [`LogRecord`] (level, target, message, `key = value` fields, time since the
//!   logger started, thread) and hands the same `Arc` to every [`LogSink`]. Nothing is formatted when the level is off,
//!   the macros ([`log_info!`](crate::log_info), [`log_fields!`](crate::log_fields) and friends) check first.
//! - Memory is bounded: the logger keeps the last [`Logger::DEFAULT_BUFFER`] records in a ring ([`LogBuffer`]) for a
//!   log drawer or a crash report, and the native [`BackgroundSink`] has a fixed queue that drops (and counts) what does
//!   not fit rather than make the caller wait for a disk or a terminal. [`FileSink`] caps its file and rotates it.
//! - Native builds write to stdout/stderr and a file from a writer thread, browser builds write to the JS console,
//!   there is no thread to spawn there so the console sink is called directly (the console does not block).
//! - [`install_log_facade`] routes the `log` crate (horizon_gpu, naga, winit, ..) into the same logger.
//!
//! Differences from `Horizon/Logging`: levels `Trace` and `Debug` sit below `Info` for the facade, the global logger
//! writes only to the console unless the host adds a [`FileSink`] (a library creating `debug.log` in the working
//! directory on the first message is surprising, and the browser has no working directory), and nothing here sleeps on
//! drop beyond a bounded flush.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt::{self, Display, Write as _};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How serious a message is. Anything below the logger's minimum level is thrown away before it is formatted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum LogLevel {
    Trace = 0,
    Debug = 1,
    #[default]
    Info = 2,
    /// The good news, shown green on a terminal.
    Success = 3,
    Warning = 4,
    Error = 5,
    /// The kind of failure there is no carrying on from.
    Fatal = 6,
}

impl LogLevel {
    pub fn name(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Success => "OK",
            Self::Warning => "WARN",
            Self::Error => "ERROR",
            Self::Fatal => "FATAL",
        }
    }

    /// Reads a level from a word such as `debug` or `warn`, ignoring case.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "trace" => Some(Self::Trace),
            "debug" => Some(Self::Debug),
            "info" => Some(Self::Info),
            "success" | "ok" => Some(Self::Success),
            "warn" | "warning" => Some(Self::Warning),
            "error" => Some(Self::Error),
            "fatal" => Some(Self::Fatal),
            _ => None,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Trace,
            1 => Self::Debug,
            2 => Self::Info,
            3 => Self::Success,
            4 => Self::Warning,
            5 => Self::Error,
            _ => Self::Fatal,
        }
    }
}

impl Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One `key = value` pair of a structured record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogField {
    pub key: Cow<'static, str>,
    pub value: String,
}

/// One message, as every sink sees it.
#[derive(Clone, Debug)]
pub struct LogRecord {
    /// Counts up from 1 per logger, so a reader of the ring can tell what it missed.
    pub sequence: u64,
    pub level: LogLevel,
    /// Where it came from, a module path or a subsystem name.
    pub target: Cow<'static, str>,
    pub message: String,
    pub fields: Vec<LogField>,
    /// Time since the logger was made, on the monotonic clock.
    pub elapsed: Duration,
    /// Wall clock, milliseconds since the Unix epoch (0 when the clock is before it).
    pub unix_millis: u64,
    /// The name of the thread that logged it, when it has one.
    pub thread: Option<String>,
}

fn push_field_value(out: &mut String, value: &str) {
    if !value.is_empty() && !value.contains(|c: char| c.is_whitespace() || c == '"' || c == '=') {
        out.push_str(value);
    } else {
        let _ = write!(out, "{value:?}");
    }
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

impl LogRecord {
    /// `[   12.345] WARN  target: message key=value`
    pub fn format_text(&self) -> String {
        let mut out = String::with_capacity(48 + self.message.len());
        let _ = write!(
            out,
            "[{:>9.3}] {:<5} {}: {}",
            self.elapsed.as_secs_f64(),
            self.level.name(),
            self.target,
            self.message
        );
        for field in &self.fields {
            out.push(' ');
            out.push_str(&field.key);
            out.push('=');
            push_field_value(&mut out, &field.value);
        }
        out
    }

    /// One JSON object on one line, for tools that read logs.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(96 + self.message.len());
        let _ = write!(
            out,
            "{{\"seq\":{},\"t\":{:.6},\"unix_ms\":{},\"level\":",
            self.sequence,
            self.elapsed.as_secs_f64(),
            self.unix_millis
        );
        push_json_string(&mut out, self.level.name());
        out.push_str(",\"target\":");
        push_json_string(&mut out, &self.target);
        if let Some(thread) = &self.thread {
            out.push_str(",\"thread\":");
            push_json_string(&mut out, thread);
        }
        out.push_str(",\"message\":");
        push_json_string(&mut out, &self.message);
        if !self.fields.is_empty() {
            out.push_str(",\"fields\":{");
            for (i, field) in self.fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                push_json_string(&mut out, &field.key);
                out.push(':');
                push_json_string(&mut out, &field.value);
            }
            out.push('}');
        }
        out.push('}');
        out
    }
}

/// How a sink writes a record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogFormat {
    #[default]
    Text,
    JsonLines,
}

impl LogFormat {
    fn render(self, record: &LogRecord) -> String {
        match self {
            Self::Text => record.format_text(),
            Self::JsonLines => record.to_json(),
        }
    }
}

/// Somewhere records end up. Called on the thread that logged, so it must be quick and must not log or add sinks
/// itself (a record logged from inside a sink is dropped).
pub trait LogSink: Send + Sync {
    fn write(&self, record: &Arc<LogRecord>);

    /// Pushes out whatever the sink is holding back.
    fn flush(&self) {}

    /// Records the sink had to throw away because it could not keep up.
    fn dropped(&self) -> u64 {
        0
    }
}

/// A sink made of a closure, for a log drawer or a test.
pub struct FnSink<F: Fn(&LogRecord) + Send + Sync>(pub F);

impl<F: Fn(&LogRecord) + Send + Sync> LogSink for FnSink<F> {
    fn write(&self, record: &Arc<LogRecord>) {
        (self.0)(record);
    }
}

/// The last records, in a ring that drops the oldest when it is full.
pub struct LogBuffer {
    capacity: usize,
    records: Mutex<VecDeque<Arc<LogRecord>>>,
    evicted: AtomicU64,
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            capacity,
            records: Mutex::new(VecDeque::with_capacity(capacity.min(1024))),
            evicted: AtomicU64::new(0),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        locked(&self.records).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Records pushed out by newer ones since the buffer was made.
    pub fn evicted(&self) -> u64 {
        self.evicted.load(Ordering::Relaxed)
    }

    pub fn clear(&self) {
        locked(&self.records).clear();
    }

    /// Everything kept, oldest first.
    pub fn snapshot(&self) -> Vec<Arc<LogRecord>> {
        locked(&self.records).iter().cloned().collect()
    }

    /// The newest `count` records, oldest first.
    pub fn recent(&self, count: usize) -> Vec<Arc<LogRecord>> {
        let records = locked(&self.records);
        let skip = records.len().saturating_sub(count);
        records.iter().skip(skip).cloned().collect()
    }

    /// Records at `level` or above, newest `count`, oldest first.
    pub fn recent_at(&self, level: LogLevel, count: usize) -> Vec<Arc<LogRecord>> {
        let records = locked(&self.records);
        let mut found: Vec<_> = records
            .iter()
            .rev()
            .filter(|r| r.level >= level)
            .take(count)
            .cloned()
            .collect();
        found.reverse();
        found
    }
}

impl LogSink for LogBuffer {
    fn write(&self, record: &Arc<LogRecord>) {
        let mut records = locked(&self.records);
        if records.len() >= self.capacity {
            records.pop_front();
            self.evicted.fetch_add(1, Ordering::Relaxed);
        }
        records.push_back(record.clone());
    }
}

/// Writes to the terminal natively (stderr from warnings up, stdout below) and to the JS console in the browser.
/// A closed pipe is ignored, unlike `println!` it never panics.
#[derive(Clone, Copy, Debug, Default)]
pub struct ConsoleSink {
    pub format: LogFormat,
}

impl ConsoleSink {
    pub fn new(format: LogFormat) -> Self {
        Self { format }
    }
}

impl LogSink for ConsoleSink {
    fn write(&self, record: &Arc<LogRecord>) {
        let line = self.format.render(record);
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::io::Write;
            if record.level >= LogLevel::Warning {
                let _ = writeln!(std::io::stderr().lock(), "{line}");
            } else {
                let _ = writeln!(std::io::stdout().lock(), "{line}");
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let text = wasm_bindgen::JsValue::from_str(&line);
            match record.level {
                LogLevel::Trace | LogLevel::Debug => web_sys::console::debug_1(&text),
                LogLevel::Info | LogLevel::Success => web_sys::console::info_1(&text),
                LogLevel::Warning => web_sys::console::warn_1(&text),
                LogLevel::Error | LogLevel::Fatal => web_sys::console::error_1(&text),
            }
        }
    }

    fn flush(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::io::Write;
            let _ = std::io::stdout().flush();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{BackgroundSink, FileSink};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::{LogFormat, LogRecord, LogSink, locked};
    use std::fs::File;
    use std::io::{self, BufWriter, Write};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use web_time::{Duration, Instant};

    struct FileState {
        writer: Option<BufWriter<File>>,
        written: u64,
    }

    /// Writes records to a file, truncating it when it is opened and rotating it to `<name>.old` when it grows past
    /// the limit, so a long session cannot fill the disk. Wrap it in a [`BackgroundSink`] so the caller does not wait for
    /// the disk.
    pub struct FileSink {
        path: PathBuf,
        format: LogFormat,
        max_bytes: u64,
        state: Mutex<FileState>,
    }

    impl FileSink {
        /// The default size limit, 16 MiB.
        pub const DEFAULT_MAX_BYTES: u64 = 16 * 1024 * 1024;

        /// Opens (and truncates) `path`. If that fails, as it can when the file is locked by another process, a
        /// name with this process id in it is tried instead, like the C# logger does.
        pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
            let path = path.as_ref();
            let (file, path) = match File::create(path) {
                Ok(file) => (file, path.to_path_buf()),
                Err(first) => {
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "log".into());
                    let extension = path
                        .extension()
                        .map(|e| format!(".{}", e.to_string_lossy()))
                        .unwrap_or_default();
                    let taken =
                        path.with_file_name(format!("{stem}-{}{extension}", std::process::id()));
                    match File::create(&taken) {
                        Ok(file) => (file, taken),
                        Err(_) => return Err(first),
                    }
                }
            };
            Ok(Self {
                path,
                format: LogFormat::Text,
                max_bytes: Self::DEFAULT_MAX_BYTES,
                state: Mutex::new(FileState {
                    writer: Some(BufWriter::new(file)),
                    written: 0,
                }),
            })
        }

        pub fn with_format(mut self, format: LogFormat) -> Self {
            self.format = format;
            self
        }

        /// Rotates once the file would pass `max_bytes` (at least 4 KiB).
        pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
            self.max_bytes = max_bytes.max(4096);
            self
        }

        /// The file records go to.
        pub fn path(&self) -> &Path {
            &self.path
        }

        fn rotate(&self, state: &mut FileState) {
            if let Some(mut writer) = state.writer.take() {
                let _ = writer.flush();
            }
            let mut old = self.path.clone().into_os_string();
            old.push(".old");
            let old = PathBuf::from(old);
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&self.path, &old);
            state.writer = File::create(&self.path).ok().map(BufWriter::new);
            state.written = 0;
        }
    }

    impl LogSink for FileSink {
        fn write(&self, record: &Arc<LogRecord>) {
            let line = self.format.render(record);
            let mut state = locked(&self.state);
            if state.written + line.len() as u64 + 1 > self.max_bytes {
                self.rotate(&mut state);
            }
            let Some(writer) = state.writer.as_mut() else {
                return;
            };
            if writeln!(writer, "{line}").is_ok() {
                let added = line.len() as u64 + 1;
                state.written += added;
            }
        }

        fn flush(&self) {
            if let Some(writer) = locked(&self.state).writer.as_mut() {
                let _ = writer.flush();
            }
        }
    }

    /// Hands records to a thread of its own that writes them to `inner`, so logging never waits for a file or a
    /// terminal. The queue is fixed: when it is full a record is dropped and counted in [`LogSink::dropped`].
    pub struct BackgroundSink {
        sender: Option<SyncSender<Arc<LogRecord>>>,
        pending: Arc<AtomicU64>,
        dropped: AtomicU64,
        worker: Mutex<Option<JoinHandle<()>>>,
    }

    impl BackgroundSink {
        /// How long closing or flushing waits for the thread to catch up.
        pub const LONGEST_FLUSH: Duration = Duration::from_secs(2);
        pub const DEFAULT_QUEUE: usize = 4096;

        pub fn new(inner: Arc<dyn LogSink>, queue: usize) -> io::Result<Self> {
            let (sender, receiver) = sync_channel(queue.max(1));
            let pending = Arc::new(AtomicU64::new(0));
            let counted = pending.clone();
            let worker = std::thread::Builder::new()
                .name("horizon-log".into())
                .spawn(move || Self::work(&receiver, inner.as_ref(), &counted))?;
            Ok(Self {
                sender: Some(sender),
                pending,
                dropped: AtomicU64::new(0),
                worker: Mutex::new(Some(worker)),
            })
        }

        fn work(receiver: &Receiver<Arc<LogRecord>>, inner: &dyn LogSink, pending: &AtomicU64) {
            let mut unflushed = 0u64;
            let mut next = receiver.recv().ok();
            while let Some(record) = next {
                inner.write(&record);
                unflushed += 1;
                next = match receiver.try_recv() {
                    Ok(record) => Some(record),
                    Err(TryRecvError::Empty) => {
                        // Caught up: push it out, then it counts as written.
                        inner.flush();
                        pending.fetch_sub(unflushed, Ordering::AcqRel);
                        unflushed = 0;
                        receiver.recv().ok()
                    }
                    Err(TryRecvError::Disconnected) => None,
                };
            }
            inner.flush();
            pending.fetch_sub(unflushed, Ordering::AcqRel);
        }

        /// Records handed over and not written yet.
        pub fn pending(&self) -> u64 {
            self.pending.load(Ordering::Acquire)
        }

        fn wait_until_written(&self) {
            let started = Instant::now();
            while self.pending() > 0
                && Instant::now().saturating_duration_since(started) < Self::LONGEST_FLUSH
            {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl LogSink for BackgroundSink {
        fn write(&self, record: &Arc<LogRecord>) {
            let Some(sender) = &self.sender else {
                return;
            };
            self.pending.fetch_add(1, Ordering::AcqRel);
            if sender.try_send(record.clone()).is_err() {
                self.pending.fetch_sub(1, Ordering::AcqRel);
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }

        /// Waits (for at most [`BackgroundSink::LONGEST_FLUSH`]) until everything handed over so far is written.
        fn flush(&self) {
            self.wait_until_written();
        }

        fn dropped(&self) -> u64 {
            self.dropped.load(Ordering::Relaxed)
        }
    }

    impl Drop for BackgroundSink {
        fn drop(&mut self) {
            // Closing the channel lets the thread finish what is queued and stop. A disk that never answers cannot
            // hold the program up for more than the flush limit, the thread is left behind then.
            self.sender.take();
            self.wait_until_written();
            if self.pending() == 0 {
                if let Some(worker) = locked(&self.worker).take() {
                    let _ = worker.join();
                }
            }
        }
    }
}

thread_local! {
    static WRITING: Cell<bool> = const { Cell::new(false) };
}

/// Marks the thread as inside a sink for as long as it lives, even if the sink panics.
struct Writing;

impl Writing {
    fn enter() -> Option<Self> {
        if WRITING.with(|w| w.replace(true)) {
            None
        } else {
            Some(Self)
        }
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        WRITING.with(|w| w.set(false));
    }
}

/// Turns messages into records and hands them to its sinks.
pub struct Logger {
    started: Instant,
    min_level: AtomicU8,
    sequence: AtomicU64,
    written: AtomicU64,
    reentrant: AtomicU64,
    is_global: std::sync::atomic::AtomicBool,
    sinks: RwLock<Vec<Arc<dyn LogSink>>>,
    buffer: Arc<LogBuffer>,
}

/// What a [`Logger`] has done, for a diagnostics view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoggerStats {
    pub written: u64,
    pub buffered: usize,
    /// Pushed out of the ring by newer records (still delivered to the sinks).
    pub evicted_from_buffer: u64,
    /// Thrown away by sinks that could not keep up, and records logged from inside a sink.
    pub dropped: u64,
}

impl Logger {
    pub const DEFAULT_BUFFER: usize = 512;

    /// A logger that only keeps the ring, add sinks with [`Logger::add_sink`].
    pub fn new() -> Self {
        Self::with_buffer_capacity(Self::DEFAULT_BUFFER)
    }

    pub fn with_buffer_capacity(capacity: usize) -> Self {
        let buffer = Arc::new(LogBuffer::new(capacity));
        Self {
            started: Instant::now(),
            min_level: AtomicU8::new(LogLevel::Info as u8),
            sequence: AtomicU64::new(0),
            written: AtomicU64::new(0),
            reentrant: AtomicU64::new(0),
            is_global: std::sync::atomic::AtomicBool::new(false),
            sinks: RwLock::new(vec![buffer.clone() as Arc<dyn LogSink>]),
            buffer,
        }
    }

    /// The ring plus the console.
    pub fn console() -> Self {
        let logger = Self::new();
        logger.add_sink(Arc::new(ConsoleSink::default()));
        logger
    }

    /// Where every record is kept for a while.
    pub fn buffer(&self) -> &Arc<LogBuffer> {
        &self.buffer
    }

    pub fn min_level(&self) -> LogLevel {
        LogLevel::from_u8(self.min_level.load(Ordering::Relaxed))
    }

    /// Anything less important than this is thrown away. Everything from `Info` up is kept by default.
    pub fn set_min_level(&self, level: LogLevel) {
        self.min_level.store(level as u8, Ordering::Relaxed);
        if self.is_global.load(Ordering::Relaxed) {
            GLOBAL_MIN.store(level as u8, Ordering::Relaxed);
        }
    }

    pub fn enabled(&self, level: LogLevel) -> bool {
        level as u8 >= self.min_level.load(Ordering::Relaxed)
    }

    pub fn add_sink(&self, sink: Arc<dyn LogSink>) {
        self.sinks
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sink);
    }

    /// Removes every sink but the ring.
    pub fn clear_sinks(&self) {
        let mut sinks = self.sinks.write().unwrap_or_else(PoisonError::into_inner);
        sinks.clear();
        sinks.push(self.buffer.clone());
    }

    pub fn stats(&self) -> LoggerStats {
        let sinks = self.sinks.read().unwrap_or_else(PoisonError::into_inner);
        LoggerStats {
            written: self.written.load(Ordering::Relaxed),
            buffered: self.buffer.len(),
            evicted_from_buffer: self.buffer.evicted(),
            dropped: sinks.iter().map(|s| s.dropped()).sum::<u64>()
                + self.reentrant.load(Ordering::Relaxed),
        }
    }

    /// Waits (a bounded time) until what was logged so far has reached every sink's destination.
    pub fn flush(&self) {
        let sinks = self.sinks.read().unwrap_or_else(PoisonError::into_inner);
        for sink in sinks.iter() {
            sink.flush();
        }
    }

    /// Logs an already formatted message.
    pub fn log(
        &self,
        level: LogLevel,
        target: impl Into<Cow<'static, str>>,
        message: impl Into<String>,
    ) {
        if self.enabled(level) {
            self.emit(level, target.into(), message.into(), Vec::new());
        }
    }

    /// Logs `format_args!(..)`, formatting only if the level is on.
    pub fn log_args(&self, level: LogLevel, target: &'static str, args: fmt::Arguments<'_>) {
        if self.enabled(level) {
            self.emit(level, Cow::Borrowed(target), args.to_string(), Vec::new());
        }
    }

    /// Logs a message with `key = value` fields.
    pub fn log_fields(
        &self,
        level: LogLevel,
        target: &'static str,
        args: fmt::Arguments<'_>,
        fields: &[(&'static str, &dyn Display)],
    ) {
        if !self.enabled(level) {
            return;
        }
        let fields = fields
            .iter()
            .map(|(key, value)| LogField {
                key: Cow::Borrowed(*key),
                value: value.to_string(),
            })
            .collect();
        self.emit(level, Cow::Borrowed(target), args.to_string(), fields);
    }

    fn emit(
        &self,
        level: LogLevel,
        target: Cow<'static, str>,
        message: String,
        fields: Vec<LogField>,
    ) {
        // A sink that logs would recurse without end.
        let Some(_writing) = Writing::enter() else {
            self.reentrant.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let record = Arc::new(LogRecord {
            sequence: self.sequence.fetch_add(1, Ordering::Relaxed) + 1,
            level,
            target,
            message,
            fields,
            elapsed: Instant::now().saturating_duration_since(self.started),
            unix_millis: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
                .unwrap_or(0),
            thread: std::thread::current().name().map(str::to_owned),
        });
        self.written.fetch_add(1, Ordering::Relaxed);
        {
            let sinks = self.sinks.read().unwrap_or_else(PoisonError::into_inner);
            for sink in sinks.iter() {
                sink.write(&record);
            }
        }
    }
}

impl Default for Logger {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Logger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Logger")
            .field("min_level", &self.min_level())
            .field("stats", &self.stats())
            .finish()
    }
}

/// The minimum level of the global logger, readable without a lock so a disabled `log_trace!` costs one load.
static GLOBAL_MIN: AtomicU8 = AtomicU8::new(LogLevel::Info as u8);
static GLOBAL: RwLock<Option<Arc<Logger>>> = RwLock::new(None);

/// The logger everything writes to. Until [`set_logger`] is called it is a [`Logger::console`] whose minimum level
/// is read from `HORIZON_LOG_LEVEL` (`trace`, `debug`, `info`, ..) on native builds.
pub fn logger() -> Arc<Logger> {
    if let Some(logger) = GLOBAL
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        return logger.clone();
    }
    let mut slot = GLOBAL.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(logger) = slot.as_ref() {
        return logger.clone();
    }
    let logger = Arc::new(Logger::console());
    if let Some(level) = std::env::var("HORIZON_LOG_LEVEL")
        .ok()
        .and_then(|name| LogLevel::from_name(&name))
    {
        logger.min_level.store(level as u8, Ordering::Relaxed);
    }
    logger.is_global.store(true, Ordering::Relaxed);
    GLOBAL_MIN.store(logger.min_level.load(Ordering::Relaxed), Ordering::Relaxed);
    *slot = Some(logger.clone());
    logger
}

/// Swaps the logger everything writes to from now on and returns the one it replaced, after flushing that one.
pub fn set_logger(logger: Arc<Logger>) -> Option<Arc<Logger>> {
    logger.is_global.store(true, Ordering::Relaxed);
    GLOBAL_MIN.store(logger.min_level.load(Ordering::Relaxed), Ordering::Relaxed);
    let previous = GLOBAL
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(logger);
    if let Some(previous) = &previous {
        previous.is_global.store(false, Ordering::Relaxed);
        previous.flush();
    }
    previous
}

/// Whether the global logger keeps `level`. One atomic load.
pub fn enabled(level: LogLevel) -> bool {
    level as u8 >= GLOBAL_MIN.load(Ordering::Relaxed)
}

/// Logs to the global logger. The macros are the usual way in.
pub fn write(level: LogLevel, target: &'static str, args: fmt::Arguments<'_>) {
    if enabled(level) {
        logger().log_args(level, target, args);
    }
}

/// Logs to the global logger with `key = value` fields.
pub fn write_fields(
    level: LogLevel,
    target: &'static str,
    args: fmt::Arguments<'_>,
    fields: &[(&'static str, &dyn Display)],
) {
    if enabled(level) {
        logger().log_fields(level, target, args, fields);
    }
}

/// Flushes the global logger. Call it before the process exits, the writer thread is not waited for otherwise.
pub fn flush() {
    logger().flush();
}

/// Logs at an explicit level to the global logger: `log_at!(LogLevel::Info, "loaded {} files", n)`.
#[macro_export]
macro_rules! log_at {
    ($level:expr, $($arg:tt)+) => {
        if $crate::logging::enabled($level) {
            $crate::logging::write($level, ::core::module_path!(), ::core::format_args!($($arg)+));
        }
    };
}

#[macro_export]
macro_rules! log_trace {
    ($($arg:tt)+) => { $crate::log_at!($crate::logging::LogLevel::Trace, $($arg)+) };
}

#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)+) => { $crate::log_at!($crate::logging::LogLevel::Debug, $($arg)+) };
}

#[macro_export]
macro_rules! log_info {
    ($($arg:tt)+) => { $crate::log_at!($crate::logging::LogLevel::Info, $($arg)+) };
}

/// For the good news, it shows up green where the sink has colour.
#[macro_export]
macro_rules! log_success {
    ($($arg:tt)+) => { $crate::log_at!($crate::logging::LogLevel::Success, $($arg)+) };
}

#[macro_export]
macro_rules! log_warning {
    ($($arg:tt)+) => { $crate::log_at!($crate::logging::LogLevel::Warning, $($arg)+) };
}

#[macro_export]
macro_rules! log_error {
    ($($arg:tt)+) => { $crate::log_at!($crate::logging::LogLevel::Error, $($arg)+) };
}

#[macro_export]
macro_rules! log_fatal {
    ($($arg:tt)+) => { $crate::log_at!($crate::logging::LogLevel::Fatal, $($arg)+) };
}

/// A message with fields: `log_fields!(LogLevel::Info, "scene set"; "name" => name, "ms" => ms)`.
#[macro_export]
macro_rules! log_fields {
    ($level:expr, $message:literal; $($key:literal => $value:expr),+ $(,)?) => {
        if $crate::logging::enabled($level) {
            $crate::logging::write_fields(
                $level,
                ::core::module_path!(),
                ::core::format_args!($message),
                &[$(($key, &$value as &dyn ::core::fmt::Display)),+],
            );
        }
    };
}

fn facade_level(level: log::Level) -> LogLevel {
    match level {
        log::Level::Error => LogLevel::Error,
        log::Level::Warn => LogLevel::Warning,
        log::Level::Info => LogLevel::Info,
        log::Level::Debug => LogLevel::Debug,
        log::Level::Trace => LogLevel::Trace,
    }
}

struct FacadeBridge;

impl log::Log for FacadeBridge {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        enabled(facade_level(metadata.level()))
    }

    fn log(&self, record: &log::Record<'_>) {
        let level = facade_level(record.level());
        if enabled(level) {
            logger().log(level, record.target().to_owned(), record.args().to_string());
        }
    }

    fn flush(&self) {
        flush();
    }
}

static BRIDGE: FacadeBridge = FacadeBridge;

pub use log::LevelFilter;

/// Routes the `log` crate (horizon_gpu, naga, winit and the rest) into the global logger. `max_level` bounds what the
/// facade lets through at all, `LevelFilter::Info` keeps a chatty dependency from flooding the ring. Fails if some
/// other logger was installed first.
pub fn install_log_facade(max_level: LevelFilter) -> Result<(), log::SetLoggerError> {
    log::set_logger(&BRIDGE)?;
    log::set_max_level(max_level);
    Ok(())
}
