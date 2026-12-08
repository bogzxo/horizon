# Horizon NuGet Packages

Horizon is a cross-platform .NET 11 game engine and GPU-accelerated UI framework built on Vulkan 1.3+. All packages share the `bogzxo.` prefix and pin exact matching versions across `Horizon.*` assemblies.

Current development version: **`2.1.0`** *(check [nuget.org](https://www.nuget.org) for the latest published release)*.

## Package Inventory

| Package | Kind | Description |
|---|---|---|
| `bogzxo.Horizon.Engine` | Library | Core runtime: Vulkan renderer, content, input, audio, entities, 2D/3D physics, plus runtime shaders, fonts, and UI skins |
| `bogzxo.Horizon.Platform.Desktop` | Library | Windows, macOS, and Linux windowing, input, audio, and MoltenVK |
| `bogzxo.Horizon.Platform.Android` | Library | Android NDK hosting (`HorizonActivity`), SurfaceView, APK assets, and AAudio |
| `bogzxo.Horizon.Platform.iOS` | Library | iOS hosting (`HorizonAppDelegate`), Metal/MoltenVK view, bundle assets, and AVAudioEngine |
| `bogzxo.Horizon.UI` | Library | UIX compositor, 40+ controls, skins, HIDL layouts, `CodeEditor`, and `Scene2D` |
| `bogzxo.Horizon.HIDL` | Library | Embedded scripting and data language (pulled in transitively by `Engine` and `UI`) |
| `bogzxo.Horizon.Terminal` | Library | VT terminal parser, PTY host, and `TerminalView` control |
| `bogzxo.Horizon.Tooling` | Library | Language Server Protocol (LSP) and Debug Adapter Protocol (DAP) clients |
| `bogzxo.Horizon.Shaders.Build` | .NET Tool | `horizon-shaders` CLI tool for precompiling `.hzshaders` packs for mobile/AOT targets |

## Which Packages Do I Install?

| Scenario | Packages |
|---|---|
| **Desktop 2D/3D Game or Desktop App** | `bogzxo.Horizon.Engine`, `bogzxo.Horizon.Platform.Desktop`, `bogzxo.Horizon.UI` |
| **Shared Game/App Library (`net11.0`)** | `bogzxo.Horizon.Engine`, `bogzxo.Horizon.UI` |
| **Android Head (`net11.0-android`)** | `bogzxo.Horizon.Engine`, `bogzxo.Horizon.Platform.Android`, `bogzxo.Horizon.UI` |
| **iOS Head (`net11.0-ios`)** | `bogzxo.Horizon.Engine`, `bogzxo.Horizon.Platform.iOS`, `bogzxo.Horizon.UI` |
| **Editor / Terminal App** | Desktop App packages + `bogzxo.Horizon.Terminal`, `bogzxo.Horizon.Tooling` |
| **Mobile / AOT Shader Packing** | `dotnet tool install --global bogzxo.Horizon.Shaders.Build` |

## Example `.csproj` Reference (Desktop)

```xml
<ItemGroup>
  <PackageReference Include="bogzxo.Horizon.Engine" Version="2.1.0" />
  <PackageReference Include="bogzxo.Horizon.Platform.Desktop" Version="2.1.0" />
  <PackageReference Include="bogzxo.Horizon.UI" Version="2.1.0" />
</ItemGroup>
```

`bogzxo.Horizon.Engine` includes MSBuild targets (`bogzxo.Horizon.Engine.targets`) that copy `shaders/`, `Assets/global/`, `Assets/fonts/`, and `Assets/uix/` to your output directory on build and publish.

## Documentation

Full guides, controls reference, and examples are available in the [Horizon Documentation](https://github.com/bogzxo/horizon/blob/development/docs/README.md).
