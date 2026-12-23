//! Cooked files that turn out to be damaged when somebody reads them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

type Mend = dyn Fn(&Path) -> Option<PathBuf> + Send + Sync;

/// Makes a cooked file again while whoever wants to read it waits, and says where it is now. It comes with everything
/// that is read from the cache after the cook that gave it, and knows what that was made from.
///
/// All of them count as equal, because it makes no difference to what is in a file.
#[derive(Clone, Default)]
pub struct Mender(Option<Arc<Mend>>);

impl Mender {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn new(mend: impl Fn(&Path) -> Option<PathBuf> + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(mend)))
    }

    /// `None` if nobody knows how, or it can't be made any more. Takes as long as a cook, so call it on a worker.
    pub fn mend(&self, file: &Path) -> Option<PathBuf> {
        self.0.as_ref()?(file)
    }
}

impl PartialEq for Mender {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Mender {}

impl std::fmt::Debug for Mender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "Mender" } else { "None" })
    }
}
