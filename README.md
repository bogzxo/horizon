# Horizon

Horizon is a cross-platform **.NET 11 game engine and GPU-accelerated UI framework** built on Vulkan 1.3+. It targets Windows, macOS, Linux, Android, and iOS, and supports NativeAOT publishing.

You can use Horizon in two ways:

- **As a game engine:** 2D and 3D rendering, deferred and path-traced 2D lighting, Tiled `.tmx` maps, 2D physics and fluids, CPU/compute particles, sparse voxel path tracing, audio mixing, and gamepad/keyboard/touch input.
- **As a desktop and mobile UI framework (`Horizon.UI` / UIX + HIDL):** A retained/diffed immediate-paint UI toolkit with 40+ controls, procedural and 9-slice skins, custom frameless window chrome, event-driven low-idle-CPU rendering (`RunMode.Application`), and an embedded layout/data scripting language ([HIDL](Horizon.HIDL/docs/reference.md)).

[Hex](https://github.com/bogzxo/hex)—a native code editor, terminal, and agent workspace—is built entirely on Horizon and `Horizon.UI`.

## Demo

*Down in the Dark*, a path-traced 2D demo built with Horizon:

<video src="docs/media/downinthedarkdemo.mp4" controls muted width="100%"></video>

[Watch the demo video](docs/media/downinthedarkdemo.mp4) if your viewer does not play inline video.

![Hex editor built entirely on Horizon.UI](docs/guide/images/hex-editor.webp)

## Quick Start

Install the core desktop packages from [nuget.org](https://www.nuget.org) (use the latest published version; current development version in this repo is `2.1.0`):

```xml
<ItemGroup>
  <PackageReference Include="bogzxo.Horizon.Engine" Version="2.1.0" />
  <PackageReference Include="bogzxo.Horizon.Platform.Desktop" Version="2.1.0" />
  <PackageReference Include="bogzxo.Horizon.UI" Version="2.1.0" />
</ItemGroup>
```

`bogzxo.Horizon.Engine` automatically copies its runtime shaders, fonts, and built-in UI skins next to your executable on build and publish.

### Minimal 2D Game

```csharp
using Horizon.Core;
using Horizon.Engine;

Directory.SetCurrentDirectory(AppContext.BaseDirectory);
Horizon.Platform.Desktop.DesktopPlatform.Install();

using var engine = new GameEngine(WindowManagerConfiguration.Default1600x900 with
{
    WindowTitle = "My Game"
});

engine.Run<MainScene>(); // Inherit from Scene2D or Scene
```

See [samples/HelloGame](samples/HelloGame) and [samples/ThreeBody](samples/ThreeBody) for complete runnable games.

### Minimal Desktop Application

```csharp
using Horizon.Core;
using Horizon.Engine;

Directory.SetCurrentDirectory(AppContext.BaseDirectory);
Horizon.Platform.Desktop.DesktopPlatform.Install();

var config = new GameEngineConfiguration
{
    Gamepads = false,
    WindowConfiguration = WindowManagerConfiguration.Default1600x900 with
    {
        WindowTitle = "My App",
        Mode = RunMode.Application,
        CustomFrame = true,
        ScaleToDisplay = true
    }
};

using var engine = new GameEngine(config);
engine.Run<NotesScene>();
```

In `RunMode.Application`, Horizon sleeps between OS events, renders only when the UI changes, and slows idle ticks automatically. See [samples/HelloDesktopApp](samples/HelloDesktopApp) for a full working example.

## Interactive Examples (`Horizon.Testing`)

`Horizon.Testing` ships with 26 runnable examples (from basic shapes and sprites to path-traced lighting, fluids, and UI layouts) plus 14 automated self-checks.

```powershell
cd Horizon.Testing
dotnet run                  # Open the example selector
dotnet run -- quickstart    # Jump straight into an example by id
dotnet run -- --checks      # Run all automated self-checks
```

## Documentation

Start at the **[Documentation Hub](docs/README.md)**, or jump directly to a topic:

| Guide | Description |
|---|---|
| [Getting Started](docs/getting-started.md) | Prerequisites, 5-minute Game & Desktop App starters, and running `Horizon.Testing` |
| [Core Concepts](docs/core-concepts.md) | The 3-thread model, Scenes/Entities/Components, and coordinate systems |
| [Building Games](docs/games/2d-rendering-and-cameras.md) | 2D rendering, input & audio, Tiled maps, physics, lighting, shaders, and 3D/voxels |
| [Building UI & Apps (UIX)](docs/ui/getting-started-with-ui.md) | Layout, HIDL `.hor` files, 42+ controls reference, custom painting, and desktop apps |
| [UIX Skin Showcase](docs/ui/skins-showcase.md) | 8 built-in skins, [authoring skins & glossy `surface_styles`](docs/ui/authoring-skins-and-themes.md), and [icons/SDF fonts](docs/ui/icons-fonts-and-rich-text.md) |
| [Cross-Platform, Cross-Input Flat UI](docs/cross-platform-ui/README.md) | Using UIX + `flat` themes as a native cross-OS renderer for mouse, touch, pen, keyboard, and gamepad |
| [Desktop Applications](docs/ui/desktop-applications.md) | `RunMode.Application`, custom chrome, background work, and platform notes |
| [HIDL Language Reference](Horizon.HIDL/docs/reference.md) | Syntax, types, standard library, and C# interop for `.hor` scripts |
| [NuGet Packages](docs/nuget-readme.md) | Package matrix and [publishing workflow](docs/nuget-publishing.md) |
| [Examples & Checks](docs/reference/examples-catalog.md) | Full catalog of `Horizon.Testing` scenes, samples, and environment variables |

Engine contributors looking for internal implementation maps can browse [`docs/context/`](docs/context/).

## Repository Layout

| Folder | Description |
|---|---|
| `Horizon` | Core engine: Vulkan renderer, content, input, audio, entities, and physics (`bogzxo.Horizon.Engine`) |
| `Horizon.UI` | UIX compositor, 40+ controls, skins, HIDL layouts, code editor, and `Scene2D` (`bogzxo.Horizon.UI`) |
| `Horizon.HIDL` | Embedded scripting and data language (`bogzxo.Horizon.HIDL`, git submodule `bogzxo/hidl`) |
| `Horizon.Platform.Desktop` | Windows, macOS, and Linux windowing, input, audio, and MoltenVK (`bogzxo.Horizon.Platform.Desktop`) |
| `Horizon.Platform.Android` | Android NDK hosting (`HorizonActivity`), SurfaceView, APK assets, AAudio (`bogzxo.Horizon.Platform.Android`) |
| `Horizon.Platform.iOS` | iOS hosting (`HorizonAppDelegate`), Metal/MoltenVK view, AVAudioEngine (`bogzxo.Horizon.Platform.iOS`) |
| `Horizon.Terminal` | VT terminal screen, PTY integration, and `TerminalView` (`bogzxo.Horizon.Terminal`) |
| `Horizon.Tooling` | Language Server Protocol (LSP) and Debug Adapter Protocol (DAP) clients (`bogzxo.Horizon.Tooling`) |
| `Horizon.Shaders.Build` | `horizon-shaders` dotnet tool for precompiling `.hzshaders` packs (`bogzxo.Horizon.Shaders.Build`) |
| `Horizon.Testing` (`.Android`, `.iOS`) | Interactive example suite and automated self-checks |
| `Horizon.Tests` | xUnit headless test suite (`dotnet test`) |
| `samples/` | Standalone starter apps (`HelloGame`, `HelloDesktopApp`, `ThreeBody`) |
| `AutoVoxel` | Path-traced 3D voxel game and streaming stress test |

## Building from Source

Requirements: **.NET 11 SDK** (pinned in `global.json`) and a **Vulkan 1.3+ GPU**.

```powershell
git clone --recurse-submodules https://github.com/bogzxo/horizon
cd horizon
dotnet build Horizon.sln
dotnet test Horizon.Tests
```

Third-party libraries and assets are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
