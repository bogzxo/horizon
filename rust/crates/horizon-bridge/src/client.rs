//! The game's side of the editor connection, as `HorizonBridgeAgent` makes it: connect to
//! the endpoint the editor opened (`HORIZON_EDITOR_BRIDGE`), wait for it to be there for a
//! few seconds, carry the messages on two threads, and go again when the connection ends.
//!
//! Everything here is a call the application makes. Nothing connects, listens or starts a
//! thread by itself, and the only place it connects to is the endpoint it is told of: a
//! pipe, a socket file, or a port of this computer. Not available in a browser.

use std::io;
use std::thread;
use std::time::{Duration, Instant};

use crate::protocol::{ENVIRONMENT_VARIABLE, HelloMessage};
use crate::pump::{PumpHandle, spawn_pump};
use crate::session::{Bridge2DSession, BridgeHostError, MemoryLink};
use crate::transport::{BridgeConnection, BridgeEndpoint, connect_endpoint};

/// How long to wait for the editor's endpoint to appear and how often to look
/// (`pipe.ConnectAsync(5000, ct)` in `ConnectTransportAsync`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectOptions {
    pub timeout: Duration,
    pub retry_interval: Duration,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            retry_interval: Duration::from_millis(50),
        }
    }
}

/// Whether trying again can help: the editor has not made its endpoint yet, or has not
/// accepted yet, or all its pipe instances are busy (`ERROR_PIPE_BUSY`).
fn worth_retrying(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
            | io::ErrorKind::AddrNotAvailable
    ) || error.raw_os_error() == Some(231)
}

/// Connects to `endpoint`, trying again for as long as the options say while the editor
/// is not there yet. Any other failure is returned at once.
pub fn connect_with_retry(endpoint: &str, options: ConnectOptions) -> io::Result<BridgeConnection> {
    let started = Instant::now();
    loop {
        match connect_endpoint(endpoint) {
            Ok(connection) => return Ok(connection),
            Err(error) if worth_retrying(&error) && started.elapsed() < options.timeout => {
                thread::sleep(options.retry_interval.min(options.timeout));
            }
            Err(error) => return Err(error),
        }
    }
}

/// The connection of one game to one editor endpoint, which can be made again.
///
/// ```ignore
/// let mut client = BridgeClient::new("unix:/tmp/hex.sock")?;
/// let link = client.connect()?;
/// let mut session = Bridge2DSession::new(link, width, height)?;
/// session.send_hello(&hello)?;
/// // every frame: session.poll(), publish frames, and when it says Disconnected:
/// client.reconnect(&mut session, &hello)?;
/// ```
pub struct BridgeClient {
    endpoint: String,
    options: ConnectOptions,
    pump: Option<PumpHandle>,
    connections: u32,
}

impl BridgeClient {
    /// A client for `endpoint`. Only the text is checked, nothing is connected.
    pub fn new(endpoint: &str) -> io::Result<Self> {
        BridgeEndpoint::parse(endpoint)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Ok(Self {
            endpoint: endpoint.trim().to_owned(),
            options: ConnectOptions::default(),
            pump: None,
            connections: 0,
        })
    }

    /// A client for the endpoint named in `HORIZON_EDITOR_BRIDGE`, which a game started by
    /// the editor is given. `None` when the variable is not set or is empty. Nothing is
    /// connected.
    pub fn from_environment() -> Option<io::Result<Self>> {
        let value = std::env::var(ENVIRONMENT_VARIABLE).ok()?;
        let value = value.trim();
        (!value.is_empty()).then(|| Self::new(value))
    }

    #[must_use]
    pub fn with_options(mut self, options: ConnectOptions) -> Self {
        self.options = options;
        self
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// How many times a connection was made, the first and every one after it.
    pub fn connections(&self) -> u32 {
        self.connections
    }

    /// Whether the last connection is still carrying messages.
    pub fn is_connected(&self) -> bool {
        self.pump.as_ref().is_some_and(|p| !p.is_finished())
    }

    /// Connects (waiting for the editor as [`ConnectOptions`] says) and starts the two
    /// threads. A connection this client made before is ended first. The returned link is the
    /// session's end.
    pub fn connect(&mut self) -> io::Result<MemoryLink> {
        self.disconnect();
        let connection = connect_with_retry(&self.endpoint, self.options)?;
        let (link, pump) = spawn_pump(connection)?;
        self.pump = Some(pump);
        self.connections += 1;
        Ok(link)
    }

    /// Makes a new connection and puts the session on it, saying `hello` again.
    pub fn reconnect(
        &mut self,
        session: &mut Bridge2DSession,
        hello: &HelloMessage,
    ) -> Result<(), BridgeClientError> {
        let link = self.connect().map_err(BridgeClientError::Connect)?;
        session
            .reconnect(link, hello)
            .map_err(BridgeClientError::Session)
    }

    /// Ends the connection and its threads. The editor sees the pipe close.
    pub fn disconnect(&mut self) {
        if let Some(mut pump) = self.pump.take() {
            pump.shutdown();
        }
    }
}

impl Drop for BridgeClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// What went wrong making a connection again.
#[derive(Debug)]
pub enum BridgeClientError {
    Connect(io::Error),
    Session(BridgeHostError),
}

impl std::fmt::Display for BridgeClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(e) => write!(f, "could not connect to the editor: {e}"),
            Self::Session(e) => write!(f, "could not say hello again: {e}"),
        }
    }
}

impl std::error::Error for BridgeClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(e) => Some(e),
            Self::Session(e) => Some(e),
        }
    }
}
