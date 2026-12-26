//! OpenType colour glyphs. Unsupported paint operations fall back to the outline.
use super::*;
use rustybuzz::ttf_parser::{
    self as ttf, GlyphId, RgbaColor, Transform,
    colr::{ClipBox, CompositeMode, Paint, Painter},
};

#[derive(Default)]
struct Layers {
    glyph: u16,
    parts: Vec<(u16, RgbaColor)>,
    unsupported: bool,
}
impl<'a> Painter<'a> for Layers {
    fn outline_glyph(&mut self, id: GlyphId) {
        self.glyph = id.0;
    }
    fn paint(&mut self, paint: Paint<'a>) {
        match paint {
            Paint::Solid(color) if self.parts.len() < 512 => self.parts.push((self.glyph, color)),
            _ => self.unsupported = true,
        }
    }
    fn push_clip(&mut self) {
        self.unsupported = true
    }
    fn push_clip_box(&mut self, _: ClipBox) {
        self.unsupported = true
    }
    fn pop_clip(&mut self) {}
    fn push_layer(&mut self, _: CompositeMode) {
        self.unsupported = true
    }
    fn pop_layer(&mut self) {}
    fn push_transform(&mut self, _: Transform) {
        self.unsupported = true
    }
    fn pop_transform(&mut self) {}
}
pub(super) fn raster(face: &Face, index: u16, px: f32) -> Option<(u32, u32, Vec2, Vec<u8>)> {
    if !face.color {
        return None;
    }
    let font = ttf::Face::parse(&face.bytes, face.index).ok()?;
    if let Some(strike) = font.glyph_raster_image(GlyphId(index), px.ceil() as u16)
        && strike.format == ttf::RasterImageFormat::PNG
        && strike.pixels_per_em != 0
    {
        let scale = px / strike.pixels_per_em as f32;
        let decoded =
            image::load_from_memory_with_format(strike.data, image::ImageFormat::Png).ok()?;
        let w = (decoded.width() as f32 * scale).round().max(1.) as u32;
        let h = (decoded.height() as f32 * scale).round().max(1.) as u32;
        if w > PAGE || h > PAGE {
            return None;
        }
        let pixels = decoded
            .resize_exact(w, h, image::imageops::FilterType::Triangle)
            .to_rgba8();
        return Some((
            w,
            h,
            Vec2::new(strike.x as f32 * scale, -strike.y as f32 * scale - h as f32),
            pixels.into_raw(),
        ));
    }
    let mut layers = Layers::default();
    font.paint_color_glyph(
        GlyphId(index),
        0,
        RgbaColor::new(255, 255, 255, 255),
        &mut layers,
    )?;
    if layers.unsupported || layers.parts.is_empty() {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(id, _) in &layers.parts {
        let m = face.glyph_metrics(id, px);
        x0 = x0.min(m.xmin);
        y0 = y0.min(m.ymin);
        x1 = x1.max(m.xmin + m.width as i32);
        y1 = y1.max(m.ymin + m.height as i32);
    }
    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    if w == 0 || h == 0 || w > PAGE || h > PAGE {
        return None;
    }
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for (id, c) in layers.parts {
        let (m, coverage) = face.rasterize(id, px, false);
        for (i, a) in coverage.into_iter().enumerate() {
            let x = (m.xmin - x0) as usize + i % m.width;
            let y = (y1 - m.ymin) as usize - m.height + i / m.width;
            let j = (y * w as usize + x) * 4;
            let src = a as u32 * c.alpha as u32 / 255;
            let dst = rgba[j + 3] as u32 * (255 - src) / 255;
            if src == 0 {
                continue;
            }
            for (k, b) in [c.red, c.green, c.blue].into_iter().enumerate() {
                rgba[j + k] = ((src * b as u32 + dst * rgba[j + k] as u32) / (src + dst)) as u8;
            }
            rgba[j + 3] = (src + dst) as u8;
        }
    }
    Some((w, h, Vec2::new(x0 as f32, -y1 as f32), rgba))
}

#[cfg(not(target_arch = "wasm32"))]
/// Where the desktop's colour emoji face is looked for, best first, as C# `SystemEmojiFont.Find`: Segoe UI
/// Emoji in the Windows fonts folder, Apple Color Emoji, and Noto Color Emoji in the user's fonts folder and
/// then the folders distributions put it in.
pub(super) fn system_paths(
    windows_dir: Option<&std::path::Path>,
    home: Option<&std::path::Path>,
) -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = windows_dir {
        paths.push(dir.join("Fonts/seguiemj.ttf"));
    }
    if let Some(dir) = home {
        paths.push(dir.join(".local/share/fonts/NotoColorEmoji.ttf"));
    }
    paths.extend(
        [
            "/System/Library/Fonts/Apple Color Emoji.ttc",
            "/usr/local/share/fonts/NotoColorEmoji.ttf",
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto-color-emoji/NotoColorEmoji.ttf",
        ]
        .map(std::path::PathBuf::from),
    );
    paths
}

#[cfg(not(target_arch = "wasm32"))]
static SYSTEM_EMOJI: OnceLock<Option<Arc<Face>>> = OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn is_emoji_candidate(c: char) -> bool {
    let code = c as u32;
    code >= 0x2000 && !(0xE000..=0xF8FF).contains(&code)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn system_loaded() -> bool {
    SYSTEM_EMOJI.get().is_some()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn system_face() -> Option<Arc<Face>> {
    SYSTEM_EMOJI
        .get_or_init(|| {
            let windows = std::env::var_os("WINDIR").map(std::path::PathBuf::from);
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            system_paths(windows.as_deref(), home.as_deref())
                .into_iter()
                .find_map(|p| {
                    let bytes = std::fs::read(p).ok()?;
                    Font::from_bytes(bytes).ok()?.0.faces.first().cloned()
                })
        })
        .clone()
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub(super) fn system() -> Option<Font> {
    let face = system_face()?;
    Some(Font::chain(vec![face], FontFeatures::default()))
}

#[cfg(all(test, target_arch = "wasm32"))]
#[test]
fn portable_ui_keeps_embedded_fallbacks() {
    let ui = Font::ui();
    assert!(ui.0.faces.len() >= 3);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::system_paths;
    use std::path::Path;

    #[test]
    fn windows_looks_in_the_fonts_folder_first() {
        let paths = system_paths(Some(Path::new("C:/Windows")), Some(Path::new("/home/a")));
        assert_eq!(paths[0], Path::new("C:/Windows/Fonts/seguiemj.ttf"));
        assert_eq!(
            paths[1],
            Path::new("/home/a/.local/share/fonts/NotoColorEmoji.ttf")
        );
    }

    #[test]
    fn linux_looks_where_distributions_put_noto() {
        let paths = system_paths(None, None);
        assert!(
            paths.contains(&Path::new("/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf").into())
        );
        assert!(
            paths.contains(
                &Path::new("/usr/share/fonts/noto-color-emoji/NotoColorEmoji.ttf").into()
            )
        );
        assert!(paths.contains(&Path::new("/System/Library/Fonts/Apple Color Emoji.ttc").into()));
    }
}
