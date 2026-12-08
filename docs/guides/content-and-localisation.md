# Content, Storage & Localisation

Horizon routes all asset reads through `ContentFiles.Source` (`IContentFiles`), separates user settings/caches via `PlatformStorage`, and provides built-in `.hor`-based localisation.

---

## Content Sources (`ContentFiles`)

Every engine subsystem—`Texture.Load`, `Shader.Load`, `Sound.Load`, `TileMap.Load`, `UILayout.Load`, and `HIDLRuntime().ReadingContent()`—reads through `Horizon.Content.ContentFiles.Source`.

| Implementation | Use Case |
|---|---|
| `DiskContent` | Default on desktop. Reads relative paths from the current working directory. |
| `AssemblyContent` | Reads files embedded as `EmbeddedResource` inside a .NET assembly (great for single-file NativeAOT distribution). |
| `OverlayContent` | Chains multiple `IContentFiles` sources—for example, disk overrides first, embedded resources second. |
| `IndexedContent` | In-memory or pre-indexed content provider (ideal for unit tests without disk files). |
| `AndroidContent` / `IosContent` | Installed automatically by `Horizon.Platform.Android` (APK assets) and `Horizon.Platform.iOS` (app bundle). |

### Single-File NativeAOT Packing Pattern (from `Fighter2D`)

When publishing a NativeAOT desktop build, you can embed engine shaders, fonts, and skins into the executable while still letting modders or developers override loose files on disk:

```csharp
using System.Reflection;
using Horizon.Content;

Directory.SetCurrentDirectory(AppContext.BaseDirectory);
string home = AppContext.BaseDirectory;

ContentFiles.Source = new OverlayContent(
    new DiskContent(home),
    new AssemblyContent(Assembly.GetExecutingAssembly(), "packed/content/", home));
```

---

## User Storage (`PlatformStorage` vs `FilesBesideProgram`)

Store user config, save games, logs, and caches using `Horizon.Core.Platform.PlatformStorage`:

- `PlatformStorage.Config("MyApp")` — OS config directory (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS, `$XDG_CONFIG_HOME` on Linux).
- `PlatformStorage.Data("MyApp")` — User data / save files.
- `PlatformStorage.State("MyApp")` — Session state / logs.
- `PlatformStorage.Cache("MyApp")` — Regenerable caches (compiled shaders, font atlases).

For portable apps (or USB/dev builds) that should keep `settings/`, `data/`, and `cache/` beside the executable instead, set `FilesBesideProgram = true` in `GameEngineConfiguration`.

---

## Localisation (`Localisation`)

Horizon loads string tables from `.hor` files (e.g., `Assets/ui/localisation/en-gb.hor`):

```js
// Assets/ui/localisation/en-gb.hor
{
    menu_play: "Play",
    menu_options: "Options",
    score_line: "Score: {0}"
}
```

Load a language once at startup:

```csharp
using Horizon.Content;

Localisation.Load("Assets/ui/localisation", "en-gb");

string title = Localisation.Get("menu_play");
string hud   = Localisation.Format("score_line", score);
```

Inside any `.hor` UI layout, prefix a key with `@` (e.g., `label: "@menu_play"`) to resolve it automatically through `Localisation`.

---

## Live Content Hot-Reload Pattern

During development, you can pass a `--content <dir>` CLI flag that points `ContentFiles.Source` at your source `Assets/` directory and attaches a `FileSystemWatcher` to call `UILayout.Forget(path)` and trigger a scene data reload whenever `.hor`, `.tmx`, or sprite files change on disk (the exact workflow used in `Fighter2D/App/Program.cs`).
