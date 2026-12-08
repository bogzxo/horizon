# Layout & Sizing

UIX uses a Y-up coordinate system (`UIRect` with `Min` at bottom-left and `Max` at top-right) and lays out every `UIModule` in a two-pass **Measure (bottom-up)** → **Arrange (top-down)** cycle each tick.

---

## Box Model Properties (`UIComponent`)

Every control and container inherits these layout properties from `UIComponent`:

| Property | Type | Description |
|---|---|---|
| `Anchor` | `Origin` | Reference point on the **parent** (`TopLeft`, `Top`, `TopRight`, `Left`, `Center`, `Right`, `BottomLeft`, `Bottom`, `BottomRight`). |
| `Pivot` | `Origin?` | Reference point on the **child** (defaults to matching `Anchor`). |
| `Position` | `Vector2` | Offset from the anchor. Because Y points **up**, moving down from `Origin.TopLeft` uses a negative Y (e.g., `new Vector2(20, -20)`). |
| `Size` | `Vector2` | Explicit width/height. `0` on either axis means **auto-measure** to content. |
| `Scale` | `Vector2` | Multiplier applied to auto-measured size. |
| `Fill` | `UIFill` | Expand to fill available parent space: `None`, `Horizontal`, `Vertical`, or `Both`. |
| `Padding` | `UIEdges` | Inner inset (`Left`, `Top`, `Right`, `Bottom`) shrinking the content rectangle for children. *(There is no separate `Margin` property; use container `Spacing` or `Spacer`.)* |
| `MinSize` / `MaxSize` | `Vector2` | Clamp measured/arranged dimensions. |
| `Resizable` | `UIResize` | Interactive drag-resize edges (`None`, `Left`, `Right`, `Top`, `Bottom`, `Horizontal`, `Vertical`, `All`) with `GripSize`/`GripReach`. |
| `ZOffset` | `float` | Values `> 0` defer painting above normal siblings (unclipped by ancestors) and hit-test first. |
| `Layer` | `string` | Logical visibility group toggled via `UIModule.SetLayerVisible(layer, bool)` without mutating `Visible`. |

---

## Responsive Resolution Scaling (`DesignSize` & `UIFit`)

For game menus and HUDs that should scale proportionally across 1080p, 1440p, and 4K displays, set `DesignSize` and `Fit` on your `UIModule` (or via `compositor.design(...)` in `.hor`):

- **`UIFit.Contain`**: Keeps the design aspect ratio centered inside the window (letterboxed/pillarboxed logically).
- **`UIFit.Stretch`**: Scales uniformly by height/width while expanding the root frame to fill the entire viewport—ideal for corner-anchored HUDs.

```csharp
var module = ui.CreateModule();
module.DesignSize = new Vector2(1600, 900);
module.Fit = UIFit.Stretch;
```

For desktop applications, leave `DesignSize` unset, enable `ScaleToDisplay = true` in `WindowManagerConfiguration` for OS HiDPI scaling, and optionally adjust `compositor.Scale` (`0.75f`–`2.0f`) for user zoom.

---

## Built-In Layout Containers

All containers live in `Horizon.UI.Components`:

| Container | HIDL Kind | Behavior & Key Properties |
|---|---|---|
| `Panel` | `panel` | Styled backdrop + bounds container (`Background` 9-slice, `SurfaceStyle`, `Color`, `Radius`, `Outline`, `Inset`, `Hole`, `Clip`, `Template`, `Stagger`). |
| `StackPanel` | `stack` | Linear 1D stack (`Direction`: `UIDirection.Vertical` / `Horizontal`, `Spacing`, `Stretch` cross-axis). |
| `GridPanel` | `grid` | Uniform-cell grid (`Columns`, `Spacing`); cell size is the max desired size of visible children. |
| `Group` | `group` | Lightweight grouping panel that measures symmetrically around its center (great for corner HUD clusters). |
| `ScrollPanel` | `scroll` | Vertical scroll container with auto-hiding draggable overlay scrollbar (`Offset`, `WheelStep`, `StickToEnd`, `Fade`, `ScrollIntoView`, `ScrollToEnd`). |
| `VirtualStack` | *(C#)* | Virtualized variable-height vertical list (`ItemCount`, `KeyOf`, `EstimateHeight`, `Make`, `Recycle`, `KindOf`/`Bind` pooling) for thousands of rows. |
| `Collapsible` | `collapsible` | Accordion/foldable `StackPanel` with clickable header (`Title`, `Expanded`, `CollapseTime`, `Toggle`). |
| `TabPanel` | `tabs` | Tab strip + switchable pages (`AddPage`, `Selected`, `Folded`, `FoldOnSelectedTab`). |
| `WindowPanel` | `window` | Floating movable/closable/resizable window (`Movable`, `Closable`, `ResizeGrip`, modal support). |
| `TitleBar` | `title_bar` | Custom frameless window bar (drag to move, double-click maximize, min/max/close, proxy icon). |
| `Divider` | `divider` | Horizontal or vertical separator rule. |
| `Spacer` | `spacer` | Empty fixed or flexible gap inside a `StackPanel`. |
| `Include` | `include` | Embeds another `.hor` layout file directly into the tree. |

> **Virtualizing Large Lists:** Use `ScrollPanel` + `StackPanel` for dozens of items, `TreeView` for hierarchical explorers/search results (paints visible rows directly), and `VirtualStack` for hundreds or thousands of variable-height cards (such as chat messages or log feeds).

---

## Complex Desktop Layouts (No CSS Flexbox / WPF `*` Grid)

UIX intentionally keeps its layout solver simple and fast—there is no CSS Flexbox `flex-grow` or WPF Grid `2*` star-sizing solver.

For multi-pane desktop applications (like `Hex`'s sidebar + split editor + bottom terminal + status bar), compute explicit pane sizes in a small `FitChrome()` method whenever viewport dimensions or sidebar widths change, guarded by a value-equality key so idle ticks do zero layout work:

```csharp
private readonly record struct LayoutKey(Vector2 Viewport, float SidebarWidth, float BottomHeight, bool SidebarOpen);
private LayoutKey lastLayout;

private void FitChrome()
{
    var key = new LayoutKey(Engine.WindowManager.ViewportSize, sidebarWidth, bottomHeight, sidebarOpen);
    if (key == lastLayout)
        return;
    lastLayout = key;

    float contentHeight = key.Viewport.Y - TitleBarHeight - StatusBarHeight;
    sidebar.Size = new Vector2(key.SidebarOpen ? key.SidebarWidth : 0, contentHeight);
    editorArea.Size = new Vector2(key.Viewport.X - sidebar.Size.X, contentHeight - key.BottomHeight);
}
```

![UIX layout containers and responsive design](../guide/images/ui-layouts.png)

![check-ui-layout showing GridPanel, ScrollPanel, NumberBox, and templates](../guide/images/check-ui-layout.png)

## Related Examples

- `dotnet run -- ui-layouts` (`UILayoutsExample.cs`) — `DesignSize`, `TabPanel`, `Group`, `UILayout.Bind`, `ContextMenu`
- `dotnet run -- check-ui-layout` (`UILayoutCheck.cs`) — `GridPanel`, `ScrollPanel`, templates
