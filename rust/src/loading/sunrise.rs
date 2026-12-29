//! The loading screen with the mark of Horizon, whose sun rises as far as the loading is. All numbers are from `mark/sunrise.md` in the
//! repository, and `mark/mark.py` makes the files of the mark from the same ones.
//!
//! The mark is drawn on the CPU into an image of its size in pixels, which takes well under a millisecond, and again only when the sun
//! has moved. So it needs no pipeline beside those of the canvas and no file, and is there with the first frame of a program.

use std::sync::LazyLock;

use glam::{Vec2, Vec3};

use crate::core::{Color, Rect};
use crate::graphics::{Canvas, Filter, Font, FontFeatures, Image};

/// The side of the square that the numbers of the mark are for.
const FIELD: f32 = 62.0;
const MIDDLE: f32 = 31.0;
const RADIUS: f32 = 30.0;
/// Where the sky begins and ends, and the water.
const SKY: [f32; 2] = [1.0, 33.5];
const WATER: [f32; 2] = [37.0, 61.0];
const SUN: f32 = 14.0;
/// Top, foot and half the width of each light on the water.
const LIGHTS: [[f32; 3]; 3] = [[40.4, 45.0, 15.5], [48.0, 51.6, 9.5], [54.4, 57.0, 4.5]];
/// How far the light of the sky reaches from the sun, to the side and upwards.
const FAR: Vec2 = Vec2::new(37.0, 38.0);
/// Up to this size in pixels the ends of the lights aren't round.
const SMALL: u32 = 48;
/// The sun moves in so many steps, each less than a third of a pixel at the size for 1080p.
const STEPS: f32 = 128.0;

/// The colors at one moment. The sky from the sun outwards, the water at the horizon and at the foot, and the last of its lights.
#[derive(Clone, Copy)]
struct Hour {
    sun: Vec3,
    sky: [(f32, Vec3); 4],
    water: [Vec3; 2],
    last: Vec3,
}

const fn rgb(color: u32) -> Vec3 {
    Vec3::new((color >> 16) as f32 / 255.0, (color >> 8 & 255) as f32 / 255.0, (color & 255) as f32 / 255.0)
}

const NIGHT: Hour = Hour {
    sun: rgb(0xff7a35),
    sky: [(0.0, rgb(0x8c2c1e)), (0.36, rgb(0x6e2020)), (0.68, rgb(0x4e181d)), (1.0, rgb(0x36121a))],
    water: [rgb(0x48171d), rgb(0x2e1015)],
    last: rgb(0xd8552c),
};
const ORANGE: Hour = Hour {
    sun: rgb(0xfff0cf),
    sky: [(0.0, rgb(0xffd98a)), (0.36, rgb(0xffa64d)), (0.68, rgb(0xec5f33)), (1.0, rgb(0xb23440))],
    water: [rgb(0xb53538), rgb(0x82242b)],
    last: rgb(0xff9a4a),
};
const GOLDEN: Hour = Hour {
    sun: rgb(0xfff8df),
    sky: [(0.0, rgb(0xffeaa0)), (0.34, rgb(0xffd159)), (0.68, rgb(0xfdab30)), (1.0, rgb(0xec7f1f))],
    water: [rgb(0xd65a1b), rgb(0xa53a17)],
    last: rgb(0xffc04d),
};

impl Hour {
    /// Night at 0, orange at 0.5 and golden at 1.
    fn at(risen: f32) -> Self {
        let (from, to, way) = if risen < 0.5 { (NIGHT, ORANGE, risen * 2.0) } else { (ORANGE, GOLDEN, risen * 2.0 - 1.0) };
        let mix = |a: Vec3, b: Vec3| a.lerp(b, way);
        Self {
            sun: mix(from.sun, to.sun),
            sky: std::array::from_fn(|i| {
                let ((a, first), (b, second)) = (from.sky[i], to.sky[i]);
                (a + (b - a) * way, mix(first, second))
            }),
            water: [0, 1].map(|i| mix(from.water[i], to.water[i])),
            last: mix(from.last, to.last),
        }
    }

    fn sky_at(&self, away: f32) -> Vec3 {
        let next = self.sky.iter().position(|(at, _)| *at > away).unwrap_or(self.sky.len() - 1);
        let ((from, first), (to, second)) = (self.sky[next - 1], self.sky[next]);
        first.lerp(second, ((away - from) / (to - from)).min(1.0))
    }
}

