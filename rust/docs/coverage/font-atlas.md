# Shared Glyph Atlas & `check-ui-text` Investigation

Scope: urgent WebGPU gallery `check-ui-text` failures from Edge seed `24301` (`1675 passed / 1677 executed, 2 failed, 3 skipped`; `check-ui-text`: `49 total, 47 passed, 2 failed, 0 skipped, 4.88 s`), evidence at `C:\Users\bogdan\AppData\Local\HorizonWebPhase1\evidence-20261220\scenes1\checks-report.json`.

No production edits were made to `crates/horizon-graphics/src/font.rs` because tracing the full ownership, caching, revision, upload, and eviction path confirmed **no font/atlas production defect** behind either failure. Both failures were independently confirmed fixed in browser retests reported by coordination (`49/49` at both `1280x800` and `1600x900`).

## Findings for the Two Failing Assertions

### 1. `shared: held and reacquired glyphs survive atlas submission`
- **Edge seed `24301` observation**: `retained Hack, Codicon and reacquired face ink: [0, 0, 0, 0]`.
- **Root cause**: Viewport / coordinate-space mismatch in `examples/gallery2d/checks/ui_text.rs` (owned by browser owner), **not** in `font.rs`, `image.rs`, or `renderer.rs`.
  - During the seed `24301` run on a `1280x800` viewport, `AtlasProbe::new` drew unscaled design coordinates (`y=760..870`, text at `y=778`, `px=61`) while readback scaled `770..865` by `shot.height / 900` (`684..768`), scanning empty background above the text.
  - Current `examples/gallery2d/checks/ui_text.rs:45-79` wraps the probe drawing inside `canvas.transformed(glam::Affine2::from_scale(vec2(viewport.width / 1600., viewport.height / 900.)), |atlas| { ... })`, matching the readback scaling at lines `233-234`.
- **Browser retest confirmation (coordination)**: `49/49` passed at both `1280x800` (ink `[1809, 670, 1809, 670]`) and `1600x900` (ink `[2639, 1018, 2639, 1018]`). Only a raw Edge warning remained.

### 2. `tags: bold is wider than plain and as tall`
- **Edge seed `24301` observation**: `bold Vec2(61.130077, 20.327345) plain Vec2(60.58008, 20.327345)` (delta `0.549997 px`).
- **Root cause**: UI synthetic bold advance in `crates/horizon-ui/src/rich_text.rs` (owned by UI owner), **not** in `crates/horizon-graphics/src/font.rs`.
  - Just like C# (where `UIFont.cs:91, 94, 486, 498` adds `BoldAdvance * scale` per character with `BOLD_GROWTH = 0.2f`), `font.rs` has no synthetic bold mode.
  - The seed `24301` delta matches `BOLD_OVERHANG_PX: f32 = 0.55` (`rich_text.rs:22`) alone, failing `ui_text.rs:404` (`bold.x > plain.x + 1. && near(bold.y, plain.y, 1.)`, matching `UITextCheck.cs:181-182`).
  - Current `crates/horizon-ui/src/rich_text.rs:27-68` contains `styled_layout`, applying `extra = px * (6.0 / 48.0 * 0.2)` per shaped stop while preserving base/mark grouping and avoiding mutation of the shared font layout cache.
- **Browser retest confirmation (coordination)**: `49/49` passed with `bold 64.63008`, `plain 60.58008`, heights `20.327345` (`+4.05 px` width delta).

## Shared Atlas Ownership & Upload Trace

