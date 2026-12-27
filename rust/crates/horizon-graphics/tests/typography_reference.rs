//! Regression tests for typography, ported from the behaviour of the C# 2D text stack: BMFont import, the
//! distance field font, `UIWrapShape` (`Horizon.Tests/UI/WrapShapeTests.cs`) and the ligature, grapheme and
//! fallback expectations of `Horizon.Tests/UI/LigatureShaperTests.cs`. Everything runs on the CPU: no device,
//! window or GPU is needed. The C# ligature tests parse a hand built GSUB table, here shaping is done by the
//! real fonts through `rustybuzz`, so these tests state what a caller can observe of it instead.
//!
//! See `docs/coverage/typography.md` for the C# references and what differs on purpose.

use glam::Vec2;
use horizon_graphics::{
    Affinity, BitmapFont, BitmapFontError, BitmapGlyph, DistanceFieldFont, FieldKind, Filter, Font,
    Image, Rect, SOLID, TextAlign, TextDirection, TextOptions, TextWrap, WrapArea, WrapShape,
    available_spans, flow_text_bands, halve_field, median, signed_distance_field,
};
use std::collections::HashMap;

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

// ---------------------------------------------------------------------------------------------
// Wrap shapes (C# WrapShapeTests)
// ---------------------------------------------------------------------------------------------

/// A 10 by 4 picture with something drawn in columns 6 to 8 of the top two rows and nothing below.
fn corner() -> WrapShape {
    let mut pixels = vec![0u8; 10 * 4 * 4];
    for y in 0..2 {
        for x in 6..=8 {
            pixels[(y * 10 + x) * 4 + 3] = 255;
        }
    }
    // A pixel too faint to count
    pixels[(3 * 10 + 1) * 4 + 3] = 10;
    WrapShape::from_rgba(&pixels, 10, 4, SOLID)
}

#[test]
fn the_shape_is_where_the_picture_has_something_and_not_where_it_is_see_through() {
    let shape = corner();
    assert_eq!(shape.rows(), 4);
    let (min, max) = (Vec2::new(100.0, 0.0), Vec2::new(200.0, 40.0));

    // The top half of the box is the top two rows, columns 6 to 8 are 160 to 190, to the pixel
    let (from, to) = shape.across_y_up(min, max, 25.0, 35.0, 0.0).expect("ink");
    assert!(near(from, 160.0) && near(to, 190.0), "{from} {to}");

    // The bottom half has nothing, the faint pixel included
    assert!(shape.across_y_up(min, max, 2.0, 15.0, 0.0).is_none());

    // Nor does anything outside of the box
    assert!(shape.across_y_up(min, max, 50.0, 60.0, 0.0).is_none());
}

#[test]
fn the_shape_reads_the_same_with_the_y_axis_down() {
    let shape = corner();
    let placed = Rect::new(100.0, 0.0, 100.0, 40.0);
    // The picture's top rows are at the top of the box, y 0 to 20
    let (from, to) = shape.across(placed, 5.0, 15.0, 0.0).expect("ink");
    assert!(near(from, 160.0) && near(to, 190.0), "{from} {to}");
    assert!(shape.across(placed, 25.0, 35.0, 0.0).is_none());
    assert!(shape.across(placed, 50.0, 60.0, 0.0).is_none());
}

#[test]
fn the_margin_is_round_all_of_it_level_with_the_shape_and_less_further_off() {
    let shape = WrapShape::box_shape();
    let (min, max) = (Vec2::new(100.0, 100.0), Vec2::new(200.0, 200.0));
    const MARGIN: f32 = 10.0;

    // Level with it, the whole margin either side
    let (from, to) = shape
        .across_y_up(min, max, 140.0, 160.0, MARGIN)
        .expect("level");
    assert!(near(from, 90.0) && near(to, 210.0), "{from} {to}");

    // Six over the top of it, eight of the margin out to the side (a three, four, five triangle of it)
    let (from, to) = shape
        .across_y_up(min, max, 206.0, 216.0, MARGIN)
        .expect("over");
    assert!(near(from, 92.0) && near(to, 208.0), "{from} {to}");

    // Further off than the margin, out of reach, and without one nothing over the top counts
    assert!(shape.across_y_up(min, max, 211.0, 220.0, MARGIN).is_none());
    assert!(shape.across_y_up(min, max, 206.0, 216.0, 0.0).is_none());
}

#[test]
fn the_margin_is_round_with_the_y_axis_down_too() {
    let shape = WrapShape::box_shape();
    let placed = Rect::new(100.0, 100.0, 100.0, 100.0);
    let (from, to) = shape.across(placed, 140.0, 160.0, 10.0).expect("level");
    assert!(near(from, 90.0) && near(to, 210.0));

    // Six above the box
    let (from, to) = shape.across(placed, 84.0, 94.0, 10.0).expect("over");
    assert!(near(from, 92.0) && near(to, 208.0), "{from} {to}");

    assert!(shape.across(placed, 78.0, 89.0, 10.0).is_none());
    assert!(shape.across(placed, 84.0, 94.0, 0.0).is_none());
}

