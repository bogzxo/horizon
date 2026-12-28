# Layouts: properties of every element, and the elements of a HUD

## `CanvasLayer`

A layout drawn over the game, for example a HUD.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `layout` | asset | `""` | The layout file, for example `layouts/hud.layout.hor`. |
| `order` | int | `0` | Higher values are drawn on top. |
| `visible` | bool | `true` | Whether it is visible. |
| `menu` | bool | `false` | While visible, arrow keys, Enter, Space and the gamepad control the layout instead of the game. |

## Properties of every element

| | Type | |
| --- | --- | --- |
| `anchor` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | which point of the parent it hangs off, center, top_left, bottom and so on |
| `pivot` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | which point of the component is put on the anchor, left alone it is the same point as the anchor |
| `pos` | vec2 | where it is, measured from its anchor in the parent, x to the right and y up |
| `size` | vec2 | how big it is, 0 either way for as big as what is in it needs |
| `fill` | none, horizontal, vertical, both | stretches it to the width, the height or both of what its parent has room for, whatever its size says |
| `padding` | insets | room kept free inside its edges before what is in it starts, one number for all four or left, top, right, bottom |
| `visible` | bool | whether it is drawn at all, a hidden component takes no room either |
| `enabled` | bool | whether it can be used, a disabled control is drawn greyed out and ignores the pointer and the pad |
| `glass` | bool | a blur of whatever is behind it laid under it, how far it smears in pixels, 0 for none, its background goes see through over it |
| `grip_reach` | number | how far outside its edge the pointer still finds the resize strip, in pixels |
| `grip_size` | number | how thick the strip along an edge is that the pointer drags to resize it, in pixels |
| `hover` | none, grow, shrink, lift, nudge, pulse, glow | what it does while the pointer is over it or anything in it, or a pad is on it, grow, shrink, lift, nudge, pulse or glow, none for nothing |
| `hover_amount` | number | how much of the hover, 0 for what suits it, a fraction of its size for grow, shrink and pulse, units for lift and nudge, times the skin's hover color for glow |
| `hover_time` | number | how many seconds the hover takes to come on, and to go off again |
| `intro` | none, pop, fade, slide | how it makes its entrance when the layout is shown, a fade, a pop or a slide, none for just being there |
| `intro_delay` | number | how many seconds after the layout appears its entrance starts, add it up down a list for one after the other |
| `intro_easing` | linear, out_quad, out_cubic, in_out_cubic, out_back, out_elastic, out_bounce | how the entrance is timed, out_cubic, out_back and the rest of them, empty for what the entrance does by itself |
| `intro_offset` | vec2 | where a slide comes in from, measured from where it belongs, (-300, 0) is from the left |
| `intro_time` | number | how many seconds its entrance takes |
| `layer` | text | a name it shares with other parts of the layout so the program can show and hide them together, compositor.hidden_layers says which start out hidden |
| `lift` | number | how far the shadow under it reaches, in pixels, 0 for none, a card or a dialog lifted off what's behind it |
| `max_size` | vec2 | the biggest a drag on its edges can make it, 0 either way for no limit |
| `min_size` | vec2 | the smallest a drag on its edges can make it |
| `preserve_focus` | bool | whether a press on it, or on anything inside it, leaves the keyboard with whatever has it now, for a toolbar over a text one is typing in |
| `resizable` | left, right, top, bottom, horizontal, vertical, all | whether the pointer can drag its edges to make it bigger or smaller, the edges that can be dragged are the ones resize names |
| `resize` | left, right, top, bottom, horizontal, vertical, all | which of its edges the pointer can drag to make it bigger or smaller, each gets a tab in its middle |
| `scale` | vec2 | multiplies the size it works out for itself, for when it has no size of its own |
| `shown` | bool | whether it's wanted on screen, set it and it slides in or out the way slide says, at once without one |
| `slide` | none, left, right, up, down | which way it goes when it's put away (shown set to false), left, right, up or down, the room it takes going with it, none for at once |
| `slide_as_unit` | bool | whether its whole surface (shadow, glass and lining) slides with what's in it, cut off at its edge rather than fading, the way a drawer does |
| `slide_time` | number | how many seconds sliding in or out takes |
| `tooltip` | text | what comes up when the pointer rests on it, like this |
| `z` | number | above 0 it is drawn after everything else in the layout, the higher the more on top, and nothing it is inside of cuts it off (a badge over a card) |

## `label` in a layout

A piece of text, which can wrap. A value without a name sets `text`.

