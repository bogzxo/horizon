# Layouts: fields, lists and windows

## `scroll` in a layout

A panel that scrolls when there is more than fits. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `background` | text | a piece of the skin's art to draw behind it as a frame, the ... button shows them all |
| `bar_gap` | number | the room between the scroll bar and what is in it |
| `bar_width` | number | how wide a bar is with the gap after it, 0 for as wide as it takes to fill the graph |
| `clip` | bool | whether what is in it is cut off at its edges rather than spilling over what's next to it |
| `fade` | number | how far in from its top and bottom what is in it fades out while there is more of it past that edge, 0 for a hard edge |
| `inset` | number | how far in from its edges its background is drawn, a card with a margin round it, what's in it laid out as ever |
| `offset` | number | how far down it is scrolled |
| `outline` | color | a thin line round it in this color, the edge of a card, nothing for none |
| `preview_count` | number | how many items of the template are shown here to stand in for the real ones, the program never sees them |
| `radius` | number | how round the corners of the box behind it are, 0 for the skin's |
| `stagger` | number | how many seconds later each child makes its entrance than the one before, so a list pops up a row at a time |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | the semantic surface token (canvas, panel, raised, card, overlay, field, control, tint) resolved dynamically from the live skin |
| `template` | text | a layout file every item (or page of tabs) the program adds is made from, for what it only knows about when it runs (a row per save game) |
| `wheel_step` | number | how far one notch of the mouse wheel scrolls it |

## `divider` in a layout

A line between things.

| | Type | |
| --- | --- | --- |
| `color` | color | the color of the line, the skin's if it is left at nothing |
| `direction` | vertical, horizontal | which way the line runs, horizontal across or vertical up and down |
| `thickness` | number | how thick the line is |

## `spacer` in a layout

Nothing, of a size, for a gap.

| | Type | |
| --- | --- | --- |
| `space` | vec2 | how much room it takes up, both ways, the skin's spacing if it is left at 0 |

## `textbox` in a layout

A line somebody types into.

| | Type | |
| --- | --- | --- |
| `text` | text | what is in it at the start |
| `button` | text | the words on a button inside the box at one end, nothing for no button |
| `button_side` | text | which end of the box its button sits at, left or right |
| `button_width` | number | how wide the button in the box is |
| `error` | text | what is wrong with what is in it, in red below it, nothing while it is right |
| `label` | text | the words over it that say what goes in it |
| `max_length` | number | the most characters it takes, typing past it does nothing |
| `placeholder` | text | the faint text shown while it is empty, to say what goes in it |
| `secret` | bool | whether a dot is shown for each letter, as for a password, and nothing of it is copied or kept |
| `style` | text | which piece of the skin's art the box wears, the name less the _focused its typed-in piece ends in, textbox for the skin's own |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on every change, `value` is the current text |
| `on_submitted` | text | called on Enter, `value` is the current text |
| `on_button` | none | called when the button in the box is pressed |

## `number_box` in a layout

A number, dragged across or typed.

| | Type | |
| --- | --- | --- |
| `value` | number | the number in it |
| `min` | number | the value at the left end |
| `max` | number | the value at the right end |
| `allow_decimals` | bool | whether the box takes fractional numbers with a decimal point rather than rounding to whole numbers |
| `drag_step` | number | how much dragging across the box by a unit changes the number |
| `empty` | bool | whether it is left empty and shows nothing until somebody types a number, rather than always holding one |
| `error` | text | what is wrong with what is in it, in red below it, nothing while it is right |
| `is_integer` | bool | whether the box only takes whole numbers, rounding anything else |
| `label` | text | the words over it that say what goes in it |
| `precision` | number | how many digits after the point its number is written with |
| `step` | number | what the value goes up and down in, 0 for anything in between |
| `style` | text | which piece of the skin's art the text in the box wears, the name less the _focused its typed-in piece ends in, textbox for the skin's own |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | what it holds | called when the user changes the number, `value` is the new number |

## `list` in a layout

A list of texts in a box, one chosen.

| | Type | |
| --- | --- | --- |
| `value` | list | the item that is picked |
| `index` | number | which row is picked, counted from 0, -1 for none |
| `items` | list | the rows of the list |
| `row_height` | number | how tall a row is, 0 for as tall as a line of its text and a little |
| `rows` | number | how many rows are in sight at once, the rest scroll |
| `style` | text | a piece of the skin's art to draw behind the rows, nothing for the plain box of a field |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on selection, `value` is the selected entry |
| `on_opened` | text | called on double-click, `value` is the row |

