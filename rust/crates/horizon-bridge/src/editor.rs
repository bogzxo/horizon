//! Where a game that an editor starts gets in touch with it (feature `editor`).
//!
//! It is a pipe of the system that only the same user can open, on Windows a named pipe and elsewhere a socket file in a
//! folder of its own, so nothing listens on the network. Whoever calls has to say hello first, with a word that the editor
//! gave to the program it started. Everybody else is sent away, and the editor goes on waiting for the game.
//!
//! One thread serves the pipes of all doors of a process. It starts with the first one and then sleeps until somebody calls.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::process::Command;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use interprocess::local_socket::tokio::{Listener, Stream, prelude::*};
use interprocess::local_socket::{ListenerOptions, Name};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::protocol::{BridgeMessage, HelloMessage, WORD_VARIABLE};
use crate::pump::{PumpHandle, spawn_pump};
use crate::session::MemoryLink;
use crate::transport::BridgeConnection;

/// How long a caller may take to say hello. A game does it as soon as it has loaded what it begins with, before that it doesn't
/// call at all.
const PATIENCE: Duration = Duration::from_secs(10);
/// How many callers may wait. One more, and the first of them has to go.
const MOST_WAITING: usize = 16;

/// A game that has called and said the right word.
#[derive(Debug)]
pub struct Caller {
    pub link: MemoryLink,
    /// Ends the connection when it is dropped.
    pub pump: PumpHandle,
    pub hello: HelloMessage,
}

/// Somebody who hasn't said hello yet.
struct Stranger {
    link: MemoryLink,
    pump: PumpHandle,
    since: Instant,
}

/// What a stranger turned out to be.
enum Is {
    TheGame(HelloMessage),
    Unknown,
    SomebodyElse,
}

impl Stranger {
    fn look(&mut self, word: &str) -> Is {
        match self.link.try_read_message() {
            Ok(Some(BridgeMessage::Hello(hello))) if hello.word.as_deref() == Some(word) => Is::TheGame(hello),
            Ok(None) if !self.link.is_closed() && self.since.elapsed() < PATIENCE => Is::Unknown,
            _ => Is::SomebodyElse,
        }
    }
}

/// Where the game gets in touch that an editor is about to start. Its name is gone when this is dropped, a connection stays.
pub struct GameDoor {
    endpoint: String,
    word: String,
    streams: Receiver<Stream>,
    strangers: VecDeque<Stranger>,
    listener: AbortHandle,
    #[cfg(not(windows))]
    _folder: Folder,
}

impl std::fmt::Debug for GameDoor {
    /// Without the word.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GameDoor").field("endpoint", &self.endpoint).finish_non_exhaustive()
    }
}

impl GameDoor {
    pub fn open() -> io::Result<Self> {
        let runtime = runtime()?;
        let name = random_word()?;
        // The pipe registers itself with the runtime that it is made in.
        let _inside = runtime.enter();
        #[cfg(windows)]
        let (endpoint, listener) = {
            let name = format!("horizon-game-{name}");
            let listener = only_for_me(ListenerOptions::new().name(name_of(&name)?))?.create_tokio()?;
            (format!(r"\\.\pipe\{name}"), listener)
        };
        #[cfg(not(windows))]
        let (folder, endpoint, listener) = {
            // Short, because the path of a socket has little room.
            let folder = Folder::new(std::env::temp_dir().join(format!("horizon-{}", &name[..16])))?;
            let file = folder.0.join("game");
            let listener = ListenerOptions::new().name(name_of(&file.to_string_lossy())?).create_tokio()?;
            (folder, format!("unix:{}", file.display()), listener)
        };
        let (send, streams) = sync_channel(MOST_WAITING);
        let listener = runtime.spawn(listen(listener, send)).abort_handle();
        Ok(Self {
            endpoint,
            word: random_word()?,
            streams,
            strangers: VecDeque::new(),
            listener,
            #[cfg(not(windows))]
            _folder: folder,
        })
    }

    /// What a game connects to. It is told with `--bridge`, or in the variable [`crate::ENVIRONMENT_VARIABLE`].
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Lets a program in that is about to start: it finds the word in its environment.
    pub fn let_in(&self, program: &mut Command) {
        program.env(WORD_VARIABLE, &self.word);
    }