/// The mark as RGBA, `size` pixels to each side, with the sun as far as `risen` from 0 to 1.
fn drawn(size: u32, risen: f32) -> Vec<u8> {
    let unit = size as f32 / FIELD;
    // Flat edges lie between two rows of pixels.
    let fit = |y: f32| (y * unit).round() / unit;
    let ([sky, horizon], [water, foot]) = (SKY.map(fit), WATER.map(fit));
    let (hour, down) = (Hour::at(risen), (1.0 - risen) * SUN);
    let covers = |inside: f32| (inside * unit + 0.5).clamp(0.0, 1.0);
    let lights = LIGHTS.iter().enumerate().filter_map(|(i, &[top, foot, half])| {
        let (top, foot) = (fit(top), fit(foot));
        let half = half * (risen * 1.75 - i as f32 * 0.375).clamp(0.0, 1.0);
        (half * 2.0 >= foot - top).then_some([top, foot, half])
    });
    let lights: Vec<_> = lights.collect();
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for row in 0..size {
        let y = (row as f32 + 0.5) / unit;
        let light = lights.iter().find(|[top, foot, _]| y >= *top && y < *foot);
        let deep = ((y - horizon) / (foot - horizon)).clamp(0.0, 1.0);
        for column in 0..size {
            let x = (column as f32 + 0.5) / unit - MIDDLE;
            let disc = covers(RADIUS - x.hypot(y - MIDDLE));
            let color = if disc == 0.0 {
                None
            } else if y >= sky && y < horizon {
                let away = Vec2::new(x, y - horizon - down * 0.5) / FAR;
                Some(hour.sky_at(away.length().min(1.0)).lerp(hour.sun, covers(SUN - x.hypot(y - horizon - down))))
            } else if y >= water && y < foot {
                let shines = light.map_or(0.0, |[top, foot, half]| {
                    let end = (foot - top) * 0.5;
                    if size <= SMALL { covers(half - x.abs()) } else { covers(end - (x.abs() - half + end).max(0.0).hypot(y - (top + foot) * 0.5)) }
                });
                Some(hour.water[0].lerp(hour.water[1], deep).lerp(hour.sun.lerp(hour.last, deep), shines))
            } else {
                None
            };
            let color = color.map_or([0.0; 4], |color| color.extend(disc).to_array());
            pixels.extend(color.map(|part| (part * 255.0).round() as u8));
        }
    }
    pixels
}

/// The ground, brightest a little above the middle. The colors at the distances 0, 0.6 and 1.
const GROUND: [u32; 3] = [0x1b1513, 0x110e0d, 0x0d0b0b];

/// How much of the brightest color lies over the darkest, stretched over the whole screen.
static GLOW: LazyLock<Option<Image>> = LazyLock::new(|| {
    const SIZE: [u32; 2] = [128, 72];
    // The canvas mixes in linear light.
    let light = |color: u32| rgb(color).to_array().map(|part| ((part + 0.055) / 1.055).powf(2.4)).iter().sum::<f32>();
    let [bright, middle, dark] = GROUND.map(light);
    let between = (middle - dark) / (bright - dark);
    let pixels = (0..SIZE[0] * SIZE[1]).flat_map(|i| {
        let at = Vec2::new((i % SIZE[0]) as f32 + 0.5, (i / SIZE[0]) as f32 + 0.5) / Vec2::new(SIZE[0] as f32, SIZE[1] as f32);
        let away = ((at - Vec2::new(0.5, 0.46)) / Vec2::new(0.6, 0.5)).length();
        let share = if away < 0.6 { 1.0 + (between - 1.0) * away / 0.6 } else { between * (1.0 - (away - 0.6) / 0.4).max(0.0) };
        [255, 255, 255, (share * 255.0).round() as u8]
    });
    Image::from_rgba(SIZE[0], SIZE[1], pixels.collect::<Vec<_>>(), Filter::Linear).ok()
});

/// The value at `x` on straight lines between the points, and that of the last one beyond it.
fn along<const N: usize>(points: [(f32, f32); N], x: f32) -> f32 {
    let next = points.iter().position(|(at, _)| *at > x);
    let ((from, first), (to, second)) = match next {
        Some(0) => return points[0].1,
        Some(next) => (points[next - 1], points[next]),
        None => return points[N - 1].1,
    };
    first + (second - first) * (x - from) / (to - from)
}

/// The font size of a line of text, and its top below the foot of the mark.
type Line = [f32; 2];

