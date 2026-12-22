# Horizon 2D settings and navigation coverage

## Evidence and scope

This note maps the C# settings page, navigation and storage sources to the Rust port in `horizon-ui`. **Partial** means code exists with known differences. Nothing here is runtime evidence: no test, application, GPU frame, benchmark or browser session ran. The regression sources were typechecked only, so none of their expectations has been observed to hold. No speed claim is made anywhere in this note: the layout change below is described by what it does, not by how fast it is.

## Checks

Run from `horizon/rust` with `%USERPROFILE%\.cargo\bin` first on PATH. Logs are under `target/`. Output lines beginning `+ ... NativeCommandError` in them are PowerShell wrapping cargo's stderr, not errors.

| Command | Result |
| --- | --- |
| `cargo check -p horizon-ui --lib --test sonnet_settings --test reference_settings --test reference_multibuffer --message-format short` (`sonnet-settings-18.log`) | exit 0. The warnings are in `tree_widget.rs`, `navigation.rs`, `menus.rs`, `motion.rs` and `panels.rs` (outside `settings*`); none in `settings*` or the new test. |
| `cargo check -p horizon-ui --lib --test sonnet_settings --target wasm32-unknown-unknown --message-format short` (`sonnet-settings-wasm-8.log`) | exit 0. The test source typechecks for wasm32; it has no wasm runner. |
| `cargo check -p horizon-ui --tests --message-format short` (`sonnet-settings-19.log`) | exit 0, every test source of the package. |

Formatter: `rustfmt --edition 2024 --config skip_children=true` on `settings.rs`, `settings/{page,input,panels,source,draw,menus,state,help}.rs` and `tests/sonnet_settings.rs` only.

Earlier attempts in this task (`sonnet-settings-3.log`, `-4.log`, `-8.log`, and one run after the metrics edit) stopped in other owners' files (`horizon-graphics` effects, `horizon-ui/src/tooling/convert.rs`, `horizon-hidl` lifetimes, `horizon-ui/src/skin*`) while they were being edited. They passed unchanged once those owners' edits compiled. Nothing outside the settings paths was touched.

## Mapping

