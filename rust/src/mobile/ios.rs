//! The iOS adapter. `winit` runs UIKit's application and scene lifecycle itself (the C#
//! `HorizonAppDelegate`, `HorizonSceneDelegate`, `HorizonViewController` and `HorizonMetalView` are
//! its `UIApplicationMain`, window and `CAMetalLayer` view), and the engine answers `Suspended` by
//! giving the surface up, as `IosSession` does in `applicationDidEnterBackground`. What is left
//! for Rust is where an app writes, and the safe area, which is read from the window in
//! [`super::MobileServices`] (`inner_size` is the safe area on iOS, `outer_size` the screen).

use super::storage::MobileStorageRoots;
use crate::desktop::{HostOs, PathRoots, PlatformError, PlatformPaths};
use std::path::{Path, PathBuf};

/// The folders of an app whose container is `home` (the app sandbox, what `HOME` is on iOS):
/// Application Support for settings, data and state, Caches for what can be made again, as C#
/// `IosStorageRoots.Of` asks `NSSearchPath` for.
pub fn storage_roots_for_home(home: &Path) -> Result<MobileStorageRoots, PlatformError> {
    let roots = PathRoots::resolve(HostOs::Apple, Some(home), &|_| None)?;
    MobileStorageRoots::new(&roots.config, &roots.cache)
}

/// Where `horizon.env` is read from, `Documents` of the container (C# `IosBootstrap`).
#[must_use]
pub fn documents_for_home(home: &Path) -> PathBuf {
    home.join("Documents")
}

/// The running app's folders. The container is the process's `HOME`.
pub fn storage_roots() -> Result<MobileStorageRoots, PlatformError> {
    storage_roots_for_home(&PlatformPaths::home()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_roots_are_application_support_and_caches() {
        let home = std::env::temp_dir().join("horizon-ios-home");
        let roots = storage_roots_for_home(&home).unwrap();
        let support = home.join("Library").join("Application Support");
        assert_eq!(roots.files, support);
        assert_eq!(roots.config, support.join("config"));
        assert_eq!(roots.state, support.join("state"));
        assert_eq!(roots.cache, home.join("Library").join("Caches"));
        assert_eq!(documents_for_home(&home), home.join("Documents"));
    }
}
