//! The two bars at the right and the bottom edge of the editor, drawn and dragged. With the minimap on,
//! it takes the place of the upright one.
use super::{CodeEditor, minimap_rect};
use horizon_core::{Rect, Vec2};
use horizon_graphics::{Canvas, Color, Font};

/// How wide a bar is drawn.
const WIDTH: f32 = 4.0;
/// How far from the edge a press still takes the bar. The text ends here.
const REACH: f32 = 10.0;
/// The least of its track that a thumb takes up.
const LEAST: f32 = 0.05;

/// One bar, along x or along y.
#[derive(Clone, Copy)]
struct Bar {
    track: Rect,
    upright: bool,
    /// How long the thumb is, and the furthest that the text scrolls.
    thumb: f32,
    max: f32,
}

impl Bar {
    fn new(track: Rect, upright: bool, view: f32, max: f32) -> Self {
        let length = if upright { track.height } else { track.width };
        let thumb = length * (view / (view + max)).clamp(LEAST, 1.0);
        Self {
            track,
            upright,
            thumb,
            max,
        }
    }
    /// Along the bar: where the track begins, and how far the thumb moves on it.
    fn way(&self) -> (f32, f32) {
        let (start, length) = if self.upright {
            (self.track.y, self.track.height)
        } else {
            (self.track.x, self.track.width)
        };
        (start, length - self.thumb)
    }
    fn along(&self, point: Vec2) -> f32 {
        if self.upright { point.y } else { point.x }
    }
    fn thumb_start(&self, scroll: Vec2) -> f32 {
        let (start, way) = self.way();
        start + (self.along(scroll) / self.max).clamp(0.0, 1.0) * way
    }
    fn thumb(&self, scroll: Vec2) -> Rect {
        let at = self.thumb_start(scroll);
        let track = self.track;
        if self.upright {
            Rect::new(track.x, at, track.width, self.thumb)
        } else {
            Rect::new(at, track.y, self.thumb, track.height)
        }
    }
    /// The scroll that puts the start of the thumb at a place along the bar.
    fn scroll_to(&self, start: f32) -> f32 {
        let (first, way) = self.way();
        ((start - first) / way.max(1.0)).clamp(0.0, 1.0) * self.max
    }
}

/// A thumb that the pointer holds, and how far from the start of it.
#[derive(Clone, Copy)]
pub(super) struct Held {
    upright: bool,
    grip: f32,
}

impl CodeEditor {
    fn upright_bar(&self, bounds: Rect, max: Vec2) -> Option<Bar> {
        if max.y <= 0.0 || minimap_rect(bounds, self.minimap).is_some() {
            return None;
        }
        let track = Rect::new(
            bounds.right() - 6.0,
            bounds.y + 2.0,
            WIDTH,
            bounds.height - 4.0,
        );
        Some(Bar::new(track, true, bounds.height, max.y))
    }

    /// How much of the height the bar at the bottom takes from the text.
    pub(super) fn level_bar_height(&self, bounds: Rect, font: &Font) -> f32 {
        let wide = !self.word_wrap && self.max_scroll(bounds, font).x > 0.0;
        if wide { REACH } else { 0.0 }
    }

    fn level_bar(&self, bounds: Rect, font: &Font, max: Vec2) -> Option<Bar> {
        if max.x <= 0.0 || self.word_wrap {
            return None;
        }
        let left = self.text_origin_x(bounds, font) + 2.0;
        let right =
            minimap_rect(bounds, self.minimap).map_or(bounds.right() - 8.0, |map| map.x - 4.0);
        let width = (right - left).max(10.0);
        let track = Rect::new(left, bounds.bottom() - 6.0, width, WIDTH);
        Some(Bar::new(
            track,
            false,
            self.text_area_width(bounds, font),
            max.x,
        ))
    }

    pub(super) fn paint_scroll_bars(
        &self,
        canvas: &mut Canvas,
        (bounds, font): (Rect, &Font),
        max: Vec2,
        (track, thumb): (Color, Color),
    ) {
        let bars = [
            self.upright_bar(bounds, max),
            self.level_bar(bounds, font, max),
        ];
        for bar in bars.into_iter().flatten() {
            canvas.fill_rect(bar.track, track);
            canvas.fill_rect(bar.thumb(self.scroll.get()), thumb);
        }
    }

    fn bar_at(&self, bounds: Rect, font: &Font, point: Vec2) -> Option<Bar> {
        if !bounds.contains(point) {
            return None;
        }
        let max = self.max_scroll(bounds, font);
        let upright = self
            .upright_bar(bounds, max)
            .filter(|_| point.x >= bounds.right() - REACH);
        upright.or_else(|| {
            self.level_bar(bounds, font, max).filter(|bar| {
                point.y >= bar.track.y - 2.0 && (bar.track.x..=bar.track.right()).contains(&point.x)
            })
        })
    }

