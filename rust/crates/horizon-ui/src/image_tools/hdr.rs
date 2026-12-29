//! The light of an HDR image: its pixels as floating point numbers, an exposure and a tone map to show them with, and what is
//! known about one pixel.
//!
//! [`HdrBuffer`] holds the pixels. Radiance and OpenEXR files are read by [`Image::decode_float`], a Portable Float Map here.
//! [`HdrBuffer::image`] gives the pixels a screen can show, the way [`HdrLook`] says.

use std::path::Path;
use std::thread::{available_parallelism, scope};

use glam::Vec3;
use horizon_graphics::{Filter, FloatImage, Image, ImageError, ToneMap};

/// The least and the most exposure, in stops.
pub const MIN_EV: f32 = -6.0;
pub const MAX_EV: f32 = 6.0;
/// A small step of the exposure, in stops.
pub const EV_STEP: f32 = 0.25;
/// A large one.
pub const EV_STOP: f32 = 1.0;
/// How bright white is, in nits.
pub const WHITE_NITS: f32 = 203.0;
/// The largest Portable Float Map that is read, in pixels.
const MAX_PFM_PIXELS: u64 = 64_000_000;
/// An image with more numbers than this is worked out on several threads.
const MANY: usize = 1 << 20;
/// How long the pattern of the stripes is. It is the same again after that many pixels.
pub(super) const STRIPES: f32 = 8.0;

/// How an HDR image is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrLook {
    /// The exposure in stops.
    pub ev: f32,
    /// The one of the engine, so that an environment looks here as it does in a scene. `None` cuts off what is too bright.
    pub tone_map: ToneMap,
    /// Colors that stand for how bright each part is.
    pub false_color: bool,
    /// Stripes over what an ordinary screen can't show.
    pub zebras: bool,
    /// How far these stripes have moved, in pixels.
    pub zebra_phase: f32,
    /// The part of the width that is shown the way an ordinary screen does, with what is too bright cut off.
    pub split: Option<f32>,
    /// How many quarters clockwise the image is turned where it's shown, so that the split goes from the left to the right there.
    pub turns: u8,
}

impl Default for HdrLook {
    fn default() -> Self {
        Self {
            ev: 0.0,
            tone_map: ToneMap::Reinhard,
            false_color: false,
            zebras: false,
            zebra_phase: 0.0,
            split: None,
            turns: 0,
        }
    }
}

impl HdrLook {
    /// Goes on to the next tone map, and from the last one to the first.
    pub fn next_tone_map(&mut self) {
        let all = ToneMap::ALL;
        let at = all.iter().position(|one| *one == self.tone_map).unwrap_or(0);
        self.tone_map = all[(at + 1) % all.len()];
    }

    /// What the tone map is called.
    #[must_use]
    pub const fn tone_map_name(&self) -> &'static str {
        match self.tone_map {
            ToneMap::None => "Linear",
            ToneMap::Reinhard => "Reinhard",
            ToneMap::Aces => "ACES",
            ToneMap::Agx => "AgX",
        }
    }

    /// The tone map for the pixel at `(x, y)` of an image of `width` times `height`.
    fn tone_map_at(&self, (x, y): (usize, usize), (width, height): (usize, usize)) -> ToneMap {
        let Some(split) = self.split else {
            return self.tone_map;
        };
        let (from_left, wide) = match self.turns % 4 {
            0 => (x, width),
            1 => (height - 1 - y, height),
            2 => (width - 1 - x, width),
            _ => (y, height),
        };
        if from_left < (wide as f32 * split).round() as usize { ToneMap::None } else { self.tone_map }
    }
}

/// The color that stands for a luminance, each part from 0 to 1.
#[must_use]
pub fn false_color(lum: f32) -> [f32; 3] {
    let lerp = |a: [f32; 3], b: [f32; 3], t: f32| {
        let t = t.clamp(0.0, 1.0);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
    };
    if !lum.is_finite() || lum >= 4.0 {
        [1.0, 1.0, 1.0]
    } else if lum < 0.05 {
        lerp([0.16, 0.09, 0.48], [0.28, 0.19, 0.72], lum / 0.05)
    } else if lum < 0.18 {
        lerp([0.10, 0.46, 0.90], [0.12, 0.80, 0.92], (lum - 0.05) / 0.13)
    } else if lum < 0.75 {
        let gray = 0.28 + (lum - 0.18) / 0.57 * 0.48;
        [gray; 3]
    } else if lum < 1.0 {
        lerp([0.10, 0.72, 0.40], [0.20, 0.88, 0.52], (lum - 0.75) / 0.25)
    } else if lum < 2.0 {
        lerp([0.96, 0.76, 0.14], [0.99, 0.52, 0.10], lum - 1.0)
    } else {
        lerp([0.96, 0.26, 0.54], [1.0, 0.44, 0.72], (lum - 2.0) / 2.0)
    }
}

