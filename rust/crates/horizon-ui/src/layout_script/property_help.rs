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
        "Name of the component. The code uses it as the variable name and for layout.Get",
    ),
    (
        "kind",
        "Type of the component. Read-only: to change it, delete the component and add another",
    ),
    (
        "pos",
        "Position relative to the anchor in the parent. x points right, y points up",
    ),
    ("size", "Width and height. 0 fits the content"),
    (
        "anchor",
        "Point of the parent that the component is attached to: center, top_left, bottom ...",
    ),
    (
        "pivot",
        "Point of the component that is placed on the anchor. Default: same as the anchor",
    ),
    (
        "fill",
        "Fills the available width, height or both of the parent. Overrides size",
    ),
    (
        "padding",
        "Space between the edges and the content. One number for all sides, or left, top, right, bottom",
    ),
    (
        "scale",
        "Scale factor for the automatic size. Only used without an explicit size",
    ),
    (
        "visible",
        "Whether the component is drawn. A hidden component takes no space",
    ),
    (
        "enabled",
        "Whether the component accepts input. Disabled controls are dimmed",
    ),
    ("lift", "Size of the drop shadow in pixels. 0: no shadow"),
    (
        "glass",
        "Background blur radius in pixels. 0: no blur. The background becomes translucent",
    ),
    (
        "z",
        "Draw order. Values above 0 are drawn on top of the layout and aren't clipped by the parent",
    ),
    (
        "layer",
        "Layer name. The program shows and hides all components of a layer together. compositor.hidden_layers sets the layers hidden at start",
    ),
    ("tooltip", "Text of the tooltip"),
    (
        "intro",
        "Entrance animation when the layout is shown: fade, pop, slide or none",
    ),
    (
        "intro_delay",
        "Delay of the entrance animation in seconds. Increase it per item for a staggered list",
    ),
    (
        "intro_time",
        "Duration of the entrance animation in seconds",
    ),
    (
        "intro_offset",
        "Start offset of a slide animation. (-300, 0) starts on the left",
    ),
    (
        "hover",
        "Animation on hover or gamepad focus: grow, shrink, lift, nudge, pulse, glow or none",
    ),
    (
        "hover_amount",
        "Strength of the hover animation. 0 uses the default. A fraction of the size for grow, shrink and pulse, units for lift and nudge, a factor of the hover color for glow",
    ),
    (
        "hover_time",
        "Duration of the hover animation in seconds, for both directions",
    ),
    (
        "slide",
        "Direction in which the component slides out when shown is false: left, right, up, down or none. Its space collapses with it",
    ),
    (
        "slide_as_unit",
        "Whether surface, shadow and content slide as a unit and are clipped at the edge, like a drawer",
    ),
    ("slide_time", "Duration of the slide animation in seconds"),
    (
        "shown",
        "Whether the component is on screen. A change plays the slide animation if one is set",
    ),
    (
        "intro_easing",
        "Easing of the entrance animation, such as out_cubic or out_back. Empty uses the default of the animation",
    ),
    (
        "resize",
        "Edges that can be dragged to resize the component",
    ),
    ("min_size", "Minimum size when resized"),
    ("max_size", "Maximum size when resized. 0: no limit"),
    ("color", "Color. Default: color of the skin"),
    (
        "surface_role",
        "Background color role: canvas, panel, raised, card, overlay, field, control or tint",
    ),
    (
        "ink_role",
        "Text color role: default, muted, accent, success, warning, danger, info or on_accent",
    ),
    ("text", "Draws text: text(\"what\", at, scale, color)"),
    (
        "text_scale",
        "Text size as a multiple of the size of the skin. 0 uses the size of the skin",
    ),
    (
        "style",
        "Skin sprite of the component. The ... button opens a list. The name excludes suffixes such as _hover, _on and _frame",
    ),
    (
        "align",
        "Alignment of the text: left, center, right, top_left ...",
    ),
    ("bold", "Whether the text is bold"),
    (
        "dim",
        "Whether the text uses the muted color of the theme. Ignored if color is set",
    ),
    (
        "max_tab_width",
        "Maximum tab width. Longer titles are shortened in the middle. 0: no limit",
    ),
    (
        "icon_color",
        "Color of the icon. Default: accent color of the skin",
    ),
    (
        "window_buttons",
        "Whether the title bar has minimize, maximize and close buttons",
    ),
    ("closable", "Whether the title bar has a close button"),
    (
        "resize_grip",
        "Whether the window has a resize grip in the bottom right corner",
    ),
    (
        "movable",
        "Whether the title bar can be dragged to move the window",
    ),
    ("title_height", "Height of the title bar"),
    (
        "pixel_sized",
        "Whether height, title and buttons use physical pixels and ignore the UI scale",
    ),
    ("title_bar.height", "Minimum height of the bar"),
    (
        "dock_workspace.header_height",
        "Height of the header and tab strip of a pane",
    ),
    (
        "dock_workspace.chrome",
        "Style of the pane frames: true, false, auto, none, embedded, carded or flat",
    ),
    (
        "dock_workspace.chrome_style",
        "Style of the pane frames: auto, none, embedded, carded or flat",
    ),
    ("splitter_size", "Thickness of the splitters between panes"),
    (
        "title_bar.title",
        "Title of the bar. Empty uses the window title",
    ),
    (
        "title_bar.icon_file",
        "Image file for the icon, tinted with icon_color or the accent color",
    ),
    ("window.title", "Title of the title bar"),
    ("text_color", "Text color. Default: color of the skin"),
    (
        "icon",
        "Codicon in front of the text, such as save, folder, git-branch or play. $(name) inserts an icon in any text",
    ),
    (
        "primary",
        "Whether this is the default button. Filled with the accent color",
    ),
    (
        "danger",
        "Whether the action is destructive (Delete, Don't Save). Filled with the error color. Never focused first in a dialog",
    ),
    (
        "tone",
        "Color role: neutral, accent, success, warning, danger or info",
    ),
    (
        "tinted",
        "Whether the button has a tinted background and an outline in its tone",
    ),
    (
        "background",
        "Skin sprite for the frame. The ... button opens a list",
    ),
    (
        "radius",
        "Corner radius of the background. 0 uses the radius of the skin",
    ),
    ("outline", "Border color. Empty: no border"),
    (
        "inset",
        "Distance between the edges and the background. Doesn't affect the content",
    ),
    (
        "include.file",
        "Layout file to include, relative to this layout. Its components are accessible by name",
    ),
    (
        "template",
        "Layout file used as a template for items or tab pages that the program adds",
    ),
    (
        "preview_count",
        "Number of placeholder items in the preview. The program doesn't see them",
    ),
    (
        "stagger",
        "Delay between the entrance animations of consecutive children in seconds",
    ),
    (
        "spacing",
        "Space between children. Negative: use the spacing of the skin",
    ),
    (
        "direction",
        "Direction of the children: vertical or horizontal",
    ),
    (
        "stretch",
        "Whether children fill the cross axis: the width of a vertical stack, the height of a horizontal one",
    ),
    ("columns", "Number of children per row"),
    ("offset", "Scroll offset from the top"),
    ("wheel_step", "Scroll distance per mouse wheel step"),
    ("bar_gap", "Space between the content and the scroll bar"),
    (
        "fade",
        "Height of the fade at the top and bottom edge while more content follows. 0: no fade",
    ),
    (
        "space",
        "Size of the space in both directions. 0 uses the spacing of the skin",
    ),
    ("thickness", "Thickness of the line"),
    (
        "divider.direction",
        "Direction of the line: horizontal or vertical",
    ),
    (
        "divider.color",
        "Color of the line. Default: color of the skin",
    ),
    ("title", "Title of the header"),
    (
        "caption",
        "Secondary text after the title. Shortened or hidden when space is limited",
    ),
    (
        "expanded",
        "Whether the section is expanded. A click on the header toggles it",
    ),
    (
        "collapse_time",
        "Duration of the expand animation in seconds. 0: no animation",
    ),
    (
        "collapsible.header_height",
        "Height of the header. 0 fits one line of text",
    ),
    (
        "collapsible.style",
        "Skin sprite of the header, with the suffix _hover while hovered. Default: a flat header",
    ),
    (
        "title_color",
        "Color of the title and the arrow. Default: color of the skin",
    ),
    (
        "on_toggled",
        "Called when the section is expanded or collapsed",
    ),
    (
        "tabs",
        "Tab titles in order. The children of the component are the pages",
    ),
    ("tabs.selected", "Index of the open page, starting at 0"),
    (
        "header_height",
        "Height of the tab strip. 0 fits one line of text",
    ),
    (
        "header_align",
        "Alignment of the tabs: left (default), center or right",
    ),
    ("tab_padding", "Horizontal padding inside each tab"),
    (
        "prev_hint",
        "Text at the left end of the tab strip, for the previous tab button (LB)",
    ),
    (
        "next_hint",
        "Text at the right end of the tab strip, for the next tab button (RB)",
    ),
    (
        "accent",
        "Color of the active tab. Default: accent color of the skin",
    ),
    ("label", "Text of the button"),
    ("lbl_scale", "Text size. 0 uses the size of the skin"),
    ("selected", "Whether the button is selected"),
    ("animated", "Whether the button animates on hover and press"),
    (
        "indicator",
        "Edges with an accent line while selected, for example \"left\"",
    ),
    ("indent", "Indentation per tree level"),
    ("row_height", "Row height. 0 fits one line of text"),
    ("guides", "Whether the tree shows indent guides"),
    (
        "toggle_on_click",
        "Whether a click anywhere on a row expands it, not only a click on the arrow",
    ),
    (
        "takes_keys",
        "Whether a click focuses the tree. Arrow keys then move the selection",
    ),
    ("notifications.width", "Width of a card"),
    ("zoom", "Zoom: screen units per drawing unit"),
    (
        "pan",
        "Pan: offset of the drawing center from the component center in screen units",
    ),
    (
        "navigable",
        "Whether the mouse wheel zooms and the middle and right buttons pan",
    ),
    (
        "on_pointer",
        "Handler for pointer input: { kind, at, shift, control }. `at` is in drawing units",
    ),
    (
        "on_key",
        "Handler for key presses while focused. Receives the key name: left, right, delete, space or a letter",
    ),
    ("clear", "Clears the drawing: clear()"),
    ("rect", "Draws a filled rectangle: rect(min, max, color)"),
    (
        "frame",
        "Draws the outline of a rectangle: frame(min, max, thickness, color)",
    ),
    ("line", "Position of a dashed line. 0: no line"),
    (
        "sprite",
        "Draws a sprite frame: sprite(art, \"animation\", frame, min, max, tint, mirrored)",
    ),
    (
        "fit",
        "Zooms and pans to fit an area: fit(min, max, margin)",
    ),
    (
        "fields",
        "Fields of the form: a list of { key, title, kind, choices, default, unset, help, group }",
    ),
    (
        "values",
        "Values of the fields: an object with one entry per key. Missing keys are unset",
    ),
    ("caption_width", "Width of the name column"),
    ("row_width", "Width of a row, name and control included"),
    (
        "on_cleared",
        "Called with the key when a field is reset with its x button",
    ),
    (
        "get",
        "Returns the value of a field: get(\"key\"). null if unset",
    ),
    ("on_resize_end", "Called with the new size after a resize"),
    ("clip", "Whether the content is clipped at the edges"),
    ("view_size", "Size in drawing units at the current zoom"),
    (
        "freeze_first",
        "Whether the first column stays visible when scrolling horizontally",
    ),
    (
        "most_shown",
        "Maximum number of visible notifications. New ones replace the oldest",
    ),
    ("show", "Shows a notification: show(\"message\", \"icon\")"),
    ("state", "Whether the control is on"),
    (
        "toggle.style",
        "Skin sprites of the box, without the suffixes _on and _off",
    ),
    (
        "textbox.style",
        "Skin sprite of the box, without the suffix _focused. Default: textbox",
    ),
    (
        "number_box.style",
        "Skin sprite of the text area, without the suffix _focused. Default: textbox",
    ),
    ("options", "Available options, in order"),
    ("value", "Current value"),
    ("selector.value", "Selected option"),
    ("dropdown.value", "Selected option"),
    ("list.value", "Selected item"),
    ("slider.value", "Value between min and max"),
    ("number_box.value", "Value of the number box"),
    ("meter.value", "Fill level from 0 to 1"),
    (
        "max_rows",
        "Maximum number of options shown in the open list. The rest scrolls",
    ),
    ("items", "Rows of the list"),
    (
        "index",
        "Index of the selected row, starting at 0. -1: none",
    ),
    ("rows", "Number of visible rows. The rest scrolls"),
    (
        "list.style",
        "Skin sprite behind the rows. Default: the background of a field",
    ),
    ("min", "Value at the left end"),
    ("max", "Value at the right end"),
    ("step", "Step size. 0: continuous"),
    (
        "handle",
        "Skin sprite of the handle. `style` sets the track",
    ),
    ("placeholder", "Placeholder text while empty"),
    ("max_length", "Maximum number of characters"),
    (
        "secret",
        "Whether the text is masked, as for a password. Masked text can't be copied and isn't recorded with the input",
    ),
    (
        "button",
        "Text of a button inside the box. Empty: no button",
    ),
    (
        "button_side",
        "Side of the button inside the box: left or right",
    ),
    ("button_width", "Width of the button inside the box"),
    ("drag_step", "Change of the number per unit dragged"),
    (
        "allow_decimals",
        "Whether the box accepts decimals. Otherwise values are rounded",
    ),
    (
        "is_integer",
        "Whether the box only accepts integers. Other values are rounded",
    ),
    ("show_alpha", "Whether the color picker has an alpha slider"),
    (
        "intensity",
        "HDR intensity as a factor of the color, 1 (SDR) to 4",
    ),
    (
        "show_intensity",
        "Whether HDR intensity and gamut are always shown, also for SDR colors",
    ),
    ("progress", "Fill level from 0 to 1"),
    (
        "ghost",
        "Level of the ghost fill behind the fill, from 0 to 1. Shows recent damage, for example. The program animates it",
    ),
    ("ghost_color", "Color of the ghost fill"),
    (
        "fill_color",
        "Color of the fill. Default: sprite or accent color of the skin",
    ),
    ("reverse", "Whether the bar fills from right to left"),
    ("segments", "Number of segments. 1: one continuous bar"),
    ("show_text", "Whether the percentage is shown on the bar"),
    (
        "progress_bar.style",
        "Skin sprites of the bar, without the suffixes _frame and _fill",
    ),
    (
        "slider.style",
        "Skin sprites of the track, without the suffixes _frame and _fill",
    ),
    (
        "unit",
        "Unit shown after the number in smaller text (ms, fps, %)",
    ),
    (
        "graph.unit",
        "Unit of the values, shown at the top of the graph",
    ),
    (
        "unit_color",
        "Color of the unit. Default: muted color of the number",
    ),
    (
        "unit_scale",
        "Text size of the unit. 0 uses the size of the skin",
    ),
    (
        "wrap_around",
        "Component or list of components that wrapped text flows around. Images from files use their visible shape, others their bounds",
    ),
    (
        "markdown",
        "Renders the text as Markdown: **bold**, *italic*, `code`, # headings, - lists, > quotes, --- rules and [links](https://example.com). The tags [b], [i], [color:#ff8040] and [size:1.5] always work",
    ),
    (
        "code_language",
        "Default language for Markdown code blocks without one, such as hidl or cs. Empty: no highlighting",
    ),
    ("wrap", "Whether long text wraps. Otherwise it overflows"),
    ("region", "Skin sprite to show. The ... button opens a list"),
    (
        "file",
        "Image file (PNG) to show instead of a skin sprite, relative to the game folder",
    ),
    (
        "tint",
        "Tint color, multiplied with the image. White: no change",
    ),
    ("track_color", "Color of the empty part of the bar"),
    (
        "whole",
        "Value of the full bar. 0 uses the sum of the segments",
    ),
    (
        "marker",
        "Position of the marker line, in units of the segments. Negative: no marker",
    ),
    ("ahead_opacity", "Opacity of the segments past the marker"),
    ("bars", "Maximum number of bars"),
    (
        "bar_width",
        "Width of a bar with its gap. 0 fills the width of the graph",
    ),
    ("top", "Value at the top of the graph"),
    (
        "budget",
        "Threshold above which a bar changes color. 0: no threshold",
    ),
    (
        "boxed",
        "Whether the graph has a frame and a line at half height",
    ),
    (
        "peaks_only",
        "Whether each bar only shows its maximum as a solid bar",
    ),
    (
        "read_only",
        "Whether the code is read-only. Caret and selection still work",
    ),
    ("highlight", "Whether the code has HIDL syntax highlighting"),
    (
        "check_syntax",
        "Whether the code is checked while typing and syntax errors are underlined",
    ),
    (
        "code_editor.color",
        "Background color of the code. Default: field color of the skin",
    ),
    ("line_numbers", "Whether line numbers are shown"),
    ("on_pressed", "Called on press"),
    ("on_changed", "Called when the value changes"),
    ("on_submitted", "Called on Enter"),
    (
        "on_activated",
        "Called on double-click or the A button of the gamepad",
    ),
    (
        "on_button",
        "Called when the button inside the box is pressed",
    ),
    ("on_value_changed", "Called when the number changes"),
    ("on_resize", "Called when an edge is dragged"),
    (
        "on_layout_changed",
        "Called when a pane is docked, resized, floated or toggled",
    ),
    (
        "on_visibility_changed",
        "Called when a pane is shown or hidden",
    ),
    ("on_active_changed", "Called when the active pane changes"),
    ("spr_scale", "Deprecated name of scale"),
    ("on_press", "Deprecated name of on_pressed"),
];

