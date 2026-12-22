# Scripted layout properties, events and skins

Scope: live property get/set, events, rollback, screen-owner mutations and skin metrics of `.hor` layouts, in
`crates/horizon-ui`.

## C# references

- `Horizon.UI/Scripting/*` (`UIScriptedLayout`, `UIScriptedScreens`, `IUIScriptOwner`, `UIPropertyHelp.cs`).
- `Horizon.UI/Components/Controls/TextBox.cs` (`button`, `button_side`, `button_width`, `on_button`).
- `Horizon.UI/Skins/UISkin.Loading.cs` (what a skin script may say, `inherit`, `themes`, `MAX_INHERITANCE`, which keys it refuses), `UISkin.Surfaces*.cs` (`surface_styles`), `UISkin.Icons*.cs` (`icon_sets`, `icon_blink`, `icon_scale`).
- `Horizon.UI/Components/UIModule.cs` (`Register<T>`, `AddKind<T>`, the kinds a host adds).
- `docs/coverage/{tree-dock,table-forms,control-geometry,panel-contracts}.md` for the widget APIs the bindings call.
- Real assets: `samples/{AcrylicBank,SalesDashboard,SystemMonitor}`, `Horizon.Testing/Assets/examples/ui/*.hor`,
  `Horizon/Assets/uix/*/skin.hor`, `Fighter2D/Assets/ui/layouts/*.hor`, `dusk/Horizon.Dusk/Assets/dusk/*.hor`.

## Rust paths

| Area | File |
| --- | --- |
| Live get/set for kinds `properties.rs` did not cover | `src/layout_script/live.rs` |
| Property dispatch, undo log, events, host calls (`compositor.add_page`, host kinds) | `src/layout_script.rs` |
| Constructors | `src/layout_script.rs`, `src/layout_script/kinds.rs` |
| Handlers, callbacks, `HostKinds`, `KindRequest` | `src/layout_script/scripted.rs` |
| Views, pages, windows, scripted dialogs, owners | `src/layout_script/screens.rs` |
| Palette, derived colours (`UIPalette.Derive`, `DerivedFrom`) | `src/skin/palette.rs`, `SkinPack::palette`, `SkinPack::select_theme` |
| Typed skin metrics | `src/skin/metrics.rs`, `src/skin.rs` (`SkinPack::metrics`) |
| Surface art (`surface_styles`) | `src/skin/surfaces.rs`, `src/skin/renderer.rs` |
| Theme metrics for every control | `src/theme.rs` (`ThemeMetrics`, `Theme` accessors) |
| Regression sources | `tests/sonnet_scripted_properties.rs` |

## Changes

- **Live properties.** `property()` falls through to `get_live_property` / `set_live_property`, then to a host kind's
  own setter, then to the control setters. Every edit to a widget the script did not create is logged in
  `undo_props` and put back by `rollback()` when a handler or a load fails. `compositor.add_page` saves the tab
  panel first and takes down what a failed template made.
- **y-up.** Script coordinates stay y-up and are converted once, at the boundary: `pos`, `intro_offset.y`,
  DrawingPanel `pan`, shape points and the pointer `at` of drawing events. Insets and anchor names are semantic.
- **Events.** `on_changed` on a form gets `(key, value)`; `on_cleared(key)`; `on_button` on a text box is the button
  press; `on_header_pressed(column)` on a tree is `tree.header:{col}`; `on_tree_key` receives
  `tree.key:{id}:char:{c}`, `:paste` and `:escape` when the tree has `key_events: true`; the dock events are
  `dock.layout`, `dock.active` and `dock.visibility`; `dialog.closed` ends a scripted dialog.
- **Forms.** `fields` (kinds include `cards`), `values`, `caption_width`, `row_width`, `text_scale`;
  `compositor.form_get(form, key)`.
