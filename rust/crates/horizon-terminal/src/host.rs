#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashSet;
use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::ffi::{OsStr, OsString};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc;
#[cfg(not(target_arch = "wasm32"))]
use std::thread;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct TerminalProcessConfig {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<std::path::PathBuf>,
    /// Variables beside those of this program. One without a value is taken away.
    pub env: Vec<(String, Option<String>)>,
    pub cols: u16,
    pub rows: u16,
    /// The row and the column of the cursor on the screen that shows the program, from 0. Windows goes on writing there.
    pub cursor: (usize, usize),
}

impl Default for TerminalProcessConfig {
    fn default() -> Self {
        Self {
            command: String::new(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            cols: 80,
            rows: 24,
            cursor: (0, 0),
        }
    }
}

#[derive(Clone, Debug)]
pub enum TerminalEvent {
    Output(Vec<u8>),
    Exit(Option<i32>),
    Error(String),
}

/// Portable transport for web/host callback integrations.
pub trait TerminalTransport: Send {
    fn send_input(&mut self, bytes: &[u8]) -> std::io::Result<()>;
    fn resize(&mut self, cols: u16, rows: u16) -> std::io::Result<()>;
    fn close(&mut self) -> std::io::Result<()>;
}

/// In-memory transport bridge. Host callbacks can poll/drain output and events.
pub struct InMemoryTerminalBridge {
    input: Arc<Mutex<VecDeque<u8>>>,
    waker: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    resize: Arc<Mutex<VecDeque<(u16, u16)>>>,
    closed: Arc<AtomicBool>,
    output: Arc<Mutex<BoundedQueue<Vec<u8>>>>,
    events: Arc<Mutex<BoundedQueue<TerminalEvent>>>,
}

impl Clone for InMemoryTerminalBridge {
    fn clone(&self) -> Self {
        Self {
            input: Arc::clone(&self.input),
            waker: Arc::clone(&self.waker),
            resize: Arc::clone(&self.resize),
            closed: Arc::clone(&self.closed),
            output: Arc::clone(&self.output),
            events: Arc::clone(&self.events),
        }
    }
}

impl InMemoryTerminalBridge {
    #[must_use]
    pub fn new(output_capacity: usize, event_capacity: usize) -> Self {
        Self {
            input: Arc::new(Mutex::new(VecDeque::new())),
            waker: Default::default(),
            resize: Arc::new(Mutex::new(VecDeque::new())),
            closed: Arc::new(AtomicBool::new(false)),
            output: Arc::new(Mutex::new(BoundedQueue::new(output_capacity.max(1)))),
            events: Arc::new(Mutex::new(BoundedQueue::new(event_capacity.max(1)))),
        }
    }

    /// Wake an idle host on arrival of output or events. Callbacks run outside queue locks,
    /// on the producing thread, and should only schedule the next UI update.
    pub fn set_waker(&self, waker: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.waker.lock().unwrap_or_else(|e| e.into_inner()) = waker;
        if self.output_pending() > 0 || self.events.lock().is_ok_and(|q| !q.items.is_empty()) {
            self.wake();
        }
    }
    fn wake(&self) {
        let callback = self.waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(wake) = callback {
            wake();
        }
    }
    /// Queues output for the pane. A host that cannot wait (a browser callback) uses this: when the
    /// pane has fallen so far behind that the queue is full, the oldest chunk is dropped. A host that
    /// can wait, like the pty reader, uses [`push_output_wait`](Self::push_output_wait), which loses
    /// nothing.
    pub fn push_output(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        if let Ok(mut q) = self.output.lock() {
            let first = q.items.is_empty();
            q.push(bytes);
            drop(q);
            if first {
                self.wake();
            }
        }
    }

