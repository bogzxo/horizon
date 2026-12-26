//! The two bars at the right and the bottom edge of the editor, drawn and dragged. With the minimap on,
//! it takes the place of the upright one. The upright one has marks for what is where in the text, as the minimap does.
use super::blocks::Uneven;
use super::{CodeEditor, LineChangeKind, minimap_rect};
use crate::Theme;
use horizon_core::{Rect, Vec2};
use horizon_graphics::{Canvas, Color, Font};
use horizon_tooling::DiagnosticSeverity;

/// How wide a bar is drawn.
const WIDTH: f32 = 4.0;
/// How far from the edge a press still takes the bar. The text ends here.
const REACH: f32 = 10.0;
/// The least of its track that a thumb takes up.
const LEAST: f32 = 0.05;
/// The least height of a mark in the bar.
const MARK: f32 = 2.0;
/// More marks of a kind than this can't be told apart in a bar. Of longer lists only every so many are drawn.
const MOST_MARKS: usize = 4_000;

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

/// Where in the bar a mark is, from the edge of the window: what changed is at the text, what was found is in the middle, and what is
/// wrong is at the edge.
#[derive(Clone, Copy)]
enum Lane {
    Changed,
    Found,
    Wrong,
}

impl Lane {
    fn place(self) -> (f32, f32) {
        match self {
            Self::Changed => (REACH, 3.0),
            Self::Found => (7.0, 3.0),
            Self::Wrong => (4.0, 4.0),
        }
    }
}

/// Finds the first row of many lines, faster than one after the other.
enum Rows {
    Even(Vec<Uneven>),
    Wrapped(Vec<usize>),
}

impl Rows {
    fn of(&self, line: usize) -> usize {
        match self {
            Self::Even(uneven) => {
                let before = uneven.partition_point(|at| at.line <= line).checked_sub(1);
                before.map_or(line, |at| {
                    let at = &uneven[at];
                    if line >= at.next { at.row + at.rows + line - at.next } else { at.row }
                })
            }
            Self::Wrapped(rows) => rows.get(line).or(rows.last()).copied().unwrap_or(0),
        }
    }
}

impl CodeEditor {
    fn rows_of_lines(&self, bounds: Rect, font: &Font) -> Rows {
        let h = self.effective_line_height(font);
        if !self.word_wrap {
            return Rows::Even(self.uneven_lines(h));
        }
        self.ensure_wrap_counts(font, self.wrap_width(bounds, font));
        let cache = self.cache.borrow();
        let count = self.doc.line_count();
        let mut rows = Vec::with_capacity(count);
        let (mut line, mut row) = (0, 0);
        while line < count {
            let next = self.next_visible_line_after(line);
            // What is folded away is where the line is that it is folded under.
            rows.resize(next.min(count), row);
            row += self.rows_for_visible_line(line, &cache.wrap_counts, h);
            line = next;
        }
        Rows::Wrapped(rows)
    }

    /// The marks of the upright bar, the more important ones over the others.
    fn bar_marks(&self, theme: &Theme) -> Vec<(Lane, usize, usize, Color)> {
        fn some<T>(list: &[T]) -> impl Iterator<Item = &T> {
            list.iter().step_by((list.len() / MOST_MARKS).max(1))
        }
        let mut marks = Vec::new();
        // The colours of a host are made to lie behind text. Here they stand for themselves.
        marks.extend(some(self.line_highlights()).map(|run| (Lane::Changed, run.line, run.count, run.color.with_alpha(0.9))));
        marks.extend(some(self.line_changes()).map(|change| match change.kind {
            LineChangeKind::Added => (Lane::Changed, change.line, change.count, theme.success),
            LineChangeKind::Removed => (Lane::Changed, change.line, change.count, theme.danger),
            LineChangeKind::Deleted => (Lane::Changed, change.line, 0, theme.danger),
            _ => (Lane::Changed, change.line, change.count, theme.warning()),
        }));
        marks.extend(some(self.symbol_places()).map(|place| (Lane::Found, place.start.line, 1, theme.text.with_alpha(0.35))));
        marks.extend(some(&self.find.matches).map(|(start, _)| (Lane::Found, start.line, 1, theme.warning())));
        for (severity, color) in [(DiagnosticSeverity::Warning, theme.warning()), (DiagnosticSeverity::Error, theme.danger)] {
            let wrong = self.services.diagnostics().iter().filter(|found| found.severity == severity);
            marks.extend(wrong.take(MOST_MARKS).map(|found| (Lane::Wrong, found.range.start.line, 1, color)));
        }
        marks
    }

