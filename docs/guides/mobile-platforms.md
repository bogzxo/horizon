# Mobile Platforms (Android & iOS)

Horizon runs on Android (API 26+, direct NDK Vulkan + AAudio) and iOS (16.1+, Metal/MoltenVK + AVAudioEngine). Both `Fighter2D` and `Hex` share the same multi-head architecture.

---

## Recommended Solution Layout

Split your codebase into a shared `net11.0` class library plus thin platform heads, and keep mobile heads out of your default desktop `.sln` so desktop contributors do not need mobile workloads installed:

```
MyGame/
├── MyGame.Core/          # net11.0 library: Scenes, gameplay, UI, Assets
├── MyGame.Desktop/       # net11.0 Exe: DesktopPlatform.Install() -> GameEngine
├── MyGame.Android/       # net11.0-android: HorizonActivity subclass
├── MyGame.iOS/           # net11.0-ios: HorizonAppDelegate subclass
└── MyGame.Tests/         # net11.0 xUnit: headless tests against MyGame.Core
```

---

## Android Setup (`Horizon.Platform.Android`)

### 1. Project File (`MyGame.Android.csproj`)

```xml
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <OutputType>Exe</OutputType>
    <TargetFramework>net11.0-android</TargetFramework>
    <SupportedOSPlatformVersion>26.0</SupportedOSPlatformVersion>
    <MonoAndroidAssetsPrefix>ApkAssets</MonoAndroidAssetsPrefix>
  </PropertyGroup>

  <!-- Prevent Android.Widget.Button / Android.Views collisions with Horizon.UI -->
  <ItemGroup>
    <Using Remove="Android.App" />
    <Using Remove="Android.Content" />
    <Using Remove="Android.OS" />
    <Using Remove="Android.Runtime" />
    <Using Remove="Android.Views" />
    <Using Remove="Android.Widget" />
  </ItemGroup>

  <ItemGroup>
    <ProjectReference Include="..\MyGame.Core\MyGame.Core.csproj" />
    <PackageReference Include="bogzxo.Horizon.Platform.Android" Version="2.1.0" />
  </ItemGroup>
</Project>
```

### 2. Activity (`MainActivity.cs`)

Subclass `Horizon.Platform.Android.HorizonActivity`:

```csharp
using Android.App;
using Android.Content.PM;
using Horizon.Engine;
using Horizon.Platform.Android;

namespace MyGame.Android;

[Activity(
    MainLauncher = true,
    Exported = true,
    ScreenOrientation = ScreenOrientation.SensorLandscape,
    LaunchMode = LaunchMode.SingleTask,
    Theme = HorizonActivity.THEME,
    ConfigurationChanges = HorizonActivity.HANDLED_CHANGES)]
public sealed class MainActivity : HorizonActivity
{
    protected override GameEngineConfiguration Configure()
    {
        var config = base.Configure();
        return config with
        {
            WindowConfiguration = config.WindowConfiguration with { Fullscreen = true }
        };
    }

    public override Scene MakeFirstScene() => new MyGame.Core.MainScene();
}
```

### Android Gotchas to Watch For

- **APK asset naming (`aapt2`):** Android's `aapt2` silently drops asset filenames starting with `_` or `.`. Avoid leading underscores/dots in your `Assets/` tree.
- **Logical asset paths:** Package engine assets (`Assets/global`, `Assets/fonts`, `Assets/uix`, `shaders/packed/**`) and your game `Assets/**` under `ApkAssets/...` with `MonoAndroidAssetsPrefix=ApkAssets` so `ContentFiles` paths match desktop identically.
- **Activity lifecycle:** `AndroidSession` keeps `GameEngine` alive across configuration changes and handles `SurfaceView` detach/reattach automatically.

---

## iOS Setup (`Horizon.Platform.iOS`)

Subclass `Horizon.Platform.iOS.HorizonAppDelegate` (`net11.0-ios`, `SupportedOSPlatformVersion=16.1`) and declare `HorizonSceneDelegate` in your `Info.plist`'s `UIApplicationSceneManifest`:

```csharp
using Horizon.Engine;
using Horizon.Platform.iOS;

namespace MyGame.iOS;

public sealed class AppDelegate : HorizonAppDelegate
{
    public override Scene MakeFirstScene() => new MyGame.Core.MainScene();
}
```

> **MoltenVK notes:** On iOS and macOS, `BindlessTextures.Capacity` is clamped to Metal's hardware limit (below 4096), and `vkCmdDrawIndirectCount` falls back automatically. Always test custom compute/indirect shaders on MoltenVK if targeting Apple devices.

---

## Precompiled Shaders (Required on Mobile)

Mobile devices do not ship `Slangc.NET`. Before building an APK or IPA, record your shader manifest on desktop and compile `.hzshaders` packs with `horizon-shaders` (`bogzxo.Horizon.Shaders.Build`):

```powershell
# 1. Record manifest while exercising all scenes on desktop
$env:HORIZON_SHADER_MANIFEST = "shaders/manifest.txt"
dotnet run --project MyGame.Desktop

# 2. Build binary pack
horizon-shaders build shaders/manifest.txt -o shaders/packed/mygame.hzshaders
```

Include `shaders/packed/*.hzshaders` in your Android APK assets or iOS bundle.

---

## Gating Desktop-Only Features

If your app targets both Desktop and Mobile (like `Hex` and `Hex.Android`), put a small capability flags class in your shared library (e.g., `bool Processes`, `bool NativeDialogs`, `bool Pipes`) set by each head at startup so shared scenes never call desktop-only APIs on a phone.

For internal device-testing runbooks, see [`Horizon.Testing.Android/README.md`](../../Horizon.Testing.Android/README.md) and [`Horizon.Testing.iOS/README.md`](../../Horizon.Testing.iOS/README.md).
