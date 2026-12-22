use std::fmt;

/// Why a load did not finish with a scene.
///
/// [`LoadError::Cancelled`] and [`LoadError::Superseded`] are not failures of the work: somebody
/// asked it to stop, or asked for a newer load of the same group. Everything else is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// [`LoadHandle::cancel`](super::LoadHandle::cancel) or
    /// [`LoadingService::cancel_all`](super::LoadingService::cancel_all) stopped it.
    Cancelled,
    /// A newer load of the same group replaced it before it was built.
    Superseded,
    /// Files it waits for did not arrive.
    Content {
        /// Fetches that ended in an error: `(path, reason)`.
        failed: Vec<(String, String)>,
        /// Paths the content source has not got and is not fetching.
        missing: Vec<String>,
    },
    /// A background stage, a step stage or the scheduler failed (a panic of a worker included).
    Work(String),
    /// The scene's own build step failed (or panicked).
    Build(String),
}

impl LoadError {
    /// A failed build: what a build closure returns for anything it cannot make.
    pub fn build(message: impl fmt::Display) -> Self {
        Self::Build(message.to_string())
    }

    /// A failed stage.
    pub fn work(message: impl fmt::Display) -> Self {
        Self::Work(message.to_string())
    }

    /// Whether it ended because it was asked to, rather than because something went wrong.
    pub fn is_stop(&self) -> bool {
        matches!(self, Self::Cancelled | Self::Superseded)
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("the load was cancelled"),
            Self::Superseded => f.write_str("a newer load replaced it"),
            Self::Content { failed, missing } => {
                write!(
                    f,
                    "{} file(s) failed and {} are missing",
                    failed.len(),
                    missing.len()
                )?;
                for (path, reason) in failed {
                    write!(f, "; {path}: {reason}")?;
                }
                for path in missing {
                    write!(f, "; {path}: not found")?;
                }
                Ok(())
            }
            Self::Work(message) => write!(f, "loading work failed: {message}"),
            Self::Build(message) => write!(f, "building the scene failed: {message}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<crate::core::threading::Cancelled> for LoadError {
    fn from(_: crate::core::threading::Cancelled) -> Self {
        Self::Cancelled
    }
}

#[cfg(feature = "assets")]
impl From<crate::assets2d::AssetError> for LoadError {
    fn from(error: crate::assets2d::AssetError) -> Self {
        Self::Build(error.to_string())
    }
}