#[test]
fn a_box_is_all_of_where_it_is_put() {
    let (from, to) = WrapShape::box_shape()
        .across_y_up(Vec2::new(3.0, 3.0), Vec2::new(7.0, 9.0), 4.0, 5.0, 0.0)
        .expect("box");
    assert_eq!((from, to), (3.0, 7.0));
}

#[test]
fn a_row_with_a_hole_in_the_middle_still_blocks_all_the_way_across() {
    // Opaque at both ends of a row, see-through in the middle: text does not go in between
    let mut pixels = vec![0u8; 10 * 4];
    pixels[3] = 255;
    pixels[9 * 4 + 3] = 255;
    let shape = WrapShape::from_rgba(&pixels, 10, 1, SOLID);
    assert_eq!(shape.row_span(0), Some((0.0, 1.0)));
}

#[test]
fn a_picture_that_is_too_short_or_has_no_size_has_no_shape() {
    assert!(WrapShape::from_rgba(&[0u8; 8], 10, 4, SOLID).is_empty());
    assert!(WrapShape::from_rgba(&[], 0, 0, SOLID).is_empty());
    assert!(
        WrapShape::from_rgba(&[], 0, 0, SOLID)
            .across(Rect::new(0.0, 0.0, 10.0, 10.0), 0.0, 5.0, 0.0)
            .is_none()
    );
}

#[test]
fn a_polygon_and_a_circle_are_rasterized_into_rows() {
    let square = [
        Vec2::new(0.0, 0.0),
        Vec2::new(10.0, 0.0),
        Vec2::new(10.0, 10.0),
        Vec2::new(0.0, 10.0),
    ];
    let shape = WrapShape::from_polygon(&square, Rect::new(0.0, 0.0, 10.0, 10.0), 5);
    assert_eq!(shape.rows(), 5);
    let (l, r) = shape.row_span(2).expect("row");
    assert!(near(l, 0.0) && near(r, 1.0));

    let circle = WrapShape::from_circle(8);
    let (top_l, top_r) = circle.row_span(0).expect("top");
    let (mid_l, mid_r) = circle.row_span(3).expect("middle");
    assert!(
        top_r - top_l < mid_r - mid_l,
        "a circle is narrower at the top"
    );
    assert!(near(mid_l + mid_r, 1.0), "and symmetric");
}

#[test]
fn text_flows_in_the_spans_an_obstacle_leaves() {
    let obstacle = WrapArea::new(
        WrapShape::box_shape(),
        Rect::new(40.0, 0.0, 20.0, 20.0),
        0.0,
    );
    let areas = [obstacle];

    // Beside it, two spans
    assert_eq!(
        available_spans(0.0, 100.0, 0.0, 10.0, &areas),
        vec![(0.0, 40.0), (60.0, 100.0)]
    );
    // Below it, the whole line
    assert_eq!(
        available_spans(0.0, 100.0, 30.0, 40.0, &areas),
        vec![(0.0, 100.0)]
    );
    assert!(available_spans(10.0, 10.0, 0.0, 10.0, &areas).is_empty());

    // Four lines of a box, the first two of them cut in two
    let bands = flow_text_bands(Rect::new(0.0, 0.0, 100.0, 40.0), 10.0, 5.0, &areas);
    assert_eq!(bands.len(), 6);
    assert!(near(bands[0].width, 40.0) && near(bands[1].x, 60.0));
    assert!(bands.iter().all(|b| b.bottom > b.top));
}

// ---------------------------------------------------------------------------------------------
// BMFont import and bitmap text layout (C# BMFontImporter, UIFont.Measure)
// ---------------------------------------------------------------------------------------------

const FNT: &str = "info face=\"Test\" size=16 bold=0 italic=0 charset=\"\" unicode=1 stretchH=100 smooth=0 aa=0 padding=1,2,3,4 spacing=1,1 outline=0
common lineHeight=20 base=16 scaleW=64 scaleH=64 pages=1 packed=0
page id=0 file=\"test.png\"
chars count=4
char id=32 x=0 y=0 width=0 height=0 xoffset=0 yoffset=0 xadvance=5 page=0 chnl=15
char id=63 x=40 y=0 width=6 height=10 xoffset=0 yoffset=4 xadvance=7 page=0 chnl=15
char id=65 x=0 y=0 width=8 height=10 xoffset=1 yoffset=3 xadvance=9 page=0 chnl=15
char id=66 x=10 y=0 width=8 height=10 xoffset=1 yoffset=3 xadvance=9 page=0 chnl=15
kerning first=65 second=66 amount=-2
";

fn bitmap() -> BitmapFont {
    BitmapFont::parse_fnt(FNT).expect("a font")
}

