//! The Android adapter: what `winit`'s `android-activity` glue gives a Rust program in place of the
//! C# `HorizonActivity` / `AndroidSession` / `AndroidBootstrap`. A launcher crate (`mobile/android`)
//! owns `android_main` (which needs `#[unsafe(no_mangle)]`, forbidden in this crate), hands the
//! `AndroidApp` to [`install`], and runs the game.
//!
//! The surface's coming and going (`surfaceCreated`, `surfaceDestroyed`, the render thread detach
//! of `AndroidSession.Surface.cs`) is `winit`'s `Resumed` and `Suspended`, which the engine host
//! already answers by dropping and making the swapchain again. Fullscreen and keep-screen-on go
//! through `ANativeActivity_setWindowFlags`. Hiding the navigation bar (immersive sticky) and the
//! cutout mode need the activity's theme, see `mobile/android/res`.

use crate::desktop::PlatformError;
use std::path::{Path, PathBuf};

/// Android keeps an app's `files` and `cache` folders side by side under its data folder
/// (`Context.getFilesDir()` and `getCacheDir()`: `/data/user/0/<package>/files` and `.../cache`).
/// `android-activity` gives the files folder (`internal_data_path`) and no cache folder without
/// JNI, so the cache is the sibling. `None` for a path with no parent.
#[must_use]
pub fn cache_folder_beside(files: &Path) -> Option<PathBuf> {
    files.parent().map(|data| data.join("cache"))
}

#[cfg(target_os = "android")]
mod native {
    use super::cache_folder_beside;
    use crate::desktop::PlatformError;
    use crate::mobile::storage::MobileStorageRoots;
    use crate::mobile::{MobileConfig, MobileError};
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use winit::event_loop::EventLoopBuilder;
    use winit::platform::android::EventLoopBuilderExtAndroid;
    use winit::platform::android::activity::{AndroidApp, WindowManagerFlags};

    static APP: OnceLock<AndroidApp> = OnceLock::new();

    /// Keeps the `AndroidApp` `android_main` was given, once a process. The engine's event loop
    /// is made with it, see [`crate::mobile::prepare_event_loop`].
    pub fn install(app: AndroidApp) -> Result<(), MobileError> {
        APP.set(app).map_err(|_| MobileError::AppAlreadyInstalled)
    }

