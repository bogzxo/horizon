# Control geometry: TextBox button, Dialog body, motion and focus, scripted control properties

Reference: `Horizon.Testing/Checks/UIPartsCheck.cs` ("textbox: the button is in the box…", "dialog: it has a body
between its text and its buttons…"), `Horizon.UI/Components/Controls/TextBox.cs`, `Button.cs`, `Label.Selection.cs`,
`Horizon.UI/Components/Popups/UIDialog.cs`. Rust: `crates/horizon-ui/src/{controls,dialogs}.rs`, tests in
`crates/horizon-ui/tests/control_geometry.rs` (compiled with `cargo check -p horizon-ui --tests`, native and
`wasm32-unknown-unknown`; not run).

## Added public API (additive, no constructor changed)

`controls::TextBox`

```rust
pub fn with_button(self, label: impl Into<String>) -> Self;
pub fn set_button(&mut self, label: impl Into<String>);
pub fn button_label(&self) -> &str;
pub fn has_button(&self) -> bool;
pub fn set_button_on_right(&mut self, right: bool);
pub fn button_on_right(&self) -> bool;
pub fn set_button_width(&mut self, width: f32);            // 0 = as wide as the box is tall
pub fn button_width(&self) -> f32;
pub fn button_bounds(&self, bounds: Rect) -> Rect;          // C# ButtonBounds, Rect::ZERO without a button
pub fn button_hovered(&self) -> bool;
pub fn button_pressed(&self) -> bool;
pub fn content_bounds(&self, bounds: Rect) -> Rect;         // where the text goes, beside the button
pub fn set_text_scale(&mut self, scale: f32);  pub fn text_scale(&self) -> f32;
pub fn set_max_length(&mut self, length: usize);  pub fn max_length(&self) -> usize;
```

Pressing the button emits `Action::Pressed` (typing still emits `Action::Changed`).

`controls::Button`: `set_label_scale(f32)`, `label_scale()`, `set_align(&str) -> Result<(), String>`,
`set_align_origin(Origin)`, `align()`. `controls::parse_origin(&str) -> Option<Origin>` (case, `_`, `-` ignored).

`controls::Label`: `selectable()` builder, `selection()`, `selected_text()`, `set_selection`, `select_all`,
`clear_selection`, `word_range_at`, `line_range_at`, `hit_test_char(&Font, Rect, Vec2)`, `plain_text()`.

`dialogs::Dialog`

```rust
pub fn with_body_size(self, size: Vec2) -> Self;
pub fn set_body_size(&mut self, size: Vec2);
pub fn body_size(&self) -> Vec2;
pub fn body_rect(&self, font: &Font, container: Rect) -> Rect;   // Rect::ZERO without a body
```

`card_rect` and `button_rects` include the body: the card is `body.y + gap` taller, and at least `body.x + 2 * pad` wide.
The rect is for the widgets of the body, which the host adds as children of the dialog and places there.

`dialogs::Dialog` (motion and keyboard)

```rust
pub fn is_closing(&self) -> bool;          // on its way out: painted, takes nothing (hit_test_visible is false)
pub fn is_animating(&self) -> bool;        // the card is moving in or out
pub fn set_body_tab_stops(&mut self, stops: bool);   // the body has widgets that take Tab
```

The dialog emits `Action::Custom("dialog.closed")` once, from its next tick after it is gone: after its way out, or at
once when motion is reduced. The host then un-modals or removes it (see Focus below).

`controls::Button` (C# `Danger`, `Tone`, `Tinted`, `Indicator`, `Animated`, `Selected`)

```rust
pub fn danger(&self) -> bool;  pub fn set_danger(&mut self, bool);
pub fn tone(&self) -> Tone;    pub fn set_tone(&mut self, Tone);  pub fn set_tone_name(&mut self, &str) -> Result<(), String>;
pub fn tinted(&self) -> bool;  pub fn set_tinted(&mut self, bool);
pub fn indicator(&self) -> ResizeEdges;  pub fn set_indicator(&mut self, ResizeEdges);
pub fn set_indicator_name(&mut self, &str) -> Result<(), String>;      // "left", "right, bottom", "horizontal", "all", "none"
pub fn animated(&self) -> bool;  pub fn set_animated(&mut self, bool);  // true unless told
pub fn selected(&self) -> bool;  pub fn set_selected(&mut self, bool);
pub fn press_scale(&self) -> f32;  pub fn press_depth(&self) -> f32;    // the squeeze and the label sink, 1 and 0 at rest
controls::{parse_tone(&str) -> Option<Tone>, tone_name(Tone) -> &'static str, edges_name(ResizeEdges) -> String}
```

`controls::Toggle`: `set_label_scale(f32)`, `label_scale()` (C# `lbl_scale`; factor of 14 px, 0 = default).
`controls::Slider`: `handle() -> &str`, `set_handle(impl Into<String>)`, `controls::DEFAULT_SLIDER_HANDLE`
(`"slider_handle"`, C# `HandleStyle`).
`controls::Label`: `code_language() -> Option<&str>`, `set_code_language(&str)` (white space is none),
`wrap_around() -> &[WidgetId]`, `set_wrap_around(Vec<WidgetId>)`, `wrap_areas() -> &[WrapArea]`,
`set_wrap_areas(Vec<WrapArea>)` (`horizon_graphics::WrapArea`, screen space).
`dialogs::ColorPicker`: `set_intensity(f32)` (C# `Intensity`: finite clamps to 1..4, anything else is 1).

## C# evidence and what follows it

- `ButtonBounds`: width `min(ButtonWidth > 0 ? ButtonWidth : Bounds.Height, Bounds.Width * 0.5)`, at the left or right
  end, full height. Same here. The text slot is the padded box narrowed to 4 units from the button. The face is the
  button inset 3 units, lit while the pointer is over it, the control colour at 35% otherwise (hover and press are the
  Rust theme's `hover` and a 12% darkening, C# has no pressed look).
- The press does what the button does when it is made (`OnPointerDown` → `PressButton`), not on release. The rest of
  the gesture belongs to the button: no caret, no selection, no drag.
- A disabled box (`enabled == false` or a disabled ancestor) has a dead button.
- The measured width of the box grows by the button's width, so a layout that sizes by measure leaves the text the room
  it had.
- Cursor: a hand over the button, the text cursor elsewhere.
- Dialog body: C# `Body` is a `StackPanel` between the message and the buttons, left aligned, spaced by the card's
  spacing. Here the dialog is one widget, so the body is a measured slot (the host gives its size, the card grows by it)
  and `body_rect` says where it is. Its width is clamped to the card's inside.

## Dialog keyboard, focus and motion

- **Focus** is the runtime's modal facility, nothing of its own: the host calls `Ui::set_modal(dialog, true)`, the
  runtime remembers who had the keyboard, gives it to the dialog and hands it back when the dialog is un-modalled,
  hidden or removed (`dialog.closed` is the moment to do that). A dialog that was picked is not focusable any more, so
  the keyboard is nowhere until then.
- **Tab trap.** Buttons go from the leftmost (the last choice) to the rightmost (the first). With no body, Tab goes
  round them and never leaves the dialog. With `set_body_tab_stops(true)` it leaves at either end for the body's
  widgets (children of the dialog, the runtime's modal-scoped walk) and comes back at the end the way it came: the
  dialog hears Tab through `Widget::shortcut` while a body widget has the keyboard, so forward comes in at the leftmost
  button and backward at the rightmost. A modal opening, or a press, still starts on the default button.
- **Motion** (C# `PlayIntro`, `Start*Intro`, `Close`): modal fades in (card 0.18 s, shade 0.16 s); sheet slides 18 up
  from 0.97 scale on a spring (0.26); popover scales from 0.96; palette from 0.97 and 8 down; going out is a spring
  (0.18) to 0.965, 6 up (14 down for a sheet) and out. The scale, lowering and fade are painted about the resting
  card; `card_rect`, `button_rects` and `body_rect` are always where the card rests, so what the pointer hits and
  where the body is do not move. A dialog on its way out takes no pointer. Reduced motion (`Appearance::reduce_motion`
  or the tween policy) puts it where it goes at once, there is no way out, and `dialog.closed` still comes.
- The body's child widgets are not moved by the intro or the way out (they are not part of the dialog's canvas).

## Scripted properties (`scripted-properties.md` gaps)

Button `danger`, `tone`, `tinted`, `indicator`, `animated`, `selected`; Toggle `lbl_scale`; Slider `handle`; Label
`code_language`, `wrap_around`; ColorPicker `intensity`. C# paint ported (`Button.cs` `Paint`/`PaintFlat`/
`PaintTintedPill`, `UISkinTokens.ResolveTone`):

- Filled (primary or danger): fill is the danger colour, else the tone colour, else the accent, held down is 85 %
  brightness, lit is 12 % towards white; off, it falls to the control colour. Label ink is the one that reads.
- Tinted (not filled, enabled): pill of the tone (accent for neutral) at fill 13 % / 22 % lit / 28 % pressed and
  outline 32 % / 50 %; chosen it is 18 % (26 % lit) with a 45 % outline. Indicator: 2 px edges in the text colour at
  85 %, only while selected and enabled.
- Animated: pressed squeezes to 97.5 % about the middle and the label sinks 2 px, on the `INTERACTIVE` spring, a press
  with the keyboard bumps (velocity −0.35). The pressed look needs the pointer to be on the button (C# `IsPressed &&
  IsHovered`); this tracks it from the pointer events of the press.
- Slider handle: when the skin has art for the name it is drawn at the art's size on the value, with a ring while lit.
  Without art the round knob stays.
- Label `code_language`: a bare fence of the markdown is read as the language (the source given to the markdown reader
  is changed, the text that is selected and copied is not). Wrap-around: plain wrapped text goes round the areas by the
  C# `RoomAt` rule (room before the shape worth 5 lines, else after it, 0.4 line gap), every row on its own; measure
  uses the bounds of the last paint, one frame behind, as C# does.
- `Theme::radius` is the corner radius of Button, TextBox and NumericBox.

## Theme metrics (`Widget::theme_changed`)

`Widget::measure` and `EventCtx` take no theme, so a metric reaches measuring, hit testing and painting only through
`theme_changed(&Theme)`, which the runtime calls on attach and on every effective theme, skin or appearance change
before layout and events. Each widget keeps the *derived* value in a private field and the caller's *raw* value apart,
and derives from the base constant every time, so a repeat or a change never compounds:

- `body_px = theme.text_size(14, Body)` on Button, TextBox, NumericBox, CheckBox, RadioButton, Toggle and OptionPicker;
  `text_scale` / `label_scale` stay what the caller set and multiply it (`px = body_px * scale`, scale 0 is 1).
- Button and OptionPicker padding is `theme.button_padding(12, 6, 12, 6)`: measure, label area and hit area agree.
- Toggle track height is `theme.toggle_size(20)` (at least 8), width 1.8 times it, knob 4 less than the track.
- ProgressBar inset is `theme.progress_inset(0)`: the fill, ghost and segments go in the inset, the frame stays full.
- NumericBox forwards to the TextBox inside it (it is not in the runtime's tree).
- Dialog: heading `theme.text_size(18, Heading)`, message and button labels `text_size(14, Body)`; the card size, the
  button rects, the body rect, the paint and the hit rects all read the same two private values, so they agree.
  `Dialog::set_text_scale` is the caller's raw factor of them (0 = the theme's alone), kept through any theme.
- ColorPickerDialog: title `text_size(16, Heading)`, button labels `text_size(14, Body)`, the card and picker rects use
  the same title size; it forwards to the ColorPicker inside it (not in the runtime's tree).
- ColorPicker: readout `text_size(11, Caption)`, row label `text_size(12, Caption)`, hex text `text_size(13, Body)`,
  with `set_text_scale` as the raw factor. The rows are fixed, so the text is held to the room of its row (16 px for
  the readout, 22 px for the label and the hex box) and the picker's own size never changes with the theme.
- Slider has no text (only the track and the handle), so it has nothing for the text roles; its handle is art or a
  round knob of fixed size. Not themed: `Label.size` (a public caller value, left raw).

## Differences

- **Button press takes the keyboard away** as C# `Unfocus()` does: the press calls `EventCtx::blur()` after emitting,
  the runtime lets go of the keyboard and the box gets `Focus(false)` (a composition is cancelled, the selection stays).
- **No keyboard path to the button**, as in C# (it has none).
- **Scales are factors** of the default size (1.0), there is no skin text scale to be absolute against.
- `max_length`: the limit counts UTF-16 units and stops at whole graphemes, a default of 64 and 0 blocking
  insertion, as C# does (set by another owner before this change, kept).

## Tests (`tests/control_geometry.rs`, ported, not run)

Button side, width, clamp and removal; text slot beside the button; real pointer press on the button (hover, pressed,
one `Pressed`, no caret move, release is no press); a press that began on the button stays its own when dragged off;
disabled box; measure grows by the button; text scale and UTF-16 max length; undo of a selection replaced by typing;
origin names; dialog body between text and buttons and the card growing by it; label double click, triple click,
copy and Escape.

Added with the dialog and property work (real `Ui`, real pointer and keys): a press on the button lets go of the
keyboard once, keeps the selection, cancels a composition and the box takes the keyboard back from a press in its text;
dialog Tab ring with no body (`2,1,0,2` forward, `0,1,2` back), with a body (leaves and comes back at the end it
went), modal focus handed to the dialog and back to the box after `dialog.closed`, rects equal while it moves, no hit
while closing, reduced motion with no way in or out and `dialog.closed` still sent, a sheet's intro; Button names,
errors and getters, the squeeze while held and none when `animated` is off; Toggle label scale; Slider handle name and
an unchanged drag; ColorPicker intensity clamps; Label `code_language` and wrap-around storage. Unit tests in
`controls.rs`: fence rewriting (bare, named, tilde, CRLF) and rows going round a shape. The tests that change the
motion policy take turns through a lock because it is the process's.

Pickers, theme and chooser: OptionPicker half/key steps with wrap and the actions, text scale and an off picker; the
hex box keeps the pointer until the release outside and leaves no text cursor; ColorPickerDialog confirm (alpha and
intensity kept), cancel, and Enter / Escape through the runtime; `theme_changed` on Button, Toggle, CheckBox, TextBox,
NumericBox and OptionPicker grows them, a repeat changes nothing and the plain theme gives the defaults back; raw
scales survive; `Ui::set_theme` is what a button is measured with; `entry_at_point` row by row, scrolled and
half-scrolled, with a press picking the same entry; `take_outcome` once.

Real `Ui::update` with a probe widget behind (it writes down every press, release and wheel it gets, and a control
shows it does see them when nothing covers it): a modal Dialog keeps all three from it over the probe, on the card and
in its padding, while it is up and during its way out (presses, releases and wheel every frame of it); the keyboard
stays the dialog's; `Submitted`, `dialog.choice:` and `dialog.closed` come once each and not again; un-modalled, the
keyboard goes back to the probe. A press outside a popup dismisses it, and neither that press nor its release reaches
the probe (found while writing it: the dismissing press did not capture, so, with the popup no longer hit, its release
went to the widget behind; `Dialog` and `ColorPickerDialog` now capture it). Theme text of Dialog, ColorPickerDialog and
ColorPicker: geometry grows, a repeat changes nothing, the plain theme gives it back, raw scales stay.

## Pickers and the chooser

- **ColorPicker hex box** now captures the pointer on a press, as the shade, hue, alpha and intensity do; the release
  outside the picker reaches it, `held` is cleared and the cursor is no longer stuck on the text cursor.
- **ColorPickerDialog** consumes a press, release or wheel anywhere on its card (title, padding), so nothing behind a
  modal one receives it. A click outside a popup still cancels. Confirm keeps the HDR intensity and the alpha
  (`picker.color()`); the `Submitted` hex is the clamped one, as C# `ColorToHex`; cancel puts the original back.
- Reviewed against C# and unchanged: shade/hue clamp (0.999), alpha, intensity, original swatch, `color_from_hex`.
- **OptionPicker** (C# `Selector`) gained `text_scale` (raw, as above); a press on the left half steps back, the right
  half on (wrapping), keys Left/Down and Right/Up/Enter/Space, `Selected`, `Changed`, `Submitted(value)`.
- **FileChooser::entry_at_point(bounds, point)** is the entry (index into `entries()`) under a point: inside the list
  body only (not the title or the header), by the scroll and the stretch the list has now, none past the last row or
  when shut. A press and the cursor use it, so what is hit is what is painted (the cursor had left the stretch out).
  **FileChooser::take_outcome()** hands the outcome over once (`reopen` clears it too).

## Residual gaps

- The dialog's body widgets stay put during the intro and the way out. A dialog that is picked has no focusable widget
  until the host un-modals it, as the runtime sees it.
- Button: no art path (skin regions `button`, `button_pressed`, `button_hover`, `_flat` styles), no icon, no surface
  context for the 94 % translucent fill, no `SuppressSelectionFill`; "selected" does not follow the navigator's
  selection, only `set_selected`. Slider: the track has no art and the fallback handle region is not tried.
- Label wrap-around: only plain wrapped text (markup and markdown go on wrapping as before); selection and hit
  testing of shaped text still use the unshaped layout; `wrap_around` keeps the ids only, the host (scripts or the
  runtime, which know a widget's bounds and its wrap shape) must turn them into `WrapArea`s each frame, so the text
  follows them one frame behind. A code language only changes fences, it needs `horizon_syntax` to know the id.
- The modal tests check a Dialog through the real `Ui`; the same for a ColorPickerDialog is only by its code
  (consuming on the card, capturing the dismissing press).
- `Widget::measure` still has no theme: a widget measured before its first `theme_changed` uses the base constants.
- `spr_scale` (Button, Toggle) is C# `UIComponent.Scale`, a property of every component. It is not in these files:
  the layout `Style` or runtime owns it (the squeeze here is separate and drawn inside the button).
- TextBox word selection (double click, then drag by whole words) is ported (`grapheme_run` = C# `RunAt`); a triple
  click has no C# counterpart in the box and is not added.

## Phase 1 baseline rows (88 failures, 4 here) and the web captures

Source: `target/astra-integration/native-baseline/all-failures.tsv`. Run in the shared C target
(`CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`,
`CARGO_PROFILE_DEV_DEBUG=0`).

| Test | Cause | Fix |
| --- | --- | --- |
| `undo_takes_back_typing_and_a_selection_replaces` | Fixture: `Rig::key` left Ctrl held, and text typed with it held is a shortcut, not text (`TextBox` ignores it, as it should). | `Rig::key` lets go of the modifiers after the key, as a hand does. Strengthens nothing away: the assertions are unchanged. |
| `the_probe_sees_a_press_a_release_and_a_wheel_when_nothing_covers_it`, `a_modal_dialog_keeps_press_release_and_wheel_from_what_is_behind_it_to_the_end` | Fixture: `Style::default()` anchors at the centre, the probe was assumed at the top left (under the card). The closing loop also ran more frames than the dialog's way out lasts. | The probe is anchored top left explicitly and the points come from `Ui::bounds`; the way out is tried a frame at a time for as long as `is_closing()` and at least two tries are asserted. Every assertion about what reaches the probe is kept. |
| `a_chooser_says_which_entry_is_under_a_point_by_the_scroll_and_the_header` | Defect: `set_scroll_y` can only clamp to the content (the body height is not known there), so a list set past its end was drawn and hit as empty until a tick clamped it. | `FileChooser::shown_scroll` holds the scroll to the end of the list for paint, hit testing and cursor, and `tick` clamps the stored value, so a list that has grown shorter lands on its end. |

Found while reading the web captures (`checks-report.json`), C# rules in `Slider.cs`, `Selector.cs`, `TextBox.cs`,
`UINavigator.cs`:

- **Slider drag did not follow the pointer** (`slider: dragging past the end stops at the end`, `and at the start`):
  the Move arm sat under a left-button guard and a move carries no button, so it never ran. Move, Up and Cancel of a
  drag are now the slider's whatever the button; past either end the value stops at that end.
- **Slider, Selector and OptionPicker took the vertical arrows** (`nav: the slider slides by its step`, and the
  selection trapped on the volume): C# `UINavigator` gives only Left and Right to `OnAdjust`, up and down move the
  selection. Up and Down are no longer consumed by any of the three. A slider's arrow step is the step, else a
  twentieth of the range (C# `AdjustBy`), it was a hundredth. `Selector` (`pickers/selector.rs`, now owned here) keeps
  Home/End/Enter/Escape; Space steps on as before.
- **Paste** into a `TextBox` is the first line (`OnPaste` stops at the first CR or LF); it removed the line breaks and
  joined all the lines.

Tests added: `a_slider_dragged_past_either_end_stops_at_that_end`,
`a_slider_slides_by_left_and_right_and_leaves_up_and_down_to_the_navigation`,
`a_paste_into_a_text_box_is_the_first_line_of_it` (single line, LF, CRLF, CR, trailing and empty first line),
`a_selector_and_an_option_picker_step_by_left_and_right_and_leave_up_and_down_alone`.

Evidence (all in the shared C target):

```
cargo test -p horizon-ui --test control_geometry        # 42 passed, 0 failed
cargo test -p horizon-ui --lib controls::               # 8 passed
cargo test -p horizon-ui --lib dialogs::                # 9 passed
```

Not mine, for the owners: the web checks `number box: dragging across it changes the number`, `up arrow increments`
and `selector: the right/left half` click a point found from the widget's bounds; they are routing/layout checks (the
widgets handle a press in their half, see `an_option_picker_steps_round_by_half_and_key_and_says_what_it_chose`), so
the cause is more likely where the point is than in the widget; `nav: confirming flips a toggle / presses a button`
and `tab:` depend on the navigator (runtime owner).
