//! Clipboard text, file list, and image round-trip services for native desktop and WebAssembly,
//! plus pure safe-Rust PNG / RGBA8 / Win32 DIBV5 codecs.

use crate::graphics::{Filter, Image, ImageError};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use thiserror::Error;

/// Standard 8-byte PNG file signature.
pub const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

const BITMAPINFOHEADER_SIZE: usize = 40;
const BITMAPV5HEADER_SIZE: usize = 124;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const LCS_SRGB: u32 = 0x7352_4742;
const LCS_GM_IMAGES: u32 = 4;

/// Optional wake callback invoked when an asynchronous clipboard operation finishes.
pub type ClipboardWakeCallback = Arc<dyn Fn() + Send + Sync>;

/// Errors returned by clipboard operations and image codec conversions.
#[derive(Debug, Error)]
pub enum ClipboardError {
    #[error("clipboard is unavailable: {0}")]
    Unavailable(String),
    #[error("clipboard operation is unsupported: {0}")]
    Unsupported(&'static str),
    #[error("requested clipboard content is not available")]
    ContentNotAvailable,
    #[error("clipboard is currently occupied by another application")]
    Occupied,
    #[error("invalid image or clipboard payload: {0}")]
    InvalidData(String),
    #[error(transparent)]
    Image(#[from] ImageError),
}

impl From<ClipboardError> for super::error::PlatformError {
    fn from(error: ClipboardError) -> Self {
        match error {
            ClipboardError::Unsupported(reason) => Self::Unsupported {
                feature: "clipboard",
                reason,
            },
            ClipboardError::InvalidData(detail) => Self::Invalid {
                what: "clipboard data",
                detail,
            },
            other => Self::Backend {
                feature: "clipboard",
                message: other.to_string(),
            },
        }
    }
}

/// Capabilities supported by the active clipboard instance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipboardCapabilities {
    pub text_read: bool,
    pub text_write: bool,
    pub files_read: bool,
    pub files_write: bool,
    pub image_read: bool,
    pub image_write: bool,
    pub async_only: bool,
}

/// Validated RGBA8 top-down image payload for clipboard round-trips.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaImageData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl RgbaImageData {
    /// Constructs a validated RGBA8 image buffer (`width > 0`, `height > 0`, `len == width * height * 4`).
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, ClipboardError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| ClipboardError::InvalidData("image dimensions overflow".into()))?;
        if width == 0 || height == 0 || rgba.len() != expected {
            return Err(ClipboardError::InvalidData(format!(
                "expected {expected} RGBA bytes for {width}x{height}, got {}",
                rgba.len()
            )));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    #[must_use]
    pub fn from_horizon_image(image: &Image) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            rgba: image.rgba(),
        }
    }

    pub fn to_horizon_image(&self, filter: Filter) -> Result<Image, ClipboardError> {
        Ok(Image::from_rgba(
            self.width,
            self.height,
            self.rgba.clone(),
            filter,
        )?)
    }

    /// Encodes these RGBA8 pixels into PNG bytes.
    pub fn encode_png(&self) -> Result<Vec<u8>, ClipboardError> {
        encode_png_rgba(self.width, self.height, &self.rgba)
    }

    /// Encodes these RGBA8 pixels into a top-down Win32 `BITMAPV5HEADER` DIB with straight alpha.
    pub fn encode_dib_v5(&self) -> Result<Vec<u8>, ClipboardError> {
        encode_dib_v5(self)
    }
}

/// Returns `true` when `bytes` begins with the 8-byte PNG signature.
#[must_use]
pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&PNG_SIGNATURE)
}

/// Decodes PNG bytes into validated [`RgbaImageData`].
pub fn decode_png(png: &[u8]) -> Result<RgbaImageData, ClipboardError> {
    if !is_png(png) {
        return Err(ClipboardError::InvalidData(
            "clipboard image payload is not a PNG".into(),
        ));
    }
    let img = Image::decode(png, Filter::Nearest)?;
    Ok(RgbaImageData::from_horizon_image(&img))
}

/// Encodes RGBA8 pixels into PNG bytes.
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, ClipboardError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ClipboardError::InvalidData("image dimensions overflow".into()))?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err(ClipboardError::InvalidData(format!(
            "invalid RGBA buffer for {width}x{height}"
        )));
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        use image::ImageEncoder;
        let mut out = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut out);
        encoder
            .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
            .map_err(|e| ClipboardError::InvalidData(e.to_string()))?;
        Ok(out)
    }

    #[cfg(target_arch = "wasm32")]
    {
        encode_stored_png_rgba(width, height, rgba)
    }
}

