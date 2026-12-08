# Cross-Platform, Cross-Input UI with UIX & `flat` Themes

You don't need to be building a game to use Horizon. **`Horizon.UI` (UIX)** paired with its procedural **`flat` skin and themes** works as a standalone, GPU-accelerated, NativeAOT-ready UI renderer for .NET 11 applications across **Windows, macOS, Linux, Android, and iOS**—supporting **mouse, keyboard, trackpad, touch, pen/stylus, and gamepad** from one shared codebase.

---

## Why Use UIX as a Cross-Platform App Renderer?

Compared to Electron/WebView or native-widget wrappers:

- **One Vulkan renderer everywhere:** Every button, text field, scroll view, table, tree, and code editor renders identically on Windows, macOS (MoltenVK), Linux, Android, and iOS—no browser engine, no DOM, and no platform-specific widget quirks.
- **Zero-asset procedural `flat` themes:** The `flat` skin draws crisp SDF typography (`Inter` at 96px/em) and shader-computed rounded surfaces/borders (`ui.slang`) plus optional `surface_styles` gradients and `UIGlass` backdrop blur. It scales cleanly from 100% 1080p monitors to 3× mobile OLED displays.
- **Event-driven low-idle power (`RunMode.Application`):** Unchanged ticks cost the GPU nothing, simulation slows automatically at rest, and the OS event loop sleeps until input or background work wakes it (`WindowManager.Wake()`).
- **Unified cross-input routing:** `UICompositor` abstracts mouse, touch, pen, trackpad gestures, keyboard focus/shortcuts, IME, and gamepad spatial navigation (`UINavigator`) behind one consistent component model.
- **NativeAOT first:** Fast cold start (~450 ms to first frame in `Hex`) and single-binary publishing without reflection overhead.

![Hex desktop IDE built on UIX flat themes](../guide/images/hex-editor.webp)

---

## Platform & Input Support Matrix

| Capability | Windows | macOS | Linux | Android | iOS |
|---|---|---|---|---|---|
| **Vulkan Rendering** | Native Vulkan | MoltenVK | Native Vulkan | Native NDK Vulkan | MoltenVK |
| **`flat` Themes & SDF Text** | Full | Full | Full | Full | Full |
| **`RunMode.Application` Idle Sleep** | Full | Full | Full | Session lifecycle | Session lifecycle |
| **Mouse + Wheel + Shortcuts** | Full (`Ctrl`) | Full (`Cmd`) | Full (`Ctrl`) | External mouse/KB | External mouse/KB |
| **Touch + Fling + Long-Press** | Full | Full | Full | Full | Full |
| **Pen / Stylus (`Tilt`/`Pressure`)** | Full | Full | Full | Full | Full |
| **Trackpad Gestures** | Full | Full (+ Force Click) | Full | — | — |
| **Gamepad + `UINavigator`** | Full | Full | Full | Full | Full |
| **Custom Frameless Chrome** | Full + Snap | Full + Native Traffic Lights | Full (X11/Wayland) | Fullscreen | Fullscreen |
| **File Picker** | `UIFileBrowser` | `PlatformDialogs` or `UIFileBrowser` | `UIFileBrowser` | Android Docs / `UIFileBrowser` | `UIFileBrowser` |

---

## Live Flat-Theme Showcase Apps (`samples/`)

Three complete, runnable desktop mockups in this repository demonstrate `flat` themes, Windows 11 Acrylic/Mica backdrops, glossy Aero `surface_styles`, and Hex-editable `#define layout` `.hor` files:

### 1. Meridian Private Bank (`samples/AcrylicBank`)

```powershell
dotnet run --project samples/AcrylicBank
```

Uses [`Assets/ui/bank.hor`](../../samples/AcrylicBank/Assets/ui/bank.hor) with custom `acrylic_dark` / `acrylic_light` themes, live `WindowsBackdrop` switching (`Acrylic`, `Mica`, `MicaAlt`, `Solid`), zero-alloc `Readout`/`SegmentBar`/`Graph`, a filterable `Table`, and async wire transfers (`Task.Run` + `ConcurrentQueue` + `Wake()`).

![Meridian Private Bank mockup built with Horizon.UI and Acrylic Dark flat theme](../guide/images/sample-acrylic-bank.png)

### 2. Northstar Revenue Ops (`samples/SalesDashboard`)

```powershell
dotnet run --project samples/SalesDashboard
dotnet run --project samples/SalesDashboard -- --theme aero_glass --backdrop none
```

Uses [`Assets/ui/dashboard.hor`](../../samples/SalesDashboard/Assets/ui/dashboard.hor) with `TabStrip`, `Selector` filters, 12-month bookings `Graph`, channel-mix `SegmentBar` + `Meter`s, searchable pipeline `Table`, and an event-driven 2-second live feed (`WindowManager.RequestTickIn`).

![Northstar Revenue Ops dashboard built with Horizon.UI and Acrylic Slate flat theme](../guide/images/sample-sales-dashboard.png)

### 3. Pulse System Monitor (`samples/SystemMonitor`)

```powershell
dotnet run --project samples/SystemMonitor
```

Uses [`Assets/ui/monitor.hor`](../../samples/SystemMonitor/Assets/ui/monitor.hor) and the glossy 4-stop `aero_utility` theme to display live .NET heap, working set, `ThreadPool`, and `WindowsBackdrop` diagnostics at 2 Hz via `RequestTickIn(0.5f)`.

![Pulse System Monitor utility built with Horizon.UI and Aero Utility glossy surface_styles](../guide/images/sample-system-monitor.png)

---

## Guides in This Category

1. **[The `flat` Skin & Theme System](flat-theme-system.md)** — Built-in `flat` themes (`horizon`, `dark`, `light`, `graphite`, `midnight`, `slate`, `sunset`, `visual_studio`), custom app themes (`acrylic`, `aero`, `solstice`), OS system accent integration, light/dark switching, and accessibility (`ReducedMotion`, `ReduceTransparency`, `SetPaletteSkin`).
2. **[Cross-Input UI Design](cross-input-design.md)** — Unifying Mouse, Keyboard, Trackpad, Touch (`TouchSlop`, `LongPressTime`, `FlingFriction`), Pen/Stylus, IME, and Gamepad (`UINavigator`, `OnScreenKeyboard`) in one UI.
3. **[Adaptive Layouts & Multi-Platform Deployment](adaptive-layouts-and-platforms.md)** — HiDPI scaling (`ScaleToDisplay`, `MinimumShortEdge`), responsive desktop-to-mobile layouts, capability gating (`HexHost` pattern), and a complete cross-platform scene blueprint.
