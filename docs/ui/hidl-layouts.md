# HIDL Layouts (`.hor`)

Horizon includes **HIDL** (`Horizon.HIDL`), an AOT-safe embedded scripting and data language used for UI layouts, skins, themes, localisation, and game data. For the full language syntax, see the **[HIDL Language Reference](../../Horizon.HIDL/docs/reference.md)**.

---

## When to Use `.hor` Layouts vs Pure C#

Production Horizon apps (`Hex` and `Fighter2D`) combine both approaches:

- **Use `.hor` layouts (`#define layout`)** for static screens, menus, HUDs, window chrome, reusable row/card templates, and any screen you want to edit visually in Hex's layout designer or hot-reload while running.
- **Use pure C#** for highly dynamic, data-driven trees (`TreeView` rows, `VirtualStack` chat feeds, generated `SettingsPage` lists, or code-driven procedural panels).

---

## Writing and Loading a Layout

Every UI layout starts with `#define layout` and calls `compositor.<kind>({ ... })` factories. Top-level `let` variables become named parts accessible from C#:

```js
// Assets/ui/pause_menu.hor
#define layout

compositor.design({ size: vec(1600, 900), fit: "contain" });

let card = compositor.stack({
    anchor: "center",
    padding: 28,
    spacing: 14,
    stretch: true,
    radius: 10
});

let heading = compositor.label({ parent: card, text: "Paused", text_scale: 0.5 });
let resume  = compositor.button({ parent: card, label: "Resume" });
let options = compositor.button({ parent: card, label: "Options" });
let quit    = compositor.button({ parent: card, label: "Quit to Menu" });
```

Load it in C# with `UIModule.LoadLayout` and retrieve controls by variable name:

```csharp
var module = ui.CreateModule();
UILayout layout = module.LoadLayout("Assets/ui/pause_menu.hor");

layout.Get<Button>("resume").OnPressed = ResumeGame;
layout.Get<Button>("options").OnPressed = OpenOptions;
layout.Get<Button>("quit").OnPressed = ReturnToMenu;
```

- `layout.Get<T>("name")` throws a clear error if the part is missing or has the wrong type.
- `layout.TryGet<T>("name", out var control)` checks optionally without throwing.

---

## Modular Layouts (`compositor.include`) & Layers

Split large UIs into reusable `.hor` files with `compositor.include`. Included parts are merged into the parent `UILayout`, so `layout.Get<T>(...)` finds controls from included files seamlessly:

```js
#define layout

let root = compositor.stack({ fill: "both", direction: "horizontal" });
compositor.include({ parent: root, file: "parts/sidebar.hor" });
compositor.include({ parent: root, file: "parts/workspace.hor" });
```

Use `layer` + `compositor.hidden_layers([...])` to keep mutually exclusive states (e.g., `menu`, `countdown`, `waiting`) in one `.hor` file and toggle them from C# via `module.SetLayerVisible("countdown", true)`.

---

## Repeating Templates (`UILayout.Populate` & `UILayout.Bind`)

Set `template: "row.hor"` on a `Panel`, `StackPanel`, `GridPanel`, or `ScrollPanel`, then instantiate rows from C#:

```csharp
// Fixed count: creates N instances of the container's template
var container = layout.Get<StackPanel>("rows");
var rows = layout.Populate(container, count: 10);
for (int i = 0; i < rows.Count; i++)
{
    int index = i;
    var btn = rows[i].Get<Button>("row_btn");
    btn.Label = $"Slot {index + 1}";
    btn.OnPressed = () => LoadSlot(index);
}

// Dynamic list: reuses existing row layouts when the list changes
layout.Bind(container, players, (rowLayout, player, index) =>
{
    rowLayout.Get<Label>("name").Text = player.Name;
    rowLayout.Get<ProgressBar>("hp").Progress = player.HealthRatio;
});
```

---

## Inline HIDL Handlers vs C# Handlers

Simple UI wiring (like syncing a slider to a label) can live directly in the `.hor` script:

```js
let volume_label = compositor.label({ parent: card, text: "Volume: 80%" });
let volume = compositor.slider({
    parent: card,
    value: 0.8,
    on_changed: v => {
        volume_label.text = `Volume: {round(v * 100)}%`;
    }
});
```

For application logic, prefer binding C# delegates (`OnPressed`, `OnChanged`, `OnSubmitted`) via `layout.Get<T>(...)` for full compile-time type safety.

---

## Registering Custom C# Controls

You can register your own `UIComponent` subclasses—or override built-in kinds per module—so `.hor` files stay editable in Hex while rendering custom visuals at runtime (used by `Fighter2D` for `FightButton`, `FightSelector`, and `FightDropdown`):

```csharp
// Global registration for all modules:
UIModule.AddKind<MyGauge>("my_gauge");

// Module-specific override (e.g., custom arcade button for "button" kind):
module.Register<FightButton>("button");
```

---

## Designing Visually in Hex's Layout Editor

Any `.hor` file starting with `#define layout` opens directly in **Hex's visual layout designer**, where you can inspect the widget tree, drag/resize panels, tweak spacing and padding, preview skins live, and edit localised strings by double-clicking labels.

![Hex visual layout designer editing a .hor layout](../guide/images/hex-designer.webp)

All three desktop showcase mockups in `samples/` are structured specifically to open cleanly in Hex's layout editor (explicit default `size: vec(w, h)` on containers and cards, realistic placeholder labels, and clean `parent:` nesting):

- [`samples/AcrylicBank/Assets/ui/bank.hor`](../../samples/AcrylicBank/Assets/ui/bank.hor) — Banking shell with `title_bar`, `menu_bar`, translucent `sidebar`, 4 KPI cards (`readout`, `badge`, `progress_bar`, `segments`, `graph`), `table`, and `dropdown`/`number_box`/`textbox` transfer form.
- [`samples/SalesDashboard/Assets/ui/dashboard.hor`](../../samples/SalesDashboard/Assets/ui/dashboard.hor) — Executive analytics dashboard with `tab_strip`, `selector` toolbar, `graph`, `segments`, `meter`s, and searchable `table`.
- [`samples/SystemMonitor/Assets/ui/monitor.hor`](../../samples/SystemMonitor/Assets/ui/monitor.hor) — System utility with `tree_view`, rolling `graph`, `segments`, `progress_bar`, and `collapsible` diagnostics cards.

In C#, each scene simply loads the `.hor` file and wires live data and callbacks by variable name:

```csharp
var layout = module.LoadLayout("Assets/ui/bank.hor");
var table = layout.Get<Table>("transactions_table");
layout.Get<Button>("send_btn").OnPressed = SubmitTransfer;
```

---

## Automatic Hot Reload

`UILayout.Compile(path)` caches parsed `.hor` ASTs and checks file timestamps (throttled to 1 second). When a `.hor` file changes on disk, reloading the layout parses the updated file automatically. To force an immediate cache clear (for example, from a `FileSystemWatcher`), call `UILayout.Forget(path)`.

> **Note:** HIDL runs via an AOT-safe tree-walking interpreter (`HIDLRuntime`)—there is no C# source generator or build step required for `.hor` files. Just ensure `.hor` files are copied to your output directory (`CopyToOutputDirectory="PreserveNewest"`).