    /// Queues output, waiting while the queue is full for the pane to read some, so the stream a
    /// program writes arrives whole however slow the pane is. Gives up (dropping the chunk) when
    /// `abandon` is set, so a reader never waits on a pane that is gone. False when it gave up.
    pub fn push_output_wait(&self, bytes: Vec<u8>, abandon: &AtomicBool) -> bool {
        if bytes.is_empty() {
            return true;
        }
        let mut bytes = Some(bytes);
        loop {
            if let Ok(mut q) = self.output.lock() {
                if !q.is_full() {
                    let first = q.items.is_empty();
                    if let Some(bytes) = bytes.take() {
                        q.push(bytes);
                    }
                    drop(q);
                    if first {
                        self.wake();
                    }
                    return true;
                }
            } else {
                return false;
            }
            if abandon.load(Ordering::Relaxed) || self.is_closed() {
                return false;
            }
            #[cfg(target_arch = "wasm32")]
            return false;
            #[cfg(not(target_arch = "wasm32"))]
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// How many chunks of output wait to be read.
    #[must_use]
    pub fn output_pending(&self) -> usize {
        self.output.lock().map(|q| q.items.len()).unwrap_or(0)
    }

    pub fn push_event(&self, event: TerminalEvent) {
        if let Ok(mut q) = self.events.lock() {
            let first = q.items.is_empty();
            q.push(event);
            drop(q);
            if first {
                self.wake();
            }
        }
    }

    #[must_use]
    pub fn drain_input(&self) -> Vec<u8> {
        if let Ok(mut q) = self.input.lock() {
            let mut out = Vec::with_capacity(q.len());
            while let Some(b) = q.pop_front() {
                out.push(b);
            }
            return out;
        }
        Vec::new()
    }

    #[must_use]
    pub fn drain_resizes(&self) -> Vec<(u16, u16)> {
        if let Ok(mut q) = self.resize.lock() {
            return q.drain(..).collect();
        }
        Vec::new()
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn pop_output(&self) -> Option<Vec<u8>> {
        self.output.lock().ok().and_then(|mut q| q.pop())
    }

    #[must_use]
    pub fn pop_event(&self) -> Option<TerminalEvent> {
        self.events.lock().ok().and_then(|mut q| q.pop())
    }

    #[must_use]
    pub fn drain_output(&self) -> Vec<Vec<u8>> {
        if let Ok(mut q) = self.output.lock() {
            return q.drain();
        }
        Vec::new()
    }

    #[must_use]
    pub fn drain_events(&self) -> Vec<TerminalEvent> {
        if let Ok(mut q) = self.events.lock() {
            return q.drain();
        }
        Vec::new()
    }
}

impl TerminalTransport for InMemoryTerminalBridge {
    fn send_input(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if self.is_closed() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "terminal closed",
            ));
        }
        if let Ok(mut q) = self.input.lock() {
            q.extend(bytes.iter().copied());
        }
        Ok(())
    }

    fn resize(&mut self, cols: u16, rows: u16) -> std::io::Result<()> {
        if self.is_closed() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "terminal closed",
            ));
        }
        if let Ok(mut q) = self.resize.lock() {
            q.push_back((cols.max(2), rows.max(1)));
        }
        Ok(())
    }

    fn close(&mut self) -> std::io::Result<()> {
        self.closed.store(true, Ordering::Relaxed);
        Ok(())
    }
}

#[derive(Debug)]
struct BoundedQueue<T> {
    items: VecDeque<T>,
    cap: usize,
}

impl<T> BoundedQueue<T> {
    fn new(cap: usize) -> Self {
        Self {
            items: VecDeque::with_capacity(cap.min(1024)),
            cap: cap.max(1),
        }
    }
    fn is_full(&self) -> bool {
        self.items.len() >= self.cap
    }
    fn push(&mut self, item: T) {
        if self.items.len() >= self.cap {
            let _ = self.items.pop_front();
        }
        self.items.push_back(item);
    }
    fn pop(&mut self) -> Option<T> {
        self.items.pop_front()
    }
    fn drain(&mut self) -> Vec<T> {
        self.items.drain(..).collect()
    }
}

/// Where a shell looks for programs: in the folders that this program has from whoever started it, such as an
/// environment of Python that is active, then in those that were installed since, and last beside this program, so that
/// what comes with it can be called by its name.
#[cfg(not(target_arch = "wasm32"))]
fn search_path(
    own: Option<&OsStr>,
    installed: Option<&OsStr>,
    beside: Option<&Path>,
) -> Option<OsString> {
    let name = |folder: &Path| {
        let name = folder.to_string_lossy();
        let name = name.trim_end_matches(std::path::is_separator);
        if cfg!(windows) {
            name.to_lowercase()
        } else {
            name.to_owned()
        }
    };
    let mut known = HashSet::new();
    let folders = own
        .into_iter()
        .chain(installed)
        .flat_map(std::env::split_paths)
        .chain(beside.map(Path::to_path_buf));
    let folders =
        folders.filter(|folder| !folder.as_os_str().is_empty() && known.insert(name(folder)));
    std::env::join_paths(folders.collect::<Vec<_>>()).ok()
}

/// The code that a program ends with that couldn't be started, as shells say it of a command they don't find.
pub const NOT_STARTED: i32 = 127;

/// What there is of a process once its thread has started it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Started {
    master: Option<Box<dyn portable_pty::MasterPty + Send>>,
    child: Option<Box<dyn portable_pty::Child + Send + Sync>>,
    /// The size that the pane has got since, which may be while the program still starts.
    size: Option<portable_pty::PtySize>,
}

