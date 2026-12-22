# Panel contracts

What the scripted panel properties do in Rust, against `Horizon.UI`. Covers the five gaps that
`scripted-properties.md` listed for `ScrollPanel`, `TabPanel`, `ToastStack`, `TitleBar` and
`WindowPanel`. The code is in `crates/horizon-ui/src/panels.rs` and `motion.rs`; the regression
sources are `crates/horizon-ui/tests/panel_contracts.rs`.

The first sections were written before any run. The phase 1 runtime ledger at the end records what ran (focused `cargo test` only) and what is still open. No speed claim is made.

## What is ported

| C# | Rust | Behaviour |
| --- | --- | --- |
| `ScrollPanel.Fade` (default 18) | `ScrollPanel::fade`, `with_fade`, `fade()`, `set_fade`, `fade_extent()` | The content fades in from the top and bottom edge that has more content past it. The depth is `min(fade, viewport * 0.25)`, then `min(depth, offset)` at the top and `min(depth, max_offset - offset)` at the bottom, so it grows in as the content leaves an end and is gone at the end. Zero, negative and non-finite is a hard edge. |
| `ScrollPanel` `held`/`heldLayouts` (`HELD_LAYOUTS = 2`) | `set_offset`, `scroll_to`, `set_content_height`, `set_viewport_height`, `held_offset()`, `has_pending_scroll()` | An offset the content is too short to reach is kept for the next layouts, taken up by the first that is tall enough and let go of by the third. An offset clamped by content that shrinks is remembered the same way and comes back when the content regrows. |
| `ScrollToEnd`, `pendingScrollToTop`, `pendingScrollTarget` | `scroll_to_end`, `scroll_to_top(smooth)`, `scroll_into_view` | `scroll_to_end` waits for the next layout that measures content. `scroll_into_view` asked before the viewport is known is done once it is. Moving it by hand (wheel, bar, touch) or asking for another place drops what was waiting. |
| `TabPanel.Template`, `AddPage` | `TabPanel::template`, `with_template`, `template()`, `set_template`, free fn `panels::add_tab_page` | Makes a page from the template at the end, names its tab and hides it unless it is the selected one. A panel with no template, a template that fails, or one that makes other than one page leaves nothing behind. Pages the layout declared without a tab title get "Tab n", counted from one, as `TitleOf` shows them. |
| `Notifications.Width`, `TextScale` | `ToastStack::with_width`, `width()`, `set_width`, `with_text_scale`, `text_scale()`, `set_text_scale`, `dismiss_in` | One width for every card, clamped to the room. Text at a multiple of the 14 px control size; a card's text wraps to its width and the card is as tall as its lines need (never under 40). Hit testing, measuring and painting share one layout, `dismiss_in` takes the font. |
| `TitleBar.Icon` | `TitleBar::icon` | A codepoint of the icon font, or now also a codicon name ("layout"). |
| `TitleBar.IconFile` | `TitleBar::icon_file`, `with_icon_file`, `load_icon_file`, `set_icon_image`, `icon_image()` | Reserves the icon room, draws the image tinted with `icon_color` or the accent, contained in the same square the glyph would take. The image is read through the caller's `AssetResolver` (an embedded table, or `skin::ContentResolver` over a `ContentSource`); a name that is not read is looked up as a sprite of the skin. |
| `TitleBar.PixelSized`, `UnitFor` | `TitleBar::pixel_sized` (default true), `with_pixel_sized`, `set_scales`, `unit()`, `unit_for`, `bar_height()`, `button_width()` | Height, buttons, title text and icon are in window pixels: the unit is `display_scale / ui_scale`, one when off or when the UI scale is no size. Measure, paint and hit testing all use it. |
| `WindowPanel.Icon` | `WindowPanel::icon`, `with_icon` | Before the title: `round(title_height * 0.6)` square, 6 px of room, the title and the measure move over. |

## Theme defaults (`Widget::theme_changed`)

`ToastStack`, `TabPanel`, `Collapsible`, `StatusBar` and `WindowPanel` implement
`theme_changed`. Each keeps a private derived value, apart from the explicit public field, and
sets it from the theme and a constant base each time, never from the value it held, so a repeat
call or a theme change cannot compound.

| Widget | Derived default | Role | Explicit value that wins |
| --- | --- | --- | --- |
| `ToastStack` | text size, card corner radius | Body, `card_radius(8)` | `text_scale` |
| `TabPanel` | title size (so header height, tab bounds and hit tests follow) | Body | `text_scale` |
| `Collapsible` | title size | Body | `text_scale` |
| `StatusBar` | text size | Caption | `text_scale` |
| `WindowPanel` | title size | Heading | `text_scale` |