#[test]
fn the_header_the_glyphs_and_the_kerning_are_read() {
    let font = bitmap();
    assert_eq!(font.info.face, "Test");
    assert_eq!(font.info.size, 16.0);
    assert_eq!(font.info.padding, [1, 2, 3, 4]);
    assert_eq!(font.info.spacing, [1, 1]);
    assert_eq!((font.line_height, font.base), (20.0, 16.0));
    assert_eq!(font.glyphs.len(), 4);
    assert_eq!(font.page_files()[0].file, "test.png");
    let a = font.glyph('A').expect("A");
    assert_eq!(
        (a.x_advance, a.offset, a.size),
        (9.0, Vec2::new(1.0, 3.0), Vec2::new(8.0, 10.0))
    );
    assert_eq!(font.kerning_between('A', 'B'), -2.0);
    assert_eq!(font.kerning_between('B', 'A'), 0.0);
}

#[test]
fn a_font_with_no_glyphs_is_an_error_and_a_missing_baseline_is_the_line() {
    assert!(matches!(
        BitmapFont::parse_fnt("info face=\"x\" size=8\n"),
        Err(BitmapFontError::Empty)
    ));
    // No base: it is the foot of the line. A base below the line is taken up to it
    let none = BitmapFont::parse_fnt("common lineHeight=20\nchar id=65 x=0 y=0 width=1 height=1 xoffset=0 yoffset=0 xadvance=4\n")
        .expect("font");
    assert_eq!(none.base, 20.0);
    let low = BitmapFont::parse_fnt("common lineHeight=20 base=30\nchar id=65 x=0 y=0 width=1 height=1 xoffset=0 yoffset=0 xadvance=4\n")
        .expect("font");
    assert_eq!(low.base, 20.0);
}

#[test]
fn glyphs_are_placed_by_advance_offset_and_kerning() {
    let font = bitmap();
    let layout = font.layout_text("AB", 1.0, None);
    assert_eq!(layout.line_count, 1);
    assert_eq!(layout.glyphs.len(), 2);
    // A on the pen at 0 and its offset, B after A's advance less the kerning
    assert_eq!(layout.glyphs[0].dest, Rect::new(1.0, 3.0, 8.0, 10.0));
    assert_eq!(layout.glyphs[1].dest, Rect::new(8.0, 3.0, 8.0, 10.0));
    assert_eq!(layout.size, Vec2::new(16.0, 20.0));

    // Everything scales
    let doubled = font.layout_text("AB", 2.0, None);
    assert_eq!(doubled.size, Vec2::new(32.0, 40.0));
    assert_eq!(font.measure_text("AB", 2.0, None), doubled.size);
}

#[test]
fn a_letter_the_font_has_no_glyph_for_is_drawn_as_a_question_mark() {
    let font = bitmap();
    let layout = font.layout_text("Z", 1.0, None);
    assert_eq!(layout.glyphs.len(), 1);
    assert_eq!(layout.glyphs[0].ch, 'Z');
    assert_eq!(layout.glyphs[0].glyph.id, '?');
    assert_eq!(layout.size.x, 7.0, "and moves the pen as one");

    // Whitespace it has none for is not, it moves the pen by the space's advance
    let space = font.layout_text("\u{3000}", 1.0, None);
    assert!(space.glyphs.is_empty());
    assert_eq!(space.size.x, 5.0);
}

#[test]
fn a_font_with_no_space_uses_the_advance_of_an_n() {
    let font = BitmapFont::parse_fnt(
        "common lineHeight=20 base=16\nchar id=110 x=0 y=0 width=4 height=4 xoffset=0 yoffset=0 xadvance=6\n",
    )
    .expect("font");
    assert_eq!(font.layout_text("\u{3000}", 1.0, None).size.x, 6.0);

    // And with neither, half a line
    let neither = BitmapFont::parse_fnt(
        "common lineHeight=20 base=16\nchar id=65 x=0 y=0 width=4 height=4 xoffset=0 yoffset=0 xadvance=6\n",
    )
    .expect("font");
    assert_eq!(neither.layout_text("\u{3000}", 1.0, None).size.x, 10.0);
}

#[test]
fn lines_break_at_newlines_and_words_wrap_at_the_width() {
    let font = bitmap();
    let two = font.layout_text("A\nB", 1.0, None);
    assert_eq!(two.line_count, 2);
    assert_eq!(two.size.y, 40.0);
    assert_eq!(
        two.glyphs[1].dest.y, 23.0,
        "the second line is a line lower"
    );

    let wide = font.layout_text("AB AB", 1.0, Some(100.0));
    assert_eq!(wide.line_count, 1);
    let narrow = font.layout_text("AB AB", 1.0, Some(25.0));
    assert_eq!(narrow.line_count, 2);
    assert_eq!(narrow.size.y, 40.0);
    // The glyphs are A, B, the space and then the second line's A and B
    assert_eq!(narrow.glyphs[3].dest.y, 23.0);
    // The space the break was made at starts no line
    assert!(
        near(narrow.glyphs[3].dest.x, 1.0),
        "{}",
        narrow.glyphs[3].dest.x
    );
}

