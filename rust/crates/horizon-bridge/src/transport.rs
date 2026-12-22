use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::protocol::{BridgeMessage, BridgeMessageError, read_frame, write_frame};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeEndpoint {
    NamedPipe(String),
    UnixSocket(PathBuf),
    Tcp(String),
}

impl BridgeEndpoint {
    pub fn parse(endpoint: &str) -> Result<Self, String> {
        let endpoint = endpoint.trim();
        if endpoint.is_empty() {
            return Err("bridge endpoint is empty".to_owned());
        }
        if let Some(rest) = strip_prefix_ignore_case(endpoint, "unix:") {
            if rest.is_empty() {
                return Err("unix socket endpoint is missing path".to_owned());
            }
            return Ok(Self::UnixSocket(PathBuf::from(rest)));
        }
        if let Some(rest) = strip_prefix_ignore_case(endpoint, "tcp:") {
            if rest.is_empty() {
                return Err("tcp endpoint is missing address".to_owned());
            }
            return Ok(Self::Tcp(rest.to_owned()));
        }
        if let Some(rest) = strip_prefix_ignore_case(endpoint, r"\\.\pipe\") {
            return Ok(Self::NamedPipe(rest.to_owned()));
        }
        #[cfg(not(windows))]
        {
            if endpoint.starts_with('/')
                || endpoint.starts_with("./")
                || endpoint.to_ascii_lowercase().ends_with(".sock")
            {
                return Ok(Self::UnixSocket(PathBuf::from(endpoint)));
            }
        }
        Ok(Self::NamedPipe(endpoint.to_owned()))
    }
}

/// The text after `prefix` when `text` starts with it in any case, as the C# endpoint
/// checks do (`StartsWith(.., OrdinalIgnoreCase)`).
fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

impl fmt::Display for BridgeEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NamedPipe(name) => write!(f, r"\\.\pipe\{name}"),
            Self::UnixSocket(path) => write!(f, "unix:{}", path.display()),
            Self::Tcp(addr) => write!(f, "tcp:{addr}"),
        }
    }
}

pub trait ReadWrite: Read + Write {}
impl<T: Read + Write + ?Sized> ReadWrite for T {}

/// One duplex stream, or a reader and a writer that can be used from different threads.
enum Stream {
    Single(Box<dyn ReadWrite + Send>),
    Split {
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
    },
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Single(stream) => stream.read(buf),
            Self::Split { reader, .. } => reader.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Single(stream) => stream.write(buf),
            Self::Split { writer, .. } => writer.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Single(stream) => stream.flush(),
            Self::Split { writer, .. } => writer.flush(),
        }
    }
}

/// Ends a connection from another thread, so a thread blocked reading it wakes up.
pub type Closer = Arc<dyn Fn() + Send + Sync>;

pub struct BridgeConnection {
    stream: Stream,
    closer: Option<Closer>,
}

/// The parts of a split connection, for the threads that carry it.
pub struct ConnectionParts {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// Ends the connection from outside of the two threads, when the stream can be ended
    /// from outside. A socket can, and so can the Windows pipe (its own thread is stopped). A
    /// connection built from plain halves has none, and then the reading thread ends when the
    /// peer closes.
    pub closer: Option<Closer>,
}

impl fmt::Debug for BridgeConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BridgeConnection").finish_non_exhaustive()
    }
}