- **TextBox.** `button`, `button_side` (`left` or `right`, anything else is an error where C# reads it as left),
  `button_width`.
- **Controls.** Button `danger`, `tone`, `tinted`, `indicator`, `animated`, `selected`, `spr_scale`; Toggle `lbl_scale`;
  Slider `handle`; Label `code_language`, `wrap_around`; ColorPicker `intensity`; Table `text_scale` and
  `freeze_first` (default true as in C#); TabStripView `text_scale`, `max_tab_width`; TreeWidget `indent`, `color`,
  `radius`, `takes_keys`, `focus_line`, `key_events`, with `row_height`, `text_scale`, `guides` read back;
  DockHost `chrome`, `header_height` (the effective one), `splitter_size`. `spr_scale` is the old C# name of the
  visual `scale` property and is an alias of it.
- **Panels.** ScrollPanel `fade` and `offset` (held until content is measured); TitleBar `icon_file` (read through
  the layout's `assets` resolver by `TitleBar::load_icon_file`, an error when the layout has none or the file is
  missing) and `pixel_sized`; WindowPanel `icon` (a codepoint or an icon name; `icon_file` and `pixel_sized` stay
  refused because the widget has none, as in the panel contract); ToastStack `width` (zero clears) and `text_scale`;
  TabPanel `template` and `compositor.add_page(tabs, title)`, which reads the template through the layout's include
  resolver (so include resolution and cycle/depth checks apply), makes it a child of the panel, needs exactly one
  page, names the page, adds the tab and syncs the pages. It is the host side of `panels::add_tab_page`.
- **Text sizes that come from the theme.** Collapsible, WindowPanel, StatusBar, TabPanel and ToastStack keep
  `text_scale` 0 (derived through `theme_changed`) until a script says a size above zero; a zero goes back to the theme.
  Before, an unset scale with a skin loaded was written as the skin's body scale and so overrode the theme.
- **Theme metrics.** `Theme::metrics: ThemeMetrics` (all optional, `ThemeMetrics::NONE` by default, hashed in
  `Theme::fingerprint`). `Skin::apply_to_theme` fills it from `SkinMetrics`. Controls read it through `Theme::radius(d)`,
  `popup_radius(d)`, `card_radius(d)`, `card_inset(d)`, `row_height(d)`, `pane_header_height(d)`, `spacing(d)`,
  `toggle_size(d)`, `button_padding(i)`, `progress_inset(i)`, `icon_scale()`, `text_size(base, TextRole)` and
  `text_ratio(base, TextRole)`, each taking the control's own default so a theme with no skin changes nothing.
  Scripted stack, grid and spacer take the skin's spacing as their default, as C# does.
- **Skin inheritance.** `inherit` chains up to eight skins (`MAX_INHERITANCE = 8`, was 32); `regions`, `icons`, `syntax`
  and `surface_styles` merge entry by entry, every other key is replaced as a whole, and a child that has `themes`
  replaces the parent's list. Themes: inline `themes`, files in a `themes` folder next to the skin file (needs
  `AssetResolver::list`, new, empty by default, implemented for `ContentResolver` and `FsResolver`), the `theme` object,
  a `base` chain with cycle and missing-base errors, skin-only keys refused in a theme, and an unknown explicitly
  named theme is an error that lists the ones there are.
- **Derived palette.** `skin::palette` is C# `UIPalette`: `Palette::from_colors(base_theme, colors)` reads what the skin
  wrote (under the C# key or the shorter Rust name, `panel_color` or `panel`, `muted` for `dim_text_color`, `danger`
  for `error_color`) and has the rest worked out by `Palette::derive`: field and track from the background; panel and a
  control a step towards the text from the surface; control text, icon label, border (alpha 0.12) and hover (0.08)
  from the text; highlight (0.9) and selection (0.32) from the accent; the quiet text, the link, error, warning,
  success and info nudged until they read at the contrast C# asks for on the panel, light colours on a dark panel and
  deep ones on a light one. `select_theme` calls `palette::forget_derived` for every theme of the chain: a theme that
  writes `background`, `surface`, `text_color` or `accent_color` takes back what the skin wrote for the colours
  made from them, unless the theme writes those too. A child skin keeps what its parent wrote (the keys merge), so
  the parent's surface is worked out again with the child's text. A skin that writes no colour leaves the theme it is
  put on as it is. `apply_to_theme` takes its colours from the palette, then applies the overrides and the contrast
  floors it applied before, so contrast is held, and reduced transparency and DPI are applied where they were, to the
  theme afterwards. The base cycle error (`based on itself`) is the theme chain's.
- **Split ramps.** `SurfaceStyles::draw` paints a ramp with `upper` and `lower` the way the 128 row column of C# is
  read: the straight part of the surface in bands (a half row held at each end, the upper colours over the first 64
  rows, the lower over the last 64, the step between them a row wide) with `SurfacePaint::ramp_at`; the rows of a
  rounded corner come from a rounded gradient of the half it is in, clipped to the corner.
- **Surface art and icons.** `surface_styles` (role, state, top/bottom/upper/lower/border/inner/radius) is drawn
  by `SkinRenderer::draw_at` and `draw_pack` before the sprite, as in C#. `SkinRenderer::icon`, `draw_icon` and
  `icon_size` resolve `icon_sets`, `icon_blink` (default 3) and `icon_scale`; a name goes through the set, then
  `pack.icons`, then the pack's aliases (`up` finds `arrow_up`) when no set is named. Aliases chain (up to eight hops), and an
  icon whose file is the name of another sprite (`down: "arrow_down"`) is an alias of it, which before was a lookup of
  a file of that name that was not there.
- **Host registration.** `HostKinds::register(name, accepted_keys, make)` with `.properties(name, set, get)`, passed as
  `LayoutOptions::kinds` or `ScriptedScreens::with_kinds`; included files and handler callbacks keep the kinds.
- **Scripted dialog.** `ScriptedScreens::make_dialog(ui, owner, heading, message, choices, source, body)` makes a
  modal `Dialog` whose body is a layout; `place_dialogs(ui, font)` puts the body where `Dialog::body_rect` says;
  `dialog.closed` takes the dialog down. C# has no scripted `dialog` kind of its own, this is the host way to one.
- **SkinnedSurface** forwards `theme_changed`, `scale_changed` and `child_fade` to the widget it wraps, besides the
  hooks it forwarded before.
- **Screens.** A window a handler closes is dropped as the action is done, not on the next tick.

## Shared edits outside the owned paths

Two full `Theme { .. }` literals needed the new field: `src/dialogs.rs` (`metrics: t.metrics`) and `src/panels.rs`
(`metrics: ctx.theme.metrics`). The orchestrator accepted both.

## Checks

Run from `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust`, after scoped `rustfmt --edition 2024 --config skip_children=true`
on the changed owned files:

- `cargo check -p horizon-ui --lib --tests` (native Windows): Finished, no errors.
- `cargo check -p horizon-ui --lib --tests --target wasm32-unknown-unknown` (shared `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`) after the baseline fixes: Finished, no errors.

No tests, builds, apps, GPU runs or benchmarks were executed, so the regression sources are type-checked only and no
speed claim is made.

## Baseline failures (workspace run, `target/astra-integration/native-baseline`)

Two of the 88 failures were in `tests/sonnet_scripted_properties.rs`; both are fixed and the suite is 48 passed, 0 failed.

- `a_scroll_panel_takes_a_background_and_a_surface`: the source gave `background` a colour, but C# `Panel.cs` reads
  `background` as text (the name of a region of the skin, `UIScript.ToText`) and `surface_role` as the
  `UISurfaceRole` enum. The test now says `background: "panel", surface_role: "raised"`, asserts the surface role
  reached `ScrollPanel::backdrop`, and asserts that a colour for `background` is refused by name. Coverage is stronger, not weaker.
- `a_tree_says_its_looks_and_which_title_was_pressed`: a real defect. C# `TreeView.OnHeaderPressed` is `Action<int>`,
  the column, but the handler of `on_header_pressed` was given only the widget handle (`title {handle}`).
  `run_handler` in `layout_script/scripted.rs` now passes the column for `tree.header:{col}` and, for
  `tree.key:{id}:{kind}:{text}`, the id, the kind and the text. The assertion is unchanged.

Rerun: `CARGO_BUILD_JOBS=2 cargo test -p horizon-ui --test sonnet_scripted_properties` from `horizon/rust`
(48 passed). Wasm: `cargo check -p horizon-ui --lib --tests --target wasm32-unknown-unknown`, see Checks.

## Surface roles (`theme.rs`, `layout_script`)

C# reference: `Horizon.UI/Skinning/UISkinTokens.cs` (`UISurfaceRole`, `ResolveSurface`, `Metrics`), `UIScript.ToEnum`.

- `SurfaceRole` now has every C# role: the 8 that were missing (`Card`, `Embedded`, `PaneHeader`, `Splitter`, `Tab`,
  `Menu`, `Tooltip`, `ScrollThumb`) and `ScrollTrack` and `Status`, which C# also has. 25 in all, `SurfaceRole::ALL`.
  C# `None` is `Option::None` on `Panel::surface`.