/// Encodes a top-down 32-bit `BITMAPV5HEADER` (`BI_BITFIELDS`, `LCS_sRGB`, BGRA order)
/// matching C# `WindowsClipboard.DibV5` and `Win32ClipboardTests`.
pub fn encode_dib_v5(image: &RgbaImageData) -> Result<Vec<u8>, ClipboardError> {
    let pixel_bytes = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ClipboardError::InvalidData("DIB dimensions overflow".into()))?;
    let total = BITMAPV5HEADER_SIZE
        .checked_add(pixel_bytes)
        .ok_or_else(|| ClipboardError::InvalidData("DIB size overflow".into()))?;
    let width_i32 = i32::try_from(image.width)
        .map_err(|_| ClipboardError::InvalidData("DIB width exceeds i32::MAX".into()))?;
    let height_i32 = i32::try_from(image.height)
        .ok()
        .and_then(i32::checked_neg)
        .ok_or_else(|| ClipboardError::InvalidData("DIB height exceeds i32::MAX".into()))?;
    let pixel_u32 = u32::try_from(pixel_bytes)
        .map_err(|_| ClipboardError::InvalidData("DIB byte size exceeds u32::MAX".into()))?;

    let mut dib = vec![0u8; total];
    write_u32_le(&mut dib[0..4], BITMAPV5HEADER_SIZE as u32);
    write_i32_le(&mut dib[4..8], width_i32);
    write_i32_le(&mut dib[8..12], height_i32);
    write_u16_le(&mut dib[12..14], 1);
    write_u16_le(&mut dib[14..16], 32);
    write_u32_le(&mut dib[16..20], BI_BITFIELDS);
    write_u32_le(&mut dib[20..24], pixel_u32);
    write_u32_le(&mut dib[40..44], 0x00FF_0000);
    write_u32_le(&mut dib[44..48], 0x0000_FF00);
    write_u32_le(&mut dib[48..52], 0x0000_00FF);
    write_u32_le(&mut dib[52..56], 0xFF00_0000);
    write_u32_le(&mut dib[56..60], LCS_SRGB);
    write_u32_le(&mut dib[108..112], LCS_GM_IMAGES);

    for (src, dst) in image
        .rgba
        .chunks_exact(4)
        .zip(dib[BITMAPV5HEADER_SIZE..].chunks_exact_mut(4))
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    Ok(dib)
}

/// Decodes a 24-bit or 32-bit `CF_DIB` / `CF_DIBV5` payload into RGBA8 pixels,
/// matching C# `WindowsClipboard.PngOfBitmap` and `ClipboardPictureTests`.
pub fn decode_dib_to_rgba(dib: &[u8]) -> Result<RgbaImageData, ClipboardError> {
    if dib.len() < BITMAPINFOHEADER_SIZE {
        return Err(ClipboardError::InvalidData("DIB header too small".into()));
    }
    let header_size = read_i32_le(&dib[0..4]);
    let width_i32 = read_i32_le(&dib[4..8]);
    let height_i32 = read_i32_le(&dib[8..12]);
    let bits = read_u16_le(&dib[14..16]);
    let compression = read_u32_le(&dib[16..20]);

    if header_size < BITMAPINFOHEADER_SIZE as i32
        || (header_size as usize) > dib.len()
        || width_i32 <= 0
        || height_i32 == 0
        || height_i32 == i32::MIN
        || (bits != 24 && bits != 32)
        || (compression != BI_RGB && compression != BI_BITFIELDS)
    {
        return Err(ClipboardError::InvalidData("unsupported DIB header".into()));
    }

    let header = header_size as usize;
    let width = width_i32 as usize;
    let rows = height_i32.unsigned_abs() as usize;
    let bottom_up = height_i32 > 0;
    let mask_bytes = if compression == BI_BITFIELDS && header == BITMAPINFOHEADER_SIZE {
        12usize
    } else {
        0usize
    };
    let pixels_at = header
        .checked_add(mask_bytes)
        .ok_or_else(|| ClipboardError::InvalidData("DIB pixel offset overflow".into()))?;
    let bytes_per_pixel = usize::from(bits / 8);
    let row_bytes = width
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| ClipboardError::InvalidData("DIB stride overflow".into()))?;
    let stride = (row_bytes + 3) & !3;
    let required_pixels = stride
        .checked_mul(rows)
        .ok_or_else(|| ClipboardError::InvalidData("DIB buffer overflow".into()))?;
    if pixels_at > dib.len() || dib.len() - pixels_at < required_pixels {
        return Err(ClipboardError::InvalidData(
            "DIB buffer truncated before pixel data".into(),
        ));
    }

    let mut has_alpha = header >= BITMAPV5HEADER_SIZE && read_u32_le(&dib[52..56]) == 0xFF00_0000;
    if bits == 32 && !has_alpha {
        'scan: for y in 0..rows {
            let row_start = pixels_at + y * stride;
            for x in 0..width {
                if dib[row_start + x * 4 + 3] != 0 {
                    has_alpha = true;
                    break 'scan;
                }
            }
        }
    }

    let rgba_len = width
        .checked_mul(rows)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ClipboardError::InvalidData("RGBA buffer overflow".into()))?;
    let mut rgba = vec![0u8; rgba_len];
    for y in 0..rows {
        let src_row = if bottom_up { rows - 1 - y } else { y };
        let from = pixels_at + src_row * stride;
        let to = y * width * 4;
        for x in 0..width {
            let at = from + x * bytes_per_pixel;
            let dst = to + x * 4;
            rgba[dst] = dib[at + 2];
            rgba[dst + 1] = dib[at + 1];
            rgba[dst + 2] = dib[at];
            rgba[dst + 3] = if bits == 32 && has_alpha {
                dib[at + 3]
            } else {
                255
            };
        }
    }

    RgbaImageData::new(width as u32, rows as u32, rgba)
}