| Stage | Location | Observed Behavior |
| :--- | :--- | :--- |
| Singleton lifetime | `crates/horizon-graphics/src/font.rs:777-834` | `Font::inter()`, `mono()`, `cascadia_mono()`, `icons()`, and `ui()` are `OnceLock<Font>` singletons. Dropping a `UiCompositor` or module only drops its `Arc<FontData>` clone; the underlying `Arc<Face>` stays alive. |
| Face IDs & chains | `crates/horizon-graphics/src/font.rs:618, 738, 767-772, 837-845` | `NEXT_FACE: AtomicU32` starts at `1` and assigns unique `Face.id` per `from_collection` call. `with_features` and `with_fallback` share `Arc<Face>` (sharing glyph atlas cache slots) while creating distinct `Arc<FontData>` (`Font::id()`), keeping layout caches separate. |
| Glyph keys | `crates/horizon-graphics/src/font.rs:1729-1736, 1844-1849, 1997-2001` | `GlyphKey { face, index, size, phase }`. Bitmap glyphs clamp `size` to `1..=1024`; SDF `field_glyph` uses `size: 0, phase: 0`. No collision between bitmap and distance-field entries. |
| Page allocation & eviction | `crates/horizon-graphics/src/font.rs:21-23, 1786-1837` | `PAGE = 512`, `MAX_PAGES = 8`. On eviction, `self.pages[oldest]` is replaced with a fresh `Image::from_rgba(512, 512, zeros, Filter::Linear)` (`revision = 1, floor = 1, history = []`), `self.glyphs.retain(\|_, s\| s.is_some_and(\|s\| s.page != oldest))` purges only slots on `oldest`, and `self.evictions` increments (`Font::atlas_generation()`). Existing `Canvas` batches keep their own `Arc<ImageData>` handle (`canvas.rs:63, 985-989, 1028-1055`). |
| Pending upload & history | `crates/horizon-graphics/src/image.rs:69-145, 312-335` | `Image::from_rgba` initializes `revision = 1, floor = 1, history = []`. Each `update` bumps `revision` and records up to `HISTORY = 32` dirty rectangles. Falling `>32` revisions behind (`seen < self.floor`) or starting from `revision = 0` returns `Dirty::Everything`. |
| GPU cache & recovery | `crates/horizon-graphics/src/renderer.rs:38, 46-112, 607-651` | Dead entries (`Weak::strong_count() == 0`) and entries unused `> EVICT_AFTER` (`1800` draws) are evicted **before** `self.images.entry(image.key())` lookup, preventing stale `Arc::as_ptr` key reuse. New `ResidentImage` starts at `revision = 0` (`Dirty::Everything`). `upload()` runs once per draw per image key before the render pass (`bound.last_used != draw`). `write_texture` uses `bytes_per_row = 512 * 4 = 2048`. |
| Wasm parity | `crates/horizon-graphics/src/font.rs:827` | The only `#[cfg(target_arch = "wasm32")]` guard in `font.rs` skips `emoji::system()` inside `Font::ui()`. `Atlas`, `Face`, `GlyphKey`, `Canvas::draw_text`, `Image`/`Pixels`, and `ResidentImage` share identical code paths on native and `wasm32-unknown-unknown`. |

## Regression Tests Added

File: `crates/horizon-graphics/tests/font_atlas_lifetime.rs` (7 tests, no GPU or filesystem I/O required, `wasm32-unknown-unknown` clean):

