# Layouts: fields, lists and windows

## `scroll` in a layout

Scrollable container. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `background` | text | Skin sprite for the frame. The ... button opens a list |
| `bar_gap` | number | Space between the content and the scroll bar |
| `bar_width` | number | Width of a bar with its gap. 0 fills the width of the graph |
| `clip` | bool | Whether the content is clipped at the edges |
| `fade` | number | Height of the fade at the top and bottom edge while more content follows. 0: no fade |
| `inset` | number | Distance between the edges and the background. Doesn't affect the content |
| `offset` | number | Scroll offset from the top |
| `outline` | color | Border color. Empty: no border |
| `preview_count` | number | Number of placeholder items in the preview. The program doesn't see them |
| `radius` | number | Corner radius of the background. 0 uses the radius of the skin |
| `stagger` | number | Delay between the entrance animations of consecutive children in seconds |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | Background color role: canvas, panel, raised, card, overlay, field, control or tint |
| `template` | text | Layout file used as a template for items or tab pages that the program adds |
| `wheel_step` | number | Scroll distance per mouse wheel step |

## `divider` in a layout

Separator line.

| | Type | |
| --- | --- | --- |
| `color` | color | Color of the line. Default: color of the skin |
| `direction` | vertical, horizontal | Direction of the line: horizontal or vertical |
| `thickness` | number | Thickness of the line |

## `spacer` in a layout

Empty space of a fixed size.

| | Type | |
| --- | --- | --- |
| `space` | vec2 | Size of the space in both directions. 0 uses the spacing of the skin |

## `textbox` in a layout

Single-line text input.

| | Type | |
| --- | --- | --- |
| `text` | text | Initial text |
| `label` | text | Label above the field |
| `button` | text | Text of a button inside the box. Empty: no button |
| `button_side` | text | Side of the button inside the box: left or right |
| `button_width` | number | Width of the button inside the box |
| `error` | text | Error message below the field, in red. Empty: no error |
| `max_length` | number | Maximum number of characters |
| `placeholder` | text | Placeholder text while empty |
| `secret` | bool | Whether the text is masked, as for a password. Masked text can't be copied and isn't recorded with the input |
| `style` | text | Skin sprite of the box, without the suffix _focused. Default: textbox |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on every change, `value` is the current text |
| `on_submitted` | text | called on Enter, `value` is the current text |
| `on_button` | none | called when the button in the box is pressed |

## `number_box` in a layout

Numeric input, by dragging or typing.

| | Type | |
| --- | --- | --- |
| `label` | text | Label above the field |
| `value` | number | Value of the number box |
| `min` | number | Value at the left end |
| `max` | number | Value at the right end |
| `allow_decimals` | bool | Whether the box accepts decimals. Otherwise values are rounded |
| `drag_step` | number | Change of the number per unit dragged |
| `empty` | bool | Whether the box can be empty. Otherwise it always has a number |
| `error` | text | Error message below the field, in red. Empty: no error |
| `is_integer` | bool | Whether the box only accepts integers. Other values are rounded |
| `precision` | number | Number of decimal places |
| `step` | number | Step size. 0: continuous |
| `style` | text | Skin sprite of the text area, without the suffix _focused. Default: textbox |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | what it holds | called when the user changes the number, `value` is the new number |

## `list` in a layout

List box with single selection.

| | Type | |
| --- | --- | --- |
| `value` | list | Selected item |
| `index` | number | Index of the selected row, starting at 0. -1: none |
| `items` | list | Rows of the list |
| `row_height` | number | Row height. 0 fits one line of text |
| `rows` | number | Number of visible rows. The rest scrolls |
| `style` | text | Skin sprite behind the rows. Default: the background of a field |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on selection, `value` is the selected entry |
| `on_opened` | text | called on double-click, `value` is the row |

## `dropdown` in a layout

Drop-down list.

| | Type | |
| --- | --- | --- |
| `label` | text | Label above the field |
| `value` | text | Selected option |
| `error` | text | Error message below the field, in red. Empty: no error |
| `index` | number | Index of the selected row, starting at 0. -1: none |
| `items` | list | Rows of the list |
| `max_rows` | number | Maximum number of options shown in the open list. The rest scrolls |
| `options` | list | Available options, in order |
| `style` | text | Skin sprite of the component. The ... button opens a list. The name excludes suffixes such as _hover, _on and _frame |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on selection, `value` is the selected entry |

## `selector` in a layout

Selects one option with previous and next arrows.

| | Type | |
| --- | --- | --- |
| `label` | text | Label above the field |
| `value` | text | Selected option |
| `error` | text | Error message below the field, in red. Empty: no error |
| `index` | number | Index of the selected row, starting at 0. -1: none |
| `items` | list | Rows of the list |
| `options` | list | Available options, in order |
| `style` | text | Skin sprite of the component. The ... button opens a list. The name excludes suffixes such as _hover, _on and _frame |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on selection, `value` is the selected entry |

## `tabs` in a layout

Tab control. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `accent` | color | Color of the active tab. Default: accent color of the skin |
| `header_align` | left, center, right | Alignment of the tabs: left (default), center or right |
| `header_height` | number | Height of the tab strip. 0 fits one line of text |
| `next_hint` | text | Text at the right end of the tab strip, for the next tab button (RB) |
| `prev_hint` | text | Text at the left end of the tab strip, for the previous tab button (LB) |
| `selected` | number | Index of the open page, starting at 0 |
| `spacing` | number | Space between children. Negative: use the spacing of the skin |
| `tab_padding` | number | Horizontal padding inside each tab |
| `tabs` | list | Tab titles in order. The children of the component are the pages |
| `template` | text | Layout file used as a template for items or tab pages that the program adds |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | int | called when another page is selected, `value` is its index from 0 |

