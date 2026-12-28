# Layouts: elements for tools

## `text_area` in a layout

A field for a text of several lines.

| | Type | |
| --- | --- | --- |
| `text` | text | what is in it at the start |
| `error` | text | what is wrong with what is in it, in red below it, nothing while it is right |
| `label` | text | the words over it that say what goes in it |
| `placeholder` | text | the faint text shown while it is empty, to say what goes in it |
| `read_only` | bool | whether the text can only be read, selected and copied |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on every change, `value` is the current text |

## `tab_strip` in a layout

A row of tabs for documents, with an x on each.

| | Type | |
| --- | --- | --- |
| `max_tab_width` | number | the most a tab is wide, a longer title cut short in the middle with dots, 0 for as wide as its title |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |

## `tree_view` in a layout

A collapsible tree of rows with icons.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `focus_line` | bool | whether a thin line of the accent runs along its top while it has the keyboard |
| `guides` | bool | whether lines run down the levels of the tree |
| `indent` | number | how far in a level of the tree is |
| `key_events` | bool | whether the keys pressed on the row that is picked are handed to the program as events, on_tree_key says what to run |
| `radius` | number | how round the corners of the box behind it are, 0 for the skin's |
| `row_height` | number | how tall a row is, 0 for as tall as a line of its text and a little |
| `takes_keys` | bool | whether it takes the keyboard when it is clicked, its arrows walking the rows |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `toggle_on_click` | bool | whether a click on a row that opens opens it, not only a click on its chevron |

## `code_editor` in a layout

Code or text to write in, with line numbers and colors.

| | Type | |
| --- | --- | --- |
| `text` | text | what is in it at the start |
| `color` | color | what it is filled with behind the code, nothing for the skin's field color |
| `check_syntax` | bool | whether the code is parsed a moment after every change and what the parser doesn't like is underlined |
| `error` | text | what is wrong with what is in it, in red below it, nothing while it is right |
| `highlight` | bool | whether the code is colored as HIDL, off for any other kind of text |
| `label` | text | the words over it that say what goes in it |
| `line_numbers` | bool | numbers the lines down the left |
| `read_only` | bool | whether the code can only be read, the caret and the selection still go about it |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | text | called on every change, `value` is the current text |

## `breadcrumbs` in a layout

Where something is, as a path of pieces.

| | Type | |
| --- | --- | --- |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |

## `drawing` in a layout

An empty area the program or the layout draws on itself.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `navigable` | bool | whether the wheel zooms and the middle and right buttons pan by themselves |
| `pan` | vec2 | where the middle of the drawing is from the middle of the component, in units on screen |
| `zoom` | number | how many units on screen a unit of the drawing is |

## `dock_workspace` in a layout

Dockable panes with tabs and splitters. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `chrome` | auto, none, flat, embedded, carded | show dock chrome with true, hide with false, or choose auto, none, embedded, carded or flat |
| `chrome_style` | auto, none, flat, embedded, carded | named style of docked pane chrome: auto, none, embedded, carded or flat |
| `header_height` | number | how tall each docked or floating pane header and tab strip is |
| `splitter_size` | number | how thick interactive splitters between docked panes are |

## `code` in a layout

A piece of code in its colors, to read.

| | Type | |
| --- | --- | --- |
| `text` | text | the code it shows |
| `line_numbers` | bool | numbers the lines down the left |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |

## `color_picker` in a layout

A color, picked by hue, shade and how solid it is.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `intensity` | number | the HDR brightness multiplier applied to the color, from 1 for standard range up to 4 |
| `show_alpha` | bool | whether it has a strip for how see-through the color is |
| `show_intensity` | bool | whether it shows the HDR intensity strip and gamut readout even for a standard range color |
| `on_changed` | text | Name passed to `on_changed` of all behaviours in the scene, together with the new value |

| Event in an app | `value` | |
| --- | --- | --- |
| `on_changed` | what it holds | called on every color change, `value` is the new color |

## `menu_bar` in a layout

A strip of menus along the top of a window.

| | Type | |
| --- | --- | --- |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |

## `status_bar` in a layout

The strip along the bottom of an editor, pieces on the left and the right.

| | Type | |
| --- | --- | --- |
| `color` | color | the color it is drawn in, the skin's own if it is left at nothing |
| `text_color` | color | the color of the words on it, the skin's own if it is left at nothing |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |

## `title_bar` in a layout

The strip along the top of a window, with its title and buttons. Can contain other elements.

| | Type | |
| --- | --- | --- |
| `caption` | text | smaller quieter words after the title of a title bar, cut short and then left out when there isn't room |
| `document_modified` | bool | whether a dot of the accent after the title says the document has changes that are not saved |
| `height` | number | how tall the bar is when nothing in it is taller |
| `icon` | text | one of the icons every skin has, VS Code's Codicons by name (save, folder, git-branch, play), in front of the words or on its own with none. $(name) does the same in any text |
| `icon_color` | color | the color of its icon, the skin's accent if it is left at nothing |
| `icon_file` | text | an image in place of the icon, tinted with icon_color or the theme's accent |
| `pixel_sized` | bool | whether its height, title and buttons are in the window's pixels, so it doesn't grow when the UI is drawn bigger |
| `proxy_icon` | text | the icon the bar shows for the file the window stands for |
| `proxy_icon_color` | color | the color of that icon, the theme's own if it is left at nothing |
| `proxy_path` | text | the path of the file the window stands for, its proxy icon is the file when it is dragged out of the bar |
| `spacing` | number | the gap between one child and the next, below 0 for the skin's own |
| `stretch` | bool | makes every child as wide as a vertical stack, or as tall as a horizontal one |
| `text_scale` | number | how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin |
| `title` | text | what the bar says, the window's own title when it is left empty |
| `window_buttons` | bool | whether it has the window's minimise, maximise and close at its right end |
