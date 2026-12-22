//! Moves framed messages between a real transport and the in-memory link a
//! [`Bridge2DSession`](crate::Bridge2DSession) talks to, on two threads.
//!
//! Nothing here runs until an application calls [`spawn_pump`] or [`spawn_io_pump`]. A
//! browser has no sockets or threads to give, so the module is native only.
//!
//! The session side stays what it is in a browser or a test: a [`MemoryLink`] that is
//! polled once a frame. The two threads are what carries it over the pipe, the socket file
//! or the loopback port, in the order the messages were sent, with the same limits the C#
//! agent has: the sender is not blocked by a slow tool (the session holds back frame
//! notices and drops logs, see [`crate::session`]), and the reader does not let an
//! unread backlog grow without end.

use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::protocol::{read_frame, write_frame};
use crate::session::MemoryLink;
use crate::transport::{BridgeConnection, Closer};

/// How long the writing thread waits for something to send before it looks at whether it
/// was told to stop.
const WAKE: Duration = Duration::from_millis(50);
/// How long the reading thread waits when the session has not read what it was given.
const BACKLOG_WAIT: Duration = Duration::from_millis(2);
/// How many inbound messages may wait for the session to read them before the reading
/// thread stops taking more from the stream. The stream then backs up to the sender.
pub const MAX_INBOUND_BACKLOG: usize = 4096;

/// The two threads that carry a connection, and the way to end them.
///
/// Dropping the handle ends the connection. [`detach`](Self::detach) lets the threads run
/// until the peer or the session closes the link instead.
pub struct PumpHandle {
    link: MemoryLink,
    stop: Arc<AtomicBool>,
    closer: Option<Closer>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
    detached: bool,
    reader_done: Arc<AtomicBool>,
}

impl PumpHandle {
    /// Whether the reading thread is still alive. After [`shutdown`](Self::shutdown) it is gone
    /// for every transport this crate makes (sockets are shut down, the Windows pipe thread is
    /// stopped). It stays alive only for a connection a caller built with
    /// [`BridgeConnection::from_halves`](crate::BridgeConnection::from_halves) and no closer,
    /// until that stream ends by itself.
    pub fn reader_running(&self) -> bool {
        !self.reader_done.load(Ordering::Acquire)
    }

    /// Whether the connection is over: the peer closed it, a write failed, or it was ended
    /// from here.
    pub fn is_finished(&self) -> bool {
        self.link.is_closed() || self.writer.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Ends the connection and waits for the threads. The writing thread always ends at
    /// once. The reading thread is waiting on the stream, so it ends at once when the
    /// connection has a closer (sockets and the Windows pipe have one), and otherwise is left
    /// to end when the peer closes its end.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.link.close();
        let has_closer = self.closer.is_some();
        if let Some(closer) = self.closer.take() {
            closer();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some(reader) = self.reader.take() {
            if has_closer {
                let _ = reader.join();
            }
            // otherwise it is detached, it holds only the link and the stream
        }
    }

    /// Lets the threads run on their own, ending when the link or the stream closes.
    pub fn detach(mut self) {
        self.detached = true;
        self.reader = None;
        self.writer = None;
        self.closer = None;
    }
}

impl Drop for PumpHandle {
    fn drop(&mut self) {
        if !self.detached {
            self.shutdown();
        }
    }
}

impl std::fmt::Debug for PumpHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PumpHandle")
            .field("finished", &self.is_finished())
            .finish_non_exhaustive()
    }
}

/// Starts the two threads for `connection` and returns the end of the link the session is
/// built on, with the handle that ends them.
///
/// The reading thread ends when the peer closes the stream, and then closes the link so the
/// session reports `Disconnected`. The writing thread ends when the link is closed. A
/// connection that is a single stream (see [`BridgeConnection::from_halves`]) cannot be
/// read and written at once and is refused.
pub fn spawn_pump(connection: BridgeConnection) -> io::Result<(MemoryLink, PumpHandle)> {
    let parts = connection.into_parts().map_err(|_| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "the bridge connection cannot be split into a reader and a writer",
        )
    })?;
    let (mut reader, mut writer) = (parts.reader, parts.writer);
    let (game, io_end) = MemoryLink::pair();
    let stop = Arc::new(AtomicBool::new(false));

    let inbound = io_end.clone();
    let read_stop = Arc::clone(&stop);
    let on_end = parts.closer.clone();
    let reader_done = Arc::new(AtomicBool::new(false));
    let reader_flag = Arc::clone(&reader_done);
    let reader_thread = thread::Builder::new()
        .name("horizon-bridge-read".to_owned())
        .spawn(move || {
            let mut link = inbound;
            while !read_stop.load(Ordering::Acquire) {
                match read_frame(&mut reader) {
                    Ok(Some(message)) => {
                        // A session that does not read must not be buried
                        while link.pending_outbound() >= MAX_INBOUND_BACKLOG
                            && !link.is_closed()
                            && !read_stop.load(Ordering::Acquire)
                        {
                            thread::sleep(BACKLOG_WAIT);
                        }
                        if link.send_json(&message).is_err() {
                            break;
                        }
                    }
                    // The peer closed the stream, or sent what is not a frame
                    Ok(None) | Err(_) => break,
                }
            }
            link.close();
            if let Some(closer) = on_end {
                closer();
            }
            reader_flag.store(true, Ordering::Release);
        })?;

    let write_stop = Arc::clone(&stop);
    let on_error = parts.closer.clone();
    let writer_thread = thread::Builder::new()
        .name("horizon-bridge-write".to_owned())
        .spawn(move || {
            let mut link = io_end;
            while !write_stop.load(Ordering::Acquire) {
                match link.try_read_json() {
                    Ok(Some(message)) => {
                        if write_frame(&mut writer, &message).is_err() {
                            break;
                        }
                    }
                    Ok(None) if link.is_finished() => break,
                    Ok(None) => {
                        link.wait_readable(WAKE);
                    }
                    Err(_) => break,
                }
            }
            link.close();
            if let Some(closer) = on_error {
                closer();
            }
        })?;

    let handle = PumpHandle {
        link: game.clone(),
        stop,
        closer: parts.closer,
        reader: Some(reader_thread),
        writer: Some(writer_thread),
        detached: false,
        reader_done,
    };
    Ok((game, handle))
}

/// Like [`spawn_pump`], for a connection that lives as long as the process or the peer
/// does: the threads are detached and end when the link or the stream closes.
pub fn spawn_io_pump(connection: BridgeConnection) -> io::Result<MemoryLink> {
    let (link, handle) = spawn_pump(connection)?;
    handle.detach();
    Ok(link)
}
