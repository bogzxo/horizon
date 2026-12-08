# Skin Showcase: One Layout, Many Visual Identities

Horizon.UI separates **layout and behavior** from **visual presentation**. A single `.hor` layout or C# widget tree can render as a pixel-art RPG, a translucent fighting-game overlay, a Windows 95 desktop, a glossy Windows Aero workspace, a frosted Acrylic tool, or a high-resolution sci-fi HUD—without changing a single line of C# layout logic.

---

## The 8 Built-In Skins (`Horizon/Assets/uix/`)

Horizon ships with 8 ready-to-use skins covering pixel art, high-DPI filtered art, retro OS chrome, and zero-asset procedural rendering:

| Skin | Style & Art Pipeline | Built-In Themes | Best For |
|---|---|---|---|
| **`flat`** | Procedural SDF boxes, rounded borders, `Inter` SDF font, optional `surface_styles` ramps & `UIGlass` (zero bitmap art) | `horizon`, `dark`, `light`, `graphite`, `midnight`, `slate`, `sunset`, `visual_studio` *(plus custom app themes like `aero`, `acrylic`, `solstice`)* | Cross-platform desktop/mobile apps, editors, tools, dashboards |
| **`dead_revolver`** | Nearest-neighbor pixel art (`art_scale: 3`), 9-slice frames, animated glyphs, full Xbox/PlayStation/Keyboard/Mouse icon sets | `blue` + color variants | Default game skin; base parent for custom game skins via `inherit` |
| **`ink`** | Translucent dark-glass pixel art (`panel_color` alpha `0.72`) with sakura selection rings and gold borders | `night`, `ink` | Menus floating over a live lit game world (used by `Fighter2D`) |
| **`dragon`** | Ornate gold-bordered RPG regalia and crimson banners (`art_scale: 2`) | `night`, `azure` | Fantasy/action RPG menus and HUDs |
| **`adventure`** | Planks, parchment, and riveted steel (`art_scale: 3`, light themes) | `wood`, `steel` | Medieval/adventure games |
| **`retro_windows`** | Beveled 3D Windows 95/98 chrome (`art_scale: 2`, `Cascadia Mono`) | `classic`, `desert`, `eggplant`, `rainy`, `rose` | Retro desktop tools, nostalgic sims, terminal utilities |
| **`kenney`** | Clean, chunky light UI panels with solid colored buttons (`art_scale: 2`) | `blue` + color variants (dark text auto-generated on light buttons) | Casual, arcade, and strategy games |
| **`scifi`** | High-resolution **supersampled** art (`art_scale: 0.5`, `smooth: true` bilinear filtering) on pale glass panes | `blue` + color variants | High-DPI non-pixel-art sci-fi HUDs |

![Dead Revolver UIX skin with themed panels and gamepad icons](../guide/images/ui-skin.png)

![Hex editor rendered with the procedural flat skin](../guide/images/hex-editor.webp)

---

## What You Can Achieve with Skins Alone

### 1. Live Skin & Theme Switching (`UISkins`)

All screen compositors (`UICompositor.ForScreen()` or `new UICompositor(camera)`) automatically follow global `UISkins` changes at runtime—no scene reload required:

```csharp
using Horizon.UI.Skinning;

// Switch globally at runtime (e.g., from a Settings dropdown)
UISkins.Use("flat", theme: "horizon");
UISkins.Use("retro_windows", theme: "rose");
UISkins.Use("ink", theme: "night");

// Persist the user's pick across launches
UISkins.Remember("user_skin.txt");
```

Try cycling through every built-in skin and theme live in `Horizon.Testing`:

```powershell
cd Horizon.Testing
dotnet run -- ui-skin        # Press F6 to cycle skins, F7 to cycle themes
dotnet run -- check-ui-skins # Automated check loading all skins & themes
```

### 2. Multiple Skins in the Same Window

Because each `UICompositor` owns its own `UISkin`, you can run two completely different visual styles in one window simultaneously. For example, **Hex** renders its IDE chrome with `flat` (`horizon` / `acrylic` / `aero`) while rendering its embedded layout-designer stage with the game's `dead_revolver` or `ink` skin:

```csharp
var gameStage = AddComponent(new UICompositor(stageCamera, "Assets/uix/ink", "skin.hor", theme: "night"));
var appChrome = AddComponent(new UICompositor(chromeCamera, "Assets/uix/flat", "skin.hor", theme: "horizon"));
```

### 3. Glossy Gradients, Split Ramps & Frosted Glass Without Art Assets

With `flat` + `surface_styles` (`UISurfaceStyles`) + `UIGlass`, you are not limited to flat matte rectangles. By defining 4-stop vertical split ramps (`top`, `upper`, `lower`, `bottom`, `border`, `inner`, `radius`) in a `.hor` theme, the procedural renderer can recreate glossy **Windows Aero / Aqua** buttons, specular progress bars, translucent **Acrylic** surfaces, or ultra-minimal modern dark/light workspaces—all resolution-independent at any DPI.

![Pulse System Monitor rendered with 4-stop glossy Aero surface_styles](../guide/images/sample-system-monitor.png)

![Northstar Revenue Ops rendered with the Aero Glass flat theme](../guide/images/sample-sales-aero.png)

### 4. Dynamic Runtime Palette Overrides (`SetPaletteSkin`)

For live accessibility high-contrast modes, user-picked custom accent colors, or color-blind palettes, mutate a private copy of a skin's `UIPalette` at runtime without writing a `.hor` file:

```csharp
compositor.SetPaletteSkin("Assets/uix/flat", "skin.hor", palette =>
{
    palette.Accent = new Vector4(1.0f, 0.78f, 0.1f, 1.0f);
    palette.Text = Vector4.One;
    palette.Border = new Vector4(1.0f, 1.0f, 1.0f, 0.85f);
});

// Clear override and return to standard theme loading:
compositor.SetPaletteSkin("Assets/uix/flat", "skin.hor", null);
```

*(Call `compositor.DisposePaletteSkins()` on render-thread teardown if your scene creates temporary palette skins.)*

### 5. Combining Skins with Custom `Paint` Subclasses

When one or two controls need bespoke game visuals (like slanted arcade buttons in `Fighter2D`), subclass the built-in control, check `Style == "fight"`, paint custom geometry when matched, and fall back to `base.Paint(list)` otherwise. Register it with `module.Register<FightButton>("button")` so your `.hor` files stay compatible with every other skin and with Hex's layout designer.

![Hex settings window rendered with flat skin and theme pickers](../guide/images/hex-settings.webp)

---

## Next Steps

- Build your own art skin, flat theme, or glossy `surface_styles` in **[Authoring Skins & Themes](authoring-skins-and-themes.md)**.
- Explore animated sprite icons, controller prompt sets, and SDF typography in **[Icons, Fonts & Rich Text](icons-fonts-and-rich-text.md)**.
- Want to build a standalone cross-platform, cross-input app on the `flat` themes? See **[Cross-Platform, Cross-Input Flat UI](../cross-platform-ui/README.md)**.