- Parsing and round trip: `SurfaceRole::from_name` reads a name as `UIScript.ToEnum` does (any case, underscores or
  hyphens optional, `none`), `SurfaceRole::name` is what `FromEnum` writes (`pane_header`). A bad name says the list
  of the valid ones. The `surface_role` of a panel, a scroll panel and the rest of the panels, in the constructor and
  live, reads and writes through them; reading a panel with no role gives `none`, as C# does (it was an empty text).
- Colours: `Tokens::resolve_surface` resolves the new roles with the C# recipes over the theme's colours (card a step
  towards the text on dark and towards white on light, alpha of the panel; embedded no fill; pane header a step towards
  the control; splitter the line colour with an accent edge; tab the control no more opaque than the panel; menu and
  tooltip raised at 0.96 or 0.98; scroll thumb the text at 0.24 or 0.28; scroll track nothing; status the panel).
  The roles that existed are unchanged except `Raised` and `Overlay`, see "Theme colours and the frame" below.
- Corners and lines: `Tokens::resolve_surface_shape(role, corner) -> SurfaceShape { radius, border_width }` is C#
  `UISurfaceRecipe.Radius` and `BorderWidth`, from the skin's corner as `UISkinTokens.Metrics` works the small, medium,
  large and card radii out of it (a square skin is square throughout; a card is at least 14). The border width is 1
  where the skin says nothing, as in C#, because `ThemeMetrics` has no border width of its own.
