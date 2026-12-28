//! Integration tests for shared glyph atlas lifetime, face/cache identity,
//! eviction recovery, and CPU pixel revision semantics.
//!
//! Covers the shared font ownership expectations corresponding to
//! `Horizon.Testing/Checks/UITextCheck.cs` (`SleepAndWake`, lines 85-100, 207-208)
//! without requiring a live GPU or browser.

use glam::{Affine2, Vec2};
use horizon_graphics::{Canvas, Color, Filter, Font, FontFeatures, Image, TextOptions};
use std::sync::{Mutex, MutexGuard};

const INTER_BYTES: &[u8] = include_bytes!("../../../../Horizon/Assets/fonts/inter/inter.ttf");
const CODICON_SAVE: char = '\u{eb4b}';

/// Keep assertions that observe the process-wide glyph atlas deterministic when
/// `cargo test` runs tests in this binary concurrently.
fn lock_atlas_test() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn image_lines(snapshot: &[String]) -> Vec<&str> {
    snapshot
        .iter()
        .filter(|line| line.starts_with("image "))
        .map(String::as_str)
        .collect()
}

fn quad_uvs(snapshot: &[String]) -> Vec<&str> {
    snapshot
        .iter()
        .filter(|line| line.starts_with("quads "))
        .map(String::as_str)
        .collect()
}

#[test]
fn singletons_survive_dropped_holders_and_keep_identity_and_metrics() {
    let _guard = lock_atlas_test();
    let mono_a = Font::mono();
    let icons_a = Font::icons();
    let inter_a = Font::inter();
    let mono_id = mono_a.id();
    let icons_id = icons_a.id();
    let inter_id = inter_a.id();
    let expected = mono_a.measure("Shared", 61.);
    let icon = if icons_a.has_glyph(CODICON_SAVE) {
        CODICON_SAVE
    } else {
        'A'
    };
    let icon_str = icon.to_string();
    let icon_expected = icons_a.measure(&icon_str, 61.);
    assert!(expected.min_element() > 0.);
    assert!(icon_expected.min_element() > 0.);

    let mut first = Canvas::new();
    first.text(&mono_a, "Shared", Vec2::new(50., 778.), 61., Color::WHITE);
    first.text(&icons_a, &icon_str, Vec2::new(320., 778.), 61., Color::WHITE);
    let first_len = first.len();
    assert!(first_len >= 7);

    // Simulate a compositor or module releasing every handle it held.
    drop(mono_a);
    drop(icons_a);
    drop(inter_a);

    let mono_b = Font::mono();
    let icons_b = Font::icons();
    let inter_b = Font::inter();
    assert_eq!(mono_b.id(), mono_id);
    assert_eq!(icons_b.id(), icons_id);
    assert_eq!(inter_b.id(), inter_id);
    assert_eq!(mono_b.measure("Shared", 61.), expected);
    assert_eq!(icons_b.measure(&icon_str, 61.), icon_expected);

    let mut second = Canvas::new();
    second.text(&mono_b, "Shared", Vec2::new(450., 778.), 61., Color::WHITE);
    second.text(&icons_b, &icon_str, Vec2::new(720., 778.), 61., Color::WHITE);
    assert_eq!(second.len(), first_len);

    // Both draws should reference valid atlas pages and keep the first canvas intact.
    let snaps = Canvas::render_snapshots([&first, &second]);
    assert!(!image_lines(&snaps[0]).is_empty());
    assert!(!image_lines(&snaps[1]).is_empty());
    assert_eq!(quad_uvs(&snaps[0]).len(), first_len);
    assert_eq!(quad_uvs(&snaps[1]).len(), first_len);
}

#[test]
fn feature_variants_have_distinct_font_ids_but_share_atlas_face_slots() {
    let _guard = lock_atlas_test();
    let ligated = Font::inter();
    let plain = ligated.with_features(FontFeatures::plain());
    assert_ne!(ligated.id(), plain.id());
    assert_eq!(ligated.face_count(), plain.face_count());

    let mut warm = Canvas::new();
    warm.text(&ligated, "Q", Vec2::ZERO, 24., Color::WHITE);
    let before_glyphs = Font::atlas_stats().glyphs;

    let mut from_plain = Canvas::new();
    from_plain.text(&plain, "Q", Vec2::ZERO, 24., Color::WHITE);
    let after_glyphs = Font::atlas_stats().glyphs;

    let expected_quads = if cfg!(target_os = "windows") { 2 } else { 1 };
    assert_eq!(warm.len(), expected_quads);
    assert_eq!(from_plain.len(), expected_quads);
    assert_eq!(
        after_glyphs, before_glyphs,
        "feature variants share Arc<Face> ids and must reuse cached glyph slots"
    );

    let snaps = Canvas::render_snapshots([&warm, &from_plain]);
    assert_eq!(image_lines(&snaps[0]), image_lines(&snaps[1]));
    let keys_a: Vec<u64> = warm.quad_geometry().map(|(k, _)| k).collect();
    let keys_b: Vec<u64> = from_plain.quad_geometry().map(|(k, _)| k).collect();
    assert_eq!(keys_a, keys_b);
}