1. `singletons_survive_dropped_holders_and_keep_identity_and_metrics` — drops local `Font::mono()`, `Font::icons()`, and `Font::inter()` handles and verifies reacquired `id()`, `measure()`, and non-empty `Canvas` snapshots remain intact.
2. `feature_variants_have_distinct_font_ids_but_share_atlas_face_slots` — verifies `with_features(FontFeatures::plain())` gets a new `Font::id()` while reusing the exact same cached atlas glyph slot and image handle as default ligated `Font::inter()`.
3. `distinct_loaded_faces_do_not_collide_in_atlas_cache` — verifies two `Font::from_bytes` calls on the same font bytes allocate separate `GlyphKey` entries (`glyphs` increases by 1 when no eviction occurs).
4. `bitmap_and_distance_field_paths_do_not_collide_in_atlas_cache` — verifies bitmap (`px = 61.`) and SDF field (`px = 120.`) paths allocate distinct `GlyphKey` entries and distinct `quad_geometry` keys.
5. `transformed_append_preserves_glyph_quads_and_scaled_bounds` — verifies the `AtlasProbe` pattern (`Canvas::transformed(Affine2::from_scale(...))` + `Canvas::append`) preserves image references and lands scaled quads in the `1280x800` design-mapped band.
6. `atlas_eviction_keeps_held_canvas_pixels_and_reacquires_on_fresh_page` — fills `MAX_PAGES = 8` via bounded bitmap churn until eviction occurs, verifies the retired page `Image` held by an earlier `Canvas` remains byte-for-byte immutable after further churn and reacquisition, and verifies combining `held` and `reacquired` yields 2 distinct `Image` entries.
7. `image_revision_tracks_updates_beyond_history_window_and_rejects_oob` — verifies `from_rgba` starts at `revision() == 1`, single update bumps to `2`, out-of-bounds update fails without advancing `revision`, and `40` updates (`> HISTORY = 32`) preserve all final CPU texels at `revision() == 42`.

Note on initial test run: the first draft of test 6 compared the full-page hash captured *before* page 0 filled with the hash *after* eviction, failing because subsequent churn glyphs legitimately packed into unused free space on page 0 prior to retirement. The test was updated to snapshot the retired page right after eviction and assert immutability across post-eviction churn and reacquisition, plus 2 distinct `Image` handles in the combined snapshot.

## Verification Commands & Results

Environment: `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`, `--locked`, memory preflight `>= 4 GiB` free physical and virtual before each command.

| Command | Result | Log |
| :--- | :--- | :--- |
| `cargo test --locked -p horizon-graphics --test font_atlas_lifetime -- --nocapture` | **PASS** — `7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.73s` (`EXIT_CODE: 0`) | `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\fontWeb\native-font-atlas-lifetime.log` |
| `cargo check --locked -p horizon-graphics --target wasm32-unknown-unknown --test font_atlas_lifetime` | **PASS** — `Finished dev profile [unoptimized]` (`EXIT_CODE: 0`) | `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\fontWeb\wasm-check-font-atlas-lifetime.log` |

Manual ledger rows (not editing shared ledger): `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\fontWeb.csv` (2 `method-map` rows against `Horizon.Testing/Checks/UITextCheck.cs` `SleepAndWake`, lines `85-100, 207-208`, using exact cargo keys and honest `partial`/`weak` strength).

## Remaining Gaps & Non-Blocking Notes

- **C# vs Rust scope difference**: C# `UITextCheck.SleepAndWake` tests `AssetScope` release and `Field.Texture.IsValid` GPU texture handles. Rust `font_atlas_lifetime.rs` tests CPU singleton/atlas/eviction/revision contracts without a GPU device; live WebGPU submission and readback are covered by the browser gallery `check-ui-text` run (`49/49` reported by coordination).
- **Direct `ResidentImage::upload` / `Dirty::dirty_since` GPU tests**: `Dirty`, `Pixels`, and `ResidentImage` are `pub(crate)`; integration tests cannot assert `Dirty::Region` vs `Dirty::Everything` directly or drive a live wgpu upload/eviction cycle after `1800` draws. No GPU run was performed in this assignment.
- **Non-blocking observations in `font.rs` (intentionally left untouched)**:
  - `Atlas::new_page` (`font.rs:1809-1810`) drops cached `None` (empty-glyph) entries when evicting a page; they are harmlessly re-inserted on next lookup.
  - `Canvas::draw_text` (`font.rs:2025-2027`) computes `phase` with `as u8`; `shift_phase` (`font.rs:1776`) guards indexing with `checked_sub`, so non-finite or huge `p.x` values cannot panic, though an extreme `p.x` would create extra phase cache keys.
  - `Font::ui()` on `wasm32-unknown-unknown` intentionally omits `emoji::system()` (`font.rs:827`).
- **Ligature caret work**: intentionally deferred and untouched as instructed.
