# Cross-Input UI: Mouse, Keyboard, Touch, Pen, Trackpad & Gamepad

`UICompositor` routes every input device through a single unified pipeline so one UI works naturally with a mouse on Windows, a trackpad on macOS, a finger or stylus on Android/iOS, a physical keyboard, or a gamepad on a handheld/TV.

---

## Unified Pointer Model (`UIPointer` & `PointerKind`)

Every pointing device produces a `Horizon.UI.UIPointer`:

```csharp
public readonly record struct UIPointer(
    Vector2 Position,
    bool Down,
    bool SecondaryDown = false,
    bool MiddleDown = false,
    PointerKind Kind = PointerKind.Mouse,
    int Id = 0,
    bool Cancelled = false)
{
    public bool IsTouch => Kind != PointerKind.Mouse;
}
```

Controls rarely need to branch on `PointerKind`—`UICompositor` translates device-specific gestures into standard component events automatically.

---

## How Each Input Modality Works Out of the Box

### 1. Mouse & Trackpad

- **Hover & capture:** Moving the pointer updates `IsHovered`; pressing captures the control until release (`OnPointerDrag` continues outside bounds; `OnClick` fires only if released over the same control).
- **Scrolling:** Mouse wheel and trackpad scrolling bubble up `Parent` (`OnScroll`, `OnScrollX`) with `PreciseScroll` and smooth glide momentum (`UIScrollEase`). Middle-click autoscroll is built in (`UICompositor.MiddleScroll.cs`).
- **Context menus:** Right-clicking fires `OnContextMenu(Vector2 point)` bubbling up to `UICompositor.ContextRequested`.
- **Trackpad gestures:** Pinch-zoom (`OnMagnify`), smart zoom (`OnSmartMagnify`), swipe (`OnSwipe`), rotation (`OnRotate`), and Force Touch (`OnForceClick`) route up the hovered component hierarchy.

### 2. Touch & Pen / Stylus (`UICompositor.Touch.cs`)

Touch screens behave differently from mice—a finger cannot hover before tapping, and a press inside a scrollable list might be a tap or a scroll. `UICompositor` handles this automatically:

- **Single-contact UI ownership:** The compositor tracks the first finger that touches down; any additional simultaneous contacts remain available to your scene in `Engine.Input.Touch`.
- **Tap vs. Scroll disambiguation (`TouchSlop`):** Inside a `ScrollPanel`, `VirtualStack`, `ListBox`, or `TreeView`, a touch press waits until movement exceeds `compositor.TouchSlop` (default `10.0f` logical pixels, density-scaled). Moving past `TouchSlop` transitions to `IsTouchPanning` with inertial fling (`FlingFriction = 4.0f`) and rubber-band overscroll; lifting early registers a crisp tap.
- **Long-press for right-click (`LongPressTime`):** Holding a finger still for `compositor.LongPressTime` (default `0.5f` seconds) triggers `OnContextMenu`—or shows the control's `Tooltip` if it has no context menu.
- **No phantom hover highlights:** When a finger lifts, the pointer stays `PointerKind.Touch` with `Down = false` so no button remains stuck in a hover state until a mouse moves.
- **Automatic soft keyboard:** Tapping a `TextBox` or `CodeEditor` focuses it and requests the OS virtual keyboard on Android/iOS automatically.
- **Pen / Stylus:** Reports `PointerKind.Pen` plus `Mouse.PenTilt`, `Mouse.PenPressure`, and `Mouse.PenEraser` for drawing surfaces (`DrawingPanel` or custom `Paint` canvases).

### 3. Keyboard, Focus & Shortcuts

- **Focus traversal:** `Tab` / `Shift+Tab` walks `TabStop` components (scoped inside modals via `HoldsTab`, customized with `TabTo`, or consumed by editors with `KeepsTab`).
- **Keyboard-only focus rings (`FocusVisible`):** Focus outlines appear when navigating by keyboard/gamepad and stay uncluttered during mouse/touch clicks.
- **`Escape` cascade:** Automatically closes active `UIDialog` → active `Popup` → calls `OnEscape()` up focused ancestors → clears focus.
- **Cross-OS shortcuts:** Use `Keyboard.Primary` (`Cmd` on macOS, `Ctrl` on Windows/Linux) and `UICommands` (`"Ctrl+S"`, `"Ctrl+K Z"` chords) so menus display and execute native shortcuts on every OS.
- **IME:** `TextBox` and `CodeEditor` support OS IME composition (`CompositionText`) out of the box.

### 4. Gamepad & Handheld / TV Navigation

- **`UINavigator` (`module.Navigation`):** Spatial directional navigation across `Navigable` controls via arrow keys or gamepad D-pad/left stick (`Move`, `Activate`, `Adjust`).
- **`OnScreenKeyboard`:** Drop-in virtual keyboard (`StackPanel`) driven by gamepad or pointer for text input on TVs, handhelds, or kiosks.

---

## Practical Cross-Input Design Checklist

1. **Size touch targets generously:** Give primary buttons and list rows at least `40–48` logical units of height (or adjust `Size` when `compositor.Pointer.IsTouch` or on mobile heads).
2. **Never hide essential actions behind hover-only UI:** Touch and gamepad users cannot hover. Put secondary actions in `OnContextMenu` (which automatically works via right-click on desktop and 0.5 s long-press on touch) or visible toolbar buttons.
3. **Wire `OnContextMenu` once for both mouse and touch:**
   ```csharp
   row.OnContextMenu = point =>
   {
       var menu = new Menu("Item");
       menu.Add("Rename", () => Rename(item));
       menu.Add("Delete", () => Delete(item)).IsDestructive = true;
       ContextMenu.Show(module, menu, point);
   };
   ```
4. **Test all inputs together:** Run `dotnet run -- touch-input` (`TouchInputExample.cs`) in `Horizon.Testing` to inspect live tap, double-click, long-press, scroll, wheel, keyboard, and modifier counters—and automate cross-input regressions with `UISelfTest`.