    fn paint_bar_marks(&self, canvas: &mut Canvas, bar: &Bar, (bounds, font): (Rect, &Font), theme: &Theme) {
        for (place, color) in self.placed_marks(bar, (bounds, font), theme) {
            canvas.fill_rect(place, color);
        }
    }

    /// Marks that would be drawn over each other in the same colour are one.
    fn placed_marks(&self, bar: &Bar, (bounds, font): (Rect, &Font), theme: &Theme) -> Vec<(Rect, Color)> {
        let marks = self.bar_marks(theme);
        if marks.is_empty() {
            return Vec::new();
        }
        let rows = self.rows_of_lines(bounds, font);
        // The rows that are in view have their marks inside of the thumb wherever it is, also where it is longer than
        // their share of the track.
        let scale = self.effective_line_height(font) * bar.track.height / (bounds.height + bar.max);
        let mut placed: Vec<(Rect, Color)> = Vec::new();
        for (lane, line, count, color) in marks {
            let first = rows.of(line);
            let last = if count > 1 { rows.of(line + count - 1) } else { first };
            let (from_edge, width) = lane.place();
            let height = ((last + 1 - first) as f32 * scale).round().max(MARK);
            let y = (first as f32 * scale).round().min(bar.track.height - height).max(0.0);
            let place = Rect::new(bounds.right() - from_edge, bar.track.y + y, width, height);
            if placed.last() != Some(&(place, color)) {
                placed.push((place, color));
            }
        }
        placed
    }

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
        theme: &Theme,
    ) {
        let bars = [
            self.upright_bar(bounds, max),
            self.level_bar(bounds, font, max),
        ];
        for bar in bars.into_iter().flatten() {
            canvas.fill_rect(bar.track, theme.border);
            canvas.fill_rect(bar.thumb(self.scroll.get()), theme.muted);
            if bar.upright {
                self.paint_bar_marks(canvas, &bar, (bounds, font), theme);
            }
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
    use crate::editor::LineChange;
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
    fn a_mark_is_inside_of_the_thumb_while_its_line_is_in_view() {
        let mut editor = editor();
        editor.set_line_changes(vec![
            LineChange { line: 100, count: 1, kind: LineChangeKind::Added },
            LineChange { line: 200, count: 50, kind: LineChangeKind::Modified },
        ]);
        let (font, theme) = (Font::mono(), Theme::default());
        let h = editor.effective_line_height(&font);
        let marks = |editor: &CodeEditor| {
            let bar = editor.upright_bar(BOUNDS, editor.max_scroll(BOUNDS, &font)).unwrap();
            (bar, editor.placed_marks(&bar, (BOUNDS, &font), &theme))
        };
        // Whether the mark is in the thumb with its row at the top of the view, and with it at the bottom.
        let is_in = |bar: &Bar, mark: Rect, row: f32| {
            let thumb = |scroll: f32| bar.thumb(Vec2::new(0.0, scroll.max(0.0)));
            let holds = |thumb: Rect| mark.y >= thumb.y - 1.0 && mark.bottom() <= thumb.bottom() + 1.0;
            holds(thumb(row * h)) && holds(thumb((row + 1.0) * h - BOUNDS.height))
        };
        for wrapped in [false, true] {
            editor.set_word_wrap(wrapped);
            let (bar, placed) = marks(&editor);
            let [(added, green), (modified, amber)] = placed[..] else { panic!("{placed:?}") };
            assert_eq!((green, amber), (theme.success, theme.warning()));
            let rows = editor.first_row_of_line(BOUNDS, &font, 100);
            assert!(is_in(&bar, added, rows as f32), "{added:?} {rows}");
            assert!(!is_in(&bar, added, rows as f32 * 2.0), "{added:?} {rows}");
            assert!(modified.height > added.height * 5.0, "{modified:?}");
        }
        editor.set_word_wrap(false);
        let before = marks(&editor).1[1].0;
        // What is folded above it takes no room, and what is folded away is marked at the line that stays.
        editor.fold_lines(&[(20, 180)]);
        let after = marks(&editor).1;
        assert!(after[1].0.y < before.y, "{after:?}");
        assert!(is_in(&marks(&editor).0, after[0].0, 20.0), "{after:?}");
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
