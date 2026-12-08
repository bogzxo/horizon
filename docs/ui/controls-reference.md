# Controls Reference

`Horizon.UI` includes **42 built-in HIDL component kinds** (registered in `UIModule.Runtime.cs`), plus `TerminalView` (`terminal`, from `Horizon.Terminal`) and popup/utility controls (`VirtualStack`, `UIDialog`, `ContextMenu`, `UIChooser`, `UIFileBrowser`, `OnScreenKeyboard`, `SettingsPage`, `PerformanceOverlay`).

All core UIX controls live in `Horizon.UI.Components`.

---

## Quick-Lookup Table (All 42 Built-In HIDL Kinds)

| HIDL Kind | C# Type | Category | Purpose |
|---|---|---|---|
| `button` | `Button` | Buttons & Selection | Clickable button with label, icon, style, and `Selected` state |
| `toggle` | `ToggleButton` | Buttons & Selection | On/off checkbox or switch (`State`) |
| `selector` | `Selector` | Buttons & Selection | Left/right arrow cycler over options |
| `dropdown` | `Dropdown` | Buttons & Selection | Compact popup list selector |
| `list` | `ListBox` | Buttons & Selection | Scrollable selectable text list (`Items`, `Index`, `Value`, `Lead`) |
| `slider` | `Slider` | Buttons & Selection | Draggable numeric range slider (`Value`, extends `ProgressBar`) |
| `textbox` | `TextBox` | Text & Inputs | Single-line text editor with selection, clipboard, IME, placeholder |
| `number_box` | `NumberBox` | Text & Inputs | Numeric `TextBox` with live parsing and drag-scrubbing |
| `color_picker` | `ColorPicker` | Text & Inputs | SV field, hue/alpha sliders, and optional HDR intensity (`1.0×`–`4.0×`) |
| `label` | `Label` | Display | Plain, wrapped, rich-tag, or Markdown text with optional `WrapAround` |
| `image` | `Image` | Display | Skin region, animated sprite, atlas key, or `Texture` |
| `symbol` | `Symbol` | Display | Standalone Codicon/Devicon SDF glyph |
| `badge` | `Badge` | Display | Compact status pill with tone, dot, and optional pulse |
| `progress_bar` | `ProgressBar` | Display | Progress bar with optional `Segments` and delayed `Ghost` drain |
| `meter` | `Meter` | Display | Compact inline level bar (`Value`, `Color`, `TrackColor`) |
| `readout` | `Readout` | Display | Zero-allocation numeric + unit display (`Set`, `Clear().Add(...)`) |
| `graph` | `Graph` | Display | Rolling bar chart with peak markers and warn/bad budget lines |
| `segments` | `SegmentBar` | Display | Proportional multi-segment bar with optional marker |
| `code` | `CodeView` | Display | Read-only syntax-highlighted code block |
| `status_bar` | `StatusBar` | Display | Bottom status strip with left/right clickable `StatusItem`s |
| `notifications` | `Notifications` | Display | Swipe-to-dismiss toast notification stack |
| `sparks` | `Sparks` | Display | Non-interactive decorative spark particles |
| `table` | `Table` | Data & Navigation | Sortable, resizable multi-column table (`Columns`, `Rows`, `Refresh`) |
| `tree_view` | `TreeView` | Data & Navigation | Virtualized hierarchical tree (`UITreeItem`, inline edit, drag reorder) |
| `tab_strip` | `TabStrip` | Data & Navigation | Document tab bar (`StripTab`: icon, modified dot, pin, drag reorder) |
| `breadcrumbs` | `Breadcrumbs` | Data & Navigation | Clickable path crumbs with front truncation |
| `form` | `FormPanel` | Data & Navigation | Schema-driven form generating labeled rows (`SetValues`, `OnChanged`) |
| `drawing` | `DrawingPanel` | Data & Navigation | Retained pan/zoom 2D vector & sprite canvas (`Rect`, `Line`, `Sprite`) |
| `menu_bar` | `MenuBar` | Menus | Top-level menu bar with mnemonics, shortcuts, and submenus |
| `code_editor` | `CodeEditor` | IDE & Terminal | Multi-caret code editor (`UITextDocument`, diagnostics, minimap, folding) |
| `panel` | `Panel` | Containers | Styled backdrop/bounds container (`Hole`, `Clip`, `Template`) |
| `group` | `Group` | Containers | Centered grouping container for HUD clusters |
| `stack` | `StackPanel` | Containers | Horizontal or vertical linear stack |
| `grid` | `GridPanel` | Containers | Uniform-cell multi-column grid |
| `scroll` | `ScrollPanel` | Containers | Vertical scrollable container with overlay scrollbar |
| `collapsible` | `Collapsible` | Containers | Expandable/collapsible accordion (`Title`, `Expanded`, `Toggle`) |
| `tabs` | `TabPanel` | Containers | Tabbed page switcher (`AddPage`, `Selected`, `FoldOnSelectedTab`) |
| `window` | `WindowPanel` | Containers | Floating movable/closable/resizable window |
| `title_bar` | `TitleBar` | Containers | Custom frameless window title bar (move, tile menu, proxy icon) |
| `divider` | `Divider` | Containers | Separator rule |
| `spacer` | `Spacer` | Containers | Empty layout spacing |
| `include` | `Include` | Containers | Embeds another `.hor` layout file |

