//! The picture a window shows in its corner and on the taskbar. Mirrors C#
//! `DesktopWindow.Icon` (`WindowManagerConfiguration.WindowIcon`): a PNG, read from a path
//! (relative paths are beside the program) or handed over as bytes or pixels. A picture that
//! cannot be read leaves the system's icon and says why in [`WindowIconStatus`].

use super::clipboard::{RgbaImageData, decode_png};
use super::error::PlatformError;
use super::paths::PlatformPaths;
use std::path::{Path, PathBuf};
use winit::window::{Icon, Window, WindowAttributes};

/// Where a window icon comes from.
#[derive(Clone, Debug)]
pub enum WindowIconSource {
    /// A `.png` file; a relative path is taken from the program's folder.
    File(PathBuf),
    Png(Vec<u8>),
    Rgba(RgbaImageData),
}

/// What became of the icon a window was asked to take.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WindowIconStatus {
    #[default]
    NotRequested,
    Applied,
    /// This platform does not show a window icon (the reason says why).
    Unsupported(&'static str),
    /// The picture could not be used; the window keeps the system's icon.
    Failed(PlatformError),
}

impl WindowIconSource {
    /// Decodes the picture into an icon. Reads the file when the source is one.
    pub fn load(&self) -> Result<Icon, PlatformError> {
        let image = match self {
            Self::File(path) => {
                let file = resolve(path);
                let bytes = std::fs::read(&file)
                    .map_err(|e| PlatformError::io("read window icon", &file, &e))?;
                decode(&bytes)?
            }
            Self::Png(bytes) => decode(bytes)?,
            Self::Rgba(image) => image.clone(),
        };
        Icon::from_rgba(image.rgba, image.width, image.height)
            .map_err(|e| PlatformError::invalid("window icon", e.to_string()))
    }
}

fn decode(png: &[u8]) -> Result<RgbaImageData, PlatformError> {
    decode_png(png).map_err(|e| PlatformError::invalid("window icon", e.to_string()))
}

fn resolve(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    PlatformPaths::program().map_or_else(|_| path.to_path_buf(), |dir| dir.join(path))
}

/// `Ok` when a window icon shows on this platform and session, otherwise why not. macOS takes the
/// icon from the app bundle (as C# does, which skips it there), Wayland from the app id.
pub fn window_icon_support() -> Result<(), &'static str> {
    if cfg!(target_arch = "wasm32") {
        Err("a browser tab's icon is the page's, not the window's")
    } else if cfg!(any(target_os = "android", target_os = "ios")) {
        Err("a phone's icon is the app's")
    } else if cfg!(target_os = "macos") {
        Err("macOS takes the icon from the app bundle")
    } else if cfg!(windows) {
        Ok(())
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        && std::env::var("WINIT_UNIX_BACKEND").map_or(true, |b| b != "x11")
    {
        Err("Wayland compositors take the icon from the application id")
    } else {
        Ok(())
    }
}

/// Puts the icon on the attributes a window is created from (small and, on Windows, taskbar icon).
pub fn apply_to_attributes(
    attrs: WindowAttributes,
    source: &WindowIconSource,
) -> (WindowAttributes, WindowIconStatus) {
    if let Err(reason) = window_icon_support() {
        return (attrs, WindowIconStatus::Unsupported(reason));
    }
    match source.load() {
        Ok(icon) => {
            #[cfg(windows)]
            let attrs = {
                use winit::platform::windows::WindowAttributesExtWindows;
                attrs.with_taskbar_icon(Some(icon.clone()))
            };
            (
                attrs.with_window_icon(Some(icon)),
                WindowIconStatus::Applied,
            )
        }
        Err(e) => (attrs, WindowIconStatus::Failed(e)),
    }
}

/// Puts the icon on a window that exists (`None` goes back to the system's).
pub fn apply_to_window(window: &Window, source: Option<&WindowIconSource>) -> WindowIconStatus {
    if let Err(reason) = window_icon_support() {
        return WindowIconStatus::Unsupported(reason);
    }
    let icon = match source.map(WindowIconSource::load).transpose() {
        Ok(icon) => icon,
        Err(e) => return WindowIconStatus::Failed(e),
    };
    #[cfg(windows)]
    {
        use winit::platform::windows::WindowExtWindows;
        window.set_taskbar_icon(icon.clone());
    }
    let requested = icon.is_some();
    window.set_window_icon(icon);
    if requested {
        WindowIconStatus::Applied
    } else {
        WindowIconStatus::NotRequested
    }
}