/// The Shift key let go, the way the console of Windows wants keys described (win32-input-mode). It writes nothing, and
/// whoever waits for any key waits for one that goes down.
#[cfg(not(target_arch = "wasm32"))]
const SHIFT_LET_GO: &[u8] = b"\x1b[16;42;0;0;0;1_";

/// How long a new size can take to its program. It has a pipe of its own, so what is typed can be there before it.
#[cfg(not(target_arch = "wasm32"))]
const SIZE_ARRIVES: Duration = Duration::from_millis(250);

/// The last new size of a program, and whether something has to be typed for it to lose.
///
/// Git Bash often loses the first key after a new size, whenever that is pressed, and `true` ran as `rue`. So on Windows a
/// key that writes nothing goes in front of it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct NewSize {
    /// Whether the console takes described keys, which it says as it begins.
    takes_keys: AtomicBool,
    /// When the size came, until something was typed after it.
    came: Mutex<Option<Instant>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl NewSize {
    fn comes(&self) {
        if let Ok(mut came) = self.came.lock() {
            *came = Some(Instant::now());
        }
    }

    /// The key to be lost, in front of what is typed next and of all that is typed while the size can be on its way.
    fn lost_key(&self) -> &'static [u8] {
        let Ok(mut came) = self.came.lock() else {
            return &[];
        };
        let Some(at) = *came else {
            return &[];
        };
        if at.elapsed() >= SIZE_ARRIVES {
            *came = None;
        }
        if self.takes_keys.load(Ordering::Acquire) { SHIFT_LET_GO } else { &[] }
    }
}