/// Converts a Win32 DIB (`CF_DIB` / `CF_DIBV5`) into PNG bytes.
pub fn dib_to_png(dib: &[u8]) -> Result<Vec<u8>, ClipboardError> {
    decode_dib_to_rgba(dib)?.encode_png()
}

/// Validates PNG bytes and builds a `(png_bytes, dib_v5_bytes)` pair matching C# `WindowsClipboard.EncodePicture`.
pub fn png_to_dib_v5(png: &[u8]) -> Result<(Vec<u8>, Vec<u8>), ClipboardError> {
    let image = decode_png(png)?;
    let dib = encode_dib_v5(&image)?;
    Ok((png.to_vec(), dib))
}

/// Pluggable image clipboard backend (mirrors C# `ClipboardPicture` delegates).
pub trait ClipboardImageBackend: Send + Sync {
    fn read_png(&self) -> Result<Vec<u8>, ClipboardError>;
    fn write_png(&self, png: &[u8]) -> Result<(), ClipboardError>;
}

/// Scriptable in-memory image clipboard backend for tests or host-supplied native bridges.
#[derive(Debug, Default)]
pub struct InjectableImageClipboard {
    state: Mutex<InjectableClipboardState>,
}

#[derive(Debug, Default)]
struct InjectableClipboardState {
    png: Option<Vec<u8>>,
    queued_reads: VecDeque<Result<Vec<u8>, ClipboardError>>,
}

impl InjectableImageClipboard {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }

    pub fn set_current_png(&self, png: Option<Vec<u8>>) {
        self.state
            .lock()
            .expect("injectable image clipboard lock poisoned")
            .png = png;
    }

    pub fn push_read_result(&self, result: Result<Vec<u8>, ClipboardError>) {
        self.state
            .lock()
            .expect("injectable image clipboard lock poisoned")
            .queued_reads
            .push_back(result);
    }

    #[must_use]
    pub fn current_png(&self) -> Option<Vec<u8>> {
        self.state
            .lock()
            .expect("injectable image clipboard lock poisoned")
            .png
            .clone()
    }
}

impl ClipboardImageBackend for InjectableImageClipboard {
    fn read_png(&self) -> Result<Vec<u8>, ClipboardError> {
        let mut guard = self
            .state
            .lock()
            .expect("injectable image clipboard lock poisoned");
        if let Some(next) = guard.queued_reads.pop_front() {
            return next;
        }
        guard.png.clone().ok_or(ClipboardError::ContentNotAvailable)
    }

    fn write_png(&self, png: &[u8]) -> Result<(), ClipboardError> {
        if !is_png(png) {
            return Err(ClipboardError::InvalidData(
                "clipboard image payload must be a PNG".into(),
            ));
        }
        self.state
            .lock()
            .expect("injectable image clipboard lock poisoned")
            .png = Some(png.to_vec());
        Ok(())
    }
}

/// The operating system's image clipboard through `arboard` (`image-data`): reads the clipboard
/// picture as PNG and writes PNG bytes back as RGBA. Creates its own `arboard` handle the first
/// time a picture is read or written, so building it touches nothing.
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
#[derive(Default)]
pub struct NativeImageClipboard {
    clipboard: Mutex<Option<arboard::Clipboard>>,
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
impl NativeImageClipboard {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn with<T>(
        &self,
        f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
    ) -> Result<T, ClipboardError> {
        let mut guard = self
            .clipboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.is_none() {
            *guard = Some(
                arboard::Clipboard::new()
                    .map_err(|e| ClipboardError::Unavailable(e.to_string()))?,
            );
        }
        let clipboard = guard.as_mut().expect("clipboard created above");
        f(clipboard).map_err(map_arboard_error)
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
impl ClipboardImageBackend for NativeImageClipboard {
    fn read_png(&self) -> Result<Vec<u8>, ClipboardError> {
        let image = self.with(|c| c.get_image())?;
        let width = u32::try_from(image.width)
            .map_err(|_| ClipboardError::InvalidData("clipboard image is too wide".into()))?;
        let height = u32::try_from(image.height)
            .map_err(|_| ClipboardError::InvalidData("clipboard image is too tall".into()))?;
        RgbaImageData::new(width, height, image.bytes.into_owned())?.encode_png()
    }

    fn write_png(&self, png: &[u8]) -> Result<(), ClipboardError> {
        let image = decode_png(png)?;
        let data = arboard::ImageData {
            width: image.width as usize,
            height: image.height as usize,
            bytes: std::borrow::Cow::Borrowed(&image.rgba),
        };
        self.with(|c| c.set_image(data))
    }
}

/// Non-blocking completion slot for asynchronous browser clipboard requests.
#[derive(Clone, Debug)]
pub struct PendingClipboardSlot<T> {
    value: Arc<Mutex<Option<Result<T, ClipboardError>>>>,
}

impl<T> Default for PendingClipboardSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> PendingClipboardSlot<T> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            value: Arc::new(Mutex::new(None)),
        }
    }