*(Plus `terminal` → `TerminalView` when `Horizon.Terminal` is referenced.)*

---

## Buttons & Selection

### `Button` (`button`) & `ToggleButton` (`toggle`)

```csharp
var save = new Button("Save") { Icon = "save", OnPressed = SaveFile };
var autosave = new ToggleButton("Auto-save", startingState: true);
autosave.OnPressed = () => settings.AutoSave = autosave.State;
```

- `Button.Style`: defaults to `"button"`. Append `_flat` for borderless toolbar buttons.
- `Button.Selected`: highlights the button in its active/selected state.

### `Selector` (`selector`), `Dropdown` (`dropdown`), `ListBox` (`list`), `Slider` (`slider`)

- **`Selector`**: Compact inline option cycler (`< Value >`), ideal for game settings.
- **`Dropdown`**: Opens a floating list popup on click.
- **`ListBox`**: Scrollable list for 5–100+ items. Key members: `Items` (`string[]`), `Index`, `Value`, `Rows`, `Lead` (pinned recent items group), `OnChanged`, `OnActivated` (double-click / Enter).
- **`Slider`**: Extends `ProgressBar` with click/drag value editing (`Value`, `OnChanged`).

```js
let stages = compositor.list({
    items: ["Dojo", "Harbour", "Rooftop"],
    rows: 6,
    on_changed: name => { /* ... */ }
});
```

---

## Text & Value Inputs

- **`TextBox` (`textbox`)**: Single-line editor with caret, selection, clipboard (`Ctrl+C/X/V`), word navigation, IME composition (`CompositionText`), `Placeholder`, `Text`, `OnChanged`, and `OnSubmitted`.
- **`NumberBox` (`number_box`)**: Extends `TextBox` with live numeric parsing and horizontal drag-scrubbing.
- **`ColorPicker` (`color_picker`)**: SV picker + hue/alpha sliders. Supports optional HDR intensity multiplier (`1.0×`–`4.0×`) and sRGB/P3/HDR gamut readout while keeping SDR layouts compact.
- **`OnScreenKeyboard`**: Gamepad/pointer-navigable virtual `StackPanel` keyboard that types into any focused `TextBox`.

---

## Display & Telemetry

### `Label` (`label`)

Supports plain text, automatic word wrapping, rich tags (`[b]`, `[i]`, `[color=#ffaa00]`, `[size=1.2]`, `[icon:pad_a]`, `[icons:playstation]`, `$(symbol)`), Markdown rendering, clickable links, and magazine-style silhouette wrapping (`WrapAround` with `UIWrapShape.FromPixels(...)`).

![check-ui-text demonstrating rich tags, Markdown, and inline icons](../guide/images/check-ui-text.png)

### Zero-Allocation Telemetry Controls

Designed for per-frame HUDs, profilers, and dashboards without allocating strings every tick:

- **`Readout` (`readout`)**: `Unit`, `Align`, `Set(long)`, `Set(double, format)`, or chained `Clear().Add("FPS ").Add(fps, "F0")`.
- **`Graph` (`graph`)**: `Count`, `Top`, `Budget`, `WarnColor`, `BadColor`, `Set(bar, value, peak)`.
- **`Meter` (`meter`)**: Compact bar (`Value`, `Color`, `TrackColor`).
- **`SegmentBar` (`segments`)**: Proportional stacked segments (`Whole`, `Clear()`, `Add(amount, colour)`).
- **`ProgressBar` (`progress_bar`)**: Supports `Segments` and delayed `Ghost` drain (e.g., fighting game health bars).

### Other Display Controls

