//! The picture a window shows in its corner and on the taskbar. Mirrors C#
//! `DesktopWindow.Icon` (`WindowManagerConfiguration.WindowIcon`): a PNG, read from a path
//! (relative paths are beside the program) or handed over as bytes or pixels. A picture that
//! cannot be read leaves the system's icon and says why in [`WindowIconStatus`].

use super::clipboard::{RgbaImageData, decode_png};
use super::error::PlatformError;
use super::paths::PlatformPaths;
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
                    .ok_or_else(|| PlatformError::invalid("window icon", "it isn't an icon file"))?,
            )?,
        };
        Icon::from_rgba(image.rgba, image.width, image.height)
            .map_err(|e| PlatformError::invalid("window icon", e.to_string()))
    }
}

/// The drawing in a Windows icon file for a width in pixels, the smallest that is at least as wide, else the widest. It is a
/// PNG, unless the file is one of the old kind.
#[must_use]
pub fn icon_frame(ico: &[u8], pixels: u32) -> Option<&[u8]> {
    let [0, 0, 1, 0, low, high] = *ico.first_chunk()? else {
        return None;
    };
    let count = usize::from(u16::from_le_bytes([low, high]));
    let entries = ico.get(6..)?.chunks_exact(16).take(count);
    let (_, start, length) = entries
        .map(|entry| {
            let number = |at: usize| u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]]);
            // One byte has no room for 256, which is written as 0.
            let wide = if entry[0] == 0 { 256 } else { u32::from(entry[0]) };
            (wide, number(12) as usize, number(8) as usize)
        })
        .min_by_key(|(wide, ..)| (*wide < pixels, wide.abs_diff(pixels)))?;
    ico.get(start..start.checked_add(length)?)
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

    /// An icon file whose drawings are only their width, as text.
    fn file(widths: &[u32]) -> Vec<u8> {
        let mut file = vec![0, 0, 1, 0, widths.len() as u8, 0];
        let mut drawings = Vec::new();
        for wide in widths {
            let drawing = wide.to_string();
            let start = 6 + 16 * widths.len() + drawings.len();
            file.extend([*wide as u8, *wide as u8, 0, 0, 1, 0, 32, 0]);
            file.extend((drawing.len() as u32).to_le_bytes());
            file.extend((start as u32).to_le_bytes());
            drawings.extend(drawing.into_bytes());
        }
        file.extend(drawings);
        file
    }

    #[test]
    fn a_window_takes_the_drawing_of_the_size_it_needs() {
        let file = file(&[16, 256, 24, 32, 48]);
        for (pixels, taken) in [(16, "16"), (20, "24"), (24, "24"), (36, "48"), (49, "256"), (600, "256"), (0, "16")] {
            assert_eq!(icon_frame(&file, pixels), Some(taken.as_bytes()), "{pixels} px");
        }
    }

    #[test]
    fn what_is_no_icon_file_or_ends_too_early_has_no_drawing() {
        let whole = file(&[16, 32]);
        for bytes in [&b""[..], b"\x89PNG\r\n\x1a\n", &whole[..6], &whole[..20], &whole[..whole.len() - 1]] {
            assert_eq!(icon_frame(bytes, 32), None, "{} bytes", bytes.len());
        }
        assert!(WindowIconSource::Ico(whole.into()).load(32).is_err(), "the drawings aren't PNG files");
    }
}
