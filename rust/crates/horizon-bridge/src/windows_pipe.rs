//! The Windows named pipe the C# agent connects to (`NamedPipeClientStream(".", name,
//! PipeDirection.InOut, PipeOptions.Asynchronous)` in `HorizonBridgeAgent.ConnectTransportAsync`),
//! kept in one file so the platform part can change without touching the pump or the session.
//!
//! A pipe opened as a plain file is a synchronous file object: Windows runs one request at a time
//! on it, so a write waits behind a read that waits for the editor to speak, and a blocked read
//! cannot be ended from another thread. The C# client opens the pipe overlapped and cancels
//! through a token. Safe Rust has no overlapped pipe client in `std`, so on Windows only this
//! file uses `tokio` (its IO driver and a current-thread runtime, no multi-thread runtime, no
//! timers) through its safe `ClientOptions::open`. Nothing else in the crate sees `tokio`, and
//! sockets, the portable link and wasm do not use this file.
//!
//! One thread of its own runs the runtime for every pipe that is open at the moment (the
//! reactor, see below), and each connection is a task on it. A connection exchanges bytes with
//! the two blocking halves the pump uses over two bounded channels:
//!
//! - **Inbound.** The task reads the pipe in chunks of at most 64 KiB and sends each to a
//!   channel of 64 chunks. A full channel stops the reads, so a session that does not read
//!   backs the stream up to the editor, as the pump's backlog limit does for sockets. At most
//!   4 MiB wait here.
//! - **Outbound.** The writing half cuts what it is given into chunks of at most 64 KiB and
//!   sends them to a channel of 64 chunks, blocking when it is full. The task writes one chunk
//!   at a time and waits until the system has finished it before it takes the next, so `flush`
//!   (a marker in the same channel) is answered only when everything before it is really on the
//!   pipe. At most 4 MiB wait here.
//! - **No polling.** Both channels and the stop signal wake the runtime. A half that waits is
//!   woken by the channel closing.
//! - **Ending.** The closer (and dropping the last half or the closer) signals the task. The
//!   signal is kept if the task is not waiting yet, so it cannot be lost. The task stops its
//!   reading and writing, which cancels a pending read, and drops both channels, which wakes a
//!   half blocked on them. A peer that never sends, a peer that closes and a peer that reads
//!   slowly all end this way. The half that is dropped last waits for the pipe to be closed, at
//!   most `GRACE` (250 ms), whichever half or closer that is, so shutdown never waits for an
//!   editor. Dropping one half early ends the connection for both, as before, and costs no wait.
//!
//! # A write that is under way cannot be cancelled
//!
//! Safe Rust cannot cancel it. `tokio` (through `mio` 1.2.6, read in the registry source) does not
//! cancel a write when the pipe is dropped: `NamedPipe::drop` cancels the connect and the read
//! only (mio issue 1944), leaving the write, whose `Op` was leaked to the kernel (`Box::leak`)
//! and holds an `Arc<Inner>` (the handle, and the completion port it is associated with). That
//! `Op` is only taken back by the completion callback, which only runs while the event loop that
//! owns the completion port runs: `SelectorInner::drop` drains the completions that are already
//! queued (`timeout = 0ms`), but a write that is still pending has none yet. Cancelling it takes
//! `CancelIoEx`, which is `unsafe`. So dropping a pipe together with its runtime while the editor
//! does not read leaks the handle, the completion port and the 64 KiB buffer for the life of the
//! process, and the editor never sees the pipe close, even after it has read everything.
//!
//! # The reactor: one thread for all pipes, none when there are none
//!
//! All connections are tasks of one shared runtime, so the loop that finishes a write is always
//! there. A connection that ends with a write under way keeps its pipe in its task (no list, no
//! thread, no timer, no early drop) until the system has finished the write, whether the editor
//! read it or went away (a failed write is a finished write), and then closes the pipe. The
//! editor sees the end of the pipe the moment it has read what was queued, without the game
//! having to connect again.
//!
//! - **Starts and ends with use.** The thread is started by the first `connect` that finds
//!   none and ends when the last connection task, including one that is finishing a write, has
//!   ended. The count and the slot change under one lock, so a `connect` that comes while the
//!   thread is ending starts a new one, and an ending thread never has a task.
//! - **All overlapped I/O is issued on that thread.** The pipe is opened by its task, not by
//!   the caller of `connect`, so the first read, every write and the cancel of the read are
//!   issued by the thread that runs the loop. Windows can cancel the operations a thread issued
//!   when that thread ends, and completes some of them through the issuing thread, so a pipe
//!   opened on a caller thread that may be short-lived (its first read is issued by the
//!   registration) is not safe to hand over.
//! - **The loop is never blocked by this file.** Everything a task does is non-blocking: the
//!   channel operations are async, `try_read`/`try_write` only copy a chunk and start the
//!   system's work, and the locks below are held for a counter. The one call that is not
//!   asynchronous is `ClientOptions::open` (`CreateFileW`), which on a local pipe returns at
//!   once, with a handle or with `ERROR_FILE_NOT_FOUND` / `ERROR_PIPE_BUSY` (231): it does not
//!   wait for a free instance (that is `WaitNamedPipe`, which is not used, `connect_with_retry`
//!   waits instead). A task that would hog the thread is made to yield by tokio's cooperative
//!   budget, which the readiness and channel awaits here take part in. A panic in a task ends
//!   that task (the connection) only.
//! - **Last cleanup is bounded, not guaranteed by an event.** Closing the last pipe cancels its
//!   pending read, and the handle is really closed when the loop dequeues that read's completion.
//!   Each task lets the loop turn `TURNS` times after dropping its pipe (a `yield_now` defers
//!   the task until after the scheduler polls the driver with timeout 0), and the reactor does
//!   the same once more before it is dropped, whose own drop drains what is queued. The read was
//!   cancelled by the same thread that issued it, which is expected to queue the completion before
//!   the call returns, so it is there at the first turn; that is how the system behaves, not a
//!   promise of its API.
//! - **No cap on healthy pipes.** Any number of editors can be connected at the same time.
//!
//! # What is bounded and what is not
//!
//! A connection that is open holds a handle, a task and two channels of at most 4 MiB, and the
//! reactor adds one thread for all of them. None of that is limited here: any number of healthy
//! editors are served, and all of them may stall after they were admitted. Closing a stalled
//! connection frees its channels and keeps what it already held, the handle and the one chunk the
//! system is writing (at most 64 KiB), and its task, until the editor reads or goes away. So
//! stalled pipes never use more than the connections that were open could, and they are not a
//! leak, but nothing here can cancel them.
//!
//! What is bounded is the growth by **reconnecting**: each cycle of "connect, the editor does
//! not read, the game closes" would add a kept pipe. A `connect` is refused with `WouldBlock`
//! (which `connect_with_retry` tries again until its timeout, and a direct caller sees at once)
//! while `MAX_STALLED_PER_PATH` (8) closed pipes of the same pipe name, or `MAX_STALLED_TOTAL`
//! (512) closed pipes in all, are still waiting for an editor to read. The pipes are counted from
//! the moment a task ends with a write under way, so it is only a stall once the editor has not
//! read it, and a pipe name whose editor reads, or whose process went away (which fails the
//! write), is never refused. Another editor is never refused for the stall of this one,
//! while it has fewer than the limit. The budget is at most about 32 MiB and 512 handles, 512 KiB
//! and 8 handles for one name. The check is made when `connect` is called, so it is an
//! **admission bound**: it cannot cap the connections that were already open when they all
//! stall, and two `connect` calls at once can both pass the last free place. The numbers are a
//! budget, not a measurement.
//!
//! What shutdown drops is output that was still queued and never written, as before.
//!
//! # A write that fails in the background
//!
//! `mio` 1.2.6 takes the chunk and writes it in the background, and a failure of that write is
//! stored in `WriteState::Failed` and only returned by the next `try_write`. When `flush` runs
//! on a byte-mode pipe (`pipe.info().mode == PipeMode::Byte`), a zero-length `try_write(&[])`
//! harvests that stored error immediately without touching the kernel; if no error was stored it
//! completes cleanly without sending an empty message. Message-mode pipes skip the zero-length
//! write (a zero-length message is read as EOF by .NET readers). In both modes `flush` also
//! yields once so the loop polls the driver and any broken-pipe read completion (polled before
//! `writing` in `pump`) ends the connection before `flush` answers.
//!
//! The reactor thread is made by `connect` only, there is no listener and no server here.