impl BridgeConnection {
    pub fn new<T: Read + Write + Send + 'static>(stream: T) -> Self {
        Self {
            stream: Stream::Single(Box::new(stream)),
            closer: None,
        }
    }

    /// A connection whose reading and writing halves can be given to different threads,
    /// for a stream that can be cloned (a socket, a pipe handle).
    pub fn from_halves<R, W>(reader: R, writer: W) -> Self
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        Self {
            stream: Stream::Split {
                reader: Box::new(reader),
                writer: Box::new(writer),
            },
            closer: None,
        }
    }

    /// Says how to end the connection from another thread (`TcpStream::shutdown`).
    #[must_use]
    pub fn with_closer(mut self, closer: impl Fn() + Send + Sync + 'static) -> Self {
        self.closer = Some(Arc::new(closer));
        self
    }

    /// The reading and writing halves, or the connection back when it is a single stream
    /// that cannot be split.
    pub fn into_halves(self) -> Result<(Box<dyn Read + Send>, Box<dyn Write + Send>), Self> {
        self.into_parts().map(|parts| (parts.reader, parts.writer))
    }

    /// Like [`into_halves`](Self::into_halves), with the way to end the connection.
    pub fn into_parts(self) -> Result<ConnectionParts, Self> {
        match self.stream {
            Stream::Split { reader, writer } => Ok(ConnectionParts {
                reader,
                writer,
                closer: self.closer,
            }),
            stream @ Stream::Single(_) => Err(Self {
                stream,
                closer: self.closer,
            }),
        }
    }

    pub fn send_json(&mut self, message: &Value) -> Result<(), BridgeMessageError> {
        write_frame(&mut self.stream, message)
    }

    pub fn send(&mut self, message: &BridgeMessage) -> Result<(), BridgeMessageError> {
        self.send_json(&message.to_json())
    }

    pub fn read_json(&mut self) -> Result<Option<Value>, BridgeMessageError> {
        read_frame(&mut self.stream)
    }

    pub fn read_message(&mut self) -> Result<Option<BridgeMessage>, BridgeMessageError> {
        match self.read_json()? {
            Some(v) => Ok(Some(BridgeMessage::from_json(&v)?)),
            None => Ok(None),
        }
    }

    pub fn into_inner(self) -> Box<dyn ReadWrite + Send> {
        match self.stream {
            Stream::Single(stream) => stream,
            split @ Stream::Split { .. } => Box::new(split),
        }
    }
}

/// The address of a `tcp:` endpoint, which must be one of this computer: the bridge is a
/// local service. It is not carried to another machine, as a pipe or a socket file cannot be.
pub(crate) fn loopback_address(address: &str) -> io::Result<std::net::SocketAddr> {
    use std::net::ToSocketAddrs;
    let mut found = None;
    for candidate in address.to_socket_addrs()? {
        if !candidate.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the bridge only connects to this computer, not to {candidate}"),
            ));
        }
        found.get_or_insert(candidate);
    }
    found.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the address names no host"))
}

/// A connection over a socket, with the way to end it from another thread.
pub(crate) fn tcp_connection(stream: std::net::TcpStream) -> io::Result<BridgeConnection> {
    stream.set_nodelay(true).ok();
    let closer = stream.try_clone()?;
    Ok(
        BridgeConnection::from_halves(stream.try_clone()?, stream).with_closer(move || {
            let _ = closer.shutdown(std::net::Shutdown::Both);
        }),
    )
}

/// Connects once, to the endpoint the game was told of (a pipe, a socket file, or a port of
/// this computer). Nothing is retried, see [`crate::ConnectOptions`] for that.
pub fn connect_endpoint(endpoint: &str) -> Result<BridgeConnection, io::Error> {
    let parsed = BridgeEndpoint::parse(endpoint)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    match parsed {
        BridgeEndpoint::NamedPipe(name) => connect_named_pipe_impl(&name),
        BridgeEndpoint::UnixSocket(path) => connect_unix_socket_impl(&path),
        BridgeEndpoint::Tcp(addr) => {
            let target = loopback_address(&addr)?;
            tcp_connection(std::net::TcpStream::connect(target)?)
        }
    }
}

#[cfg(windows)]
pub fn connect_named_pipe(name: &str) -> Result<BridgeConnection, io::Error> {
    connect_named_pipe_impl(name)
}

#[cfg(windows)]
fn connect_named_pipe_impl(name: &str) -> Result<BridgeConnection, io::Error> {
    crate::windows_pipe::connect(name)
}

#[cfg(not(windows))]
fn connect_named_pipe_impl(_name: &str) -> Result<BridgeConnection, io::Error> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "named pipes are only supported on Windows",
    ))
}

#[cfg(unix)]
pub fn connect_unix_socket(path: impl AsRef<Path>) -> Result<BridgeConnection, io::Error> {
    connect_unix_socket_impl(path.as_ref())
}

#[cfg(unix)]
fn connect_unix_socket_impl(path: &Path) -> Result<BridgeConnection, io::Error> {
    use std::os::unix::net::UnixStream;
    let stream = UnixStream::connect(path)?;
    let closer = stream.try_clone()?;
    Ok(
        BridgeConnection::from_halves(stream.try_clone()?, stream).with_closer(move || {
            let _ = closer.shutdown(std::net::Shutdown::Both);
        }),
    )
}

#[cfg(not(unix))]
fn connect_unix_socket_impl(_path: &Path) -> Result<BridgeConnection, io::Error> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "unix domain sockets are only supported on unix",
    ))
}