/// Where everything is, in logical pixels.
#[derive(Debug, PartialEq)]
struct Places {
    mark: f32,
    /// The top of the mark in the area. Everything together is in its middle.
    top: f32,
    name: Option<Line>,
    status: Line,
    /// The top of the progress line below the foot of the mark, and its width.
    line: [f32; 2],
    /// Only the numbers are shown, without what they are of.
    is_low: bool,
}

const TEXT_HIGH: f32 = 20.0;
const LINE_HIGH: f32 = 2.0;

impl Places {
    fn new(area: Vec2) -> Self {
        const LARGEST: f32 = 144.0;
        let mark = if area.y > 1080.0 { LARGEST * area.y / 1080.0 } else { along([(150.0, 40.0), (300.0, 64.0), (751.0, 128.0), (1080.0, LARGEST)], area.y) };
        let mark = mark.min(area.x * 0.287);
        let (m, times) = (mark.min(LARGEST), (mark / LARGEST).max(1.0));
        // Without a name the texts move up.
        let named = area.y >= 360.0;
        let place = |without: [f32; 2], with: [f32; 3]| {
            times * if named { along([(112.0, with[0]), (128.0, with[1]), (LARGEST, with[2])], m) } else { along([(40.0, without[0]), (64.0, without[1])], m) }
        };
        let line = place([42.0, 54.0], [101.0, 99.0, 112.0]);
        let width = along([(40.0, 96.0), (64.0, 180.0), (112.0, 220.0), (128.0, 280.0), (LARGEST, 320.0)], m) * times;
        Self {
            mark,
            top: (area.y - mark - line - LINE_HIGH * times) * 0.5,
            name: named.then(|| [along([(72.0, 20.0), (112.0, 24.0), (128.0, 24.0), (LARGEST, 30.0)], m) * times, place([0.0; 2], [26.0, 24.0, 30.0])]),
            status: [along([(40.0, 13.0), (64.0, 14.0), (112.0, 15.0), (128.0, 16.0), (LARGEST, 17.0)], m) * times, place([12.0, 18.0], [57.0, 55.0, 64.0])],
            line: [line, width.min(area.x * 0.8)],
            is_low: area.y < 200.0,
        }
    }
}

/// What is being done and how much of it, as "Compiling shaders" and "34 of 112".
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Says {
    pub step: &'static str,
    pub numbers: String,
}

impl Says {
    pub fn whole(&self) -> String {
        if self.numbers.is_empty() { self.step.to_owned() } else { format!("{}, {}", self.step, self.numbers) }
    }
}

/// What a loading screen shows in one frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Showing<'a> {
    pub name: &'a str,
    pub says: &'a Says,
    /// How much is done, from 0 to 1.
    pub share: f32,
    /// Whether the mark, the texts and the line are there already, or only the ground.
    pub is_up: bool,
    /// Under 1 while it goes away over the first frame.
    pub opacity: f32,
}

/// The font of the status text. Its digits are equally wide, so the line stays where it is while it counts.
fn counting() -> Font {
    Font::ui().with_features(FontFeatures { custom: vec![(*b"tnum", 1)], ..FontFeatures::default() })
}

/// Text in the middle of an area, in a line of a certain height.
fn centered(canvas: &mut Canvas, font: &Font, text: &str, size: f32, line: Rect, color: Color) {
    let wide = font.measure(text, size).x;
    let base = line.center().y + size * 0.364;
    // Opaque text on Windows needs two more pipelines, which hold up the first frame of a program by a tenth of a second and more.
    let color = color.with_alpha(0.998);
    canvas.text(font, text, Vec2::new((line.center().x - wide * 0.5).round(), (base - font.ascent(size)).round()), size, color);
}

/// The longest text that fits, or nothing.
fn fits<'a>(font: &Font, size: f32, room: f32, texts: [&'a str; 2]) -> &'a str {
    texts.into_iter().find(|text| font.measure(text, size).x <= room).unwrap_or_default()
}

/// Draws the screen, and keeps the mark until the sun has moved or the size is another one.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sunrise {
    mark: Option<(u32, u32, Image)>,
}