#[test]
fn nothing_or_nonsense_lays_out_to_nothing() {
    let font = bitmap();
    assert!(font.layout_text("", 1.0, None).glyphs.is_empty());
    assert!(font.layout_text("A", 0.0, None).glyphs.is_empty());
    assert!(font.layout_text("A", f32::NAN, None).glyphs.is_empty());
    assert_eq!(font.scale_for_pixel_size(32.0), 2.0);
}

#[test]
fn pages_are_loaded_through_the_callback_and_a_missing_one_is_named() {
    let page = Image::from_rgba(64, 64, vec![0u8; 64 * 64 * 4], Filter::Nearest).expect("page");
    let font = BitmapFont::from_fnt_with_pages(FNT, |file| {
        assert_eq!(file, "test.png");
        Ok::<Image, String>(page.clone())
    })
    .expect("font with its page");
    assert!(font.page_image(0).is_some());
    assert!(font.page_image(1).is_none());

    let failed = BitmapFont::from_fnt_with_pages(FNT, |_| Err::<Image, String>("gone".into()));
    assert!(matches!(
        failed,
        Err(BitmapFontError::MissingPage { page: 0, .. })
    ));
}

/// The number of a page comes from the file, and a damaged one mustn't ask for room for all pages before it
#[test]
fn a_page_with_a_huge_number_takes_no_more_room_than_another() {
    let mut font = BitmapFont::parse_fnt(
        "common lineHeight=20\npage id=4294967295 file=\"far.png\"\nchar id=65 x=0 y=0 width=1 height=1 xoffset=0 yoffset=0 xadvance=4 page=4294967295\n",
    )
    .expect("a font");
    assert!(font.page_image(u32::MAX).is_none());
    let page = Image::from_rgba(1, 1, vec![255; 4], Filter::Nearest).expect("a page");
    font.attach_page(u32::MAX, page);
    assert!(font.page_image(u32::MAX).is_some());
    assert!(font.page_image(0).is_none());
}

#[test]
fn a_bitmap_font_of_a_whole_alphabet_reads_and_becomes_a_distance_field() {
    let fnt = include_str!("../../../../Horizon.Testing/Assets/examples/fonts/blocks/blocks.fnt");
    let png = include_bytes!("../../../../Horizon.Testing/Assets/examples/fonts/blocks/blocks.png");
    let mut font = BitmapFont::parse_fnt(fnt).expect("blocks.fnt");
    assert_eq!(font.info.size, 48.0);
    assert_eq!((font.line_height, font.base), (64.0, 48.0));
    assert_eq!(font.glyphs.len(), 95, "the printable ASCII");
    assert!(!font.kerning.is_empty());
    assert_eq!(font.page_files()[0].file, "blocks.png");

    font.attach_page(0, Image::decode(png, Filter::Nearest).expect("the page"));
    let field = DistanceFieldFont::from_bitmap_font(&font, 0).expect("a field");
    assert_eq!(field.kind(), FieldKind::Sdf);

    // The atlas is 1152 wide, over 1024, so the field is halved and the spread with it, as in C#
    assert_eq!(field.atlas_dimensions(), (576, 128));
    assert_eq!(field.spread, 4.0);
    assert_eq!(field.em_size, 48);
    let texels = field.field_texels();
    assert_eq!(texels.len(), 576 * 128);
    assert!(texels.iter().any(|&t| t > 128), "ink");
    assert!(texels.iter().any(|&t| t < 128), "and air");

    // The same metrics lay the same text out the same, a glyph's size is not shrunk with the field
    let a = font.layout_text("Hello", 1.0, None);
    let b = field.layout_text("Hello", 1.0, None);
    assert_eq!(a.glyphs.len(), b.glyphs.len());
    assert!(near(a.size.x, b.size.x) && near(a.size.y, b.size.y));
    assert_eq!(field.scale_for_pixel_size(24.0), 0.5);
}

// ---------------------------------------------------------------------------------------------
// Distance fields (C# DistanceFieldFont)
// ---------------------------------------------------------------------------------------------

#[test]
fn the_signed_field_is_128_on_the_edge_up_inside_and_down_outside() {
    // One texel of ink in the middle of 7 by 7, a spread of 3
    let mut inside = vec![false; 49];
    inside[3 * 7 + 3] = true;
    let field = signed_distance_field(&inside, 7, 7, 3);
    // The edge is half a texel past the texels on it either way
    assert_eq!(field[3 * 7 + 3], 149);
    assert_eq!(field[2 * 7 + 3], 107);
    assert_eq!(field[0], 0, "out of the spread, nothing");

    // A field of the wrong size is nothing
    assert!(signed_distance_field(&[true; 3], 2, 2, 3).is_empty());
}

#[test]
fn halving_averages_four_texels_rounded() {
    let (w, h, small) = halve_field(&[1, 2, 10, 20, 3, 4, 30, 40], 4, 2);
    assert_eq!((w, h), (2, 1));
    assert_eq!(small, vec![3, 25]);

    // An odd size loses the last row and column
    let (w, h, small) = halve_field(&[0, 8, 100, 0, 8, 100, 50, 50, 50], 3, 3);
    assert_eq!((w, h, small.len()), (1, 1, 1));
    assert_eq!(small[0], 4);
    assert_eq!(halve_field(&[1, 2, 3], 2, 2), (0, 0, Vec::new()));
}

