# Custom Components & GPU Rendering Inside UI

When the built-in controls aren't enough—for a custom game HUD gauge, a timeline, a node graph, or an arcade button—subclass `UIComponent` and draw directly with `UIDrawList`.

---

## Subclassing `UIComponent`

Override `Measure(UISkin)` to report desired size, `Paint(UIDrawList)` to emit batched GPU quads, and pointer/key hooks for interaction:

```csharp
using System.Numerics;
using Horizon.Rendering;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

public sealed class HealthOrb : UIComponent
{
    public float Ratio { get; set; } = 0.75f;
    public Vector4 FillColor { get; set; } = new(0.85f, 0.2f, 0.25f, 1.0f);

    public override Vector2 Measure(UISkin skin) => new(96.0f, 96.0f);

    public override void Paint(UIDrawList list)
    {
        var skin = Module!.Compositor.Skin;

        // Outer frame
        list.RoundRect(Bounds, radius: 48.0f, color: new Vector4(0.12f, 0.13f, 0.16f, 0.95f));

        // Clipped fill rising from bottom (Y-up!)
        float fillTop = Bounds.Min.Y + Bounds.Height * Math.Clamp(Ratio, 0.0f, 1.0f);
        var fillRect = new UIRect(Bounds.Min, new Vector2(Bounds.Max.X, fillTop));

        list.PushClip(fillRect);
        list.RoundRect(Bounds.Shrink(4.0f), radius: 44.0f, color: FillColor);
        list.PopClip();

        list.RoundOutline(Bounds, radius: 48.0f, thickness: 2.0f, color: skin.Palette.Border);
    }
}
```

> **Remember:** `Paint(UIDrawList)` runs on the **simulation thread** and only records lightweight draw items—it never calls Vulkan directly. Avoid allocations (no `string` interpolation, no LINQ, no `new List<>`) inside `Paint`.

---

## `UIDrawList` API Reference

| Method | Purpose |
|---|---|
| `Rect(UIRect, Vector4 color)` | Solid axis-aligned rectangle |
| `RoundRect(UIRect, float radius, Vector4 color)` | Rounded rectangle (shader SDF) |
| `RoundOutline(UIRect, float radius, float thickness, Vector4 color)` | Rounded border outline |
| `Box(UIRect, string region, ...)` | Draws a 9-slice region from the active `UISkin` |
| `Text(UIFont, ReadOnlySpan<char>, Vector2 pos, float scale, Vector4 color)` | SDF text (accepts spans for zero-alloc drawing) |
| `Symbol(string iconName, UIRect area, Vector4 color)` | Codicon or Devicon glyph |
| `Image(Texture, UIRect, ...)` | Custom texture or atlas sub-region |
| `Glass(UIRect, float radius, UIGlass)` | Frosted/acrylic backdrop blur region |
| `PushClip(UIRect)` / `PopClip()` | Scissor clipping stack |
| `PushFont(UIFont)` / `PopFont()` | Temporary font override |
| `PushFrame(Vector2 offset, bool jumped)` | Smooth sub-frame scroll interpolation frame |
| `BeginPart(int id)` / `EndParts()` | Groups quads for retained diffing |

For dropdowns or hover cards that must draw above sibling controls and outside ancestor clips, override `PaintPopup(UIDrawList list)`.

---

## Customizing Built-In Controls for `.hor` Compatibility

A practical pattern from `Fighter2D` (`Menus/Widgets/FightButton.cs`): subclass `Button`, check `Style == "fight"`, draw custom arcade visuals when matched, and fall back to `base.Paint(list)` otherwise. Register it on the module via `module.Register<FightButton>("button")`. Your `.hor` layouts remain editable in Hex using standard `compositor.button(...)` while rendering your game's bespoke art at runtime.

---

## High-Performance Paint Caching (`PaintVersion` & Slice Reuse)

For dense controls like `CodeEditor` or `TerminalView` that draw thousands of glyphs, re-emitting every quad on every cursor blink is unnecessary.

1. Override `PaintVersion` and increment an integer counter only when your content changes.
2. Inside `Paint(UIDrawList list)`, wrap static layers with `list.TryReuseSlice(...)` / `list.BeginSliceRecord(...)` / `list.EndSliceRecord(...)` (or `TryReuse` for the whole component). When unchanged, `UIDrawList` copies the prior quad slice verbatim in microseconds, and you only re-emit the blinking cursor on top.

---

## Embedding a Live 2D/3D GPU Viewport Inside UI (`Panel.Hole`)

To embed a live 2D/3D scene or secondary `UICompositor` inside a desktop app shell (the pattern `Hex` uses for its live `.hor` layout designer):

1. Render the embedded scene or secondary `UICompositor` **behind** the main shell compositor.
2. In your shell layout, place a `Panel` where the viewport should appear and set `panel.Hole = true` (punching a transparent cutout through the shell backdrop/glow).
3. Sync the embedded viewport/camera bounds to `panel.Bounds` in `UpdateState(float dt)`.
4. Disable the embedded compositor/renderer when its tab is hidden so it incurs zero per-frame GPU cost.
