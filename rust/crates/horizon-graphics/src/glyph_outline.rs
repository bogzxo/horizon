//! Outline coverage for callers maintaining custom glyph atlases.
use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GlyphStyle {
    /// Fraction of a pixel to the right of the pen.
    pub shift: f32,
    /// Extra horizontal ink in physical pixels.
    pub bold: f32,
    /// Horizontal displacement per pixel above the baseline.
    pub slant: f32,
    /// Fit the x-height to a whole pixel.
    pub hint: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphCoverage {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// One byte of coverage per pixel, or RGB/BGR stripe coverage followed by max alpha.
    pub pixels: Vec<u8>,
}

impl Font {
    /// Rasterize one scalar using the first matching face, in ascent-to-descent pixels.
    /// Pass None for greyscale or Some(bgr) for the five-tap LCD filter.
    pub fn glyph_coverage(
        &self,
        ch: char,
        height: f32,
        style: GlyphStyle,
        lcd: Option<bool>,
    ) -> Option<GlyphCoverage> {
        if !height.is_finite()
            || height <= 0.
            || height > MAX_RASTER
            || ![style.shift, style.slant, style.bold]
                .iter()
                .all(|v| v.is_finite())
        {
            return None;
        }
        let face = self.0.faces.iter().find(|f| f.has(ch))?;
        let metrics = face.metrics(1.);
        let mut px = height / (metrics.ascent + metrics.descent).max(0.01);
        if style.hint {
            let x = face.char_metrics('x', px).bounds.height;
            if x >= 1. {
                px *= x.round() / x;
            }
        }
        if !px.is_finite() || px > MAX_RASTER * 2. {
            return None;
        }
        let (m, cells) = face.rasterize_subpixel(face.raster.lookup_glyph_index(ch), px, false);
        if m.width == 0 || m.height == 0 {
            return None;
        }
        let shift = style.shift.clamp(0., 1.);
        let slant = style.slant.clamp(-1., 1.);
        let bold = style.bold.clamp(0., 32.);
        let top = -(m.ymin + m.height as i32);
        let a = shift - slant * top as f32;
        let b = shift + slant * m.ymin as f32;
        let pad = i32::from(lcd.is_some());
        let left = a.min(b).floor() as i32 - pad;
        let width = (m.width as i32 + (a.max(b) + bold).ceil() as i32 + pad - left) as usize;
        let mut pixels = Vec::with_capacity(width * m.height * if lcd.is_some() { 4 } else { 1 });
        let mut row = vec![0u8; width * 3];
        for (y, src) in cells.chunks_exact(m.width * 3).enumerate() {
            let offset = (shift - slant * (top as f32 + y as f32 + 0.5) - left as f32) * 3.;
            let sample = |x: f32| {
                let i = x.floor() as i32;
                let t = x - i as f32;
                let at = |i: i32| src.get(i as usize).copied().unwrap_or(0) as f32;
                at(i) * (1. - t) + at(i + 1) * t
            };
            for (i, v) in row.iter_mut().enumerate() {
                let x = i as f32 - offset;
                let mut value = sample(x);
                for k in 1..=(bold * 3.).ceil() as usize {
                    value = value.max(sample(x - (k as f32).min(bold * 3.)));
                }
                *v = value.round() as u8;
            }
            for (i, p) in row.chunks_exact(3).enumerate() {
                if let Some(bgr) = lcd {
                    let mut rgb = [0; 3];
                    for (k, v) in rgb.iter_mut().enumerate() {
                        let sum: u32 = [8, 77, 86, 77, 8]
                            .into_iter()
                            .enumerate()
                            .map(|(j, w)| {
                                let idx = (i * 3 + k + j).wrapping_sub(2);
                                w * row.get(idx).copied().unwrap_or(0) as u32
                            })
                            .sum();
                        *v = ((sum + 128) >> 8) as u8;
                    }
                    if bgr {
                        rgb.reverse();
                    }
                    pixels.extend(rgb);
                    pixels.push(*rgb.iter().max().unwrap());
                } else {
                    pixels.push(((p[0] as u32 + p[1] as u32 + p[2] as u32 + 1) / 3) as u8);
                }
            }
        }
        Some(GlyphCoverage {
            left: m.xmin + left,
            top,
            width: width as u32,
            height: m.height as u32,
            pixels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inter_lcd_reverses_stripes_but_preserves_coverage() {
        let font = Font::inter();
        let sample = |bgr| {
            font.glyph_coverage(
                'A',
                20.,
                GlyphStyle {
                    bold: 0.5,
                    shift: 0.2,
                    slant: 0.2,
                    hint: true,
                },
                Some(bgr),
            )
            .unwrap()
        };
        let (rgb, bgr) = (sample(false), sample(true));
        assert!(rgb.pixels.iter().any(|&v| v > 0));
        for (a, b) in rgb.pixels.chunks_exact(4).zip(bgr.pixels.chunks_exact(4)) {
            assert_eq!(a, [b[2], b[1], b[0], b[3]]);
        }
    }
}
