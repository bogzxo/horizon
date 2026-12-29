# Layouts: elements for tools

## `text_area` in a layout

Multiline text field.

| | Type | |
| --- | --- | --- |
| `text` | text | Initial text |
| `label` | text | Label above the field |
| `error` | text | Error message below the field, in red. Empty: no error |
| `placeholder` | text | Placeholder text while empty |
| `read_only` | bool | Whether the text is read-only: it can be selected and copied |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on every change, `value` is the current text |

## `tab_strip` in a layout

Document tabs with close buttons.

| | Type | |
| --- | --- | --- |
| `max_tab_width` | number | Maximum tab width. Longer titles are shortened in the middle. 0: no limit |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |

## `tree_view` in a layout

Tree view with icons.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `focus_line` | bool | Whether an accent line is shown at the top edge while focused |
| `guides` | bool | Whether the tree shows indent guides |
| `indent` | number | Indentation per tree level |
| `key_events` | bool | Whether key presses in the selected row are sent to on_tree_key |
| `radius` | number | Corner radius of the background. 0 uses the radius of the skin |
| `row_height` | number | Row height. 0 fits one line of text |
| `takes_keys` | bool | Whether a click focuses the tree. Arrow keys then move the selection |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `toggle_on_click` | bool | Whether a click anywhere on a row expands it, not only a click on the arrow |

## `code_editor` in a layout

Code editor with line numbers and syntax highlighting.

| | Type | |
| --- | --- | --- |
| `text` | text | Initial text |
| `label` | text | Label above the field |
| `color` | color | Background color of the code. Default: field color of the skin |
| `check_syntax` | bool | Whether the code is checked while typing and syntax errors are underlined |
| `error` | text | Error message below the field, in red. Empty: no error |
| `highlight` | bool | Whether the code has HIDL syntax highlighting |
| `line_numbers` | bool | Whether line numbers are shown |
| `read_only` | bool | Whether the code is read-only. Caret and selection still work |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on every change, `value` is the current text |

## `breadcrumbs` in a layout

Breadcrumb path.

| | Type | |
| --- | --- | --- |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |

## `drawing` in a layout

Canvas for custom drawing.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `navigable` | bool | Whether the mouse wheel zooms and the middle and right buttons pan |
| `pan` | vec2 | Pan: offset of the drawing center from the component center in screen units |
| `zoom` | number | Zoom: screen units per drawing unit |

## `dock_workspace` in a layout

Dockable panes with tabs and splitters. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `chrome` | auto, none, flat, embedded, carded | Style of the pane frames: true, false, auto, none, embedded, carded or flat |
| `chrome_style` | auto, none, flat, embedded, carded | Style of the pane frames: auto, none, embedded, carded or flat |
| `header_height` | number | Height of the header and tab strip of a pane |
| `splitter_size` | number | Thickness of the splitters between panes |

## `code` in a layout

Read-only code with syntax highlighting.

| | Type | |
| --- | --- | --- |
| `text` | text | Code to show |
| `line_numbers` | bool | Whether line numbers are shown |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |

## `color_picker` in a layout

Color picker with hue, saturation, value and alpha.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `intensity` | number | HDR intensity as a factor of the color, 1 (SDR) to 4 |
| `show_alpha` | bool | Whether the color picker has an alpha slider |
| `show_intensity` | bool | Whether HDR intensity and gamut are always shown, also for SDR colors |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | what it holds | called on every color change, `value` is the new color |

## `menu_bar` in a layout

Menu bar.

| | Type | |
| --- | --- | --- |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |

## `status_bar` in a layout

Status bar with left and right items.

| | Type | |
| --- | --- | --- |
| `color` | color | Color. Default: color of the skin |
| `text_color` | color | Text color. Default: color of the skin |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |

## `title_bar` in a layout

Window title bar. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `caption` | text | Secondary text after the title. Shortened or hidden when space is limited |
| `document_modified` | bool | Whether a dot after the title marks unsaved changes |
| `height` | number | Minimum height of the bar |
| `icon` | text | Codicon in front of the text, such as save, folder, git-branch or play. $(name) inserts an icon in any text |
| `icon_color` | color | Color of the icon. Default: accent color of the skin |
| `icon_file` | text | Image file for the icon, tinted with icon_color or the accent color |
| `pixel_sized` | bool | Whether height, title and buttons use physical pixels and ignore the UI scale |
| `proxy_icon` | text | Icon of the file in the title bar |
| `proxy_icon_color` | color | Color of the file icon. Default: color of the theme |
| `proxy_path` | text | File path of the window. Its icon can be dragged out of the title bar as the file |
| `spacing` | number | Space between children. Negative: use the spacing of the skin |
| `stretch` | bool | Whether children fill the cross axis: the width of a vertical stack, the height of a horizontal one |
| `text_scale` | number | Text size as a multiple of the size of the skin. 0 uses the size of the skin |
| `title` | text | Title of the bar. Empty uses the window title |
| `window_buttons` | bool | Whether the title bar has minimize, maximize and close buttons |