Measure, event and paint read the same derived value. `ScrollPanel` and `TitleBar` have no skin
metric that applies, and `TitleBar::text_scale` defaults to an explicit 1.0, so it is untouched.
Header heights, spacings and radii stay explicit public fields: a field that defaults to a literal
cannot tell a raw value from a derived one, so `pane_header_height`, `spacing` and `radius` are not
applied to them.

## Intentional differences

- **The host paints the fade.** `ScrollPanel::child_fade(content)` returns the top and bottom
  lengths (`None` for a hard edge, content that fits, or a viewport too small to show one). The
  `Ui` scopes the clipped children with `Canvas::with_vertical_fade`, an alpha mask like C#
  `PushFade`. The panel paints no coloured imitation, so nothing is shaded twice. The `Ui` calls it
  (`runtime.rs` `child_fade`, then `Canvas::with_vertical_fade`; skipped under reduced
  transparency), so the fade shows wherever a `Ui` draws the panel.
- **`add_tab_page` takes the template's source.** C# `Instantiate` resolves the template next to
  the layout file. Rust reads nothing: the caller passes the source it read from its own assets
  and an include resolver. `TabPanel::template` is the name, for the program to look up.
- **`ToastStack` width defaults to the toast's own 320**, not C#'s 380, so stacks that never set
  it do not change. Text wraps at the default size too, as C# does.
- **`TitleBar` scales come from `Ui::set_scales`.** `Widget::scale_changed` hands them to
  `TitleBar::set_scales`; `pixel_sized` takes effect through that, and with the defaults of one
  the bar is as it was. `Frame::draw_ui` (`src/engine.rs`) now calls `ui.set_scales(sf, sf)`
  before drawing, so the display factor reaches the bar; a `Ui` still knows no separate
  interface size the person chose unless the host passes one.
- **`WindowPanel` has `icon` only**, as C# does: `icon_file` and `pixel_sized` exist only on
  `TitleBar`. `scripted-properties.md` grouped them.
- **A held offset is dropped by hand movement**, which C# does through its `Offset` setter.
  Rust writes the offset in several gestures, so it is cleared where the offset is seen to move
  in `event` and `tick`.

## Fixes along the way

- `ScrollPanel::set_offset` and `scroll_to` clamped to a content height of zero and lost the
  request, so a panel scrolled before its first layout stayed at the top.
- `ScrollPanel::set_viewport_height` took no account of non-finite input.
- The toast stack hit-tested cards with a fixed height; it now tests the heights it painted.
- Toast corner radius and default text size come from the theme through `theme_changed`.

## Gaps

Reconciled against `layout_script.rs` and `layout_script/kinds.rs` on 2020-12-20. Earlier lists said the
script refused these properties; that is no longer so.

