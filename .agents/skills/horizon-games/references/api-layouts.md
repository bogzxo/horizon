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
| `anchor` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | Point of the parent that the component is attached to: center, top_left, bottom ... |
| `pivot` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | Point of the component that is placed on the anchor. Default: same as the anchor |
| `pos` | vec2 | Position relative to the anchor in the parent. x points right, y points up |
| `size` | vec2 | Width and height. 0 fits the content |
| `fill` | none, horizontal, vertical, both | Fills the available width, height or both of the parent. Overrides size |
| `padding` | insets | Space between the edges and the content. One number for all sides, or left, top, right, bottom |
| `visible` | bool | Whether the component is drawn. A hidden component takes no space |
| `enabled` | bool | Whether the component accepts input. Disabled controls are dimmed |
| `glass` | bool | Background blur radius in pixels. 0: no blur. The background becomes translucent |
| `grip_reach` | number | Distance outside the edge at which the resize handle still reacts, in pixels |
| `grip_size` | number | Thickness of the resize handle along an edge in pixels |
| `hover` | none, grow, shrink, lift, nudge, pulse, glow | Animation on hover or gamepad focus: grow, shrink, lift, nudge, pulse, glow or none |
| `hover_amount` | number | Strength of the hover animation. 0 uses the default. A fraction of the size for grow, shrink and pulse, units for lift and nudge, a factor of the hover color for glow |
| `hover_time` | number | Duration of the hover animation in seconds, for both directions |
| `intro` | none, pop, fade, slide | Entrance animation when the layout is shown: fade, pop, slide or none |
| `intro_delay` | number | Delay of the entrance animation in seconds. Increase it per item for a staggered list |
| `intro_easing` | linear, out_quad, out_cubic, in_out_cubic, out_back, out_elastic, out_bounce | Easing of the entrance animation, such as out_cubic or out_back. Empty uses the default of the animation |
| `intro_offset` | vec2 | Start offset of a slide animation. (-300, 0) starts on the left |
| `intro_time` | number | Duration of the entrance animation in seconds |
| `layer` | text | Layer name. The program shows and hides all components of a layer together. compositor.hidden_layers sets the layers hidden at start |
| `lift` | number | Size of the drop shadow in pixels. 0: no shadow |
| `max_size` | vec2 | Maximum size when resized. 0: no limit |
| `min_size` | vec2 | Minimum size when resized |
| `preserve_focus` | bool | Whether a click on the component or its content keeps the current keyboard focus, for example for a toolbar above an editor |
| `resizable` | left, right, top, bottom, horizontal, vertical, all | Whether the edges listed in `resize` can be dragged |
| `resize` | left, right, top, bottom, horizontal, vertical, all | Edges that can be dragged to resize the component |
| `scale` | vec2 | Scale factor for the automatic size. Only used without an explicit size |
| `shown` | bool | Whether the component is on screen. A change plays the slide animation if one is set |
| `slide` | none, left, right, up, down | Direction in which the component slides out when shown is false: left, right, up, down or none. Its space collapses with it |
| `slide_as_unit` | bool | Whether surface, shadow and content slide as a unit and are clipped at the edge, like a drawer |
| `slide_time` | number | Duration of the slide animation in seconds |
| `tooltip` | text | Text of the tooltip |
| `z` | number | Draw order. Values above 0 are drawn on top of the layout and aren't clipped by the parent |

## `label` in a layout

Static text, optionally wrapped. A value without a name sets `text`.

| | Type | |
| --- | --- | --- |
| `text` | text | Text of the label |
| `color` | color | Color. Default: color of the skin |
| `align` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | Alignment of the text: left, center, right, top_left ... |
| `bold` | bool | Whether the text is bold |
| `code_language` | text | Default language for Markdown code blocks without one, such as hidl or cs. Empty: no highlighting |
| `dim` | bool | Whether the text uses the muted color of the theme. Ignored if color is set |
| `ink_role` | default, muted, accent, success, warning, danger, info, on_accent | Text color role: default, muted, accent, success, warning, danger, info or on_accent |
| `markdown` | bool | Renders the text as Markdown: **bold**, *italic*, `code`, # headings, - lists, > quotes, --- rules and [links](https://example.com). The tags [b], [i], [color:#ff8040] and [size:1.5] always work |
| `selectable` | bool | Whether the text can be selected and copied. A click focuses the label |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `wrap` | bool | Whether long text wraps. Otherwise it overflows |
| `wrap_around` | list | Component or list of components that wrapped text flows around. Images from files use their visible shape, others their bounds |

