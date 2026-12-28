//! What every property a layout can set does, in a sentence or two, for an editor to show when somebody rests the pointer
//! on one (C# `UIPropertyHelp`). A property means the same thing on every kind that has it unless the kind says
//! otherwise: `value` on a slider is a number and on a selector the option it shows, so those are looked up as
//! `kind.name` first. A property in neither comes back empty, add it here when a component gets a new one.
//!
//! `describe`, `knows` and the registries (`KINDS`, `EVENT_PROPERTIES`, [`kind_properties`]) are what an editor and
//! the test that every supported key is described use, so the table cannot fall behind the script layer unseen.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The text of every property the C# table has, in its order. A name written twice says what the last one says.
const HELP: &[(&str, &str)] = &[
    (
        "name",
        "what the component is called, which is the name of its variable in the code and what the program finds it by with layout.Get",
    ),
    (
        "kind",
        "what sort of component it is, which can't be changed here, delete it and add another to change it",
    ),
    (
        "pos",
        "where it is, measured from its anchor in the parent, x to the right and y up",
    ),
    (
        "size",
        "how big it is, 0 either way for as big as what is in it needs",
    ),
    (
        "anchor",
        "which point of the parent it hangs off, center, top_left, bottom and so on",
    ),
    (
        "pivot",
        "which point of the component is put on the anchor, left alone it is the same point as the anchor",
    ),
    (
        "fill",
        "stretches it to the width, the height or both of what its parent has room for, whatever its size says",
    ),
    (
        "padding",
        "room kept free inside its edges before what is in it starts, one number for all four or left, top, right, bottom",
    ),
    (
        "scale",
        "multiplies the size it works out for itself, for when it has no size of its own",
    ),
    (
        "visible",
        "whether it is drawn at all, a hidden component takes no room either",
    ),
    (
        "enabled",
        "whether it can be used, a disabled control is drawn greyed out and ignores the pointer and the pad",
    ),
    (
        "lift",
        "how far the shadow under it reaches, in pixels, 0 for none, a card or a dialog lifted off what's behind it",
    ),
    (
        "glass",
        "a blur of whatever is behind it laid under it, how far it smears in pixels, 0 for none, its background goes see through over it",
    ),
    (
        "z",
        "above 0 it is drawn after everything else in the layout, the higher the more on top, and nothing it is inside of cuts it off (a badge over a card)",
    ),
    (
        "layer",
        "a name it shares with other parts of the layout so the program can show and hide them together, compositor.hidden_layers says which start out hidden",
    ),
    (
        "tooltip",
        "what comes up when the pointer rests on it, like this",
    ),
    (
        "intro",
        "how it makes its entrance when the layout is shown, a fade, a pop or a slide, none for just being there",
    ),
    (
        "intro_delay",
        "how many seconds after the layout appears its entrance starts, add it up down a list for one after the other",
    ),
    ("intro_time", "how many seconds its entrance takes"),
    (
        "intro_offset",
        "where a slide comes in from, measured from where it belongs, (-300, 0) is from the left",
    ),
    (
        "hover",
        "what it does while the pointer is over it or anything in it, or a pad is on it, grow, shrink, lift, nudge, pulse or glow, none for nothing",
    ),
    (
        "hover_amount",
        "how much of the hover, 0 for what suits it, a fraction of its size for grow, shrink and pulse, units for lift and nudge, times the skin's hover color for glow",
    ),
    (
        "hover_time",
        "how many seconds the hover takes to come on, and to go off again",
    ),
    (
        "slide",
        "which way it goes when it's put away (shown set to false), left, right, up or down, the room it takes going with it, none for at once",
    ),
    (
        "slide_as_unit",
        "whether its whole surface (shadow, glass and lining) slides with what's in it, cut off at its edge rather than fading, the way a drawer does",
    ),
    ("slide_time", "how many seconds sliding in or out takes"),
    (
        "shown",
        "whether it's wanted on screen, set it and it slides in or out the way slide says, at once without one",
    ),
    (
        "intro_easing",
        "how the entrance is timed, out_cubic, out_back and the rest of them, empty for what the entrance does by itself",
    ),
    (
        "resize",
        "which of its edges the pointer can drag to make it bigger or smaller, each gets a tab in its middle",
    ),
    ("min_size", "the smallest a drag on its edges can make it"),
    (
        "max_size",
        "the biggest a drag on its edges can make it, 0 either way for no limit",
    ),
    (
        "color",
        "the color it is drawn in, the skin's own if it is left at nothing",
    ),
    (
        "surface_role",
        "the semantic surface token (canvas, panel, raised, card, overlay, field, control, tint) resolved dynamically from the live skin",
    ),
    (
        "ink_role",
        "the semantic foreground ink token (default, muted, accent, success, warning, danger, info, on_accent) resolved from the live skin",
    ),
    ("text", "text, text(\"what\", at, scale, color)"),
    (
        "text_scale",
        "how big its text is written, 0 for the skin's size, numbers mean sizes in Dead Revolver's font whatever the skin",
    ),
    (
        "style",
        "which piece of the skin's art it wears, the ... button shows them all to pick one by eye. A style is the name less what its pieces end in (_hover, _on, _frame)",
    ),
    (
        "align",
        "where in its box the text sits, left, center, right, top_left and so on",
    ),
    (
        "bold",
        "whether its line of text is written in bold, a heading's",
    ),
    (
        "dim",
        "whether its text is in the dim color of the theme when it has no color of its own, a heading of a side bar or a caption",
    ),
    (
        "max_tab_width",
        "the most a tab is wide, a longer title cut short in the middle with dots, 0 for as wide as its title",
    ),
    (
        "icon_color",
        "the color of its icon, the skin's accent if it is left at nothing",
    ),
    (
        "window_buttons",
        "whether it has the window's minimise, maximise and close at its right end",
    ),
    ("closable", "whether its title bar has an x that closes it"),
    (
        "resize_grip",
        "whether it has a grip in its bottom right corner that drags it bigger and smaller",
    ),
    ("movable", "whether its title bar drags it about"),
    ("title_height", "how tall its title bar is"),
    (
        "pixel_sized",
        "whether its height, title and buttons are in the window's pixels, so it doesn't grow when the UI is drawn bigger",
    ),
    (
        "title_bar.height",
        "how tall the bar is when nothing in it is taller",
    ),
    (
        "dock_workspace.header_height",
        "how tall each docked or floating pane header and tab strip is",
    ),
    (
        "dock_workspace.chrome",
        "show dock chrome with true, hide with false, or choose auto, none, embedded, carded or flat",
    ),
    (
        "dock_workspace.chrome_style",
        "named style of docked pane chrome: auto, none, embedded, carded or flat",
    ),
    (
        "splitter_size",
        "how thick interactive splitters between docked panes are",
    ),
    (
        "title_bar.title",
        "what the bar says, the window's own title when it is left empty",
    ),
    (
        "title_bar.icon_file",
        "an image in place of the icon, tinted with icon_color or the theme's accent",
    ),
    ("window.title", "what its title bar says"),
    (
        "text_color",
        "the color of the words on it, the skin's own if it is left at nothing",
    ),
    (
        "icon",
        "one of the icons every skin has, VS Code's Codicons by name (save, folder, git-branch, play), in front of the words or on its own with none. $(name) does the same in any text",
    ),
    (
        "primary",
        "whether it's the one to press, a dialog's default, filled with the accent where the skin has no art for a button",
    ),
    (
        "danger",
        "whether what it does can't be taken back (Delete, Don't save), filled with the skin's error red where it has no art for a button, and a dialog never starts the keyboard on it",
    ),
    (
        "tone",
        "the semantic color role (neutral, accent, success, warning, danger, info), resolved through the skin's palette",
    ),
    (
        "tinted",
        "whether the button wears a soft tinted pill background and outline in its tone",
    ),
    (
        "background",
        "a piece of the skin's art to draw behind it as a frame, the ... button shows them all",
    ),
    (
        "radius",
        "how round the corners of the box behind it are, 0 for the skin's",
    ),
    (
        "outline",
        "a thin line round it in this color, the edge of a card, nothing for none",
    ),
    (
        "inset",
        "how far in from its edges its background is drawn, a card with a margin round it, what's in it laid out as ever",
    ),
    (
        "include.file",
        "the layout file to build in here, from the folder of this layout, its parts found by name as if they were written here",
    ),
    (
        "template",
        "a layout file every item (or page of tabs) the program adds is made from, for what it only knows about when it runs (a row per save game)",
    ),
    (
        "preview_count",
        "how many items of the template are shown here to stand in for the real ones, the program never sees them",
    ),
    (
        "stagger",
        "how many seconds later each child makes its entrance than the one before, so a list pops up a row at a time",
    ),
    (
        "spacing",
        "the gap between one child and the next, below 0 for the skin's own",
    ),
    (
        "direction",
        "which way the children go, vertical is down, horizontal is across",
    ),
    (
        "stretch",
        "makes every child as wide as a vertical stack, or as tall as a horizontal one",
    ),
    (
        "columns",
        "how many children go side by side before a new row starts",
    ),
    ("offset", "how far down it is scrolled"),
    (
        "wheel_step",
        "how far one notch of the mouse wheel scrolls it",
    ),
    (
        "bar_gap",
        "the room between the scroll bar and what is in it",
    ),
    (
        "fade",
        "how far in from its top and bottom what is in it fades out while there is more of it past that edge, 0 for a hard edge",
    ),
    (
        "space",
        "how much room it takes up, both ways, the skin's spacing if it is left at 0",
    ),
    ("thickness", "how thick the line is"),
    (
        "divider.direction",
        "which way the line runs, horizontal across or vertical up and down",
    ),
    (
        "divider.color",
        "the color of the line, the skin's if it is left at nothing",
    ),
    ("title", "what the bar over it says"),
    (
        "caption",
        "smaller quieter words after the title of a title bar, cut short and then left out when there isn't room",
    ),
    (
        "expanded",
        "whether what is below the bar is showing, a click on the bar folds it away and back out",
    ),
    (
        "collapse_time",
        "how many seconds it takes to fold away or out, 0 to snap",
    ),
    (
        "collapsible.header_height",
        "how tall the bar is, 0 for as tall as a line of text needs",
    ),
    (
        "collapsible.style",
        "which piece of the skin's art the bar wears, with _hover on the end under the pointer, a flat bar if the skin has none",
    ),
    (
        "title_color",
        "the color of the title and the arrow, nothing for the skin's",
    ),
    (
        "on_toggled",
        "the function the program has called when it is folded away or opened",
    ),
    (
        "tabs",
        "the names of the tabs, in order, one page for each, the children of the tabs being the pages",
    ),
    ("tabs.selected", "which page is open, counted from 0"),
    (
        "header_height",
        "how tall the strip of tabs is, 0 for as tall as a line of text needs",
    ),
    (
        "header_align",
        "where the tabs sit across their strip, left, center or right, at the left unless it says",
    ),
    (
        "tab_padding",
        "room inside each tab either side of its title, so the pill under the open one isn't tight round its words",
    ),
    (
        "prev_hint",
        "text at the left end of the strip, the button that goes to the tab before (LB)",
    ),
    (
        "next_hint",
        "text at the right end of the strip, the button that goes to the next tab (RB)",
    ),
    (
        "accent",
        "the color of the open tab's name and the line under it, nothing for the skin's accent",
    ),
    ("label", "the words on it"),
    (
        "lbl_scale",
        "how big the words on it are, 0 for the skin's size",
    ),
    (
        "selected",
        "draws it as the chosen one of a group, the way a pad sees which button it is on",
    ),
    (
        "animated",
        "whether it gives a little, a bump when it lights up and a squeeze when it is pressed",
    ),
    (
        "indicator",
        "an edge that gets a line in the accent while it is selected, the bar down the left of an activity bar, \"left\"",
    ),
    ("indent", "how far in a level of the tree is"),
    (
        "row_height",
        "how tall a row is, 0 for as tall as a line of its text and a little",
    ),
    ("guides", "whether lines run down the levels of the tree"),
    (
        "toggle_on_click",
        "whether a click on a row that opens opens it, not only a click on its chevron",
    ),
    (
        "takes_keys",
        "whether it takes the keyboard when it is clicked, its arrows walking the rows",
    ),
    ("notifications.width", "how wide a card is"),
    ("zoom", "how many units on screen a unit of the drawing is"),
    (
        "pan",
        "where the middle of the drawing is from the middle of the component, in units on screen",
    ),
    (
        "navigable",
        "whether the wheel zooms and the middle and right buttons pan by themselves",
    ),
    (
        "on_pointer",
        "called with what the pointer does in it, { kind, at, shift, control }, at in the drawing's units",
    ),
    (
        "on_key",
        "called with a key while it has the keyboard, by name (left, right, delete, space, a letter)",
    ),
    ("clear", "rubs out everything drawn, clear()"),
    ("rect", "a filled box, rect(min, max, color)"),
    (
        "frame",
        "the edge of a box, frame(min, max, thickness, color)",
    ),
    ("line", "where a dashed line is drawn across, 0 for none"),
    (
        "sprite",
        "a frame of a sprite into a box, sprite(art, \"animation\", frame, min, max, tint, mirrored)",
    ),
    (
        "fit",
        "zooms and pans so a part of the drawing fills it, fit(min, max, margin)",
    ),
    (
        "fields",
        "what the form has a row for, a list of { key, title, kind, choices, default, unset, help, group }",
    ),
    (
        "values",
        "what every field is set to, an object by key, a field it hasn't got unset",
    ),
    ("caption_width", "how wide the name of a field is"),
    (
        "row_width",
        "how wide a row of it is, the name and what sets it",
    ),
    (
        "on_cleared",
        "the function the program has called with the key of a field taken back out by its x",
    ),
    (
        "get",
        "what a field is set to, get(\"key\"), null when it isn't",
    ),
    (
        "on_resize_end",
        "called with its size once an edge has been let go of",
    ),
    (
        "clip",
        "whether what is in it is cut off at its edges rather than spilling over what's next to it",
    ),
    (
        "view_size",
        "how big it is in its own units at the zoom it is at",
    ),
    (
        "freeze_first",
        "whether the first column stays on the left as the rest scroll across",
    ),
    (
        "most_shown",
        "the most cards up at once, the oldest goes when another comes",
    ),
    (
        "show",
        "puts a card up, show(\"what it says\", \"an icon\")",
    ),
    ("state", "whether it is on"),
    (
        "toggle.style",
        "which pair of the skin's art its box wears, the name less the _on and _off its two pieces end in",
    ),
    (
        "textbox.style",
        "which piece of the skin's art the box wears, the name less the _focused its typed-in piece ends in, textbox for the skin's own",
    ),
    (
        "number_box.style",
        "which piece of the skin's art the text in the box wears, the name less the _focused its typed-in piece ends in, textbox for the skin's own",
    ),
    (
        "options",
        "what it can be set to, in the order it steps through them",
    ),
    ("value", "what it is set to"),
    ("selector.value", "which of the options it shows"),
    ("dropdown.value", "which of the options is picked"),
    ("list.value", "the item that is picked"),
    ("slider.value", "where the handle is, between min and max"),
    ("number_box.value", "the number in it"),
    ("meter.value", "how full it is, from 0 to 1"),
    (
        "max_rows",
        "how many options the open list shows at once, the mouse wheel gets to the rest",
    ),
    ("items", "the rows of the list"),
    ("index", "which row is picked, counted from 0, -1 for none"),
    (
        "rows",
        "how many rows are in sight at once, the rest scroll",
    ),
    (
        "list.style",
        "a piece of the skin's art to draw behind the rows, nothing for the plain box of a field",
    ),
    ("min", "the value at the left end"),
    ("max", "the value at the right end"),
    (
        "step",
        "what the value goes up and down in, 0 for anything in between",
    ),
    (
        "handle",
        "which piece of the skin's art the handle wears, the bar under it goes by style",
    ),
    (
        "placeholder",
        "the faint text shown while it is empty, to say what goes in it",
    ),
    (
        "max_length",
        "the most characters it takes, typing past it does nothing",
    ),
    (
        "secret",
        "whether a dot is shown for each letter, as for a password, and nothing of it is copied or kept",
    ),
    (
        "button",
        "the words on a button inside the box at one end, nothing for no button",
    ),
    (
        "button_side",
        "which end of the box its button sits at, left or right",
    ),
    ("button_width", "how wide the button in the box is"),
    (
        "drag_step",
        "how much dragging across the box by a unit changes the number",
    ),
    (
        "allow_decimals",
        "whether the box takes fractional numbers with a decimal point rather than rounding to whole numbers",
    ),
    (
        "is_integer",
        "whether the box only takes whole numbers, rounding anything else",
    ),
    (
        "show_alpha",
        "whether it has a strip for how see-through the color is",
    ),
    (
        "intensity",
        "the HDR brightness multiplier applied to the color, from 1 for standard range up to 4",
    ),
    (
        "show_intensity",
        "whether it shows the HDR intensity strip and gamut readout even for a standard range color",
    ),
    ("progress", "how full it is, from 0 to 1"),
    (
        "ghost",
        "how full the fill behind the fill is, 0 to 1, what a hit took off showing for a moment before it catches up. The program tweens it, the bar doesn't by itself",
    ),
    ("ghost_color", "the color of the ghost behind the fill"),
    (
        "fill_color",
        "the color of the fill, nothing for the skin's art or accent",
    ),
    (
        "reverse",
        "fills from the right instead of the left, for the bar of the player on the right",
    ),
    (
        "segments",
        "how many pieces the fill is cut into, 1 for one bar, 4 for a meter that is spent a quarter at a time",
    ),
    ("show_text", "writes the percentage on the bar"),
    (
        "progress_bar.style",
        "which set of the skin's art the bar wears, the name less the _frame and _fill its pieces end in",
    ),
    (
        "slider.style",
        "which set of the skin's art the bar under the handle wears, the name less _frame and _fill",
    ),
    ("unit", "written after the number, smaller (ms, fps, %)"),
    (
        "graph.unit",
        "what the values are counted in, written after the top of the graph in its corner",
    ),
    (
        "unit_color",
        "the color of the unit, the number's fainter if it is left at nothing",
    ),
    (
        "unit_scale",
        "how big the unit is written, 0 for the skin's size, which next to a big number is smaller than it",
    ),
    (
        "wrap_around",
        "a component, or a list of them, that wrapped text runs round instead of over, a line cut short where one is in its way. An image of a file goes by the shape of what is drawn in it, anything else by its box",
    ),
    (
        "markdown",
        "reads the text as markdown, **bold**, *italic*, `code`, # headings, - lists, > quotes, --- rules and [links](https://example.com). The [b], [i], [color:#ff8040] and [size:1.5] tags work whether it is on or not",
    ),
    (
        "code_language",
        "what a block of code in the markdown is colored as when its fence names no language, hidl or cs the way a fence would say it, nothing for code in one color",
    ),
    (
        "wrap",
        "breaks text that is wider than the label into more lines instead of running off the edge",
    ),
    (
        "region",
        "which piece of the skin's art it shows, the ... button shows them all",
    ),
    (
        "file",
        "a PNG to show instead of a piece of the skin, the path from the game's folder",
    ),
    (
        "tint",
        "a color the image is multiplied by, white for as it is",
    ),
    (
        "track_color",
        "the color of the part of the bar with nothing in it",
    ),
    (
        "whole",
        "how much the whole bar stands for, 0 for everything in it added up",
    ),
    (
        "marker",
        "a line across the bar this far along, in what its pieces are measured in, below 0 for none",
    ),
    (
        "ahead_opacity",
        "how much of itself what is past the marker is drawn with, less to have it fill up as the marker goes",
    ),
    ("bars", "how many bars it has room for"),
    (
        "bar_width",
        "how wide a bar is with the gap after it, 0 for as wide as it takes to fill the graph",
    ),
    ("top", "the value the top of the graph stands for"),
    (
        "budget",
        "what a bar may come to before it changes color, 0 for bars that never do",
    ),
    (
        "boxed",
        "sits it in a box with a line halfway up, the way a graph on a card does",
    ),
    (
        "peaks_only",
        "draws only the worst of every bar, as one solid bar",
    ),
    (
        "read_only",
        "whether the code can only be read, the caret and the selection still go about it",
    ),
    (
        "highlight",
        "whether the code is colored as HIDL, off for any other kind of text",
    ),
    (
        "check_syntax",
        "whether the code is parsed a moment after every change and what the parser doesn't like is underlined",
    ),
    (
        "code_editor.color",
        "what it is filled with behind the code, nothing for the skin's field color",
    ),
    ("line_numbers", "numbers the lines down the left"),
    (
        "on_pressed",
        "the function the program has called when it is pressed",
    ),
    (
        "on_changed",
        "the function the program has called when what it is set to changes",
    ),
    (
        "on_submitted",
        "the function the program has called when enter is pressed in it",
    ),
    (
        "on_activated",
        "the function the program has called when a row is chosen with a double click or the pad's A",
    ),
    (
        "on_button",
        "the function the program has called when the button in the box is pressed",
    ),
    (
        "on_value_changed",
        "the function the program has called when the number changes",
    ),
    (
        "on_resize",
        "the function the program has called when an edge is dragged",
    ),
    (
        "on_layout_changed",
        "the function the program has called when panels are docked, resized, floated, or toggled",
    ),
    (
        "on_visibility_changed",
        "the function the program has called when a pane becomes visible or hidden",
    ),
    (
        "on_active_changed",
        "the function the program has called when the active pane changes",
    ),
    (
        "spr_scale",
        "the old name of scale, still read so old layouts load",
    ),
    (
        "on_press",
        "the old name of on_pressed, still read so old layouts load",
    ),
];