/// The multiplier of an exposure in stops.
#[must_use]
pub fn exposure_gain(ev: f32) -> f32 {
    let ev = if ev.is_finite() { ev } else { 0.0 };
    2.0_f32.powf(ev.clamp(MIN_EV, MAX_EV))
}

/// The luminance of a linear color of Rec. 709.
#[must_use]
pub fn luminance(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Whether an ordinary screen can't show a color.
#[must_use]
pub fn out_of_srgb(r: f32, g: f32, b: f32) -> bool {
    r < -1e-4 || g < -1e-4 || b < -1e-4 || r.max(g).max(b) > 1.0 + 1e-4
}

/// The pixels of an HDR image: linear light, four numbers each, the top row first.
#[derive(Debug, Clone, PartialEq)]
pub struct HdrBuffer {
    width: u32,
    height: u32,
    rgba: Vec<f32>,
    format: &'static str,
    detail: &'static str,
    peak: f32,
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrProbe {
    pub x: u32,
    pub y: u32,
    /// The pixel as stored.
    pub linear: [f32; 3],
    /// After the exposure.
    pub exposed: [f32; 3],
    pub luminance: f32,
    /// `log2` of the exposed luminance, `None` for black.
    pub stops: Option<f32>,
    pub nits: f32,
    /// What the screen shows of it.
    pub shown: [u8; 3],
    pub out_of_gamut: bool,
}

impl HdrProbe {
    /// `(12, 40) | Linear (1.20, 0.80, 0.30) | +0.25 EV | 244 nits | #F8C04D`.
    #[must_use]
    pub fn line(&self) -> String {
        let stops = match self.stops {
            Some(s) => format!("{}{s:.2} EV", if s >= 0.0 { "+" } else { "" }),
            None => "-∞ EV".to_owned(),
        };
        let [r, g, b] = self.exposed;
        let [sr, sg, sb] = self.shown;
        let mut line = format!(
            "({}, {}) | Linear ({r:.2}, {g:.2}, {b:.2}) | {stops} | {:.0} nits | #{sr:02X}{sg:02X}{sb:02X}",
            self.x, self.y, self.nits
        );
        if self.out_of_gamut {
            line.push_str(" | outside sRGB");
        }
        line
    }
}

impl HdrBuffer {
    /// Reads the bytes of `.hdr`, `.exr` and `.pfm` files. `None` when `path` is called like none of
    /// them, `Some(Err)` when it is one that cannot be read.
    #[must_use]
    pub fn from_bytes(path: &Path, bytes: &[u8]) -> Option<Result<Self, String>> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "hdr" | "exr" => Image::decode_float(bytes, &ext)
                .map(|f| Self::from_float(&f, &ext))
                .map_err(|e| e.to_string()),
            "pfm" => Self::from_pfm(bytes),
            _ => return None,
        })
    }

    /// One that didn't come from a file, such as what a scene looks like before its tone map.
    #[must_use]
    pub fn of(image: &FloatImage) -> Self {
        Self::build(image.width(), image.height(), image.rgba().to_vec(), "HDR", "32-bit float")
    }

    fn from_float(image: &FloatImage, ext: &str) -> Self {
        let (format, detail) = if ext == "exr" {
            ("EXR", "OpenEXR, 32-bit float")
        } else {
            ("HDR", "Radiance RGBE, 8-bit shared exponent")
        };
        Self::build(
            image.width(),
            image.height(),
            image.rgba().to_vec(),
            format,
            detail,
        )
    }

    fn build(
        width: u32,
        height: u32,
        rgba: Vec<f32>,
        format: &'static str,
        detail: &'static str,
    ) -> Self {
        let peak = rgba
            .chunks_exact(4)
            .map(|p| luminance(p[0], p[1], p[2]))
            .filter(|v| v.is_finite())
            .fold(0.0_f32, f32::max);
        Self {
            width,
            height,
            rgba,
            format,
            detail,
            peak,
        }
    }

    /// Reads a Portable Float Map: `PF` for color or `Pf` for gray, a size, a scale whose sign is the byte order, and the rows
    /// from the bottom up.
    pub fn from_pfm(bytes: &[u8]) -> Result<Self, String> {
        let mut at = 0;
        let word = |at: &mut usize| -> Option<String> {
            while *at < bytes.len() && bytes[*at].is_ascii_whitespace() {
                *at += 1;
            }
            let start = *at;
            while *at < bytes.len() && !bytes[*at].is_ascii_whitespace() {
                *at += 1;
            }
            (start < *at).then(|| String::from_utf8_lossy(&bytes[start..*at]).into_owned())
        };
        let magic = word(&mut at).ok_or("empty file")?;
        let channels = match magic.as_str() {
            "PF" => 3,
            "Pf" => 1,
            _ => return Err("not a PFM file".to_owned()),
        };
        let number = |s: Option<String>| s.and_then(|s| s.parse::<f64>().ok());
        let width = number(word(&mut at)).ok_or("invalid width")?;
        let height = number(word(&mut at)).ok_or("invalid height")?;
        let scale = number(word(&mut at)).ok_or("invalid scale")?;
        if !(1.0..=16384.0).contains(&width) || !(1.0..=16384.0).contains(&height) {
            return Err("size out of range".to_owned());
        }
        let (w, h) = (width as usize, height as usize);
        if (w as u64) * (h as u64) > MAX_PFM_PIXELS {
            return Err("image too large".to_owned());
        }
        // One whitespace byte follows the scale and then the pixels begin
        let data = bytes.get(at + 1..).ok_or("no pixel data")?;
        if data.len() < w * h * channels * 4 {
            return Err("pixel data is truncated".to_owned());
        }
        let little = scale < 0.0;
        let read = |i: usize| -> f32 {
            let b = [data[i * 4], data[i * 4 + 1], data[i * 4 + 2], data[i * 4 + 3]];
            if little {
                f32::from_le_bytes(b)
            } else {
                f32::from_be_bytes(b)
            }
        };
        let mut rgba = vec![1.0_f32; w * h * 4];
        for row in 0..h {
            // Rows are stored bottom first
            let y = h - 1 - row;
            for x in 0..w {
                let src = (row * w + x) * channels;
                let to = (y * w + x) * 4;
                if channels == 3 {
                    rgba[to] = read(src);
                    rgba[to + 1] = read(src + 1);
                    rgba[to + 2] = read(src + 2);
                } else {
                    let v = read(src);
                    rgba[to..to + 3].fill(v);
                }
            }
        }
        Ok(Self::build(
            w as u32,
            h as u32,
            rgba,
            "PFM",
            "Portable FloatMap, 32-bit float",
        ))
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The format of its file: `HDR`, `EXR` or `PFM`.
    #[must_use]
    pub const fn format(&self) -> &'static str {
        self.format
    }

    /// The largest luminance in the image, linear.
    #[must_use]
    pub const fn peak(&self) -> f32 {
        self.peak
    }

    /// The format, how its pixels are stored, and the brightest one in stops and nits.
    #[must_use]
    pub fn status(&self) -> String {
        let stops = if self.peak > 1e-6 {
            format!("{:+.1} EV", self.peak.log2())
        } else {
            "-∞ EV".to_owned()
        };
        format!(
            "{} · {} · RGBA32F · peak {stops} ({:.0} nits)",
            self.format,
            self.detail,
            self.peak * WHITE_NITS
        )
    }

    /// The pixels as `look` shows them: 8 bits for each of red, green, blue and alpha, the top row first.
    #[must_use]
    pub fn render(&self, look: &HdrLook) -> Vec<u8> {
        let mut shown = vec![0; self.rgba.len()];
        let row = self.width as usize * 4;
        if row == 0 {
            return shown;
        }
        let threads = if self.rgba.len() < MANY { 1 } else { available_parallelism().map_or(1, usize::from) };
        let rows = (self.height as usize).div_ceil(threads).max(1);
        let mut parts = self.rgba.chunks(rows * row).zip(shown.chunks_mut(rows * row)).enumerate();
        // This thread takes the first part.
        let first = parts.next();
        scope(|scope| {
            for (index, (pixels, out)) in parts {
                scope.spawn(move || self.shade(look, index * rows, pixels, out));
            }
            if let Some((_, (pixels, out))) = first {
                self.shade(look, 0, pixels, out);
            }
        });
        shown
    }

    /// Works out the pixels that begin at the row `top`.
    fn shade(&self, look: &HdrLook, top: usize, pixels: &[f32], out: &mut [u8]) {
        let gain = exposure_gain(look.ev);
        let size = (self.width as usize, self.height as usize);
        for (index, (pixel, out)) in pixels.chunks_exact(4).zip(out.chunks_exact_mut(4)).enumerate() {
            let (x, y) = (index % size.0, top + index / size.0);
            let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(|value| value * gain);
            let is_striped = || ((x + y) as f32 + look.zebra_phase).rem_euclid(STRIPES) < STRIPES * 0.5;
            let color = if look.zebras && out_of_srgb(r, g, b) && is_striped() {
                [255, 0, 255]
            } else if look.false_color {
                false_color(luminance(r, g, b).max(0.0)).map(to_byte)
            } else {
                shown_as(look.tone_map_at((x, y), size), [r, g, b])
            };
            out[..3].copy_from_slice(&color);
            out[3] = to_byte(if pixel[3].is_finite() { pixel[3] } else { 1.0 });
        }
    }

    /// The image as `look` shows it.
    pub fn image(&self, look: &HdrLook, filter: Filter) -> Result<Image, ImageError> {
        Image::from_rgba(self.width, self.height, self.render(look), filter)
    }

    /// What is known about the pixel at `(x, y)`, or the nearest one in the image. `None` for an empty one.
    #[must_use]
    pub fn probe(&self, x: u32, y: u32, look: &HdrLook) -> Option<HdrProbe> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let (x, y) = (x.min(self.width - 1), y.min(self.height - 1));
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
        let linear = [clean(self.rgba[i]), clean(self.rgba[i + 1]), clean(self.rgba[i + 2])];
        let gain = exposure_gain(look.ev);
        let exposed = linear.map(|v| v * gain);
        let lum = luminance(exposed[0], exposed[1], exposed[2]).max(0.0);
        let size = (self.width as usize, self.height as usize);
        let shown = shown_as(look.tone_map_at((x as usize, y as usize), size), exposed);
        Some(HdrProbe {
            x,
            y,
            linear,
            exposed,
            luminance: lum,
            stops: (lum > 1e-6).then(|| lum.log2()),
            nits: lum * WHITE_NITS,
            shown,
            out_of_gamut: out_of_srgb(exposed[0], exposed[1], exposed[2]),
        })
    }
}