/// Native PTY-backed terminal process. Spawn is explicit; no shell is launched by this module.
///
/// A thread of its own opens the pty and starts the program, because Windows can take seconds for that on a busy PC.
/// What is typed until then arrives when the program is there.
#[cfg(not(target_arch = "wasm32"))]
pub struct PtyTerminalProcess {
    bridge: InMemoryTerminalBridge,
    writer: Mutex<mpsc::Sender<Vec<u8>>>,
    started: Arc<Mutex<Started>>,
    shutdown: Arc<AtomicBool>,
    new_size: Arc<NewSize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl PtyTerminalProcess {
    /// Starts a program, and returns at once. One that can't be started says why on the screen and as a
    /// [`TerminalEvent::Error`], and ends with [`NOT_STARTED`].
    pub fn spawn(config: TerminalProcessConfig) -> Self {
        Self::spawn_by(move |_| Ok(config))
    }

    /// Starts the program that `make` names, which is asked on the thread of the process. So it may look for programs and
    /// write files, and it can say an error to the bridge that doesn't keep the program from starting.
    pub fn spawn_by(
        make: impl FnOnce(&InMemoryTerminalBridge) -> std::io::Result<TerminalProcessConfig>
        + Send
        + 'static,
    ) -> Self {
        let bridge = InMemoryTerminalBridge::new(4096, 256);
        let shutdown = Arc::new(AtomicBool::new(false));
        let started = Arc::new(Mutex::new(Started::default()));
        let new_size = Arc::new(NewSize::default());
        let (writer, typed) = mpsc::channel();
        let process = Self {
            bridge: bridge.clone(),
            writer: Mutex::new(writer.clone()),
            started: Arc::clone(&started),
            shutdown: Arc::clone(&shutdown),
            new_size: Arc::clone(&new_size),
        };
        thread::spawn(move || {
            let running = make(&bridge).and_then(|config| {
                // It was let go before it was there.
                if shutdown.load(Ordering::Acquire) {
                    return Ok(None);
                }
                let command = config.command.clone();
                let running = start(config, &bridge, &started, &shutdown, &new_size, writer, typed);
                running.map(Some).map_err(|error| {
                    std::io::Error::new(error.kind(), format!("{command} can't be started, {error}"))
                })
            });
            match running {
                Ok(Some(reading)) => wait_for_exit(&bridge, &started, &shutdown, &reading),
                Ok(None) => {}
                Err(error) => {
                    if !shutdown.swap(true, Ordering::AcqRel) {
                        bridge.push_output(format!("\x1b[31m{error}\x1b[0m\r\n").into_bytes());
                        bridge.push_event(TerminalEvent::Error(error.to_string()));
                        bridge.push_event(TerminalEvent::Exit(Some(NOT_STARTED)));
                    }
                }
            }
        });
        process
    }

    #[must_use]
    pub fn bridge(&self) -> InMemoryTerminalBridge {
        self.bridge.clone()
    }

    pub fn poll(&self) -> std::io::Result<()> {
        // The sizes first, so that what was typed is known to come after a new one.
        for (cols, rows) in self.bridge.drain_resizes() {
            self.resize(cols, rows)?;
        }
        let input = self.bridge.drain_input();
        // Keys pressed in the window of a program that has ended have nowhere to go, which is no fault.
        if !input.is_empty() && self.is_running() {
            self.send_input(&input)?;
        }
        if self.bridge.is_closed() {
            self.shutdown();
        }
        Ok(())
    }

    /// Queues bytes for the program's input, written by the process's writer thread in order, so the
    /// caller never waits on a program that isn't reading.
    pub fn send_input(&self, bytes: &[u8]) -> std::io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if !self.is_running() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "program ended",
            ));
        }
        let writer = self
            .writer
            .lock()
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "writer lock"))?;
        writer
            .send(bytes.to_vec())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "program ended"))
    }

    pub fn send_ctrl_c(&self) -> std::io::Result<()> {
        self.send_input(&[0x03])
    }

    pub fn send_paste(&self, text: &str, bracketed: bool) -> std::io::Result<()> {
        let payload = crate::TerminalInput::paste(text, bracketed);
        self.send_input(payload.as_bytes())
    }

    /// The size of the pane in cells. One that comes while the program starts is kept for it.
    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        let mut started = self.started.lock().map_err(|_| other("master lock"))?;
        let size = cells(cols, rows);
        if started.size.replace(size) != Some(size) {
            self.new_size.comes();
        }
        match &started.master {
            Some(master) => master.resize(size).map_err(other),
            None => Ok(()),
        }
    }

    pub fn shutdown(&self) {
        if self.shutdown.swap(true, Ordering::Relaxed) {
            return;
        }
        // The thread that is starting it sees afterwards that it isn't wanted any more.
        if let Ok(mut started) = self.started.lock()
            && let Some(child) = &mut started.child
        {
            let _ = child.kill();
        }
        self.bridge.push_event(TerminalEvent::Exit(None));
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        !self.shutdown.load(Ordering::Relaxed)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn other(error: impl ToString) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn cells(cols: u16, rows: u16) -> portable_pty::PtySize {
    portable_pty::PtySize {
        rows: rows.max(1),
        cols: cols.max(2),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Opens the pty, starts the program in it and the threads that read and write.
#[cfg(not(target_arch = "wasm32"))]
fn start(
    config: TerminalProcessConfig,
    bridge: &InMemoryTerminalBridge,
    started: &Mutex<Started>,
    shutdown: &Arc<AtomicBool>,
    new_size: &Arc<NewSize>,
    writer_tx: mpsc::Sender<Vec<u8>>,
    typed: mpsc::Receiver<Vec<u8>>,
) -> std::io::Result<Arc<Reading>> {
    use portable_pty::{CommandBuilder, native_pty_system};
    let wanted = started.lock().map_err(|_| other("master lock"))?.size;
    let size = wanted.unwrap_or_else(|| cells(config.cols, config.rows));
    let pair = native_pty_system().openpty(size).map_err(other)?;

    let mut cmd = CommandBuilder::new(&config.command);
    cmd.args(&config.args);
    if let Some(cwd) = &config.cwd {
        cmd.cwd(cwd);
    }
    let own = std::env::var_os("PATH");
    let program = std::env::current_exe().ok();
    if let Some(path) = search_path(
        own.as_deref(),
        cmd.get_env("PATH"),
        program.as_deref().and_then(Path::parent),
    ) {
        cmd.env("PATH", path);
    }
    for (k, v) in &config.env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        }
    }

    let reader = pair.master.try_clone_reader().map_err(other)?;
    let mut writer = pair.master.take_writer().map_err(other)?;
    let child = pair.slave.spawn_command(cmd).map_err(other)?;
    drop(pair.slave);

    {
        let mut started = started.lock().map_err(|_| other("master lock"))?;
        // The pane may have got another size meanwhile, or be gone.
        if let Some(now) = started.size.filter(|now| *now != size) {
            let _ = pair.master.resize(now);
        }
        let child = started.child.insert(child);
        if shutdown.load(Ordering::Acquire) {
            let _ = child.kill();
        }
        started.master = Some(pair.master);
    }

    let reading = Arc::new(Reading::default());
    let answers = cfg!(windows).then_some((writer_tx, config.cursor));
    let (to, over, read) = (bridge.clone(), Arc::clone(shutdown), Arc::clone(&reading));
    let hears = cfg!(windows).then(|| Arc::clone(new_size));
    thread::spawn(move || {
        let reader = FirstQuestions { reader, answers, read: 0 };
        let reader = FirstWords { reader, hears, said: Vec::new() };
        read_loop(reader, to, over, read);
    });

    // What is typed goes to the pty from a thread of its own: a program that isn't reading its
    // input fills the pty's buffer, and the write then waits, which must never be the pane's thread
    let (to, over, size) = (bridge.clone(), Arc::clone(shutdown), Arc::clone(new_size));
    thread::spawn(move || {
        while !over.load(Ordering::Acquire) {
            let chunk = match typed.recv_timeout(Duration::from_millis(100)) {
                Ok(bytes) => bytes,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if let Err(error) = writer.write_all(&[size.lost_key(), &chunk].concat()).and_then(|()| writer.flush()) {
                to.push_event(TerminalEvent::Error(format!("input: {error}")));
                break;
            }
        }
    });
    Ok(reading)
}

/// Waits for the end of the program and says it.
#[cfg(not(target_arch = "wasm32"))]
fn wait_for_exit(
    bridge: &InMemoryTerminalBridge,
    started: &Mutex<Started>,
    shutdown: &AtomicBool,
    reading: &Reading,
) {
    let status = loop {
        // Keep reaping even after the UI requested shutdown. Never wait on the UI thread.
        let Ok(mut started) = started.lock() else {
            return;
        };
        let Some(child) = &mut started.child else {
            return;
        };
        match child.try_wait() {
            Ok(Some(status)) => break status.exit_code() as i32,
            Ok(None) => {
                drop(started);
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                if !shutdown.swap(true, Ordering::AcqRel) {
                    bridge.push_event(TerminalEvent::Error(format!("wait: {e}")));
                    bridge.push_event(TerminalEvent::Exit(None));
                }
                return;
            }
        }
    };
    // The program's last words are still on their way through the pty: the exit is said once
    // they are read, so the pane has everything it wrote on the screen when it is told it ended
    reading.settle(shutdown);
    if !shutdown.swap(true, Ordering::AcqRel) {
        bridge.push_event(TerminalEvent::Exit(Some(status)));
    }
}

/// What the reader thread has read, for whoever has to know it has read everything.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Reading {
    bytes: AtomicU64,
    delivering: AtomicBool,
    done: AtomicBool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Reading {
    /// Waits until the reader reached the end of the pty, or has read nothing for a moment, which on
    /// Windows is as much of an end as the pseudo console gives while it is still open.
    fn settle(&self, shutdown: &AtomicBool) {
        const QUIET: Duration = Duration::from_millis(60);
        const MOST: Duration = Duration::from_millis(750);
        let mut began = Instant::now();
        let mut seen = self.bytes.load(Ordering::Relaxed);
        let mut since = Instant::now();
        while !self.done.load(Ordering::Acquire) && began.elapsed() < MOST {
            if shutdown.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
            let now = self.bytes.load(Ordering::Relaxed);
            if self.delivering.load(Ordering::Acquire) {
                // Backpressure is not EOF. Give the host time to drain without abandoning the tail.
                since = Instant::now();
                began = since;
                continue;
            }
            if now != seen {
                seen = now;
                since = Instant::now();
            } else if since.elapsed() >= QUIET {
                return;
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for PtyTerminalProcess {
    /// A process nobody holds any more ends, so a pane that was closed or given another one doesn't
    /// leave its shell running.
    fn drop(&mut self) {
        self.shutdown();
        // Windows closes a console only when all that is attached to it has gone, which can take seconds.
        if let Some(master) = self.started.lock().ok().and_then(|mut started| started.master.take()) {
            thread::spawn(move || drop(master));
        }
    }
}

/// Answers what the console of Windows asks before it shows anything of a program: where the cursor is, and what this
/// terminal can do.
///
/// It waits about a second for that. The answer about the cursor that comes later is taken for the key F3, after which
/// PowerShell swallows the next letter. The pane can take longer than that to be drawn for the first time on a busy PC,
/// so the thread that reads answers, and the pane never sees the questions.
#[cfg(not(target_arch = "wasm32"))]
struct FirstQuestions {
    reader: Box<dyn Read + Send>,
    /// Where answers go and where the cursor is, until the questions came.
    answers: Option<(mpsc::Sender<Vec<u8>>, (usize, usize))>,
    /// How much came without them.
    read: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl Read for FirstQuestions {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        /// They are among the first bytes. Later ones are what a program wrote.
        const EARLY: usize = 64;
        loop {
            let size = self.reader.read(buf)?;
            let Some((to, (row, column))) = self.answers.as_ref().filter(|_| size > 0) else {
                return Ok(size);
            };
            let cursor = (&b"\x1b[6n"[..], crate::vt_queries::cpr_reply(*row, *column, false));
            let terminal = (&b"\x1b[c"[..], crate::vt_queries::da1_reply().to_owned());
            let mut left = size;
            for (question, answer) in [cursor, terminal] {
                let early = left.min(EARLY);
                if let Some(at) = buf[..early].windows(question.len()).position(|bytes| bytes == question) {
                    buf.copy_within(at + question.len()..left, at);
                    left -= question.len();
                    let _ = to.send(answer.into_bytes());
                }
            }
            self.read += size;
            if left < size || self.read >= EARLY {
                self.answers = None;
            }
            // No byte at all would mean that the program has ended.
            if left > 0 {
                return Ok(left);
            }
        }
    }
}

/// Hears whether the console of Windows takes described keys. An older one doesn't, and would hand such a key to the
/// program as text.
#[cfg(not(target_arch = "wasm32"))]
struct FirstWords<R> {
    reader: R,
    /// Who is told, until it was said.
    hears: Option<Arc<NewSize>>,
    /// What came so far, because it can come in pieces.
    said: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<R: Read> Read for FirstWords<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        /// It is among the first bytes.
        const EARLY: usize = 256;
        const TAKES_KEYS: &[u8] = b"\x1b[?9001h";
        let size = self.reader.read(buf)?;
        if let Some(hears) = &self.hears {
            self.said.extend_from_slice(&buf[..size]);
            let is_said = self.said.windows(TAKES_KEYS.len()).any(|bytes| bytes == TAKES_KEYS);
            if is_said {
                hears.takes_keys.store(true, Ordering::Release);
            }
            if is_said || self.said.len() >= EARLY {
                self.hears = None;
                self.said = Vec::new();
            }
        }
        Ok(size)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_loop(
    mut reader: impl Read,
    bridge: InMemoryTerminalBridge,
    shutdown: Arc<AtomicBool>,
    reading: Arc<Reading>,
) {
    let mut buf = [0u8; 16 * 1024];
    while !shutdown.load(Ordering::Relaxed) {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                reading.bytes.fetch_add(n as u64, Ordering::Relaxed);
                // Nothing is dropped: the reader waits while the pane catches up
                reading.delivering.store(true, Ordering::Release);
                let delivered = bridge.push_output_wait(buf[..n].to_vec(), &shutdown);
                reading.delivering.store(false, Ordering::Release);
                if !delivered {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                bridge.push_event(TerminalEvent::Error(e.to_string()));
                break;
            }
        }
    }
    reading.done.store(true, Ordering::Relaxed);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_shell_finds_what_whoever_started_this_program_finds() {
        let join = |folders: &[&str]| std::env::join_paths(folders).expect("folders");
        let own = join(&["/active/bin", "/usr/bin", "/tools/"]);
        let installed = join(&["/usr/bin", "/tools", "/new/bin"]);
        let path =
            search_path(Some(&own), Some(&installed), Some(Path::new("/hex"))).expect("a path");
        assert_eq!(
            path,
            join(&["/active/bin", "/usr/bin", "/tools/", "/new/bin", "/hex"])
        );
        // Nothing stands twice, also when this program is found already.
        assert_eq!(
            search_path(Some(&own), None, Some(Path::new("/tools"))).expect("a path"),
            own
        );
        assert_eq!(
            search_path(None, None, Some(Path::new("/hex"))).expect("a path"),
            "/hex"
        );
    }

    /// What comes from a pty, in the pieces it comes in.
    struct Pieces(Vec<&'static [u8]>);

    impl Read for Pieces {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let piece = self.0.remove(0);
            buf[..piece.len()].copy_from_slice(piece);
            Ok(piece.len())
        }
    }

    #[test]
    fn the_first_questions_of_the_console_are_answered_where_they_are_read() {
        let read = |pieces: &[&'static [u8]]| {
            let (to, answers) = mpsc::channel();
            let mut reader = FirstQuestions {
                reader: Box::new(Pieces(pieces.to_vec())),
                answers: Some((to, (4, 2))),
                read: 0,
            };
            let (mut shown, mut buf) = (String::new(), [0; 256]);
            loop {
                let size = reader.read(&mut buf).expect("bytes");
                if size == 0 {
                    break;
                }
                shown += std::str::from_utf8(&buf[..size]).expect("text");
            }
            drop(reader);
            (shown, String::from_utf8(answers.iter().flatten().collect()).expect("text"))
        };
        let begins: &[u8] = b"\x1b[1t\x1b[6n\x1b[c\x1b[?1004h";
        let both = "\x1b[5;3R\x1b[?62;22c";
        assert_eq!(read(&[begins, b"> "]), ("\x1b[1t\x1b[?1004h> ".to_owned(), both.to_owned()));
        assert_eq!(read(&[b"\x1b[6n\x1b[c", b"> "]), ("> ".to_owned(), both.to_owned()), "nothing else came with them");
        // The pane answers a program that asks later.
        let long = [&b"0123456789012345678901234567890123456789012345678901234567890123"[..], b"\x1b[6n"];
        assert_eq!(read(&long).1, "");
        assert_eq!(read(&[begins, b"\x1b[6n"]), ("\x1b[1t\x1b[?1004h\x1b[6n".to_owned(), both.to_owned()));
    }

    #[test]
    fn a_console_says_in_its_first_words_whether_it_takes_described_keys() {
        let hears = |pieces: &[&'static [u8]]| {
            let size = Arc::new(NewSize::default());
            let mut reader = FirstWords {
                reader: Pieces(pieces.to_vec()),
                hears: Some(Arc::clone(&size)),
                said: Vec::new(),
            };
            let (mut shown, mut buf) = (Vec::new(), [0; 256]);
            loop {
                let size = reader.read(&mut buf).expect("bytes");
                if size == 0 {
                    break;
                }
                shown.extend_from_slice(&buf[..size]);
            }
            assert_eq!(shown, pieces.concat(), "nothing is kept from the pane");
            size.takes_keys.load(Ordering::Acquire)
        };
        assert!(hears(&[b"\x1b[?9001h\x1b[?1004h", b"> "]));
        assert!(hears(&[b"\x1b[?90", b"01h", b"> "]), "in two pieces");
        assert!(!hears(&[b"\x1b[?1004h", b"> "]));
        // What a program writes later isn't the console's.
        assert!(!hears(&[&[b' '; 256], b"\x1b[?9001h"]));
    }

    /// What is typed after a new size has a key in front of it that writes nothing, because Git Bash often loses the first
    /// one. A key that came with the size itself was no help where the size arrived after it.
    #[cfg(windows)]
    #[test]
    fn what_is_typed_after_a_new_size_has_a_key_before_it_that_writes_nothing() {
        let line = "'be' + 'gins'; $keys = $Host.UI.RawUI; 1..3 | % { 'key ' + $keys.ReadKey('IncludeKeyUp,NoEcho').VirtualKeyCode }";
        let process = PtyTerminalProcess::spawn(TerminalProcessConfig {
            command: "powershell.exe".to_owned(),
            args: ["-NoLogo", "-NoProfile", "-Command", line].map(str::to_owned).to_vec(),
            ..Default::default()
        });
        says(&process, "begins");
        process.resize(90, 20).expect("it runs");
        thread::sleep(SIZE_ARRIVES);
        process.send_input(b"a").expect("it runs");
        says(&process, "key 16");
        says(&process, "key 65");
        // The same size again is no new one, so the next letter comes alone.
        process.resize(90, 20).expect("it runs");
        process.send_input(b"b").expect("it runs");
        says(&process, "key 66");
    }

    /// A real PowerShell and the screen of its pane.
    #[cfg(windows)]
    struct Shell {
        process: PtyTerminalProcess,
        screen: crate::Terminal,
        end: Instant,
    }

    #[cfg(windows)]
    impl Shell {
        fn start() -> Self {
            let process = PtyTerminalProcess::spawn(TerminalProcessConfig {
                command: "powershell.exe".to_owned(),
                args: vec!["-NoLogo".to_owned(), "-NoProfile".to_owned()],
                cwd: Some(std::env::temp_dir()),
                // What is typed fits into one line beside the longest folder.
                cols: 200,
                ..Default::default()
            });
            Self {
                process,
                screen: crate::Terminal::new(200, 24),
                end: Instant::now() + Duration::from_secs(40),
            }
        }

        fn types(&self, text: &str) {
            for letter in text.as_bytes() {
                self.process
                    .send_input(&[*letter])
                    .expect("a shell that reads");
            }
        }

        fn shows(&mut self, wanted: &str) {
            while !self.screen.text().contains(wanted) {
                assert!(
                    Instant::now() < self.end,
                    "no {wanted:?} in {}",
                    self.screen.text()
                );
                for bytes in self.process.bridge().drain_output() {
                    self.screen.feed(&bytes);
                }
                let answers = self.screen.take_responses();
                if !answers.is_empty() {
                    self.process
                        .send_input(answers.as_bytes())
                        .expect("a shell that reads");
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// The first letter was lost when the pane was drawn for the first time more than a second after its shell had begun.
    #[cfg(windows)]
    #[test]
    fn a_shell_whose_pane_comes_late_gets_the_first_letter() {
        let mut shell = Shell::start();
        thread::sleep(Duration::from_secs(2));
        shell.shows(">");
        shell.types("print");
        shell.shows("> print");
    }

    /// Nobody waits for a command to end before they type the next one. The first one writes for a while and says at the
    /// end that it's over, in words that aren't in the line that was typed.
    #[cfg(windows)]
    #[test]
    fn letters_that_are_typed_quickly_arrive_in_their_order() {
        let mut shell = Shell::start();
        shell.shows(">");
        let letters = "the quick brown fox jumps over the lazy dog 0123456789";
        shell.types("1..400; 'all ' + 'written'\r");
        shell.types(letters);
        shell.shows("all written");
        shell.shows(&format!("> {letters}"));
        shell.types(" and once more at the prompt");
        shell.shows(&format!("> {letters} and once more at the prompt"));
    }

    #[test]
    fn a_program_beside_this_one_is_called_by_its_name() {
        let program = std::env::current_exe().expect("this program");
        let name = program.file_name().expect("a name").to_string_lossy();
        let (shell, switch, line) = if cfg!(windows) {
            (
                "cmd.exe",
                "/c",
                format!("where /q {name} && echo it is there"),
            )
        } else {
            (
                "/bin/sh",
                "-c",
                format!("command -v {name} > /dev/null && echo it is there"),
            )
        };
        let process = PtyTerminalProcess::spawn(TerminalProcessConfig {
            command: shell.to_owned(),
            args: vec![switch.to_owned(), line],
            ..Default::default()
        });
        says(&process, "it is there");
    }

    /// Waits until the program has written that.
    fn says(process: &PtyTerminalProcess, wanted: &str) {
        let (mut said, end) = (Vec::new(), Instant::now() + Duration::from_secs(40));
        while !String::from_utf8_lossy(&said).contains(wanted) {
            assert!(Instant::now() < end, "{}", String::from_utf8_lossy(&said));
            said.extend(process.bridge().drain_output().concat());
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// A shell that says how wide its window is and then waits, once `may_start` has let it.
    fn held_back(may_start: mpsc::Receiver<()>) -> PtyTerminalProcess {
        let (shell, arguments): (&str, &[&str]) = if cfg!(windows) {
            ("cmd.exe", &["/D", "/Q", "/K", "mode con"])
        } else {
            ("/bin/sh", &["-c", "stty size; exec /bin/sh"])
        };
        let config = TerminalProcessConfig {
            command: shell.to_owned(),
            args: arguments.iter().map(|&argument| argument.to_owned()).collect(),
            ..Default::default()
        };
        PtyTerminalProcess::spawn_by(move |_| {
            may_start.recv().map_err(other)?;
            Ok(config)
        })
    }

    #[test]
    fn nobody_waits_for_a_program_to_start_and_nothing_typed_meanwhile_is_lost() {
        let (go, may_start) = mpsc::channel();
        // This returns although nothing has been started.
        let process = held_back(may_start);
        assert!(process.is_running());
        let echo = if cfg!(windows) { "echo ty^ped\r" } else { "echo ty''ped\r" };
        process.send_input(echo.as_bytes()).expect("it is kept");
        let mut pane = process.bridge();
        pane.resize(173, 24).expect("a pane");
        process.poll().expect("it is kept");
        assert_eq!(process.bridge().output_pending(), 0);
        go.send(()).expect("the thread waits");
        says(&process, "173");
        says(&process, "typed");
    }

    #[test]
    fn a_program_that_is_let_go_while_it_starts_does_not_run_on() {
        let (go, may_start) = mpsc::channel();
        let process = held_back(may_start);
        let started = Arc::clone(&process.started);
        drop(process);
        go.send(()).expect("the thread waits");
        let end = Instant::now() + Duration::from_secs(40);
        while Arc::strong_count(&started) > 1 {
            assert!(Instant::now() < end, "its thread still waits for it");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(started.lock().expect("nobody has it").child.is_none(), "it wasn't even started");
    }

    #[test]
    fn a_program_that_is_not_there_says_so_on_the_screen_and_ends() {
        let process = PtyTerminalProcess::spawn(TerminalProcessConfig {
            command: "no-such-program".to_owned(),
            ..Default::default()
        });
        says(&process, "no-such-program can't be started");
        let (mut events, end) = (Vec::new(), Instant::now() + Duration::from_secs(40));
        while events.len() < 2 {
            assert!(Instant::now() < end, "{events:?}");
            events.extend(process.bridge().drain_events());
            thread::sleep(Duration::from_millis(5));
        }
        let [TerminalEvent::Error(error), TerminalEvent::Exit(Some(NOT_STARTED))] = &events[..] else {
            panic!("{events:?}");
        };
        assert!(error.starts_with("no-such-program can't be started, "), "{error}");
        assert!(!process.is_running());
    }
}