/// The properties the Rust script layer takes that the C# table has no line for.
const RUST_HELP: &[(&str, &str)] = &[
    (
        "parent",
        "the component it is put into, nothing for the layout itself",
    ),
    ("label.text", "the words it shows"),
    ("textbox.text", "what is in it at the start"),
    ("readout.text", "the number it shows, as text"),
    ("badge.text", "the letters or the number in it"),
    ("code.text", "the code it shows"),
    ("code_editor.text", "what is in it at the start"),
    ("text_area.text", "what is in it at the start"),
    ("text_area.read_only", "whether the text can only be read, selected and copied"),
    (
        "preserve_focus",
        "whether a press on it, or on anything inside it, leaves the keyboard with whatever has it now, for a toolbar over a text one is typing in",
    ),
    (
        "button.flat",
        "draws it without a body or a border until the pointer is on it, chosen it gets a light tint of the accent",
    ),
    (
        "button.suppress_selected_fill",
        "leaves out the tint and the border a flat button gets while it is chosen, for a layout that marks the chosen one itself",
    ),
    (
        "resizable",
        "whether the pointer can drag its edges to make it bigger or smaller, the edges that can be dragged are the ones resize names",
    ),
    (
        "grip_size",
        "how thick the strip along an edge is that the pointer drags to resize it, in pixels",
    ),
    (
        "grip_reach",
        "how far outside its edge the pointer still finds the resize strip, in pixels",
    ),
    (
        "on_click",
        "what to run when it is pressed, the same as on_pressed",
    ),
    (
        "on_clicked",
        "what to run when it is pressed, the same as on_pressed",
    ),
    (
        "on_change",
        "what to run when its value or state changes, the same as on_changed",
    ),
    (
        "on_state_changed",
        "what to run when its state changes, the same as on_changed",
    ),
    (
        "on_text_changed",
        "what to run when the text in it changes, the same as on_changed",
    ),
    (
        "on_selected",
        "what to run when one of its items is picked, with the item",
    ),
    (
        "on_select",
        "what to run when one of its items is picked, with the item, the same as on_selected",
    ),
    (
        "on_selection_changed",
        "what to run when the selection moves to another item, the same as on_selected",
    ),
    (
        "on_index_changed",
        "what to run when the item it shows changes, the same as on_selected",
    ),
    (
        "on_submit",
        "what to run when enter is pressed in it, the same as on_submitted",
    ),
    (
        "on_enter",
        "what to run when enter is pressed in it, the same as on_submitted",
    ),
    (
        "on_command",
        "what to run when a command of its menu or bar is chosen, with the command",
    ),
    (
        "on_header_pressed",
        "what to run when the header of a column is pressed, with the column",
    ),
    (
        "on_tree_key",
        "what to run when a key is pressed while a row of the tree has the focus, with the row and the key",
    ),
    ("on_close", "what to run when its close button is pressed"),
    (
        "on_minimize",
        "what to run when its minimise button is pressed",
    ),
    (
        "on_maximize",
        "what to run when its maximise button is pressed",
    ),
    (
        "on_restore",
        "what to run when its restore button is pressed",
    ),
    (
        "selectable",
        "whether the pointer can select its text and the keyboard copy it, a selectable label takes the keyboard when it is pressed",
    ),
    (
        "segment_gap",
        "how many pixels of gap there are between the segments of a bar that is cut into segments",
    ),
    (
        "empty",
        "whether it is left empty and shows nothing until somebody types a number, rather than always holding one",
    ),
    (
        "precision",
        "how many digits after the point its number is written with",
    ),
    ("dot", "whether a dot is drawn in front of what it says"),
    (
        "pulse",
        "whether its dot swells and fades again and again to ask for a look",
    ),
    (
        "focus_line",
        "whether a thin line of the accent runs along its top while it has the keyboard",
    ),
    (
        "key_events",
        "whether the keys pressed on the row that is picked are handed to the program as events, on_tree_key says what to run",
    ),
    (
        "document_modified",
        "whether a dot of the accent after the title says the document has changes that are not saved",
    ),
    (
        "proxy_path",
        "the path of the file the window stands for, its proxy icon is the file when it is dragged out of the bar",
    ),
    (
        "proxy_icon",
        "the icon the bar shows for the file the window stands for",
    ),
    (
        "proxy_icon_color",
        "the color of that icon, the theme's own if it is left at nothing",
    ),
];

