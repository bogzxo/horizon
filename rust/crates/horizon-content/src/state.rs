//! Where a file is on its way to being readable.

/// What a source can say about a path that is not (yet) readable.
///
/// Disk and package sources only ever answer [`LoadState::Loaded`] or [`LoadState::Missing`].
/// A source that gets its bytes later (see [`crate::PrimedSource`]) also reports the files it is
/// waiting for and the ones that failed, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    /// The source has no such file and is not fetching it.
    Missing,
    /// A fetch for the file was started and has not finished.
    Pending,
    /// The file can be read.
    Loaded,
    /// The fetch ended in an error (the message says which).
    Failed(String),
}

impl LoadState {
    /// Loaded, or failed for good: nothing more will happen without a new request.
    pub fn is_settled(&self) -> bool {
        !matches!(self, Self::Pending)
    }

    pub fn is_loaded(&self) -> bool {
        matches!(self, Self::Loaded)
    }

    /// Which of two answers from two sources to believe for the same path: a readable file
    /// beats a fetch under way, which beats a failure, which beats nothing.
    pub fn best(self, other: Self) -> Self {
        fn rank(state: &LoadState) -> u8 {
            match state {
                LoadState::Loaded => 3,
                LoadState::Pending => 2,
                LoadState::Failed(_) => 1,
                LoadState::Missing => 0,
            }
        }
        if rank(&other) > rank(&self) {
            other
        } else {
            self
        }
    }
}