#[test]
fn the_median_is_the_middle_channel_whatever_the_order() {
    assert_eq!(median(0.2, 0.8, 0.5), 0.5);
    assert_eq!(median(0.8, 0.5, 0.2), 0.5);
    assert_eq!(median(0.5, 0.2, 0.8), 0.5);
    assert_eq!(median(1.0, 1.0, 0.0), 1.0);
}

fn glyph(id: char, advance: f32) -> BitmapGlyph {
    BitmapGlyph {
        id,
        position: Vec2::new(0.0, 0.0),
        texel_size: Vec2::new(4.0, 4.0),
        size: Vec2::new(8.0, 8.0),
        offset: Vec2::new(0.0, 2.0),
        x_advance: advance,
        ..BitmapGlyph::default()
    }
}

fn little_field(value: u8) -> DistanceFieldFont {
    let glyphs = HashMap::from([('A', glyph('A', 9.0)), ('?', glyph('?', 7.0))]);
    DistanceFieldFont::from_sdf_bytes(
        4,
        4,
        vec![value; 16],
        glyphs,
        HashMap::from([(('A', 'A'), -1.0)]),
        12.0,
        10.0,
        48,
        6.0,
    )
    .expect("a field")
}

#[test]
fn a_field_font_lays_out_with_kerning_and_a_question_mark_for_what_it_lacks() {
    let font = little_field(255);
    let layout = font.layout_text("AA", 1.0, None);
    // 9, then 9 less the 1 of kerning
    assert_eq!(layout.size.x, 17.0);
    let missing = font.layout_text("Q", 1.0, None);
    assert_eq!(missing.glyphs[0].glyph.id, '?');
    assert_eq!(missing.size.x, 7.0);
    assert_eq!(font.scale_for_pixel_size(24.0), 0.5);
    assert_eq!(font.kerning_between('A', 'A'), -1.0);
}

#[test]
fn a_field_that_is_not_the_size_it_says_is_refused() {
    let result = DistanceFieldFont::from_sdf_bytes(
        4,
        4,
        vec![0; 3],
        HashMap::new(),
        HashMap::new(),
        10.0,
        10.0,
        48,
        6.0,
    );
    assert!(result.is_err());
}

#[test]
fn coverage_is_full_inside_none_outside_and_follows_the_scale() {
    let inked = little_field(255);
    let air = little_field(0);
    assert!(inked.sample_distance(0.5, 0.5) > 0.99);
    assert!(air.sample_distance(0.5, 0.5) < 0.01);
    assert!(inked.sample_alpha(0.5, 0.5, 1.0) > 0.99);
    assert!(air.sample_alpha(0.5, 0.5, 1.0) < 0.01);
    // Outside the picture reads the nearest texel
    assert!(inked.sample_distance(-3.0, 9.0) > 0.99);

    let (fill, outline) = inked.sample_outline(0.5, 0.5, 1.0, 2.0);
    assert!(fill > 0.99 && outline > 0.99);
    let baked = inked.bake_alpha_image(1.0).expect("baked");
    assert_eq!((baked.width(), baked.height()), (4, 4));
}

#[test]
fn a_multi_channel_field_reads_the_median_of_its_channels() {
    let mut rgba = Vec::new();
    for _ in 0..4 {
        rgba.extend_from_slice(&[255, 255, 0, 255]);
    }
    let image = Image::from_rgba(2, 2, rgba, Filter::Linear).expect("image");
    let font = DistanceFieldFont::from_msdf_image(
        image,
        HashMap::from([('A', glyph('A', 9.0))]),
        HashMap::new(),
        12.0,
        10.0,
        48,
        6.0,
    );
    assert_eq!(font.kind(), FieldKind::Msdf);
    // The median of 1, 1 and 0
    assert!(font.sample_distance(0.5, 0.5) > 0.99);
}

// ---------------------------------------------------------------------------------------------
// Scalable text: graphemes, ligatures, wrapping, direction, fallback
// ---------------------------------------------------------------------------------------------

/// Every cluster is a range of whole characters, in order, never overlapping, and the boxes tile the line.
fn assert_clusters_are_sane(font: &Font, text: &str, px: f32) {
    let layout = font.layout(text, px);
    let mut end = 0;
    for cluster in &layout.clusters {
        assert!(text.is_char_boundary(cluster.range.start), "{text:?}");
        assert!(text.is_char_boundary(cluster.range.end), "{text:?}");
        assert!(cluster.range.start >= end, "overlap in {text:?}");
        assert!(
            cluster.range.end > cluster.range.start,
            "empty cluster in {text:?}"
        );
        assert!(cluster.width >= 0.0);
        end = cluster.range.end;
    }
}