    /// The installed app, `None` before [`install`].
    #[must_use]
    pub fn installed() -> Option<&'static AndroidApp> {
        APP.get()
    }

    pub(crate) fn prepare<T: 'static>(
        builder: &mut EventLoopBuilder<T>,
    ) -> Result<(), MobileError> {
        let app = APP.get().ok_or(MobileError::AppNotInstalled)?;
        builder.with_android_app(app.clone());
        Ok(())
    }

    /// The app's private folders: `Context.FilesDir` and its cache sibling.
    pub fn storage_roots(app: &AndroidApp) -> Result<MobileStorageRoots, PlatformError> {
        let files = app.internal_data_path().ok_or(PlatformError::Unsupported {
            feature: "app storage",
            reason: "the activity has no internal data path",
        })?;
        let cache = cache_folder_beside(&files).ok_or(PlatformError::Unsupported {
            feature: "app storage",
            reason: "the files folder has no parent to find the cache beside",
        })?;
        MobileStorageRoots::new(&files, &cache)
    }

    /// The app's folder on shared storage (`adb pull` reads it without `run-as`), where
    /// screenshots and check reports go. `None` when no shared storage is mounted.
    #[must_use]
    pub fn external_files(app: &AndroidApp) -> Option<PathBuf> {
        app.external_data_path()
    }

    /// Opens the APK's asset manager as a [`crate::mobile::assets::AndroidAssetSource`] under
    /// `roots` (or [`crate::mobile::assets::DEFAULT_ROOTS`]). Call from the `android_main` thread.
    #[cfg(feature = "assets")]
    pub fn open_asset_source(
        app: &AndroidApp,
        roots: Option<&[&str]>,
    ) -> Result<crate::mobile::assets::AndroidAssetSource, horizon_content::ContentError> {
        crate::mobile::assets::AndroidAssetSource::open(app.clone(), roots)
    }

    /// Opens the APK's asset manager reading nested-directory entries from `manifest_path`.
    #[cfg(feature = "assets")]
    pub fn open_asset_source_with_manifest(
        app: &AndroidApp,
        roots: Option<&[&str]>,
        manifest_path: &str,
    ) -> Result<crate::mobile::assets::AndroidAssetSource, horizon_content::ContentError> {
        crate::mobile::assets::AndroidAssetSource::open_with_manifest(
            app.clone(),
            roots,
            manifest_path,
        )
    }

    /// Opens the APK's asset manager and installs it as the process-wide
    /// [`horizon_content::ContentStore::global`] source.
    #[cfg(feature = "assets")]
    pub fn install_asset_source(
        app: &AndroidApp,
        roots: Option<&[&str]>,
    ) -> Result<
        std::sync::Arc<crate::mobile::assets::AndroidAssetSource>,
        horizon_content::ContentError,
    > {
        let source = std::sync::Arc::new(open_asset_source(app, roots)?);
        horizon_content::ContentStore::global().install(source.clone());
        Ok(source)
    }

    /// Opens the APK's asset manager with an explicit packaged manifest and installs it into
    /// [`horizon_content::ContentStore::global`].
    #[cfg(feature = "assets")]
    pub fn install_asset_source_with_manifest(
        app: &AndroidApp,
        roots: Option<&[&str]>,
        manifest_path: &str,
    ) -> Result<
        std::sync::Arc<crate::mobile::assets::AndroidAssetSource>,
        horizon_content::ContentError,
    > {
        let source = std::sync::Arc::new(open_asset_source_with_manifest(
            app,
            roots,
            manifest_path,
        )?);
        horizon_content::ContentStore::global().install(source.clone());
        Ok(source)
    }

    /// Fullscreen and the screen kept on, as `HorizonActivity.GoFullscreen` asks for the window.
    /// Clears flags that are disabled so dynamic `MobileConfig` updates take effect both ways.
    pub fn set_window_flags(config: &MobileConfig) {
        let Some(app) = APP.get() else { return };
        let mut add = WindowManagerFlags::empty();
        let mut remove = WindowManagerFlags::empty();
        if config.keep_screen_on {
            add |= WindowManagerFlags::KEEP_SCREEN_ON;
        } else {
            remove |= WindowManagerFlags::KEEP_SCREEN_ON;
        }
        if config.fullscreen {
            add |= WindowManagerFlags::FULLSCREEN;
        } else {
            remove |= WindowManagerFlags::FULLSCREEN;
        }
        app.set_window_flags(add, remove);
    }

    pub(crate) fn apply_window_flags(config: &MobileConfig) {
        set_window_flags(config);
    }

    /// Requests showing Android's soft keyboard via `android-activity`'s safe wrapper.
    pub fn show_soft_input(app: &AndroidApp, show_implicit: bool) {
        app.show_soft_input(show_implicit);
    }

    /// Requests hiding Android's soft keyboard via `android-activity`'s safe wrapper.
    pub fn hide_soft_input(app: &AndroidApp, hide_implicit_only: bool) {
        app.hide_soft_input(hide_implicit_only);
    }

    /// The content rectangle of the window, in the surface's pixels.
    #[must_use]
    pub(crate) fn content_rect(
        window: &winit::window::Window,
    ) -> crate::mobile::display::PixelRect {
        use winit::platform::android::WindowExtAndroid;
        let rect = window.content_rect();
        crate::mobile::display::PixelRect::new(rect.left, rect.top, rect.right, rect.bottom)
    }
}

#[cfg(target_os = "android")]
pub(crate) use native::{apply_window_flags, content_rect, prepare};
#[cfg(all(target_os = "android", feature = "assets"))]
pub use native::{
    install_asset_source, install_asset_source_with_manifest, open_asset_source,
    open_asset_source_with_manifest,
};
#[cfg(target_os = "android")]
pub use native::{
    external_files, hide_soft_input, install, installed, set_window_flags, show_soft_input,
    storage_roots,
};

/// What a program asking for Android's services on another platform is told.
#[must_use]
pub fn unsupported_here() -> PlatformError {
    PlatformError::unsupported("Android host", "this build does not target Android")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_is_beside_the_files_folder() {
        assert_eq!(
            cache_folder_beside(Path::new("/data/user/0/dev.horizon.testing/files")),
            Some(PathBuf::from("/data/user/0/dev.horizon.testing/cache"))
        );
        assert_eq!(cache_folder_beside(Path::new("")), None);
    }
}