- Outside the owned files: a source audit found no `match` on `SurfaceRole` outside `theme.rs`, `layout_script.rs` and
  `layout_script/live.rs`. `panels.rs` (`Panel::surface`, `with_surface`), `pickers/art.rs`, `pickers/selector.rs` and
  `examples/gallery2d*.rs` only name single variants, so adding variants breaks none of them. Nothing outside was
  edited. `panels.rs` could take the C# fallback (a `Panel` with no role is a `Card`, `Panel.cs:107`) and `DockPaneHost`
  the `Card` and `PaneHeader` roles; those are the owners' of those files to choose.
- Alternate backend: none of the roles is backend specific in C#; all are drawn by `UIDrawList.Surface`.
- Tests: `surface_roles::*` in `tests/sonnet_scripted_properties.rs` (names and parsing, script round trip, `none`,
  refusal list, C# recipes on both dark and light themes, shapes for a rounded, a square and a plain theme).
  `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1 CARGO_BUILD_JOBS=3 CARGO_INCREMENTAL=0 cargo test -p horizon-ui --test sonnet_scripted_properties`: 53 passed, 0 failed. Wasm
  `cargo check -p horizon-ui --lib --tests --target wasm32-unknown-unknown` on the same target dir: Finished.

## Theme colours and the frame

- **Colours with no field of their own.** `ThemeMetrics.colors: ThemeColors` carries `control_text`, `bar_text`,
  `text_shadow`, `highlight`, `disabled_tint`, `icon_label`, `track`, `link`, `warning` and `info` as options, so the
  `Theme { .. }` literals of other owners still compile (they take `..ThemeMetrics::NONE` or copy `metrics`).
  `Theme::control_text()`, `bar_text()`, `text_shadow()`, `highlight()`, `disabled_tint()`, `icon_label()`, `track()`,
  `link()`, `warning()` and `info()` read them, and fall back to what they always were (the text, white, black at 0.7,
  white at 0.9, white at 0.4, the text, black at 0.35, and the existing link, warning and info colours) when the skin
  wrote no colour at all. `SkinPack::apply_to_theme` fills them from the palette only for a skin that wrote a colour,
  so a theme no skin dressed and a skin with no colours are as they were. A choice in `ThemeOverrides` is laid over the
  skin's colours before the palette is worked out, so what a person chose is what the colours made of it come from
  (`ThemeOverrides::write_into`). `Theme::fingerprint` hashes them, so a paint cache keyed by it follows a new skin.
- **`disabled_tint` was never read.** `skin.rs` took only keys ending in `_color` as colours, and `disabled_tint` is the
  one palette key that does not (`UIPalette.Keys`), so a skin's disabled veil was dropped and the palette's 0.4 white
  was drawn. It is a colour now.
- **`Raised` and `Overlay`.** `Overlay` is C# `UISurfaceStyles` for every theme: the raised colour at 0.96 (0.98 on a
  light theme) with the strong edge. `Raised` is the C# recipe (dark: the control colour at the larger of the panel's
  alpha and 0.94; light: the panel a step towards white, 0.72, at the larger of its alpha and 0.96; the subtle edge)
  **only for a theme a skin dressed** (`metrics` not empty). A plain theme keeps its elevated colour and border, because
  `examples/gallery2d.rs` paints `Panel::with_surface(SurfaceRole::Raised)` and its expectations were not to change.
  This is a visual default that differs between a skinned and a plain theme and needs a follow-up in verification: if
  the gallery should show the C# raised surface, drop the `!t.metrics.is_empty()` guard in `Tokens::resolve_surface`.