#[test]
fn clusters_are_whole_characters_in_order_for_every_kind_of_text() {
    let fonts = [Font::inter(), Font::mono(), Font::ui()];
    for font in &fonts {
        for text in [
            "Hello, world",
            "fi ffi fl",
            "e\u{301}x",
            "\u{5e9}\u{5dc}\u{5d5}\u{5dd} abc",
            "\u{645}\u{631}\u{62d}\u{628}\u{627}",
            "a\u{1F600}b",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            "\u{1F1E9}\u{1F1EA}\u{1F1EB}\u{1F1F7}",
            "line one\nline two\n\nline four",
            "tab\tseparated",
            "\u{4e2d}\u{6587}\u{6587}\u{5b57}",
        ] {
            assert_clusters_are_sane(font, text, 16.0);
        }
    }
}

#[test]
fn a_base_letter_and_its_mark_are_one_caret_stop() {
    let font = Font::inter();
    let text = "e\u{301}x";
    let layout = font.layout(text, 20.0);
    assert_eq!(layout.clusters.len(), 2);
    assert_eq!(layout.clusters[0].range, 0..3);
    assert_eq!(layout.next_boundary(0), 3);
    assert_eq!(layout.prev_boundary(3), 0);
    // The byte after the e is inside the cluster, so the caret stays at its start
    assert_eq!(layout.caret(1).position.x, layout.caret(0).position.x);
    assert_eq!(layout.hit(Vec2::new(0.1, 1.0)).index, 0);
}

#[test]
fn an_emoji_sequence_is_one_caret_stop_even_in_a_font_with_no_glyph_for_it() {
    // The codicon font has none of these characters, each of them is shaped as its own missing glyph
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    for font in [Font::icons(), Font::inter()] {
        let layout = font.layout(family, 24.0);
        assert_eq!(layout.clusters.len(), 1, "one user perceived character");
        assert_eq!(layout.clusters[0].range, 0..family.len());
        assert_eq!(layout.next_boundary(0), family.len());
        assert_eq!(layout.prev_boundary(family.len()), 0);
    }
    // A flag is two regional indicators, a skin tone a modifier, a keycap a mark: each one stop
    let font = Font::inter();
    for text in [
        "\u{1F1E9}\u{1F1EA}",
        "\u{1F44D}\u{1F3FD}",
        "1\u{FE0F}\u{20E3}",
    ] {
        assert_eq!(font.layout(text, 20.0).clusters.len(), 1, "{text:?}");
    }
    // And the text round them is still one each
    assert_eq!(font.layout("a\u{1F1E9}\u{1F1EA}b", 20.0).clusters.len(), 3);
}

#[test]
fn the_characters_of_a_ligature_keep_a_caret_stop_each_and_tile_its_width() {
    // Cascadia Mono and Inter both have contextual alternates, Inter turns "->" into an arrow
    for (font, text) in [Font::cascadia_mono(), Font::inter()]
        .iter()
        .flat_map(|f| ["=>", "!==", "->", "<=", "ffi"].map(|t| (f, t)))
    {
        let layout = font.layout(text, 20.0);
        let characters = text.chars().count();
        assert_eq!(layout.clusters.len(), characters, "{text:?}");

        // The flag says the stops share a glyph, so it is on exactly where glyphs were joined
        let joined = layout.glyphs.len() < characters;
        if joined {
            assert!(layout.clusters.iter().any(|c| c.ligature), "{text:?}");
        } else {
            assert!(layout.clusters.iter().all(|c| !c.ligature), "{text:?}");
        }

        // Stops follow each other with no gap and the last ends where the line does
        let mut at = layout.clusters[0].x;
        for cluster in &layout.clusters {
            assert!((cluster.x - at).abs() < 0.01, "{text:?} {} {at}", cluster.x);
            at = cluster.x + cluster.width;
        }
        assert!(
            (at - layout.size.x).abs() < 0.5,
            "{text:?} {at} {}",
            layout.size.x
        );
    }
}

#[test]
fn a_caret_and_a_click_land_between_the_characters_of_a_ligature() {
    let layout = Font::cascadia_mono().layout("!==", 20.0);
    assert_eq!(layout.clusters.len(), 3);
    for i in 0..3 {
        let c = &layout.clusters[i];
        assert!((layout.caret(i).position.x - c.x).abs() < 0.01);
        // A click in the left half of a stop is before its character, in the right half after it
        let left = layout.hit(Vec2::new(c.x + c.width * 0.25, 1.0));
        let right = layout.hit(Vec2::new(c.x + c.width * 0.75, 1.0));
        assert_eq!(left.index, i);
        assert_eq!(right.index, i + 1);
    }
    // The selection of the middle character is the middle third of the glyph
    let rects = layout.selection_rects(1..2);
    assert_eq!(rects.len(), 1);
    assert!((rects[0].x - layout.clusters[1].x).abs() < 0.01);
    assert!((rects[0].width - layout.clusters[1].width).abs() < 0.01);
}