#[test]
fn distinct_loaded_faces_do_not_collide_in_atlas_cache() {
    let _guard = lock_atlas_test();
    let face_a = Font::from_bytes(INTER_BYTES).expect("first Inter face");
    let face_b = Font::from_bytes(INTER_BYTES).expect("second Inter face");
    assert_ne!(face_a.id(), face_b.id());

    let gen_before = Font::atlas_generation();
    let mut canvas_a = Canvas::new();
    canvas_a.text(&face_a, "W", Vec2::ZERO, 22., Color::WHITE);
    let glyphs_after_a = Font::atlas_stats().glyphs;

    let mut canvas_b = Canvas::new();
    canvas_b.text(&face_b, "W", Vec2::ZERO, 22., Color::WHITE);
    let glyphs_after_b = Font::atlas_stats().glyphs;

    let expected_quads = if cfg!(target_os = "windows") { 2 } else { 1 };
    assert_eq!(canvas_a.len(), expected_quads);
    assert_eq!(canvas_b.len(), expected_quads);
    if Font::atlas_generation() == gen_before {
        assert_eq!(
            glyphs_after_b,
            glyphs_after_a + 1,
            "separate Font::from_bytes faces must allocate distinct GlyphKey entries"
        );
    }
}

/// How many quads one letter of this size is on this computer: one where it is smoothed in grays, two where ClearType
/// erases behind it and then inks it.
fn quads_per_letter(font: &Font, px: f32) -> usize {
    let mut canvas = Canvas::new();
    canvas.text(font, "M", Vec2::ZERO, px, Color::WHITE);
    let quads = canvas.len();
    assert!(quads == 1 || quads == 2, "one letter became {quads} quads");
    quads
}

#[test]
fn bitmap_and_distance_field_paths_do_not_collide_in_atlas_cache() {
    let _guard = lock_atlas_test();
    let font = Font::from_bytes(INTER_BYTES).expect("fresh Inter face");
    let opts = TextOptions::default();

    let gen_before = Font::atlas_generation();
    // Bitmap path: px * density <= LARGEST_BITMAP (96.0).
    let bitmap_layout = font.layout_shared("M", 61., &opts);
    let mut bitmap_canvas = Canvas::new();
    bitmap_canvas.draw_text(&font, &bitmap_layout, Vec2::ZERO, 61., 1., Color::WHITE);
    let after_bitmap = Font::atlas_stats().glyphs;

    // Distance-field path: px * density > LARGEST_BITMAP (96.0), uses size=0, phase=0.
    let field_layout = font.layout_shared("M", 120., &opts);
    let mut field_canvas = Canvas::new();
    field_canvas.draw_text(&font, &field_layout, Vec2::ZERO, 120., 1., Color::WHITE);
    let after_field = Font::atlas_stats().glyphs;

    assert_eq!(bitmap_canvas.len(), quads_per_letter(&font, 61.));
    assert_eq!(field_canvas.len(), 1);
    if Font::atlas_generation() == gen_before {
        assert_eq!(
            after_field,
            after_bitmap + 1,
            "SDF field glyph (size=0) must not collide with bitmap glyph (size>=1)"
        );
    }

    let bitmap_keys: Vec<u64> = bitmap_canvas.quad_geometry().map(|(k, _)| k).collect();
    let field_keys: Vec<u64> = field_canvas.quad_geometry().map(|(k, _)| k).collect();
    assert_ne!(bitmap_keys, field_keys);
}

#[test]
fn transformed_append_preserves_glyph_quads_and_scaled_bounds() {
    let _guard = lock_atlas_test();
    let mono = Font::mono();
    let scale = Vec2::new(1280. / 1600., 800. / 900.);

    let mut probe = Canvas::new();
    probe.transformed(Affine2::from_scale(scale), |atlas| {
        atlas.text(&mono, "Shared", Vec2::new(50., 778.), 61., Color::WHITE);
    });

    let mut root = Canvas::new();
    root.append(&probe);
    assert_eq!(root.len(), probe.len());
    assert!(root.len() >= 6);

    for (_, rect) in root.quad_geometry() {
        assert!(rect.x >= 30. && rect.x <= 400., "unexpected x {}", rect.x);
        assert!(
            rect.y >= 680. && rect.y <= 780.,
            "scaled text should land inside 1280x800 design-mapped band, got y={}",
            rect.y
        );
    }

    let snaps = Canvas::render_snapshots([&probe, &root]);
    assert_eq!(image_lines(&snaps[0]), image_lines(&snaps[1]));
}