/// What a screen shows of a linear color.
fn shown_as(tone_map: ToneMap, color: [f32; 3]) -> [u8; 3] {
    // `max` makes 0 of what is no number. No light in a file is as bright as the other limit, and the curves can still work it out.
    let light = color.map(|value| value.max(0.0).min(1e6));
    tone_map.apply_linear(Vec3::from_array(light)).to_array().map(to_byte)
}

fn to_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pfm(little: bool, rows: &[[f32; 3]], w: u32, h: u32) -> Vec<u8> {
        let mut out = format!("PF\n{w} {h}\n{}\n", if little { "-1.0" } else { "1.0" }).into_bytes();
        for px in rows {
            for v in px {
                out.extend_from_slice(&if little { v.to_le_bytes() } else { v.to_be_bytes() });
            }
        }
        out
    }

    #[test]
    fn exposure_is_a_power_of_two() {
        assert!((exposure_gain(0.0) - 1.0).abs() < 1e-6);
        assert!((exposure_gain(2.0) - 4.0).abs() < 1e-6);
        assert!((exposure_gain(99.0) - 64.0).abs() < 1e-4);
        assert!((exposure_gain(f32::NAN) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn each_tone_map_keeps_black_and_stays_in_range() {
        let mut look = HdrLook::default();
        for name in ["Reinhard", "ACES", "AgX", "Linear"] {
            assert_eq!(look.tone_map_name(), name);
            for odd in [0.0, -1.0, f32::NAN] {
                assert_eq!(shown_as(look.tone_map, [odd; 3]), [0, 0, 0], "{odd} in {name}");
            }
            for bright in [1000.0, 1e30, f32::INFINITY] {
                assert!(shown_as(look.tone_map, [bright; 3])[0] > 240, "{bright} in {name}");
            }
            look.next_tone_map();
        }
        assert_eq!(look, HdrLook::default());
    }

    #[test]
    fn pfm_rows_come_bottom_first() {
        // Bottom row first: red then blue, so blue ends on top
        let bytes = pfm(true, &[[1.0, 0.0, 0.0], [0.0, 0.0, 4.0]], 1, 2);
        let buf = HdrBuffer::from_pfm(&bytes).expect("reads");
        assert_eq!((buf.width(), buf.height()), (1, 2));
        assert_eq!(buf.rgba[2], 4.0);
        assert_eq!(buf.rgba[4], 1.0);
        assert!((buf.peak() - 0.0722 * 4.0).abs() < 1e-5);
    }

    #[test]
    fn pfm_big_endian_and_errors() {
        let bytes = pfm(false, &[[0.5, 0.5, 0.5]], 1, 1);
        assert_eq!(HdrBuffer::from_pfm(&bytes).expect("reads").rgba[0], 0.5);
        assert!(HdrBuffer::from_pfm(b"P6\n1 1\n255\n").is_err());
        assert!(HdrBuffer::from_pfm(b"PF\n1 1\n-1.0\n\0\0").is_err());
    }

    #[test]
    fn probe_reports_exposed_values() {
        let bytes = pfm(true, &[[1.0, 1.0, 1.0]], 1, 1);
        let buf = HdrBuffer::from_pfm(&bytes).expect("reads");
        let look = HdrLook { ev: 1.0, tone_map: ToneMap::None, ..HdrLook::default() };
        let p = buf.probe(5, 5, &look).expect("probe");
        assert_eq!((p.x, p.y), (0, 0));
        assert!((p.exposed[0] - 2.0).abs() < 1e-6);
        assert_eq!(p.shown, [255, 255, 255]);
        assert!(p.out_of_gamut);
        assert!((p.stops.expect("stops") - 1.0).abs() < 1e-5);
        assert!(p.line().contains("+1.00 EV"));
    }

    #[test]
    fn a_look_changes_what_is_shown() {
        let bytes = pfm(true, &[[3.0, 3.0, 3.0], [0.1, 0.1, 0.1]], 2, 1);
        let buf = HdrBuffer::from_pfm(&bytes).expect("reads");
        let usual = HdrLook::default();
        let plain = buf.render(&usual);
        assert_ne!(plain, buf.render(&HdrLook { false_color: true, ..usual }));
        assert_eq!(false_color(9.0), [1.0, 1.0, 1.0]);

        let brighter = buf.render(&HdrLook { ev: 2.0, ..usual });
        assert!(brighter[4] > plain[4]);

        // Only what is too bright for a screen has stripes, and they move.
        let striped = |zebra_phase| buf.render(&HdrLook { zebras: true, zebra_phase, ..usual });
        assert_eq!(striped(0.0)[..3], [255, 0, 255]);
        assert_eq!(striped(4.0)[..3], plain[..3]);
        assert_eq!(striped(0.0)[4..], plain[4..]);
        assert_eq!(striped(STRIPES), striped(0.0));
    }

    /// The part that an ordinary screen shows is at the left, however the image is turned.
    #[test]
    fn a_split_turns_along_with_the_image() {
        let bytes = pfm(true, &[[3.0, 3.0, 3.0]; 12], 4, 3);
        let buf = HdrBuffer::from_pfm(&bytes).expect("reads");
        for turns in 0..4 {
            let look = HdrLook { split: Some(0.5), turns, ..HdrLook::default() };
            let mut image = buf.image(&look, Filter::Nearest).expect("an image");
            for _ in 0..turns {
                image = image.quarter_turned();
            }
            let line = (image.width() as f32 * 0.5).round() as u32;
            for (x, y) in (0..image.height()).flat_map(|y| (0..image.width()).map(move |x| (x, y))) {
                let is_cut_off = image.pixel(x, y) == Some([255; 4]);
                assert_eq!(is_cut_off, x < line, "{x}, {y}, turned {turns} times");
            }
        }
    }

    #[test]
    fn threads_find_the_same_as_one() {
        let (width, height) = (1031, 517);
        let pixel = |at: u32| [at % 7, at % 11, at % 5].map(|part| part as f32 * 0.4);
        let rows: Vec<_> = (0..width * height).map(pixel).collect();
        let buf = HdrBuffer::from_pfm(&pfm(true, &rows, width, height)).expect("reads");
        assert!(buf.rgba.len() > MANY);
        let look = HdrLook { zebras: true, zebra_phase: 3.0, split: Some(0.3), ..HdrLook::default() };
        let mut alone = vec![0; buf.rgba.len()];
        buf.shade(&look, 0, &buf.rgba, &mut alone);
        assert!(buf.render(&look) == alone);
    }
}