/// The properties the Rust script layer takes that the C# table has no line for.
const RUST_HELP: &[(&str, &str)] = &[
    ("parent", "Parent component. Empty: the layout itself"),
    ("label.text", "Text of the label"),
    ("textbox.text", "Initial text"),
    ("readout.text", "Displayed number as text"),
    ("badge.text", "Text of the badge, letters or a number"),
    ("code.text", "Code to show"),
    ("code_editor.text", "Initial text"),
    ("text_area.text", "Initial text"),
    ("text_area.read_only", "Whether the text is read-only: it can be selected and copied"),
    (
        "preserve_focus",
        "Whether a click on the component or its content keeps the current keyboard focus, for example for a toolbar above an editor",
    ),
    (
        "button.flat",
        "Whether the button has no background and border until hovered. Selected, it has an accent tint",
    ),
    (
        "button.suppress_selected_fill",
        "Whether a selected flat button has no tint and border, for layouts with their own selection style",
    ),
    (
        "resizable",
        "Whether the edges listed in `resize` can be dragged",
    ),
    (
        "grip_size",
        "Thickness of the resize handle along an edge in pixels",
    ),
    (
        "grip_reach",
        "Distance outside the edge at which the resize handle still reacts, in pixels",
    ),
    ("on_click", "Called on press. Same as on_pressed"),
    ("on_clicked", "Called on press. Same as on_pressed"),
    (
        "on_change",
        "Called when the value or state changes. Same as on_changed",
    ),
    (
        "on_state_changed",
        "Called when the state changes. Same as on_changed",
    ),
    (
        "on_text_changed",
        "Called when the text changes. Same as on_changed",
    ),
    ("on_selected", "Called with the item when one is selected"),
    (
        "on_select",
        "Called with the item when one is selected. Same as on_selected",
    ),
    (
        "on_selection_changed",
        "Called when the selection changes. Same as on_selected",
    ),
    (
        "on_index_changed",
        "Called when the displayed item changes. Same as on_selected",
    ),
    ("on_submit", "Called on Enter. Same as on_submitted"),
    ("on_enter", "Called on Enter. Same as on_submitted"),
    (
        "on_command",
        "Called with the command when a menu or toolbar command is selected",
    ),
    (
        "on_header_pressed",
        "Called with the column when a column header is pressed",
    ),
    (
        "on_tree_key",
        "Called with the row and key when a key is pressed in a focused row",
    ),
    ("on_close", "Called when the close button is pressed"),
    ("on_minimize", "Called when the minimize button is pressed"),
    ("on_maximize", "Called when the maximize button is pressed"),
    ("on_restore", "Called when the restore button is pressed"),
    (
        "selectable",
        "Whether the text can be selected and copied. A click focuses the label",
    ),
    ("segment_gap", "Gap between segments in pixels"),
    (
        "empty",
        "Whether the box can be empty. Otherwise it always has a number",
    ),
    ("precision", "Number of decimal places"),
    ("dot", "Whether a dot is shown before the text"),
    ("pulse", "Whether the dot pulses to draw attention"),
    (
        "focus_line",
        "Whether an accent line is shown at the top edge while focused",
    ),
    (
        "key_events",
        "Whether key presses in the selected row are sent to on_tree_key",
    ),
    (
        "document_modified",
        "Whether a dot after the title marks unsaved changes",
    ),
    (
        "proxy_path",
        "File path of the window. Its icon can be dragged out of the title bar as the file",
    ),
    ("proxy_icon", "Icon of the file in the title bar"),
    (
        "proxy_icon_color",
        "Color of the file icon. Default: color of the theme",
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