/// Every kind a layout can make by `compositor.<kind>`, by the name a layout makes it by. Host kinds are the host's.
pub const KINDS: &[&str] = &[
    "label",
    "button",
    "toggle",
    "progress_bar",
    "slider",
    "textbox",
    "panel",
    "group",
    "stack",
    "grid",
    "scroll",
    "divider",
    "spacer",
    "list",
    "dropdown",
    "selector",
    "number_box",
    "tabs",
    "collapsible",
    "readout",
    "meter",
    "graph",
    "segments",
    "badge",
    "symbol",
    "notifications",
    "sparks",
    "tab_strip",
    "image",
    "window",
    "tree_view",
    "code_editor",
    "text_area",
    "breadcrumbs",
    "drawing",
    "dock_workspace",
    "code",
    "color_picker",
    "menu_bar",
    "status_bar",
    "title_bar",
    "table",
    "form",
    "include",
];

/// Every `on_*` name a layout can give a handler to, which are accepted by every kind.
pub const EVENT_PROPERTIES: &[&str] = &[
    "on_click",
    "on_clicked",
    "on_press",
    "on_pressed",
    "on_button",
    "on_changed",
    "on_toggled",
    "on_value_changed",
    "on_state_changed",
    "on_text_changed",
    "on_change",
    "on_selected",
    "on_select",
    "on_selection_changed",
    "on_index_changed",
    "on_submit",
    "on_submitted",
    "on_enter",
    "on_activated",
    "on_command",
    "on_layout_changed",
    "on_header_pressed",
    "on_tree_key",
    "on_active_changed",
    "on_visibility_changed",
    "on_cleared",
    "on_pointer",
    "on_key",
    "on_close",
    "on_minimize",
    "on_maximize",
    "on_restore",
];

