//! One cloneable error for desktop host services that cannot do what was asked here.

use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Why a desktop service call did not do its work. Cloneable and comparable so it can travel in a
/// [`super::DesktopEvent`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum PlatformError {
    /// The platform, the build or the host has no way to do it. `reason` says which of them.
    #[error("{feature} isn't supported: {reason}")]
    Unsupported {
        feature: &'static str,
        reason: &'static str,
    },
    /// The caller's input could not be used.
    #[error("invalid {what}: {detail}")]
    Invalid { what: &'static str, detail: String },
    /// A file operation failed.
    #[error("{operation} {path:?} failed ({kind:?}): {message}")]
    Io {
        operation: &'static str,
        path: Option<PathBuf>,
        kind: io::ErrorKind,
        message: String,
    },
    /// A service answered with a failure of its own (browser storage quota, a provider's refusal).
    #[error("{feature} failed: {message}")]
    Backend {
        feature: &'static str,
        message: String,
    },
}

impl PlatformError {
    #[must_use]
    pub const fn unsupported(feature: &'static str, reason: &'static str) -> Self {
        Self::Unsupported { feature, reason }
    }

    #[must_use]
    pub fn invalid(what: &'static str, detail: impl Into<String>) -> Self {
        Self::Invalid {
            what,
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn backend(feature: &'static str, message: impl Into<String>) -> Self {
        Self::Backend {
            feature,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn io(operation: &'static str, path: &Path, error: &io::Error) -> Self {
        Self::Io {
            operation,
            path: Some(path.to_path_buf()),
            kind: error.kind(),
            message: error.to_string(),
        }
    }

    /// Whether the cause is that nothing is stored at the path.
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            Self::Io {
                kind: io::ErrorKind::NotFound,
                ..
            }
        )
    }

    /// Whether the platform lacks the feature, as opposed to a call that failed.
    #[must_use]
    pub const fn is_unsupported(&self) -> bool {
        matches!(self, Self::Unsupported { .. })
    }
}