impl Sunrise {
    fn mark(&mut self, size: u32, share: f32) -> Option<&Image> {
        let risen = if is_motion_reduced() { 1.0 } else { share.clamp(0.0, 1.0) };
        let step = (risen * STEPS) as u32;
        let is_there = self.mark.as_ref().is_some_and(|(wide, at, _)| (*wide, *at) == (size, step));
        if !is_there {
            let pixels = drawn(size, step as f32 / STEPS);
            let same = self.mark.take().filter(|(wide, ..)| *wide == size).map(|(.., image)| image);
            let image = match same.filter(|image| image.update(0, 0, size, size, &pixels).is_ok()) {
                Some(image) => image,
                None => Image::from_rgba(size, size, pixels, Filter::Nearest).ok()?,
            };
            self.mark = Some((size, step, image));
        }
        self.mark.as_ref().map(|(.., image)| image)
    }

    /// Covers `area`. `scale` is how many pixels a logical one is, and `ground` a color in place of the usual one.
    pub fn paint(&mut self, canvas: &mut Canvas, area: Rect, scale: f32, ground: Option<Color>, showing: &Showing<'_>) {
        if area.width < 1.0 || area.height < 1.0 {
            return;
        }
        canvas.with_opacity(showing.opacity, |canvas| {
            let color = |color: u32| Color::rgb8((color >> 16) as u8, (color >> 8) as u8, color as u8);
            canvas.fill_rect(area, ground.map_or(color(GROUND[2]), |ground| ground.with_alpha(1.0)));
            if let (None, Some(glow)) = (ground, &*GLOW) {
                canvas.image(glow, area, color(GROUND[0]));
            }
            if showing.is_up {
                canvas.clipped(area, |canvas| self.paint_up(canvas, area, scale, showing));
            }
        });
    }

    fn paint_up(&mut self, canvas: &mut Canvas, area: Rect, scale: f32, showing: &Showing<'_>) {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let places = Places::new(area.size());
        let size = (places.mark * scale).round().max(1.0) as u32;
        let on_pixel = |at: f32| (at * scale).round() / scale;
        let side = size as f32 / scale;
        let mark = Rect::new(on_pixel(area.center().x - side * 0.5), on_pixel(area.y + places.top), side, side);
        if let Some(image) = self.mark(size, showing.share) {
            canvas.image(image, mark, Color::WHITE);
        }
        let room = area.width * 0.94;
        let times = (places.mark / 144.0).max(1.0);
        let line = |top: f32| Rect::new(area.x, mark.bottom() + top, area.width, TEXT_HIGH * times);
        if let Some([size, top]) = places.name {
            let font = Font::ui().semibold();
            centered(canvas, &font, fits(&font, size, room, [showing.name, ""]), size, line(top), Color::rgb8(0xf2, 0xed, 0xe8));
        }
        let ([size, top], font, whole) = (places.status, counting(), showing.says.whole());
        let texts = [if places.is_low { "" } else { &*whole }, &*showing.says.numbers];
        let text = if places.is_low { fits(&font, size, room, [texts[1], ""]) } else { fits(&font, size, room, texts) };
        centered(canvas, &font, text, size, line(top), Color::rgb8(0xb0, 0xa8, 0xa2));
        let [top, wide] = places.line;
        let track = Rect::new(on_pixel(area.center().x - wide * 0.5), on_pixel(mark.bottom() + top), wide, LINE_HIGH * times);
        paint_line(canvas, track, showing.share);
    }
}

/// The progress line.
pub(super) fn paint_line(canvas: &mut Canvas, track: Rect, share: f32) {
    let round = track.height * 0.5;
    canvas.rounded_rect(track, round, Color::rgba8(255, 255, 255, 0x1c));
    let done = track.width * share.clamp(0.0, 1.0);
    if done >= track.height {
        let (start, end) = (Color::rgb8(0xe8, 0x64, 0x1f), Color::rgb8(0xff, 0xd1, 0x59));
        canvas.gradient(Rect { width: done, ..track }, round, start, end, true);
    }
}

/// The status text and the progress line at the foot of a game's own image.
pub(super) fn paint_foot(canvas: &mut Canvas, area: Rect, showing: &Showing<'_>) {
    const SIZE: f32 = 15.0;
    let wide = (area.width * 0.4).clamp(80.0, 320.0).min(area.width);
    let top = area.bottom() - (area.height * 0.1).max(36.0);
    paint_line(canvas, Rect::new((area.center().x - wide * 0.5).round(), top.round(), wide, LINE_HIGH), showing.share);
    let (font, whole) = (counting(), showing.says.whole());
    let text = fits(&font, SIZE, area.width * 0.94, [&*whole, &*showing.says.numbers]);
    centered(canvas, &font, text, SIZE, Rect::new(area.x, top + 10.0, area.width, TEXT_HIGH), Color::rgb8(0xf2, 0xed, 0xe8));
}