#[test]
fn the_same_width_in_a_monospace_font_whether_or_not_it_joins_the_characters() {
    let font = Font::cascadia_mono();
    let joined = font.measure("=>", 20.0).x;
    let apart = font.measure("=", 20.0).x + font.measure(">", 20.0).x;
    assert!((joined - apart).abs() < 0.5, "{joined} {apart}");
}

#[test]
fn layouts_are_shared_while_the_text_and_options_are_the_same() {
    let font = Font::inter();
    let options = TextOptions::default();
    let a = font.layout_shared("shared", 14.0, &options);
    let b = font.layout_shared("shared", 14.0, &options);
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    let c = font.layout_shared("shared", 15.0, &options);
    assert!(!std::sync::Arc::ptr_eq(&a, &c));
    let narrow = TextOptions {
        max_width: Some(20.0),
        ..options
    };
    assert!(!std::sync::Arc::ptr_eq(
        &a,
        &font.layout_shared("shared", 14.0, &narrow)
    ));
}

#[test]
fn nothing_or_a_nonsense_size_lays_out_to_nothing() {
    let font = Font::inter();
    assert_eq!(font.measure("", 16.0), Vec2::ZERO);
    assert!(font.layout("abc", 0.0).glyphs.is_empty());
    assert!(font.layout("abc", f32::NAN).glyphs.is_empty());
    assert!(font.layout("abc", -4.0).glyphs.is_empty());
}

#[test]
fn text_wraps_between_words_and_never_makes_a_line_wider_than_the_box() {
    let font = Font::inter();
    let text = "the quick brown fox jumps over the lazy dog";
    let lines = font.wrap(text, 16.0, 120.0);
    assert!(lines.len() >= 3, "{lines:?}");
    let mut end = 0;
    for range in &lines {
        assert!(range.start >= end, "lines go in order");
        end = range.end;
        let line = &text[range.clone()];
        assert_eq!(
            line,
            line.trim_end(),
            "no space is left at the end of a line"
        );
        assert!(font.measure(line, 16.0).x <= 120.5, "{line:?}");
    }
    // Every word is in one of them, whole
    let joined: Vec<&str> = lines
        .iter()
        .flat_map(|r| text[r.clone()].split(' '))
        .collect();
    assert_eq!(joined.join(" "), text);
}

#[test]
fn a_word_wider_than_the_box_is_cut_where_it_runs_out() {
    let font = Font::inter();
    let word = "supercalifragilisticexpialidocious";
    let lines = font.wrap(word, 16.0, 60.0);
    assert!(lines.len() >= 2);
    assert_eq!(lines.first().map(|r| r.start), Some(0));
    assert_eq!(lines.last().map(|r| r.end), Some(word.len()));
    for range in &lines {
        // Kerning across the cut is lost when a part is measured alone, a pixel at most
        assert!(font.measure(&word[range.clone()], 16.0).x <= 62.0);
    }
}

#[test]
fn wrapping_off_keeps_one_line_and_anywhere_breaks_between_any_clusters() {
    let font = Font::inter();
    let none = TextOptions {
        max_width: Some(10.0),
        wrap: TextWrap::None,
        ..TextOptions::default()
    };
    assert_eq!(
        font.layout_with("one two three", 16.0, &none).lines.len(),
        1
    );

    let anywhere = TextOptions {
        max_width: Some(30.0),
        wrap: TextWrap::Anywhere,
        ..TextOptions::default()
    };
    let layout = font.layout_with("abcdefghijklmnop", 16.0, &anywhere);
    assert!(layout.lines.len() >= 3);
    for line in &layout.lines {
        assert!(line.width <= 30.5, "{}", line.width);
    }
}

#[test]
fn a_newline_starts_a_line_and_the_caret_follows_it() {
    let layout = Font::inter().layout("a\nb", 16.0);
    assert_eq!(layout.lines.len(), 2);
    assert_eq!(layout.line_of(2, Affinity::Downstream), 1);
    assert!(layout.caret(2).position.y > layout.caret(0).position.y);
    assert_eq!(layout.caret(2).line, 1);
}

#[test]
fn lines_are_aligned_in_the_box_they_are_given() {
    let font = Font::inter();
    for (align, expected) in [
        (TextAlign::Start, 0.0),
        (TextAlign::Center, 0.5),
        (TextAlign::End, 1.0),
    ] {
        let options = TextOptions {
            max_width: Some(200.0),
            align,
            ..TextOptions::default()
        };
        let layout = font.layout_with("Hi", 16.0, &options);
        let line = &layout.lines[0];
        let wanted = (200.0 - line.width) * expected;
        assert!(
            (line.x - wanted).abs() < 0.5,
            "{align:?}: {} {wanted}",
            line.x
        );
    }
}