    pub(super) fn is_over_scroll_bar(&self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        self.bar_at(bounds, font, point).is_some()
    }

    /// Takes the thumb under the pointer. A press beside it brings its middle there first.
    pub(super) fn press_scroll_bar(&mut self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        let Some(bar) = self.bar_at(bounds, font, point) else {
            return false;
        };
        let from_start = bar.along(point) - bar.thumb_start(self.scroll.get());
        let grip = if (0.0..=bar.thumb).contains(&from_start) {
            from_start
        } else {
            bar.thumb * 0.5
        };
        self.held_bar = Some(Held {
            upright: bar.upright,
            grip,
        });
        self.drag_scroll_bar(bounds, font, point)
    }

    /// Moves the thumb that is held along with the pointer. Whether one is.
    pub(super) fn drag_scroll_bar(&mut self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        let Some(held) = self.held_bar else {
            return false;
        };
        let max = self.max_scroll(bounds, font);
        let bar = if held.upright {
            self.upright_bar(bounds, max)
        } else {
            self.level_bar(bounds, font, max)
        };
        if let Some(bar) = bar {
            let to = bar.scroll_to(bar.along(point) - held.grip);
            let mut scroll = self.scroll.get();
            if held.upright {
                scroll.y = to;
                self.scroll_ease_y.set_offset(to, max.y);
            } else {
                scroll.x = to;
            }
            self.scroll.set(scroll);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EventCtx, Widget};
    use horizon_input::{Event, InputEvent, Modifiers, MouseButton, Phase, Pointer};

    const BOUNDS: Rect = Rect::new(40.0, 20.0, 400.0, 300.0);

    fn send(editor: &mut CodeEditor, phase: Phase, at: Vec2) {
        let mut ctx = EventCtx::new(BOUNDS, BOUNDS, true, false, false, true, Font::mono());
        editor.event(
            &mut ctx,
            &Event {
                time: 1.0,
                event: InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
                modifiers: Modifiers::default(),
                mouse: at,
            },
        );
    }

    fn editor() -> CodeEditor {
        let line =
            "fn step(value: u32) -> u32 { value + 1 } // and so on, wider than the editor is\n";
        let mut editor = CodeEditor::new(line.repeat(400));
        editor.set_minimap(false);
        editor
    }

    #[test]
    fn a_bar_is_dragged_and_selects_no_text() {
        let mut editor = editor();
        let font = Font::mono();
        let max = editor.max_scroll(BOUNDS, &font);
        let bar = editor.upright_bar(BOUNDS, max).unwrap();
        let from = bar.thumb(Vec2::ZERO).center();
        send(&mut editor, Phase::Down, from);
        assert_eq!(
            editor.scroll.get(),
            Vec2::ZERO,
            "taking the thumb moves nothing"
        );
        send(
            &mut editor,
            Phase::Move,
            Vec2::new(200.0, from.y + bar.way().1 * 0.5),
        );
        assert!((editor.scroll.get().y - max.y * 0.5).abs() < 1.0);
        send(&mut editor, Phase::Move, Vec2::new(200.0, 9_000.0));
        assert_eq!(editor.scroll.get().y, max.y);
        send(&mut editor, Phase::Up, Vec2::new(200.0, 9_000.0));
        send(&mut editor, Phase::Move, from);
        assert_eq!(editor.scroll.get().y, max.y, "let go");

        let bar = editor.level_bar(BOUNDS, &font, max).unwrap();
        send(&mut editor, Phase::Down, bar.thumb(Vec2::ZERO).center());
        send(&mut editor, Phase::Move, Vec2::new(9_000.0, 100.0));
        send(&mut editor, Phase::Up, Vec2::new(9_000.0, 100.0));
        assert_eq!(editor.scroll.get().x, max.x);
        let _ = editor.cursor(BOUNDS, bar.track.center());
        assert!(!editor.document().has_selection());
        assert_eq!(editor.document().caret().line, 0);
    }

    #[test]
    fn a_press_beside_the_thumb_brings_it_there() {
        let mut editor = editor();
        let max = editor.max_scroll(BOUNDS, &Font::mono());
        let track = editor.upright_bar(BOUNDS, max).unwrap().track;
        send(&mut editor, Phase::Down, track.center());
        assert!((editor.scroll.get().y - max.y * 0.5).abs() < 1.0);
    }
}