#[test]
fn atlas_eviction_keeps_held_canvas_pixels_and_reacquires_on_fresh_page() {
    let _guard = lock_atlas_test();
    let baseline = Font::from_bytes(INTER_BYTES).expect("baseline face");
    let mut held = Canvas::new();
    held.text(&baseline, "Keep Changes", Vec2::new(10., 10.), 61., Color::WHITE);
    let held_len = held.len();
    assert_eq!(held_len, 4 * quads_per_letter(&baseline, 61.));
    let held_before = Canvas::render_snapshots([&held]);
    let held_quads_before = quad_uvs(&held_before[0]);
    assert!(!image_lines(&held_before[0]).is_empty());

    let gen_before = Font::atlas_generation();
    // Fill bounded 512x512 pages (MAX_PAGES = 8) using fresh faces until the held page is retired (at least one
    // eviction occurs). The sizes stay at or below 72 px, so the glyphs are smoothed the way "Keep" is and go to
    // pages of the same kind: with ClearType those are other pages than the ones of larger glyphs.
    // Before retirement, new glyphs may still pack into free space on the same page; once
    // retired, the old page Image must stay byte-for-byte immutable while reacquisition
    // draws onto a distinct fresh Image.
    let chars: Vec<char> = ('A'..='Z').chain('a'..='z').chain('0'..='9').collect();
    let mut churn = Canvas::new();
    for round in 0..48 {
        if Font::atlas_generation() > gen_before {
            break;
        }
        let face = Font::from_bytes(INTER_BYTES).expect("churn face");
        let px = 64. + (round % 5) as f32 * 2.; // 64..=72
        let text: String = chars.iter().collect();
        churn.clear();
        churn.text(&face, &text, Vec2::ZERO, px, Color::WHITE);
    }

    let stats = Font::atlas_stats();
    assert!(
        stats.evictions > gen_before,
        "expected bounded atlas churn to trigger page eviction (before={gen_before}, after={})",
        stats.evictions
    );
    assert!(stats.pages <= stats.max_pages);

    // Snapshot the retired page right after eviction.
    let held_after_evict = Canvas::render_snapshots([&held]);
    let retired_images = image_lines(&held_after_evict[0]);
    assert!(!retired_images.is_empty());
    assert_eq!(quad_uvs(&held_after_evict[0]), held_quads_before);

    // Do more churn and reacquire the same text after eviction.
    let extra_face = Font::from_bytes(INTER_BYTES).expect("post-eviction churn face");
    let extra_text: String = chars.iter().collect();
    churn.clear();
    churn.text(&extra_face, &extra_text, Vec2::ZERO, 88., Color::WHITE);
    drop(churn);

    let mut reacquired = Canvas::new();
    reacquired.text(&baseline, "Keep Changes", Vec2::new(10., 10.), 61., Color::WHITE);
    assert_eq!(reacquired.len(), held_len);

    // The retired page held by `held` must remain byte-for-byte unchanged even after
    // further churn and reacquisition.
    let held_after_reacquire = Canvas::render_snapshots([&held]);
    assert_eq!(image_lines(&held_after_reacquire[0]), retired_images);
    assert_eq!(quad_uvs(&held_after_reacquire[0]), held_quads_before);

    // Appending both into one canvas proves reacquisition uses a distinct atlas page Image
    // when the original page was evicted (2 distinct image entries in the snapshot).
    let mut combined = Canvas::new();
    combined.append(&held);
    combined.append(&reacquired);
    let combined_snap = Canvas::render_snapshots([&combined]);
    assert_eq!(
        image_lines(&combined_snap[0]).len(),
        2,
        "reacquired glyphs after eviction must live on a fresh Image handle distinct from the retired page"
    );
}

#[test]
fn image_revision_tracks_updates_beyond_history_window_and_rejects_oob() {
    let img = Image::from_rgba(8, 8, vec![0u8; 8 * 8 * 4], Filter::Linear).expect("8x8 image");
    let clone = img.clone();
    assert_eq!(img.revision(), 1);

    // Single update increments revision once and shares pixels with clones.
    img.update(0, 0, 1, 1, &[10, 20, 30, 255]).unwrap();
    assert_eq!(clone.revision(), 2);
    assert_eq!(&clone.rgba()[..4], &[10, 20, 30, 255]);

    // Out-of-bounds update must fail without advancing revision.
    assert!(img.update(8, 0, 1, 1, &[1, 2, 3, 4]).is_err());
    assert_eq!(img.revision(), 2);

    // Exceed the renderer's 32-update dirty-region history window (image.rs HISTORY = 32)
    // and verify every written texel remains visible on CPU for full-upload recovery.
    for step in 0u8..40 {
        let x = (step % 8) as u32;
        let y = ((step / 8) % 8) as u32;
        img.update(x, y, 1, 1, &[step, step.wrapping_mul(3), 255 - step, 255])
            .unwrap();
    }
    assert_eq!(clone.revision(), 42);
    let pixels = clone.rgba();
    for step in 0u8..40 {
        let x = (step % 8) as usize;
        let y = ((step / 8) % 8) as usize;
        let i = (y * 8 + x) * 4;
        assert_eq!(
            &pixels[i..i + 4],
            &[step, step.wrapping_mul(3), 255 - step, 255]
        );
    }
}
