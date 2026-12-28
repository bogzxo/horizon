# Horizon 2D typography source coverage

## Evidence and scope

This note maps the C# 2D text stack to `horizon-graphics` (`font.rs`, `emoji.rs`, `glyph_outline.rs`, `bitmap_font.rs`, `distance_field.rs`, `wrap_shape.rs`) and to the new regression sources in `crates/horizon-graphics/tests/typography_reference.rs`. **Partial** means code exists with the differences named. Nothing here was run: no test, application, GPU frame, benchmark or browser session executed, and the checks below say nothing about glyph appearance, throughput or the rest of the workspace.

### Checks

From `horizon/rust` with `%USERPROFILE%\.cargo\bin` first on PATH, after scoped `rustfmt --edition 2024 --config skip_children=true` of `font.rs`:

    cargo check -p horizon-graphics --lib --tests
    cargo check -p horizon-graphics --lib --tests --target wasm32-unknown-unknown

Both finished with no errors and no warnings in `font.rs` after the second pass (the native run shows one unrelated unused variable warning in `tests/effects_reference.rs`). The unit tests added to `font.rs` and the integration tests were type-checked, not executed, so none of their assertions has been seen to hold. The earlier `effects.rs` `gaussian` error no longer appears. No `cargo test`, including `--no-run`, was used in the second pass.

## C# to Rust

| C# source or input | Rust implementation | Status and remaining work |
| --- | --- | --- |
| `Rendering/2D/Text/BMFontImporter.cs`, `CharDefinition.cs` | `bitmap_font.rs` (`BitmapFont::parse_fnt`, `from_fnt_with_pages`, `layout_text`) | Partial. Rust reads a superset: `info`, `common`, several pages, kerning, quoted values. The C# importer reads only `char` lines and `common` lineHeight and base. Tests: `the_header_the_glyphs_and_the_kerning_are_read`, `a_bitmap_font_of_a_whole_alphabet_reads_and_becomes_a_distance_field`. Bitmap `.fnt` files still need their page loaded by the caller, the C# importer reads the picture itself. |
| `Rendering/2D/Text/DistanceFieldFont.cs` (BMFont path: `SignedField`, `Transform`, `Envelope`, `Halve`, 1024 limit) | `distance_field.rs` (`from_bitmap_font`, `signed_distance_field`, `halve_field`, `sample_*`) | Same algorithm, line for line: exact Euclidean transform, edge half a texel out, spread `lineHeight / 12` at least 2, halved over 1024 texels with the spread halved and restored. Tests check the encoded values and the dimensions of a whole font (576 by 128, spread 4). The TrueType path (`stbtt_GetCodepointSDF`, `FIELD_EM` 48, `SPREAD` 6, the on-disk `HFNT` cache) is not ported: Rust text from outlines goes through `Font` and the glyph atlas, `Font::hud_distance_field` builds a field from them. Not compared in depth. |
| `Drawing/UIFont.cs` metrics (`Resolve`, `AdvanceOf`, `Kerning`, `Baseline`) | `bitmap_font.rs::{resolve_glyph, fallback_advance_of}`, `distance_field.rs` | Brought level in this pass, see Changes. Markup (`[icon:]`, `$(name)`), `MeasureLine` bold advance, `IndexAtX` and the 256 entry quick tables are in the UI crate or not ported, they are not font file behaviour. |
| `Drawing/UIWrapShape.cs`, `Horizon.Tests/UI/WrapShapeTests.cs` | `wrap_shape.rs` (`WrapShape`, `across`, `across_y_up`, `WrapArea`, `available_spans`, `flow_text_bands`) | Matches. `across_y_up` is the C# function, `across` the same with y down. The three C# tests are ported with the same numbers (`the_shape_is_where...`, `the_margin_is_round...`, `a_box_is_all...`) and repeated for y down. `UIWrapShape.FromFile` and its last-picture cache are not ported, `WrapShape::from_image` takes a decoded image. |
| `Rendering/OpenTypeLigatures.cs` (`OpenTypeLigatureFeatures`, `ShapeCodeRuns`), `Horizon.Tests/UI/LigatureShaperTests.cs` | `font.rs`: `FontFeatures`, `Font::with_features`, `Font::layout_at_caret`, `TextLayout::ligature_at`, `ClusterMetrics::{ligature, joined}` | Different design on purpose. C# parses GSUB lookup types 4, 6 and 7 itself and returns runs of columns. Rust shapes with `rustybuzz`: a ligature is one glyph over several caret stops, split by the nominal widths of their characters. `FontFeatures` is `Calt`, `Liga` and `Dlig` plus kerning and free tags, and its default shapes exactly as before (no features are passed to the shaper). `FontFeatures::plain()` turns `liga`, `clig` and `calt` off, which is what the C# editor has until `Ligatures` is set. The caret rule is C#'s: a ligature is shaped apart while `start <= caret < end` (C# cases: caret at column 1 keeps both, columns 2 and 3 split `=>`, column 4 keeps it). It is a feature range of the shaper over those bytes only, so the rest of the line keeps its ligatures. Synthetic GSUB tables and `TerminalLigatures.ShapeRow` have no counterpart, the font is real. Only a ligature that is one glyph over several characters is split; a `calt` that swaps glyphs one for one keeps its stops already and is not undone at the caret. `rlig` cannot be switched off, as in C#. Whether Cascadia Mono as shipped joins any characters was not established: its GSUB lists `calt` and `rlig`, no `liga`. |
| `Drawing/UIFont.cs` fallback, `Rendering/2D/Text/SystemEmojiFont.cs`, `Horizon.Tests/Rendering/SystemEmojiFontTests.cs` | `font.rs` (`with_fallback`, `pick_face`, `missing_chars`, `face_of`), `emoji.rs` (`system_paths`, `system`, colour glyph raster) | Partial. The search list now has the C# Linux folders. Unit tests in `emoji.rs` check the order. Faces are chosen per grapheme, by the first face that covers every visible character, joiners and variation selectors not counted. Colour strikes (PNG in sbix and CBDT) and solid COLR layers are drawn; C# draws the Windows emoji font as white coverage. `emoji.rs` still reads face 0 of a collection, the engine owns that file; it should pass `Face::index` (see below). Whether a given machine has an emoji face is not tested. |
| `Rendering/2D/Text/GlyphAtlas.cs` | `font.rs` (`Atlas`, `atlas_stats`, `atlas_generation`) | Partial. Both key a glyph by font, glyph, quarter pixel size and pen phase, and both replace the oldest storage when full. Differences: Rust pen phases are thirds of a pixel (rasterized at three times the width and box filtered), C# quarters; Rust pages are 512 by 512 RGBA, up to 8, C# one 2048 grey texture grown from 512 with a separate subpixel atlas; Rust now hands text above 96 device pixels per em to a distance field like `LARGEST` (see below); Rust has no ClearType (`GlyphSmoothing`) path. Rust keeps retired pages alive for recorded draw lists and says so through `Font::atlas_generation`. Eviction, growth and upload cost are not measured. |
| `Drawing/CodeTextClusters.cs`, `Drawing/EmojiText.cs`, `UIRichText.*` | `font.rs` clusters, horizon-ui `rich_text.rs` | Clusters are whole graphemes in both. The UI crate owns what is drawn per cluster. Not compared here. |
| `Rendering/2D/Text/GlyphOutlines.cs` (`Hinted`, `.ttc` offset), `DisplayNormalization.cs`, `GlyphSmoothing.cs`, `HudTextLayer.cs`, `MacEmojiRasterizer.cs`, `Text2DComponent.cs` | `glyph_outline.rs`, `font.rs` | Hinting: C# fits the x height to whole pixel rows (`Hinted`, off on Retina). `glyph_outline.rs::glyph_coverage` does the same with `GlyphStyle::hint` for callers that ask for it. The shared atlas used by `draw_text` is unhinted (`fontdue`), a difference in letter weight at small sizes that was not measured. `.ttc`: C# takes the first font of a collection; Rust now has `Font::from_collection(bytes, index)` and `Font::collection_len`, with the index used for shaping and rasterizing alike. `DisplayNormalization.SingleNfc` exists because C# runs with invariant globalization and needs a platform normalizer (Windows `NormalizeString`, CoreFoundation, glib). The Rust shaper (`rustybuzz`) composes canonical sequences itself, in every target, so no platform code or `unicode-normalization` dependency is needed for shaping; the C# overlay path for a grapheme with no composed character has no counterpart. The HUD layer and the Mac emoji rasterizer were not compared. |