use std::io;

/// The full pipe path for the name of an endpoint, or why it is refused. A pipe name is one
/// name in the pipe folder, not a path to somewhere else.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn pipe_path(name: &str) -> io::Result<String> {
    let name = name.strip_prefix(r"\\.\pipe\").unwrap_or(name);
    if name.is_empty() || name.contains(['/', '\\']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a pipe name has no path separators",
        ));
    }
    Ok(format!(r"\\.\pipe\{name}"))
}

#[cfg(windows)]
pub(crate) use imp::connect;

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::future::{Future, poll_fn};
    use std::io::{self, Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self as std_mpsc, SyncSender};
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    use std::task::Poll;
    use std::thread;
    use std::time::Duration;

    use tokio::io::Interest;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, PipeMode};
    use tokio::runtime::{Builder, Handle};
    use tokio::sync::{Notify, mpsc};

    use super::pipe_path;
    use crate::transport::BridgeConnection;

    /// The size of one piece moved between the pipe and the halves.
    const CHUNK: usize = 64 * 1024;
    /// Pieces that may wait in each direction.
    const QUEUE: usize = 64;
    /// How long opening the pipe may take. It is a local call, this only bounds a failure.
    const OPEN_WAIT: Duration = Duration::from_secs(10);
    /// How long the last half waits at the end for the pipe to be closed. A write the system is
    /// still doing after this is finished by the reactor, nobody waits for it.
    const GRACE: Duration = Duration::from_millis(250);
    /// How many times the loop is let to turn after a pipe is dropped, and again before the
    /// reactor is dropped, so the cancelled read's completion is dequeued.
    const TURNS: usize = 8;
    /// Closed pipes of one pipe name that may wait for an editor that does not read, before a
    /// `connect` to that name is refused. At most 8 handles and 512 KiB.
    const MAX_STALLED_PER_PATH: usize = 8;
    /// Closed pipes of all names that may wait, before every `connect` is refused. At most 512
    /// handles and 32 MiB.
    const MAX_STALLED_TOTAL: usize = 512;

    enum Out {
        Data(Vec<u8>),
        /// Answered when everything sent before it was written.
        Flush(SyncSender<()>),
    }

    enum Admission {
        Ok,
        PathLimit,
        TotalLimit,
    }

    /// The limits of an admission, a field of the hub so a test can make a small one.
    struct Limits {
        per_path: usize,
        total: usize,
    }

    /// How many closed pipes wait for the system to finish their last write.
    #[derive(Default)]
    struct Stalls {
        total: usize,
        by_path: HashMap<String, usize>,
    }

    /// Everything shared by the connections of a process: the reactor and the admission. The
    /// process has one (`global`), a test makes its own, so tests do not meet.
    pub(super) struct Hub {
        reactor: Mutex<Option<Reactor>>,
        stalls: Mutex<Stalls>,
        limits: Limits,
    }

    static HUB: OnceLock<Arc<Hub>> = OnceLock::new();

    fn global() -> &'static Arc<Hub> {
        HUB.get_or_init(|| Hub::with_limits(MAX_STALLED_PER_PATH, MAX_STALLED_TOTAL))
    }

    impl Hub {
        pub(super) fn with_limits(per_path: usize, total: usize) -> Arc<Self> {
            Arc::new(Self {
                reactor: Mutex::new(None),
                stalls: Mutex::new(Stalls::default()),
                limits: Limits { per_path, total },
            })
        }

        /// Whether a `connect` to this (lower case) pipe path is taken or refused.
        fn admits(&self, key: &str) -> Admission {
            let stalls = self.stalls.lock().unwrap_or_else(PoisonError::into_inner);
            if stalls.total >= self.limits.total {
                Admission::TotalLimit
            } else if stalls.by_path.get(key).copied().unwrap_or(0) >= self.limits.per_path {
                Admission::PathLimit
            } else {
                Admission::Ok
            }
        }

        /// The runtime to put a connection task on, started if there is none, and the claim
        /// that keeps it running.
        pub(super) fn acquire(self: &Arc<Self>) -> io::Result<(Handle, Lease)> {
            let mut slot = self.reactor.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some(Reactor::start()?);
            }
            let reactor = slot.as_mut().expect("the reactor was just started");
            reactor.live += 1;
            Ok((
                reactor.handle.clone(),
                Lease {
                    hub: Arc::clone(self),
                    shutdown: Arc::clone(&reactor.shutdown),
                },
            ))
        }

        /// How many leases the running reactor has, `None` when there is no reactor. For tests.
        #[cfg(test)]
        pub(super) fn reactor_live(&self) -> Option<usize> {
            self.reactor
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|reactor| reactor.live)
        }

        /// How many closed pipes wait, in all and on one path. For tests.
        #[cfg(test)]
        pub(super) fn stalled(&self, key: &str) -> (usize, usize) {
            let stalls = self.stalls.lock().unwrap_or_else(PoisonError::into_inner);
            (stalls.total, stalls.by_path.get(key).copied().unwrap_or(0))
        }
    }

    /// Counts one closed pipe that waits for its last write, for as long as it lives.
    pub(super) struct Stalled {
        hub: Arc<Hub>,
        key: String,
    }

    impl Stalled {
        pub(super) fn enter(hub: &Arc<Hub>, key: String) -> Self {
            let mut stalls = hub.stalls.lock().unwrap_or_else(PoisonError::into_inner);
            stalls.total += 1;
            *stalls.by_path.entry(key.clone()).or_insert(0) += 1;
            drop(stalls);
            Self {
                hub: Arc::clone(hub),
                key,
            }
        }
    }

    impl Drop for Stalled {
        fn drop(&mut self) {
            let mut stalls = self
                .hub
                .stalls
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            stalls.total -= 1;
            if let Some(count) = stalls.by_path.get_mut(&self.key) {
                *count -= 1;
                if *count == 0 {
                    stalls.by_path.remove(&self.key);
                }
            }
        }
    }

    /// The runtime thread shared by every open pipe of a hub, and how many connection tasks
    /// (open or still finishing a write) use it.
    struct Reactor {
        handle: Handle,
        /// Ends the thread. Also tells a `Lease` which reactor it belongs to.
        shutdown: Arc<Notify>,
        live: usize,
    }

    impl Reactor {
        fn start() -> io::Result<Self> {
            let runtime = Builder::new_current_thread().enable_io().build()?;
            let handle = runtime.handle().clone();
            let shutdown = Arc::new(Notify::new());
            let ended = Arc::clone(&shutdown);
            // Not joined: the thread ends by itself when its last task has, and a process that
            // ends does not wait for it.
            let _thread = thread::Builder::new()
                .name("horizon-bridge-pipe".to_owned())
                .spawn(move || {
                    runtime.block_on(async {
                        // A permit given before this point is kept, it cannot be lost
                        ended.notified().await;
                        // The reads that closing the last pipe cancelled finish their
                        // completions here, which is when their handles are really closed
                        for _ in 0..TURNS {
                            tokio::task::yield_now().await;
                        }
                    });
                    // Dropping the runtime drains what the system completed since
                })?;
            Ok(Self {
                handle,
                shutdown,
                live: 0,
            })
        }
    }

    /// One connection task's claim on the reactor. The last one to go ends the thread.
    pub(super) struct Lease {
        hub: Arc<Hub>,
        shutdown: Arc<Notify>,
    }

    impl Drop for Lease {
        fn drop(&mut self) {
            let mut slot = self
                .hub
                .reactor
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(reactor) = slot.as_mut()
                && Arc::ptr_eq(&reactor.shutdown, &self.shutdown)
            {
                reactor.live -= 1;
                if reactor.live == 0 {
                    // A `connect` after this starts a new reactor, this one has no task left
                    reactor.shutdown.notify_one();
                    *slot = None;
                }
            }
        }
    }

    /// The way to end a connection, and to wait (briefly) for its pipe to be closed. Dropping the
    /// last owner ends it.
    struct Worker {
        stop: Arc<Notify>,
        /// Sent to (or hung up on) by the connection task when its pipe is closed.
        done: Mutex<std_mpsc::Receiver<()>>,
    }

    impl Worker {
        fn stop(&self) {
            // Kept as a permit when the task is not waiting for it yet
            self.stop.notify_one();
        }
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            self.stop();
            // Prompt in the usual case: the pipe is closed within a few turns of the loop. A
            // write the editor has not read is not waited for, the reactor finishes it.
            let done = self.done.get_mut().unwrap_or_else(PoisonError::into_inner);
            let _ = done.recv_timeout(GRACE);
        }
    }

    fn closed() -> io::Error {
        io::Error::new(io::ErrorKind::BrokenPipe, "the bridge pipe is closed")
    }

    /// The blocking reading half. End of stream is the end of the pipe: the peer closed it, an
    /// error ended it, or it was stopped.
    struct PipeReader {
        rx: mpsc::Receiver<Vec<u8>>,
        current: Vec<u8>,
        at: usize,
        _worker: Arc<Worker>,
    }

    impl Read for PipeReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            if self.at >= self.current.len() {
                match self.rx.blocking_recv() {
                    Some(chunk) => {
                        self.current = chunk;
                        self.at = 0;
                    }
                    None => return Ok(0),
                }
            }
            let n = buf.len().min(self.current.len() - self.at);
            buf[..n].copy_from_slice(&self.current[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }

    /// The blocking writing half. A write blocks while 64 pieces wait, and fails once the pipe
    /// is closed.
    struct PipeWriter {
        tx: mpsc::Sender<Out>,
        _worker: Arc<Worker>,
    }

    impl Write for PipeWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let n = buf.len().min(CHUNK);
            self.tx
                .blocking_send(Out::Data(buf[..n].to_vec()))
                .map_err(|_| closed())?;
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            let (ack, done) = std_mpsc::sync_channel(1);
            self.tx
                .blocking_send(Out::Flush(ack))
                .map_err(|_| closed())?;
            // The answer, or the task ending, which drops the sender
            done.recv().map_err(|_| closed())
        }
    }

    /// Everything the connection task owns.
    struct Link {
        path: String,
        /// The path in lower case, what the admission counts by (pipe names ignore case).
        key: String,
        ready: SyncSender<io::Result<()>>,
        in_tx: mpsc::Sender<Vec<u8>>,
        out_rx: mpsc::Receiver<Out>,
        stop: Arc<Notify>,
        lease: Lease,
        done: SyncSender<()>,
    }

    /// Opens the pipe once, as a task on the reactor that will own it. Nothing is retried here,
    /// a busy pipe is the error `231` and `connect_with_retry` waits for it.
    pub(crate) fn connect(name: &str) -> io::Result<BridgeConnection> {
        connect_in(global(), name)
    }

    pub(super) fn connect_in(hub: &Arc<Hub>, name: &str) -> io::Result<BridgeConnection> {
        let path = pipe_path(name)?;
        let key = path.to_ascii_lowercase();
        match hub.admits(&key) {
            Admission::Ok => {}
            Admission::PathLimit => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "too many closed bridge pipes of this name are waiting for an editor that does not read",
                ));
            }
            Admission::TotalLimit => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "too many closed bridge pipes are waiting for editors that do not read",
                ));
            }
        }
        let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>(QUEUE);
        let (out_tx, out_rx) = mpsc::channel::<Out>(QUEUE);
        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<io::Result<()>>(1);
        let (done_tx, done_rx) = std_mpsc::sync_channel::<()>(1);
        let stop = Arc::new(Notify::new());

        let (handle, lease) = hub.acquire()?;
        let worker = Arc::new(Worker {
            stop: Arc::clone(&stop),
            done: Mutex::new(done_rx),
        });
        // The task is not waited for, it ends by itself
        drop(handle.spawn(connection(Link {
            path,
            key,
            ready: ready_tx,
            in_tx,
            out_rx,
            stop,
            lease,
            done: done_tx,
        })));

        match ready_rx.recv_timeout(OPEN_WAIT) {
            Ok(Ok(())) => {}
            // Dropping the worker ends the task, which is already on its way out
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the bridge pipe did not open",
                ));
            }
        }

        let reader = PipeReader {
            rx: in_rx,
            current: Vec::new(),
            at: 0,
            _worker: Arc::clone(&worker),
        };
        let writer = PipeWriter {
            tx: out_tx,
            _worker: Arc::clone(&worker),
        };
        Ok(BridgeConnection::from_halves(reader, writer).with_closer(move || worker.stop()))
    }

    /// Writes `bytes` and waits until the system has finished writing them. `mio` takes the whole
    /// slice at once and writes it in the background, and takes no other write meanwhile, so the
    /// readiness is cleared after the write is made and the next one is the system saying it is
    /// done. `under_way` says whether a write is not finished yet.
    ///
    /// Why that wait is the system's completion and not a cached readiness: the writable
    /// readiness of a named pipe is only ever set by `mio` events (`tokio` does not assume it for
    /// pipes), and `mio` posts one at the registration and one when a write finishes or fails.
    /// The write is made and its readiness cleared with no `await` between, on the one thread that
    /// turns the loop, so no event can arrive in between and the clear (which is made for the
    /// event's tick, and is skipped if a newer event came) always takes effect. The next
    /// `writable()` therefore waits for the completion event of this write. If it were ever early,
    /// the next `try_write` would say `WouldBlock` (a write is in flight) and clear it again.
    async fn write_through(
        pipe: &NamedPipeClient,
        under_way: &AtomicBool,
        bytes: &[u8],
    ) -> io::Result<()> {
        let mut at = 0;
        while at < bytes.len() {
            pipe.writable().await?;
            match pipe.try_write(&bytes[at..]) {
                Ok(n) => {
                    at += n;
                    under_way.store(true, Ordering::Release);
                    // No yield since the write was made, so no event of it was seen yet
                    let _ = pipe.try_io(Interest::WRITABLE, || {
                        Err::<(), _>(io::ErrorKind::WouldBlock.into())
                    });
                    pipe.writable().await?;
                    under_way.store(false, Ordering::Release);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Confirms that the write that just completed did not leave a failure in `mio`'s
    /// `WriteState::Failed`. On a byte-mode pipe, `try_write(&[])` returns that stored error
    /// immediately without touching the kernel; if no error was stored, it runs a zero-byte write
    /// that completes cleanly without sending an empty message. Message-mode pipes skip the
    /// zero-byte write because a zero-byte message is treated as EOF by .NET readers. In both
    /// modes, yielding once lets the scheduler poll the driver so a broken-pipe read completion
    /// (polled before `writing` in `pump`) ends the connection before `flush` answers.
    async fn confirm_flush(
        pipe: &NamedPipeClient,
        mode: Option<PipeMode>,
        under_way: &AtomicBool,
    ) -> io::Result<()> {
        if mode == Some(PipeMode::Byte) {
            pipe.writable().await?;
            match pipe.try_write(&[]) {
                Ok(_) => {
                    under_way.store(true, Ordering::Release);
                    let _ = pipe.try_io(Interest::WRITABLE, || {
                        Err::<(), _>(io::ErrorKind::WouldBlock.into())
                    });
                    pipe.writable().await?;
                    under_way.store(false, Ordering::Release);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        tokio::task::yield_now().await;
        Ok(())
    }

    /// Moves bytes until the pipe ends, a channel closes, or it is told to stop. Whichever comes
    /// first ends the others, and dropping them ends the pending read and drops the channels, which
    /// wakes the halves.
    async fn pump(
        pipe: &NamedPipeClient,
        mode: Option<PipeMode>,
        under_way: &AtomicBool,
        in_tx: mpsc::Sender<Vec<u8>>,
        mut out_rx: mpsc::Receiver<Out>,
        stop: &Notify,
    ) {
        let mut reading = Box::pin(async move {
            let mut buf = vec![0u8; CHUNK];
            loop {
                if pipe.readable().await.is_err() {
                    break;
                }
                match pipe.try_read(&mut buf) {
                    // The peer closed
                    Ok(0) => break,
                    Ok(n) => {
                        // Waits while the session has not taken what is there, and no more is
                        // read from the pipe meanwhile
                        if in_tx.send(buf[..n].to_vec()).await.is_err() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    // The pipe broke
                    Err(_) => break,
                }
            }
        });
        let mut writing = Box::pin(async move {
            while let Some(item) = out_rx.recv().await {
                match item {
                    Out::Data(bytes) => {
                        if write_through(pipe, under_way, &bytes).await.is_err() {
                            break;
                        }
                    }
                    // Every chunk before it is done by now. Check for a stored write failure and
                    // let a broken-pipe read completion win before answering.
                    Out::Flush(ack) => {
                        if confirm_flush(pipe, mode, under_way).await.is_err() {
                            break;
                        }
                        let _ = ack.try_send(());
                    }
                }
            }
        });
        let mut stopped = Box::pin(stop.notified());

        // The first of the three to finish ends all of them
        poll_fn(|cx| {
            if stopped.as_mut().poll(cx).is_ready()
                || reading.as_mut().poll(cx).is_ready()
                || writing.as_mut().poll(cx).is_ready()
            {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }

    /// One connection, a task of the reactor: opens the pipe, moves bytes, and closes it.
    async fn connection(link: Link) {
        let Link {
            path,
            key,
            ready,
            in_tx,
            out_rx,
            stop,
            lease,
            done,
        } = link;
        // Registering the pipe with the loop needs the runtime, which a task is inside of, and
        // it is on this thread that the pipe's operations have to be issued from the start
        let pipe = match ClientOptions::new().open(&path) {
            Ok(client) => client,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let mode = pipe.info().ok().map(|info| info.mode);
        let _ = ready.send(Ok(()));
        let under_way = AtomicBool::new(false);

        pump(&pipe, mode, &under_way, in_tx, out_rx, &stop).await;

        // The halves are free. A chunk the system is still writing cannot be cancelled in safe
        // code, and dropping the pipe now would leave it, and the handle, open for the life of
        // the process. So the pipe is kept, by this task and nothing else, until the loop
        // reports the write as finished (the editor read it, or went away). Nobody waits for it.
        if under_way.load(Ordering::Acquire) {
            let _stalled = Stalled::enter(&lease.hub, key);
            let _ = pipe.writable().await;
        }
        drop(pipe);
        // Closing cancelled the read, its completion is when the handle is really closed
        for _ in 0..TURNS {
            tokio::task::yield_now().await;
        }
        let _ = done.send(());
        drop(lease);
    }
}

#[cfg(test)]
mod tests {
    use super::pipe_path;

    #[test]
    fn a_pipe_name_is_one_name_in_the_pipe_folder() {
        assert_eq!(pipe_path("game").unwrap(), r"\\.\pipe\game");
        assert_eq!(pipe_path(r"\\.\pipe\game").unwrap(), r"\\.\pipe\game");
        for bad in ["", "a/b", r"a\b", r"\\.\pipe\"] {
            assert_eq!(
                pipe_path(bad).unwrap_err().kind(),
                std::io::ErrorKind::InvalidInput,
                "{bad:?}"
            );
        }
    }

    /// A name no other program has, for a pipe that must not exist.
    #[cfg(windows)]
    fn absent(label: &str) -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!(
            "horizon-bridge-unit-{}-{label}-{nanos:x}",
            std::process::id()
        )
    }

    /// Waits (bounded) until a hub has no reactor.
    #[cfg(windows)]
    fn wait_for_no_reactor(hub: &std::sync::Arc<super::imp::Hub>) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while hub.reactor_live().is_some() {
            assert!(std::time::Instant::now() < end, "the reactor ended");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// A local pipe server on a thread of its own that accepts one client and reads until the
    /// client's end of the pipe is closed. The receiver is told when it saw the end. The server
    /// exists here and never in the library.
    #[cfg(windows)]
    fn editor_that_waits_for_the_end(name: &str) -> std::sync::mpsc::Receiver<()> {
        use std::sync::mpsc::channel;
        use std::time::Duration;
        use tokio::io::AsyncReadExt;
        use tokio::net::windows::named_pipe::ServerOptions;

        let path = format!(r"\\.\pipe\{name}");
        let (ready_tx, ready_rx) = channel::<std::io::Result<()>>();
        let (done_tx, done_rx) = channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
                .expect("a runtime");
            runtime.block_on(async move {
                let mut server = match ServerOptions::new()
                    .first_pipe_instance(true)
                    .reject_remote_clients(true)
                    .create(&path)
                {
                    Ok(server) => server,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                if server.connect().await.is_ok() {
                    let mut buf = [0u8; 256];
                    while matches!(server.read(&mut buf).await, Ok(n) if n > 0) {}
                }
                let _ = done_tx.send(());
            });
        });
        ready_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the server thread answered")
            .expect("the pipe was created");
        done_rx
    }

    /// Closing the last pipe of a reactor is when its thread ends with the pipe's cancelled read
    /// still to be dequeued. Thirty times over, on a hub of the test's own (so no other pipe of
    /// the process is ever the last one's company), the editor must see the end of the pipe.
    #[cfg(windows)]
    #[test]
    fn closing_the_last_pipe_of_a_reactor_is_seen_by_the_editor_every_time() {
        use super::imp::{Hub, connect_in};
        use std::time::Duration;

        let hub = Hub::with_limits(8, 512);
        for round in 0..30 {
            wait_for_no_reactor(&hub);
            let name = absent(&format!("last{round}"));
            let editor = editor_that_waits_for_the_end(&name);
            let connection = connect_in(&hub, &name).expect("the pipe opens");
            assert!(hub.reactor_live().is_some());
            drop(connection);
            editor
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("round {round}: the editor saw the end"));
        }
        wait_for_no_reactor(&hub);
    }

    /// The reactor thread exists exactly while a connection task does. The hub is the test's
    /// own, so no other test (or connection) in the process can change its count.
    #[cfg(windows)]
    #[test]
    fn the_reactor_lives_exactly_as_long_as_its_leases() {
        use super::imp::Hub;

        let hub = Hub::with_limits(8, 512);
        assert_eq!(hub.reactor_live(), None);
        let (_first_handle, first) = hub.acquire().expect("a reactor");
        let (_second_handle, second) = hub.acquire().expect("the same reactor");
        assert_eq!(hub.reactor_live(), Some(2));
        drop(first);
        assert_eq!(hub.reactor_live(), Some(1));
        drop(second);
        assert_eq!(hub.reactor_live(), None);
        // And it starts again when it is needed
        let (_handle, third) = hub.acquire().expect("a new reactor");
        assert_eq!(hub.reactor_live(), Some(1));
        drop(third);
        assert_eq!(hub.reactor_live(), None);
    }

    /// The admission, with a small limit of its own: 2 closed pipes of one name, 3 in all.
    /// A name that is over its limit is refused at once, and only that name, until one of its
    /// pipes goes; the total refuses every name; a refusal is not an open attempt.
    #[cfg(windows)]
    #[test]
    fn closed_pipes_that_wait_refuse_only_their_own_name_and_the_total() {
        use super::imp::{Hub, Stalled, connect_in};
        use std::io::ErrorKind::{NotFound, WouldBlock};

        let hub = Hub::with_limits(2, 3);
        let (a, b, c) = (absent("a"), absent("b"), absent("c"));
        let key = |name: &str| format!(r"\\.\pipe\{name}").to_ascii_lowercase();

        let a1 = Stalled::enter(&hub, key(&a));
        let a2 = Stalled::enter(&hub, key(&a));
        assert_eq!(hub.stalled(&key(&a)), (2, 2));
        // This name is over its limit, another name is not refused (and is not there)
        assert_eq!(connect_in(&hub, &a).unwrap_err().kind(), WouldBlock);
        assert_eq!(connect_in(&hub, &b).unwrap_err().kind(), NotFound);
        // Names are compared without regard to case, as the system does
        assert_eq!(
            connect_in(&hub, &a.to_ascii_uppercase())
                .unwrap_err()
                .kind(),
            WouldBlock
        );

        // Three in all, every name is refused
        let b1 = Stalled::enter(&hub, key(&b));
        assert_eq!(connect_in(&hub, &c).unwrap_err().kind(), WouldBlock);

        // One of them goes, the total has room again and the name has room again
        drop(a1);
        assert_eq!(hub.stalled(&key(&a)), (2, 1));
        assert_eq!(connect_in(&hub, &a).unwrap_err().kind(), NotFound);
        assert_eq!(connect_in(&hub, &c).unwrap_err().kind(), NotFound);

        drop((a2, b1));
        assert_eq!(hub.stalled(&key(&a)), (0, 0));
        // The failed opens ended their tasks, which release the reactor a moment after `connect`
        // returned the error, so look for a while (bounded)
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while hub.reactor_live().is_some() {
            assert!(
                std::time::Instant::now() < end,
                "refusals and failures keep nothing"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}