struct Tables {
    by_name: HashMap<&'static str, &'static str>,
    by_kind: HashMap<&'static str, HashMap<&'static str, &'static str>>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut by_name = HashMap::new();
        let mut by_kind: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
        for (key, text) in HELP.iter().chain(RUST_HELP) {
            by_name.insert(*key, *text);
            if let Some((kind, name)) = key.split_once('.') {
                by_kind.entry(kind).or_default().insert(name, *text);
            }
        }
        Tables { by_name, by_kind }
    })
}

/// What a property does, `kind.name` first and the name on its own after that, empty for one nobody wrote anything
/// down for. `kind` is what a layout calls the component (`"progress_bar"`, `"slider"`), `None` if unknown.
#[must_use]
pub fn describe(kind: Option<&str>, name: &str) -> &'static str {
    let tables = tables();
    match (kind, name) {
        (Some(kind), "label") if super::fields::is_one(kind) => return super::fields::LABEL,
        (Some(kind), "error") if super::fields::is_one(kind) => return super::fields::ERROR,
        _ => {}
    }
    kind.and_then(|kind| tables.by_kind.get(kind))
        .and_then(|by_name| by_name.get(name))
        .or_else(|| tables.by_name.get(name))
        .copied()
        .unwrap_or("")
}

/// Whether anything is written down for a property on its own.
#[must_use]
pub fn knows(name: &str) -> bool {
    tables().by_name.contains_key(name)
}