#[test]
fn the_paragraph_direction_is_the_first_strong_character_unless_it_is_given() {
    let font = Font::ui();
    assert!(!font.layout("abc \u{5e9}\u{5dc}\u{5d5}\u{5dd}", 16.0).rtl);
    assert!(font.layout("\u{5e9}\u{5dc}\u{5d5}\u{5dd} abc", 16.0).rtl);
    let forced = TextOptions {
        direction: TextDirection::Rtl,
        ..TextOptions::default()
    };
    assert!(font.layout_with("abc", 16.0, &forced).rtl);
    let ltr = TextOptions {
        direction: TextDirection::Ltr,
        ..TextOptions::default()
    };
    assert!(
        !font
            .layout_with("\u{5e9}\u{5dc}\u{5d5}\u{5dd}", 16.0, &ltr)
            .rtl
    );
}

#[test]
fn right_to_left_text_runs_from_the_right_edge() {
    let layout = Font::ui().layout("\u{5e9}\u{5dc}\u{5d5}\u{5dd}", 20.0);
    assert!(layout.rtl && layout.lines[0].rtl);
    assert!(layout.clusters.len() >= 2);
    // The first letter read is the rightmost
    let first = &layout.clusters[0];
    let last = layout.clusters.last().expect("clusters");
    assert!(first.rtl);
    assert!(first.x >= last.x, "{} {}", first.x, last.x);
    // The caret before the first letter is at its right side, the line's start
    let start = layout.caret(0).position.x;
    assert!((start - (first.x + first.width)).abs() < 0.01);
}

#[test]
fn a_character_the_font_lacks_comes_from_the_next_face_that_has_it() {
    let icons = Font::icons();
    // The first Codicon, "add"
    let codicon = '\u{ea60}';
    assert!(icons.has_glyph(codicon));
    assert!(!Font::inter().has_glyph(codicon));

    let chain = Font::inter().with_fallback(&icons);
    assert_eq!(chain.face_count(), 2);
    assert_eq!(chain.face_of('a'), Some(0));
    assert_eq!(chain.face_of(codicon), Some(1));
    assert!(chain.missing_chars("a\u{ea60}").is_empty());

    let layout = chain.layout("a\u{ea60}b", 16.0);
    let fonts: Vec<u16> = layout.glyphs.iter().map(|g| g.font).collect();
    assert_eq!(fonts, vec![0, 1, 0]);

    // The same chain asked twice is the same set of faces, not a longer one
    assert_eq!(chain.with_fallback(&icons).face_count(), 2);
}

#[test]
fn what_no_face_has_is_reported_once_and_joiners_are_not_missing() {
    let font = Font::inter();
    // The shipped Inter has a glyph for U+E000 (glyph 1863) but none for U+E001 or U+E05F, which
    // its cmap skips, so those two are what no face has. Each is reported once, in first-seen order.
    assert!(font.has_glyph('\u{e000}'));
    let missing = font.missing_chars("a\u{e000}\u{e001}\u{e001}\u{e05f}\u{200d}\u{fe0f}");
    assert_eq!(missing, vec!['\u{e001}', '\u{e05f}']);
    assert!(font.missing_chars("plain text").is_empty());
}

#[test]
fn a_base_letter_and_its_marks_stay_in_one_face() {
    // The mark is in Inter, the Codicon face is later in the chain and must not take the letter
    let chain = Font::inter().with_fallback(&Font::icons());
    let layout = chain.layout("e\u{301}", 20.0);
    assert!(layout.glyphs.iter().all(|g| g.font == 0));
}

#[test]
fn the_glyph_atlas_reports_what_it_holds_and_its_generation_only_goes_up() {
    let before = Font::atlas_generation();
    let stats = Font::atlas_stats();
    assert!(stats.pages <= stats.max_pages);
    assert!(Font::atlas_generation() >= before);
}

#[test]
fn a_tab_reaches_to_the_next_stop() {
    let font = Font::mono();
    // Every letter is as wide as a space, which alone has no width, as the end of a line leaves its spaces out.
    let space = font.measure("b", 16.0).x;
    // Four spaces by default. What stands before a tab only counts as far as the stop.
    for (text, cells) in [("\tb", 5.0), ("a\tb", 5.0), ("abc\tb", 5.0), ("abcd\tb", 9.0), ("a\tb\tc", 9.0), ("a\t\tb", 9.0)] {
        let width = font.measure(text, 16.0).x;
        assert!((width - cells * space).abs() < 0.05, "{text:?} is {width} wide and not {cells} times {space}");
    }
    // Far to the right the stops are still where they were, for the width of the line and for what stands there.
    let long = format!("{}|", "abcdefg\t".repeat(4000));
    let layout = font.layout(&long, 16.0);
    let (width, last) = (font.measure(&long, 16.0).x, layout.glyphs.last().unwrap().baseline.x);
    assert!((width - 32_001.0 * space).abs() < 1.0 && (last - 32_000.0 * space).abs() < 1.0, "{width}, the last letter at {last}");
    let tabbed = font.measure("a\tb", 16.0).x;
    let none = TextOptions {
        tab_width: 0.0,
        ..TextOptions::default()
    };
    let squeezed = font.layout_with("a\tb", 16.0, &none).size.x;
    assert!(squeezed < tabbed);
}
