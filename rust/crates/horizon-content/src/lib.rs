//! Read-only game content for Horizon: a source trait with disk, in-memory (package),
//! overlay and fetched (browser) implementations, an installed [`ContentStore`] that gives
//! caches a stable identity, scoped asset caches with finalizers, change watching and
//! HIDL-backed localization and scripts.
//!
//! Path rules live in [`paths`] and errors in [`error`]; every source goes through them.
pub mod assets;
pub mod disk;
pub mod error;
pub mod fetch;
pub mod localization;
pub mod memory;
pub mod overlay;
pub mod paths;
pub mod primed;
pub mod scripts;
pub mod source;
#[cfg(not(target_arch = "wasm32"))]
pub mod squeezed;
pub mod state;
pub mod watch;

pub use assets::{AssetCache, AssetHandle, AssetScope, AssetScopeGuard};
pub use disk::DiskSource;
pub use error::ContentError;
#[cfg(target_arch = "wasm32")]
pub use fetch::{Part, fetch_part};
pub use fetch::{FetchLimits, FetchReport, FetchSource, ReplacedHook};
pub use localization::{LocaleSnapshot, Localization};
pub use memory::MemorySource;
pub use overlay::OverlaySource;
pub use primed::{DEFAULT_MAX_TOTAL_BYTES, Primed, PrimedSource};
pub use scripts::{IncludeResolver, ScriptRun, SourceIncludeResolver, run_script};
pub use source::{ContentSource, ContentStore, FoundContent, ReadAll, normalize_path};
pub use state::LoadState;
pub use watch::ReloadWatcher;

/// Embedded byte-backed virtual source for WASM/packaged 2D assets.
pub type EmbeddedSource = MemorySource;
