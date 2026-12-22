//! UITextCheck.ScrolledStraight and NoneFurther on submitted compositor quads.
use super::*;
use horizon::ui::editor::WhitespaceMode;
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub(super) struct Probe {
    requested: Option<usize>,
    frames: [Vec<(u64, Rect)>; 2],
    line: f32,
    limit: f32,
    original: String,
}
impl Probe {
    pub(super) fn capture(&mut self, canvas: &Canvas, bounds: Rect) {
        let Some(slot) = self.requested.take() else {
            return;
        };
        self.frames[slot] = canvas
            .quad_geometry()
            .filter(|(_, r)| bounds.contains(r.center()))
            .collect();
    }
    fn compare(&self, bounds: Rect, scroll: bool) -> bool {
        if self.requested.is_some() || self.line <= 0. {
            return false;
        }
        // Only compare the portion visible in both frames. Use the same
        // document-space strip so duplicate glyph occurrences stay aligned.
        let inside = |r: Rect, offset: f32| {
            let p = r.center();
            !scroll
                || (p.x > bounds.x + 4.
                    && p.x < bounds.x + 400.
                    && p.y + offset > bounds.y + self.line * 4.
                    && p.y + offset < bounds.y + bounds.height - self.line * 3.
                    && r.width < 300.
                    && r.height <= self.line * 1.5)
        };
        let mut before: HashMap<u64, VecDeque<Rect>> = HashMap::new();
        for &(key, r) in &self.frames[0] {
            if inside(r, 0.) {
                before.entry(key).or_default().push_back(r);
            }
        }
        let mut matched = 0;
        let mut failed = 0;
        let mut worst = 0f32;
        let offset = if scroll { self.line } else { 0. };
        let mut first = None;
        for &(key, r) in &self.frames[1] {
            if !inside(r, offset) {
                continue;
            }
            // Scoped line/run keys disambiguate the editor and minimap. Any
            // identical unscoped occurrences are consumed once in paint order.
            let Some(old) = before.get_mut(&key).and_then(VecDeque::pop_front) else {
                continue;
            };
            matched += 1;
            let movement = r.min() - old.min();
            let error = if scroll {
                (movement + vec2(0., self.line)).abs().max_element()
            } else {
                movement.length()
            };
            worst = worst.max(error);
            if error > if scroll { 0.5 } else { self.limit } {
                failed += 1;
                first.get_or_insert((old, r));
            }
        }
        CheckLog::observe(format!(
            "geometry: scroll {scroll}, matched {matched}, failures {failed}, worst {worst:.3}, row {:.3}, edit limit {:.3}, first {first:?}",
            self.line, self.limit
        ));
        matched > 100 && failed == 0
    }
}
fn bounds(s: &Text) -> Option<Rect> {
    s.compositor.module(s.module)?.ui.bounds(s.editor)
}
fn schedule_pair(script: &mut Script<Text>, scroll: bool) {
    script.run(|s| {
        s.geometry.frames = Default::default();
        s.geometry.requested = Some(0);
    });
    script.wait();
    if scroll {
        script.run(|s| {
            let line = s.geometry.line;
            s.edit().set_scroll_pixels(line);
        });
    } else {
        script.press(Key::Backspace);
    }
    script.wait();
    script.wait();
    script.run(|s| s.geometry.requested = Some(1));
    script.wait();
}
pub(super) fn schedule(script: &mut Script<Text>) {
    script.run(|s| {
        let source = (0..120)
            .map(|i| {
                if i % 5 == 4 {
                    String::new()
                } else {
                    format!("{}x = {i};  ", " ".repeat(4 * (i % 4)))
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let e = s.edit();
        e.set_whitespace(WhitespaceMode::All);
        e.set_indent_guides(true);
        e.set_text(&source);
        e.document_mut().select(Pos::new(3, 2), Pos::new(8, 3));
        e.set_scroll_pixels(0.);
    });
    script.settle(0.3);
    script.run(|s| {
        let Some(b) = bounds(s) else {
            return;
        };
        let pos = |i| {
            s.editor()
                .position_screen_pos(b, &Font::ui(), Pos::new(i, 0))
        };
        if let (Some(a), Some(b)) = (pos(0), pos(1)) {
            s.geometry.line = b.y - a.y;
        }
    });
    script.check(
        "code: selection starts at the top of a scrollable document",
        |s| s.geometry.line > 0. && s.editor().scroll_pixels() == 0.,
    );
    schedule_pair(script, true);
    script.check(
        "code: every matching interior quad scrolls straight up by one line",
        |s| {
            bounds(s).is_some_and(|b| s.geometry.compare(b, true))
                && (s.editor().scroll_pixels() - s.geometry.line).abs() < 0.5
        },
    );
    script.run(|s| {
        let source = (0..40)
            .map(|i| {
                format!(
                    "{}let value{i} = other({i}, 2) + 3;",
                    " ".repeat(4 * (i % 3))
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let e = s.edit();
        e.set_minimap(true);
        e.set_text(&source);
        e.set_scroll_pixels(0.);
        e.document_mut().move_to(Pos::new(5, 27), false);
        s.geometry.original = source;
    });
    script.settle(0.3);
    script.type_text("sdf");
    script.settle(1.);
    for _ in 0..3 {
        script.chord(
            Modifiers {
                shift: true,
                ..Default::default()
            },
            Key::Left,
        );
    }
    script.settle(1.);
    script.run(|s| {
        let Some(b) = bounds(s) else {
            return;
        };
        let pos = |i| {
            s.editor()
                .position_screen_pos(b, &Font::ui(), Pos::new(5, i))
        };
        if let (Some(a), Some(b)) = (pos(27), pos(30)) {
            s.geometry.limit = b.x - a.x + 2.;
        }
    });
    script.check("code: three inserted characters are selected", |s| {
        s.geometry.limit > 2.
            && s.contents().lines().nth(5).and_then(|l| l.get(27..30)) == Some("sdf")
            && s.editor().caret_position() == Pos::new(5, 27)
    });
    schedule_pair(script, false);
    script.check(
        "code: deleting the selection moves no matching quad further than the removed text",
        |s| {
            bounds(s).is_some_and(|b| s.geometry.compare(b, false))
                && s.contents() == s.geometry.original
        },
    );
}