## `dropdown` in a layout

One of a list, which drops down.

| | Type | |
| --- | --- | --- |
| `value` | text | which of the options is picked |
| `error` | text | what is wrong with what is in it, in red below it, nothing while it is right |
| `index` | number | which row is picked, counted from 0, -1 for none |
| `items` | list | the rows of the list |
| `label` | text | the words over it that say what goes in it |
| `max_rows` | number | how many options the open list shows at once, the mouse wheel gets to the rest |
| `options` | list | what it can be set to, in the order it steps through them |
| `style` | text | which piece of the skin's art it wears, the ... button shows them all to pick one by eye. A style is the name less what its pieces end in (_hover, _on, _frame) |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on selection, `value` is the selected entry |

## `selector` in a layout

One of a few options, stepped through with arrows.

| | Type | |
| --- | --- | --- |
| `value` | text | which of the options it shows |
| `error` | text | what is wrong with what is in it, in red below it, nothing while it is right |
| `index` | number | which row is picked, counted from 0, -1 for none |
| `items` | list | the rows of the list |
| `label` | text | the words over it that say what goes in it |
| `options` | list | what it can be set to, in the order it steps through them |
| `style` | text | which piece of the skin's art it wears, the ... button shows them all to pick one by eye. A style is the name less what its pieces end in (_hover, _on, _frame) |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on selection, `value` is the selected entry |

## `tabs` in a layout

Pages with a strip of tabs along the top. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `accent` | color | the color of the open tab's name and the line under it, nothing for the skin's accent |
| `header_align` | left, center, right | where the tabs sit across their strip, left, center or right, at the left unless it says |
| `header_height` | number | how tall the strip of tabs is, 0 for as tall as a line of text needs |
| `next_hint` | text | text at the right end of the strip, the button that goes to the next tab (RB) |
| `prev_hint` | text | text at the left end of the strip, the button that goes to the tab before (LB) |
| `selected` | number | which page is open, counted from 0 |
| `spacing` | number | the gap between one child and the next, below 0 for the skin's own |
| `tab_padding` | number | room inside each tab either side of its title, so the pill under the open one isn't tight round its words |
| `tabs` | list | the names of the tabs, in order, one page for each, the children of the tabs being the pages |
| `template` | text | a layout file every item (or page of tabs) the program adds is made from, for what it only knows about when it runs (a row per save game) |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | int | called when another page is selected, `value` is its index from 0 |

## `collapsible` in a layout

A stack under a bar with a title, which folds it away. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `background` | text | a piece of the skin's art to draw behind it as a frame, the ... button shows them all |
| `clip` | bool | whether what is in it is cut off at its edges rather than spilling over what's next to it |
| `collapse_time` | number | how many seconds it takes to fold away or out, 0 to snap |
| `expanded` | bool | whether what is below the bar is showing, a click on the bar folds it away and back out |
| `header_height` | number | how tall the bar is, 0 for as tall as a line of text needs |
| `inset` | number | how far in from its edges its background is drawn, a card with a margin round it, what's in it laid out as ever |
| `outline` | color | a thin line round it in this color, the edge of a card, nothing for none |
| `preview_count` | number | how many items of the template are shown here to stand in for the real ones, the program never sees them |
| `radius` | number | how round the corners of the box behind it are, 0 for the skin's |
| `spacing` | number | the gap between one child and the next, below 0 for the skin's own |
| `stagger` | number | how many seconds later each child makes its entrance than the one before, so a list pops up a row at a time |
| `stretch` | bool | makes every child as wide as a vertical stack, or as tall as a horizontal one |
| `style` | text | which piece of the skin's art the bar wears, with _hover on the end under the pointer, a flat bar if the skin has none |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | the semantic surface token (canvas, panel, raised, card, overlay, field, control, tint) resolved dynamically from the live skin |
| `template` | text | a layout file every item (or page of tabs) the program adds is made from, for what it only knows about when it runs (a row per save game) |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `title` | text | what the bar over it says |
| `title_color` | color | the color of the title and the arrow, nothing for the skin's |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | bool | called on expand and collapse, `value` is true when expanded |

