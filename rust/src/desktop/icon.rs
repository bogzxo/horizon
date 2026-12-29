//! The picture a window shows in its corner and on the taskbar. Mirrors C#
//! `DesktopWindow.Icon` (`WindowManagerConfiguration.WindowIcon`): a PNG, read from a path
//! (relative paths are beside the program) or handed over as bytes or pixels. A picture that
//! cannot be read leaves the system's icon and says why in [`WindowIconStatus`].

use super::clipboard::{RgbaImageData, decode_png};
use super::error::PlatformError;
use super::paths::PlatformPaths;
use horizon_graphics::icon_frame;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use winit::window::{Icon, Window, WindowAttributes};

/// Where a window icon comes from.
#[derive(Clone, Debug)]
pub enum WindowIconSource {
    /// A `.png` file; a relative path is taken from the program's folder.
    File(PathBuf),
    Png(Vec<u8>),
    Rgba(RgbaImageData),
    /// A Windows icon file with a drawing for each size, each of them a PNG. A window takes the one that fits the scale of
    /// its display, and another one when it moves to a display with another scale.
    Ico(Cow<'static, [u8]>),
}

/// How wide the icon in the corner of a window and the one on the taskbar are at 100 %. Elsewhere than on Windows there is
/// one for both.
const CORNER: f64 = if cfg!(windows) { 16.0 } else { 48.0 };
#[cfg(windows)]
const TASKBAR: f64 = 24.0;

/// The icon of a program, which its second windows take as well.
#[derive(Clone, Default)]
pub(crate) struct SharedIcon(Arc<Mutex<Option<WindowIconSource>>>);

impl SharedIcon {
    pub(crate) fn new(source: Option<WindowIconSource>) -> Self {
        Self(Arc::new(Mutex::new(source)))
    }

    pub(crate) fn get(&self) -> MutexGuard<'_, Option<WindowIconSource>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts it on the attributes a window is created from.
    pub(crate) fn dress(&self, attrs: WindowAttributes) -> (WindowAttributes, WindowIconStatus) {
        match &*self.get() {
            Some(source) => apply_to_attributes(attrs, source),
            None => (attrs, WindowIconStatus::NotRequested),
        }
    }

    /// Gives a window the drawing for the scale of its display, if the icon has several. Called when the window is there
    /// and when its scale changes.
    pub(crate) fn fit(&self, window: &Window) {
        if let source @ Some(WindowIconSource::Ico(_)) = &*self.get() {
            let _ = apply_to_window(window, source.as_ref());
        }
    }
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
    /// Decodes the picture into an icon. Reads the file when the source is one. With a drawing for each size it takes the one
    /// for `pixels`.
    pub fn load(&self, pixels: u32) -> Result<Icon, PlatformError> {
        let image = match self {
            Self::File(path) => {
                let file = resolve(path);
                let bytes = std::fs::read(&file)
                    .map_err(|e| PlatformError::io("read window icon", &file, &e))?;
                decode(&bytes)?
            }
            Self::Png(bytes) => decode(bytes)?,
            Self::Rgba(image) => image.clone(),
            Self::Ico(file) => decode(
                icon_frame(file, pixels)
                    .ok_or_else(|| PlatformError::invalid("window icon", "not an icon file"))?,
            )?,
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
        Err("the icon of a browser tab is set by the page, not by the window")
    } else if cfg!(any(target_os = "android", target_os = "ios")) {
        Err("the icon on mobile is set by the app")
    } else if cfg!(target_os = "macos") {
        Err("macOS uses the icon of the app bundle")
    } else if cfg!(windows) {
        Ok(())
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        && std::env::var("WINIT_UNIX_BACKEND").map_or(true, |b| b != "x11")
    {
        Err("Wayland compositors use the icon of the application ID")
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
    // On which display it comes up isn't known yet, see `SharedIcon::fit`.
    match Icons::load(source, 1.0) {
        Ok(icons) => {
            #[cfg(windows)]
            let attrs = {
                use winit::platform::windows::WindowAttributesExtWindows;
                attrs.with_taskbar_icon(Some(icons.taskbar))
            };
            (
                attrs.with_window_icon(Some(icons.corner)),
                WindowIconStatus::Applied,
            )
        }
        Err(e) => (attrs, WindowIconStatus::Failed(e)),
    }
}

struct Icons {
    corner: Icon,
    #[cfg(windows)]
    taskbar: Icon,
}

impl Icons {
    fn load(source: &WindowIconSource, scale: f64) -> Result<Self, PlatformError> {
        let pixels = |wide: f64| (wide * scale).round() as u32;
        Ok(Self {
            corner: source.load(pixels(CORNER))?,
            #[cfg(windows)]
            taskbar: source.load(pixels(TASKBAR))?,
        })
    }
}

/// Puts the icon on a window that exists (`None` goes back to the system's).
pub fn apply_to_window(window: &Window, source: Option<&WindowIconSource>) -> WindowIconStatus {
    if let Err(reason) = window_icon_support() {
        return WindowIconStatus::Unsupported(reason);
    }
    let icons = match source
        .map(|source| Icons::load(source, window.scale_factor()))
        .transpose()
    {
        Ok(icons) => icons,
        Err(e) => return WindowIconStatus::Failed(e),
    };
    #[cfg(windows)]
    {
        use winit::platform::windows::WindowExtWindows;
        window.set_taskbar_icon(icons.as_ref().map(|icons| icons.taskbar.clone()));
    }
    let requested = icons.is_some();
    window.set_window_icon(icons.map(|icons| icons.corner));
    if requested {
        WindowIconStatus::Applied
    } else {
        WindowIconStatus::NotRequested
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_no_icon_is_no_icon_of_a_window() {
        // One drawing of a pixel each way, which is no PNG.
        let file = [&[0, 0, 1, 0, 1, 0, 1, 1, 0, 0, 1, 0, 32, 0, 1, 0, 0, 0, 22, 0, 0, 0][..], b"1"].concat();
        assert_eq!(icon_frame(&file, 32), Some(&b"1"[..]));
        for file in [file, b"no icon".to_vec()] {
            assert!(WindowIconSource::Ico(file.into()).load(32).is_err());
        }
    }
}