| C# source | Rust implementation | Status |
| --- | --- | --- |
| `SettingsPage.Keys.cs` (`RowKey`, `RowsWithControls`, `MoveRow`, `MoveSection`, `EnterSection`, `FocusFirstRow`, `FocusNav`) | `settings/input.rs` (`on_key`, `nav_key`, `panel_key`, `row_key`, `row_tab`), `settings/page.rs` (`Focus`, `Stop`, `rows_with_controls`, `row_has_controls`, `stops_showing`, `move_row`, `move_section`, `enter_section`) | Partial. Focus walks the search, the section headings and links, the rows that have something to set and the panels. A row that is turned off is not a stop (C#: `FirstControl()` is null); a row that was turned off with the keyboard on it goes on to the stop after (or before) it where it stands down the page. Home and End on a number, text, secret or vector row are the ends of the line, not row jumps (C#: `typing = control is TextBox`); on anything else they go to the first and last row that has controls. List and pairs rows keep Home and End for the page, their first control is a button. |
| `SettingsPage.Nav.cs`, `SettingsPage.NavParts.cs` | `settings/page.rs` (`nav_stops`, `set_part_collapsed`, `focus_part`, `keep_nav_in_view`), `settings/state.rs`, `settings/draw.rs` | Partial. Part headings and links are separate stops; Left folds a part and moves to its heading, Right opens it or enters the section. Folding is per page unless the host hands pages one `SettingsState` (see below). |
| `SettingsPage.Search.cs`, `SettingsPage.Reveal.cs` | `settings/page.rs` (`set_search`, `search_opened`, `place`, `restore`, `restoring`), `settings/input.rs` (`sync`), `settings/search.rs` | Partial. A search opens a folded part and emptying it folds it again; a part folded by hand during a search stays folded. `place`/`restore` put back section, query and scroll offset. |
| `SettingRow*.cs` | `settings/input.rs`, `settings/edit.rs`, `settings/model.rs`, `settings/draw.rs` | Partial. Typed numbers are clamped and rounded; text that is not a number is `Refused`. Arrow, Tab and Down commit; Escape cancels. Dropdowns open, walk and pick by key. Tooltips come from `Widget::tooltip`, set by hover. |
| `SettingsPage` context menus (`MenuOf`) | `settings/menus.rs`, `settings/input.rs` (`menu_at`, `popup_event`) | Partial. Menu key and Shift+F10 open the focused place's menu; right click opens the same. |
| `SettingsPage.SetPanel` | `settings/panels.rs` (`Panel`, `PanelFocus`, `PanelSlot`, `panel_event`, `merge`, `tick_panels`, `leave_panel_up`, `settle_panel`) | Partial. See "Panels". |
| `FileSectionSource.cs`, `SettingsSections.cs`, `UIPreferenceFile.cs`, `ISettingsSource.cs` | `settings/source.rs` (`FileSectionSource`, `SettingsSections`, `OnMalformed`, `PreferenceFile`, `MemorySource`, `SettingsStorage`) | Partial. See "Writes that fail". |
| `SettingsWindow.cs` | `settings/window.rs` | Partial. Escape closes the window even with a search typed. |
| Row and page sizes (C# reads them from the skin) | `settings/page.rs` (`SettingsMetrics`, `use_theme`, `set_metrics`) | Partial. See "Skin metrics". |
| No C# counterpart: chord capture, keyboard help | `settings/model.rs` `SettingKind::Shortcut`, `settings/input.rs`, `settings/help.rs` (`keyboard_help`) | Rust-only. Chords are compared with `format_chord` and `ShortcutRegistry::remove`. |
| C# tests `SettingsPageTests`, `SettingsNavTests`, `SettingsSectionsTests`, `SettingsWindowTests`, `StorageTests`, `UIPreferenceFile` | `tests/reference_settings.rs` (earlier ports), `tests/sonnet_settings.rs` | Partial. See "Regression sources". |

## What changed in this pass

### Rows with controls and Home/End while typing

`SettingsPage::rows_with_controls` is `RowsWithControls`: visible rows with something focusable besides the reset. In the Rust page that is a row with no `disabled_reason` and not a button-only row with no buttons. Up, Down, Tab, Home, End, Alt+arrows and entering a section use it. The earlier behaviour (a disabled row was a stop) is gone; a disabled row's reason is still shown as its note pill and its menu still opens by pointer.

Home and End on a row that is typed into (`is_typed_kind`: number, whole, text, secret, vector) start the edit and move the caret to the line's start or end, as a C# `TextBox` does. While an edit is open they were already the field's.

### Folding shared across page recreation

`SettingsState` (`settings/state.rs`) is an explicit, cloneable handle the host makes per session (or per window) and gives to each page with `SettingsPage::use_state`. It holds the parts folded down the left, the sections folded away and the sections with advanced settings open. Pages with the same state see each other's changes the next time they lay out (compared by a version number), and a page made later opens as the last was left. Parts a search opened are stored as still folded, so the state is the same before, during and after a search. There is no static: a page given no state keeps its folding to itself, as before, and two hosts' pages never meet.

`SettingsState::forget` is `SettingsPage.ForgetFolding`. The C# `FoldForFirstOpen` (the first page with a part of its own folds the others, once per run) is once per state: a state that has never been used and a page with `home_part` set does it. `SettingsState::set_part_collapsed` lets a host restore what it saved; it marks the state as already opened, so the first page does not fold over it.

Intentional differences from C#: sections folded and advanced settings are shared too (C# keeps only parts process-wide), and the scope is the state the host chooses, not the process.

### Panels

A `Widget` cannot list its children or say where its focus is, so keyboard traversal inside a panel is an additive trait, not a change to `Widget`:

- `PanelFocus` (given with `Panel::focus`): `stops`, `enter(from_end)`, `step(delta)`, `leave`, `searchable`, `key_help`. The page calls `enter` when the keyboard comes in (from below with `from_end`), `step` for Tab, Shift+Tab, Up and Down the panel's widget left unconsumed, and `leave` once the keyboard is elsewhere. Where `step` says no, the key goes on to the page, which walks to the row, panel or section after or before. A panel with no `PanelFocus` is one stop as before.
- `Panel::searched_by(Fn() -> Vec<String>)` and `PanelFocus::searchable` are asked on every search, together with the texts from `Panel::says`, so a list of profiles or extensions that changes is found by what it lists now.
- `EventCtx::blur()` from a panel's widget (an Escape in a nested widget, new in the shared `EventCtx`) leaves the page holding the keyboard, on the panel's link down the left, else on the row above or the search. It does not close the page.
- `SettingsPage::panel_key_help(group)` and `SettingsPage::keyboard_help()` (below) carry the keys a panel says it takes.

An embedded `Ui` as a panel's content can implement `PanelFocus` with `Ui::focus_next`, `Ui::focus_previous` and `Ui::set_keyboard_focus`; nothing in the page does that for it.

### Tab in a real runtime

In `Ui::route_key` Tab goes to the focused widget only when its `wants_tab()` is true, and a Tab the widget leaves unconsumed then moves the focus on. The page asked for Tab only while a dropdown, an editor or a chord capture was open, so in a real `Ui` its own Tab walk (search, sections, rows) was never reached. Now:

- `wants_tab()` is true whenever the keyboard is anywhere in the page, and the page leaves the Tab it can't use unconsumed (off the last row or panel, Shift+Tab from the search).
- A page that gets the keyboard from the widget before it (it sees `ctx.focused` turn true with no place of its own yet) puts it in the search, where the order begins.

Intentional change: the focus ring of a page that is focused but has no place yet is now on the search.

### Keyboard help

`SettingsPage::keyboard_help() -> Vec<KeyHelp>` lists the keys that do something where the keyboard is: the search, the sections, a row by what sets it (including a modified row's Delete), a dropdown, a line being typed into, a chord being captured, a panel (its own keys first). The strings are English written in code (`settings/help.rs`), not `SettingsTexts` (adding a field there would break callers that build one).

Surface: F1 raises the help as a card in the page's bottom right corner, drawn in `paint_overlay` with the page's popup radius and card inset; `overlay_bounds` gives its rectangle (from the page's own text size, no font needed). The next key puts it away and carries on, an Escape that does it is only that, and F1 again toggles; a chord being captured takes F1 as a stroke. `keyboard_help_shown()` says whether it is up. F1 is a Rust addition, C# has no help. `Widget::tooltip` stays the pointer's.

### Layout for large pages

`ensure_layout` already kept per-entry tops and heights and `visible_entries` finds the first entry in sight by halving, so layout and paint only touch what is on screen. What was still done for every change was measuring the whole page again: any value change bumped the layout key, and measuring a row wraps its text.

Now a changed value is recorded as its setting's index (`touched`). If the width, zoom, entries and revision are the same, only the touched rows are measured again and the tops are added up again from the first one. The adding is the same sequence as a full pass, so the offsets are identical to a fresh layout's (the test compares them with `assert_eq!` on floats). A program's `status_of` or `status_action_of` can say something different for any row after any change, so with either set every row is measured again, as before. Width, zoom, search, folding and `invalidate` still measure every row. This changes how many rows are measured per change; it is not measured, and no speed-up is claimed.

### Writes that fail

`SettingsSections::try_kept` is the one place that decides what a file that is there means for a write:

| File | Default (`OnMalformed::Refuse`) | C# |
| --- | --- | --- |
| Missing (`NotFound`) | written new | same |
| Blank (only whitespace) | written new | read as "declares no settings", then recreated |
| Cannot be read at all (sharing violation, rights, not UTF-8) | error, the file is not touched | same (the exception propagates) |
| There and does not read as settings | error `InvalidData` saying where, the file is not touched | recreated, the old text and its other sections are lost |

The last row is the compatibility choice. A hand-edited file with a typo used to be silently replaced by a new one on the next change. The default is now to keep it and tell the host once per reason (`FileSectionSource::save_failed`). A host that prefers the C# behaviour picks `OnMalformed::Replace`, one that wants both picks `OnMalformed::BackUp` (the file's text is written to `<file>.bak` first, an older backup is overwritten). `SettingsSections::try_write` keeps its signature and takes the default; `try_write_with` takes the policy.

`FileSectionSource` keeps the changes whose save failed as a list of changes (`unsaved`: key and value, or removed), not a snapshot of the section. Each attempt reads the file again and puts them on top, so a key edited by hand in the meantime is kept, and the other sections are written from the read just before. `retry_save()` and `reload()` try again; `pending_keys()` lists what waits. What the page shows while a save is waiting is the file's section with the waiting changes on top. A refusal is reported again only when its reason changes. `changed` is called only after a change is in the file, as before.

Known remaining losses: a program that writes the file between the read and the rename of one write still loses its own write (there is no lock, as in C#); a comment the user wrote inside a section is not kept (the file is written again from values, as in C#).

### Skin metrics and the theme hook

`Widget::theme_changed` is implemented for the page. The runtime calls it on attachment and when the effective theme, skin or appearance changes, before layout and events; a host with a page outside a `Ui` calls `SettingsPage::use_theme(&Theme)`, which is the same thing.

`SettingsMetrics` holds what the page measures, paints and finds the pointer by: control height, row gap, body and help text size, `radius` (fields, buttons, hover pills), `popup_radius` (the dropdown's list and the keyboard help), `card_radius` and `card_inset` (choice cards), `icon_scale` (the reset arrow). Three layers are kept apart:

1. the page's own defaults (the constants it always had);
2. `theme_metrics`, made by `SettingsMetrics::from_theme` from the theme and the defaults only, every time a theme arrives, so a theme set again, or another one, never builds on what an earlier one said (nothing compounds; zoom is applied at use and is separate);
3. `MetricOverrides` (raw `Option<f32>` per size), set with `set_overrides` (some sizes) or `set_metrics` (all, a value that is not a number above zero counts as none) and cleared with `reset_metrics`. A theme change never touches them.

`metrics()` is override, else theme, else default; a change lays the page out again (`revision`), a theme that says the same does nothing. Layout (control height, row gap, text sizes, card inset in the choice cards' text) and paint and hit testing read the same fields. The reset arrow's size follows `icon_scale`; funnel, close and chevron shapes are unchanged and have no theme size.

Widgets the page holds itself are not in the runtime's tree, so the page passes the theme on: to each panel's widget when the theme comes, to a panel made later (`set_panel` gives it the page's last theme), and to the context menu when it opens and while it is open. Nothing is dispatched twice, since the runtime already tells nodes in its own tree.

Not mapped: `toggle_size`, `button_padding`, `progress_inset`, `pane_header_height` (the page has no control of those kinds).

## Terminal feature switches (`settings/terminal_features.rs`)

What the C# side defines: only one of the four switches is a Horizon setting. `terminal_minimap` (a flag, default **true**) is in `Horizon.Terminal/Hosting/TerminalSettings.cs` and listed under "Display" in `TerminalSettingsForm.cs`. Ligatures (`TerminalLigatures.Shape(..., enabled)`), splitting ligatures at the cursor (the editor's `SplitLigaturesAtCaret`) and smart blocks are parameters or properties the application sets; no Horizon setting key, section or default exists for them. Their names, section and defaults are therefore the application's decision. The binding offers suggestions and lets the application change each of them once.

`TerminalFeatureSettings` (also `FeatureKeys`) is a value the application keeps next to its page. It registers nothing globally and does not depend on Hex or on any application key.

- `new()` has the keys `terminal_minimap`, `terminal_ligatures`, `terminal_split_ligatures`, `terminal_smart_blocks`, the group "Terminal · Features" and the defaults the C# minimap has (minimap on, the other three as `FeatureSettings::default()`). The pane's own `FeatureSettings::default()` has the minimap off, so the binding's defaults differ from the pane's on purpose; `with_defaults(FeatureSettings)` chooses the other.
- `group(..)`, `with_keys(FeatureKeys)`, `with_defaults(..)` change the group, the key names and the defaults.
- `settings()` gives four `SettingKind::Flag` settings (for a `FileSectionSource` or `MemorySource`), `defaults()` their default values, `source(section)` a ready `MemorySource`, `owns(key)` says whether a key is one of the four.
- Readback: `read_page(&SettingsPage)`, `read(get)` and `read_over(base, get)` give a `FeatureSettings`. `read_over` keeps the base's `shell_quoting` (not a setting).
- Changes: `apply_event(&SettingsEvent, &mut FeatureSettings) -> bool` and `apply_events(&[SettingsEvent], ..)` take `Changed` and `Reset` for the four keys and return true only when the value really changed, so the application calls `apply_features` only then. Other events and keys are ignored.

Not done: `shell_quoting` has no setting (an application choice: drop handling follows the shell); persistence follows whichever source the application gives the page.

## Localization (`settings/said.rs`, `tests/settings_localization.rs`)

The page shows its authored texts in the active language (`crate::localization`, the language the `Ui` enters around measure, paint and event; `Ui::set_locale` and `Ui::set_strings`), where the C# `UIComponent.Resolve` does: a text is a key only when it starts with `@` (`@@` is one `@`), a key with no entry is shown as written. The authored text is never replaced: `UiSetting`, `SettingsTexts`, the title and the stored values keep `@key`. `said::resolved` borrows plain text (no allocation) and allocates only for a translation.

Reference evidence (C#, paths under `horizon/`), which decides what is resolved:

- `Horizon.UI/UICompositor.cs` `Resolve` (the UI's `Strings` first, then `Horizon.Content/Localisation.Resolve`), `Horizon/Content/Localisation.cs` `Resolve` (`@` plus a key, `@@` escape, a missing key is the text), `UIComponent.Interaction.cs` `Resolve`.
- Resolved by the components the page puts its words in: `Label.cs` (a row's name and sentence, the title, the found count, the nothing-found line, a section's link), `Button.cs` (a row's buttons, the chips, the advanced disclosure, clear search, the status action), `TextBox.cs` (placeholders: the search, a text row, a pair's two boxes), `Dropdown.cs` (the face and the list), `SettingRow.Controls.cs:260` (a choice card's label), `UITooltip.cs:188` (every tooltip, by the compositor).
- Not resolved in C#, so not here: `Popups/ContextMenu.cs` and `MenuBar.cs` draw their items as written (no `Resolve` in them, so `settings/menus.rs` and `menus.rs` are unchanged), part headings (`SettingsPage.NavParts.cs` paints `Part` with `list.Text`), section headings (their text is `[b]...[/b]`, which does not start with `@`), a key chord's caps, a typed or stored value, and anything a search reads.
- Search: `SettingsPage.Rank.cs` and `SettingsPage.Search.cs` read `Title`, `Help`, `Group`, `Keywords`, `Key` and the choices as authored, and `Says` reads a panel's `Label.Text` and `Button.Label` raw. The Rust search does the same, so a word of a translation finds nothing and a word of the key does.
- Shortcut display: a chord's caps and the "Press a key" prompt: the caps are formatted key names (not texts); the prompt is `texts.press_a_key`, a label, resolved.

What is resolved here: `draw.rs` (the title row, the search placeholder, chips and reset-all, the advanced disclosure, clear search, the nothing-found line and its button, a row's name for painting, its width and the reset arrow's place, a row's note, buttons and their sizes, the dropdown's face and list, choice cards, the add-item, pair and text placeholders, the status action), `page.rs` (a row's sentence, the chosen choice's line, the status and its action in `text_block`, the found and nothing-found texts, the chips), the links down the left. Measure, paint, clipping and hit testing read the same function: a row's sentence is kept resolved in `TextBlock::help_text` and its lines are ranges of it. The layout cache remembers the language it was measured in (`LayoutCache::locale`, `Locale::same`), so a language change lays the rows out again with no edit to the page.

Left as authored on purpose: tooltips (the compositor resolves them as C# does, a text built from a template is resolved whole, as C# does), the menus of the page, the keyboard help of this port (no C# counterpart, English only). `settings/window.rs` has no text of its own.

Differences from the C# kept: a chip's width in C# (`FitChip`) is measured on the unresolved text, here on the shown text, as asked; a link with a count written after it is not resolved in C# (`Text = name + count`), the page's links carry no count.

Tests (`tests/settings_localization.rs`, 6): the page with its texts as keys in a language paints the same quads as the page with the translations written out, and goes back with `set_locale(None)`, `set_strings` and `set_strings(None)` (a layout measured before the language was set is measured again); each text on its own (name, sentence, first choice, button, text placeholder, search placeholder); the second choice and the list's width with the list open; a search over the authored texts; a value that starts with `@` and `@@`. The title row is only painted with a close control, so the title is checked in its own test (`the_title_with_a_close_control_is_what_the_language_says`, quad count with `show_close`, with the key, in a language and back). Run on the shared C target (`C:\\Users\\bogdan\\AppData\\Local\\HorizonNativePhase1`, jobs 3, incremental off): `cargo test -p horizon-ui --all-features --test sonnet_settings --test reference_settings --test settings_localization`: 46 + 47 + 5 passed, 0 failed (log `settings-loc-test-7.log` there); `cargo check -p horizon-ui --lib --test sonnet_settings --test reference_settings --test settings_localization --target wasm32-unknown-unknown --message-format short`: exit 0, nothing in `settings*` (`settings-loc-wasm-2.log`). An earlier attempt failed to build in other owners' `editor.rs` and `editor/annotations.rs` and was retried unchanged.

## Phase 1 runtime baseline (`cargo test --workspace --all-features --no-fail-fast`)

The baseline (`target/astra-integration/native-baseline/all-failures.tsv`) had one settings row: `sonnet_settings.rs` `a_section_of_only_a_panel_is_entered_from_the_sections_and_found_by_what_it_says` (`reference_settings.rs` had none; 47 of 47). The test had been written from the code and never run. Tracing it against the C# found one expectation that was right and a Rust difference from the C# (fixed), and one expectation that was stale.

### Evidence from the C# (reference), paths relative to `horizon/`

- **Order of the sections and where a panel-only section is.** `Horizon.UI/Components/Controls/Settings/SettingsPage.cs`, the build of the sections (`groups = settings' groups, then panels' groups, Distinct()`, a stable sort by `GroupOrder` when the program has one, a heading, `AddNavLink` and the rows for each group in that order). A section that is only a panel is last in the body unless a setting names its group or `GroupOrder` puts it elsewhere. `SetPanel` is documented "after the settings' own sections unless a setting is in the same one".
- **The left list is in the order of the page, one heading per run.** `SettingsPage.Nav.cs` `AddNavLink`: a heading is made whenever `navParts[^1].Part != top`, that is when the part of the section before differs, so a part whose sections are not together (here Editor, Terminal, Editor) has a heading over each run; `OrderNav` keeps `navParts` as made unless a search is ranking; `NavStops` is, for each heading showing, the heading then its visible links; `SettingsPage.NavParts.cs` `PartsShown` is one entry per heading (so it can repeat a part). Folding is by the part's name (`collapsedParts`), so both headings of a part fold together.
- **End and Home on the left list.** `SettingsPage.Nav.cs` `LinkAtEnd` (called for Home and End from `SectionLink`, `PartHeading` and the Commonly used link): Home is the Commonly used link while it shows, else the first visible link; End is the last visible link (`VisibleLinks()` is links only, headings are not counted), and with none showing nothing happens. Up and Down (`MoveLink`) go along headings and links.
- **Programmatic filtering and the keyboard.** `SettingsPage.cs` `Find(text)` only sets the search text and calls `Filter`; it moves no keyboard focus (callers that want focus in the search call `search.Focus()` themselves, as `ClearSearch` does in `SettingsPage.Search.cs`). `SettingsPage.Search.cs` `Filter` sets a panel's `Visible` to `words.All(word => group name contains it || Says(content, word))` (also `InSection`, and false for `@modified`, `@common`, `@id:`). The C# tests that cover it, `Horizon.Tests/UI/SettingsPageTests.cs` (`At_section_leaves_only_the_sections_with_the_word_in_their_name_and_hides_the_panels_of_the_rest`, `A_panel_isnt_found_by_what_a_hidden_part_of_it_says`, `A_panel_isnt_found_by_a_sentence_down_in_its_list_only_by_its_headings_its_buttons_and_what_it_opens_with`), assert visibility of the panel only. `Horizon.Tests/UI/SettingsNavTests.cs` covers folding and `PartsShown`. No C# test asserts keyboard focus after `Find`, and there is none for End or Home on the left list.

### What changed

1. **Rust difference from the C#, fixed** (`settings/draw.rs` `nav_items`, `settings/page.rs` `nav_runs`, `nav_links`, `heading_run_of`, `groups_count`, `parts_shown`, `Focus::Part(part, run)`, `Chrome::NavPart(part, run)`, `settings/input.rs`). The left list had one heading per distinct part, with all of its sections under it, so a panel-only section put after another part's sections was listed under the first heading and the list was not in the page's order. It now has a heading over each run of sections of one part, in the page's order, as `AddNavLink` does; a heading's count is its own run's; the keyboard tells two headings of one part apart by `(part, run)`; folding is still by the part's name; `SettingsPage::parts_shown()` is `PartsShown`. The test's original expectation (End on the panel's section) was right and is back, with a new assertion that `parts_shown()` is Editor, Terminal, Editor.
2. **Home and End on the left list, Rust difference from the C#, fixed** (`settings/input.rs` `nav_key`). They went to the first and last stop, headings included; they now go to Commonly used (Home, while listed) or the first link, and the last link, as `LinkAtEnd`, and do nothing with no link showing. `the_sections_down_the_left_are_walked_heading_and_link_alike` had Home on a heading; it now expects the first link, then Up to the heading and the search, and has the last part folded (End is still the last link showing) and every part folded (neither moves).
3. **Stale expectation, kept and justified** (`a_section_of_only_a_panel_is_entered_...`): after `set_search("language")` the test expected the keyboard to leave the panel. The panel is still shown, and `Find` in the C# moves no focus, so the test now expects it to stay. Reference evidence: the C# `Find` and `Filter` above. Rust-specific design, not from the C#: when a search hides the panel the page drops its own `Focus::Panel` (the C# has no such state; its framework focus is not in the settings sources). The test asserts it (`set_search("bell")` leaves no focused panel), and it is a stronger test than before.
4. A defect found on the way, in my own file: `settings/draw.rs` had double-encoded text (`Â·`, `â€º`, `â€¢`), so the nav labels never lost their part's name (`Text` was drawn as `Editor · Text`), the breadcrumb separator and the secret field's dots were wrong. They are the real characters now.
5. New test `a_part_split_by_another_has_a_heading_for_each_run_and_the_keyboard_tells_them_apart`: two headings for Editor, Home, End, Up and Down along them, Left on the panel's link folds the part and the keyboard goes to its own run's heading, Right opens it.

### Not from the C# (Rust-specific design, stated)

The heading of a part is always listed, even when a search leaves nothing in the part (the C# hides a heading with no section showing); this was the case before this pass and is unchanged.

### Reruns

Shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`:

```
cargo test -p horizon-ui --all-features --test sonnet_settings --test reference_settings
cargo check -p horizon-ui --lib --test sonnet_settings --test reference_settings --target wasm32-unknown-unknown --message-format short
```

Native (`target\\sonnet-settings-test-6.log`): `reference_settings` 47 passed, `sonnet_settings` 46 passed, 0 failed, 0 ignored (was 44 passed and 1 failed in the baseline). Wasm check (`target\\sonnet-settings-wasm-8.log`): exit 0, no warnings in `settings*`. Remaining settings failures: none known. The new behaviour (a heading per run, Home and End as `LinkAtEnd`) is covered by tests that have run; the C# side has no test of either, so the evidence for them is its source.

## Regression sources: `tests/sonnet_settings.rs`

46 tests, `Driver` gives real `Event` values to `Widget::event` and `tick`; one goes through a real `Ui` (`tab_in_a_real_ui_walks_the_whole_page_and_moves_on_after_its_last_row`: a text box, the page and a text box, `Ui::update` with Tab presses, asserting where `Ui::focused` and the page's own place are after each). Nothing opens a window or reads the person's files; files are in memory. Groups:

- Tab, Shift+Tab, arrows, `/`, Ctrl+F, Alt+arrows, Ctrl+Page, the sections' keys, folding and what a search opens.
- Number typing, clamping, cancelling and refusing; commit by arrow or Tab; dropdown and chord capture; Home and End on a line and off it; rows with no controls skipped and a row turned off under the keyboard.
- Menus from the keyboard on a row, a section, a part and the search.
- Panels: one stop, a panel of only a panel, a panel with `PanelFocus` (entered from above and from below, walked, left, searched by what it lists, its key help), a widget that blurs.
- Folding state: shared by two pages, not by a page with none or another state, a search not stored, `forget`, first open once, a restored state.
- A page of 3000 settings in 60 sections: End, Home, Alt+Down across all sections, reveal far down, typing in a far row, and the layout after a value that makes a row taller compared with a fresh layout of the same values (with and without a status hook).
- Writes: unreadable file kept, malformed file kept and then written over the fixed one with the hand edits kept, refused write plus a hand edit, the three policies, blank and missing files.
- File round-trips, the legacy file read as the terminal section, `PreferenceFile` paths, `place`/`restore`, the window's Escape.
- `SettingsMetrics`, `use_theme` and its effect on the section offsets; a live page in a `Ui` following `set_theme` (same theme twice, another, back, explicit overrides kept, `reset_metrics`); `theme_changed` on a laid out page moving the rows and back; panels given the theme, also when made later; F1 help.
- Keyboard help by place.
- The terminal switches (`TerminalFeatureSettings`): the four flags and their defaults, read back from a page, followed through changes and resets, renamed keys and defaults, a file round trip, `shell_quoting` left alone.

Historical: these tests were first written and only compiled, so their expectations (focus order, the numbers a number is clamped to, scroll offsets relative to each other, menu labels, the exact texts in the help) came from reading the code and the C# source. They have since run (Phase 1 baseline and the reruns in the sections above and below); the two expectations that did not hold are accounted for in "Phase 1 runtime baseline".

## Intentional differences, kept from earlier

- Folded parts are per page unless a `SettingsState` is shared (above).
- Tab order is search, sections, rows and panels, then off the page; Shift+Tab from the first stop goes to the sections, then the search.
- A disabled setting's reason is a note pill; a `StatusAction` can be pressed while its row is disabled.
- `PreferenceFile::has_extension`: `.settings` counts as having an extension; `file.` does not.
- Exact-Shift chord removal in `commands.rs` (earlier task) is preserved.

## Shared dependencies and requests

Used: `crate::menus::ContextMenu`, `crate::commands::{MenuModel, MenuItemModel, ShortcutRegistry}`, `Widget::{tooltip, wants_tab}`, the `pub(crate)` `EventCtx` accessors including the new `wants_blur`, `horizon_hidl::write_value` and `horizon_input::Key::Menu`. Nothing outside `settings.rs`, `settings/**`, `tests/sonnet_settings.rs` and this note was changed.

What needs a change in the shared `Widget` or `Ui` (nothing was done about these here):

1. ~~A theme in `Widget::measure`, `event` and `tick`~~: answered by `Widget::theme_changed`, implemented here. Left open: a widget made privately by another widget is not in the runtime's tree, so each owner passes the theme on by hand (the page does for panels and its menu).
2. **A focus-entered notice with its origin**: `InputEvent::Focus` at widget level is the window's, and `Event::Focus(false)` is the only widget-level loss. The page guesses a gain from `EventCtx::focused` turning true, and cannot tell Tab from Shift+Tab from a click, so it always enters at the search. A `FocusGained { from: Tab | ShiftTab | Pointer | Api }` event (or `EventCtx::focus_origin()`) would let it enter at the last stop for Shift+Tab.
3. **Child enumeration for a widget that embeds other widgets** (`Widget::focus_stops` or an embedded `Ui` handle exposed through the context): `PanelFocus` replaces it for panels only, and each program that embeds a `Ui` must implement it by hand.
4. **Tooltips on keyboard focus**: `Widget::tooltip` is only asked about the widget under the pointer. The page can say what a focused row means (`keyboard_help`, the number's range) but the host does not show it on keyboard focus.
5. **A read-and-replace file primitive** in `SettingsStorage` (compare the text read with what is on disk at the rename) would close the one remaining window described under "Writes that fail"; it needs a platform change in `DiskStorage` and a way for the memory storage to model it.

## Residual gaps

- The keyboard help is English only, and a host that wants it in a status line uses `keyboard_help()` itself.
- No localisation of the new strings (`KeyHelp`, the failure notice, the metrics names).
- Layout is measured whole whenever width, zoom, search, folding, panels or status hooks change; off-screen rows are measured, only the work after a single value change is smaller.
- `SettingsState` does not persist to disk; saving and restoring it is the host's, with `collapsed_parts`, `folded_sections`, `advanced_sections` and `set_part_collapsed`.
- Panels with several places are walked only if the program writes a `PanelFocus`; no panel in the repository does.
- The part of C# `SettingsPageTests` that reads rendered rows and layout through real controls is not portable to this page, which paints rows itself.
- Nothing has run: every behaviour above is unverified at runtime.