- **A frame.** `frames::a_screen_with_a_dialog_and_a_failed_action_draws_in_a_light_skin_and_a_dark_one` loads a
  scripted screen (label, `compositor.symbol` icon, two buttons, one with a failing handler) and a scripted dialog,
  sets the real flat skin with its `light` and `graphite` themes, a `Font::mono()` font, runs `Ui::update`,
  `place_dialogs` and `Ui::draw`, and asserts on `Canvas::len()`: the screen draws, the dialog adds to it, a failed
  action is put back and the frame still draws, closing the dialog takes it away. `Canvas` gives counts and not
  colours, so the colours themselves are asserted at the theme (`a_skin_hands_the_colours_...`,
  `a_raised_surface_of_a_skin_and_an_overlay_...`, `what_a_person_chose_over_the_skin_...`).
- **Callers outside the owned files that should call the accessors** (nothing was edited there): the code editor and
  the syntax colours (`warning`, `info`, `link`), links in labels and markdown (`link`), disabled controls
  (`disabled_tint`), control and bar text (`control_text`, `bar_text`, `text_shadow`), icon captions (`icon_label`),
  scroll and slider tracks (`track`), the current selection highlight (`highlight`). Each keeps its present colour
  until its owner calls the accessor.
- **Captions** (`text_scale` of a script): `LayoutHost::text_px` read only the skin given to the layout, so a layout
  loaded into a `Ui` that already wore a skin got `base * scale / 0.4` (4.5 px for `text_scale: 0.13` on a 14 px
  label) rather than the skin's font times the scale as C# draws it (12.5 px over the flat skin's 96). It reads the
  skin of the `Ui` now when the layout has none. `examples/acrylic_bank.rs` sets only a theme and no skin, so its
  layout still gets the 0.4 base: the host has to call `Ui::set_skin` with the flat skin before the layout is loaded
  (a handoff, not changed here). A skin set after the layout loaded does not resize a caption that has a script size.