## Tests added

`crates/horizon-graphics/tests/typography_reference.rs` (CPU only, public API):

* wrap shapes: the C# cases for y up and y down, hole rows, empty pictures, polygon and circle rows, flowing text around an obstacle.
* BMFont: header, glyphs, kerning, baseline defaults, layout, wrap, the question mark and space fallbacks, pages, the font of the Blocks test skin and its distance field.
* distance fields: signed field values, halving, median, kerning layout, sampling, MSDF median.
* scalable text: clusters on whole characters for Latin, marks, Hebrew, Arabic, emoji sequences, flags, tabs and newlines; one stop per grapheme in a font with no glyph for it; ligature stops tile the glyph; alignment; wrapping and cutting; paragraph direction; fallback faces and missing characters; layout sharing; atlas counters.

`crates/horizon-graphics/src/emoji.rs` has two unit tests for the emoji font search list.

`crates/horizon-graphics/src/font.rs` (unit tests, because `FontFeatures` is not yet exported from `lib.rs`, see below): feature defaults and font identity, layouts cached per shape mode, one glyph and one stop per character under `plain()`, the caret split and the shared layout when the caret is clear of a ligature, drawn glyphs inside the boxes of their stops for bidirectional, wrapped, right to left and mixed fallback text (with and without a caret split), hit then caret agreement on both edges of every stop, disjoint visual selection spans as wide as their stops, the two caret places at a direction seam, grapheme boundaries and snapping, collection reading, and one quad per glyph for text above 96 device pixels. Most ligature tests state invariants that hold whether or not the font joins the characters.

