# The `flat` Skin & Cross-Platform Theme System

For cross-platform applications, tools, editors, and utilities, start with the built-in **`flat`** skin (`Horizon/Assets/uix/flat/skin.hor`). Unlike pixel-art game skins, `flat` ships **no bitmap control art**—every box, border, scrollbar, and corner radius is computed cleanly in shaders alongside SDF `Inter` typography.

```csharp
using Horizon.UI.Skinning;

// Enable the flat skin with any built-in or app-provided theme
UISkins.Use("flat", theme: "horizon");
```

---

## Anatomy of the `flat` Skin

Key defaults in `Assets/uix/flat/skin.hor`:

- **Typography:** `Inter` TrueType SDF at 96 pixels/em (`text_scale: 0.15`, `text_sizes: { caption: 0.13, heading: 0.19, title: 0.24 }`)—readable at any DPI or zoom factor.
- **Geometry tokens:** `corner_radius: 8`, `popup_radius: 14`, `row_height: 28`, `button_padding: vec(12, 7)`, `toggle_size: 18`, `spacing: 8`.
- **Borderless toolbar/list buttons (`_flat` suffix):** Any `Button` with `Style = "button_flat"` renders only its label/icon until hovered or selected—ideal for toolbars, sidebars, tabs, and dense lists.
- **Built-in Codicons/Devicons:** Use `$(name)` inline or `Button.Icon` / `MenuItem.Icon` without supplying icon bitmaps.

---

## The 8 Built-In `flat` Themes

Every theme lives in `Assets/uix/flat/themes/<name>.hor` and overrides only colors, radii, surface styles, and syntax/terminal palettes:

| Theme | Look & Feel |
|---|---|
| `horizon` *(default)* | Deep ocean blue-teal dark theme with warm orange accent and crisp hairline borders |
| `dark` | Neutral dark slate workspace |
| `light` | Clean daytime light theme with high-contrast dark ink |
| `graphite` | Low-saturation neutral monochrome dark theme |
| `midnight` | Deep navy/indigo dark theme for low-light environments |
| `slate` | Cool blue-grey dark workspace |
| `sunset` | Warm dark theme with amber/coral highlights |
| `visual_studio` | Familiar Visual Studio-inspired dark IDE palette |

### Production Custom `flat` Themes (How `Hex` Extends `flat`)

Applications can ship additional `.hor` themes under their own `Assets/uix/flat/themes/` directory. For example, **Hex** ships:

- **`acrylic` / `acrylic_light`**: Translucent slate palettes paired with `accent_color: "system"` and `UIGlass.Acrylic` / OS `WindowsBackdrop`.
- **`aero`**: Light Windows Aero workspace using `surface_styles` 4-stop glossy split ramps on buttons, caption controls, tabs, and progress bars.
- **`solstice`, `solstice_day`, `solstice_noon`, `solstice_dusk`**: Time-of-day editorial palettes sharing the exact same layout and controls.

---

## Adapting to OS Appearance & Accessibility

Cross-platform apps should respect user and OS visual preferences automatically:

### 1. System Accent Color

In a theme `.hor` file, set `accent_color: "system"` (as `acrylic.hor` does). At runtime, forward the OS accent color to UIX via `UISkin.SetSystemAccent(color)` so buttons, focus rings, and selections match Windows/macOS/Android system settings.

### 2. Light / Dark Switching

Switch live without rebuilding your scene:

```csharp
public void ApplyAppearance(bool darkMode)
{
    UISkins.Use("flat", darkMode ? "dark" : "light");
}
```

### 3. Accessibility: Reduced Motion, Reduced Transparency & High Contrast

| Preference | Horizon.UI Mechanism |
|---|---|
| **Reduced Motion** | Set `compositor.AnimationSpeed = 0.0f` — all springs (`UISpring`), slides (`UISlide`), and tweens settle immediately. |
| **Reduce Transparency** | Clear `compositor.PopupGlass` and use opaque theme `panel_color` / disable OS `WindowsBackdrop`. |
| **High Contrast / Custom Palette** | Use `compositor.SetPaletteSkin("Assets/uix/flat", "skin.hor", palette => { ... })` to boost border/text/accent contrast dynamically. |

---

## Windows 11 Acrylic, Mica & Glossy Aero (`WindowsBackdrop`)

On Windows 11 (build 22621+), pair `flat` themes with `Horizon.Platform.WindowsBackdrop` to render translucent Acrylic, Mica, or MicaAlt window materials directly behind your Vulkan UI, while falling back cleanly to opaque surfaces on Linux, macOS, older Windows, or when transparency/focus is inactive:

```csharp
using System.Numerics;
using Horizon.Platform;

// Request Windows 11 Acrylic (or Kind.Mica, Kind.MicaAlt, Kind.None)
WindowsBackdrop.PreferSdr = true;
WindowsBackdrop.CleanAcrylic = false; // true disables Acrylic grain for clean blur
WindowsBackdrop.AcrylicTint = new Vector4(0.08f, 0.10f, 0.14f, 0.48f);
WindowsBackdrop.Request(WindowsBackdrop.Kind.Acrylic);

// When WindowsBackdrop.Active is true, use a premultiplied translucent clear color
// (or Vector4.Zero for Mica) so the native OS material shows behind translucent cards:
Vector4 baseBg = new(0.08f, 0.10f, 0.14f, 1.0f);
if (WindowsBackdrop.Active)
{
    float clearAlpha = WindowsBackdrop.Requested == WindowsBackdrop.Kind.Acrylic ? 0.14f : 0.0f;
    Engine.Graphics.ClearColor = (baseBg * clearAlpha) with { W = clearAlpha };
}
else
{
    Engine.Graphics.ClearColor = baseBg;
}
```

Subscribe to `WindowsBackdrop.Changed` (calling `Engine.WindowManager.Wake()`) to update card opacity and status readouts whenever focus, power saver, or system transparency changes.

### Same `.hor` Layout, Two Completely Different Flat Themes

`samples/SalesDashboard` renders [`Assets/ui/dashboard.hor`](../../samples/SalesDashboard/Assets/ui/dashboard.hor) in both dark `acrylic_slate` and glossy light `aero_glass` (powered by 4-stop `surface_styles` ramps) without changing a single layout line:

![SalesDashboard in dark Acrylic Slate theme](../guide/images/sample-sales-dashboard.png)

![SalesDashboard in light glossy Aero Glass theme](../guide/images/sample-sales-aero.png)

---

## Shipping Your Own `flat` Theme

Drop a `.hor` file into `Assets/uix/flat/themes/my_brand.hor` (copied to output with `PreserveNewest`), define your 4 base colors (or full `surface_styles` + `syntax` + `terminal` blocks—see [Authoring Skins & Themes](../ui/authoring-skins-and-themes.md)), and load it with:

```csharp
UISkins.Use("flat", theme: "my_brand");
```
