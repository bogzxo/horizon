# Getting Started with Horizon.UI (UIX)

`Horizon.UI` (informally called **UIX** in code and asset folders) is Horizon's GPU-accelerated UI framework. It powers both in-game HUDs/menus and full native desktop applications like [Hex](https://github.com/bogzxo/hex).

---

## Core Architecture

UIX uses three core classes—there are no `UIElement`, `UIContainer`, `UIRoot`, or `Widget` base types:

| Class | Namespace | Role |
|---|---|---|
| `UICompositor` | `Horizon.UI` | A `GameComponent` attached to any `Scene` or `Entity`. Owns the active `UISkin`, input routing, focus, tooltips, `PostLayer`, `UIRenderer`, and one or more `UIModule`s. |
| `UIModule` | `Horizon.UI` | An independent UI surface (e.g., HUD, pause menu, dialog host, editor chrome). Owns a `Root` `Panel`, `Popup`, `Dialog`, `UINavigator`, `DesignSize`, and lazy `HIDLRuntime`. |
| `UIComponent` | `Horizon.UI.Components` | Abstract base class for every control and container in the visual tree. |

### Attaching UIX to a Scene

If your scene inherits `Scene2D`, a screen-sized `UICompositor` is already attached as `UI`. On a plain `Scene`, attach one in the constructor:

```csharp
using System.Numerics;
using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;

public sealed class HudScene : Scene
{
    public override Camera ActiveCamera { get; protected set; }
    private readonly UICompositor ui;
    private readonly ProgressBar healthBar;

    public HudScene()
    {
        ActiveCamera = AddEntity(new Camera2D(Engine.WindowManager.ViewportSize));

        // ForScreen() creates a screen-sized compositor that resizes with the window
        ui = AddComponent(UICompositor.ForScreen());

        var hud = ui.CreateModule();
        healthBar = hud.AddComponent(new ProgressBar
        {
            Anchor = Origin.TopLeft,
            Position = new Vector2(24, -24),
            Progress = 0.8f
        });
    }

    public override void UpdateState(float dt)
    {
        base.UpdateState(dt);

        // Ignore game-world clicks while the pointer is over a UI control
        if (Engine.Input.Mouse.WasPressed(Horizon.Input.MouseButton.Left) && !ui.IsPointerOverUI)
            Shoot();
    }

    private void Shoot() { /* ... */ }
}
```

> **Threading Rule:** `UIComponent`s never touch the GPU. You can construct the entire UI tree inside your `Scene` constructor, and you always read and mutate controls on the **simulation thread** (`UpdateState` and UI callbacks like `OnPressed`).

---

## How UIX Renders (Why It Feels Immediate Yet Stays Fast at Rest)

Every simulation tick, `UICompositor` runs a clean 4-stage pipeline:

1. **Input & Update:** Routes pointer, keyboard, focus, IME, and tooltip state, then calls `module.Update(dt)`.
2. **Measure & Arrange:** Lays out the tree from `Root` down using the active `UISkin`.
3. **Paint & Diff:** Paints quads into a back `UIDrawList` and compares `back.SameAs(front)`. If nothing changed, **no GPU upload or frame wake happens**.
4. **GPU Retained Picture:** On the render thread, `UICompositor` (`Retained = true`) caches the rendered UI texture in `PostLayer` and replays it as a single quad whenever quads, camera, and glass regions are unchanged. Heavy widgets (`CodeEditor`, `TerminalView`, `DrawingPanel`) also cache their own draw slices via `PaintVersion`.

---

## State Management (Coming from WPF, Avalonia, or Blazor)

`Horizon.UI` is **imperative and callback-driven**:

- There is **no** XAML data-binding engine, `INotifyPropertyChanged`, or reactive observable graph.
- Build C# trees with standard object initializers (`panel.Add(new Button("Save") { OnPressed = Save })`—`Add<T>` returns the child).
- Load `.hor` layouts once with `UIModule.LoadLayout(...)`, grab named references with `layout.Get<T>("id")`, and mutate properties directly (`label.Text = ...`, `bar.Progress = ...`).
- For complex apps (like `Hex`), use simple boolean dirty flags (`tabsDirty`, `treeDirty`) and reconcile them once per tick in `UpdateState(float dt)`.

```csharp
var panel = module.AddComponent(new StackPanel
{
    Padding = new UIEdges(20),
    Spacing = 12,
    Stretch = true
});

var countLabel = panel.Add(new Label("Clicks: 0"));
int clicks = 0;

panel.Add(new Button("Click me")
{
    OnPressed = () => countLabel.Text = $"Clicks: {++clicks}"
});
```

![Basic UIX HUD and C# vs HIDL panels](../guide/images/ui-basics.png)

## Next Steps

- Learn the coordinate system and containers in **[Layout & Sizing](layout-and-sizing.md)**.
- Move static UI screens into hot-reloadable `.hor` files with **[HIDL Layouts](hidl-layouts.md)**.
- Browse all 42+ widgets in the **[Controls Reference](controls-reference.md)**.
