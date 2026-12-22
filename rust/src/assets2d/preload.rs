use horizon_content::{FetchReport, FetchSource, LoadState};

use super::store::Assets2D;

/// A set of files a scene needs before it can start, followed while they arrive.
///
/// Natively every file is readable at once and the first [`Preload::poll`] says so. In a
/// browser the files are fetched ([`Preload::fetch`]) and the scene shows a loading screen until
/// [`LoadProgress::is_complete`], then reads them with the ordinary loaders.
#[derive(Debug, Clone, Default)]
pub struct Preload {
    paths: Vec<String>,
}

impl Preload {
    /// Follows `paths` without fetching them (something else is).
    pub fn new(paths: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            paths: paths.into_iter().map(Into::into).collect(),
        }
    }

    /// Starts fetching `paths` into `source` and follows them. They are pending from this call
    /// on. `done` gets the final report (successes and failures) once, from the browser's event
    /// loop (natively, before this returns).
    pub fn fetch(
        source: &FetchSource,
        paths: Vec<String>,
        done: impl FnOnce(FetchReport) + 'static,
    ) -> Self {
        source.spawn_fetch(paths.clone(), done);
        Self { paths }
    }

    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Where every path is now.
    pub fn poll(&self, assets: &Assets2D) -> LoadProgress {
        let mut progress = LoadProgress {
            total: self.paths.len(),
            ..LoadProgress::default()
        };
        for path in &self.paths {
            match assets.store().load_state(path) {
                LoadState::Loaded => progress.loaded += 1,
                LoadState::Pending => progress.pending += 1,
                LoadState::Failed(message) => progress.failed.push((path.clone(), message)),
                LoadState::Missing => progress.missing.push(path.clone()),
            }
        }
        progress
    }
}

/// How far a [`Preload`] got.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadProgress {
    pub total: usize,
    pub loaded: usize,
    pub pending: usize,
    /// Fetches that ended in an error: `(path, reason)`.
    pub failed: Vec<(String, String)>,
    /// Paths the source has not got and is not fetching.
    pub missing: Vec<String>,
}

impl LoadProgress {
    /// Nothing is still arriving (some may have failed).
    pub fn is_complete(&self) -> bool {
        self.pending == 0
    }

    /// Everything arrived.
    pub fn is_success(&self) -> bool {
        self.loaded == self.total
    }

    /// 0 to 1 for a progress bar: files that have settled, failed ones included.
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            1.0
        } else {
            (self.total - self.pending) as f32 / self.total as f32
        }
    }
}