## `button` in a layout

Button, activated by pointer, keyboard or gamepad. Can contain other elements. A value without a name sets `label`.

| | Type | |
| --- | --- | --- |
| `label` | text | Text of the button |
| `align` | center, top_left, top, top_right, left, right, bottom_left, bottom, bottom_right | Alignment of the text: left, center, right, top_left ... |
| `animated` | bool | Whether the button animates on hover and press |
| `danger` | bool | Whether the action is destructive (Delete, Don't Save). Filled with the error color. Never focused first in a dialog |
| `flat` | bool | Whether the button has no background and border until hovered. Selected, it has an accent tint |
| `icon` | text | Codicon in front of the text, such as save, folder, git-branch or play. $(name) inserts an icon in any text |
| `indicator` | none, left, right, top, bottom, horizontal, vertical, all | Edges with an accent line while selected, for example "left" |
| `lbl_scale` | number | Text size. 0 uses the size of the skin |
| `primary` | bool | Whether this is the default button. Filled with the accent color |
| `selected` | bool | Whether the button is selected |
| `spr_scale` | vec2 | Deprecated name of scale |
| `style` | text | Skin sprite of the component. The ... button opens a list. The name excludes suffixes such as _hover, _on and _frame |
| `suppress_selected_fill` | bool | Whether a selected flat button has no tint and border, for layouts with their own selection style |
| `tinted` | bool | Whether the button has a tinted background and an outline in its tone |
| `tone` | neutral, accent, success, warning, danger, info | Color role: neutral, accent, success, warning, danger or info |
| `on_pressed` | text | Name passed to `on_pressed` of all behaviours in the scene when the element is pressed |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_pressed` | none | called on press, as in `on_pressed: add()` |

## `toggle` in a layout

Check box. A value without a name sets `label`.

| | Type | |
| --- | --- | --- |
| `label` | text | Text of the button |
| `lbl_scale` | number | Text size. 0 uses the size of the skin |
| `spr_scale` | vec2 | Deprecated name of scale |
| `state` | bool | Whether the control is on |
| `style` | text | Skin sprites of the box, without the suffixes _on and _off |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | bool | called on toggle, `value` is the new state |

## `slider` in a layout

Slider with a minimum and a maximum.

| | Type | |
| --- | --- | --- |
| `label` | text | Label above the field |
| `value` | number | Value between min and max |
| `min` | number | Value at the left end |
| `max` | number | Value at the right end |
| `error` | text | Error message below the field, in red. Empty: no error |
| `handle` | text | Skin sprite of the handle. `style` sets the track |
| `step` | number | Step size. 0: continuous |
| `style` | text | Skin sprites of the track, without the suffixes _frame and _fill |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | what it holds | called when the user changes the number, `value` is the new number |

## `progress_bar` in a layout

Progress bar, such as a health bar. A value without a name sets `progress`.

| | Type | |
| --- | --- | --- |
| `progress` | number | Fill level from 0 to 1 |
| `fill_color` | color | Color of the fill. Default: sprite or accent color of the skin |
| `ghost` | number | Level of the ghost fill behind the fill, from 0 to 1. Shows recent damage, for example. The program animates it |
| `ghost_color` | color | Color of the ghost fill |
| `reverse` | bool | Whether the bar fills from right to left |
| `segment_gap` | number | Gap between segments in pixels |
| `segments` | number | Number of segments. 1: one continuous bar |
| `show_text` | bool | Whether the percentage is shown on the bar |
| `style` | text | Skin sprites of the bar, without the suffixes _frame and _fill |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `track_color` | color | Color of the empty part of the bar |

## `image` in a layout

Image from a skin sprite or a file. A value without a name sets `file`.

| | Type | |
| --- | --- | --- |
| `file` | text | Image file (PNG) to show instead of a skin sprite, relative to the game folder |
| `animated` | bool | Whether the button animates on hover and press |
| `region` | text | Skin sprite to show. The ... button opens a list |
| `tint` | color | Tint color, multiplied with the image. White: no change |

## `panel` in a layout

Container with an optional background. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `background` | text | Skin sprite for the frame. The ... button opens a list |
| `clip` | bool | Whether the content is clipped at the edges |
| `inset` | number | Distance between the edges and the background. Doesn't affect the content |
| `outline` | color | Border color. Empty: no border |
| `preview_count` | number | Number of placeholder items in the preview. The program doesn't see them |
| `radius` | number | Corner radius of the background. 0 uses the radius of the skin |
| `stagger` | number | Delay between the entrance animations of consecutive children in seconds |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | Background color role: canvas, panel, raised, card, overlay, field, control or tint |
| `template` | text | Layout file used as a template for items or tab pages that the program adds |

## `group` in a layout

Group without visuals, for moving or hiding children together. Can contain other elements.

## `stack` in a layout

Arranges children in a row or column. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `background` | text | Skin sprite for the frame. The ... button opens a list |
| `clip` | bool | Whether the content is clipped at the edges |
| `direction` | vertical, horizontal | Direction of the children: vertical or horizontal |
| `inset` | number | Distance between the edges and the background. Doesn't affect the content |
| `outline` | color | Border color. Empty: no border |
| `preview_count` | number | Number of placeholder items in the preview. The program doesn't see them |
| `radius` | number | Corner radius of the background. 0 uses the radius of the skin |
| `spacing` | number | Space between children. Negative: use the spacing of the skin |
| `stagger` | number | Delay between the entrance animations of consecutive children in seconds |
| `stretch` | bool | Whether children fill the cross axis: the width of a vertical stack, the height of a horizontal one |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | Background color role: canvas, panel, raised, card, overlay, field, control or tint |
| `template` | text | Layout file used as a template for items or tab pages that the program adds |

## `grid` in a layout

Arranges children in a grid with a fixed column count. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `background` | text | Skin sprite for the frame. The ... button opens a list |
| `clip` | bool | Whether the content is clipped at the edges |
| `columns` | number | Number of children per row |
| `inset` | number | Distance between the edges and the background. Doesn't affect the content |
| `outline` | color | Border color. Empty: no border |
| `preview_count` | number | Number of placeholder items in the preview. The program doesn't see them |
| `radius` | number | Corner radius of the background. 0 uses the radius of the skin |
| `spacing` | number | Space between children. Negative: use the spacing of the skin |
| `stagger` | number | Delay between the entrance animations of consecutive children in seconds |
| `surface_role` | none, canvas, panel, raised, card, overlay, field, control, control_hover, control_pressed, control_disabled, accent_tint, success_tint, warning_tint, danger_tint, info_tint, selection, embedded, pane_header, splitter, tab, menu, tooltip, scroll_thumb, scroll_track, status | Background color role: canvas, panel, raised, card, overlay, field, control or tint |
| `template` | text | Layout file used as a template for items or tab pages that the program adds |

## `include` in a layout

Embeds another layout file, its components are accessible by name. A value without a name sets `file`.

| | Type | |
| --- | --- | --- |
| `file` | text | Layout file to include, relative to this layout. Its components are accessible by name |

Not supported: `anchor`, `pivot`, `pos`, `size`, `fill`, `padding`, `visible`, `enabled`, `glass`, `grip_reach`, `grip_size`, `hover`, `hover_amount`, `hover_time`, `intro`, `intro_delay`, `intro_easing`, `intro_offset`, `intro_time`, `layer`, `lift`, `max_size`, `min_size`, `parent`, `preserve_focus`, `resizable`, `resize`, `scale`, `shown`, `slide`, `slide_as_unit`, `slide_time`, `tooltip`, `z`.