- **Wired in the script:** ScrollPanel `fade` (`layout_script.rs` ~1299-1316); TitleBar `icon_file` and
  `pixel_sized` (~1396-1416, the file read by `load_title_icon` through the layout's assets resolver, ~918);
  TabPanel `template` (~1595-1612) and `compositor.add_page`; `compositor.notifications` `width`, `text_scale`
  and `most_shown` (`kinds.rs` ~248-258); WindowPanel `icon` (`kinds.rs` ~360-382). `compositor.window`
  refuses `icon_file` and `pixel_sized` on purpose, because only C# `TitleBar` has them.
- **`TabStripView` `text_scale` and `max_tab_width`** are scripted too (`kinds.rs` ~273-281, live get/set in
  `live.rs`); they are not part of this panel work.
- Toast detail line, progress, action buttons, swipe dismissal and icon are not ported; only the
  width and text scale were asked for.
- The scroll fade does not follow the overscroll stretch; C# does not either.
- Nothing was run: the wiring above is read from source, and the regression sources are type-checked only.
  The title bar icon image path is exercised by a test source (`PIXEL` PNG through an `Assets` resolver),
  but no test has run.

## Checks

Run `cargo check -p horizon-ui --lib --tests` natively and with `--target wasm32-unknown-unknown`,
then `cargo test -p horizon-ui --test panel_contracts` when tests may run.

| Test | C# behaviour |
| --- | --- |
| `fade_grows_in_from_the_end_the_content_was_scrolled_off` | `PushFade` extents |
| `fade_is_held_to_a_quarter_of_the_viewport_and_zero_is_a_hard_edge` | `min(Fade, height * 0.25)` |
| `content_that_fits_has_nothing_to_fade`, `no_fade_is_asked_for_with_a_hard_edge_or_nothing_to_scroll`, `the_panel_paints_no_imitation_of_the_fade_itself` | no fade without more content; hard edge |
| `the_host_is_told_the_fade_of_the_clipped_viewport_at_start_middle_and_end`, `the_fade_follows_a_resize_of_the_viewport` | `child_fade` at start, middle, end, and on resize |
| `a_title_bar_takes_its_scales_from_the_host_and_does_not_compound` | `scale_changed` |
| `an_offset_asked_for_before_measuring_is_taken_up_by_the_layout_that_measures` | `held` |
| `a_held_offset_survives_two_layouts_and_is_let_go_of_by_the_third` | `HELD_LAYOUTS` |
| `content_that_shrinks_for_a_moment_gives_the_offset_back` | re-armed `held` |
| `scrolling_to_the_end_before_measuring_goes_there_once_measured`, `a_span_to_bring_into_view_waits_for_the_viewport`, `scrolling_to_the_top_cancels_what_was_waiting` | pending scroll targets |
| `a_tab_panel_adds_a_page_from_its_template_and_names_the_tab` and the two after it | `AddPage` |
| `pages_a_layout_did_not_name_get_numbered_tabs_before_the_new_one` | `TitleOf` |
| `a_stack_width_sets_every_card_and_zero_gives_it_back`, `a_card_is_never_wider_than_the_room_there_is` | `Width`, `CardWidth` |
| `text_scale_makes_cards_taller_and_zero_goes_back_to_the_default`, `long_text_wraps_into_a_taller_card` | `TextScale`, `HeightOf` |
| `a_title_bar_icon_by_name_or_glyph_takes_room_and_an_unknown_name_takes_none`, `a_title_bar_icon_makes_the_bar_wider_and_pushes_the_buttons_not` | `IconRoom` |
| `an_icon_file_reserves_the_icon_room_and_is_read_through_the_callers_assets` | `IconFile` |
| `the_unit_of_a_pixel_sized_bar_follows_the_display_over_the_ui_scale`, `a_pixel_sized_bar_does_not_grow_with_the_ui_but_a_unit_sized_one_does` | `UnitFor`, `Unit` |
| `a_window_icon_goes_before_the_title_and_widens_the_window` | `WindowPanel.Icon` |
| `toasts_take_their_default_text_and_radius_from_the_theme_without_compounding`, `a_tab_panel_header_follows_the_theme_until_a_text_scale_is_set`, `a_window_title_follows_the_theme_heading_size_until_a_text_scale_is_set` | skin text roles, explicit scale wins, repeat calls are stable |

Gestures, modal focus, tear-off and reduced motion are not touched: the scroll gestures only gain
the release of waiting scrolls, and the reduced-motion paths (`scroll_to` jumps, toast alpha
snaps) are as they were.

## Phase 1 runtime ledger (2026-12-20)

Source: `target/astra-integration/native-baseline/all-failures.tsv` (`cargo test --workspace --all-features --no-fail-fast`, 88 failures). Rows owned here: `motion::tests::toast_stack_lifecycle`, three `panel_contracts` icon tests, and `reference_windows::window_panel_actions_maximize_refit_minimize_and_restore_order`. `tests/reference_windows.rs` was not edited.

| Failure | Cause | Fix |
| --- | --- | --- |
| `a_title_bar_icon_by_name_or_glyph...`, `a_title_bar_icon_makes_the_bar_wider...`, `a_window_icon_goes_before_the_title...` (`left: 0.0, right: 32.0` / `28.0`) | Production defect, not a stale test. `display::codicon_char` binary-searches the sorted `CODICONS` table (571 names, checked ascending by bytes) but its comparator returned the order of the name against the entry, the reverse of what `binary_search_by` wants. Only names the search happened to land on were found, so `layout` and `settings` gave no glyph, no icon room, and every other caller (`file_browser`, `dock_widget`, `display` icons) lost glyphs too. | `crates/horizon-ui/src/display.rs` `codicon_char`: compare the entry with the name. Regression `every_codicon_name_finds_its_own_glyph_in_either_spelling` looks every table name up, in underscore and hyphen spelling, and checks an unknown name and the empty name give `None`. |
| `motion::tests::toast_stack_lifecycle` (`index out of bounds: the len is 0`) | Stale fixture. C# `UINotification.Seconds` is how long a card stays before it fades (`Notifications.cs` 44, 260-270), and Rust `ttl` is the same. The test pushed a toast with `ttl` 0.1 and then asserted it was still opaque after 0.33 s, which the contract forbids: it had been closing since 0.1 s and was gone by 0.27 s. | The test now uses a life of one second and asserts: opaque and not closing at 0.33 s; closing a little past one second; gone after fading out; and a life of zero stays until closed (C# `Seconds` 0). Strictly more assertions than before, same fade speed, no tolerance change. |
| `window_panel_actions_maximize_refit_minimize_and_restore_order` | At the start of this work it failed on the width at `reference_windows.rs:474`, then on the height at 483 after the UI owner's runtime changes landed, and it passes against the latest source (6 of 6 in `reference_windows`). The maximise and refit code in `compositor.rs` and `WindowPanel` needed no change here. | Added `a_maximised_window_fills_the_frame_in_both_directions_and_follows_it` to `panel_contracts.rs`, a smaller independent check of the same production path (full frame, then the frame grows). |

Shared production changes made while here:

- **`Group::measure`** (`containers.rs`) returned all of `available`, so `horizon_layout::measure` took `max(intrinsic, children)` and a `Group` in an auto sized grid cell was as big as the screen and could steal its neighbours' clicks (the left module of `check-ui-layout`). C# `Group.Measure` and `Panel.Measure` are the children's size plus the padding, so a group now asks for nothing of its own and the layout supplies the children's size and padding. `group()`, `vstack()` and `hstack()` keep their `Fill` styles for the groups that should fill. Known limit: C# `Group` also reaches `|position| + size / 2` for a centre anchored child, around its middle; the Rust layout takes the children's largest desired size and does not add the position. Regression `a_group_in_an_auto_grid_is_as_big_as_its_children_and_does_not_steal_clicks` fails without the change (grid 1606 by 1206 instead of 198 by 86) and passes with it, and checks hit routing at each button's centre and a point beside the grid.
- **Scroll anchor** (`containers.rs`, handoff from the layout owner). C# `ScrollPanel` writes the private `offset` field in the wheel ease step and in `Precise`, and only the `Offset` setter drops the anchor hold. The Rust list now moves the view with `pan_by(delta)` in `tick` and in the precise wheel path, not `set_scroll_offset`, so rows put in above the top row while a wheel ease is running still move the view by as much.
- **Panel without a role, C# `Panel.cs:107`.** C# hands its children a surface context with role `Card` when no role is set, radius 0 and fill `skin.PanelColor`. Rust has no surface context, so there is nothing to hand over; `Panel` with no role keeps radius 0 (`self.radius`) and fills with `theme.surface`, the same values C# gives the panel itself. The Card context for children (translucency from the fill alpha, `Inset`) is a gap, not tested.

Commands (shared target, from `horizon/rust`): `$env:CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'; $env:CARGO_BUILD_JOBS=3; $env:CARGO_INCREMENTAL=0; cargo test --no-fail-fast -p horizon-ui --test panel_contracts` and the same with `--test reference_windows`, and `cargo test -p horizon-ui --lib motion::`.

Results (shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, 3 jobs, no incremental, after the last source edit): `horizon-ui` lib 145 passed; `panel_contracts` 34 passed; `reference_windows` 6 passed; `panel_localization` 6 passed; 0 failed in all. Earlier in the same session, with the same sources except the localization edit: `scripted_assets` 7 and `sonnet_scripted_properties` 53 passed. Remaining failures in my rows: none. Wasm: the last `cargo check -p horizon-ui --lib --test panel_contracts --test reference_windows --test panel_localization --target wasm32-unknown-unknown` stopped on `E0592 duplicate definitions with name overlay_key` in `terminal_widget/features.rs:897` and `terminal_widget/overlays.rs:699`, another owner's files, so wasm is not confirmed for this last state; the check before the localization edit reached its test targets with no error in `panels`, `containers`, `motion` or `display`.

### Localization of panel text (handoff from the engine owner)

C# resolves these and no others in the owned files: `TitleBar` title and caption (`TitleBar.cs` 707, 745), `WindowPanel` title (`WindowPanel.cs` 175) and title action tooltips (`WindowPanel.TitleActions.cs` 86), `Collapsible` title (`Collapsible.cs` 152, 216), `TabPanel` tab titles, previous and next hints (`TabPanel.cs` 297, 443, 450, 612). Toast text (`Notifications.cs` 551) and `StatusBar` text are drawn as they are, so they are not resolved here. Editable text is never resolved.

- `panels.rs` reads the authored `@key` at each use through `crate::localization::current()` or `with_text`, for measure and paint alike (and so for hit testing, which reads the same widths): `TitleBar::title_run` and `measure`, `WindowPanel::measure` and paint, `Collapsible::measure` and paint, `TabPanel::tab_bounds`, `measure` and paint of the tabs and both hints. The fields keep the key, so a language change needs no edit of the widget. Plain text takes the `with_text` path that calls the closure on the borrowed `&str` with no allocation.
- Tests `tests/panel_localization.rs` (6) switch the language with `Ui::set_locale` and `Ui::set_strings`: window, collapsible, tab panel and title bar change width with the language and return to the authored width with none; the key stays in the field; literal text and `@@` stay as written; the UI's own strings win over the game language.
- **Open, for the UI owner:** `Widget::tooltip(&self) -> Option<&str>` returns a borrow from the widget, so the title action tooltips (`WindowPanel::hover_tooltip`) cannot hand back a resolved string. The tooltip is shown in `runtime.rs` (~3393); resolving it there with `self.resolve_text(tip)` would complete C# `Resolve(titleActions[over].Tooltip)`. The title actions' tooltips stay unresolved until then.