- **Groups.** `compositor.group` makes `Group` and passes `anchor`, `pivot` and `pos` to the style (y flipped); pinned
  by `groups::a_script_group_is_a_group_and_keeps_its_anchor_and_pivot`. The centred-child measure of `Group.cs`
  belongs to the layout owner. A `Group` takes no panel props here (C# `Group` is a `Panel`), which no layout in the
  samples uses.
- **Localisation.** The script layer resolves nothing: keys (`@status`) reach the widgets as written, the widgets
  resolve them as they measure and paint, and what a script reads back is the key. C# has no script level helper
  that localises text; `Readout`, `Unit`, `Badge` and `Chip` call no `Resolve` in `Horizon.UI`. Tests:
  `tests/sonnet_script_locale.rs`.

- **`accent_color: "system"`.** The acrylic themes of `samples/AcrylicBank` write it, and the loader took the string
  for a text and dropped the accent. It is the system's own blue (0, 0.478, 1) now, `UIPalette.SystemAccent`'s
  default. Whether the accent a host puts on `platform::appearance` replaces it was not checked, the order of the skin and the appearance is the runtime owner's.
- **Terminal colours** (`terminal` in a skin or theme) refuse a name that is not one of the sixteen
  (`metrics::TERMINAL_NAMES`, C# `UIPalette.TerminalNames`), with C#'s message, where Rust kept any name.
- **Property help** (F-UI-PROPERTY-HELP, `layout_script/property_help.rs`, C# `UIPropertyHelp`). The 208 lines of the
  C# table are ported with their text (`kind.name` first, the name after it, a later line of a name written twice
  wins), `describe_property(kind, name)` and `knows_property(name)` are the lookups. 33 more lines describe what only
  Rust takes (the `on_*` names such as `on_click`, `resizable`, `grip_size`, `grip_reach`, `selectable`,
  `segment_gap`, `empty`, `precision`, `dot`, `pulse`, `focus_line`, `key_events`, `document_modified`, `proxy_*`).
  The registry is the script layer itself: `check_props` notes the keys each kind accepts, `kind_properties(kind)`
  makes the kind in a throwaway `Ui` and hands them back, `KINDS` lists the kinds and `EVENT_PROPERTIES` the handler
  names. `tests/sonnet_property_help.rs` fails on any key a kind takes that has no text (the C# theory), on a handler
  with none, on a kind of the list the script layer does not make, and pins the kind specific forms
  (`title_bar.height`, `slider.value` against `selector.value`). Residual: `KINDS` and `EVENT_PROPERTIES` are lists
  beside the `match` arms that make the kinds, so a new kind has to be added to `KINDS` to be checked (a kind in the
  list that is not made is caught); host kinds have the host's own help.
- **Skin packs** (`UISkinPackTests`, 19, `tests/skin_pack.rs`, 17 tests over the real folders of `Horizon/Assets/uix`).
  Audit before it: `sonnet_scripted_properties` had the flat skin's metrics, themes in an in-memory folder, a theme
  based on itself and a theme naming a field of the skin (`belongs in the skin`), and `horizon-atlas` had the sheet
  inheriting in a circle (`inheriting_in_a_circle_or_from_nothing_is_an_error`), so those are not repeated. Added:
  the skins that were asked for, a title and a usual theme that is one of them, credits with a source, every theme's
  art in the sheet, the flat skin's themes with the usual one first, Visual Studio's sixteen terminal colours and a
  name that is not one of them, a theme's roundness and row height, themes from the file and the folder with a base,
  a palette of four colours, every piece of art the components ask for in every theme, every sprite inside its picture
  with borders that fit, borrowing at the size the art was drawn for, the high resolution pack's own icons, sprite
  text colours, a theme as a layer in the same place, the Sakura layers and the overlay layouts. Changed to make
  them true: `SkinPack::theme_names_usual_first`.
  Residual differences: C# lists the themes of the skin file before those of its folder, which a map of themes does not
  keep, so only the usual-first order is promised; the pixel comparison of two layers (`blue` against `red`, `sakura`
  against `purple`) is not made, the layers are compared by name and place; a name under `syntax` that is not one of
  code's colours is not refused (C# throws), it is left as it was because `SyntaxOverrides` is another owner's table.
- **Recipe for a desktop sample** (`examples/acrylic_bank.rs` sets only a theme): load the flat skin with the sample's
  themes folder in front of the engine's, put it on the `Ui` before the layout is loaded:
  `let pack = SkinPack::load_themed("flat/skin.hor", &resolver, Some("acrylic_dark"))?; ui.set_skin(Some(pack));`
  then `ScriptedLayout::load(&mut ui, source, file, LayoutOptions::default())`. The resolver has to serve
  `flat/skin.hor`, `flat/themes/*.hor` of the engine and the sample's `themes/acrylic_dark.hor` in the same folder
  (an `AssetResolver` that looks in the sample's `Assets/uix` and then the engine's). `Ui::set_theme` still gives the
  base theme the skin is applied over. With that, a caption of `text_scale: 0.13` is 96 * 0.13 = 12.5 px of em, which
  the C# ink measurements (78 to 85 px per 1.0, so 10.4 px of ink at 0.13) agree with; no factor was added.

## Residual gaps


- Graphics limitation for split ramps: `Draw2D` has no gradient of several stops and no rounded clip, so a band cannot be
  cut by the corner of a rounded surface. The rows inside a corner (at most `radius` high at each end) are one rounded
  two colour gradient per half, which differs from C# by at most a half row of the ramp. A request, if exact corners are
  wanted: `gradient_stops(rect, radius, &[(offset, colour)], horizontal)` or `clipped_rounded(rect, radius, ..)`.
- The colours of code follow the light field (`theme/syntax.rs`, `Theme::syntax_ink`, written by another owner over
  `skin::palette::light_field`); this ledger's tests do not draw code, so no colour of code is checked here.
- The colours a theme has no field for reach the widgets as `Theme` accessors, but only a widget that calls them uses
  them: none of the widgets outside the owned files has been changed to (see the list below).
- Folder themes need a resolver that implements `AssetResolver::list`; with one that does not, a skin is its one file.
- Theme metrics reach the controls that read the `Theme` accessors; a control that has not adopted them keeps its own
  constants.
- The dialog sources drive the buttons, the failing callback, `dialog.closed` and the caller's assets through
  `ScriptedScreens`, but not a frame: `place_dialogs` needs a font.
- The title bar icon image is read back by `tests/panel_contracts.rs` (`an_icon_file_reserves_the_icon_room_and_is_read_through_the_callers_assets`)
  and the script's missing-file and `pixel_sized` paths (`layout_script.rs` `load_title_icon`) by `tests/sonnet_scripted_properties.rs` (`a_title_bar_says_where_its_icon_file_is_missing_and_takes_pixel_sized`); neither has run.
- Panel properties that earlier lists called refused are wired: ScrollPanel `fade` and held `offset`, TabPanel `template`,
  ToastStack `width` and `text_scale`, TitleBar `icon_file` and `pixel_sized`, WindowPanel `icon`, TabStripView
  `text_scale` and `max_tab_width`. `compositor.window` still refuses `icon_file` and `pixel_sized` by design.
- Dusk's `terminal_panel` is a host-registered kind and unknown to this crate until the host calls `HostKinds::register`.
- C# throws on a skin key it does not know; the Rust loader keeps unknown scalars in `tokens` and nested objects in `raw`.
