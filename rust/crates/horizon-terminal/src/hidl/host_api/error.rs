//! What can go wrong with a call a plugin makes on the terminal object, as a value the host can tell apart before it
//! becomes the text of the script's error.

use std::fmt;

/// Why a call on the terminal object did not do what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    /// The terminal object has no member by that name.
    Unknown(String),
    /// The member exists but the application running the terminal does not provide what it needs (no window to show a
    /// list in, no way to open a file). Nothing was done.
    Unsupported(String),
    /// The call acts on the focused terminal and no terminal has the focus. Nothing was done.
    NeedsFocusedView(String),
    /// An argument is missing, of the wrong kind or out of range. Nothing was done.
    BadArguments(String),
    /// The host's policy refuses it: a path outside the places a plugin may open, a program that is not there.
    Denied(String),
    /// It was tried and did not work.
    Failed(String),
}

impl HostError {
    #[must_use]
    pub fn unsupported(what: impl Into<String>) -> Self {
        Self::Unsupported(what.into())
    }

    #[must_use]
    pub fn bad(what: impl Into<String>) -> Self {
        Self::BadArguments(what.into())
    }

    #[must_use]
    pub fn denied(what: impl Into<String>) -> Self {
        Self::Denied(what.into())
    }

    #[must_use]
    pub fn failed(what: impl Into<String>) -> Self {
        Self::Failed(what.into())
    }

    /// The kind of it as one word, for a host that counts or logs them.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Unknown(_) => "unknown",
            Self::Unsupported(_) => "unsupported",
            Self::NeedsFocusedView(_) => "needs-focused-view",
            Self::BadArguments(_) => "bad-arguments",
            Self::Denied(_) => "denied",
            Self::Failed(_) => "failed",
        }
    }

    /// The words the script's error carries.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Unknown(m)
            | Self::Unsupported(m)
            | Self::NeedsFocusedView(m)
            | Self::BadArguments(m)
            | Self::Denied(m)
            | Self::Failed(m) => m,
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for HostError {}

impl From<HostError> for String {
    fn from(error: HostError) -> Self {
        error.message().to_owned()
    }
}