| | Type | |
| --- | --- | --- |
| `text` | text | the words it shows |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `align` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | where in its box the text sits, left, center, right, top_left and so on |
| `bold` | bool | whether its line of text is written in bold, a heading's |
| `code_language` | text | what a block of code in the markdown is colored as when its fence names no language, hidl or cs the way a fence would say it, nothing for code in one color |
| `dim` | bool | whether its text is in the dim color of the theme when it has no color of its own, a heading of a side bar or a caption |
| `ink_role` | default, muted, accent, success, warning, danger, info, on_accent | the semantic foreground ink token (default, muted, accent, success, warning, danger, info, on_accent) resolved from the live skin |
| `markdown` | bool | reads the text as markdown, **bold**, *italic*, `code`, # headings, - lists, > quotes, --- rules and [links](https://example.com). The [b], [i], [color:#ff8040] and [size:1.5] tags work whether it is on or not |
| `selectable` | bool | whether the pointer can select its text and the keyboard copy it, a selectable label takes the keyboard when it is pressed |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `wrap` | bool | breaks text that is wider than the label into more lines instead of running off the edge |
| `wrap_around` | list | a component, or a list of them, that wrapped text runs round instead of over, a line cut short where one is in its way. An image of a file goes by the shape of what is drawn in it, anything else by its box |

## `button` in a layout

A button with a label, pressed by a click or the navigator. Can contain other elements. A value without a name sets `label`.