## `readout` in a layout

A number that changes all the time, and what it is counted in.

| | Type | |
| --- | --- | --- |
| `text` | text | the number it shows, as text |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `align` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | where in its box the text sits, left, center, right, top_left and so on |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `unit` | text | written after the number, smaller (ms, fps, %) |
| `unit_color` | color | the color of the unit, the number's fainter if it is left at nothing |
| `unit_scale` | number | how big the unit is written, 0 for the skin's size, which next to a big number is smaller than it |

## `meter` in a layout

A thin line that says how full something is.

| | Type | |
| --- | --- | --- |
| `value` | number | how full it is, from 0 to 1 |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `track_color` | color | the color of the part of the bar with nothing in it |

## `graph` in a layout

The last so many of something as bars.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `bar_width` | number | how wide a bar is with the gap after it, 0 for as wide as it takes to fill the graph |
| `bars` | number | how many bars it has room for |
| `boxed` | bool | sits it in a box with a line halfway up, the way a graph on a card does |
| `budget` | number | what a bar may come to before it changes color, 0 for bars that never do |
| `line` | number | where a dashed line is drawn across, 0 for none |
| `peaks_only` | bool | draws only the worst of every bar, as one solid bar |
| `top` | number | the value the top of the graph stands for |
| `unit` | text | what the values are counted in, written after the top of the graph in its corner |

## `segments` in a layout

One bar cut up by how much of a whole things are.

| | Type | |
| --- | --- | --- |
| `ahead_opacity` | number | how much of itself what is past the marker is drawn with, less to have it fill up as the marker goes |
| `marker` | number | a line across the bar this far along, in what its pieces are measured in, below 0 for none |
| `track_color` | color | the color of the part of the bar with nothing in it |
| `whole` | number | how much the whole bar stands for, 0 for everything in it added up |

## `badge` in a layout

A few letters or a number in a small rounded box. A value without a name sets `text`.

| | Type | |
| --- | --- | --- |
| `text` | text | the letters or the number in it |
| `dot` | bool | whether a dot is drawn in front of what it says |
| `icon` | text | one of the icons every skin has, VS Code's Codicons by name (save, folder, git-branch, play), in front of the words or on its own with none. $(name) does the same in any text |
| `pulse` | bool | whether its dot swells and fades again and again to ask for a look |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `tone` | neutral, accent, info, success, warning, danger | the semantic color role (neutral, accent, success, warning, danger, info), resolved through the skin's palette |

## `symbol` in a layout

One of the icons every skin has, on its own.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `icon` | text | one of the icons every skin has, VS Code's Codicons by name (save, folder, git-branch, play), in front of the words or on its own with none. $(name) does the same in any text |

## `notifications` in a layout

Messages that come up in a corner and go again.

| | Type | |
| --- | --- | --- |
| `most_shown` | number | the most cards up at once, the oldest goes when another comes |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `width` | number | how wide a card is |

## `sparks` in a layout

The last few numbers of something as a small line chart.

## `window` in a layout

A floating window with a title bar, close button and resize grip. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `closable` | bool | whether its title bar has an x that closes it |
| `icon` | text | one of the icons every skin has, VS Code's Codicons by name (save, folder, git-branch, play), in front of the words or on its own with none. $(name) does the same in any text |
| `movable` | bool | whether its title bar drags it about |
| `resize_grip` | bool | whether it has a grip in its bottom right corner that drags it bigger and smaller |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `title` | text | what its title bar says |
| `title_height` | number | how tall its title bar is |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_closed` | none | called when the close button is pressed |

## `form` in a layout

Names on the left and something to fill in on the right, row by row. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `caption_width` | number | how wide the name of a field is |
| `fields` | list | what the form has a row for, a list of { key, title, kind, choices, default, unset, help, group } |
| `row_width` | number | how wide a row of it is, the name and what sets it |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `values` |  | what every field is set to, an object by key, a field it hasn't got unset |

## `table` in a layout

Rows and columns of values or data.

| | Type | |
| --- | --- | --- |
| `columns` |  | how many children go side by side before a new row starts |
| `freeze_first` | bool | whether the first column stays on the left as the rest scroll across |
| `row_height` | number | how tall a row is, 0 for as tall as a line of its text and a little |
| `rows` |  | how many rows are in sight at once, the rest scroll |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