    #[must_use]
    pub fn resolved(result: Result<T, ClipboardError>) -> Self {
        Self {
            value: Arc::new(Mutex::new(Some(result))),
        }
    }

    pub fn resolve(&self, result: Result<T, ClipboardError>) {
        *self.value.lock().expect("pending clipboard lock poisoned") = Some(result);
    }

    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.value
            .lock()
            .expect("pending clipboard lock poisoned")
            .is_some()
    }

    pub fn take(&self) -> Option<Result<T, ClipboardError>> {
        self.value
            .lock()
            .expect("pending clipboard lock poisoned")
            .take()
    }
}

/// Cross-platform desktop/browser clipboard service covering text, file lists, and image round-trips.
pub struct DesktopClipboard {
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    system: Option<arboard::Clipboard>,
    image_backend: Option<Arc<dyn ClipboardImageBackend>>,
}

impl Default for DesktopClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopClipboard {
    #[must_use]
    pub fn new() -> Self {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            let system = arboard::Clipboard::new().ok();
            let image_backend = system
                .is_some()
                .then(|| Arc::new(NativeImageClipboard::new()) as Arc<dyn ClipboardImageBackend>);
            Self {
                system,
                image_backend,
            }
        }
        #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
        {
            Self {
                image_backend: None,
            }
        }
    }

    /// Attaches an explicit [`ClipboardImageBackend`] (such as [`InjectableImageClipboard`]).
    pub fn set_image_backend(&mut self, backend: Option<Arc<dyn ClipboardImageBackend>>) {
        self.image_backend = backend;
    }

    /// Reports actual runtime clipboard capabilities without overclaiming.
    #[must_use]
    pub fn capabilities(&self) -> ClipboardCapabilities {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            let has_sys = self.system.is_some();
            let has_img = self.image_backend.is_some();
            ClipboardCapabilities {
                text_read: has_sys,
                text_write: has_sys,
                files_read: has_sys,
                files_write: has_sys,
                image_read: has_img,
                image_write: has_img,
                async_only: false,
            }
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            ClipboardCapabilities {
                image_read: self.image_backend.is_some(),
                image_write: self.image_backend.is_some(),
                ..Default::default()
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let web_ok = web::has_async_clipboard();
            let has_img = self.image_backend.is_some() || web::has_image_clipboard();
            ClipboardCapabilities {
                text_read: web_ok,
                text_write: web_ok,
                files_read: false,
                files_write: false,
                image_read: has_img,
                image_write: has_img,
                async_only: self.image_backend.is_none(),
            }
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    fn system_mut(&mut self) -> Result<&mut arboard::Clipboard, ClipboardError> {
        if self.system.is_none() {
            self.system = arboard::Clipboard::new().ok();
        }
        self.system
            .as_mut()
            .ok_or_else(|| ClipboardError::Unavailable("system clipboard unavailable".into()))
    }

    /// Synchronously reads UTF-8 text on native platforms.
    pub fn read_text(&mut self) -> Result<String, ClipboardError> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            self.system_mut()?.get_text().map_err(map_arboard_error)
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            Err(ClipboardError::Unsupported(
                "system clipboard is not integrated on mobile",
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            Err(ClipboardError::Unsupported(
                "browser clipboard text reading is asynchronous; use spawn_read_text or read_text_async",
            ))
        }
    }

    /// Writes UTF-8 text to the clipboard (`spawn_write_text` / async on WebAssembly).
    pub fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            self.system_mut()?.set_text(text).map_err(map_arboard_error)
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = text;
            Err(ClipboardError::Unsupported(
                "system clipboard is not integrated on mobile",
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            if !web::has_async_clipboard() {
                return Err(ClipboardError::Unavailable(
                    "navigator.clipboard unavailable outside secure context".into(),
                ));
            }
            web::fire_write_text(text)
        }
    }

    /// Writes HTML + optional plain-text fallback on native platforms.
    pub fn write_html(&mut self, html: &str, alt_text: Option<&str>) -> Result<(), ClipboardError> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            self.system_mut()?
                .set_html(html, alt_text)
                .map_err(map_arboard_error)
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = (html, alt_text);
            Err(ClipboardError::Unsupported(
                "system clipboard is not integrated on mobile",
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (html, alt_text);
            Err(ClipboardError::Unsupported(
                "HTML clipboard write is only wired on native targets",
            ))
        }
    }

    /// Clears the native clipboard.
    pub fn clear(&mut self) -> Result<(), ClipboardError> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            self.system_mut()?.clear().map_err(map_arboard_error)
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            Err(ClipboardError::Unsupported(
                "system clipboard is not integrated on mobile",
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            Err(ClipboardError::Unsupported(
                "browsers do not support clearing the system clipboard directly",
            ))
        }
    }

    /// Reads file paths currently on the native clipboard (mirrors C# `ClipboardPicture.ReadFiles`).
    pub fn read_files(&mut self) -> Result<Vec<PathBuf>, ClipboardError> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            self.system_mut()?
                .get()
                .file_list()
                .map_err(map_arboard_error)
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            Err(ClipboardError::Unsupported(
                "system clipboard is not integrated on mobile",
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            Err(ClipboardError::Unsupported(
                "browsers do not expose local filesystem paths on the clipboard",
            ))
        }
    }

    /// Writes file paths onto the native clipboard.
    pub fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), ClipboardError> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            self.system_mut()?
                .set()
                .file_list(paths)
                .map_err(map_arboard_error)
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = paths;
            Err(ClipboardError::Unsupported(
                "system clipboard is not integrated on mobile",
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = paths;
            Err(ClipboardError::Unsupported(
                "browsers do not support writing filesystem path lists to the clipboard",
            ))
        }
    }

    /// Reads the clipboard picture as PNG bytes, from the attached [`ClipboardImageBackend`]
    /// (on native, [`NativeImageClipboard`] over `arboard` unless replaced or removed).
    pub fn read_png(&self) -> Result<Vec<u8>, ClipboardError> {
        if let Some(backend) = &self.image_backend {
            return backend.read_png();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Err(ClipboardError::Unavailable(
                "no image clipboard backend: the system clipboard could not be opened".into(),
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            Err(ClipboardError::Unsupported(
                "browser image clipboard reading is asynchronous; use spawn_read_png or read_png_async",
            ))
        }
    }

    /// Writes PNG bytes through the image backend (or schedules the async write on Web).
    pub fn write_png(&self, png: &[u8]) -> Result<(), ClipboardError> {
        if !is_png(png) {
            return Err(ClipboardError::InvalidData(
                "clipboard image payload must be a PNG".into(),
            ));
        }
        if let Some(backend) = &self.image_backend {
            return backend.write_png(png);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Err(ClipboardError::Unavailable(
                "no image clipboard backend: the system clipboard could not be opened".into(),
            ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            if !web::has_image_clipboard() {
                return Err(ClipboardError::Unsupported(
                    "ClipboardItem / navigator.clipboard.write unavailable in this browser context",
                ));
            }
            web::fire_write_png(png);
            Ok(())
        }
    }

    pub fn read_image(&self, filter: Filter) -> Result<Image, ClipboardError> {
        let png = self.read_png()?;
        Ok(Image::decode(&png, filter)?)
    }

    pub fn write_image(&self, image: &Image) -> Result<(), ClipboardError> {
        let png = RgbaImageData::from_horizon_image(image).encode_png()?;
        self.write_png(&png)
    }

    /// Starts a non-blocking clipboard PNG read (synchronous slot resolution on native/backend,
    /// async `navigator.clipboard.read()` on `wasm32`).
    #[must_use]
    pub fn spawn_read_png(
        &self,
        wake: Option<ClipboardWakeCallback>,
    ) -> PendingClipboardSlot<Vec<u8>> {
        if let Some(backend) = &self.image_backend {
            let slot = PendingClipboardSlot::resolved(backend.read_png());
            if let Some(cb) = wake {
                cb();
            }
            return slot;
        }
        #[cfg(target_arch = "wasm32")]
        {
            web::spawn_read_png(wake)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let slot = PendingClipboardSlot::resolved(self.read_png());
            if let Some(cb) = wake {
                cb();
            }
            slot
        }
    }

    /// Starts a non-blocking clipboard PNG write (async `ClipboardItem` write on `wasm32`).
    #[must_use]
    pub fn spawn_write_png(
        &self,
        png: Vec<u8>,
        wake: Option<ClipboardWakeCallback>,
    ) -> PendingClipboardSlot<()> {
        if !is_png(&png) {
            let slot = PendingClipboardSlot::resolved(Err(ClipboardError::InvalidData(
                "clipboard image payload must be a PNG".into(),
            )));
            if let Some(cb) = wake {
                cb();
            }
            return slot;
        }
        if let Some(backend) = &self.image_backend {
            let slot = PendingClipboardSlot::resolved(backend.write_png(&png));
            if let Some(cb) = wake {
                cb();
            }
            return slot;
        }
        #[cfg(target_arch = "wasm32")]
        {
            web::spawn_write_png(png, wake)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let slot = PendingClipboardSlot::resolved(self.write_png(&png));
            if let Some(cb) = wake {
                cb();
            }
            slot
        }
    }

    /// Starts a non-blocking clipboard text read.
    #[must_use]
    pub fn spawn_read_text(
        &mut self,
        wake: Option<ClipboardWakeCallback>,
    ) -> PendingClipboardSlot<String> {
        #[cfg(target_arch = "wasm32")]
        {
            web::spawn_read_text(wake)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let slot = PendingClipboardSlot::resolved(self.read_text());
            if let Some(cb) = wake {
                cb();
            }
            slot
        }
    }

    /// Starts a non-blocking clipboard text write.
    #[must_use]
    pub fn spawn_write_text(
        &mut self,
        text: String,
        wake: Option<ClipboardWakeCallback>,
    ) -> PendingClipboardSlot<()> {
        #[cfg(target_arch = "wasm32")]
        {
            web::spawn_write_text(text, wake)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let slot = PendingClipboardSlot::resolved(self.write_text(&text));
            if let Some(cb) = wake {
                cb();
            }
            slot
        }
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
fn map_arboard_error(err: arboard::Error) -> ClipboardError {
    match err {
        arboard::Error::ContentNotAvailable => ClipboardError::ContentNotAvailable,
        arboard::Error::ClipboardNotSupported => {
            ClipboardError::Unsupported("clipboard kind not supported on this platform")
        }
        arboard::Error::ClipboardOccupied => ClipboardError::Occupied,
        arboard::Error::ConversionFailure => {
            ClipboardError::InvalidData("clipboard content conversion failed".into())
        }
        other => ClipboardError::Unavailable(other.to_string()),
    }
}

#[cfg(target_arch = "wasm32")]
pub mod web {
    use super::{ClipboardError, ClipboardWakeCallback, PendingClipboardSlot, is_png};
    use crate::graphics::{Filter, Image};
    use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
    use wasm_bindgen::{JsCast, JsValue, prelude::wasm_bindgen};
    use wasm_bindgen_futures::{JsFuture, spawn_local};

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = writeText, catch)]
        fn write_text_promise(text: &str) -> Result<Promise, JsValue>;

        #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = readText, catch)]
        fn read_text_promise() -> Result<Promise, JsValue>;

        #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = write, catch)]
        fn write_items_promise(items: &Array) -> Result<Promise, JsValue>;

        #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = read, catch)]
        fn read_items_promise() -> Result<Promise, JsValue>;
    }

    #[must_use]
    pub fn has_async_clipboard() -> bool {
        let Some(window) = web_sys::window() else {
            return false;
        };
        if !window.is_secure_context() {
            return false;
        }
        let navigator = Reflect::get(&window, &JsValue::from_str("navigator")).ok();
        let clipboard = navigator
            .and_then(|nav| Reflect::get(&nav, &JsValue::from_str("clipboard")).ok())
            .filter(|v| !v.is_undefined() && !v.is_null());
        clipboard.is_some()
    }

    #[must_use]
    pub fn has_image_clipboard() -> bool {
        if !has_async_clipboard() {
            return false;
        }
        let global = js_sys::global();
        let ctor_ok = Reflect::get(&global, &JsValue::from_str("ClipboardItem"))
            .ok()
            .is_some_and(|v| v.is_function());
        if !ctor_ok {
            return false;
        }
        let Some(window) = web_sys::window() else {
            return false;
        };
        let Ok(nav) = Reflect::get(&window, &JsValue::from_str("navigator")) else {
            return false;
        };
        let Ok(cb) = Reflect::get(&nav, &JsValue::from_str("clipboard")) else {
            return false;
        };
        Reflect::get(&cb, &JsValue::from_str("write"))
            .ok()
            .is_some_and(|v| v.is_function())
            && Reflect::get(&cb, &JsValue::from_str("read"))
                .ok()
                .is_some_and(|v| v.is_function())
    }

    pub(super) fn fire_write_text(text: &str) -> Result<(), ClipboardError> {
        let promise = write_text_promise(text).map_err(js_err)?;
        spawn_local(async move {
            let _ = JsFuture::from(promise).await;
        });
        Ok(())
    }

    pub(super) fn fire_write_png(png: &[u8]) {
        let bytes = png.to_vec();
        spawn_local(async move {
            let _ = write_png_async(&bytes).await;
        });
    }

    /// Reads UTF-8 text from `navigator.clipboard.readText()`.
    pub async fn read_text_async() -> Result<String, ClipboardError> {
        if !has_async_clipboard() {
            return Err(ClipboardError::Unavailable(
                "navigator.clipboard unavailable outside secure context".into(),
            ));
        }
        let promise = read_text_promise().map_err(js_err)?;
        let value = JsFuture::from(promise).await.map_err(js_err)?;
        value.as_string().ok_or(ClipboardError::ContentNotAvailable)
    }

    /// Writes UTF-8 text via `navigator.clipboard.writeText()`.
    pub async fn write_text_async(text: &str) -> Result<(), ClipboardError> {
        if !has_async_clipboard() {
            return Err(ClipboardError::Unavailable(
                "navigator.clipboard unavailable outside secure context".into(),
            ));
        }
        let promise = write_text_promise(text).map_err(js_err)?;
        JsFuture::from(promise).await.map_err(js_err)?;
        Ok(())
    }

    /// Writes PNG bytes to the browser clipboard via `ClipboardItem({ "image/png": blob })`.
    pub async fn write_png_async(png: &[u8]) -> Result<(), ClipboardError> {
        if !is_png(png) {
            return Err(ClipboardError::InvalidData(
                "clipboard image payload must be a PNG".into(),
            ));
        }
        if !has_image_clipboard() {
            return Err(ClipboardError::Unsupported(
                "ClipboardItem / navigator.clipboard.write unavailable in this browser context",
            ));
        }
        let u8_arr = Uint8Array::from(png);
        let parts = Array::of1(&u8_arr);
        let raw_blob = web_sys::Blob::new_with_u8_array_sequence(&parts).map_err(js_err)?;
        let typed_blob = raw_blob
            .slice_with_f64_and_f64_and_content_type(0.0, png.len() as f64, "image/png")
            .map_err(js_err)?;

        let record = Object::new();
        Reflect::set(&record, &JsValue::from_str("image/png"), &typed_blob).map_err(js_err)?;

        let ctor = Reflect::get(&js_sys::global(), &JsValue::from_str("ClipboardItem"))
            .map_err(js_err)?
            .dyn_into::<Function>()
            .map_err(|_| ClipboardError::Unsupported("ClipboardItem is not a constructor"))?;
        let item = Reflect::construct(&ctor, &Array::of1(&record)).map_err(js_err)?;
        let items = Array::of1(&item);
        let promise = write_items_promise(&items).map_err(js_err)?;
        JsFuture::from(promise).await.map_err(js_err)?;
        Ok(())
    }

    /// Reads PNG bytes from the browser clipboard via `navigator.clipboard.read()`.
    pub async fn read_png_async() -> Result<Vec<u8>, ClipboardError> {
        if !has_image_clipboard() {
            return Err(ClipboardError::Unsupported(
                "ClipboardItem / navigator.clipboard.read unavailable in this browser context",
            ));
        }
        let promise = read_items_promise().map_err(js_err)?;
        let items_val = JsFuture::from(promise).await.map_err(js_err)?;
        let items: Array = items_val
            .dyn_into()
            .map_err(|_| ClipboardError::ContentNotAvailable)?;

        for i in 0..items.length() {
            let item = items.get(i);
            let Ok(types_val) = Reflect::get(&item, &JsValue::from_str("types")) else {
                continue;
            };
            let Ok(types) = types_val.dyn_into::<Array>() else {
                continue;
            };
            let has_png = (0..types.length())
                .any(|j| types.get(j).as_string().as_deref() == Some("image/png"));
            if !has_png {
                continue;
            }
            let get_type = Reflect::get(&item, &JsValue::from_str("getType"))
                .map_err(js_err)?
                .dyn_into::<Function>()
                .map_err(|_| {
                    ClipboardError::InvalidData("ClipboardItem.getType is missing".into())
                })?;
            let blob_promise: Promise = get_type
                .call1(&item, &JsValue::from_str("image/png"))
                .map_err(js_err)?
                .dyn_into()
                .map_err(|_| {
                    ClipboardError::InvalidData(
                        "ClipboardItem.getType did not return a Promise".into(),
                    )
                })?;
            let blob_val = JsFuture::from(blob_promise).await.map_err(js_err)?;
            let blob: web_sys::Blob = blob_val.dyn_into().map_err(|_| {
                ClipboardError::InvalidData("ClipboardItem did not resolve to a Blob".into())
            })?;
            let buf = JsFuture::from(blob.array_buffer()).await.map_err(js_err)?;
            let bytes = Uint8Array::new(&buf).to_vec();
            if !is_png(&bytes) {
                return Err(ClipboardError::InvalidData(
                    "browser clipboard image/png blob is not a valid PNG".into(),
                ));
            }
            return Ok(bytes);
        }

        Err(ClipboardError::ContentNotAvailable)
    }

    /// Reads an [`Image`] from the browser clipboard asynchronously.
    pub async fn read_image_async(filter: Filter) -> Result<Image, ClipboardError> {
        let png = read_png_async().await?;
        Ok(Image::decode(&png, filter)?)
    }

    /// Writes an [`Image`] to the browser clipboard as PNG asynchronously.
    pub async fn write_image_async(image: &Image) -> Result<(), ClipboardError> {
        let png = super::RgbaImageData::from_horizon_image(image).encode_png()?;
        write_png_async(&png).await
    }

    pub fn spawn_read_png(wake: Option<ClipboardWakeCallback>) -> PendingClipboardSlot<Vec<u8>> {
        let slot = PendingClipboardSlot::new();
        let target = slot.clone();
        spawn_local(async move {
            target.resolve(read_png_async().await);
            if let Some(cb) = wake {
                cb();
            }
        });
        slot
    }

    pub fn spawn_write_png(
        png: Vec<u8>,
        wake: Option<ClipboardWakeCallback>,
    ) -> PendingClipboardSlot<()> {
        let slot = PendingClipboardSlot::new();
        let target = slot.clone();
        spawn_local(async move {
            target.resolve(write_png_async(&png).await);
            if let Some(cb) = wake {
                cb();
            }
        });
        slot
    }

    pub fn spawn_read_text(wake: Option<ClipboardWakeCallback>) -> PendingClipboardSlot<String> {
        let slot = PendingClipboardSlot::new();
        let target = slot.clone();
        spawn_local(async move {
            target.resolve(read_text_async().await);
            if let Some(cb) = wake {
                cb();
            }
        });
        slot
    }

    pub fn spawn_write_text(
        text: String,
        wake: Option<ClipboardWakeCallback>,
    ) -> PendingClipboardSlot<()> {
        let slot = PendingClipboardSlot::new();
        let target = slot.clone();
        spawn_local(async move {
            target.resolve(write_text_async(&text).await);
            if let Some(cb) = wake {
                cb();
            }
        });
        slot
    }

    fn js_err(val: JsValue) -> ClipboardError {
        let msg = val
            .as_string()
            .or_else(|| {
                Reflect::get(&val, &JsValue::from_str("message"))
                    .ok()
                    .and_then(|v| v.as_string())
            })
            .unwrap_or_else(|| format!("{val:?}"));
        ClipboardError::Unavailable(msg)
    }
}

#[cfg(target_arch = "wasm32")]
fn encode_stored_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, ClipboardError> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| ClipboardError::InvalidData("PNG scanline overflow".into()))?;
    let raw_len = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| ClipboardError::InvalidData("PNG raw buffer overflow".into()))?;
    let mut raw = Vec::with_capacity(raw_len);
    for row in rgba.chunks_exact(width as usize * 4) {
        raw.push(0); // Filter type 0 (None)
        raw.extend_from_slice(row);
    }

    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    zlib.push(0x78); // CMF: DEFLATE, 32K window
    zlib.push(0x01); // FLG: no dict, check bits so (0x7801 % 31 == 0)

    let mut offset = 0usize;
    if raw.is_empty() {
        zlib.push(0x01);
        zlib.extend_from_slice(&0u16.to_le_bytes());
        zlib.extend_from_slice(&(!0u16).to_le_bytes());
    } else {
        while offset < raw.len() {
            let chunk_len = (raw.len() - offset).min(65535);
            let is_last = offset + chunk_len == raw.len();
            zlib.push(u8::from(is_last));
            let len_u16 = chunk_len as u16;
            zlib.extend_from_slice(&len_u16.to_le_bytes());
            zlib.extend_from_slice(&(!len_u16).to_le_bytes());
            zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
            offset += chunk_len;
        }
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    png.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type RGBA
    ihdr[10] = 0; // compression
    ihdr[11] = 0; // filter
    ihdr[12] = 0; // interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

#[cfg(target_arch = "wasm32")]
fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xFFFF_FFFF, kind);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&(crc ^ 0xFFFF_FFFF).to_be_bytes());
}

#[cfg(target_arch = "wasm32")]
fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

#[cfg(target_arch = "wasm32")]
fn adler32(bytes: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in bytes {
        s1 = (s1 + u32::from(b)) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

#[inline]
fn write_u16_le(dst: &mut [u8], val: u16) {
    dst.copy_from_slice(&val.to_le_bytes());
}

#[inline]
fn write_u32_le(dst: &mut [u8], val: u32) {
    dst.copy_from_slice(&val.to_le_bytes());
}

#[inline]
fn write_i32_le(dst: &mut [u8], val: i32) {
    dst.copy_from_slice(&val.to_le_bytes());
}

#[inline]
fn read_u16_le(src: &[u8]) -> u16 {
    u16::from_le_bytes([src[0], src[1]])
}

#[inline]
fn read_u32_le(src: &[u8]) -> u32 {
    u32::from_le_bytes([src[0], src[1], src[2], src[3]])
}

#[inline]
fn read_i32_le(src: &[u8]) -> i32 {
    i32::from_le_bytes([src[0], src[1], src[2], src[3]])
}
