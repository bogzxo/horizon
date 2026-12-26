use glam::Vec2;
use horizon_graphics::Font;
use horizon_ui::Widget;
use horizon_ui::rich_text::RichText;

fn measure(text: RichText, max_width: f32) -> Vec2 {
    let font = Font::default();
    text.measure(&font, Vec2::new(max_width, 10_000.0))
}

#[test]
fn bold_rich_text_is_wider_than_plain_and_keeps_line_height() {
    let plain = measure(RichText::from_markup("Gallery check"), f32::INFINITY);
    let bold = measure(RichText::from_markup("[b]Gallery check[/b]"), f32::INFINITY);

    assert!(
        bold.x > plain.x + 0.4,
        "bold should include synthetic-bold overhang: plain={} bold={}",
        plain.x,
        bold.x
    );
    assert!(
        (bold.y - plain.y).abs() < 0.01,
        "bold must not change line height: plain={} bold={}",
        plain.y,
        bold.y
    );
}

#[test]
fn italic_markup_does_not_change_measured_width() {
    let plain = measure(RichText::from_markup("Gallery check"), f32::INFINITY);
    let italic = measure(RichText::from_markup("[i]Gallery check[/i]"), f32::INFINITY);

    assert!(
        (italic.x - plain.x).abs() < 0.01,
        "italic is a draw transform only: plain={} italic={}",
        plain.x,
        italic.x
    );
    assert!(
        (italic.y - plain.y).abs() < 0.01,
        "italic must not change line height: plain={} italic={}",
        plain.y,
        italic.y
    );
}

#[test]
fn mixed_runs_measure_bold_segments_without_widening_plain_segments() {
    let plain = measure(RichText::from_markup("ABC"), f32::INFINITY);
    let mixed = measure(RichText::from_markup("A[b]B[/b]C"), f32::INFINITY);
    let bold_b = measure(RichText::from_markup("[b]B[/b]"), f32::INFINITY);
    let plain_b = measure(RichText::from_markup("B"), f32::INFINITY);

    let expected_delta = bold_b.x - plain_b.x;
    assert!(
        mixed.x > plain.x + 0.4,
        "mixed bold run should widen total width: plain={} mixed={}",
        plain.x,
        mixed.x
    );
    assert!(
        (mixed.x - (plain.x + expected_delta)).abs() < 0.75,
        "only the bold run should gain overhang: plain={} mixed={} delta={} expected_delta={}",
        plain.x,
        mixed.x,
        mixed.x - plain.x,
        expected_delta
    );
}

#[test]
fn bold_overhang_is_applied_once_per_contiguous_bold_sequence_not_per_word() {
    let plain = measure(RichText::from_markup("bold words here"), f32::INFINITY);
    let bold = measure(
        RichText::from_markup("[b]bold words here[/b]"),
        f32::INFINITY,
    );
    let delta = bold.x - plain.x;

    // UIFont advances each character, including both spaces. The offset
    // second pass still needs exactly one visual right-boundary overhang.
    let tail = delta - "bold words here".len() as f32 * 14.0 * 0.025;
    assert!(
        (tail - 0.55).abs() < 0.001,
        "bold overhang should be one boundary overhang (~0.55), got tail={} plain={} bold={}",
        tail,
        plain.x,
        bold.x
    );

    let mixed_plain = measure(RichText::from_markup("A bold words here Z"), f32::INFINITY);
    let mixed_bold = measure(
        RichText::from_markup("A [b]bold words here[/b] Z"),
        f32::INFINITY,
    );
    let mixed_delta = mixed_bold.x - mixed_plain.x;
    assert!(
        (mixed_delta - delta).abs() < 0.75,
        "adjacent plain spans must not absorb/drift bold overhang: mixed_delta={} delta={}",
        mixed_delta,
        delta
    );
}

#[test]
fn bold_width_affects_wrapping_like_paint_and_hit_geometry() {
    let plain_unbounded = measure(RichText::from_markup("word word"), f32::INFINITY);
    let bold_unbounded = measure(RichText::from_markup("[b]word word[/b]"), f32::INFINITY);
    assert!(bold_unbounded.x > plain_unbounded.x + 0.4);

    // Pick a width that fits plain but not bold (bold has +overhang per wrapped piece).
    let wrap_width = plain_unbounded.x + 0.2;
    let plain_wrapped = measure(RichText::from_markup("word word"), wrap_width);
    let bold_wrapped = measure(RichText::from_markup("[b]word word[/b]"), wrap_width);

    assert!(
        plain_wrapped.y < plain_unbounded.y * 1.5,
        "plain should still fit on one line: unbounded={:?} wrapped={:?} wrap_width={}",
        plain_unbounded,
        plain_wrapped,
        wrap_width
    );
    assert!(
        bold_wrapped.y > plain_wrapped.y + 0.1,
        "bold overhang must participate in wrapping: plain={:?} bold={:?} wrap_width={}",
        plain_wrapped,
        bold_wrapped,
        wrap_width
    );
}