fn is_motion_reduced() -> bool {
    crate::ui::widget::Appearance::motion_speed() == 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sheet's own numbers for the hours between, and its frames, which `mark.py` drew with 28 times as many samples to a pixel.
    #[test]
    fn the_mark_is_that_of_the_sheet() {
        let near = |color: Vec3, other: u32| (color - rgb(other)).abs().max_element() < 1.01 / 255.0;
        for (at, sun, sky, water, last) in [
            (0.25, 0xffb582, [0xc68254, 0xb66336, 0x9d3c28, 0x74232d], [0x7e262a, 0x581a20], 0xec783b),
            (0.75, 0xfff4d7, [0xffe295, 0xffbc53, 0xf48532, 0xcf5a30], [0xc6482a, 0x932f21], 0xffad4c),
        ] {
            let hour = Hour::at(at);
            assert!(near(hour.sun, sun) && near(hour.last, last), "{at}");
            assert!(hour.sky.iter().zip(sky).all(|((_, color), other)| near(*color, other)), "{at}");
            assert!(hour.water.iter().zip(water).all(|(color, other)| near(*color, other)), "{at}");
        }
        for step in [0, 14, 29, 43, 57, 71, 86, 100] {
            let file = format!("{}/../mark/rise/rise_192_{step}.png", env!("CARGO_MANIFEST_DIR"));
            let sheet = image::open(file).unwrap().to_rgba8();
            let ours = drawn(192, step as f32 / 100.0);
            // What a pixel at the edge adds to the ground counts, not the color of one that can hardly be seen.
            let seen = |pixel: &[u8]| [0, 1, 2].map(|i| f32::from(pixel[i]) * f32::from(pixel[3]) / 255.0);
            let off = ours.chunks(4).zip(sheet.chunks(4)).map(|(a, b)| {
                let (a, b) = (seen(a), seen(b));
                (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max)
            });
            let (sum, most) = off.fold((0.0, 0.0f32), |(sum, most), off| (sum + off, most.max(off)));
            assert!(sum / (192.0 * 192.0) < 0.35 && most < 24.0, "step {step}: {} on average, {most} at most", sum / (192.0 * 192.0));
        }
    }

    #[test]
    fn everything_is_where_the_sheet_has_it() {
        let full = Places::new(Vec2::new(1920.0, 1080.0));
        assert_eq!((full.mark, full.top, full.name, full.status, full.line), (144.0, 411.0, Some([30.0, 30.0]), [17.0, 64.0], [112.0, 320.0]));
        let phone = Places::new(Vec2::new(390.0, 844.0));
        assert!((phone.mark - 112.0).abs() < 0.1 && phone.name.is_some_and(|[size, _]| (size - 24.0).abs() < 0.1), "{phone:?}");
        let view = Places::new(Vec2::new(600.0, 300.0));
        assert_eq!((view.mark, view.name, view.status, view.line, view.is_low), (64.0, None, [14.0, 18.0], [54.0, 180.0], false));
        let low = Places::new(Vec2::new(300.0, 150.0));
        assert_eq!((low.mark, low.name, low.status, low.line, low.is_low), (40.0, None, [13.0, 12.0], [42.0, 96.0], true));
        let shown = [199.0, 200.0, 359.0, 360.0].map(|high| Places::new(Vec2::new(800.0, high))).map(|places| (places.is_low, places.name.is_some()));
        assert_eq!(shown, [(true, false), (false, false), (false, false), (false, true)]);
        // On a larger display everything grows with it.
        let large = Places::new(Vec2::new(3840.0, 2160.0));
        assert_eq!((large.mark, large.top, large.name, large.line), (288.0, 822.0, Some([60.0, 60.0]), [224.0, 640.0]));
        // Nothing lies above or below the area, however low it is.
        assert!((60..2000).map(|high| Places::new(Vec2::new(900.0, high as f32))).all(|places| places.top > -20.0));
    }

    #[test]
    fn the_mark_is_drawn_again_only_when_the_sun_has_moved() {
        let mut sunrise = Sunrise::default();
        let first = sunrise.mark(144, 0.5).unwrap().clone();
        let before = first.rgba();
        assert!(sunrise.mark(144, 0.503).unwrap().is_same(&first) && first.rgba() == before);
        assert!(sunrise.mark(144, 0.6).unwrap().is_same(&first) && first.rgba() != before, "the same image with other pixels");
        assert!(!sunrise.mark(96, 0.6).unwrap().is_same(&first));
    }
}
