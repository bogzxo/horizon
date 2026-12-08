# Styling, Skins & Input

Horizon.UI separates control behavior from visual presentation using `.hor` **skins** and **themes**, pairs them with SDF typography and Codicons/Devicons, and provides built-in motion springs, keyboard navigation, and shortcut chords.

> **Deep-Dive Guides:**
> - See **[Skin Showcase](skins-showcase.md)** for a tour of all 8 built-in skins and what each unlocks.
> - See **[Authoring Skins & Themes](authoring-skins-and-themes.md)** for complete `.hor` recipes (9-slice art skins, 10-line `flat` themes, and glossy `surface_styles` split ramps).
> - See **[Icons, Fonts & Rich Text](icons-fonts-and-rich-text.md)** for Codicons/Devicons, animated sprite glyphs, and controller `icon_sets`.
> - Building a standalone cross-platform, cross-input app? See **[Cross-Platform, Cross-Input Flat UI](../cross-platform-ui/README.md)**.

---

## Skins & Themes (`UISkins`, `UISkin`, `UIPalette`, `UITheme`)

Horizon ships with 9 built-in skins under `Assets/uix/`:

- **Procedural / app skin:** `flat` (with themes such as `visual_studio`, `graphite`, etc.) — draws crisp shader-based rounded boxes and borders (`ui.slang`) with zero bitmap distortion at any DPI.
- **Art / 9-slice game skins:** `dead_revolver`, `adventure`, `diagnostics`, `dragon`, `ink`, `kenney`, `retro_windows`, `scifi`.

### Switching Skins at Runtime

```csharp
using Horizon.UI.Skinning;

// Switch all screen compositors globally
UISkins.Use("flat");
UISkins.Use("dead_revolver", theme: "dark");

// Persist the user's choice between runs
UISkins.Remember("skin_choice.txt");
```

### Authoring a Custom Skin (`skin.hor`)

Skins are `.hor` files loaded via `UISkin.Shared(path, theme)`. They support inheritance (`inherit: "base.hor"`), 9-slice sprite sheets (`sprites.hor`), and palette derivation:

- **4-token palette derivation (`UIPalette.Derive`):** Supply `background`, `surface`, `text_color`, and `accent_color` in a theme, and UIX derives the remaining semantic tokens (`Control`, `Field`, `Border`, `Hover`, `Highlight`, `Selection`, `DimText` with WCAG contrast clamping, `Error`, `Warning`, `Success`).
- **State naming convention:** Art skins define state variants by suffix (`button`, `button_hover`, `button_pressed`, `button_flat`, `textbox_focused`, `toggle_on`, `toggle_off`). Procedural skins use `UISurfaceStyles` per `UISurfaceState` (`Normal`, `Hover`, `Pressed`, `Default`, `Disabled`, `Selected`, `SelectedUnfocused`, `Inactive`).

### Frosted Glass (`UIGlass`)

Apply real-time backdrop blur to panels, popups, or menus using `UIGlass`:

- Built-in presets: `UIGlass.Frosted`, `UIGlass.Acrylic`, `UIGlass.Clear`, or explicit `new UIGlass(Blur: 18.0f, Clarity: 0.35f, Rim: 0.3f, Bend: 6.0f)`.
- Set `compositor.PopupGlass` to give popups and menus frosted glass automatically.

![Dead Revolver UIX skin with themed panels and gamepad icons](../guide/images/ui-skin.png)

---

## Fonts & Icons (`UIFont`, `UISymbols`)

- **SDF Fonts (`UIFont`):** Renders TrueType/OpenType (`.ttf`/`.otf`) via `DistanceFieldFont` into a cached `.hfont` atlas, with optional dual-source subpixel anti-aliasing, kerning, bold/italic, and semantic `UITextRole` (`Body`, `Caption`, `Heading`, `Title`).
- **Built-in Vector Symbols (`UISymbols`):** Codicons (`Assets/fonts/codicons/`) and Devicons (`Assets/fonts/devicon/`) work in any `Label`, `Button.Icon`, `MenuItem.Icon`, `StatusItem`, or `Symbol` control using `$(name)` inline (e.g., `"$(git-branch) development"`).
- **Skin Icons:** Game skins provide controller/key glyphs via `[icon:pad_a]` and icon-set switching via `[icons:playstation]` or `[icons:keyboard]`.