- **`Image` (`image`)**: Displays a skin region, `Texture`, or `TextureAtlas` frame (`Atlas`, `AtlasKey`, `Mirrored`).
- **`Symbol` (`symbol`)**: Renders a Codicon/Devicon (`Icon`, `Color`).
- **`Badge` (`badge`)**: Pill with `Text`, `Icon`, `Tone` (`UIBadgeTone`), `Dot`, `Pulse`.
- **`CodeView` (`code`)**: Read-only syntax-highlighted block (`Highlighter`, `LineNumbers`).
- **`StatusBar` (`status_bar`)**: Strip of left/right `StatusItem`s (`bar.Add("Ln 1, Col 1", right: true, pressed: GoToLine)`).
- **`Notifications` (`notifications`)**: Toast stack (`Show(text, icon, iconColor, seconds, actions)`), swipe-right to dismiss.

---

## Data, Forms & Navigation

- **`TreeView` (`tree_view`)**: Paints only visible flattened `UITreeItem` rows (no child widget per row). Supports multi-select, inline `Edit`, `Find`, `StatusDots`, and drag-and-drop reorder.
- **`Table` (`table`)**: Virtualized sortable/resizable multi-column grid. Populate `Columns` (`UITableColumn`) and `Rows` (`UITableCell[]`), then call `Refresh()`.
- **`TabStrip` (`tab_strip`)**: Document tabs (`StripTab`: `Title`, `Icon`, `Modified`, `Pinned`, `Tag`), `OnSelected`, `OnClose`, `OnUnpin`, drag reorder, and tear-off callbacks.
- **`Breadcrumbs` (`breadcrumbs`)**: Call `Set(parts)` and handle `OnPressed = index => ...`.
- **`FormPanel` (`form`)**: Schema-driven form synchronized via `SetValues(...)`, `ValueOf(key)`, `OnChanged`, and `OnCleared`.
- **`SettingsPage` / `SettingsWindow`**: Searchable settings UI backed by `ISettingsSource` / `FileSectionSource` with choice cards, keybinding rows, and reset-to-defaults.
- **`DrawingPanel` (`drawing`)**: Retained 2D vector/sprite canvas with built-in wheel zoom and middle/right-drag pan (`Clear`, `Rect`, `Frame`, `Line`, `Text`, `Sprite`, `OnPointer`, `OnKey`).

---

## Menus, Popups & Dialogs

### `MenuBar` (`menu_bar`) & `ContextMenu`

```csharp
var file = menuBar.AddMenu("File");
file.Add("Open...", OpenFile, "Ctrl+O", icon: "folder-opened");
file.AddSeparator();
file.Add("Save", SaveFile, "Ctrl+S").IsEnabled = () => hasUnsavedChanges;

// Right-click context menu on any UIComponent:
button.OnContextMenu = point =>
{
    var menu = new Menu("Actions");
    menu.Add("Rename", Rename);
    menu.Add("Delete", Delete).IsDestructive = true;
    ContextMenu.Show(module, menu, point);
};
```

### `UIDialog`, `UIChooser` & `UIFileBrowser`

- **`UIDialog.Show(module, title, message, choices...)`**: Modal dialog blocking pointer/keyboard behind it (`Esc` picks the last choice). Also supports `UIDialog.ShowSheet(...)` (slides under a `TitleBar`) and `Shake()` for invalid input feedback.
- **`UIChooser.Show(module, title, message, choices, ...)`**: Fuzzy-searchable Spotlight/Command Palette with `UIRecentList` and `OnInlineEvaluate` for live row-0 results (e.g., inline calculator).
- **`UIFileBrowser` / `UIFileDialogs`**: Cross-platform in-process modal file/folder picker returning `Task<string?> Picked` (use this on Windows/Linux where `PlatformDialogs` is unsupported).

---

## IDE & Terminal Controls

- **`CodeEditor` (`code_editor`)**: Multi-line, multi-caret editor backed by `UITextDocument`, supporting TextMate/HIDL/semantic highlighting, line numbers, minimap, folding, inline diagnostics/squiggles, completion/signature popups, and `TriggerMatchPulse`.
- **`TerminalView` (`terminal`, from `Horizon.Terminal`)**: Full VT100/xterm terminal emulator over ConPTY/Unix PTY with scrollback, selection, and cached cell-grid painting.
- **Built-in Pickers:** `SkinPicker`, `ArtPicker`, `RenderScalePicker`, and `PerformanceOverlay`.

![UIX controls gallery](../guide/images/ui-controls.png)

## Related Examples

- `dotnet run -- ui-controls` (`UIControlsExample.cs`) — Interactive gallery of controls, `UIDialog`, `ContextMenu`, `UINavigator`, `OnScreenKeyboard`
- `dotnet run -- check-ui-controls` / `check-ui-text` / `check-ui-parts` / `check-ui-apple`