thread_local! {
    static SEEN: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// Called by the script layer's own check of a component's properties, so [`kind_properties`] can read the keys it
/// accepts from the code that accepts them and not from a second list.
pub(super) fn note(accepted: &[&str], common: bool) {
    SEEN.with_borrow_mut(|seen| {
        if let Some(seen) = seen {
            seen.extend(accepted.iter().map(|key| (*key).to_owned()));
            if common {
                seen.extend(super::COMMON_KEYS.iter().map(|key| (*key).to_owned()));
                seen.extend(
                    crate::visual::VISUAL_PROPERTIES
                        .iter()
                        .map(|key| (*key).to_owned()),
                );
            }
        }
    });
}

/// Every property `compositor.<kind>` takes, read from what the script layer accepts when one is made (the `on_*`
/// handler names, which every kind takes, are [`EVENT_PROPERTIES`]). `None` for a kind that is not made by one.
#[must_use]
pub fn kind_properties(kind: &str) -> Option<Vec<String>> {
    if !KINDS.contains(&kind) {
        return None;
    }
    let before = SEEN.replace(Some(Vec::new()));
    let mut ui = crate::Ui::new();
    let source = format!("let probe = compositor.{kind}({{}});");
    let _ = super::ScriptedLayout::load(&mut ui, &source, "properties", Default::default());
    let mut keys = SEEN.replace(before).unwrap_or_default();
    if super::fields::is_one(kind) {
        keys.extend(["label".to_owned(), "error".to_owned()]);
    }
    keys.sort();
    keys.dedup();
    Some(keys)
}
