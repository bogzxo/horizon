//! Reusable against rebuilt 2D drawing, and adjacent texture batching, on the real `Canvas` and
//! `DrawList`.
//!
//! The scene is a long list of rows of the kind a UI paints: a background, an icon from one of two
//! images, a text label, now and then a badge. The same painting code (written against `Draw2D`)
//! runs into a `Canvas` directly, into a `DrawList` that is replayed, or once into a canvas that is
//! appended or baked, so every way of getting the frame on screen draws the same rows.
//!
//! The C# counterpart is `UIDrawList`: runs of up to two images and the skin, and a UI that did not
//! change paints a list equal to the last and the second is not drawn (`UIDrawList.cs`, the
//! comment on `Equals`). `Canvas::append` and `Baked` are the Rust forms of that.

use glam::{Affine2, vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::draw_list::Replay;
use horizon_graphics::{Canvas, Draw2D, DrawList, Filter, Font, Image};

use super::support::{Candidate, Counts, Lcg, Plan, Report, debug_hash, run_balanced};

pub const ROW: f32 = 24.0;
pub const WIDTH: f32 = 480.0;
pub const VIEW: Rect = Rect::new(0.0, 0.0, WIDTH, 600.0);

/// Images and a font, built once and shared by every candidate.
pub struct Art {
    pub icons: [Image; 2],
    pub sheet: Image,
    pub font: Font,
}

fn pattern(seed: u32, side: u32) -> Image {
    let mut rng = Lcg(seed as u64 * 7919 + 1);
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let tone = if (x / 4 + y / 4) % 2 == 0 { 200 } else { 90 };
            rgba.extend_from_slice(&[
                tone,
                (rng.below(80) + 100) as u8,
                (seed * 60 % 256) as u8,
                255,
            ]);
        }
    }
    Image::from_rgba(side, side, rgba, Filter::Linear).expect("pattern image")
}

impl Art {
    pub fn new() -> Self {
        Self {
            icons: [pattern(1, 16), pattern(2, 16)],
            sheet: pattern(3, 64),
            font: Font::mono(),
        }
    }
}

/// `rows` rows from row `first`, `ROW` apart, clipped to the view and moved up by `scroll`. Only
/// the contents move. The viewport is fixed in target coordinates.
pub fn paint_rows<D: Draw2D>(d: &mut D, art: &Art, first: usize, rows: usize, scroll: f32) {
    d.clipped(VIEW, |d| paint_contents(d, art, first, rows, scroll));
}

fn paint_contents<D: Draw2D>(d: &mut D, art: &Art, first: usize, rows: usize, scroll: f32) {
    d.transformed(Affine2::from_translation(vec2(0.0, -scroll)), |d| {
        for i in first..first + rows {
            let y = i as f32 * ROW;
            let tone = if i % 2 == 0 { 0.11 } else { 0.14 };
            d.fill_rect(Rect::new(0.0, y, WIDTH, ROW), Color::rgb(tone, tone, 0.17));
            d.sprite(
                &art.icons[i % 2],
                Rect::new(0.0, 0.0, 16.0, 16.0),
                Rect::new(6.0, y + 4.0, 16.0, 16.0),
                Color::WHITE,
            );
            d.text(
                &art.font,
                &format!("Row {i:05}  item {}", i * 7 % 97),
                vec2(28.0, y + 4.0),
                13.0,
                Color::rgb(0.9, 0.9, 0.92),
            );
            if i % 3 == 0 {
                d.rounded_rect(
                    Rect::new(WIDTH - 40.0, y + 6.0, 28.0, 12.0),
                    4.0,
                    Color::rgb(0.2, 0.5, 0.8),
                );
            }
        }
    });
}

pub fn counts(c: &Canvas) -> Counts {
    vec![
        ("quads", c.len() as u64),
        ("batches", c.batch_count() as u64),
        ("mesh_vertices", c.mesh_vertex_count() as u64),
    ]
}

/// A canvas the rows are painted into directly: what a UI that paints every frame does.
pub fn direct(art: &Art, rows: usize, scroll: f32) -> Canvas {
    let mut c = Canvas::new();
    paint_rows(&mut c, art, 0, rows, scroll);
    c
}

pub fn recorded(art: &Art, rows: usize) -> DrawList {
    DrawList::record(|l| paint_rows(l, art, 0, rows, 0.0))
}

/// Every way of getting the same frame into a canvas, for the unmoving list.
pub fn static_frame(art: &Art, rows: usize) -> Vec<(&'static str, Canvas)> {
    let list = recorded(art, rows);
    let prebuilt = direct(art, rows, 0.0);

    let mut replayed = Canvas::new();
    list.replay(&mut replayed, &Replay::default());
    let mut baked = Canvas::new();
    baked.append_baked(&list.bake());
    let mut appended = Canvas::new();
    appended.append(&prebuilt);
    vec![
        ("direct", prebuilt),
        ("replay", replayed),
        ("baked", baked),
        ("appended", appended),
    ]
}