    /// The game, once it has called and said the word. This never waits, so an editor asks again with its next frame.
    pub fn game(&mut self) -> Option<Caller> {
        for stream in self.streams.try_iter() {
            // Without room for two threads there is no game either.
            let Ok((link, pump)) = connection(stream).and_then(spawn_pump) else { continue };
            self.strangers.push_back(Stranger { link, pump, since: Instant::now() });
        }
        while self.strangers.len() > MOST_WAITING {
            self.strangers.pop_front();
        }
        for mut stranger in std::mem::take(&mut self.strangers) {
            match stranger.look(&self.word) {
                Is::TheGame(hello) => {
                    // Whoever else waits is let go.
                    self.strangers.clear();
                    return Some(Caller { link: stranger.link, pump: stranger.pump, hello });
                }
                Is::Unknown => self.strangers.push_back(stranger),
                Is::SomebodyElse => {}
            }
        }
        None
    }
}

impl Drop for GameDoor {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

/// Hands on whoever calls. With too many at once the last ones are sent away.
async fn listen(listener: Listener, callers: SyncSender<Stream>) {
    loop {
        match listener.accept().await {
            Ok(stream) => _ = callers.try_send(stream),
            // Somebody who was gone before being heard, or too many files open.
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
}

fn runtime() -> io::Result<&'static Runtime> {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime);
    }
    let made = Builder::new_multi_thread().worker_threads(1).thread_name("horizon-game-door").enable_all().build()?;
    Ok(RUNTIME.get_or_init(|| made))
}

/// 128 random bits as text. Without a source of them there is no door, because its word could be guessed.
fn random_word() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(windows)]
fn name_of(name: &str) -> io::Result<Name<'_>> {
    name.to_ns_name::<interprocess::local_socket::GenericNamespaced>()
}

#[cfg(not(windows))]
fn name_of(path: &str) -> io::Result<Name<'static>> {
    path.to_owned().to_fs_name::<interprocess::local_socket::GenericFilePath>()
}

#[cfg(windows)]
fn only_for_me(options: ListenerOptions<'_>) -> io::Result<ListenerOptions<'_>> {
    use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    // Everything for the owner of the pipe, nothing for anybody else. What Windows gives without this lets everyone read.
    let rights = widestring::U16CString::from_str("D:P(A;;GA;;;OW)").map_err(io::Error::other)?;
    Ok(options.security_descriptor(SecurityDescriptor::deserialize(&rights)?))
}

/// A folder that only this user can enter, for the file of a socket. It goes when this is dropped.
#[cfg(not(windows))]
struct Folder(std::path::PathBuf);

#[cfg(not(windows))]
impl Folder {
    fn new(path: std::path::PathBuf) -> io::Result<Self> {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // One that is there already is somebody else's.
        builder.create(&path)?;
        Ok(Self(path))
    }
}

#[cfg(not(windows))]
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("game"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// One direction of a connection, for a thread that waits.
struct Half {
    stream: Arc<Stream>,
    ends: watch::Receiver<bool>,
}

/// The connection was ended from this side.
fn ended() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the connection to the game was closed")
}

impl Half {
    /// Does something with the stream and waits for it, but not longer than the connection lasts.
    fn wait<T>(&mut self, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        let ends = &mut self.ends;
        runtime()?.block_on(async {
            tokio::select! {
                biased;
                _ = ends.wait_for(|ends| *ends) => Err(ended()),
                done = work => done,
            }
        })
    }
}

impl Read for Half {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let stream = Arc::clone(&self.stream);
        self.wait(async move { (&*stream).read(bytes).await })
    }
}

impl Write for Half {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let stream = Arc::clone(&self.stream);
        self.wait(async move { (&*stream).write(bytes).await })
    }

    /// Nothing is held back here, and waiting until the game has read everything would hold up the editor.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn connection(stream: Stream) -> io::Result<BridgeConnection> {
    let (end, ends) = watch::channel(false);
    let stream = Arc::new(stream);
    let half = || Half { stream: Arc::clone(&stream), ends: ends.clone() };
    Ok(BridgeConnection::from_halves(half(), half()).with_closer(move || _ = end.send(true)))
}