---

## Motion, Transitions & Springs

`UIComponent` includes lightweight, interruptible motion primitives that respect `UICompositor.AnimationSpeed` (set to `0` for instant settle / Reduced Motion):

| Feature | API | Use Case |
|---|---|---|
| Hover feedback | `UIHover` (`Grow`, `Shrink`, `Lift`, `Nudge`, `Pulse`, `Glow`) | Tactile hover polish on buttons and cards |
| Entrances | `UIIntro` (`Pop`, `Fade`, `Slide`), `Panel.Stagger`, `layout.PlayIntros()` | Staggered menu/screen openings |
| Sliding drawers | `UISlide` (`Left`, `Right`, `Up`, `Down`) + `component.Show(bool)` | Sidebars that smoothly release/reclaim `StackPanel` space |
| One-shot tweens | `UITweens`: `PopIn`, `PopOut`, `FadeIn`, `FadeOut`, `Punch`, `Shake`, `TweenOpacity` | HUD hit feedback, error shakes |
| Critically damped springs | `UISpring`, `UISpringPreset` (`Smooth`, `Snappy`, `Interactive`, `Bouncy`) | Selection pills, tab reordering, velocity-preserving exits |

---

## Input, Focus, Navigation & Shortcuts

### Pointer Capture & Bubbling

- Pressing a control captures it until release (`OnPointerDrag` continues even outside its bounds; `OnClick` fires only if released over the same control).
- Scroll wheel (`OnScroll`, `OnScrollX`), context menu (`OnContextMenu`), and trackpad gestures (`OnMagnify`, `OnSmartMagnify`, `OnForceClick`, `OnRotate`, `OnSwipe`) bubble up from the hovered control through `Parent` until handled.
- Touch input automatically promotes vertical drags inside `ScrollPanel` to inertial panning and long-presses to context menus or touch tooltips.

### Focus & `Tab` Order

- Click a `Focusable` control or press `Tab` / `Shift+Tab` to move `compositor.Focus` across `TabStop` controls.
- Scope focus inside modals with `HoldsTab`, override explicit next targets with `TabTo`, or let editors consume Tab with `KeepsTab`.
- `Escape` cascades automatically: active `UIDialog` → active `Popup` → `OnEscape()` up the focused ancestor chain → clear focus.

### Gamepad / Keyboard Spatial Navigation (`UINavigator`)

Every `UIModule` has a `Navigation` (`UINavigator`) that walks `Navigable` controls spatially with arrow keys or a gamepad D-pad/stick (`Move`, `Activate`, `Adjust`).

> **Tip (from `Fighter2D`):** If your game maps the keyboard to a virtual gamepad (`AddKeyboardGamepad`) and drives `UINavigator` from gamepad input, set `module.Navigation.Keys = false` so arrow/Enter keys do not double-fire.

### Keyboard Shortcuts & Chords (`UICommands` / `UIShortcuts`)

Register application-wide shortcuts—including two-key VS Code-style chords (`"Ctrl+K Z"`) and `UIKeyUse.BoundWhileTyping`—using `UICommands`:

```csharp
var commands = new UICommands();
commands.Declare("file.save", "Save File", SaveFile, "Ctrl+S");
commands.Declare("view.zen", "Toggle Zen Mode", ToggleZen, "Ctrl+K Z");
```

### IME, Clipboard & File Drops

- **IME:** `TextBox` and `CodeEditor` handle OS IME composition (`CompositionText`) automatically.
- **Clipboard:** `UIClipboard.Copy(text)` / `UICompositor.Copy` marshals safely to the platform thread; `Ctrl+V` routes to `OnPaste`.
- **OS File Drops:** Listen to `Engine.WindowManager.TryTakeFileDrop(...)` or `IPlatformHost.FilesDragged(FileDrop)` to accept dragged files from Explorer/Finder.

## Related Examples

- `dotnet run -- ui-skin` (`UISkinExample.cs`) — Live skin/theme stepping, `[icons:*]`, animated `Image`
- `dotnet run -- check-ui-skins` / `check-ui-navigation` / `check-ui-apple`