## `collapsible` in a layout

Collapsible section with a header. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `background` | text | Skin sprite for the frame. The ... button opens a list |
| `clip` | bool | Whether the content is clipped at the edges |
| `collapse_time` | number | Duration of the expand animation in seconds. 0: no animation |
| `expanded` | bool | Whether the section is expanded. A click on the header toggles it |
| `header_height` | number | Height of the header. 0 fits one line of text |
| `inset` | number | Distance between the edges and the background. Doesn't affect the content |
| `outline` | color | Border color. Empty: no border |
| `preview_count` | number | Number of placeholder items in the preview. The program doesn't see them |
| `radius` | number | Corner radius of the background. 0 uses the radius of the skin |
| `spacing` | number | Space between children. Negative: use the spacing of the skin |
| `stagger` | number | Delay between the entrance animations of consecutive children in seconds |
| `stretch` | bool | Whether children fill the cross axis: the width of a vertical stack, the height of a horizontal one |
| `style` | text | Skin sprite of the header, with the suffix _hover while hovered. Default: a flat header |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | Background color role: canvas, panel, raised, card, overlay, field, control or tint |
| `template` | text | Layout file used as a template for items or tab pages that the program adds |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `title` | text | Title of the header |
| `title_color` | color | Color of the title and the arrow. Default: color of the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | bool | called on expand and collapse, `value` is true when expanded |

## `readout` in a layout

Live value with a unit.

| | Type | |
| --- | --- | --- |
| `text` | text | Displayed number as text |
| `color` | color | Color. Default: color of the skin |
| `align` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | Alignment of the text: left, center, right, top_left ... |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `unit` | text | Unit shown after the number in smaller text (ms, fps, %) |
| `unit_color` | color | Color of the unit. Default: muted color of the number |
| `unit_scale` | number | Text size of the unit. 0 uses the size of the skin |

## `meter` in a layout

Thin progress line.

| | Type | |
| --- | --- | --- |
| `value` | number | Fill level from 0 to 1 |
| `color` | color | Color. Default: color of the skin |
| `track_color` | color | Color of the empty part of the bar |

## `graph` in a layout

Bar chart of recent samples.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `bar_width` | number | Width of a bar with its gap. 0 fills the width of the graph |
| `bars` | number | Maximum number of bars |
| `boxed` | bool | Whether the graph has a frame and a line at half height |
| `budget` | number | Threshold above which a bar changes color. 0: no threshold |
| `line` | number | Position of a dashed line. 0: no line |
| `peaks_only` | bool | Whether each bar only shows its maximum as a solid bar |
| `top` | number | Value at the top of the graph |
| `unit` | text | Unit of the values, shown at the top of the graph |

## `segments` in a layout

Stacked bar of shares.

| | Type | |
| --- | --- | --- |
| `ahead_opacity` | number | Opacity of the segments past the marker |
| `marker` | number | Position of the marker line, in units of the segments. Negative: no marker |
| `track_color` | color | Color of the empty part of the bar |
| `whole` | number | Value of the full bar. 0 uses the sum of the segments |

## `badge` in a layout

Badge with a short text or number. A value without a name sets `text`.

| | Type | |
| --- | --- | --- |
| `text` | text | Text of the badge, letters or a number |
| `dot` | bool | Whether a dot is shown before the text |
| `icon` | text | Codicon in front of the text, such as save, folder, git-branch or play. $(name) inserts an icon in any text |
| `pulse` | bool | Whether the dot pulses to draw attention |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `tone` | neutral, accent, info, success, warning, danger | Color role: neutral, accent, success, warning, danger or info |

## `symbol` in a layout

Icon from the skin.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `icon` | text | Codicon in front of the text, such as save, folder, git-branch or play. $(name) inserts an icon in any text |

## `notifications` in a layout

Toast notifications.

| | Type | |
| --- | --- | --- |
| `most_shown` | number | Maximum number of visible notifications. New ones replace the oldest |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `width` | number | Width of a card |

## `sparks` in a layout

Sparkline of recent values.

## `window` in a layout

Floating window with title bar, close button and resize grip. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `closable` | bool | Whether the title bar has a close button |
| `icon` | text | Codicon in front of the text, such as save, folder, git-branch or play. $(name) inserts an icon in any text |
| `movable` | bool | Whether the title bar can be dragged to move the window |
| `resize_grip` | bool | Whether the window has a resize grip in the bottom right corner |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `title` | text | Title of the title bar |
| `title_height` | number | Height of the title bar |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_closed` | none | called when the close button is pressed |

## `form` in a layout

Form with labels on the left and fields on the right. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `caption_width` | number | Width of the name column |
| `fields` | list | Fields of the form: a list of { key, title, kind, choices, default, unset, help, group } |
| `row_width` | number | Width of a row, name and control included |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `values` |  | Values of the fields: an object with one entry per key. Missing keys are unset |

## `table` in a layout

Table of values.

| | Type | |
| --- | --- | --- |
| `columns` |  | Number of children per row |
| `freeze_first` | bool | Whether the first column stays visible when scrolling horizontally |
| `row_height` | number | Row height. 0 fits one line of text |
| `rows` |  | Number of visible rows. The rest scrolls |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