## Changes made

* Bitmap and distance field fonts draw a character they have no glyph for as `?` when the font has one, and move the pen by its advance, as `UIFont.Resolve` does. Whitespace without a glyph is not drawn. Before, such characters were skipped.
* The advance of a character with no glyph is the space's, else the `n`'s, else half a line, as `UIFont`.
* `base` is clamped to the line height, as `UIFont.Baseline`. A missing base stays the line height (what `DistanceFieldFont.Base` gives C# before `UIFont` sees it).
* `Font::shape_run` joins units that shaping cut inside a grapheme. A face with no glyph for an emoji sequence or a letter with marks used to give a caret stop and a wrap point inside the character. For right to left runs the glyphs of the joined units are put in visual order.
* `emoji::system_paths` lists the Noto folders C# searches (`noto-emoji`, `noto-color-emoji`) and can be tested without files.
* `Font::cascadia_mono()` exposes the shipped Cascadia Mono, the code font C# uses, next to `Font::mono()` (Hack). It is additive. The 576 KB font is linked only into programs that call it.

Second pass:

* `FontFeatures`, `Font::with_features`, `Font::features`: a font variant that shares the faces and has its own layout cache and `Font::id`, so layouts, and anything keyed by the id, cannot mix shape modes. Asking for the features a font already has returns that font. `TextOptions` is unchanged.
* `Font::layout_at_caret` and the split ranges, which are part of the layout cache key and entry. A caret clear of every ligature returns the very same `Arc` as `layout_shared`.
* `TextLayout::{line_at_y, hit_on_line, x_at, is_boundary, snap_to_boundary, ligature_at}` and `ClusterMetrics::joined`. `hit` now calls `hit_on_line`.
* Bidirectional affinity: `caret_at(index, Upstream)` at the start of a stop that follows another is the far edge of the stop before it, and a click on that far edge returns `Upstream` when the next stop is not visually adjacent. Before, affinity only chose between lines. For text in one direction nothing moves.
* `Font::from_collection`, `Font::collection_len`, `Face::index` (private) used by the shaper and the rasterizer.
* Text above 96 device pixels per em is drawn through `Canvas::sdf_sprite` from a per glyph distance field made once at 48 pixels (spread 6, as `DistanceFieldFont`), kept in the shared atlas pages and reused for every larger size. This is the C# `LARGEST` hand-over. It also removes the limit that a glyph wider than a 512 pixel page was not drawn. Colour faces keep the picture path. Edges at very large sizes are as sharp as a 48 pixel field allows, rounded corners included, which is what C# does too. Not looked at on a screen.
* The feature range of `rustybuzz::Feature::new` ends one cluster early (it makes an exclusive end inclusive, then the shaper treats it as exclusive again), so the split builds `Feature` values directly.

None of these is a speed change. Nothing here was measured.

## Editor API

    pub struct FontFeatures { pub ligatures: bool, pub contextual: bool, pub discretionary: bool,
                              pub kerning: bool, pub custom: Vec<([u8; 4], u32)> }
    FontFeatures::{ligated() (= Default), plain(), joins_characters()}
    Font::{with_features(FontFeatures) -> Font, features() -> &FontFeatures,
           layout_at_caret(&str, px, &TextOptions, Option<usize>) -> Arc<TextLayout>,
           from_collection(bytes, index) -> Result<Font, &str>, collection_len(&[u8]) -> u32}
    TextLayout::{x_at(index, Affinity) -> f32, hit_on_line(line, x) -> Hit, line_at_y(y) -> usize,
                 is_boundary(index), snap_to_boundary(index, forward), ligature_at(index) -> Option<Range>}

An editor builds its font once, `Font::cascadia_mono().with_features(FontFeatures::plain())`, or `ligated()` when its Ligatures setting is on, and uses `layout_at_caret` for paint, measuring and hit testing alike, so the line it draws is the line it measures. The result of `with_features` has an empty layout cache, keep it.

## Residual gaps and shared dependencies

* `FontFeatures` is public in `font.rs` but `lib.rs` still has `pub use font::{...}` without it. Add `FontFeatures` there (`lib.rs` is not in this assignment) before other crates can name the type. The integration test file cannot use it until then, so its tests are unit tests in `font.rs`.
* `emoji.rs` parses face 0 of a collection. A system emoji font that is a `.ttc` (Apple Color Emoji is not, but some Noto installs are) needs the index passed through, in the engine's file.
* Cluster ranges inside a ligature are split by nominal widths, not by the font's own ligature caret table (`GDEF`).
* The pen phase and atlas differences above and ClearType are open. The atlas does not hint (see the table).
* `DistanceFieldFont::em_size` is the `.fnt` size, C# fixes `DEFAULT_EM` 96 for bitmap fonts. `scale_for_pixel_size` therefore differs for them. Kept, the Rust API asks for a pixel size.
* The TrueType distance field cache on disk (`HFNT`) and the HUD text layer were not compared. Nothing about glyph appearance, the new field path included, was looked at on a screen.