| | Type | |
| --- | --- | --- |
| `label` | text | the words on it |
| `align` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | where in its box the text sits, left, center, right, top_left and so on |
| `animated` | bool | whether it gives a little, a bump when it lights up and a squeeze when it is pressed |
| `danger` | bool | whether what it does can't be taken back (Delete, Don't save), filled with the skin's error red where it has no art for a button, and a dialog never starts the keyboard on it |
| `flat` | bool | draws it without a body or a border until the pointer is on it, chosen it gets a light tint of the accent |
| `icon` | text | one of the icons every skin has, VS Code's Codicons by name (save, folder, git-branch, play), in front of the words or on its own with none. $(name) does the same in any text |
| `indicator` | none, left, right, top, bottom, horizontal, vertical, all | an edge that gets a line in the accent while it is selected, the bar down the left of an activity bar, "left" |
| `lbl_scale` | number | how big the words on it are, 0 for the skin's size |
| `primary` | bool | whether it's the one to press, a dialog's default, filled with the accent where the skin has no art for a button |
| `selected` | bool | draws it as the chosen one of a group, the way a pad sees which button it is on |
| `spr_scale` | vec2 | the old name of scale, still read so old layouts load |
| `style` | text | which piece of the skin's art it wears, the ... button shows them all to pick one by eye. A style is the name less what its pieces end in (_hover, _on, _frame) |
| `suppress_selected_fill` | bool | leaves out the tint and the border a flat button gets while it is chosen, for a layout that marks the chosen one itself |
| `tinted` | bool | whether the button wears a soft tinted pill background and outline in its tone |
| `tone` | neutral, accent, success, warning, danger, info | the semantic color role (neutral, accent, success, warning, danger, info), resolved through the skin's palette |
| `on_pressed` | text | Name passed to `on_pressed` of all behaviours in the scene when the element is pressed |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_pressed` | none | called on press, as in `on_pressed: add()` |

## `toggle` in a layout

A box that is ticked or isn't. A value without a name sets `label`.

| | Type | |
| --- | --- | --- |
| `label` | text | the words on it |
| `lbl_scale` | number | how big the words on it are, 0 for the skin's size |
| `spr_scale` | vec2 | the old name of scale, still read so old layouts load |
| `state` | bool | whether it is on |
| `style` | text | which pair of the skin's art its box wears, the name less the _on and _off its two pieces end in |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | bool | called on toggle, `value` is the new state |

## `slider` in a layout

A number between two ends, slid along.

| | Type | |
| --- | --- | --- |
| `value` | number | where the handle is, between min and max |
| `min` | number | the value at the left end |
| `max` | number | the value at the right end |
| `error` | text | what is wrong with what is in it, in red below it, nothing while it is right |
| `handle` | text | which piece of the skin's art the handle wears, the bar under it goes by style |
| `label` | text | the words over it that say what goes in it |
| `step` | number | what the value goes up and down in, 0 for anything in between |
| `style` | text | which set of the skin's art the bar under the handle wears, the name less _frame and _fill |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | what it holds | called when the user changes the number, `value` is the new number |

## `progress_bar` in a layout

How full something is, a health bar say. A value without a name sets `progress`.

| | Type | |
| --- | --- | --- |
| `progress` | number | how full it is, from 0 to 1 |
| `fill_color` | color | the color of the fill, nothing for the skin's art or accent |
| `ghost` | number | how full the fill behind the fill is, 0 to 1, what a hit took off showing for a moment before it catches up. The program tweens it, the bar doesn't by itself |
| `ghost_color` | color | the color of the ghost behind the fill |
| `reverse` | bool | fills from the right instead of the left, for the bar of the player on the right |
| `segment_gap` | number | how many pixels of gap there are between the segments of a bar that is cut into segments |
| `segments` | number | how many pieces the fill is cut into, 1 for one bar, 4 for a meter that is spent a quarter at a time |
| `show_text` | bool | writes the percentage on the bar |
| `style` | text | which set of the skin's art the bar wears, the name less the _frame and _fill its pieces end in |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `track_color` | color | the color of the part of the bar with nothing in it |

## `image` in a layout

An image, a sprite of the skin or a file. A value without a name sets `file`.

| | Type | |
| --- | --- | --- |
| `file` | text | a PNG to show instead of a piece of the skin, the path from the game's folder |
| `animated` | bool | whether it gives a little, a bump when it lights up and a squeeze when it is pressed |
| `region` | text | which piece of the skin's art it shows, the ... button shows them all |
| `tint` | color | a color the image is multiplied by, white for as it is |

## `panel` in a layout

A box to put things in, or a backdrop. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `background` | text | a piece of the skin's art to draw behind it as a frame, the ... button shows them all |
| `clip` | bool | whether what is in it is cut off at its edges rather than spilling over what's next to it |
| `inset` | number | how far in from its edges its background is drawn, a card with a margin round it, what's in it laid out as ever |
| `outline` | color | a thin line round it in this color, the edge of a card, nothing for none |
| `preview_count` | number | how many items of the template are shown here to stand in for the real ones, the program never sees them |
| `radius` | number | how round the corners of the box behind it are, 0 for the skin's |
| `stagger` | number | how many seconds later each child makes its entrance than the one before, so a list pops up a row at a time |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | the semantic surface token (canvas, panel, raised, card, overlay, field, control, tint) resolved dynamically from the live skin |
| `template` | text | a layout file every item (or page of tabs) the program adds is made from, for what it only knows about when it runs (a row per save game) |

## `group` in a layout

Holds others without a look of its own, to move or hide them together. Can contain other elements.

## `stack` in a layout

A row or a column of things, with a gap between them. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `background` | text | a piece of the skin's art to draw behind it as a frame, the ... button shows them all |
| `clip` | bool | whether what is in it is cut off at its edges rather than spilling over what's next to it |
| `direction` | vertical, horizontal | which way the children go, vertical is down, horizontal is across |
| `inset` | number | how far in from its edges its background is drawn, a card with a margin round it, what's in it laid out as ever |
| `outline` | color | a thin line round it in this color, the edge of a card, nothing for none |
| `preview_count` | number | how many items of the template are shown here to stand in for the real ones, the program never sees them |
| `radius` | number | how round the corners of the box behind it are, 0 for the skin's |
| `spacing` | number | the gap between one child and the next, below 0 for the skin's own |
| `stagger` | number | how many seconds later each child makes its entrance than the one before, so a list pops up a row at a time |
| `stretch` | bool | makes every child as wide as a vertical stack, or as tall as a horizontal one |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | the semantic surface token (canvas, panel, raised, card, overlay, field, control, tint) resolved dynamically from the live skin |
| `template` | text | a layout file every item (or page of tabs) the program adds is made from, for what it only knows about when it runs (a row per save game) |

## `grid` in a layout

Cells in rows and columns, so many across. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `background` | text | a piece of the skin's art to draw behind it as a frame, the ... button shows them all |
| `clip` | bool | whether what is in it is cut off at its edges rather than spilling over what's next to it |
| `columns` | number | how many children go side by side before a new row starts |
| `inset` | number | how far in from its edges its background is drawn, a card with a margin round it, what's in it laid out as ever |
| `outline` | color | a thin line round it in this color, the edge of a card, nothing for none |
| `preview_count` | number | how many items of the template are shown here to stand in for the real ones, the program never sees them |
| `radius` | number | how round the corners of the box behind it are, 0 for the skin's |
| `spacing` | number | the gap between one child and the next, below 0 for the skin's own |
| `stagger` | number | how many seconds later each child makes its entrance than the one before, so a list pops up a row at a time |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | the semantic surface token (canvas, panel, raised, card, overlay, field, control, tint) resolved dynamically from the live skin |
| `template` | text | a layout file every item (or page of tabs) the program adds is made from, for what it only knows about when it runs (a row per save game) |

## `include` in a layout

Another layout file built in here, its parts yours by name. A value without a name sets `file`.

| | Type | |
| --- | --- | --- |
| `file` | text | the layout file to build in here, from the folder of this layout, its parts found by name as if they were written here |

Not supported: `anchor`, `pivot`, `pos`, `size`, `fill`, `padding`, `visible`, `enabled`, `glass`, `grip_reach`, `grip_size`, `hover`, `hover_amount`, `hover_time`, `intro`, `intro_delay`, `intro_easing`, `intro_offset`, `intro_time`, `layer`, `lift`, `max_size`, `min_size`, `parent`, `preserve_focus`, `resizable`, `resize`, `scale`, `shown`, `slide`, `slide_as_unit`, `slide_time`, `tooltip`, `z`.