/// The scrolling frames: direct painting with the scroll in the transform, and a replay with the
/// same translation.
pub fn scrolled_frame(art: &Art, rows: usize, scroll: f32) -> Vec<(&'static str, Canvas)> {
    let list = DrawList::record(|l| paint_contents(l, art, 0, rows, 0.0));
    let mut replayed = Canvas::new();
    replayed.clipped(VIEW, |c| {
        list.replay(c, &Replay::translated(vec2(0.0, -scroll)))
    });
    let mut rerecorded = Canvas::new();
    DrawList::record(|l| paint_rows(l, art, 0, rows, scroll))
        .replay(&mut rerecorded, &Replay::default());
    vec![
        ("direct", direct(art, rows, scroll)),
        ("replay_translated", replayed),
        ("rerecord_replay", rerecorded),
    ]
}

pub fn hashes(frames: &[(&'static str, Canvas)]) -> Vec<(&'static str, u64)> {
    let snapshots = Canvas::render_snapshots(frames.iter().map(|(_, c)| c));
    frames
        .iter()
        .zip(snapshots)
        .map(|((n, _), records)| (*n, super::support::record_hash(records)))
        .collect()
}

/// The sprites of the batching comparison: a grid of cells that do not overlap, so which image
/// is drawn first cannot change a pixel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    /// Image A, image B, A, B, ... one batch for every sprite.
    Interleaved,
    /// All of A and then all of B.
    Grouped,
    /// One image, every sprite a source rectangle of it.
    Atlas,
}

pub fn sprites(art: &Art, count: usize, order: Order) -> Canvas {
    let mut c = Canvas::new();
    let columns = 64;
    let cell = |i: usize| {
        Rect::new(
            (i % columns) as f32 * 18.0,
            (i / columns) as f32 * 18.0,
            16.0,
            16.0,
        )
    };
    let source = Rect::new(0.0, 0.0, 16.0, 16.0);
    match order {
        Order::Interleaved => {
            for i in 0..count {
                c.sprite(&art.icons[i % 2], source, cell(i), Color::WHITE);
            }
        }
        Order::Grouped => {
            for parity in 0..2 {
                for i in (parity..count).step_by(2) {
                    c.sprite(&art.icons[parity], source, cell(i), Color::WHITE);
                }
            }
        }
        Order::Atlas => {
            for i in 0..count {
                let tile = Rect::new((i % 2) as f32 * 16.0, 0.0, 16.0, 16.0);
                c.sprite(&art.sheet, tile, cell(i), Color::WHITE);
            }
        }
    }
    c
}

/// Sprites that overlap each other: draw order is part of the picture, so the canvas must not
/// regroup them, and an interleaved list stays one batch a sprite.
pub fn overlapping(art: &Art, count: usize) -> Canvas {
    let mut c = Canvas::new();
    let source = Rect::new(0.0, 0.0, 16.0, 16.0);
    for i in 0..count {
        let at = vec2(i as f32 * 4.0, 0.0);
        c.sprite(
            &art.icons[i % 2],
            source,
            Rect::new(at.x, at.y, 16.0, 16.0),
            Color::WHITE,
        );
    }
    c
}

/// Timing for the moving list: what a host does in each frame to get a scrolled frame. A sample
/// is one pass down the list in `plan.inner` steps, so every sample ends on the same frame.
pub fn time_scroll(art: &Art, rows: usize, plan: Plan) -> Report {
    let list = DrawList::record(|l| paint_contents(l, art, 0, rows, 0.0));
    let max = (rows as f32 * ROW - VIEW.height).max(1.0);
    let frames = plan.inner;
    let offset = move |f: usize| (f % frames) as f32 * max / frames as f32;

    let mut direct_canvas = Canvas::new();
    let mut a = 0usize;
    let mut rerecord_list = DrawList::new();
    let mut rerecord_canvas = Canvas::new();
    let mut b = 0usize;
    let mut replay_canvas = Canvas::new();
    let mut c = 0usize;
    let mut candidates = vec![
        Candidate::new("direct_each_frame", || {
            direct_canvas.clear();
            paint_rows(&mut direct_canvas, art, 0, rows, offset(a));
            a += 1;
            counts(&direct_canvas)
        }),
        Candidate::new("rerecord_and_replay_each_frame", || {
            rerecord_list.clear();
            paint_rows(&mut rerecord_list, art, 0, rows, offset(b));
            rerecord_canvas.clear();
            rerecord_list.replay(&mut rerecord_canvas, &Replay::default());
            b += 1;
            counts(&rerecord_canvas)
        }),
        Candidate::new("replay_recorded_translated", || {
            replay_canvas.clear();
            replay_canvas.clipped(VIEW, |canvas| {
                list.replay(canvas, &Replay::translated(vec2(0.0, -offset(c))))
            });
            c += 1;
            counts(&replay_canvas)
        }),
    ];
    run_balanced("batches_scroll", plan, &mut candidates)
}

/// Timing for the list that does not move: painted again, replayed, baked once or kept.
pub fn time_static(art: &Art, rows: usize, plan: Plan) -> Report {
    let list = recorded(art, rows);
    let baked = list.bake();
    let prebuilt = direct(art, rows, 0.0);
    let mut canvases: Vec<Canvas> = (0..4).map(|_| Canvas::new()).collect();
    let [c0, c1, c2, c3] = &mut canvases[..] else {
        unreachable!()
    };
    let mut candidates = vec![
        Candidate::new("direct_each_frame", || {
            c0.clear();
            paint_rows(c0, art, 0, rows, 0.0);
            counts(c0)
        }),
        Candidate::new("replay_recorded", || {
            c1.clear();
            list.replay(c1, &Replay::default());
            counts(c1)
        }),
        Candidate::new("append_baked", || {
            c2.clear();
            c2.append_baked(&baked);
            counts(c2)
        }),
        Candidate::new("append_prebuilt_canvas", || {
            c3.clear();
            c3.append(&prebuilt);
            counts(c3)
        }),
    ];
    run_balanced("batches_static", plan, &mut candidates)
}

/// Timing for the batching orders: building the canvas, then appending it to a frame.
pub fn time_batching(art: &Art, count: usize, plan: Plan) -> Report {
    let mut candidates: Vec<Candidate<'_>> = [
        ("interleaved_two_images", Order::Interleaved),
        ("grouped_two_images", Order::Grouped),
        ("one_image_atlas", Order::Atlas),
    ]
    .into_iter()
    .map(|(name, order)| Candidate::new(name, move || counts(&sprites(art, count, order))))
    .collect();
    run_balanced("batches_adjacent_textures", plan, &mut candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_of_showing_the_unmoving_list_makes_the_same_canvas() {
        let art = Art::new();
        let frames = static_frame(&art, 120);
        let h = hashes(&frames);
        for (name, hash) in &h {
            assert_eq!(*hash, h[0].1, "{name} differs from {}", h[0].0);
        }
        let reference = counts(&frames[0].1);
        assert!(reference[0].1 > 120 * 3, "quads {reference:?}");
        for (name, c) in &frames {
            assert_eq!(counts(c), reference, "{name}");
        }
    }

    #[test]
    fn the_scene_is_deterministic() {
        let art = Art::new();
        super::super::support::assert_same(
            &direct(&art, 60, 10.0),
            &direct(&art, 60, 10.0),
            "repeat",
        );
        assert_ne!(
            debug_hash(&direct(&art, 60, 10.0)),
            debug_hash(&direct(&art, 60, 11.0))
        );
    }

    #[test]
    fn scrolling_by_replay_is_the_same_frame_as_painting_with_the_scroll() {
        let art = Art::new();
        for scroll in [0.0, 13.5, 240.0, 1000.0] {
            let frames = scrolled_frame(&art, 120, scroll);
            let h = hashes(&frames);
            for (name, hash) in &h {
                assert_eq!(
                    *hash, h[0].1,
                    "scroll {scroll}: {name} differs from {}",
                    h[0].0
                );
            }
        }
    }

    #[test]
    fn the_clip_leaves_only_the_rows_in_sight() {
        let art = Art::new();
        let all = counts(&direct(&art, 200, 0.0))[0].1;
        let in_sight = (VIEW.height / ROW).ceil() as u64 + 1;
        // Per row: a background, an icon, the text's glyph quads, and a badge for a third.
        assert!(all > 0);
        let few = counts(&direct(&art, in_sight as usize, 0.0))[0].1;
        assert_eq!(all, few, "rows past the view must not add quads");
    }

    #[test]
    fn adjacent_texture_batching_counts() {
        let art = Art::new();
        let n = 512;
        let inter = sprites(&art, n, Order::Interleaved);
        let grouped = sprites(&art, n, Order::Grouped);
        let atlas = sprites(&art, n, Order::Atlas);
        assert_eq!(inter.len(), n);
        assert_eq!(grouped.len(), n);
        assert_eq!(atlas.len(), n);
        assert_eq!(
            inter.batch_count(),
            n,
            "alternating images start a batch each"
        );
        assert_eq!(grouped.batch_count(), 2);
        assert_eq!(atlas.batch_count(), 1);
    }

    #[test]
    fn overlapping_sprites_are_never_regrouped() {
        let art = Art::new();
        let c = overlapping(&art, 200);
        assert_eq!(c.len(), 200);
        assert_eq!(c.batch_count(), 200);
    }
}
