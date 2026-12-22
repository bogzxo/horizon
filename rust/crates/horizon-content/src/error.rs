//! Errors for content sources, mirroring the C# exceptions (`FileNotFoundException`,
//! `ArgumentException` for bad paths and `IOException` for disk reads).

use std::{fmt, io};

/// An error reading or resolving content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentError {
    /// The file is not in the source. `path` is the path as asked for.
    NotFound { path: String },
    /// The path cannot name a file in this source (it leaves the package, is rooted
    /// where a relative path is required, and so on).
    InvalidPath { path: String, reason: String },
    /// The underlying storage failed (only disk sources produce this today).
    Io { path: String, message: String },
    /// Bytes were found but are not usable content (a missing script include, and so on).
    InvalidData(String),
    /// The file is on its way (a browser fetch has not finished). Ask again later.
    Pending { path: String },
}

impl ContentError {
    pub fn not_found(path: &str) -> Self {
        Self::NotFound {
            path: path.to_string(),
        }
    }

    pub fn invalid_path(path: &str, reason: impl Into<String>) -> Self {
        Self::InvalidPath {
            path: path.to_string(),
            reason: reason.into(),
        }
    }

    pub fn pending(path: &str) -> Self {
        Self::Pending {
            path: path.to_string(),
        }
    }

    /// The content error an `io::Error` from a source carries, if it was made from one.
    pub fn of(error: &io::Error) -> Option<&ContentError> {
        error.get_ref()?.downcast_ref::<ContentError>()
    }

    /// The content error behind an `io::Error` from a source, or an `Io` error for any other.
    pub fn from_io(path: &str, error: &io::Error) -> Self {
        match Self::of(error) {
            Some(content) => content.clone(),
            None if error.kind() == io::ErrorKind::NotFound => Self::not_found(path),
            None => Self::io(path, error.to_string()),
        }
    }

    /// Whether the content is still arriving rather than missing or broken.
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }

    pub fn io(path: &str, message: impl Into<String>) -> Self {
        Self::Io {
            path: path.to_string(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ContentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContentError::NotFound { path } => write!(f, "Content '{path}' was not found."),
            ContentError::InvalidPath { reason, .. } => write!(f, "{reason}"),
            ContentError::Io { path, message } => write!(f, "Reading '{path}' failed: {message}"),
            ContentError::InvalidData(message) => write!(f, "{message}"),
            ContentError::Pending { path } => write!(f, "Content '{path}' is still loading."),
        }
    }
}

impl std::error::Error for ContentError {}

/// Convenience alias used across the crate.
pub type Result<T> = std::result::Result<T, ContentError>;

impl From<ContentError> for io::Error {
    fn from(error: ContentError) -> Self {
        let kind = match &error {
            ContentError::NotFound { .. } => io::ErrorKind::NotFound,
            ContentError::InvalidPath { .. } => io::ErrorKind::InvalidInput,
            ContentError::Io { .. } => io::ErrorKind::Other,
            ContentError::InvalidData(_) => io::ErrorKind::InvalidData,
            ContentError::Pending { .. } => io::ErrorKind::WouldBlock,
        };
        io::Error::new(kind, error)
    }
}
